#!/bin/sh
# From the niubash root on the report branch, with Rust and Python 3.10+ on PATH.
# Keep the worktree and raw logs available for inspection.
set -eu
scripts="$PWD/cloud-reports/verify-niu-pr1510"
main=9432a81c366baecc0e9d732aca37cac77cfb7b69
head=d0eb0fb77f7cda28a9c26a5c35aa4cf2f1e60952
git fetch origin pull/1510/head
if [ "$(git rev-parse FETCH_HEAD)" != "$head" ]; then
    echo "PR ref changed, replaying the recorded head $head" >&2
fi
git diff --check "$main...$head"
git diff --stat "$main...$head"
# The sibling directory keeps the workspace's ../rubash patch intact.
tree=$(mktemp -d "$PWD/../verify-1510.XXXXXXXX")
git worktree add --detach "$tree" "$main"
cd "$tree"
unset CARGO_TARGET_DIR
out="$PWD/target/verify-1510"
printf 'Raw results will be in %s\n' "$out"
mkdir -p "$out/base"
git archive "$(git merge-base "$main" "$head")" src crates tests scripts/count_code_size.py > "$out/base.tar"
tar -xf "$out/base.tar" -C "$out/base"
python3 "$out/base/scripts/count_code_size.py"
for side in main pr
do
    if [ "$side" = pr ]; then
        git switch --detach "$head"
    fi
    git status --short --branch
    cargo build --locked
    cargo fmt --check -p niubash
    bash scripts/fmt-segmented.sh --check -- crates/niubash-runtime/src/setup_wizard_rc*.rs
    sh scripts/check-rename-clean.sh
    python3 "$scripts/layout.py" "$out/$side"
    python3 scripts/count_code_size.py --threshold 0 --json > "$out/$side/census.json"
    python3 "$scripts/cli.py" "$out/$side"
    sh "$scripts/tests.sh" "$out/$side"
    if [ "$side" = pr ]; then
        python3 -B "$scripts/repeat.py" "$out/pr"
    fi
    if [ -f .niubash_history ]; then
        mv .niubash_history "$out/$side/"
    fi
done
git switch --detach "$main"
python3 -B "$scripts/repeat.py" "$out/main"
python3 -B "$scripts/compare.py" "$out/main" "$out/pr"
