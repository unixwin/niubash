#!/usr/bin/env bash
# From the report branch, run: bash cloud-reports/verify-niu-pr1505/run.sh FRESH_DIRECTORY
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(git -C "$here" rev-parse --show-toplevel)
mkdir -p "$1"
out=$(cd "$1" && pwd)
export CARGO_PROFILE_DEV_DEBUG=0 RUST_TEST_THREADS=1 CARGO_TERM_COLOR=never
unset CARGO_TARGET_DIR
main=9432a81c366baecc0e9d732aca37cac77cfb7b69
head=40ecfb45b141e985438785b9ff0995827712b43a
base=$(git -C "$repo" merge-base "$main" "$head")
# Last first-parent Rubash commit at PR authoring time, compatible with the
# workspace graph in the 1.5.9 lock. Keep the release-pin failure as evidence.
contemporary=e77e5d26e56c72c0155c6dfc622aa165dfa3f201
stage() {
    local name=$1 rev=$2 dest="$out/$1" pin
    mkdir -p "$dest"
    git -C "$repo" worktree add --quiet --detach "$dest/niubash" "$rev"
    pin=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["rubash_rev"])' \
        "$dest/niubash/scripts/release/rubash-pin.json")
    git -C "$repo/../rubash" worktree add --quiet --detach "$dest/rubash" "$pin"
    git -C "$dest/niubash" rev-parse HEAD > "$dest/revisions"
    git -C "$dest/rubash" rev-parse HEAD >> "$dest/revisions"
}
build() {
    if [[ $name != main && ! -d "$dest/rubash-release" ]]; then
        record release cargo build --workspace --locked && {
            echo "Unexpected release-pin success. Recheck the dependency graph." >&2
            return 1
        }
        grep -Fq "cannot update the lock file" "$dest/release.log"
        git -C "$repo/../rubash" worktree move "$dest/rubash" "$dest/rubash-release"
        git -C "$repo/../rubash" worktree add --quiet --detach "$dest/rubash" "$contemporary"
        git -C "$dest/rubash" rev-parse HEAD >> "$dest/revisions"
    fi
    record build cargo build --workspace --locked
}
record() {
    local label=$1 rc=0
    shift
    echo "$name $label  $*"
    "$@" > "$dest/$label.log" 2>&1 || rc=$?
    echo "$rc" > "$dest/$label.rc"
    tail -n 6 "$dest/$label.log"
    return "$rc"
}
run_stage() (
    local name=$1 dest="$out/$1"
    cd "$dest/niubash"
    case "$2" in
        build) build ;;
        test) record tests cargo test -p niubash-runtime --locked --no-fail-fast || test "$?" = 101 ;;
        windows) record windows cargo check --locked --workspace --tests --target x86_64-pc-windows-msvc ;;
        probes) python3 "$here/probes.py" "$dest" ;;
        *) exit 2 ;;
    esac
)
if [[ $# == 3 ]]; then
    case "$2" in main|base|head) ;; *) exit 2 ;; esac
    if [[ "$3" == checkout ]]; then stage "$2" "${!2}"; else run_stage "$2" "$3"; fi
    exit
fi
for label in main head base; do
    stage "$label" "${!label}"
    for step in build probes test windows; do run_stage "$label" "$step"; done
done
python3 "$here/compare.py" "$out"
