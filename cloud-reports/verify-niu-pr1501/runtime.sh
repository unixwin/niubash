#!/bin/sh
# From the root of either niubash tree. Pass a fresh results directory.
set -eu
out=${1:?usage: runtime.sh output-dir}
mkdir -p "$out"
export CARGO_PROFILE_DEV_OPT_LEVEL=1 CARGO_PROFILE_DEV_DEBUG=0
export RUST_TEST_THREADS=1
git rev-parse HEAD > "$out/revision"
cargo test --locked -p niubash-runtime --lib --no-run
for filter in completion::gnu_menu::tests:: repl::tests:: all; do
    case "$filter" in
        all) set -- ;;
        *) set -- "$filter" ;;
    esac
    log="$out/$filter.log"
    rc=0
    cargo test --locked -p niubash-runtime --lib -- "$@" > "$log" 2>&1 || rc=$?
    if ! grep -E '^test result: (ok|FAILED)\.' "$log" || grep -q '^running 0 tests$' "$log"; then
        tail -20 "$log"
        exit 1
    fi
    echo "$filter exit $rc"
    # Tests that write to the terminal can split libtest's per-test status line.
    # Take the names from its final failure summary and cross-check the count.
    awk '/^failures:$/ {in_list=1; next}
         in_list && /^    [^ ]+::[^ ]+$/ {print $1}
         /^test result:/ {in_list=0}' "$log" | sort -u > "$out/$filter.failed"
    failed=$(sed -n 's/^test result: .*; \([0-9][0-9]*\) failed;.*/\1/p' "$log")
    test "$(wc -l < "$out/$filter.failed")" -eq "$failed"
    cat "$out/$filter.failed"
done
