#!/bin/sh
# Audit the in-process readline C ABI exports of a built niu executable
# (niubash#775, ruline#8).
#
# Usage: scripts/check-readline-abi-exports.sh [path/to/niu]
#        NIU_BIN=... PROFILE=release scripts/check-readline-abi-exports.sh
#
# The symbols in scripts/readline-abi-exports.txt must be in the *dynamic*
# symbol table because bash loadable builtins (`enable -f`) resolve `rl_*` /
# `history_*` against the main executable after `dlopen`.
# tests/readline_abi_exports.rs runs the same audit against Cargo's test
# binary; this script exists for release artifacts, where the whole surface
# must survive the release profile's thin LTO and strip settings.
#
# Exit 0: all symbols present (or the Windows check skipped for lack of
# dumpbin). Exit 1: at least one symbol is missing. Exit 2: no binary / no
# symbol list to inspect. On a cross-built MinGW PE the export table is
# read with x86_64-w64-mingw32-objdump, and the total export count must
# stay below the PE 16-bit ordinal limit (65535, niubash#999).
set -eu

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
exports=${READLINE_ABI_EXPORTS:-$script_dir/readline-abi-exports.txt}

if [ "$#" -gt 0 ]; then
    binary=$1
else
    binary=${NIU_BIN:-}
fi

if [ -z "${binary:-}" ]; then
    profile=${PROFILE:-debug}
    case "$(uname -s)" in
        MINGW* | MSYS* | CYGWIN*) suffix=.exe ;;
        *) suffix= ;;
    esac
    binary="target/$profile/niu$suffix"
fi

if [ ! -f "$exports" ]; then
    echo "error: symbol list $exports not found" >&2
    exit 2
fi

if [ ! -f "$binary" ]; then
    echo "error: $binary not found; build niu first (cargo build --locked --bin niu)" >&2
    exit 2
fi

# One `F <name>` / `D <name>` per line; comments and blank lines ignored.
wanted=$(awk '!/^[[:space:]]*(#|$)/ { print $2 }' "$exports")
total=$(printf '%s\n' "$wanted" | awk 'NF' | wc -l | tr -d ' ')
if [ "$total" -eq 0 ]; then
    echo "error: $exports lists no symbols" >&2
    exit 2
fi

pe_exports=
case "$(uname -s)" in
    MINGW* | MSYS* | CYGWIN*)
        if ! command -v dumpbin >/dev/null 2>&1; then
            # Loud on purpose (niubash#775): this branch exits 0, and callers
            # that only look at the exit code would read that as "audit
            # passed" when in fact no export table was inspected at all. Keep
            # the exit-0 SKIP contract (a machine without the MSVC developer
            # environment must still be able to run the audit) but say
            # plainly what did not happen and which tool would fix it.
            echo "WARNING: the readline ABI export audit DID NOT RUN for $binary." >&2
            echo "WARNING: missing tool: dumpbin (Visual Studio C++ toolchain), not on PATH." >&2
            echo "WARNING: the 274-symbol export claim is UNVERIFIED for this artifact. Run from a" >&2
            echo "WARNING: Visual Studio developer prompt (or add dumpbin to PATH) to enforce it." >&2
            echo "SKIP: dumpbin not on PATH; run from a Visual Studio developer prompt to audit $binary" >&2
            exit 0
        fi
        # `-option` spelling avoids MSYS path mangling of `/option`.
        listing=$(dumpbin -nologo -exports "$binary")
        ;;
    Darwin*)
        # Mach-O executables expose the global defined symbols in their
        # dynamic symbol table; there is no `nm -D`.
        listing=$(nm -gU "$binary")
        ;;
    *)
        # Cross-built MinGW PE (niubash#999): a PE has no ELF dynamic
        # symbol table, so `nm -D` finds nothing. Read the PE export
        # table with the MinGW objdump when it is available, restricted
        # to the export names so the audit sees exactly what a plugin
        # would resolve.
        if [ "$(head -c 2 "$binary" | od -An -tx1 | tr -d ' \n')" = "4d5a" ]; then
            if command -v x86_64-w64-mingw32-objdump >/dev/null 2>&1; then
                # binutils 2.45 (what current Ubuntu runners ship) changed this
                # dump: the table header gained a `-- Ordinal Base N` suffix, the
                # printer added an `Ordinal   Hint Name` column row, and every
                # entry grew a `+base[ N]` column -- `[   0] name` became
                # `[   0] +base[   1]  0000 name`, so the name is no longer
                # field 3. `$NF` is the name in both layouts, and ending the
                # table only on a non-indented line keeps the new (indented)
                # column-header row from being mistaken for the end.
                listing=$(x86_64-w64-mingw32-objdump -p "$binary" |
                    awk '/\[Ordinal\/Name Pointer\] Table/{flag=1;next} flag && /^[[:space:]]*\[/{print $NF;next} flag && !/^[[:space:]]/{exit}')
                pe_exports=$(printf '%s\n' "$listing" | awk 'NF' | wc -l | tr -d ' ')
            else
                echo "SKIP: $binary is a Windows PE but x86_64-w64-mingw32-objdump is not on PATH; install gcc-mingw-w64-x86-64 to audit $binary" >&2
                exit 0
            fi
        elif command -v nm >/dev/null 2>&1 &&
            listing=$(nm -D --defined-only "$binary" 2>/dev/null); then
            :
        else
            listing=$(readelf --dyn-syms --wide "$binary")
        fi
        ;;
esac

tmp=$(mktemp -d "${TMPDIR:-/tmp}/niu-readline-abi.XXXXXX") || {
    echo "error: cannot create a temporary directory (set TMPDIR)" >&2
    exit 2
}
trap 'rm -rf "$tmp"' EXIT HUP INT TERM

# Normalize to one bare name per line: nm/readelf/dumpbin all print the name
# as one whitespace-separated token; strip the Mach-O leading underscore and
# any ELF @VERSION suffix. Compare exactly so `rl_library_version` cannot
# match a longer name by substring.
printf '%s\n' "$listing" |
    tr ' \t' '\n\n' |
    sed -e 's/^_//' -e 's/@.*$//' |
    grep -E '^[A-Za-z_][A-Za-z0-9_]*$' |
    sort -u >"$tmp/have" || true

printf '%s\n' "$wanted" | awk 'NF' | sort -u >"$tmp/want"
missing=$(comm -23 "$tmp/want" "$tmp/have")
count=$(printf '%s\n' "$missing" | awk 'NF' | wc -l | tr -d ' ')

if [ -n "$missing" ]; then
    printf 'MISSING (%s of %s, %s):\n%s\n' "$count" "$total" "$binary" "$missing" >&2
    exit 1
fi

# niubash#999: a PE export ordinal is 16 bits. The total export count
# must stay below 65535 or the MinGW link dies with
# `export ordinal too large`.
if [ -n "${pe_exports:-}" ] && [ "$pe_exports" -ge 65535 ]; then
    echo "error: $binary exports $pe_exports symbols, at or above the PE 16-bit export-ordinal limit (65535); the MinGW link cannot represent them (niubash#999)" >&2
    exit 1
fi

if [ -n "${pe_exports:-}" ]; then
    echo "ok: $total readline ABI symbols exported from $binary ($pe_exports total PE exports)"
else
    echo "ok: $total readline ABI symbols exported from $binary"
fi
exit 0
