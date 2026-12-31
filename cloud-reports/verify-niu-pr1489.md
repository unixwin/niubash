# Independent verification of Niubash PR #1489

**PARTIAL.** The PR checkout now enforces the release pin. The revised console tests pass when the parent starts in raw mode. Current main already contains both upstream fixes. The fetched PR changes tests and build tooling, with no change to the Rubash pin. Both Linux builds reported Niubash 1.5.10 with Rubash `ae6bab4bb7b3`. All 21 independent probes passed on both, with byte-identical records. A historical engine reproduced the escaped-pipeline failure. Native Windows ConPTY remains unverified.

**Recommendation.** Describe the current patch as PR-build pin enforcement and regression coverage. Update the version and code-size claims. Resolve the cross-host test-module path and confirm arrow keys and bare Escape on native Windows before claiming desktop verification.

## Revisions and scope

I read the [PR description](https://github.com/unixwin/niubash/pull/1489), fetched `origin pull/1489/head`, and reviewed the full three-dot diff before testing. The fetched head matched GitHub. I used the tip returned by `git ls-remote origin refs/heads/main` as the baseline. The PR and main have diverged, so a direct diff between their tips includes unrelated changes on main.

| Role | Niubash commit | Rubash commit |
|---|---|---|
| Current main | `9432a81c366baecc0e9d732aca37cac77cfb7b69` | `ae6bab4bb7b390ee767cba1c9457f844d78c3b97` |
| PR head | `7aff32848446e4c70259bcc2a94b06cd7387816e` | `ae6bab4bb7b390ee767cba1c9457f844d78c3b97` |
| Historical control before #1498 | `98d442855eeab55e30b90f1dd22e1428e1e751d6` | `83db5d8587549a0a6efec1c15e0ab5c5b300298b` |
| Historical control at #1498 | `df8d18203be417f8569f38c0205b295af2ad12d8` | `bc2778fede358793786e4065b708167a92ec2d95` |

The merge base was `b06ef7a0ef9529e37a72bc4d1aafecfa152b8362`. There were 5 commits on the PR side and 11 on the main side. The PR modifies `.github/workflows/ci.yml`, `scripts/release/verify-rubash-pin.py` and the console guard tests, and adds a host integration test. The diff totals +554/−417, or +158/−21 ignoring CR at end of line. The Windows test file changes from 401 CRLF lines to 411 LF lines. Ignoring CR, that file has 15 insertions and 5 deletions. **No split or move** occurred. A moved-line multiset comparison does not apply.

The release pin is the same Git blob (`4d0d606038b35db91dfc7f815b79df668953a5cb`) on main and head. Both manifests set a Rubash version floor of 1.5.10 and the root lockfile is identical (`98d3d58bdf1bd532ed26622e087906d267280494`). The host uses a Cargo path patch to `../rubash`, so I checked the checkout and the built banner separately. No runtime source changed in the PR.

I ran `git merge-base --is-ancestor` in the full Rubash repository. #5204 (`d92f0a382`, Windows VT input), #5211 (`15399dec0`, pipeline command dequoting) and #5427 (`23578509e`, signal build) were absent at `83db5d85` and present at both `bc2778fe` and `ae6bab4b`. The historical interval spans 875 commits. The release pinned on main and head is another 86 commits beyond it. The two historical hosts differ only in Cargo.lock, so they allow the two older engine revisions to build with their matching lockfiles. For the later control I selected the engine named in the PR description instead of using that historical checkout’s release pin.

## Touched tests

The PR adds `tests/issue1391_1479_engine.rs`. I copied that exact blob into the detached main checkout for the comparison. Both copies had SHA-256 `e1fb27757480b7f9dac02335eecaeee09c17b4e4d5735f5513cc3bb263fbc8f0`. I left each revision's own `crates/niubash-runtime/src/console_guard_tests.rs` in place. The [test summaries](verify-niu-pr1489/evidence/tests.txt) cover separate runs. Counts overlap across rows.

| Test selection and environment | Main passed / failed | Head passed / failed |
|---|---:|---:|
| `issue1391_1479_engine.rs`, Linux with PTY required | 4 / 0 | 4 / 0 |
| `console_guard_tests.rs`, Windows GNU under Wine, normal parent | 10 / 0 | 10 / 0 |
| Two changed cases under Wine, raw parent, each of two runs | 0 / 2 | 2 / 0 |
| Windows-only test filter on native Linux | 0 / 0 (no cases) | 0 / 0 (no cases) |
| Other tests in `console_guard.rs` on Linux | 2 / 0 | 2 / 0 |

```sh
NIU_INTERACTIVE_TESTS=1 cargo test --offline --locked --test issue1391_1479_engine -- --nocapture
cargo test --offline --locked -p niubash-runtime --lib -- console_guard::platform::tests:: --nocapture
cargo test --offline --locked -p niubash-runtime --lib -- console_guard:: --nocapture
```

All four integration tests ran, including the PTY case. The forced flag makes unavailable PTY support a hard failure. No ignored or skipped cases were counted as passes.

### What the Windows tests prove

`console_guard_tests.rs` is inside `#[cfg(windows)]`. I ran the exact platform filter on Linux, where it selects zero tests. The broader Linux filter exercises two other tests. I also built and ran the real Windows test file in isolation on a terminal using Wine 10.0, x86_64 Windows GNU Rust and MinGW-w64 GCC 14 in a Debian container. The harness copied the two console implementation files and the test file byte for byte, used the vendored crossterm 0.29 and the runtime's crossterm 0.27 and windows-sys dependencies, and ran one thread with `--nocapture`. No test printed a skip diagnostic. [Raw terminal records](verify-niu-pr1489/evidence/wine.json) preserve the escape codes.

With the normal parent, all ten cases passed on both revisions. For the second run [raw-parent.c](verify-niu-pr1489/raw-parent.c) read back `0x01f0` after clearing processed, line and echo input from `0x01f7`. It spawned the two changed tests and restored the original mode. The following two cases failed on main and passed on head in both repetitions.

- `issue1129_capture_sanitizes_a_stdin_baseline_inherited_with_vt_input`
- `issue1129_prepare_prompt_read_clears_vt_input_left_after_restore`

Both main failures showed actual 503 (`0x01f7`) and expected 496 (`0x01f0`). The unchanged implementation already calls `ensure_input_bits` at capture and before a prompt. Main's expectations preserved the parent's raw bits. Head starts the relevant check from raw input, independently expects the three cooked bits, and clears VT input. This is a correction to the tests. Wine exercised the console guard. It cannot establish how native Windows ConPTY delivers keystrokes to Rubash.

### Cross-build limitation

On both unmodified source layouts, `NIU_NO_ICON=1 cargo check --offline --locked --target x86_64-pc-windows-msvc --workspace --tests` failed on Linux at `crates/niubash-runtime/src/console_guard.rs:231` with the same error.

```text
error: couldn't find file `crates/niubash-runtime/src/console_guard/platform/../../console_guard_tests.rs`
```

The file exists. Linux must first traverse the missing `console_guard/platform` directories. Creating just those empty directories under `crates/niubash-runtime/src` allowed the workspace checks to pass on both sides. The isolated Wine builds needed the same layout. No tracked Rust file was edited. The MSVC runs were type checks with Windows-targeted Zig C/assembly tools for dependencies. They did not link or execute an MSVC binary.

## Historical controls

The [old engine](verify-niu-pr1489/evidence/old.json) passed 9 probes and failed 12. All nine pipeline probes failed, as did N1, N2 and N4. Its six key-input probes passed on Linux, consistent with #1391 being a Windows-specific report. The [later 1.5.9 engine](verify-niu-pr1489/evidence/uptake.json) passed all 21 probes. Its records matched [main](verify-niu-pr1489/evidence/main.json) and [head](verify-niu-pr1489/evidence/head.json), including stderr, exit statuses and terminal restoration. The three JSON files have the same SHA-256, `97ee6f981853b6ee414b3346092ee0335f3165efe7cb48195e6f11ca44b545af`.

I also compiled the PR test and its driver with `rustc --test` against the portable-pty library built by Cargo on main, pointing `CARGO_BIN_EXE_niu` at each historical binary. On the old engine 2 passed and 2 failed, specifically `escaped_pipeline_commands_reach_builtins` and `escaped_pipeline_commands_reach_functions_and_external_programs`. On the later engine 4 passed and 0 failed. This shows that the new host tests can detect the old pipeline bug. It does not isolate a single commit in the historical range.

## Runtime probes

Each case launched a fresh `niu -c` from the build being measured. A temporary HOME and working directory isolated each case. PATH put that build first, then `/usr/bin:/bin`. I used `LC_ALL=C` and `TERM=xterm`. I compared bytes and process status to the expected results in [probes.py](verify-niu-pr1489/probes.py). I did not use system Bash as a behavioral reference.

The tables use Python byte literals. `b''` is zero bytes, `\n` is LF, `\x1b` is ESC and `\\` is one backslash. Each result shows **exit / stdout**. Stderr is empty unless the last column gives the command word in a diagnostic. Except for the multiline P9 case, the **exact** nonempty stderr is `b'niu: line 1: ' + word + b': command not found\n'`. Input is an empty pipe unless bytes are shown. The [recorded runs](verify-niu-pr1489/evidence/) contain the command text plus hex for stdin, stdout and stderr.

| ID | Case | Main and PR head | Old control | Diagnostic word on old |
|---|---|---|---|---|
| P1 | Leading escape on producer `\builtin printf` | 0 / `b'<a>\n'` | 1 / `b''` | `b'\\builtin'` |
| P2 | Receiver `\builtin read` | 0 / `b''` | 127 / `b''` | `b'\\builtin'` |
| P3 | Receiver `\command read` | 0 / `b''` | 127 / `b''` | `b'\\command'` |
| P4 | Midword escape in `pr\intf` | 0 / `b'<d>\n'` | 1 / `b''` | `b'pr\\intf'` |
| P5 | Function `con\sume` | 0 / `b'function=one\n'` | 127 / `b''` | `b'con\\sume'` |
| P6 | External child `\niu` | 0 / `b'external=two\n'` | 127 / `b''` | `b'\\niu'` |
| P7 | `\command n\iu` | 0 / `b'command=three\n'` | 127 / `b''` | `b'\\command'` |
| P8 | Escaped producer inside command substitution | 0 / `b'[pipe]\n'` | 0 / `b'[]\n'` | `b'\\builtin'` |
| P9 | [#1479](https://github.com/unixwin/niubash/issues/1479) three-line reproducer | 0 / `b'a\nrc=0\nc\n'` | 127 / `b'rc=127\n'` | see below |
| K1 | Down Arrow, pipe `b'\x1b[B'` | 0 / `b'<\x1b><[B>'` | same | — |
| K2 | ESC then EOF, pipe `b'\x1b'` | 0 / `b'<\x1b>'` | same | — |
| K3 | Ordinary key, pipe `b'j'` | 0 / `b'<j>'` | same | — |
| K4 | Down Arrow, PTY `b'\x1b[B'` | 0 / `b'<\x1b><[B>'` | same | — |
| K5 | PTY `b'\x1b'`, then `b'j'` | 0 / `b'<\x1b><j>'` | same | — |
| K6 | [#1391](https://github.com/unixwin/niubash/issues/1391) menu sequence, PTY `b'\x1b[Bj'` | 0 / `b'<\x1b><[B><j>'` | same | — |

P9 ran the three commands from #1479 in a single shell. The old stderr was exactly `b'niu: line 1: \\builtin: command not found\nniu: line 2: \\builtin: command not found\nniu: line 3: \\cat: command not found\n'`.

P8 illustrates why exit status alone is insufficient. The outer printf succeeded on the old engine even though the pipeline producer failed and the captured value was empty.

For K4–K6 I waited for stdin to become noncanonical with echo off. Stdout and stderr stayed separate binary pipes. K5 required readable output from the first read before injecting `j` 400 ms later. All three cases compared the slave terminal's complete termios settings before launch and after exit. Those checks passed. Linux does not exercise the Windows console event translation changed by Rubash #5204.

### Neighboring behavior

The same byte convention applies. N3 is an intentional lookup failure on every build. Its diagnostic must preserve the backslash that came from variable expansion.

| ID | Case | Main and PR head | Old control | Diagnostic word |
|---|---|---|---|---|
| N1 | `pipefail` with escaped `false` before `true` | 1 / `b''` | 127 / `b''` | old only `b'\\false'` |
| N2 | Here-string overrides piped stdin for an escaped function | 0 / `b'file\n'` | 127 / `b''` | old only `b'\\take'` |
| N3 | Execute variable containing literal `ec\ho` | 127 / `b''` | same | all `b'ec\\ho'` |
| N4 | Command-word substitution appends one byte to a file | 0 / `b'once\nx'` | 0 / `b'x'` | old only `b'\\echo'` |
| N5 | Up Arrow and sentinel in a pipe, `b'\x1b[AZ'` | 0 / `b'<\x1b[A><Z>'` | same | — |
| N6 | Short read at EOF, pipe `b'['` | 0 / `b'<[>:1'` | same | — |

N4 prints the marker file after the pipeline. Exactly one `x` means the substitution ran once. N6 preserves the partial value and prints the failing read status before printf exits successfully.

## What changed in CI

I parsed `.github/workflows/ci.yml` with PyYAML, resolved the aliases, and ran the reviewed checkout step in fresh directories with real GitHub fetches. I varied `GITHUB_EVENT_NAME` with `RUNNER_OS=Linux`. This exercises the step locally. It does not simulate a complete Actions runner.

| Operation | Current main | PR head |
|---|---|---|
| Pull request | exit 0, fetched `305f14c0d43e` | exit 0, fetched `ae6bab4bb7b3` |
| Explicit audit of that PR checkout | exit 1, wrong SHA | exit 0, clean and pinned |
| Push | exit 0, `305f14c0d43e` | exit 0, `305f14c0d43e` |
| Schedule | exit 0, `305f14c0d43e` | exit 0, `305f14c0d43e` |
| Verifier `--self-test` | exit 0 | exit 0 |
| `--fetch-into fresh` | exit 2, unknown option | exit 0, verified `ae6bab4bb7b3` |
| `--fetch-into existing` | exit 2, unknown option | exit 1, existing directory refused |
| `--checkout ../rubash --fetch-into other` | exit 2, unknown option | exit 2, mutually exclusive options |

The existing directory retained only its original sentinel, byte for byte. Neither conflict case created `other`. The moving checkout was `305f14c0d43e6380fdd6825da6b3515f0367f0a2`, 39 commits past the pin. This is the reproducible gap on main. It allows a PR build to test an engine other than the one intended for release.

Six jobs share the new anchored checkout step, namely `build-and-test`, `cross-check`, `cross-target-check`, `cross-target-smoke`, `windows-gnu-link` and `readline-abi`. The other three checkout steps are in scheduled or manually dispatched jobs. They retain the shallow clone. The moving SHA can change on replay.

## Other checks

The API ledger matched the sibling engine on both sides. The head passed `sh scripts/check-rename-clean.sh` and `git diff --check` against the merge base. I ran each revision’s `python3 scripts/count_code_size.py --json`. The `main_bucket.net` count was 52,690 at `df8d1820`, 52,751 at the actual merge base and PR head, and 52,756 at current main. The PR's net delta from its merge base is zero. The description's absolute head count is stale.

## Reproduction and evidence

The host was x86_64 Debian 13, Rust 1.101.0 (`4fe83d837`), Cargo 1.101.0 (`6b5fa4792`), Python 3.12.14 and PyYAML 6.0.3. I built the Linux binaries in separate detached worktrees with separate targets, using `cargo build --offline --locked --bin niu`, debug info and incremental compilation disabled. I verified the sibling Rubash checkout on main, used the head verifier to fetch a fresh sibling on the PR side, and checked both banners. The only added source in the detached main tree was the temporary integration test. All committed files are under `cloud-reports/`.

Run these commands from the repository root with the cited commits available in both local repositories. The script creates new worktrees under a fresh scratch path and keeps them for inspection. It needs network access for the checkout experiments, the x86_64 Windows MSVC Rust target and Zig 0.14.1 on PATH for the C build scripts. The replay allows Cargo to populate its caches with the same locked dependencies.

```sh
git fetch origin pull/1489/head
git fetch origin main
scripts=cloud-reports/verify-niu-pr1489
out="$(mktemp -d)/runs"
sh "$scripts/run.sh" "$out" ../rubash
```

To repeat the console runs, use a Linux terminal with Wine 10, MinGW-w64 GCC, the Windows GNU Rust target and the locked crates available. Run the commands below for each worktree. The raw-parent script returns 101 on main when both assertions fail. The isolated crate prunes its own copy of Cargo.lock. It leaves both repository lockfiles intact.

```sh
for rev in main head
do
    cargo fetch --locked --target x86_64-pc-windows-gnu --manifest-path "$out/$rev/niubash/Cargo.toml"
    sh "$scripts/wine-console.sh" "$out/$rev/niubash" "$out/console-$rev"
    sh "$scripts/raw-console.sh" "$out/console-$rev"
done
```

The [evidence directory](verify-niu-pr1489/evidence/) contains the four independent runtime captures, both CI-step captures, console transcripts and test summaries. The hex strings preserve bytes, including Git progress on stderr. The Wine terminal captures are JSON-escaped strings with CR and ANSI controls intact. The two repetitions of the raw-parent tests are reported separately from the normal suite.
