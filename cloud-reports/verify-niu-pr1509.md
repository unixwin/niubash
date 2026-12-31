# Independent verification of [niubash #1509](https://github.com/unixwin/niubash/pull/1509)

**Verdict — PARTIAL.** The code is a byte-exact split with no observed regression. The PR description overstates what moved. Both pending-state statics remain in `readline_live.rs`, and the measured split is **573 → 398 + 176 lines**. The 11 runtime failures on the head also fail on current main, with the same assertions.

The actionable correction is to describe the eight functions and nested keymap include that moved, keep the statics out of the extraction list and update the lengths. The generated feature and bug-fix claims have no support in this diff.

## Scope and revisions

I read the PR description and the full two-file diff before probing. I fetched `main` and ran `git fetch origin pull/1509/head`. The fetched head matched the GitHub PR head. I tested the following detached checkouts and kept the verification branch separate.

| Revision | Commit | Use |
| --- | --- | --- |
| Current `origin/main` | `9432a81c366baecc0e9d732aca37cac77cfb7b69` | Pre-split baseline, build, probes and tests |
| PR head | `8e0499d9dc2d28d5c6396f6423698e1680c6f8c3` | Rebuild, same probes and tests |
| PR parent and merge base | `b06ef7a0ef9529e37a72bc4d1aafecfa152b8362` | Isolate the PR diff and count the PR-only change |

`git rev-list --left-right --count` showed 11 commits on the main side and 1 on the PR side. The parent and current main have identical `readline_live*.rs` files. Comparing the two tips alone would also pick up unrelated changes, including a plugin fixture change in `sources_tests.rs`. The PR itself modifies only `readline_live.rs` and adds `readline_live_pending.rs`. Its diff contains no test, manifest or lockfile changes.

## What moved

The original gap is structural. Key buffering, editing, line completion and callback state all occupied the same source file. The table gives measured physical lines and 1-based locations in `crates/niubash-runtime/src/`. **Live** denotes `readline_live.rs` and **pending** denotes `readline_live_pending.rs`.

| Probe | Current main | PR head |
| --- | --- | --- |
| Live file | 573 lines, 22,656 bytes | 398 lines, 15,425 bytes |
| Pending file | Absent | 176 lines, 7,269 bytes |
| `PENDING_RAW_BYTES` and `PENDING_META` | Live 385 and 392 | Live 385 and 392 |
| `reset_pending_key_state` | Live 395 | Pending 2 |
| `meta_pending_command` | Live 407 | Pending 14 |
| `flush_pending_raw_bytes` | Live 427 | Pending 34 |
| `apply_pending_key` | Live 460 | Pending 67 |
| `finish_accepted` and `finish_abandoned` | Live 538 and 548 | Pending 145 and 155 |
| `dispatch_state_begin` and `dispatch_state_end` | Live 561 and 565 | Pending 168 and 172 |
| Keymap inclusion | Live 569 | Live 394 includes pending, which includes the keymap at 176 |
| `begin_read`, `take_pending_input`, `take_done` | Live 289, 357, 369 | Live 289, 357, 369 |
| Test module path and declaration | Live 572–573 | Live 397–398 |

The PR body gives final lengths of 420 and 154. The head commit message gives 400 and 174. Both disagree with the measured 398 and 176. Both statics stayed in place. All four named functions moved, along with four additional functions and the keymap include. The generated release notes describe new editing features and fixes. The old source already contains that logic, and the patch changes no terminal-mode code.

### Line accounting and purity

* The repository's `scripts/count_code_size.py` measured 364 net lines in live on main and the parent, then 235 in live and 130 in pending. Across the repository, production Rust grew from 52,751 net lines on the parent to 52,752 on the head. The single added line is the include. Current main separately measured 52,756 net lines.
* The zero-context diff replaces live lines 394–569 with exactly `include!("readline_live_pending.rs");`. Git reports +1/−176 in live and +176/−0 in pending. `git diff --check` passed.
* [layout.py](verify-niu-pr1509/layout.py) extracted the deletions from the Git hunk. The raw line multisets had 176 entries with 133 distinct values. After trimming and discarding blank lines, each had 168 entries with 122 distinct values. Both comparisons found **0 missing and 0 extra** occurrences. This counts duplicates.
* The deleted block and new file also matched in byte order. Their SHA-256 was `e1ef5ec3300082335ec2f1e10a8be5810e2c9d43a4b7abb4fa697052e31cef32`. Substituting the new file for the one include reproduced the entire parent and current-main file byte for byte, SHA-256 `19d8837619cf00f63d4a3f6630e72d85fda84e33b4b0a89b93b22c749a3a2d23`.
* The nested keymap include resolves from the same directory. The keymap, its sync and dispatch includes, and the test file matched by hash. The moved block has no platform branches. It retains the existing unsafe readline mark calls. The runs below cover Linux only.

## Behavioral comparison

[probes.rs](verify-niu-pr1509/probes.rs) uses the actual public runtime functions and the same Ruline and readline ABI libraries Cargo built for each checkout. It seeds a fresh editor and records the buffer and byte cursor after every key. Both runs passed all 18 named cases. Each exited 0, wrote 0 bytes to stderr and wrote the same 1,289 bytes to stdout. The [exact trace](verify-niu-pr1509/evidence/observations.tsv) retains intermediate states. Hex before `@` is buffer content, the number after it is the byte cursor, and the ABI suffix gives end and mark.

| Case | Seed bytes | Input bytes | Observed on both revisions |
| --- | --- | --- | --- |
| Insert, accept with CR | `6163` | `02620d` | `616263@2`, returned `616263` |
| Delete, backspace, accept with LF | `616263` | `0104057f0a` | `62@1`, returned `62` |
| Complete UTF-8 | empty | `f09fa680` | `@0` after each of the first three bytes, then `f09fa680@4` |
| Incomplete UTF-8 followed by ASCII | empty | `e28221` | `@0`, `@0`, then `efbfbd21@4` |
| Invalid byte | empty | `ff` | `efbfbd@3` |
| Move then kill a word | `6f6e652074776f` | `011b661b64` | Cursor moved to 3, then `6f6e65@3` |
| Repeated Escape | `6f6e652074776f` | `1b1b62` | `6f6e652074776f@4` |
| Unmapped Meta key | empty | `1b3f58` | `58@1` |
| High byte after Escape | empty | `1bc3a9` | `c3a9@2` |

Four more cases for the moved functions covered dispatch flags, acceptance, fresh-line reset and abandonment. Masking READCMD, DISPATCHING and DONE gave `0x08 → 0x28 → 0x08` across dispatch. Accepting `616263` kept mark 2 and cleared queued `5a`. After the prior line held `c31b`, a fresh `66` inserted literally as `66@1`. Abandonment cleared the ABI to `@0/0/0`. Both finish paths set DONE and returned true from `take_done()`.

### Five neighboring checks outside the move

| Unchanged behavior | Input and result on both builds |
| --- | --- |
| UTF-8 cursor clamping | For `61c3a97a`, point 2 and mark 99 became `61c3a97a@1/4/4`. |
| Adopting ABI edits | Two successive syncs produced `61c3a97a@1` with change flags `true,false`. |
| Detecting mark-only changes | Mark 4 → 0 with text and point fixed produced `61c3a97a@1/4/0` and `changed=true`. |
| Consuming queued state | With queued `5a` and done 1, successive reads returned `Some(90), None` and `true, false`. |
| Parsing keymap payloads | Root 2 and path `001bfe` resolved to `vi-movement` with all three bytes intact. Odd-length hex, invalid hex and an extra field each returned `None`. |

### All single bytes and a live plugin

I also ran [a differential sweep](verify-niu-pr1509/evidence/sweep.tsv) over `00` through `ff` directly and after `1b`. Each case started with `6f6e652074776f` at point 4. After a non-accepting key the probe sent `21` to reveal pending state. All 512 rows were identical, including the accepted string, editor state and ABI snapshot. Both runs exited 0 with empty stderr and the same 50,668 stdout bytes. This tests parity for that initial state. It does not establish GNU conformance.

The repository's `loadable-builtin-niu` PTY test ran against each development binary. Both passed. The [raw transcript encoded in Base64](verify-niu-pr1509/evidence/niu-builtin.b64) matched across all 3,368 bytes, including terminal control sequences. Ctrl-P queued `Z` and produced `PEND-aZ\r\n` (`50454e442d615a0d0a`). Ctrl-Y submitted without Enter and produced `DONE-OK\r\n` (`444f4e452d4f4b0d0a`). The active mark survived a resume. The transcript contained 1 startup hook and 6 pre-input hooks.

## Build and test results

The PR touches **0 test files**. I ran the entire companion file `readline_live_tests.rs` through its module filter, the full runtime library, the executable's ABI export tests and the repository's plugin harness. The focused row is a subset of the runtime row. Rust tests ran serially as configured by the repository.

| Run | Main passed / failed / ignored | Head passed / failed / ignored |
| --- | ---: | ---: |
| `readline_live::tests::` | 15 / 0 / 0 | 15 / 0 / 0 |
| `niubash-runtime --lib` | 1,135 / 11 / 4 | 1,135 / 11 / 4 |
| `tests/readline_abi_exports.rs` | 2 / 0 / 0 | 2 / 0 / 0 |
| Plugin harness, third count is skipped | 5 / 0 / 0 | 5 / 0 / 0 |

Both workspace builds, `rustfmt --edition 2021 --check` and `scripts/fmt-segmented.sh --check` passed. The independent `scripts/check-readline-abi-exports.sh` audit found all 274 symbols in each binary. The full runtime command exited 101 on both revisions. The focused, export and plugin commands each exited 0.

The plugin harness covered fixture compilation, `enable -f`, live key injection, inputrc startup and inputrc rereading. Its startup logs matched over 13,179 bytes. The two PTY scenarios passed their assertions despite these differences in the later five-check run.

* For the builtin, main captured 3,366 bytes and head captured 3,368. Only the echo `5e4c` (`^L`) at zero-based offset 3,195 was absent on main.
* For [inputrc rereading](verify-niu-pr1509/evidence/inputrc.b64), both captured the same first 3,904 bytes. Main also captured the trailing 18 terminal-control bytes `1b5b3f32303034681b5b3f32356c1b5b366e`.

I ran both scenarios twice more per binary. Each repeat passed both assertions and matched byte for byte across revisions, with 3,368 builtin bytes and 3,904 inputrc bytes. Both variations thus occurred within main. Neither showed a repeatable change in key handling. The Base64 files preserve the common captures. The two edits above specify the alternate main captures exactly.

### Identical runtime failures

I compared the status of each fully qualified test name across both runs. There were **0 added failures, 0 resolved failures and 0 missing tests**. All 1,150 statuses agreed. The SHA-256 of the sorted name/status pairs was `fa9b3a736e284762710cd6888b89ec76c169f00e0447886f2d770480829a1f42` on both. The [shared failure diagnostics](verify-niu-pr1509/evidence/assertions.txt) were identical after replacing only the numeric thread IDs on panic lines.

| Module | Failing tests on both revisions | Observed assertion |
| --- | --- | --- |
| `associate::associate_tests::tests` | `register_adds_sh_and_bash_open_with_without_clobbering_default_or_bats`<br>`remove_verifies_install_root_ownership_before_cleaning_up`<br>`status_reports_candidates_user_choice_and_ownership` | Empty installation root, wrong ownership result or missing registration |
| `git_prompt_cache::tests` | `issue643_bare_repo_yields_no_segment`<br>`issue643_non_repo_dir_renders_no_segment` | Expected no worktree |
| `plugins::distros::tests` | `apply_activates_assets_on_an_installed_manager` | Received 0 reports, expected 1 |
| `plugins::sources::tests` | `sync_sources_honors_the_caller_fetch_budget`<br>`verb_fetch_budget_bounds_an_explicit_fetch_by_default` | The fixture expected a timeout. The proxy returned HTTP 403 on CONNECT and Git exited 128. |
| `shell::tests` | `issue2859_background_jobs_segment_follows_session_jobs` | Missing `1&` for the stopped job |
| `winuxcmd::path_order_tests` | `issue1067_host_gcm_candidates_include_standard_locations`<br>`issue1109_host_gcm_candidates_include_ucrt64_locations` | Missing expected Windows credential-manager paths |

All 4 ignored tests belonged to `syntax_highlighting::bench`. These findings establish the baseline for this environment. They do not establish the root cause of every failure.

## How to reproduce

The host was Debian GNU/Linux 13, `x86_64-unknown-linux-gnu`, with rustc 1.101.0 (`4fe83d837`), Cargo 1.101.0 (`6b5fa4792`), rustfmt 1.12.0-stable and Python 3.12.14. The plugin harness recorded GNU Bash **5.2.37(1)-release (x86_64-pc-linux-gnu), UNCALIBRATED**. No system Bash comparison contributed to this verdict.

The builds used the repository's Rubash release pin and locked Ruline `ff34aee5504e490842b813bab2f2c32570d76610`. Cargo ran with `--frozen` (locked and offline) in separate target directories. I reused dependency build artifacts for the head, excluding both Niubash packages. Cargo's build records show `fresh=false` for the runtime, `niu` and the `bash` shim in both builds. No runtime source, test or lockfile was edited.

Run from this report branch with the pinned Git objects available, an adjacent Rubash repository and a populated Cargo cache. The example uses fresh target directories. The suite records each exit code and continues after test failures. Its overall nonzero result here reflects the runtime failures listed above. The comparator independently checks equality, including full test names, so missing tests or changed failures cannot cancel out.

```sh
d="$PWD/cloud-reports/verify-niu-pr1509"
w=$(mktemp -d)
main=9432a81c366baecc0e9d732aca37cac77cfb7b69
pr=8e0499d9dc2d28d5c6396f6423698e1680c6f8c3
git fetch origin main
git fetch origin pull/1509/head
git diff "$main...$pr"
git -C ../rubash worktree add --detach "$w/rubash" ae6bab4bb7b390ee767cba1c9457f844d78c3b97
git worktree add --detach "$w/niu-parent" "$pr^"
git worktree add --detach "$w/niu-main" "$main"
git worktree add --detach "$w/niu-head" "$pr"
for side in parent main head; do
    (cd "$w/niu-$side" && python3 "$d/census.py") > "$w/$side-census.json"
done
for side in main head; do
    (
        cd "$w/niu-$side" || exit 1
        src=crates/niubash-runtime/src
        set -- "$src/readline_live.rs"
        if test "$side" = head; then set -- "$@" "$src/readline_live_pending.rs"; fi
        bash scripts/fmt-segmented.sh --check "$@"
        set -- "$w/$side"
        if test "$side" = head; then set -- "$@" --main "$main"; fi
        python3 "$d/suite.py" "$@" || cat "$w/$side/codes.json"
        python3 "$d/probe.py" "$w/$side"
        sh scripts/check-readline-abi-exports.sh target/debug/niu
        for trial in 1 2; do
            NIU_PROBE_OUT="$w/$side/repeat-$trial" sh scripts/readline-plugin-probes/run.sh \
                --keep --niu target/debug/niu --probe loadable-builtin-niu --probe inputrc-reread
        done
    )
done
python3 "$d/compare.py" "$w/main" "$w/head"
```

The scripts are [census.py](verify-niu-pr1509/census.py), [layout.py](verify-niu-pr1509/layout.py), [suite.py](verify-niu-pr1509/suite.py), [probe.py](verify-niu-pr1509/probe.py), [probes.rs](verify-niu-pr1509/probes.rs) and [compare.py](verify-niu-pr1509/compare.py). The [per-revision results](verify-niu-pr1509/evidence/comparison.json) include hashes of sorted test-name and outcome pairs. The shared traces above are stored once after binary comparison.
