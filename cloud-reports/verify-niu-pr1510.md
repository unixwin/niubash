# Independent verification of niubash PR #1510

**PASS for the structural split.** The PR moves the full 239-line Simplified Chinese table intact. Expanding the new include reproduces the original source byte for byte. All 13 CLI captures matched, and both revisions passed all 50 wizard tests and 53 adjacent integration tests. I found no new failing test.

**The runtime suite has baseline failures.** The first PR run passed one stopped-job test that failed on main. Both subsequent paired runs failed exactly the same 12 tests by name. The complete set of failures observed across the three runs was identical on both sides. The first-run discrepancy is retained below.

## What was compared

I read the [PR description and full patch](https://github.com/unixwin/niubash/pull/1510) before probing. The stated goal is to separate the Simplified Chinese lookup table from rc generation and publication while preserving wizard behavior. The problem on main is the mixed contents of one file. There was no reported translation defect to reproduce.

| Revision | Commit | Use |
|---|---|---|
| Current `origin/main` | `9432a81c366baecc0e9d732aca37cac77cfb7b69` | Baseline for every probe and test |
| PR head | `d0eb0fb77f7cda28a9c26a5c35aa4cf2f1e60952` | Fetched with `git fetch origin pull/1510/head` |
| PR parent and merge base | `b06ef7a0ef9529e37a72bc4d1aafecfa152b8362` | Isolates the patch from later work on main |

The PR metadata listed base snapshot `2c94096b`. Fetch and `git ls-remote` agreed on the newer main above. Main has five first-parent merges since the common ancestor, including a change to a plugin test. None changed the wizard sources. The rc file has Git blob `9f6003772926c08c1a910f5ee5708b74519b119a` on both the ancestor and current main. The three-dot diff and the PR commit’s own diff agree. Only `crates/niubash-runtime/src/setup_wizard_rc.rs` and the new `setup_wizard_rc_zh.rs` change.

I used a clean, detached sibling worktree and the same Cargo workspace for both checkouts. The toolchain was `x86_64-unknown-linux-gnu`, rustc 1.101.0 (4fe83d837), cargo 1.101.0 (6b5fa4792), rustfmt 1.12.0-stable and Python 3.12.14. The workspace used its existing clean `../rubash` path dependency at `305f14c0d43e6380fdd6825da6b3515f0367f0a2` for both builds. No comparison with system Bash was made.

## Layout and purity

The file names below are relative to `crates/niubash-runtime/src/`. I located the start of the table by its documentation, independently of the PR’s line counts. Line numbers are one-based. The paired measurements come from [layout.py](verify-niu-pr1510/layout.py) and the repository counter.

| Probe | Current main | PR head |
|---|---|---|
| `setup_wizard_rc.rs` size | 566 lines, 29,244 bytes | 328 lines, 14,394 bytes |
| `setup_wizard_rc_zh.rs` size | Absent | 239 lines, 14,885 bytes |
| Outer include of the rc file | `setup_wizard.rs:1559` | Same |
| Boundary after `timestamp_id` | Table docs at rc line 328 through the function end at 566 | One `include!("setup_wizard_rc_zh.rs");` at rc line 328 |
| Location of `fn zh` | rc line 332 | zh line 5, docs start at 1 |
| Top-level functions | 15 in rc | 14 in rc, 1 in zh |
| `generate_rc`, `write_primary_rc`, `timestamp_id` | rc lines 17, 206, 321 | Same |
| Literal keys and platform guard | 126 keys, `#[cfg(windows)]` at rc line 368 | 126 keys, same guard at zh line 41 |
| Template shape | 11 parameterized keys, 13 placeholders on each side | Same, including per-key counts |
| Catch-all | `_ => return None,` on table line 237 | Same |
| Production net lines in the affected paths | 394 | 203 in rc and 192 in zh |
| Inline test lines in those paths | 0 | 0 |

[compare.py](verify-niu-pr1510/compare.py) compared the original suffix to the whole new file. Both contained **239 raw lines, 222 distinct lines and 18 blank lines**. The multiset differences in both directions were empty with whitespace and line endings retained. Ordered byte comparison also succeeded. The table’s SHA-256 was `e8117e8d83e83641dd221ff11a52f0117d2b697c11187d20d615a4546b716137` on both sides.

Across the full affected files, the raw line count went from 566 to 567. Stripping each line and excluding blanks gave 529 to 530. Both comparisons removed zero lines and added only the include directive. Replacing that directive, including its LF, with the new file recovered every byte of main’s rc source. Both SHA-256 values were `c376cbc0f3ee3d7f522902d2ee7927291b9cc3b5e61082ca99207c652fe24bde`.

For [#894](https://github.com/unixwin/niubash/issues/894), `python3 scripts/count_code_size.py` measured 52,751 production net lines at the merge base, 52,752 on the PR and 52,756 on current main. The PR contributes **+1 net line**. I used `--threshold 0 --json` for the per-file counts above. The PR description omits the template’s net-line and rename-gate results, which I checked here.

## Behavior

**Compiled vocabulary.** [layout.py](verify-niu-pr1510/layout.py) compiled each revision’s actual `Lang`, `zh`, `fill` and session notices with rustc in a separate harness. It enumerated Rust literal pairs from that revision, asserted key uniqueness, checked each value and English pass-through, and produced a [shared byte-exact transcript](verify-niu-pr1510/vocabulary.txt). This checks preservation and lookup mechanics. It does not grade translation quality.

Both runs had 125 hits and one expected Windows-only miss on Linux. Four additional misses preserved the original input, including a trailing space, a case change and a newline. The two-argument template retained `AAA` then `BBB`. The session success and failure notices matched. Both processes exited 0 with 17,322 stdout bytes and empty stderr. SHA-256 of stdout was `e40d76b9b5b2525c6b849e2b5654d34d8ca8cd95451a89e81a71fb09f2bc5596`.

**Rebuilt CLI.** [cli.py](verify-niu-pr1510/cli.py) ran each checkout’s `target/debug/niu` with stdin from `/dev/null`, captured pipes and an isolated home. Each case started at the same absolute path on both sides. [cli.json](verify-niu-pr1510/cli.json) is the identical capture from both runs, including exact arguments, environment, exit codes, both streams, the seeded rc and generated rc. UTF-8 encoding the decoded JSON strings recovers the original bytes without trimming or path substitution. Its SHA-256 was `9ad4380daf27031aca1ea0617f78627843eef0ccf3e7b0c137719e154f36778c`.

Each row gives the result observed on **both** revisions. Stream sizes are bytes. The invalid preset was `no-such-1510`. Default `LC_ALL` and `LANG` were both `C`.

| Case | Input or outcome | Exit | Stdout | Stderr |
|---|---|---:|---:|---:|
| wizard-zh | Piped setup with `NIU_LANG=zh_CN`, Chinese welcome | 0 | 282 | 0 |
| wizard-en | Same with `NIU_LANG=en`, English welcome | 0 | 282 | 0 |
| fresh | Chinese minimal preset, creates primary rc | 0 | 107 | 0 |
| existing | Same preset, keeps supplied rc and prints both paths in order | 0 | 411 | 0 |
| dangling | Same preset, keeps a dangling symlink and writes a sample | 0 | 411 | 0 |
| override-zh | Invalid preset, mixed-case `ZH-tw` wins over `C` | 1 | 0 | 79 |
| override-en | Invalid preset, `NIU_LANG=en` wins over Chinese `LC_ALL` | 1 | 0 | 82 |
| lc-zh | Invalid preset, empty override lets Chinese `LC_ALL` win | 1 | 0 | 79 |
| lc-en | Invalid preset, `LC_ALL=C` wins over Chinese `LANG` | 1 | 0 | 82 |
| lang-zh | Invalid preset, empty `LC_ALL` lets Chinese `LANG` win | 1 | 0 | 79 |
| help | `--help` takes precedence over an invalid preset | 0 | 1,311 | 0 |
| policy | `--rc-policy=primary-only` prints advice | 0 | 179 | 0 |
| conflict | Combining rc policy with a preset is rejected | 1 | 0 | 58 |

**Neighboring behavior.** I checked help precedence, read-only policy advice, conflicting-flag rejection, create-only rc publication and the pending marker. The help, advice and rejection cases left no primary rc, proposal, setup marker or journal. The 25-byte user rc retained its CRLF and missing final newline. The symlink still pointed to `missing-target` and the target stayed absent. Both occupied slots produced a proposal without a pending marker. Fresh creation wrote an empty pending marker. The successful runs recorded the corresponding creation or proposal and preset in the journal. I checked those fields separately because `applied_at` varies with time.

All generated rc files and proposals were identical across languages and revisions, 1,290 bytes each, SHA-256 `11fb36609112a11396e7ffe8ecc4b4bb6b862fb74f3c290b3567e1e0cb0ae3c8`.

## Builds and tests

I checked out each exact commit and ran `cargo build --locked` in the same worktree. Both builds compiled `niubash-runtime` and `niubash` and exited 0. I used each new binary for that checkout’s probes. The following checks passed on both revisions.

- `rustfmt --edition 2021 --check` on the rc file and, where present, the table file
- `bash scripts/fmt-segmented.sh --check -- crates/niubash-runtime/src/setup_wizard_rc*.rs`
- `cargo fmt --check -p niubash`
- `sh scripts/check-rename-clean.sh` with 33 baseline hits and Cargo metadata OK

The PR edits **zero test files** and moves no inline tests. I ran the containing runtime library, the complete wizard module in `setup_wizard_tests.rs` and four related integration targets on each revision. The wizard row is a focused rerun of tests already included in the library. The counts are **passed / failed / ignored** from libtest with a single test thread. The full library results follow the focused tests. All wizard and integration invocations exited 0. Every full library run exited 101.

| Target | Main | PR head |
|---|---:|---:|
| `setup_wizard::` | 50 / 0 / 0 | 50 / 0 / 0 |
| `tests/issue195_setup_help_plain.rs` | 3 / 0 / 0 | 3 / 0 / 0 |
| `tests/issue531_backup_retention.rs` | 2 / 0 / 0 | 2 / 0 / 0 |
| `tests/rc_readonly_loader.rs` | 19 / 0 / 0 | 19 / 0 / 0 |
| `tests/startup_files.rs` | 29 / 0 / 0 | 29 / 0 / 0 |

The wizard vocabulary test, the rc writer placement check in `rc_readonly_loader.rs`, create-once behavior and parsing the generated rc under noexec all passed. The [comparison log](verify-niu-pr1510/comparison.txt) lists every failing test by fully qualified name and shows its outcome in each trial.

### Failure-set comparison

The first pair differed only on `shell::invocation_name_tests::issue1131_stopped_jobs_defer_exit_and_honor_jobs_listing_latch`. I repeated the full library suite twice on each revision. I also ran that test and `shell::tests::issue2859_background_jobs_segment_follows_session_jobs` by exact name in separate Cargo invocations. Neither test source differs between the revisions.

| Run | Main passed / failed / ignored | PR passed / failed / ignored | Failure names unique to main / PR |
|---|---:|---:|---:|
| Full library, first | 1,134 / 12 / 4 | 1,135 / 11 / 4 | 1 / 0 |
| Full library, second | 1,134 / 12 / 4 | 1,134 / 12 / 4 | 0 / 0 |
| Full library, third | 1,134 / 12 / 4 | 1,134 / 12 / 4 | 0 / 0 |
| Isolated #1131 | 20 / 0 / 0 | 20 / 0 / 0 | 0 / 0 |
| Isolated #2859 | 20 / 0 / 0 | 20 / 0 / 0 | 0 / 0 |

All six full runs listed the same 1,150 tests and ignored the same four benchmarks. The 12 observed failures per side covered file associations, Git prompt discovery, plugin activation, fetch budgets, stopped jobs and credential-manager paths. Both fetch-budget tests received HTTP 403 responses before their timeout. The stopped-job failures showed `Unrecognized option: 'c'` during full-suite execution. The isolated tests all passed. These results establish variability with test context, without establishing a root cause.

The strict comparison exited 1 because the first pair differed. Counting only tests that failed in every full run gives 12 on main and 11 on the PR. I judged the split to pass because both repeat pairs matched by name, every observed PR failure also appeared on main, the relevant tests passed, and the expanded source and behavioral captures were identical.

## Reproducing the checks

Run `sh cloud-reports/verify-niu-pr1510/replay.sh` from this report branch with the Rust toolchain and Python on PATH and the same sibling Rubash checkout. The [replay script](verify-niu-pr1510/replay.sh) fetches the PR ref, uses the recorded commits in a new sibling worktree and prints the location of the logs. It runs the [test targets](verify-niu-pr1510/tests.sh) and [repeats](verify-niu-pr1510/repeat.py). The wrapper was syntax-checked. I ran the underlying commands and probe scripts during verification.

The comparison checks exact bytes within a run. A different absolute home path will change the path-bearing captures and their hashes on replay. A difference in any paired test result makes the comparison exit nonzero, even if the aggregate failure sets match. Read the per-trial matrix before interpreting that exit code.

The scope was Linux and noninteractive setup. The table comparison covered the Windows-only source verbatim. Native Windows UI detection, the active Windows-only translation and interactive ConPTY rendering remain untested here.
