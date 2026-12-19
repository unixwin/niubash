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
#     or explicit file paths passed on the command line.
#   - In `--all` mode, tries per-crate `cargo fmt -p <crate>` first and falls back to
#     per-file `rustfmt --edition 2021` if `cargo fmt` fails (for example when the
#     sibling `../rubash` checkout is unavailable).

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

REPO_ROOT="$(git rev-parse --show-toplevel 2>/dev/null || pwd)"

collect_changed_files() {
    local -a candidates=()
    if [[ -n "$BASE_REF" ]]; then
        while IFS= read -r f; do
            [[ -n "$f" ]] && candidates+=("$f")
        done < <(git -C "$REPO_ROOT" diff --name-only --diff-filter=ACMR "${BASE_REF}...HEAD" -- '*.rs' 2>/dev/null || true)
    else
        while IFS= read -r f; do
            [[ -n "$f" ]] && candidates+=("$f")
        done < <(git -C "$REPO_ROOT" diff --name-only --diff-filter=ACMR HEAD -- '*.rs' 2>/dev/null || true)
        while IFS= read -r f; do
            [[ -n "$f" ]] && candidates+=("$f")
        done < <(git -C "$REPO_ROOT" ls-files --others --exclude-standard -- '*.rs' 2>/dev/null || true)
    fi
    if [[ ${#candidates[@]} -gt 0 ]]; then
        printf '%s\n' "${candidates[@]}" | sort -u
    fi
}

collect_all_segment_files() {
    local segment="$1"
    if [[ "$segment" == "niubash-runtime" ]]; then
        git -C "$REPO_ROOT" ls-files -- 'crates/niubash-runtime/*.rs' 'crates/niubash-runtime/**/*.rs'
    else
        git -C "$REPO_ROOT" ls-files -- '*.rs' | grep -v '^crates/niubash-runtime/' || true
    fi
}

classify_segment() {
    local path="$1"
    local rel="$path"
    if [[ "$rel" == "$REPO_ROOT/"* ]]; then
        rel="${rel#"$REPO_ROOT/"}"
    elif [[ "$rel" == "$PWD/"* ]]; then
        rel="${rel#"$PWD/"}"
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
    local drift=0
    local checked=0

    for f in "${files[@]}"; do
        local full="$f"
        if [[ "$full" != /* ]]; then
            full="$REPO_ROOT/$full"
        fi
        [[ -f "$full" ]] || continue
        checked=$((checked + 1))
        if [[ "$MODE" == "check" ]]; then
            if ! rustfmt --edition "$EDITION" --check "$full"; then
                drift=1
            fi
        else
            rustfmt --edition "$EDITION" "$full"
        fi
    done

    echo "fmt-segmented [$segment]: mode=$MODE method=rustfmt-per-file files=$checked status=$([[ $drift -eq 0 ]] && echo ok || echo drift)"
    return "$drift"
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
            # If cargo fmt ran rustfmt and reported formatting diffs, honor that result.
            if grep -q '^Diff in ' <<<"$out"; then
                printf '%s\n' "$out"
                echo "fmt-segmented [$segment]: mode=$MODE method=cargo-fmt status=drift"
                return 1
            fi
            # Otherwise cargo metadata / workspace resolution failed -> fall back per-file.
            echo "fmt-segmented [$segment]: cargo fmt unavailable (exit $rc), falling back to per-file rustfmt" >&2
        fi
    fi

    local -a files=()
    while IFS= read -r f; do
        [[ -n "$f" ]] && files+=("$f")
    done < <(collect_all_segment_files "$segment")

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
        [[ "$f" == *.rs ]] && TARGET_FILES+=("$f")
    done
else
    while IFS= read -r f; do
        [[ -n "$f" ]] && TARGET_FILES+=("$f")
    done < <(collect_changed_files)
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
