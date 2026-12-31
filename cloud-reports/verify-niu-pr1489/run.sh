#!/bin/sh
# From the niubash repo, after fetching the revisions cited in the report:
# sh cloud-reports/verify-niu-pr1489/run.sh <new-scratch-dir> <rubash-repo>
# Requires Python 3 + PyYAML, Rust incl. x86_64-pc-windows-msvc, and
# Zig 0.14.1 on PATH for the C/assembler dependencies of the cross-check.
set -eu
repo=$(git rev-parse --show-toplevel)
scripts="$repo/cloud-reports/verify-niu-pr1489"
out=$(realpath -m "$1")
rubash=$(realpath "$2")
mkdir "$out"
unset CARGO_TARGET_DIR
export NIU_NO_ICON=1 NIU_INTERACTIVE_TESTS=1 CARGO_INCREMENTAL=0
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
head=7aff32848446e4c70259bcc2a94b06cd7387816e
main=9432a81c366baecc0e9d732aca37cac77cfb7b69
testfile=tests/issue1391_1479_engine.rs

# Rust checks the MSVC target, while psm/stacker need Windows COFF and headers.
# cc-rs auto-adds a Rust-style target triple that Zig's cc does not accept.
cat > "$out/clang" <<'CC'
#!/bin/bash
args=()
for arg in "$@"; do
    if [[ "$arg" != "--target=x86_64-pc-windows-msvc" ]]; then args+=("$arg"); fi
done
exec zig cc -target x86_64-windows-gnu "${args[@]}"
CC
printf '%s\n' '#!/bin/sh' 'exec zig ar "$@"' > "$out/llvm-ar"
chmod +x "$out/clang" "$out/llvm-ar"
export ZIG_GLOBAL_CACHE_DIR="$out/zig-cache"
export CC_x86_64_pc_windows_msvc="$out/clang" AR_x86_64_pc_windows_msvc="$out/llvm-ar"

verify_tree() (
    name=$1
    dir="$out/$name"
    mkdir "$dir"
    git -C "$repo" worktree add --detach "$dir/niubash" "$2"
    cd "$dir/niubash"
    pin=$(python3 -c 'import json; print(json.load(open("scripts/release/rubash-pin.json"))["rubash_rev"])')
    if [ "$name" = head ]; then
        python3 scripts/release/verify-rubash-pin.py --fetch-into ../rubash
    else
        git -C "$rubash" worktree add --detach "$dir/rubash" "${3:-$pin}"
    fi
    if [ "$name" = main ] || [ "$name" = head ]; then
        python3 scripts/release/verify-rubash-pin.py
        python3 "$scripts/checkout.py" . "$dir/ci" > "$dir/checkout.json"
    fi
    cargo build --locked --bin niu
    target/debug/niu --version > "$dir/version.log"
    cat "$dir/version.log"
    python3 "$scripts/probes.py" target/debug/niu > "$dir/probes.json" ||
        { test -s "$dir/probes.json" && echo "$name has probe mismatches"; }
    if [ "$name" = old ] || [ "$name" = uptake ]; then
        python3 "$scripts/control-tests.py" "$out/main/niubash" "$out/head/niubash" . \
          > "$dir/host-tests.log" 2>&1 || echo "$name control tests returned nonzero"
        tail -n 10 "$dir/host-tests.log"
        exit
    fi
    if [ "$name" = main ]; then
        test ! -e "$testfile"
        git show "$head:$testfile" > "$testfile"
    fi
    test "$(git hash-object "$testfile")" = "$(git rev-parse "$head:$testfile")"
    cargo test --locked --test issue1391_1479_engine -- --nocapture > "$dir/host-tests.log" 2>&1 ||
        echo "$name host test command failed"
    for filter in console_guard::platform::tests:: console_guard::; do
        cargo test --locked -p niubash-runtime --lib -- "$filter" --nocapture
    done
    if ! cargo check --locked --target x86_64-pc-windows-msvc --workspace --tests > "$dir/cross-msvc.log" 2>&1; then
        cat "$dir/cross-msvc.log"
        grep -qF "console_guard/platform/../../console_guard_tests.rs" "$dir/cross-msvc.log" || exit 1
        # Linux must be able to traverse the components before ../..
        mkdir -p crates/niubash-runtime/src/console_guard/platform
        cargo check --locked --target x86_64-pc-windows-msvc --workspace --tests
    fi
    tail -n 10 "$dir/host-tests.log"
)

verify_tree main "$main"
verify_tree head "$head"
cmp "$out/main/probes.json" "$out/head/probes.json" || echo 'Probe results differ'
# Historical controls use the two lockfile revisions and the actual engine
# commits from the description. Their host sources are identical.
verify_tree old 98d442855eeab55e30b90f1dd22e1428e1e751d6 83db5d8587549a0a6efec1c15e0ab5c5b300298b
verify_tree uptake df8d18203be417f8569f38c0205b295af2ad12d8 bc2778fede358793786e4065b708167a92ec2d95
