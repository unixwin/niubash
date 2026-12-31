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
        focused) record focused cargo test --locked -p niubash-runtime --lib winuxcmd:: || test "$?" = 101 ;;
        windows)
            # psm and stacker require an assembler and Windows headers even for check.
            export CARGO_TARGET_DIR="$dest/windows-target"
            local zig="$out/cross/ziglang/zig"
            if [[ -x $zig ]]; then
                export ZIG_GLOBAL_CACHE_DIR="$out/zig-cache"
                # cc-rs asks clang for a Rust triple. Zig omits the PC vendor.
                export ZIG="$zig"
                cat > "$dest/zig-cc" <<'END'
#!/usr/bin/env bash
exec "$ZIG" cc -target x86_64-windows-gnu "${@/--target=x86_64-pc-windows-gnu/--target=x86_64-windows-gnu}"
END
                printf '%s\n' '#!/usr/bin/env bash' 'exec "$ZIG" ar "$@"' > "$dest/zig-ar"
                chmod +x "$dest/zig-cc" "$dest/zig-ar"
                export CC_x86_64_pc_windows_gnu="$dest/zig-cc"
                export AR_x86_64_pc_windows_gnu="$dest/zig-ar"
            fi
            local cmd=(cargo check --locked -p niubash-runtime --tests --target x86_64-pc-windows-gnu)
            local subdir=crates/niubash-runtime/src/console_guard/platform
            if [[ ! -d $subdir && ! -f "$dest/windows-initial.rc" ]]; then
                if ! record windows-initial "${cmd[@]}"; then
                    grep -Fq 'console_guard/platform/../../console_guard_tests.rs' "$dest/windows-initial.log"
                fi
            fi
            # Linux requires the intermediate directories to traverse the two ".." components.
            mkdir -p "$subdir"
            record windows "${cmd[@]}" ;;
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
    for step in build probes test focused windows; do run_stage "$label" "$step"; done
done
python3 "$here/compare.py" "$out"
