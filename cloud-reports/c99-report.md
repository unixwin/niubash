# C99 · Group H startup files and editing

All five probes match GNU Bash 5.4-devel `fbf370326d` byte for byte. F09–F12 diverged on unmodified main. B33 already returned 12 under a PTY and received no implementation change.

Both repositories use `codex/c99-b54-startup-editing`. Only these two branches were pushed. No PR or merge was made.

| Repository | Unmodified main | Tested implementation |
| --- | --- | --- |
| [unixwin/niubash](https://github.com/unixwin/niubash/tree/codex/c99-b54-startup-editing) | `9432a81c366baecc0e9d732aca37cac77cfb7b69` | `c5b6108854245c787514178b7845f94eba30dcdd` |
| [unixwin/ruline](https://github.com/unixwin/ruline/tree/codex/c99-b54-startup-editing) | `6ac3769e0f0cb8d34d3a477cdc0e51bc0f0b726c` | `df33eec5fb4da90062fd24c94fcd5f08fdaab50e` |

## Probe results

The triples give `[stdout, stderr, exit]`. Each `\n` represents one LF. The last column also gives the exact expected T73 result.

| Probe | Verdict | Unmodified Niubash main | C99 and GNU Bash 5.4-devel |
| --- | --- | --- | --- |
| F09 | implemented | `["","",1]` | `["shell-expand-and-requote-line\n","",0]` |
| F10 | implemented | `["","",0]` | `["XDG\n","",0]` |
| F11 | implemented | `["fallback\n","",0]` | `["profile\nlogout\n","",0]` |
| F12 | implemented | `["set bell-style audible\n","",0]` | `["set bell-style visible\n","",0]` |
| B33 | already-aligned | `["","",12]` | `["","",12]` |

The first run used the supplied scripts on unmodified main before any implementation edits. [The replay script](../scripts/c99/probes.py) starts a fresh `"$SH" --noprofile --norc -c "$script" p` with empty stdin, an absolute `SH`, `PATH=/usr/bin:/bin`, `LC_ALL=C`, `TZ=UTC`, `TERM=dumb` and a new working directory as `HOME`. It compares the two byte streams separately without trimming. F10–F12 get all five specified one-line fixtures with LF endings. B33 runs the supplied `script -qec` command under util-linux 2.41.5. Replaying against both binaries gave the same results.

## Building and replaying

**Run the preparation step once before Cargo on this branch**, including in a fresh CI checkout. Use full sibling clones of `niubash`, `ruline` on the named C99 branch and `rubash` containing commit `305f14c0d43e6380fdd6825da6b3515f0367f0a2`. From the Niubash root on Linux, run

```sh
python3 scripts/c99/prepare.py
cargo build --locked --bin niu
python3 scripts/c99/probes.py target/debug/niu
```

[Preparation](../scripts/c99/prepare.py) creates ignored working copies in `vendor/c99`. The branch's Cargo configuration points there, so a checkout missing this step cannot build. A second run verifies patch applicability in reverse without rewriting either sibling. The setup and locked dependency resolution were also checked on fresh local clones.

- **Ruline** owns the new command name, quoting and XDG inputrc selection. Niubash main uses `ff34aee5504e490842b813bab2f2c32570d76610`. The helper applies only the `readline-abi` changes from Ruline main through the C99 revision to that pin. This keeps intervening editor, completion and history changes out of the Niubash binary.
- **Rubash** owns the built-in function list, the first `bind` read before a prompt, the expansion fields and the logout guard. Its checkout on the baseline lacked hooks for those operations. The [engine patch](../scripts/c99/rubash.patch) exposes the needed session methods on the private copy of the same engine revision. Niubash supplies startup policy and registers the Ruline command. No third repository was pushed. The release pin and workflows remain unchanged. Upstream adoption of the hooks or the same preparation step is needed for builds outside this setup.

## What changed

- **F09** (`a6421d84`) registers `shell-expand-and-requote-line` with no default key. It shares history, alias and word expansion with `shell-expand-line`. Ruline requotes individual fields before they are joined. A live PTY check bound Ctrl-T via the XDG inputrc and expanded `echo "$VAL"` into `echo 'a  b'`, preserving both spaces on execution.
- **F10** (`2fa8a809`) adds `bash/bashrc` under the configuration directory when the interactive startup paths lack both `.niubashrc` and `.bashrc`. The existing `.bashrc` opt-in, explicit rc path and `--norc` keep their precedence.
- **F11** (`2fa8a809`) checks `.bash_profile`, `.bash_login`, XDG `bash/bash_profile`, then `.profile`. An explicit login-shell exit uses XDG `bash/bash_logout` when `.bash_logout` is missing. The engine keeps the existing status, subshell and once-only guards.
- **F12** (`2fa8a809`) selects `readline/inputrc` under the configuration directory after a missing `.inputrc`. Explicit paths, rereading the selected file and `INPUTRC` retain precedence. The shell's first `bind`, the interactive editor and the Readline ABI use the same XDG candidate. F10–F12 use an absolute `XDG_CONFIG_HOME` or default to `$HOME/.config`.
- **B33** (`71327ab3`) needed no change to interactivity, parsing or `-n`.

The GNU Bash 5.3.20 reference points in Rubash's `third_party/bash` were `shell.c:1147`, `builtins/exit.def:157`, `bashline.c:468`, `bashline.c:2982`, `lib/readline/bind.c:1042` and `lib/readline/bind.c:2563`. The shipping target outside Group H remains 5.3.20.

## Regression results

**One original assertion conflicts with F09.** The unmodified `issue993_host_face_deltas::issue993_bind_l_matches_gnu_funmap_count` passed on main and failed on the C99 binary, which lists 177 names against an expected 176. This was the only added failure under the original assertions in the suites run. A strict comparison with the frozen 176-name test therefore misses the no-growth condition by one. The branch test checks the entire sorted output against all 176 baseline names plus exactly `shell-expand-and-requote-line` and the final LF. Removing that one line from the branch output independently reproduced main's bytes, stderr and exit status. Both other issue993 cases passed unchanged.

Counts below are **passed / failed / ignored**. The branch column uses the updated F09 assertion. The original issue993 run is shown separately to make the change explicit.

| Suite | Before | After |
| --- | ---: | ---: |
| Niubash libraries | 1134 / 12 / 4 | 1135 / 12 / 4 |
| Niubash startup and editor integration, 17 targets | 125 / 1 / 0 | 125 / 1 / 0 |
| Niubash supplemental, four targets and five new branch tests | 13 / 0 / 0 | 18 / 0 / 0 |
| Ruline workspace, inherited terminal | 2785 / 10 / 7 | 2787 / 10 / 7 |
| Ruline workspace, color enabled | 2795 / 0 / 7 | 2797 / 0 / 7 |
| Niubash’s pinned Ruline workspace, color enabled | 2662 / 0 / 7 | 2664 / 0 / 7 |
| Rubash library selection | 92 / 0 / 0 | 92 / 0 / 0 |
| Rubash integration selection | 101 / 0 / 0 | 101 / 0 / 0 |
| Original issue993 test file alone, unchanged assertion | 3 / 0 / 0 | 2 / 1 / 0 |

### Failure sets

Each row names a failure on at least one side. The other suites in the count table had empty failure sets on both sides. The issue993 row below refers to the separate unchanged test file.

| Suite and test | Before | After |
| --- | --- | --- |
| `niubash-runtime::associate::associate_tests::tests::register_adds_sh_and_bash_open_with_without_clobbering_default_or_bats` | failed | failed |
| `niubash-runtime::associate::associate_tests::tests::remove_verifies_install_root_ownership_before_cleaning_up` | failed | failed |
| `niubash-runtime::associate::associate_tests::tests::status_reports_candidates_user_choice_and_ownership` | failed | failed |
| `niubash-runtime::git_prompt_cache::tests::issue643_bare_repo_yields_no_segment` | failed | failed |
| `niubash-runtime::git_prompt_cache::tests::issue643_non_repo_dir_renders_no_segment` | failed | failed |
| `niubash-runtime::plugins::distros::tests::apply_activates_assets_on_an_installed_manager` | failed | failed |
| `niubash-runtime::plugins::sources::tests::sync_sources_honors_the_caller_fetch_budget` | failed | failed |
| `niubash-runtime::plugins::sources::tests::verb_fetch_budget_bounds_an_explicit_fetch_by_default` | failed | failed |
| `niubash-runtime::shell::invocation_name_tests::issue1131_stopped_jobs_defer_exit_and_honor_jobs_listing_latch` | failed | failed |
| `niubash-runtime::shell::tests::issue2859_background_jobs_segment_follows_session_jobs` | failed | failed |
| `niubash-runtime::winuxcmd::path_order_tests::issue1067_host_gcm_candidates_include_standard_locations` | failed | failed |
| `niubash-runtime::winuxcmd::path_order_tests::issue1109_host_gcm_candidates_include_ucrt64_locations` | failed | failed |
| `issue359_startup_pty::restricted_repl_defers_until_rc_and_restricts_prompt_command_and_body` | failed | failed |
| `ruline::engine::tests::a_hint_keeps_its_sgr_only_while_coloring_is_on` | failed | failed |
| `ruline::engine::tests::resize_event_repaint_redraws_only_the_last_prompt_line` | failed | failed |
| `ruline::painting::painter::tests::crossterm_defaults_were_the_bright_palette_entries` | failed | failed |
| `ruline::painting::painter::tests::resize_frame_moves_up_from_the_cursor_to_the_region_row` | failed | failed |
| `ruline::painting::painter::tests::resize_frame_paints_once_when_the_flushed_console_agrees` | failed | failed |
| `ruline::painting::painter::tests::resize_frame_redraws_only_the_last_prompt_line` | failed | failed |
| `ruline::painting::painter::tests::resize_frame_repaints_at_the_post_flush_size_when_the_console_moved` | failed | failed |
| `ruline::painting::painter::tests::test_growth_follows_a_cursor_below_the_cached_anchor` | failed | failed |
| `ruline::painting::painter::tests::test_initialize_prompt_position_grows_to_fit_the_cursor::case_1_under_reported` | failed | failed |
| `ruline::painting::painter::tests::test_initialize_prompt_position_grows_to_fit_the_cursor::case_2_unreported` | failed | failed |
| `issue993_host_face_deltas::issue993_bind_l_matches_gnu_funmap_count` | passed | failed |

The inherited environment had `NO_COLOR=1` and `TERM=dumb`. The ten Ruline display failures were identical in both revisions. With `NO_COLOR` unset and `TERM=xterm-256color`, both workspace runs passed. The separate pinned-editor comparison also used this color-enabled environment. The probe environment remained exactly as specified.

### Test selection and reproduction

Tests ran on Linux with Rust 1.101.0. The existing Niubash and Ruline suites used each repository’s unmodified main and the branch changes. The supplemental main run used a clean checkout at the same base. The original issue993 test binary also ran against the final shell. Five new process tests cover startup order, explicit overrides, logout status and subshell guards, inputrc precedence, and command registration. The library test covers expansion before quoting.

An additional 20 comparisons of unmodified main and C99 produced identical stdout, stderr and status. They covered empty interactive and login shells, existing dotfiles and overrides, noninteractive startup, subshell and non-login exits, default and explicit inputrc paths, old and unknown bind names, and explicit noninteractive `-n`.

**Niubash** ran the following selections from its root. The final target was included only on the branch.

```sh
cargo test --locked --workspace --lib --no-fail-fast
cargo test --locked --no-fail-fast \
  --test startup_files --test repl_command --test repl_pty_suite \
  --test readline_abi_exports --test issue587_legacy_c_login \
  --test issue588_profile_exported_env --test issue590_login_loader \
  --test issue1057_windows_login_rc_face --test issue1063_bind_x_repro \
  --test issue2129_startup_carrier --test issue359_startup_pty \
  --test issue562_noninteractive_fastpath --test issue694_invocation_input_faces \
  --test issue176_rc_audit --test interactive --test rc_readonly_loader \
  --test config_help_interaction_values
cargo test --locked --no-fail-fast --test issue993_host_face_deltas \
  --test issue603_posix_loader --test issue956_dash_i_forms_carry_histexpand_flag \
  --test audit_a4_cli_diagnostics
cargo test --locked --test xdg_startup
```

**Ruline** ran both commands from its root. The second command also ran in an isolated copy of `ff34aee5` before and after the same C99 diff used by Niubash.

```sh
cargo test --locked --workspace --no-fail-fast
env -u NO_COLOR TERM=xterm-256color cargo test --locked --workspace --no-fail-fast
```

**Rubash** ran these selections on `305f14c0d4` and on the same source with the host patch. All eight patched files in the prepared dependency matched the tested copy byte for byte.

```sh
cargo test --locked --lib -- bind inputrc logout expand_shell_words
cargo test --locked --test issues_2000_2299 -- bind_tables inputrc logout bind_
```

`cargo fmt --all -- --check` passed in both requested repositories. For Niubash, rustfmt needed an empty `crates/niubash-runtime/src/console_guard/platform` directory locally to resolve its existing relative Windows test path. No source edit was needed for this. Niubash’s `sh scripts/check-rename-clean.sh` passed. The Windows-only host and release checks were outside this Linux run.
