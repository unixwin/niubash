# Independent verification of niubash #1505

**PASS for the structural split.** The two extracted files restore the original module byte for byte when substituted at their include sites. All 23 process probes match across current main, the PR head and the merge base. The same 11 runtime tests failed on all three revisions. The two WinuxCmd failures are reproducible Linux path-separator differences. Windows coverage was limited to cross-compilation checks and an isolated simulation of session ordering.

## Scope and baseline

I fetched `main` and `pull/1505/head`, read the [PR description](https://github.com/unixwin/niubash/pull/1505) and examined the full three-dot diff before running probes. The author describes a file split to address [#894](https://github.com/unixwin/niubash/issues/894). All seven functions already exist on main, including the three public inspection functions. The automated release note incorrectly describes those capabilities as new.

| Checkout | Niubash commit | Rubash used for the run |
|---|---|---|
| Current main | `9432a81c366baecc0e9d732aca37cac77cfb7b69` | `ae6bab4bb7b390ee767cba1c9457f844d78c3b97` |
| PR head | `40ecfb45b141e985438785b9ff0995827712b43a` | `e77e5d26e56c72c0155c6dfc622aa165dfa3f201` |
| Merge-base control | `57cbbf51143e068f99028e08702f710c6a5fb2fc` | Same as head |

The PR adds one commit. Main advanced 22 commits beyond the common ancestor. A direct comparison of tips spans 31 files, while the PR's own diff spans three. Main and the merge base have identical `winuxcmd.rs` blobs (`bf2080367aeacfea9b8365fbad9eb7925e71f601`). Comparing the head with its merge base isolates the split from those intervening changes.

## Source layout and purity

All paths in this section are relative to `crates/niubash-runtime/src/`. I counted physical lines, including blanks and comments. For each named helper, the probe found its sole top-level declaration across the three files and counted through the closing brace, inclusive. It excluded preceding documentation from function lengths.

| File | Main and base | PR head | Top-level functions, main → head |
|---|---:|---:|---:|
| `winuxcmd.rs` | 686 | 496 | 27 → 20 |
| `winuxcmd_path_inject.rs` | absent | 115 | 0 → 4 |
| `winuxcmd_inspect.rs` | absent | 77 | 0 → 3 |

| Helper | Main and base, in parent | Head file | Head range | Lines on each |
|---|---:|---|---:|---:|
| `injected_path_dirs` | 450–461 | path_inject | 4–15 | 12 |
| `prepend_root_dirs_to_path` | 463–533 | path_inject | 17–87 | 71 |
| `prepend_session_link_dirs` | 540–552 | path_inject | 94–106 | 13 |
| `user_path_first` | 557–561 | path_inject | 111–115 | 5 |
| `command_links_ready` | 598–602 | inspect | 4–8 | 5 |
| `version` | 605–616 | inspect | 11–22 | 12 |
| `list_commands` | 620–671 | inspect | 26–77 | 52 |

Main keeps both groups inline alongside the existing `winuxcmd_bundled.rs` and `winuxcmd_path_env.rs` includes at lines 584–585. On the head, those existing includes are at 470–471. The new includes at 447 and 481 take the places of the original blocks at 447–561 and 595–671. The parent drops 190 lines. The two new directives account for the entire net increase of two lines across the three files (+194/−192).

**Multiset check.** I extracted the parent's deleted lines from the zero-context diff and compared the multiplicity of each raw line with the concatenated fragments, PATH first. Both sides have 192 lines, 154 distinct raw lines, zero missing and zero extra occurrences. The stripped nonblank comparison also balances (182 on each side). The ordered byte sequences match, including blank lines, comments, indentation and final newlines.

**Reconstruction check.** Replacing just the two new directives with the corresponding file bytes reproduces all 25,952 bytes of the main and base parent. This also checks placement, visibility, conditional compilation and the surrounding call sites. SHA-256 of the original and reconstructed file is `499149a06cb5ef3854fbbada3043e95d4dde09d708893a323a4957c46c412370`. The individual fragments measure 4,923 and 2,795 bytes. `git diff --check` and `rustfmt --edition 2021 --check` passed, with rustfmt applied to the parent on all three checkouts and both new files on the head.

## Build and test method

I ran the builds in detached worktrees on Debian 13, x86_64 Linux, using rustc 1.101.0 (4fe83d837), Cargo 1.101.0 (6b5fa4792) and rustfmt 1.12.0-stable. The sibling `../rubash` path dependency matters here.

* Main used its 1.5.10 Rubash release pin. For the PR and base, `cargo build --workspace --locked` initially exited 101 at their shared 1.5.9 release pin (`83db5d8587549a0a6efec1c15e0ab5c5b300298b`). Cargo required a lockfile update. The manifest diff and Cargo's proposed changes in a disposable copy showed that this older pin lacks four Rubash dependencies recorded in the lockfile (`memchr`, `rubash-history-expand`, `rubash-jobs`, `rubash-posix-errors`).
* For both 1.5.9 runs I selected the last first-parent Rubash commit available at the PR commit time in the local history. This kept both tracked lockfiles intact and reproduced the same dependency graph on either side of the split. The PR changes no manifest or lockfile.

All three locked Linux workspace builds succeeded with the revisions in the table. I set `CARGO_PROFILE_DEV_DEBUG=0` and `RUST_TEST_THREADS=1`. The command runner was GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu), **UNCALIBRATED**. Only Niubash revisions were compared.

### Linux test results

The diff touches no test files and adds or removes no inline tests. I ran the entire runtime package with `cargo test -p niubash-runtime --locked --no-fail-fast` and repeated `cargo test --locked -p niubash-runtime --lib winuxcmd::` separately. Each returned 101 on all three checkouts. Counts below are **passed / failed / ignored**. The focused rerun and the named subsets overlap the totals.

| Scope | Main | PR head | Merge base |
|---|---:|---:|---:|
| **Runtime package total** | **1,184 / 11 / 4** | **1,179 / 11 / 4** | **1,179 / 11 / 4** |
| Library unit tests | 1,135 / 11 / 4 | 1,130 / 11 / 4 | 1,130 / 11 / 4 |
| Integration tests across 13 files | 49 / 0 / 0 | 49 / 0 / 0 | 49 / 0 / 0 |
| Doc tests | 0 / 0 / 0 | 0 / 0 / 0 | 0 / 0 / 0 |
| Focused `winuxcmd::` rerun | 19 / 2 / 0 | 19 / 2 / 0 | 19 / 2 / 0 |
| ↳ `winuxcmd_path_order_tests.rs` | 10 / 2 / 0 | 10 / 2 / 0 | 10 / 2 / 0 |
| ↳ Shim unit tests | 9 / 0 / 0 | 9 / 0 / 0 | 9 / 0 / 0 |
| `tests/winuxcmd_completions.rs` | 10 / 0 / 0 | 10 / 0 / 0 | 10 / 0 / 0 |
| `tests/winuxcmd_startup_alloc_pin.rs` | 1 / 0 / 0 | 1 / 0 / 0 | 1 / 0 / 0 |

**Zero new failures and zero resolved failures.** I compared fully qualified test names within each suite. All 1,193 shared main/head outcomes match. Newer main replaces the single `source_tree_rejects_file_and_directory_symlinks` test with six passing plugin-source tests in `plugins/sources_tests.rs`, explaining the five extra passes. Base and head match on all 1,194 names and outcomes. The four ignored cases are syntax-highlighting benchmarks.

### Same 11 failures on every revision

The first two are in the portable WinuxCmd module. They assert all-backslash Windows paths at lines 461 and 490 of `winuxcmd_path_order_tests.rs`. Probe G1 below reproduces why both assertions fail on this host. The other failures cover file associations, Git prompt detection, plugins and a background job. Both plugin timeout tests saw Git return 128 after a proxy 403 before the expected timeout.

```text
winuxcmd::path_order_tests::issue1067_host_gcm_candidates_include_standard_locations
winuxcmd::path_order_tests::issue1109_host_gcm_candidates_include_ucrt64_locations
associate::associate_tests::tests::register_adds_sh_and_bash_open_with_without_clobbering_default_or_bats
associate::associate_tests::tests::remove_verifies_install_root_ownership_before_cleaning_up
associate::associate_tests::tests::status_reports_candidates_user_choice_and_ownership
git_prompt_cache::tests::issue643_bare_repo_yields_no_segment
git_prompt_cache::tests::issue643_non_repo_dir_renders_no_segment
plugins::distros::tests::apply_activates_assets_on_an_installed_manager
plugins::sources::tests::sync_sources_honors_the_caller_fetch_budget
plugins::sources::tests::verb_fetch_budget_bounds_an_explicit_fetch_by_default
shell::tests::issue2859_background_jobs_segment_follows_session_jobs
```

### Windows coverage

`winuxcmd_tests.rs` has 32 `#[test]` declarations behind `#[cfg(all(test, windows))]` in the parent. Linux excluded these tests from execution. They are excluded from the pass and ignore counts. The portable and Windows-gated files are byte-identical on all three revisions.

I ran `cargo check --locked -p niubash-runtime --tests --target x86_64-pc-windows-gnu` with Zig 0.14.1 for the C and assembly dependencies. The clean check exited 101 on all three trees at `console_guard.rs:231`. Its existing relative test-module path traverses `console_guard/platform/../../console_guard_tests.rs`. Linux requires those intermediate directories. After creating the empty directory chain under `crates/niubash-runtime/src/`, each check exited 0. This type-checked the Windows test code without linking or executing Windows binaries. The workaround changed no tracked files.

## Byte-exact probes

**All 23 triples were identical on main, the PR head and the merge base.** Each row records the common result as a Python byte literal. Unless marked otherwise, the bytes are stdout, stderr is `b''` and the exit code is 0. N2 has empty stdout, the shown stderr and a deliberate driver exit of 1. A child exit of 7 in I2 or I5 is a fixture input. The driver prints the API's return value. The machine-readable transcript stores each triple as `[exit, stdout_hex, stderr_hex]`.

P, I and N run in fresh processes linked to each checkout's unmodified runtime library. The harness creates disposable directories, a Python executable named `winuxcmd.exe`, and actual filesystem links. It sets `NIU_SKIP_WINUXCMD_ACTIVATION=1` to isolate selection, injection and inspection from link creation. The default input PATH is `user:other`. “Priority” means `NIU_USER_PATH_FIRST`. The inspection fixture writes `b'v2.5 \r\nignored\n'` or `b' zeta \r\n \nalpha\t\nzeta\n'`. The scan directory also contains `Zulu.EXE`, `alpha.exe`, `x.y.Exe` and `other.txt`.

### PATH injection

| ID | Input or condition | Observed bytes |
|---|---|---|
| P1 | Tree, priority unset | `b'tree/usr/local/bin:tree/usr/bin:tree/bin:tree:user:other\n'` |
| P2 | Tree, priority `1` | `b'user:other:tree/usr/local/bin:tree/usr/bin:tree/bin:tree\n'` |
| P3 | Tree, priority ` 1\t` with surrounding whitespace | `b'user:other:tree/usr/local/bin:tree/usr/bin:tree/bin:tree\n'` |
| P4 | Tree, priority `true` | `b'tree/usr/local/bin:tree/usr/bin:tree/bin:tree:user:other\n'` |
| P5 | Flat install, empty PATH | `b'flat\n'` |
| P6 | Inject twice with PATH `:user:"tree/usr/bin/":tree\bin: :other:tree` | `b'tree/usr/local/bin:tree/usr/bin:tree/bin:tree:user:other\ntree/usr/local/bin:tree/usr/bin:tree/bin:tree:user:other\n'` |
| P7 | Inject twice, flat install, priority `1`, PATH `flat:user:other:flat` | `b'user:other:flat\nuser:other:flat\n'` |

### Inspection

| ID | Input or condition | Observed bytes |
|---|---|---|
| I1 | Successful version with trailing space, CRLF and a second line | `b'Some("v2.5 ")\n'` |
| I2 | Version text with child exit 7 | `b'None\n'` |
| I3 | List with padded entries, a blank and a duplicate | `b'["zeta", "alpha", "zeta"]\n'` |
| I4 | Whitespace-only list, fall back to directory | `b'["Zulu", "alpha", "x.y"]\n'` |
| I5 | List child exits 7, fall back to directory | `b'["Zulu", "alpha", "x.y"]\n'` |
| I6 | List with no override or installation | `b'[]\n'` |
| I7 | All required names hardlinked to the image | `b'true\n'` |
| I8 | Replace the `ls.exe` hardlink with a separate file of identical bytes | `b'false\n'` |
| I9 | Image present, command links absent | `b'false\n'` |

### Neighboring behavior

| ID | Input or condition | Observed bytes |
|---|---|---|
| N1 | Explicit directory with both nested and flat images, competing environment override | `b'tree/usr/bin/winuxcmd.exe\n'` |
| N2 | Explicit empty directory, valid environment override | stderr, exit 1 `b"configured winuxcmd path 'empty' does not point to winuxcmd.exe or a containing directory; checked: empty/usr/bin/winuxcmd.exe, empty/winuxcmd.exe\n"` |
| N3 | Derive the root from `suite/usr/local/bin/winuxcmd.exe` | `b'suite\n'` |
| N4 | Reconcile `env.exe` twice with both bin directories present | `b'created=2 current=0 skipped=0 failed=0\ncreated=0 current=2 skipped=0 failed=0\n'` |

### Isolated diagnostics

| ID | Input or condition | Observed bytes |
|---|---|---|
| G1 | Actual candidate helper, all-backslash membership checks | `b'C:\\Program Files/Git/mingw64/bin/git-credential-manager.exe matches=false\nC:\\Program Files/Git/ucrt64/bin/git-credential-manager.exe matches=false\n'` |
| S1 | Simulated writable root, default priority | `b'links/usr/local/bin:links/usr/bin:links/bin:links:pkg/usr/local/bin:pkg/usr/bin:pkg/bin:pkg:user:other\n'` |
| S2 | Simulated writable root, priority `1` | `b'links/usr/local/bin:links/usr/bin:links/bin:links:user:other:pkg/usr/local/bin:pkg/usr/bin:pkg/bin:pkg\n'` |

G1 compiles the unchanged candidate generator from `winuxcmd_niugit.rs` and tests the same Windows spellings as the two failing PATH tests. On Linux, joining the suffix produces mixed separators and both all-backslash membership checks fail.

S1 and S2 compile the actual injection block and PATH normalization helpers with a fixed `session_writable_root()` returning `links`. This isolates the [reviewed MSIX ordering concern](https://github.com/unixwin/niubash/pull/1505#discussion_r5090258405). With priority 1, package directories go behind the inherited PATH but session directories still go in front. The same order already occurs on main and the base. These two runs simulate a root on Linux. Native MSIX package discovery, Windows hardlink semantics and per-machine activation remain untested.

## Reproduction

Use a Linux checkout of the report branch with the commit history of `unixwin/rubash` in `../rubash`, a writable Cargo cache, Rust with rustfmt, Python 3 and an output directory outside both checkouts. The following commands use a fresh scratch directory. The driver preserves detached worktrees, logs, exit codes, and `results.json` there. It accepts a test exit of 101 for analysis, then reconciles individual statuses against every libtest summary. The comparison fails on a source mismatch, a changed process triple, different failure sets or any changed test outcome versus the merge base.

```sh
git fetch origin main
git fetch origin pull/1505/head
git -C ../rubash fetch origin main
git -C ../rubash rev-list -1 --first-parent --before="$(git show -s --format=%ci 40ecfb45)" 305f14c0d
rustup target add x86_64-pc-windows-gnu
out=$(mktemp -d ../verify1505.XXXXXX)
python3 -m pip install --target "$out/cross" ziglang==0.14.1
bash cloud-reports/verify-niu-pr1505/run.sh "$out"
```

[run.sh](verify-niu-pr1505/run.sh) checks out the exact commits above even if remote branches advance. [probes.py](verify-niu-pr1505/probes.py) stages fixtures and runs [driver.rs](verify-niu-pr1505/driver.rs), [gcm.rs](verify-niu-pr1505/gcm.rs) and [session.rs](verify-niu-pr1505/session.rs). [compare.py](verify-niu-pr1505/compare.py) checks revision identities and tracked-tree cleanliness, reconstructs the source, and compares named test results and the raw captured process data. [results.json](verify-niu-pr1505/results.json) contains the measured counts, file ranges, exact failure names, inventory differences, hashes and common byte transcript. Suite arrays are ordered as passed, failed, ignored.
