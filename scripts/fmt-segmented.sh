#!/usr/bin/env bash
# Segmented rustfmt wrapper for unixwin/niubash (niubash#894 Rule 5).
#
# Workspace segments:
#   - niubash          (root crate: src/, tests/, benches/, examples/, build.rs)
#   - niubash-runtime  (crates/niubash-runtime/)
#
# Rules:
#   - Never runs blind repo-wide `cargo fmt` writes.
#   - `--check` (default) is strictly read-only and never modifies files on disk.
#   - By default targets only changed `.rs` files (git diff vs HEAD or `--base <ref>`),
#     or explicit file paths passed on the command line (resolved from invocation cwd).
#   - Per-file formatting feeds each file via stdin (`rustfmt --emit stdout < file`)
#     so stable rustfmt never follows or rewrites unselected out-of-line `mod` children.
#   - In `--all` mode, tries per-crate `cargo fmt -p <crate>` first and falls back to
#     per-file rustfmt if `cargo fmt` fails (for example when `../rubash` is absent).

set -euo pipefail

MODE="check"
ALL_FILES=0
BASE_REF=""
EDITION="${RUSTFMT_EDITION:-2021}"
EXPLICIT_FILES=()

usage() {
    cat <<'EOF'
Usage: scripts/fmt-segmented.sh [--check | --write] [--all | --base <git-ref>] [--] [files...]

Options:
  --check           Report formatting drift without modifying any files (default).
  --write           Format only the targeted .rs files in place.
  --all             Target every tracked .rs file across both workspace crate segments.
  --base <git-ref>  Target .rs files changed relative to <git-ref> (e.g. origin/main).
  -h, --help        Show this help message.
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --check)
            MODE="check"
            shift
            ;;
        --write)
            MODE="write"
            shift
            ;;
        --all)
            ALL_FILES=1
            shift
            ;;
        --base)
            if [[ $# -lt 2 ]]; then
                echo "fmt-segmented: --base requires a git ref argument" >&2
                exit 2
            fi
            BASE_REF="$2"
            shift 2
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        --)
            shift
            while [[ $# -gt 0 ]]; do
                EXPLICIT_FILES+=("$1")
                shift
            done
            ;;
        -*)
            echo "fmt-segmented: unknown option: $1" >&2
            usage >&2
            exit 2
            ;;
        *)
            EXPLICIT_FILES+=("$1")
            shift
            ;;
    esac
done

if ! command -v rustfmt >/dev/null 2>&1; then
    echo "fmt-segmented: rustfmt not found in PATH" >&2
    exit 2
fi

CALLER_PWD="$(pwd)"
REPO_ROOT="$(git rev-parse --show-toplevel 2>/dev/null || pwd)"
REPO_ROOT_REAL="$(cd "$REPO_ROOT" && pwd -P)"

collect_changed_files_nul() {
    if [[ -n "$BASE_REF" ]]; then
        if ! git -C "$REPO_ROOT" rev-parse --verify --quiet "${BASE_REF}^{commit}" >/dev/null; then
            echo "fmt-segmented: invalid --base ref: $BASE_REF" >&2
            return 2
        fi
        git -C "$REPO_ROOT" diff -z --name-only --diff-filter=ACMR "${BASE_REF}...HEAD" -- '*.rs'
    else
        {
            git -C "$REPO_ROOT" diff -z --name-only --diff-filter=ACMR HEAD -- '*.rs' &&
                git -C "$REPO_ROOT" ls-files -z --others --exclude-standard -- '*.rs'
        } | sort -zu
    fi
}

collect_all_segment_files_nul() {
    local segment="$1"
    if [[ "$segment" == "niubash-runtime" ]]; then
        git -C "$REPO_ROOT" ls-files -z -- 'crates/niubash-runtime/*.rs' 'crates/niubash-runtime/**/*.rs'
    else
        local ls_tmp=""
        ls_tmp="$(mktemp)"
        if ! git -C "$REPO_ROOT" ls-files -z -- '*.rs' > "$ls_tmp"; then
            rm -f "$ls_tmp"
            return 2
        fi
        local f
        while IFS= read -r -d '' f; do
            if [[ "$f" != crates/niubash-runtime/* && "$f" != vendor/* ]]; then
                printf '%s\0' "$f"
            fi
        done < "$ls_tmp"
        rm -f "$ls_tmp"
    fi
}

classify_segment() {
    local path="$1"
    local rel="$path"
    if [[ "$rel" == "$REPO_ROOT/"* ]]; then
        rel="${rel#"$REPO_ROOT/"}"
    elif [[ "$rel" == "$REPO_ROOT_REAL/"* ]]; then
        rel="${rel#"$REPO_ROOT_REAL/"}"
    elif [[ "$rel" == "$CALLER_PWD/"* ]]; then
        rel="${rel#"$CALLER_PWD/"}"
    fi
    if [[ "$rel" == crates/niubash-runtime/* || "$rel" == */crates/niubash-runtime/* ]]; then
        echo "niubash-runtime"
    else
        echo "niubash"
    fi
}

run_per_file_rustfmt() {
    local segment="$1"
    shift
    local -a files=("$@")
    local status_rc=0
    local checked=0
    local tmp_out=""
    tmp_out="$(mktemp)"

    for full in "${files[@]}"; do
        if [[ ! -f "$full" ]]; then
            echo "fmt-segmented [$segment]: missing file: $full" >&2
            rm -f "$tmp_out"
            return 2
        fi
        checked=$((checked + 1))

        # Feed via stdin so stable rustfmt formats only this single file and
        # never follows or modifies unselected out-of-line `mod` child files.
        if ! rustfmt --edition "$EDITION" --emit stdout < "$full" > "$tmp_out"; then
            echo "fmt-segmented [$segment]: rustfmt failed on $full" >&2
            status_rc=1
            continue
        fi

        if ! cmp -s "$full" "$tmp_out"; then
            if [[ "$MODE" == "check" ]]; then
                echo "Diff in $full:"
                diff -u "$full" "$tmp_out" || true
                status_rc=1
            else
                local target="$full"
                if [[ -L "$full" ]]; then
                    if ! command -v realpath >/dev/null 2>&1; then
                        echo "fmt-segmented [$segment]: realpath unavailable for symlink $full" >&2
                        status_rc=1
                        continue
                    fi
                    # Preserve any trailing newlines in the resolved pathname by
                    # appending a sentinel and stripping only realpath's final
                    # newline plus the sentinel.
                    local resolved=""
                    if ! resolved="$(realpath -- "$full" && printf x)"; then
                        echo "fmt-segmented [$segment]: failed to resolve symlink $full" >&2
                        status_rc=1
                        continue
                    fi
                    target="${resolved%$'\nx'}"
                fi
                # Pure parameter expansion preserves trailing newlines in
                # directory names (unlike `$(dirname ...)`).
                local target_dir=""
                case "$target" in
                    */*)
                        target_dir="${target%/*}"
                        [[ -z "$target_dir" ]] && target_dir="/"
                        ;;
                    *)
                        target_dir="."
                        ;;
                esac
                local stage_tmp=""
                if ! stage_tmp="$(mktemp "${target_dir}/.fmt-segmented.XXXXXX")"; then
                    echo "fmt-segmented [$segment]: failed to create temp file in $target_dir" >&2
                    status_rc=1
                else
                    if ! chmod --reference="$target" "$stage_tmp" || ! cp "$tmp_out" "$stage_tmp" || ! mv -f "$stage_tmp" "$target"; then
                        rm -f "$stage_tmp"
                        echo "fmt-segmented [$segment]: failed to write $full" >&2
                        status_rc=1
                    fi
                fi
            fi
        fi
    done

    rm -f "$tmp_out"
    echo "fmt-segmented [$segment]: mode=$MODE method=rustfmt-per-file files=$checked status=$([[ $status_rc -eq 0 ]] && echo ok || echo drift)"
    return "$status_rc"
}

run_segment_all() {
    local segment="$1"
    local -a cargo_args=(-p "$segment")
    if [[ "$MODE" == "check" ]]; then
        cargo_args+=(-- --check)
    fi

    if command -v cargo >/dev/null 2>&1; then
        local out=""
        local rc=0
        if out="$(cd "$REPO_ROOT" && cargo fmt "${cargo_args[@]}" 2>&1)"; then
            echo "fmt-segmented [$segment]: mode=$MODE method=cargo-fmt status=ok"
            return 0
        else
            rc=$?
            if grep -q '^Diff in ' <<<"$out"; then
                printf '%s\n' "$out"
                echo "fmt-segmented [$segment]: mode=$MODE method=cargo-fmt status=drift"
                return 1
            fi
            echo "fmt-segmented [$segment]: cargo fmt unavailable (exit $rc), falling back to per-file rustfmt" >&2
        fi
    fi

    local seg_list=""
    seg_list="$(mktemp)"
    if ! collect_all_segment_files_nul "$segment" > "$seg_list"; then
        rm -f "$seg_list"
        echo "fmt-segmented [$segment]: failed to list segment files" >&2
        return 2
    fi
    local -a files=()
    local f
    while IFS= read -r -d '' f; do
        [[ -n "$f" ]] && files+=("$REPO_ROOT/$f")
    done < "$seg_list"
    rm -f "$seg_list"

    if [[ ${#files[@]} -eq 0 ]]; then
        echo "fmt-segmented [$segment]: mode=$MODE method=rustfmt-per-file files=0 status=ok"
        return 0
    fi
    run_per_file_rustfmt "$segment" "${files[@]}"
}

OVERALL=0

if [[ $ALL_FILES -eq 1 && ${#EXPLICIT_FILES[@]} -eq 0 ]]; then
    for seg in niubash niubash-runtime; do
        if ! run_segment_all "$seg"; then
            OVERALL=1
        fi
    done
    exit "$OVERALL"
fi

TARGET_FILES=()
if [[ ${#EXPLICIT_FILES[@]} -gt 0 ]]; then
    for f in "${EXPLICIT_FILES[@]}"; do
        if [[ ! -f "$f" ]]; then
            echo "fmt-segmented: target file not found: $f" >&2
            exit 2
        fi
        if [[ "$f" == /* ]]; then
            resolved="$f"
        else
            resolved="$(CDPATH= cd -- "$(dirname -- "$f")" && pwd -P)/$(basename -- "$f")"
        fi
        if [[ "$resolved" == *.rs ]]; then
            TARGET_FILES+=("$resolved")
        fi
    done
else
    TMP_LIST="$(mktemp)"
    trap 'rm -f "$TMP_LIST"' EXIT
    if ! collect_changed_files_nul > "$TMP_LIST"; then
        exit 2
    fi
    while IFS= read -r -d '' f; do
        [[ -n "$f" ]] && TARGET_FILES+=("$REPO_ROOT/$f")
    done < "$TMP_LIST"
fi

if [[ ${#TARGET_FILES[@]} -eq 0 ]]; then
    echo "fmt-segmented: no changed .rs files to $MODE"
    exit 0
fi

ROOT_FILES=()
RUNTIME_FILES=()
for f in "${TARGET_FILES[@]}"; do
    if [[ "$(classify_segment "$f")" == "niubash-runtime" ]]; then
        RUNTIME_FILES+=("$f")
    else
        ROOT_FILES+=("$f")
    fi
done

if [[ ${#ROOT_FILES[@]} -gt 0 ]]; then
    if ! run_per_file_rustfmt "niubash" "${ROOT_FILES[@]}"; then
        OVERALL=1
    fi
fi

if [[ ${#RUNTIME_FILES[@]} -gt 0 ]]; then
    if ! run_per_file_rustfmt "niubash-runtime" "${RUNTIME_FILES[@]}"; then
        OVERALL=1
    fi
fi

exit "$OVERALL"
