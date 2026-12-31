#!/usr/bin/env bash
# Run inside the verification checkout, with a sibling Rubash repository.
# Scratch worktrees and raw logs remain available for inspection.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
P="$PWD/cloud-reports/verify-niu-pr1485"
D="$(mktemp -d "$PWD/../verify1485.XXXXXXXX")"
D="$(cd "$D" && pwd)"
printf 'Scratch directory %s\n' "$D"

main=9432a81c366baecc0e9d732aca37cac77cfb7b69
head=a0261e60225d82568a674a80c7e8a324d851dcd3
base=7e8e7b293a566866696be686c987403d89f90495
fixture=9c465866b7d849378369ef700cbe2965aa9691e3
git fetch origin pull/1485/head
git fetch origin main
test "$(git merge-base "$main" "$head")" = "$base"
git diff --check "$base" "$head"
git diff --numstat "$base" "$head"
git diff --exit-code "$base" "$head" -- . ':(exclude)*.md'
git worktree add --detach "$D/main/niubash" "$main"
git worktree add --detach "$D/head/niubash" "$head"
git worktree add --detach "$D/head/control" "$base"
git diff "$base" "$head" | git -C "$D/main/niubash" apply --check

mirror=https://github.com/caomengxuan666/bash-source-mirror.git
git clone --no-hardlinks --no-checkout ../rubash/third_party/bash "$D/bash"
git -C "$D/bash" checkout --detach "$fixture"
git -C "$D/bash" fetch --depth=1 "$mirror" b460816602167718f78a6233164e8875f49b75b2
git clone --no-hardlinks "$D/bash" "$D/configured"
(cd "$D/configured" && ./configure && make -o configure version.h)
for tree in "$D/bash" "$D/configured"; do
  test "$(git -C "$tree" rev-parse HEAD)" = "$fixture"
  git -C "$tree" diff --exit-code HEAD -- tests/
  for h in recho zecho printenv xcase; do
    gcc -O1 -o "$tree/tests/$h" "$tree/support/$h.c"
  done
done

for side in main head; do
  pin="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["rubash_rev"])' \
    "$D/$side/niubash/scripts/release/rubash-pin.json")"
  git -C ../rubash worktree add --detach "$D/$side/rubash" "$pin"
  flags=()
  if [[ $side == head ]]; then flags+=(--require-map); fi
  (
    cd "$D/$side/niubash"
    cargo build --locked
    target/debug/niu --version
    python3 "$P/inventory.py" "$D/bash" "${flags[@]}" | tee ../inventory.txt
    python3 "$P/gate.py" "$D/bash" ../near
    # Keep tests and harness sequential so cargo cannot relink a running binary.
    python3 "$P/gate.py" "$D/bash" ../full --full
    if [[ $side == main ]]; then
      python3 "$P/gate.py" "$D/bash" ../recheck --runners \
        run-jobs run-lastpipe run-mapfile run-more-exp run-nameref
    fi
    python3 "$P/gate.py" "$D/configured" ../configured --runners run-glob-bracket run-heredoc
    sha256sum target/debug/niu > ../verified-hash.txt
    python3 "$P/gate.py" "$D/configured" ../verified --full
    sha256sum --check ../verified-hash.txt
    # Preserve a nonzero test status without dropping the other checkout.
    rc=0
    cargo test --locked --no-fail-fast --test issue993_git_bash_dropin \
      --test issue384_platform_support_docs_regressions --test host_contract \
      --test compat -- --include-ignored > ../tests.log 2>&1 || rc=$?
    printf '%s cargo test exit %s\n' "$side" "$rc"
    grep -E 'test result:|[.][.][.] FAILED|^error:' ../tests.log
    test "$(grep -c '^test result:' ../tests.log)" -eq 4
  )
done

(
  cd "$D/head/control"
  python3 scripts/count_code_size.py --json > ../base-size.json
  cargo build --locked
  target/debug/niu --version
  python3 "$P/gate.py" "$D/bash" ../control-first --runners run-arith run-complete run-dollars
  python3 "$P/gate.py" "$D/bash" ../control-next --runners run-exp-tests
  python3 "$P/gate.py" "$D/configured" ../control-array --runners run-invocation run-array
  python3 "$P/gate.py" "$D/configured" ../control-quote --runners run-nquote4 run-quotearray
  python3 "$P/gate.py" "$D/configured" ../control-env --runners run-varenv
)
python3 -B "$P/collect.py" "$D" "$D/evidence"
