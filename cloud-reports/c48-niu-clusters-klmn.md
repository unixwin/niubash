# Niubash startup divergences K–N

**System reference for every differential result in this dossier and the attached captures**

**GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) — UNCALIBRATED**, `/usr/bin/bash`, Debian 13.7. These probes were reconstructed from the four symptom descriptions. This run makes no claim of calibration to the earlier campaign or a WSL build.

## Results

**All 73 probes matched after the fix.** Main diverged on 50. The other 23 matched on both builds. The two captures have identical inputs and reference outputs for every ID. I reproduced all four clusters on unmodified main before making the source changes in `4b498c9d`, `632c7253` and `8359a011` on `codex/c48-niu-clusters-klmn`.

**The workspace failure sets matched with a real background shell configured.** The [final comparison](c48-niu-clusters-klmn/suite-comparison.json) recorded the same 25 failures on both revisions, with four more passes on the branch. The default environment produced 26 then 25 failures on main and 27 on the revised prototype. The extra stopped-job failure also reproduced on unmodified main in a separate library run. The [regression checks](#regression-checks) preserve both the exact match and the run-to-run differences.

Each result compares the complete tuple (stdout bytes, stderr bytes, process exit status). The three middle columns count differing fields on main. A single probe can contribute to multiple columns.

| Cluster | Probes | Main stdout | Main stderr | Main status | Main mismatches | Branch mismatches |
|---|---:|---:|---:|---:|---:|---:|
| K · Aliases | 27 | 16 | 4 | 16 | 16 | 0 |
| L · Startup directory | 12 | 0 | 9 | 0 | 9 | 0 |
| M · Command binding | 19 | 2 | 15 | 12 | 15 | 0 |
| N · Option diagnostics | 15 | 0 | 10 | 0 | 10 | 0 |
| **Total** | 73 | 18 | 38 | 28 | 50 | 0 |

[Inputs and fixtures](c48-niu-clusters-klmn/cases.py) · [Runner](c48-niu-clusters-klmn/run.py) · [Before](c48-niu-clusters-klmn/before.jsonl) · [After](c48-niu-clusters-klmn/after.jsonl) · [Capture verifier](c48-niu-clusters-klmn/compare_probes.py)

IDs such as K1 diverged on main. IDs with a C before the number, such as KC1, were controls. The JSONL header identifies the reference and candidate. Each remaining line gives the full argv including argv[0], environment additions, stdin, both results and equality. Each child gets a new temporary HOME and working directory with the same fixtures, including an empty directory named `empty`. The only other environment entries are `LC_ALL=C` and `PATH=/usr/bin:/bin`. Python passes matching argv directly to the two executables, without an intervening shell. The runner compares bytes before strict ASCII serialization. It never strips a prefix, translates newlines or folds case. A timeout or non-ASCII capture aborts the run.

## Reproduction

Niubash main was `9432a81c366baecc0e9d732aca37cac77cfb7b69`. Both builds used the unmodified sibling Rubash main `305f14c0d43e6380fdd6825da6b3515f0367f0a2` through the root Cargo path override. Both reported Niubash 1.5.10. The release manifest names a different Rubash revision, so use the sibling revision above to reproduce these runs. Cargo 1.101.0 and rustc 1.101.0 built the Linux debug executables with the checked-in lockfile.

From the branch checkout, reproduce the table directly from the committed captures. The verifier checks both inputs against the same case list, checks each equality flag, and rejects a changed reference result.

```sh
d="$PWD/cloud-reports/c48-niu-clusters-klmn"
python3 -B "$d/compare_probes.py" "$d/before.jsonl" "$d/after.jsonl"
```

To collect new evidence, keep `d` pointing at the branch scripts. Run the following once in a clean checkout of the main commit with `rev=main` and once in the prototype checkout with `rev=branch`. Keep the same sibling Rubash in both. Choose a common absolute directory `out` for the captures. A runner exit of 1 means at least one mismatch. Keep the complete test logs even when Cargo exits nonzero.

```sh
cargo build --locked
mkdir -p "$out/$rev"
cp target/debug/niu "$out/$rev/niu"
python3 -B "$d/run.py" "$out/$rev/niu" > "$out/$rev.jsonl"
timeout 25m cargo test --workspace --locked --no-fail-fast > "$out/$rev.log" 2>&1
```

Then compare the two runs.

```sh
python3 -B "$d/compare_probes.py" "$out/main.jsonl" "$out/branch.jsonl"
python3 -B "$d/compare_suites.py" "$out/main.log" "$out/branch.log"
```

## What failed and why

The examples below use GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) — UNCALIBRATED. Strings use JSON escapes. Paths into Niubash and Rubash refer to the baseline sources. C references are to Rubash's `third_party/bash` checkout at `9c465866b7d849378369ef700cbe2965aa9691e3`, used to check control flow independently of the system executable.

### K · Alias expansion after option import

K1 sets `BASHOPTS=expand_aliases` and runs `-c 'shopt -p expand_aliases'`. Main printed `"shopt -u expand_aliases\n"` and exited 1. The reference printed `"shopt -s expand_aliases\n"` and exited 0. Both had empty stderr. K2 showed that `nullglob` survived the same import. K3–K5 define and use the alias on separate lines through command text, stdin and a file. K6 defines it in `BASH_ENV`. All four lost the command on main (127). KC2 supplied `-O expand_aliases` and succeeded even before the fix. K7 tests the ordering of `+O` and import. K8–K10 cover POSIX initialization.

Rubash `src/executor/init/fresh_env.rs:453–519`, `Executor::initialize_fresh_shell_env_vars`, replays colon-delimited SHELLOPTS and BASHOPTS and rebuilds their snapshots. The POSIX walk in `src/builtins/set/options.rs:548` also enables aliases. After the session was built, Niubash `crates/niubash-runtime/src/shell.rs:993–997`, `Shell::new_with_script_name`, wrote false unconditionally. That explains both the selective loss and the recovery when an invocation flag was applied later.

GNU `shell.c:1845 init_noninteractive` establishes the initial default, `shell.c:576–580 main` runs the shopt list, then `shell.c:1981–1985 shell_initialize` imports the permitted settings. `builtins/shopt.def:876 parse_bashopts` enables each recognized name. The prototype leaves the engine's initial value in place, suppresses alias inheritance for rbash and for restricted or privileged invocations, and preserves the enabled seed across `Shell::apply_invocation_before_startup`. This compensates for the embedded engine doing import first. A later runtime `shopt -u` still takes effect. The change is scoped to alias expansion.

A second pass added K11–K16 and KC9–KC11 after the original 64 probes matched. I ran the expanded set against the saved main binary and the first prototype before revising K. The first prototype still failed K14 and K16 (capture at `ca22226e`). With `--posix +O expand_aliases`, the explicit disable should win over the POSIX default. With `BASHOPTS=expand_aliases` added, the later import should enable it again. Rubash `src/invocation/mod.rs:500` sets POSIX mode **after** applying the shopt list. The revised `Shell::apply_invocation_before_startup` takes an enabled import first, then the last explicit alias flag, otherwise it leaves the session default alone. This also covers the repeated flags in K15, K16 and KC10. The final capture includes all nine follow-ups.

### L · A directory as the startup file

L1–L4 use `BASH_ENV=.` or `BASH_ENV=./empty` with `-c :` and with `-s` reading `printf stdin`. With both processes named `niu`, L2 changed only one byte in stderr, from `"niu: ./empty: Is a directory\n"` on main to the reference `"niu: ./empty: is a directory\n"`. Both returned 0. L5–L9 exercise a named command, direct and option-prefixed scripts, a trailing slash, a command returning 7 and stdin under the bash name.

Niubash `crates/niubash-runtime/src/shell.rs:3065–3114`, `Shell::source_non_interactive_startup_file`, printed a hard-coded name and the capitalized directory error. GNU `shell.c:1147 run_startup_files` enters `execute_env_file`, then `builtins/evalfile.c:339 maybe_execute_file` calls `evalfile_internal`, whose directory branch at line 137 emits a lowercase literal. `error.c:90 get_name_for_error` uses the current shell or script name. The prototype uses the session's bound name with the invocation default as fallback. It also binds the option-prefixed script name before startup in `src/main.rs::run_shell_invocation` (GNU `shell.c:718–723`). The early return still allows the body to determine the exit status. LC1 verifies that passing the directory as the script operand keeps the capitalized diagnostic and 126. LC2 and LC3 cover a missing startup file and the source builtin.

### M · The pending command and its operands

M1–M3 pass `-c`, one of `--`, `-`, `+`, then `:`. The reference produced two empty streams and status 0. Main returned 127, for example `":: line 1: --: command not found\n"` on stderr. The first colon was the misbound command name. In M4, the fixed output was `"<name>\n<3>\n<->\n<-->\n<+>\n"`, so all three marker-like parameters survived as data. M4–M6 inspect positional binding, clusters, tracing and a value-taking option. M7 and M13–M14 keep option-looking commands literal after a real terminator. M8–M10 and M15 check the missing command. M11–M12 distinguish an empty cluster from a terminator.

Rubash `src/invocation/mod.rs:74 ShellInvocation::parse` preserves the tail starting with `-` or `--` during normalization. Its separate `-c` loop at lines 203–216 stops when `parse_post_c_option` (line 634) returns `None`, then binds that very word as the command. An empty flag string or the unrecognized second dash takes this path. GNU `shell.c:892 parse_shell_options` returns the index **after** a single `-` or `--`. Bare `+` has no option letters and scanning continues. Only then does `shell.c:518–529 main` take the pending command, with positional binding at lines 696–703.

The prototype uses one Niubash command invocation path, including the former `-c -l` special case in `dispatch_launcher_word`. That case had a second parser, `parse_legacy_command_mode`, that stopped immediately after the login flags and also took a marker as command text. In `src/main.rs`, `parse_invocation` consumes one actual terminator before session creation and rebinds command, name and parameters from the preserved tail. Missing text uses the normal usage failure. For a bare `+`, `skip_empty_clusters` uses the launcher's existing value-counting rules to omit empty clusters only in option position, then lets Rubash parse the remaining options. MC1–MC4 cover a terminator in the name slot, ordinary tracing, an empty command and a missing command.

### N · Named option families

N1 and NC1 pass `-o bad` and `-O bad` respectively, followed by `-c :`. Both shells exited 2 with empty stdout. Main used `"bash: line 0: bad: invalid shell option name\n"` for both. Only the uppercase form should produce it. The lowercase reference was `"bash: line 0: bash: bad: invalid option name\n"`. The other cases cover plus forms, post-command options, mixed families, nondefault argv[0], a colon in the name and a flag-only name.

Rubash `src/invocation/mod.rs:414 ShellInvocation::apply_to_executor_before_startup` checks shell flags first, then shopt flags. Both failures at lines 427 and 444 produce the same string. Niubash `src/main.rs:1004–1014` and `:1448–1457` printed the same hard-coded prefix. In GNU `shell.c:492–529 main`, `this_command_name` is set during the `-o` check, which calls `builtins/set.def:476 set_minus_o_option` and `builtins/common.c:202 sh_invalidoptname`. The name is cleared before `shell.c:2119 run_shopt_alist` and `builtins/shopt.def:455 shopt_error`. This explains both the repeated name and the different wording.

The prototype captures the invocation name before shell construction consumes the shim variable. Both normal and REPL command paths use `apply_startup_options`. On an application failure it checks the submitted shell flags in order against Rubash's `OptionsView::list` (the shell family comes from `src/executor/state_views/mod.rs:510 capture_options`). This preserves the original name even with punctuation and disambiguates NC5, which submits `pipefail` to both families. The success path avoids building a table.

## Upstream design and prototype boundary

The branch builds against unchanged Rubash. K and L are host startup changes. The M and N adapters in `src/main.rs` are temporary because the library currently exposes prematurely bound operands and a string error with no family. The permanent fix belongs in the following Rubash interfaces.

- In `ShellInvocation::parse`, make `-c` a pending mode in the common option walk. Consume `-` or `--` exactly once, skip a bare `+` as an empty cluster, and bind the command from the untouched operand slice. Preserve `-o` and `-O` value consumption before testing for an end marker. Retire the host rebinding when updating the engine so a literal command named `--` stays literal.
- Have `apply_to_executor_before_startup` return the rejected family and original name as structured data. Let the host render the invocation name and exit status without consulting the option list on the error path.
- Longer term, let the session builder accept the invocation before fresh option import. Apply the POSIX default, explicit shopt list and permitted environment import in GNU order. The prototype preserves the alias seed only. It does not change import policy for unrelated options.

## Regression checks

### Niubash workspace

All workspace runs used the repository's single-threaded libtest setting in `.cargo/config.toml`. The `--no-fail-fast` flag lets the remaining targets run after a failing target. [Comparison script](c48-niu-clusters-klmn/compare_suites.py) reads each target's final failure list, checks its count against the libtest summary and compares names qualified by target. The [first revised comparison](c48-niu-clusters-klmn/suite-first-run.json) contains the complete failure lists. Both repeats of the revised branch produced identical failure lists. The [second main comparison](c48-niu-clusters-klmn/suite-repeat.json) records the variation on main.

| Workspace run | Targets | Passed | Failed | Ignored | Stopped-job test |
|---|---:|---:|---:|---:|---|
| Main, `9432a81c` | 182 | 1,984 | 26 | 28 | Pass |
| First prototype, `632c7253` | 182 | 1,988 | 26 | 28 | Pass |
| Revised prototype, `8359a011` | 182 | 1,987 | 27 | 28 | Fail |
| Revised prototype, repeat | 182 | 1,987 | 27 | 28 | Fail |
| Main, separate clean checkout | 182 | 1,985 | 25 | 28 | Pass |
| Revised prototype, second repeat | 182 | 1,987 | 27 | 28 | Fail |

The first prototype had the same 26 failing test names as main. All three default workspace runs of the revised prototype had one additional failure compared with the original main run. Its name was `shell::invocation_name_tests::issue1131_stopped_jobs_defer_exit_and_honor_jobs_listing_latch`. The second main run passed `tests/issue953_plugin_after_load_chains.rs::fzf_git_widget_invoked_through_bind_x`, which had failed on the original main and on every default branch run. No tests were filtered to calculate these totals. The default workspace counts alone do not meet a strict per-run threshold.

The [separate library comparison](c48-niu-clusters-klmn/runtime-comparison.json) reproduced the stopped-job failure on unmodified main. Running `cargo test --workspace --lib --locked --no-fail-fast` gave 1,134 passed, 12 failed and 4 ignored on main, and 1,135 passed, 11 failed and 4 ignored on the revised prototype. The stopped-job test was the only difference, this time passing on the branch. In [ten alternating isolated runs per build](c48-niu-clusters-klmn/stopped-job.tsv), all twenty passed. For those runs I used the workspace libtest executable in `crates/niubash-runtime` with `--exact` followed by the full test name and `--test-threads=1`.

The test starts `sleep 5 &`, sends `kill -STOP %1` and checks the stopped state at `crates/niubash-runtime/src/shell_invocation_name_tests.rs:922–930`. Its `test_shell` constructor in `shell_tests.rs:5997` builds a session directly and sets aliases itself. It bypasses the launcher and the changed startup functions. On both builds the failing logs showed `error: Unrecognized option: 'c'` before `kill` reported `No such process`. In the passing main workspace run the same error arrived after the stopped-job checks. This timing dependence is consistent with Rubash's fallback to the current executable for a background `-c` child (`src/executor/compound_exec/background/mod.rs:595–598,997` and `transport/span_and_binary.rs:192–226`). A libtest executable rejects `-c`. I left the job test and the engine untouched.

#### Full workspace with a real background shell

Rubash supports `CARGO_BIN_EXE_rubash` for this test layout (`test_rubash_binary_from_env` in `src/executor/compound_exec/transport/span_and_binary.rs:200`). I repeated the workspace comparison using the same pre-existing sibling Rubash executable for background children on both revisions. Its SHA-256 was `41aa6cede8e5f1223aa1a0d9d9c79a5080039105efb7c1921d3c9622ea2a2cfe`. This environment setting was confined to these supplemental Cargo runs. It was absent from all direct startup probes.

```sh
CARGO_BIN_EXE_rubash="$(realpath ../rubash/target/debug/rubash)" \
  timeout 25m cargo test --workspace --locked --no-fail-fast
```

| Workspace run | Targets | Passed | Failed | Ignored |
|---|---:|---:|---:|---:|
| Main | 182 | 1,985 | 25 | 28 |
| Revised prototype, concurrent with main | 182 | 1,989 | 25 | 28 |
| Revised prototype, standalone repeat | 182 | 1,989 | 25 | 28 |

The [concurrent runs](c48-niu-clusters-klmn/suite-engine-concurrent.json) had equal totals but different names. Both passed the stopped-job test and `issue2859_background_jobs_segment_follows_session_jobs`. The plugin widget test failed only on main. Only the branch timed out in `repl_pty_resize_mid_edit_redraw_chain` waiting for `COLR=120` after the resize at `tests/repl_pty_suite.rs:1182–1184`. That test had passed in every default workspace run.

I then reran the entire revised workspace on its own with the same environment and no source changes. The resize test passed. Compared with the same configured main run, the [complete failure sets](c48-niu-clusters-klmn/suite-comparison.json) were identical, with **25 failures on main and 25 on the branch**, no added or removed failure names and no missing targets. The only size change was four additional passing tests in `tests/startup_files.rs`. Both Cargo processes exited 101. This meets the failure-set threshold under the stated setting. The default full-suite runs above remain variable.

#### Startup coverage and other checks

The four new tests in `tests/startup_files.rs` exercise imported aliases and explicit settings, the startup-file directory literal, command and positional binding, and option-family diagnostics. The existing invalid `-o restricted` test now requires the `-o` wording while still checking empty stdout and status 2. This Linux run left the Windows-specific ignored tests disabled.

The focused run passed all 33 startup-file tests against the saved final executable. I also ran `cargo fmt --check -p niubash`, `cargo fmt --check -p niubash-runtime`, `cargo build --locked` and `sh scripts/check-rename-clean.sh` successfully. For rustfmt on Linux I created the empty `crates/niubash-runtime/src/console_guard/platform` directory locally so it could resolve the existing Windows module path through `../../console_guard_tests.rs`. This required no tracked change.

### Separate upstream fixture run

The harness ran under GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) — UNCALIBRATED. It checks Niubash against the Bash 5.3.20 fixture files from the Rubash checkout above. Its results are separate from the direct system comparisons. For each build, I preserved a copy of the executable before the Cargo tests, then ran the harness in its own output directory.

```sh
NIU_BASH_UPSTREAM_SHELL_BIN="$out/$rev/niu" \
NIU_BASH_UPSTREAM_OUT_DIR="$PWD/target/c48-upstream-$rev" \
bash scripts/run-bash-upstream-with-niubash.sh
```

Both runs completed with **39 passes and 47 failures out of 86**. All runner names, verdicts and exit codes agreed between builds. [Paired fixture results](c48-niu-clusters-klmn/upstream.tsv) show each runner. The script itself returned 0 on both runs, so I read each `results.tsv` and cross-checked its counts against `summary.md`. The repository’s all-green upstream gate remains unmet on both builds.

On each build 31 failing runners had an unexpected-output log containing `recho: command not found` or `zecho: command not found`. Those messages do not account for every failure. `run-alias` and `run-invocation` passed on both builds. The two `run-shopt.unexpected.log` files were byte-identical and showed differences for `checkhash` and `xpg_echo`.
