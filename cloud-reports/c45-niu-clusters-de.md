# C45 · Niubash startup, clusters D and E

**UNCALIBRATED — GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu), `/usr/bin/bash`**. This label applies to every system-shell comparison below and to both raw transcripts. The repository's separate WSL calibration was unavailable on this Linux host.

The prototype matches the system shell on **31 of 31** cases. On unmodified main, all 18 D cases and all 9 E cases differed. Four controls matched on main and on the final build. The main changes are to establish the invocation name before sourcing startup files, to respect the lifetime of the dynamic `BASH_ARGV0` binding, and to keep the pending command separate from its editable shell variable.

I reconstructed the probes from the two symptoms and confirmed both failures with the unmodified binary before designing the fix. The [first committed baseline](https://github.com/unixwin/niubash/commit/21716637) covers D1–D15, E1–E9 and C1–C3. I added the file cases while checking the effect of changing source frames, then replayed the expanded set against the preserved main binary.

## Reproduce

Both repositories use the branch `codex/c45-niu-clusters-de`. Niubash's root Cargo manifest uses a path override for `../rubash`. Use the pair in each row together. The main run used the clean sibling checkout at its own `origin/main`, as confirmed by the binary's version banner. The release pin on Niubash main points to a different revision. The prototype updates that pin to the companion commit. The path dependency has the same package version, so the root lockfile did not change.

| Build | [Niubash](https://github.com/unixwin/niubash) | [Rubash](https://github.com/unixwin/rubash) |
|---|---|---|
| Main | [`9432a81c`](https://github.com/unixwin/niubash/commit/9432a81c366baecc0e9d732aca37cac77cfb7b69) | [`305f14c0d`](https://github.com/unixwin/rubash/commit/305f14c0d43e6380fdd6825da6b3515f0367f0a2) |
| Prototype code | [`e62c6786`](https://github.com/unixwin/niubash/commit/e62c67863491ffd3010b7d0a7413e1fc74eb0f91) | [`2cd507318`](https://github.com/unixwin/rubash/commit/2cd507318e1de1f9a2b73945f4c124448a1199ed) |

From the prototype Niubash checkout, with both siblings in place, run the following. To check main, build the main pair in separate sibling directories and pass its `niu` binary to the same runner. A difference makes the runner exit 1.

```sh
python3 scripts/release/verify-rubash-pin.py
cargo build --locked
target/debug/niu --version
python3 cloud-reports/c45-niu-clusters-de/run.py target/debug/niu
```

[run.py](c45-niu-clusters-de/run.py) contains the complete argv, stdin, environment and startup programs. [name.sh](c45-niu-clusters-de/name.sh) and [flags.sh](c45-niu-clusters-de/flags.sh) are the shared shell fixtures. Each pair runs in a fresh temporary directory with the same literal process `argv[0]` of `engine` supplied by the parent. No output paths or names are rewritten. The parent sets only `HOME`, `LC_ALL=C`, `PATH=/usr/bin:/bin` and the listed case variables, including `BASH_ENV=./startup` when used. This avoids accidental profile or variable inheritance.

The comparison is exact equality of **(stdout bytes, stderr bytes, return code)**, including trailing newlines. [Before](c45-niu-clusters-de/before.txt) and [after](c45-niu-clusters-de/after.txt) show the actual Python byte literals for each process. The reference tuples also matched between the two runs.

| UNCALIBRATED — GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu) | Main identical | Prototype identical | Main mismatches by stdout / stderr / status | Prototype mismatches |
|---|---:|---:|---:|---:|
| D | 0/18 | 18/18 | 18 / 1 / 0 | 0 / 0 / 0 |
| E | 0/9 | 9/9 | 9 / 0 / 0 | 0 / 0 / 0 |
| Controls | 4/4 | 4/4 | 0 / 0 / 0 | 0 / 0 / 0 |

D1 writes the entry name to stderr. D15 also checks the real missing-file diagnostic, including the line number. D8 exits 7 on both shells in both runs. Every other case exits 0.

## D · Which name survives a source frame?

In these cases the shell has no script operand when `-s` is used. The startup file **does** have a filename. Niubash's `Shell::source_file_into_current_shell` in `crates/niubash-runtime/src/shell.rs:3507` evaluates a dot command. This is how the first source frame can run before a line of stdin has been read.

The paired names in this table are `$0` and `$BASH_ARGV0`. Arrows separate observations within a process. The complete streams are in the transcripts above.

| Case | Trigger | Main | Prototype and UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
|---|---|---|---|
| D1–D3 | Explicit stdin, with and without arguments, or nested source during startup | `rubash rubash` at startup and afterwards. In D3 the nested file sees `./startup ./startup` | `engine engine` throughout |
| D4–D6 | Prefix `source` or `.` with `BASH_ARGV0=seed`, including a local positional argument and a nested startup call | D4 and D5 show `engine engine → seed seed`. D6 starts with the startup filename | `engine seed → engine engine` |
| D7, D11, D13 | Assign `real` to the live dynamic variable, then read it from a file or command body | Stale reader name, explicit `-c` name or inherited name reappears | `real real` persists |
| D8, D15 | Prefix a no-op or a failing source | `seed seed` after the command | `engine engine` |
| D9, D14 | Reassign after unset, or use a function local | `seed seed` while the plain binding is visible | `engine seed` |
| D10, D12 | Unset an imported name, or import an empty name | Resurrected variable, or `rubash rubash` | `$0` remains `import` with the variable absent, or both names are empty |
| D16–D18 | Direct and option-delimited file entry, including an unset followed by a plain assignment | Wrong startup name or clobbered plain binding | `$0` is `name.sh` and a plain `seed` survives |

The controls separate real imports from temporary bindings. C1 imports `inherited`, C2 assigns `real` inside a sourced file, C3 supplies a `-c` name overriding the import, and C4 checks the file-only rebind following a startup assignment. In particular, an environment import really can set `$0`. D4 reproduces the leak by giving only the `source` command a temporary value.

### Cause and fix

1. **Startup order.** On main, `Shell::new_for_stdin_script[_fast]` (`crates/niubash-runtime/src/shell.rs:728,745`) deliberately leaves the script name absent. `src/main.rs::run_shell_invocation` sources the environment file before Rubash's `src/script_driver/mod.rs:6950 run_stdin_script` fills it. The no-argument reader had its own early bind. The shared `src/main.rs:1442 bind_stdin_name` now fills a missing name on both paths before sourcing. An inherited name, including an empty string, takes precedence. Existing respawn names are preserved.
2. **Source frames.** Rubash's `src/builtins/source/execution/with_args.rs:5 execute_source_with_args` used a literal `rubash` fallback for `__RUBASH_TOP_LEVEL_NAME`, copied the old reader filename into `BASH_ARGV0`, then restored the old variable on return. This could hide a prefix value, discard a genuine assignment or undo an unset. It now takes the resolved caller identity before pushing the reader and restores only reader and source state. The source stack and positional-argument rules remain in place.
3. **Assignment ownership.** `src/executor/temporary_assignments/mod.rs:237 apply_temporary_assignments` shares the assignment machinery with durable writes. In `entry.rs:438 apply_shell_assignment`, every successful `BASH_ARGV0` write used to update `__RUBASH_ARGV0_AFTER_UNSET`, which outlived the temporary binding. The write now requires the live global dynamic cell. The corresponding read in `src/executor/dynamic_arrays/assoc_and_declare/sync_and_declare/declare_args.rs:30 script_name_value` checks scope and unbinding. `src/executor/dynamic_arrays/mod.rs:166 script_name_value_from_env` skips the ordinary shadow when expanding `$0`.
4. **File boundary.** The first prototype exposed a regression in C4 once source stopped undoing real writes. The body printed `inside real real <>` where file entry should have produced `inside name.sh name.sh <>`. Both file routes now use `src/main.rs:396 run` → `run_shell_invocation`. Rubash's `src/invocation/mod.rs:414 apply_to_executor_before_startup` supplies the temporary script name and `:607 finish_startup` rebinds it for file entry. The latter respects an already detached variable. A `-c` name is bound once before startup.

The relevant GNU owners in Rubash's `third_party/bash` are `shell.c:1779 set_shell_name`, `shell.c:696–726 main`, `shell.c:1613 open_shell_script`, `builtins/evalfile.c:253–257 evalfile_internal`, and `variables.c:1520 get_bash_argv0`, `:1528 assign_bash_argv0`, `:1548 set_argv0`, `:3536 assign_in_env` and `:3788 unbind_variable`.

## E · What controls the c in $-?

The table follows the flags from startup entry through the edit to the body. E7 observes only the body and E8 has an empty command.

| Case | Invocation and edit | Main | Prototype and UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
|---|---|---|---|
| E1 | `-c`, unset | `hB → hB → hBc` | `hBc` throughout, variable stays unset |
| E2 | Named `-c`, set to `late` | `hB → hBc → hBc`, body sees original text | `hBc` throughout, body sees `late` |
| E3 | `-s`, set to `late` | `hBs → hBcs → hBcs` | `hBs` throughout |
| E4 | File, set to empty | `hB → hBc → hBc` | `hB` throughout |
| E5 | `-sc`, inherited text, unset | `hBcs → hBs → hBcs` | `hBcs` throughout, startup sees the command, body sees unset |
| E6 | Implicit stdin, set to `late` | `hBs → hBcs → hBcs` | `hB → hB → hBs` |
| E7 | `-c`, unset in the body | `hB` | `hBc` |
| E8 | Empty `-c`, unset | `hB → hB` | `hBc → hBc` |
| E9 | `-s`, inherited text, unset | `hBcs → hBs → hBs` | `hBs` throughout |

On main, Niubash `src/main.rs:1039–1056 run_shell_invocation` wrote the command string after the startup chain. Rubash `src/executor/prompt_expansion.rs:695 shell_option_flags` asked whether that editable variable existed. Either defect was observable independently. E7 bypasses startup entirely, and E8 distinguishes a present empty string from an absent binding.

Rubash now binds the entry-encoded text in `ShellInvocation::apply_to_executor_before_startup`. The parsed command remains the executable input. The `__RUBASH_IS_C` host write sets `ShellState::invocation_command` in `src/executor/public_accessors/mod.rs`. Initialization, cloning and whole-table restoration carry the mode just as they do for other invocation flags. `shell_option_flags` reads that boolean, appending `c` before `s`. Niubash no longer rewrites the variable after startup. The legacy login route in `dispatch_launcher_word` seeds it before profiles, and `run_stdin_script` defers implicit `s` until startup returns.

GNU `shell.c:920,928 parse_shell_options` records explicit mode, `variables.c:638–639 initialize_shell_variables` binds the command, `shell.c:722,780–790 main` runs startup before inferring stdin, and `flags.c:294–307 which_set_flags` tests `want_pending_command` and `read_from_stdin`.

## Verification

The runs used Linux 6.18.64 x86_64, rustc 1.101.0 and Python 3.12.14. The baseline and prototype used the same Cargo target directory and the repository's single-threaded libtest setting. Test-profile debug information was disabled on both. I ran the default workspace selection with no filters and left ignored tests ignored. From each Niubash checkout, write to a distinct log and keep Cargo's exit status.

```sh
export CARGO_PROFILE_TEST_DEBUG=0
export CARGO_TARGET_DIR="$test_target"
timeout -k 30s 30m cargo test --workspace --locked --no-fail-fast >"$log" 2>&1
```

[Compare the logs](c45-niu-clusters-de/suite.py) with `python3 cloud-reports/c45-niu-clusters-de/suite.py main.log branch.log`. The script sums libtest summaries, checks the failed targets against Cargo's final list and compares the pairs of target and test name. A failure unique to the branch makes the comparison exit 1.

| Niubash workspace | Passed | Failed | Ignored | Failed targets | Cargo exit |
|---|---:|---:|---:|---:|---:|
| Unmodified main | 1,981 | 29 | 28 | 14 | 101 |
| Prototype | 1,987 | 27 | 28 | 12 | 101 |

**The branch added zero failures.** [The full failure sets](c45-niu-clusters-de/suite.txt) show 27 shared failures and two unique to main. On main, `epochrealtime_beats_external_date_for_timing` reported a ratio of 40.3 against a threshold of 50 and `issue985_window_form_dies_by_signal_with_history_and_trap` saw exit 129 instead of a SIGHUP termination. Both passed on the branch. A single run of each build cannot establish that the patch fixed those tests.

All four new [startup regression tests](../tests/startup_identity.rs) passed. The clean debug binary and the workspace test binary reproduced the same [after transcript](c45-niu-clusters-de/after.txt) byte for byte. The preserved main binary reproduced the [before transcript](c45-niu-clusters-de/before.txt). Both replays used **UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)**.

The locked build, `cargo fmt --check -p niubash`, `sh scripts/check-rename-clean.sh` and the Rubash pin check passed. In the Rubash checkout, `cargo test -p rubash --lib --locked -- dollar_flags_tests argv0_shadow invocation::tests` passed all 30 selected tests. This was a focused engine run.

### Separate upstream fixture gate

The repository's upstream gate remains red on this host. Each build passed **39 of 86** runners and failed **47 of 86**. The [per-runner verdicts and exit codes](c45-niu-clusters-de/upstream.tsv) agree for every runner. For example, both `run-read` logs report `recho: command not found`. The harness uses the bundled Bash fixtures as expected output. **UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)** drives the harness.

```sh
NIU_BASH_UPSTREAM_SHELL_BIN="$niu_binary" \
NIU_BASH_UPSTREAM_OUT_DIR="$output_directory" \
/usr/bin/bash scripts/run-bash-upstream-with-niubash.sh
```

I used the saved main binary and the final debug binary with separate output directories. The 12-minute limit on the main run elapsed after 85 completed runners. I ran the one remaining runner, `run-vredir`, with the same harness in a fresh directory. The branch completed in one run. I checked that each build had one result for every runner, using the harness's `results.tsv` to count failures.
