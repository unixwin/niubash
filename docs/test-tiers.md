# Niubash Test Tiers & CI Coverage

This document records which test targets run in CI, which run on a nightly/manual sweep, and which are intentionally local-only or `#[ignore]`d (see [unixwin/niubash#955](https://github.com/unixwin/niubash/issues/955)).

## Cross-Repo Scope (`rubash` vs `niubash`)

The ~10k-test integration corpus (`crates/rubash/tests/`, 1,176 files / 10,352 `#[test]` functions) referenced in `niubash#955` lives in the upstream [`unixwin/rubash`](https://github.com/unixwin/rubash) repository rather than this repository:

- **Upstream `rubash` coverage (`rubash#3600`):** `rubash/.github/workflows/ci.yml` now runs `pin-stem-census` (`scripts/ci-run-pin-stems.sh` + `scripts/ci-pin-exclusions.txt`) on `ubuntu-latest` with `nextest` `terminate-after = 3` (90s hard kill).
- **`niubash`-side coverage (`niubash#955`):** `.github/workflows/rubash-suite.yml` runs the same census from this repo, against the sibling `../rubash` checkout niubash actually compiles with — path dependencies are not workspace members, so no `ci.yml` run ever executed these tests. Ubuntu leg nightly (04:37 UTC, hard, bashdb fixture included); Windows leg weekly (Mondays 05:51 UTC, `continue-on-error`, no bashdb fixture). Schedule/dispatch only, never per-PR: upstream already censuses per-PR, and a full compile+run is far too heavy to multiply across every niubash PR.
- **`coproc_redirect_order_matters_both_ways`:** Lives in `rubash` as a module of the grouped crate `tests/issues_1500_1699.rs` (`tests/issues_1500_1699/issue1644_1655_coproc_dup_stderr_regressions.rs`, not in `niubash`). It still hangs on Windows when invoked directly against `rubash` and is tracked upstream; under the census the sibling's `ci` profile kills it by name at 90s instead of sticking the job.

### What still does not run (cross-repo)

The census is fail-loud — a stem missing from the run errors the job — so every gap below is a recorded decision in the sibling's `scripts/ci-pin-exclusions.txt`, not an accident:

- **`multi_session_isolation` (TIMING):** single `#[test]` whose serial+concurrent Executor matrix exceeds the 90s per-test budget (>283s observed on Linux). On-demand local run only (`cargo test --test multi_session_isolation` in the sibling tree) until the matrix is bounded.
- **Known-red stems and grouped-crate modules** listed in `scripts/ci-pin-exclusions.txt` (pins-first stems whose fix has not landed, product/ENV/TIMING reds from the first full census): they run nowhere until their adjudication lands. That file is the single source of truth for the baseline — a stale entry (renamed stem, undeclared module) fails the census job rather than silently keeping a stem unrun, and a stem whose fix lands must have its line deleted in the same PR.
- **ELSEWHERE stems** — `cli_tests`, `regression`, `marker_leak_golden`: already run in dedicated lanes of `rubash`'s own CI (the `cli-tests` job, the windows-latest `regression` job, and the marker-leak lane of the `rust` job), so the census excludes them rather than running them twice.
- **Fixture-gated stems on the Windows leg:** the weekly Windows leg prepares no bashdb fixture, so bashdb-gated stems skip there; they keep real coverage on the nightly Ubuntu leg, which builds the fixture inside `../rubash` exactly as upstream's census job does.

Within `niubash`, the workspace (`niubash` + `niubash-runtime`) has 168 integration test files (157 top-level `tests/*.rs` + 11 in `crates/niubash-runtime/tests/`) plus the two crates' unit tests, organized into the three tiers below. Census as of 2026-12-16, from `cargo test --workspace --locked -- --list` on a Windows host: 2,227 tests — 1,265 in the two libs' unit suites and 962 across the 168 integration targets (largest: `interactive` 108, `host_contract` 52, `completion_probe` 31, `startup_files` 29; 20 targets carry a single test). Recount the same way instead of hand-maintaining these numbers.

Every workspace run of the test suite goes through the nextest `ci` profile (`.config/nextest.toml`): a test that runs past 30s is reported as slow and is killed at 90s, so a hang fails **by name** instead of stalling the job until its timeout. The profile also writes `target/nextest/ci/junit.xml`, which the nightly sweeps upload as their census record — and which every job that runs the workspace command now renders into its GitHub job summary ("Nextest census — ...": aggregate totals, the ten slowest tests, and a per-suite table), so the executed-coverage count is visible on the run page without downloading the artifact.

---

## Tier 1 — PR / Push Hard Gates (`.github/workflows/ci.yml`)

| Job | Platform | Timeout | What runs | Notes |
| --- | --- | --- | --- | --- |
| `build-and-test` | `windows-latest` | 60m | `cargo fmt --check --all`, `cargo clippy -p niubash-runtime --all-targets --locked -- -D warnings`, `cargo build --locked`, `cargo nextest run --workspace --locked --no-fail-fast --profile ci` (minus the staging-gated pins), `cargo test --workspace --doc --locked`, the winuxcmd-staged pins, the winuxcmd-linked suites, `scripts/harvest` unit tests, `scripts/test-skill-bundle.py` | Runs every non-ignored unit and integration test. Hosted-CI ConPTY interactive tests skip via `require_pty_or_skip()` unless `NIU_INTERACTIVE_TESTS=1`. Renders the junit census into the job summary. |
| `cross-check` | `ubuntu-latest`, `macos-latest` | 45m | `cargo check --workspace --locked`, `cargo test --workspace --locked --no-run`, `cargo test --test issue827_pty_gate --locked`, `cargo test --test issue731_k3_pty --locked` (with `NIU_INTERACTIVE_TESTS=1`) | `--no-run` makes "every test target compiles on unix" a hard gate. Also runs `cargo test --workspace --lib --locked` and `cargo test -p niubash-runtime --tests --locked --no-fail-fast` with `continue-on-error: true` (informational until wave-2 Unix runtime lands). |
| `cross-target-check` | `ubuntu-latest` | 30m | `cargo check --workspace --locked --target <triple>` | Covers `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-ohos`, `aarch64-linux-android`, `armv7-linux-androideabi`. |
| `cross-target-smoke` | `ubuntu-22.04` | 30m | Release build + 4 static-binary smoke checks | `x86_64-unknown-linux-musl`. |
| `windows-gnu-link` | `ubuntu-latest` | 60m | `cargo build --locked --target x86_64-pc-windows-gnu --bin niu` + PE export table audit | Verifies MinGW PE export count `< 65535` and readline ABI symbols. |

### Staging-gated pins and winuxcmd-linked suites

`build-and-test` stages the pinned WinuxCmd release (version + SHA-256 in the workflow) and runs two groups against it, each in a step that carries `WINUXCMD_PATH`:

- **Staged pins (niubash#1104/#1106/#1110):** the eleven pins named in the workflow's `STAGED_PINS_FILTERSET`. The workspace nextest run excludes them by that filterset, and the staged step proves they executed by counting their `winuxcmd staging:` lines (it fails unless all eleven appear).
- **Linked suites (niubash#955):** `tests/compat.rs` (`--ignored`, 18 GNU-output fixtures), `tests/issue156_xargs_option_boundary.rs` (`--ignored`, the WinuxCmd#1139 xargs option-boundary pins), and `host_contract::native_backslash_drive_paths_work_for_winuxcmd` (`--ignored --exact`). These are `#[ignore]`d on plain hosts because they need real command links on `PATH`; the step prepends the staged link directory, as their headers prescribe.
- **Known red in the linked suites:** `compat::string_param` is skipped by name until [unixwin/rubash#4366](https://github.com/unixwin/rubash/issues/4366) lands. The fixture caught that regression on its first run: rubash's inline `tr` pipeline stage keeps the CTLESC quote marker in double-quoted sets, so `tr " " "-"` emits 0x11 and `tr "a-z" "A-Z"` gives `AZZ`. It shipped in v1.5.3. Drop the skip with the engine fix.

### Why `--no-run` is a hard gate on unix

Until niubash#955's follow-up, the unix legs ran `cargo test --lib` and `cargo test -p niubash-runtime --tests` as informational steps only. Under the toolchain action's `RUSTFLAGS=-D warnings`, two Windows-only helpers left dead in the lib's non-Windows test build (`setup_wizard.rs`) made both steps fail to **compile** on every run, so not one unix unit test executed while the job stayed green. Execution may stay informational; compilation may not.

---

## Tier 2 — Nightly / Manual Integration Sweep (`.github/workflows/ci.yml`)

Triggered on `schedule` (`cron: "23 3 * * *"`) or `workflow_dispatch`:

| Job | Platform | Timeout | What runs | Notes |
| --- | --- | --- | --- | --- |
| `integration-sweep-windows` | `windows-latest` | 60m | The same workspace nextest run as `build-and-test`, plus the staged pins and the winuxcmd-linked suites | The daily run against the latest `rubash` master when no PR moves, so upstream engine drift shows up within a day. Uploads `nextest-junit-windows` and renders the census into the job summary. |
| `integration-sweep-unix` | `ubuntu-latest`, `macos-latest` | 60m | `cargo nextest run --workspace --locked --no-fail-fast --profile ci` with `NIU_INTERACTIVE_TESTS=1` | The unix census: every workspace target — both lib suites, `niubash-runtime`'s integration tests, the cross-platform host targets that no unix leg ran before, the `#![cfg(unix)]` targets, and the PTY targets. `continue-on-error: true` while wave-2 Unix runtime work is in progress. Uploads `nextest-junit-<os>` and renders the census into the job summary. |
| `perfbudget-trend` | `windows-2025` | 75m | `scripts/perf/asset-timing.py` over pinned `oh-my-bash` and `bash-it` | Scheduled nightly trend gate. |

### Measured runtimes (why the budgets hold)

Host samples, 2026-12-15/16, Windows 11 desktop (12-way parallel nextest), niubash `b5d821c2` + rubash `c241bdf3f`:

- **Tier 1 slice, local:** the full workspace census — 158 suites / 2,187 tests (the 2,228-test census minus the twelve staging-gated pins and the unix-only targets that compile empty on Windows) — ran in **234s wall**, 2,271s summed test time. Largest suites by summed time: the `niubash-runtime` unit suite 1,195 tests / 668s, `interactive` 107 / 319s, `repl_pty_suite` 12 / 92s, `console_window_gate` 19 / 88s. Slowest single test: `issue1122_piped_stdout_finish::slow_reader_still_receives_complete_foreground_output` at 65s under desktop load — still under the 90s kill.
- **CI, windows-latest (`build-and-test`, run 49375150683):** 8m12s wall for fmt + clippy + build + the bounded workspace run + doctests + staged pins + linked suites + harvest + skill bundle, against a 60m job budget.
- **CI sweeps (same run):** windows 5m51s, ubuntu 3m52s, macos 4m27s wall, against 60m budgets — the schedule crons sit 5–30x inside their timeouts, so a nightly sweep never eats the backstop.

---

## Tier 3 — Local-Only / Environment-Gated Tests

These tests compile in CI but do not execute in hosted CI by design:

1. **Windows ConPTY Interactive Suites (`NIU_INTERACTIVE_TESTS=1`)**
   - Targets: every integration target whose tests call the `tests/interactive/driver.rs` helper `require_pty_or_skip()`. That helper call — not a hand-maintained list — is the source of truth; the class has grown with the editor work and stood at 35 files (34 top-level targets plus `smoke_1_3_0`, which gates only 2 of its 11 tests) on 2026-12-15. The historical core: `interactive` (108 tests), `repl_pty_suite`, `issue373`, `issue535_stty_conpty`, `issue631_completion_interaction`, `issue731_k3_pty`, `issue742_completion_zsh`, `issue821_menu_enter_accepts`, `issue827_pty_gate`. Enumerate the current set with `grep -l require_pty_or_skip tests/ crates/niubash-runtime/tests/`.
   - Reason: Hosted GitHub Windows runners expose a ConPTY session model whose timing and console behavior are not representative of desktop terminals (`require_pty_or_skip()` skips unless `NIU_INTERACTIVE_TESTS=1`). The cross-platform targets in this class do run on unix ptys: `issue827_pty_gate` and `issue731_k3_pty` as hard `cross-check` gates on every PR, and every one of them in the nightly unix census.
   - Local run: `NIU_INTERACTIVE_TESTS=1 cargo test --test interactive --locked -- --nocapture`

2. **Known-Red Pins & Forensic Probes (`#[ignore]`)**
   - `tests/host_contract.rs` (`export a` / `export A` Windows env-block case collision — known `rubash` gap)
   - `tests/issue149_export_boundary.rs` (`HOME` seeding — `niubash#149`)
   - `tests/interactive.rs::ctrl_z_at_prompt_is_ignored_but_shell_survives` (`rubash#287` residual)
   - `tests/keyevent_record_probe.rs` (3 forensic probes for `#341`; spawns `rustc` + ConPTY)

3. **Winuxcmd-linked suites, locally (`#[ignore]`)**
   - CI runs them in the staged step (Tier 1). Locally they need an installed WinuxCmd command-link directory on `PATH`: `cargo test --test compat --locked -- --ignored`.
