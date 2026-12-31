#!/bin/sh
# Run from a Linux terminal with the Windows GNU Rust target, MinGW-w64 and Wine.
# Keep all three module source files intact. The isolated crate avoids linking
# the unrelated shell. Use a fresh output path and preserve the original lock.
set -eu
tree=$(realpath "$1")
out=$(realpath -m "$2")
mkdir "$out"
# On a Linux filesystem rustc must traverse these components before ../..
mkdir -p "$out/src/console_guard/platform"
for file in console_guard.rs console_guard_tests.rs console_guard_windows.rs; do
    cp "$tree/crates/niubash-runtime/src/$file" "$out/src/"
    cmp "$tree/crates/niubash-runtime/src/$file" "$out/src/$file"
done
cp "$tree/Cargo.lock" "$out/"
cd "$out"
printf 'pub mod console_guard;\n' > src/lib.rs
cat > Cargo.toml <<EOF
[package]
name = "console-check"
version = "0.0.0"
edition = "2021"

[dependencies]
crossterm29 = { package = "crossterm", path = "$tree/vendor/crossterm-0.29.0", default-features = false, features = ["windows", "events"] }
EOF
grep -E '^(windows-sys|crossterm) = ' "$tree/crates/niubash-runtime/Cargo.toml" >> Cargo.toml
# Cargo prunes the copied lock to the standalone crate's dependency graph.
export CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUNNER=wine
export WINEDEBUG=-all WINEARCH=win64
cargo test --offline --target x86_64-pc-windows-gnu --lib -- \
    console_guard::platform::tests:: --test-threads=1 --nocapture
