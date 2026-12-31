#!/bin/sh
# Reopen an isolated crate made by wine-console.sh with the same Cargo settings.
# Main is expected to exit 101 here. The two corrected assertions exit 0.
set -eu
source_dir=$(dirname "$(realpath "$0")")
cd "$1"
export CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 WINEDEBUG=-all WINEARCH=win64
x86_64-w64-mingw32-gcc -Wall "$source_dir/raw-parent.c" -o raw-parent.exe
cargo test --offline --target x86_64-pc-windows-gnu --lib --no-run \
    --message-format=json > artifacts.json
exe=$(sed -n 's/.*"executable":"\([^"]*\.exe\)".*/\1/p' artifacts.json)
test -f "$exe"
exec wine ./raw-parent.exe "Z:$exe"
