# C47 · Niubash startup divergences I and J

**GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu) · UNCALIBRATED**

The prototype matched all **25 of 25** cases on stdout bytes, stderr bytes and exit status. On unmodified `main`, **19 diverged** and the six controls matched. The system executable was `/usr/bin/bash`. This result applies to this Linux environment.

| Group | Cases | Main mismatches | Prototype mismatches |
| --- | ---: | ---: | ---: |
| I · profile unset and startup path selection | 13 | 9 | 0 |
| J · prompt import and reassignment | 12 | 10 | 0 |

On main, the shell still ran the inherited file after the profile unset `BASH_ENV`. In I4 that file terminated the shell with status 19. In J6, simply importing `PS1` caused the init file to take a branch that exited with status 23. Both now reach the command body and exit 0.

**The final branch and main have the same 27 failing tests.** Five new regression tests passed. [Full counts and failure names](#workspace-verification) include the intermediate run and the separate upstream gate.

## Why these diverged

Line numbers in this section refer to unmodified Niubash [9432a81c](https://github.com/unixwin/niubash/tree/9432a81c366baecc0e9d732aca37cac77cfb7b69) and [Rubash 305f14c0](https://github.com/unixwin/rubash/tree/305f14c0d43e6380fdd6825da6b3515f0367f0a2). The C references are to Rubash’s vendored `third_party/bash/` source. They explain the intended ordering. I confirmed the initial cases in both clusters before tracing either path, then added probes for the related expansion and export behavior.

### I · The host reread the process environment after unset

In [`Shell::new_with_script_name`](../crates/niubash-runtime/src/shell.rs), Niubash constructs a Rubash session and normalizes `HOME`. Rubash’s `src/api/session/builder.rs:243 SessionBuilder::build` calls `Executor::new`. Its `src/executor/init/mod.rs:150 new_inner` imports the environment into a variable table. Rubash keeps session changes private. For example, `src/builtins/set/unset.rs:165 unset_name` removes the binding and its attributes and calls `src/executor/local_helpers.rs:301 unset_session_env` to update the session overlay. The original process entry can still exist.

Niubash’s `crates/niubash-runtime/src/shell.rs:3040 Shell::source_non_interactive_env` already runs the login profile before selecting a file. At line 3063, `source_non_interactive_startup_file` asks `VariablesView::resolved_value` for each of `NIU_ENV` and `BASH_ENV`. Rubash’s `src/executor/state_views/mod.rs:499 view_resolved_value` includes the session table in that read. On `None`, Niubash retried the read with `std::env::var`. That is precisely when a profile unset brought back the inherited filename. An empty assignment returned `Some("")` and was filtered out **after** the fallback. An assignment to another path returned `Some(path)` and won directly. I1 shows the stale file running even though the body still sees an unset variable.

There were related reads in the same code path. `execute_env_file` (line 2974, interactive POSIX `ENV`) and `expand_env_file_value` (line 3149, names inside a path) also consulted the process on a miss. Both file-loading paths called `normalize_executor_home_env` again after the profile. It could refill a cleared `HOME` from the original home directory. I7 isolates parameter expansion, and I8/I9 isolate that second normalization.

GNU `shell.c:1147 run_startup_files` runs the profile first and reads `BASH_ENV` via `variables.c:2495 get_string_value` at `shell.c:1218`. The lookup uses only the shell binding. `shell.c:1103 execute_env_file` checks both the input and the expanded name before sourcing.

### J · Prompt cleanup belongs before the first profile

Niubash owns startup when embedding Rubash. In [`src/main.rs`](../src/main.rs), the direct script route, `run_shell_invocation` and `run_stdin_script` converge on `Shell::source_non_interactive_env`. The latter went directly from the internal respawn check to the login profile and init file. The inherited prompt was still bound and exported. This changed `${PS1-unset}`, `[[ -v PS1 ]]`, the environment of a child process, and even whether a later ordinary assignment is exported.

Rubash’s **standalone** `src/main_startup/startup_files.rs:227 run_startup_files` already removes both prompts on fresh noninteractive startup at lines 268–270. The embedded host never runs that binary’s startup routine. GNU `shell.c:660–663 main` unbinds `PS1` and `PS2` before calling `run_startup_files` at line 722. Clearing the variables after the profile would discard a legitimate assignment in J4.

## Prototype

[Commit c5322b08](https://github.com/unixwin/niubash/commit/c5322b08865b92c3ae8e09f5f0081f6230e176b6) changes the host’s [`shell.rs`](../crates/niubash-runtime/src/shell.rs). Rubash, the dependency lock and the parent process environment are unchanged by the fix.

1. **Unbind prompts on fresh noninteractive entry.** In `source_non_interactive_env`, the internal respawn return stays first. Then `VariablesView::unset` drops `PS1` and `PS2` before any profile. Rubash’s `src/executor/state_views/mutations.rs:92 view_unset_variable` uses builtin unbinding, including removal of the export attribute. This matters for J8. Interactive startup stays separate, respawns keep their parent’s post-startup state, and later assignments survive.
2. **Select once from current variables.** After the profile, `source_non_interactive_startup_file` passes the eligible names in priority order to `execute_env_file`. It takes the first nonblank session value. `NIU_ENV` retains precedence, POSIX/sh mode still excludes `BASH_ENV`, and interactive POSIX `ENV` uses the same lookup. Selection happens before path resolution, so an unavailable selected file never causes a lower-priority file to run.
3. **Expand against the same session.** `expand_env_file_value` resolves plain parameters through the variable view. Startup no longer normalizes `HOME` again after a profile. `resolve_non_interactive_env_path` returns `None` for an empty expansion, preventing an accidental lookup of the working directory. The shared completion-directory caller skips that result as well. Existing tilde handling, file checks and startup exit propagation remain in place. The prototype keeps the existing single-pass parameter syntax and does not implement the rest of GNU word expansion.

[Five regression tests](../tests/startup_files.rs) cover selector precedence after unset, indirect path expansion, profile changes to `HOME`, prompt timing and export state, and fresh versus interactive and respawned shells. I compiled the extended test file against the saved main binary separately. All five failed there. The focused branch run of `CARGO_PROFILE_TEST_DEBUG=0 cargo test --locked --test startup_files` passed all 34 tests.

### Two existing tests asserted the opposite behavior

The first branch run failed two assertions in [`tests/issue117_foreign_ps1.rs`](../tests/issue117_foreign_ps1.rs). Both required `-c` to expose an imported prompt when no init file was present. I added their original shell commands to the differential runner as J9 and J10. **GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu), UNCALIBRATED** printed `[]` in J9 and returned 1 with no output in J10. The prototype already produced both results.

Commit `6203c603` updates both tests, with no further runtime changes. They check that `-C` preserves the exact custom prompt, that plain `-c` starts with an unset prompt and that the script can set even a Git Bash prompt literally without evaluating it. All five tests in the file passed against the prototype. No cases were disabled or marked ignored.

## Reproduce

Use the checkout root, Python 3.10 or newer, and the same sibling Rubash checkout for both builds. The root Cargo path override resolves `../rubash` at `305f14c0d43e6380fdd6825da6b3515f0367f0a2` here. Both builds used it unchanged. It differs from the release pin in `scripts/release/rubash-pin.json`. The toolchain was `rustc 1.101.0 (4fe83d837 2026-12-22)` and `cargo 1.101.0 (6b5fa4792 2026-12-16)`.

```sh
git worktree add --detach ../niubash-c47-main 9432a81c366baecc0e9d732aca37cac77cfb7b69
(cd ../niubash-c47-main && cargo build --locked)
cargo build --locked
probe=cloud-reports/c47-niu-clusters-ij/compare.py
python3 -B "$probe" ../niubash-c47-main/target/debug/niu
python3 -B "$probe" target/debug/niu
```

[`cases.py`](c47-niu-clusters-ij/cases.py) defines the profile, init and body scripts. [`compare.py`](c47-niu-clusters-ij/compare.py) launches each shell directly with a fresh temporary home and working directory. It supplies `HOME`, `PATH=/usr/bin:/bin`, `LC_ALL=C`, the case-specific variables and, except for J9/J10, `BASH_ENV`. Login probes also read this host’s `/etc/profile`. The runner adds `--login` for any profile. It uses `-c` unless the table specifies a file or `-s` for piped input. Each process has a 10-second timeout.

The runner captures stdout and stderr separately as bytes, preserves trailing newlines and compares both streams and the integer exit status as a tuple. It prints both tuples for every case, returning 1 on any mismatch and 0 on full agreement. No prompt text, diagnostic or path is normalized.

## Probe evidence

**UNCALIBRATED · /usr/bin/bash · GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)**

The two output columns show exact stdout bytes in Python notation. A literal `\n` represents one LF. Each cell has empty stderr and status 0 unless it explicitly gives different values. The last column is shared only where the reference and prototype tuples matched exactly.

### I · Noninteractive login

Unless the row says otherwise, the profile is `.bash_profile`. The inherited file prints `inherited`, the alternate file prints `replacement`, and the optional `NIU_ENV` file prints `host`. The body prints `${BASH_ENV+set}` except in the two `HOME` probes. I5 and I6 check how Niubash’s extension hands control back to normal startup once removed. GNU Bash ignores `NIU_ENV`.

| Case | Profile action or control | Main | Reference and prototype |
| --- | --- | --- | --- |
| I1 | `unset BASH_ENV` in `.bash_profile` | `b'inherited\nbody <>\n'` | `b'body <>\n'` |
| I2 | `unset -v BASH_ENV` in `.bash_login`, script file | `b'inherited\nbody <>\n'` | `b'body <>\n'` |
| I3 | Function unsets `BASH_ENV` in `.profile`, `-s` | `b'inherited\nbody <>\n'` | `b'body <>\n'` |
| I4 | Replace then unset `BASH_ENV`. Old file exits early | `b''`, stderr `b'stale\n'`, status 19 | `b'body <>\n'` |
| I5 | Unset `NIU_ENV` only, keep `BASH_ENV` | `b'host\nbody <set>\n'` | `b'inherited\nbody <set>\n'` |
| I6 | Unset both file selectors | `b'host\nbody <>\n'` | `b'body <>\n'` |
| I7 | Unset `C47_FILE` with literal `BASH_ENV=${C47_FILE}` | `b'inherited\nbody <set>\n'` | `b'body <set>\n'` |
| I8 | Unset `HOME` with literal `BASH_ENV=${HOME}/.c47-init` | `b'inherited\nhome <set>\n'` | `b'home <>\n'` |
| I9 | Same path, assign empty `HOME` | `b'inherited\nhome <set>\n'` | `b'home <set>\n'` |
| I-empty | `BASH_ENV=` | `b'body <set>\n'` | `b'body <set>\n'` |
| I-replace | Assign alternate file | `b'replacement\nbody <set>\n'` | `b'replacement\nbody <set>\n'` |
| I-keep | Leave inherited path alone | `b'inherited\nbody <set>\n'` | `b'inherited\nbody <set>\n'` |
| I-expand | Leave indirect path and `C47_FILE` alone | `b'inherited\nbody <set>\n'` | `b'inherited\nbody <set>\n'` |

### J · Noninteractive prompt import

The init and body probes use `${PS1-unset}`, so an imported empty string is distinguishable from absence. J4 intentionally starts with an empty prompt to avoid the distribution’s interactive setup in `/etc/profile`. J5 and J8 use `/usr/bin/printenv PS1` as a child and print its status.

| Case | Startup observation or control | Main | Reference and prototype |
| --- | --- | --- | --- |
| J1 | Observe inherited `from-env` before any assignment | `b'init <from-env>\nbody <from-env>\n'` | `b'init <unset>\nbody <unset>\n'` |
| J2 | Observe inherited empty string, script file | `b'init <>\nbody <>\n'` | `b'init <unset>\nbody <unset>\n'` |
| J3 | Observe, then assign `PS1=local`, `-s` | `b'init <from-env>\nbody <local>\n'` | `b'init <unset>\nbody <local>\n'` |
| J4 | Login profile observes then sets `PS1=login` before init | `b'profile <>\ninit <login>\nbody <login>\n'` | `b'profile <unset>\ninit <login>\nbody <login>\n'` |
| J5 | Read imported prompt in child before assignment | `b'from-env\nchild=0\nbody <from-env>\n'` | `b'child=1\nbody <unset>\n'` |
| J6 | Diagnose and exit if `[[ -v PS1 ]]` | `b''`, stderr `b'prompt\n'`, status 23 | `b'body <unset>\n'` |
| J7 | Observe `PS1=one` and `PS2=two` together | `b'one/two\nbody <one>\n'` | `b'unset/unset\nbody <unset>\n'` |
| J8 | Ordinary assignment, then check child export | `b'local\nchild=0\nbody <local>\n'` | `b'child=1\nbody <local>\n'` |
| J9 | Issue #117 custom prompt, no init file, print in brackets | `b'[\\u@\\h:\\w\\$ ]\n'` | `b'[]\n'` |
| J10 | Issue #117 foreign prompt, no init file, test equality | `b'visible\n'` | `b''`, stderr `b''`, status 1 |
| J-absent | No inherited `PS1` | `b'init <unset>\nbody <unset>\n'` | `b'init <unset>\nbody <unset>\n'` |
| J-export | Explicitly export `PS1=chosen`, check child | `b'body <chosen>\nchosen\n'` | `b'body <chosen>\nchosen\n'` |

## Workspace verification

I started the baseline build and test run at `9432a81c`, before changing any tracked files. I used the repository’s single-threaded test configuration and the same command for all three runs. Disabling test debug info kept the many linked test executables smaller. The binaries used for the differential runs came from `cargo build --locked`.

```sh
CARGO_PROFILE_TEST_DEBUG=0 cargo test --workspace --locked --no-fail-fast
```

| Revision | Passed | Failed | Ignored | Total |
| --- | ---: | ---: | ---: | ---: |
| Unmodified main `9432a81c` | 1,983 | 27 | 28 | 2,038 |
| Prototype, original issue #117 assertions `c5322b08` | 1,985 | 30 | 28 | 2,043 |
| Final branch tests `6203c603` | 1,988 | 27 | 28 | 2,043 |

**The final failure set is identical to main’s.** I summed the 182 libtest summaries per run and checked the failure lists by target and full test name. Main and the final branch each failed 15 tests in `niubash` and 12 in `niubash-runtime`, across 12 failing targets. All three Cargo runs returned 101. The five added cases account for the increase in total tests.

The intermediate run had three additional failures. Two were the issue #117 expectations documented above. The third was `issue985_window_form_dies_by_signal_with_history_and_trap`, which saw exit 129 instead of a SIGHUP termination. I ran that unchanged test ten times per saved binary, alternating main and prototype with `NIU_INTERACTIVE_TESTS=1`. All 20 isolated attempts passed. The final workspace run also passed that test. I did not change hangup handling.

The shared failures include two interactive PS1 tests in `issue806_prompt_reeval`. Both baseline logs show a failed `cd ../../start` and a timeout waiting for a different directory in the prompt. Other baseline diagnostics include `niu: command not found` in `smoke_version` and a read-only filesystem error in `plugin_sources`.

<details>
<summary>Workspace failures shared by main and the final branch</summary>

```text
tests/issue153_root_slash_arg.rs  bare_slash_argument_reaches_children_verbatim
tests/issue359_startup_pty.rs  restricted_repl_defers_until_rc_and_restricts_prompt_command_and_body
tests/issue742_completion_zsh.rs  issue741_pty_prefix_inflated_set_keeps_multi_column_grid
tests/issue769_suspend_cycle.rs  issue769_pty_ctrl_z_stops_and_fg_resumes_nested_shell
tests/issue806_prompt_reeval.rs  ps1_command_substitution_reevaluates_per_prompt
tests/issue806_prompt_reeval.rs  ps1_w_escape_tracks_directory
tests/issue953_plugin_after_load_chains.rs  fzf_git_widget_invoked_through_bind_x
tests/issue965_966_fixture_upgrades.rs  fzf_git_widget_key_press_lists_candidates
tests/issue977_ctrl_c_during_bind_x_widget.rs  ctrl_c_after_widget_returns_discards_line
tests/issue977_ctrl_c_during_bind_x_widget.rs  ctrl_c_during_slow_widget_with_ignored_int_keeps_line
tests/issue977_ctrl_c_during_bind_x_widget.rs  ctrl_c_during_slow_widget_with_trap_keeps_line
tests/issue977_ctrl_c_during_bind_x_widget.rs  ctrl_c_without_widget_discards_line
tests/plugin_sources.rs  oh_my_bash_source_add_load_and_fallback_lifecycle
tests/smoke.rs  smoke_version
tests/theme_preview_channel.rs  hung_theme_is_killed_at_the_render_timeout
unittests src/lib.rs  associate::associate_tests::tests::register_adds_sh_and_bash_open_with_without_clobbering_default_or_bats
unittests src/lib.rs  associate::associate_tests::tests::remove_verifies_install_root_ownership_before_cleaning_up
unittests src/lib.rs  associate::associate_tests::tests::status_reports_candidates_user_choice_and_ownership
unittests src/lib.rs  git_prompt_cache::tests::issue643_bare_repo_yields_no_segment
unittests src/lib.rs  git_prompt_cache::tests::issue643_non_repo_dir_renders_no_segment
unittests src/lib.rs  plugins::distros::tests::apply_activates_assets_on_an_installed_manager
unittests src/lib.rs  plugins::sources::tests::sync_sources_honors_the_caller_fetch_budget
unittests src/lib.rs  plugins::sources::tests::verb_fetch_budget_bounds_an_explicit_fetch_by_default
unittests src/lib.rs  shell::invocation_name_tests::issue1131_stopped_jobs_defer_exit_and_honor_jobs_listing_latch
unittests src/lib.rs  shell::tests::issue2859_background_jobs_segment_follows_session_jobs
unittests src/lib.rs  winuxcmd::path_order_tests::issue1067_host_gcm_candidates_include_standard_locations
unittests src/lib.rs  winuxcmd::path_order_tests::issue1109_host_gcm_candidates_include_ucrt64_locations
```

</details>

### Additional checks

- `cargo fmt --check --all` and `sh scripts/check-rename-clean.sh` passed. The runtime formatting check initially failed to resolve a Windows-only test module. Creating the empty directory `crates/niubash-runtime/src/console_guard/platform` let rustfmt follow the existing `../../console_guard_tests.rs` path. No tracked file was needed for that workaround. The default Git whitespace check flagged the carriage returns in the added lines of `tests/startup_files.rs`. I kept that file’s existing CRLF convention. `git -c core.whitespace=cr-at-eol diff --check main` passed.
- The repository’s separate [upstream runner](../scripts/run-bash-upstream-with-niubash.sh) had **39 passed, 47 failed out of 86** on each saved debug binary. All runner names and pass/fail verdicts matched between the two `results.tsv` files. This gate is **not green**. For example, both `run-ifs` logs reported `recho: command not found`. The script’s process status was 0 even with failures, so the counts come from its TSV. It checks vendored fixtures. The driver was `/usr/bin/bash`, **GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu), UNCALIBRATED**.

To repeat the upstream check, set `NIU_BASH_UPSTREAM_SHELL_BIN` to the absolute path of each saved `niu` binary and `NIU_BASH_UPSTREAM_OUT_DIR` to a separate absolute output directory for each build, then run `timeout 600 /usr/bin/bash scripts/run-bash-upstream-with-niubash.sh` from the checkout root.

<details>
<summary>Upstream runners that failed on both builds</summary>

```text
run-array run-array2 run-assoc run-braces
run-builtins run-case run-comsub run-comsub-posix
run-comsub2 run-cond run-coproc run-dollars
run-errors run-execscript run-exp-tests run-extglob
run-glob-bracket run-glob-test run-heredoc run-history
run-ifs run-intl run-iquote run-more-exp
run-nameref run-new-exp run-nquote run-nquote1
run-nquote2 run-nquote3 run-nquote4 run-nquote5
run-posixexp run-posixexp2 run-posixpipe run-printf
run-quote run-read run-rhs-exp run-rsh
run-shopt run-test run-tilde run-tilde2
run-type run-varenv run-vredir
```

</details>
