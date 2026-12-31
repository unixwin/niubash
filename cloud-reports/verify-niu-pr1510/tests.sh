#!/bin/sh
# Run from the clean checkout under test. Keep a log even if a suite fails.
set -eu
out=${1:?provide a results directory}
mkdir -p "$out"
export RUST_TEST_THREADS=1 CARGO_TERM_COLOR=never
record() {
    label=$1
    shift
    status=0
    "$@" >"$out/$label.log" 2>&1 || status=$?
    printf '%s\n' "$status" >"$out/$label.exit"
    printf '%s (exit %s) ' "$label" "$status"
    grep '^test result:' "$out/$label.log" || tail -5 "$out/$label.log"
}
record runtime cargo test --locked -p niubash-runtime --lib
record wizard cargo test --locked -p niubash-runtime --lib setup_wizard::
for suite in issue195_setup_help_plain issue531_backup_retention rc_readonly_loader startup_files
do
    record "$suite" cargo test --locked --test "$suite"
done
