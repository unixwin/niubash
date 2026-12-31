use super::*;
use crate::test_support::PROCESS_STATE_LOCK;
use ruline::Prompt;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

// niubash#843(b): the completion directory fallback never
// keeps a deleted (ghost) recorded directory — it walks to the
// nearest living ancestor; a living recorded dir is kept as-is.
#[test]
fn issue843_fallback_recorded_dir_walks_to_living_ancestor() {
    let temp = tempfile::tempdir().unwrap();
    let living = temp.path().join("living");
    std::fs::create_dir_all(&living).unwrap();
    assert_eq!(fallback_recorded_dir(&living), living);

    let ghost = living.join("deleted").join("deeper");
    assert_eq!(fallback_recorded_dir(&ghost), living);
}

#[test]
fn host_history_provider_is_installed_only_on_interactive_entry() {
    // niubash#863 GAP-10: the install reaches the session through
    // the contract face (`Session::set_history_provider`), not
    // the tier-C seam — the history builtin below must read and
    // write the provider, and no second (engine) list may appear.
    use rubash::api::HistoryProvider;

    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "interactive-entry\n").unwrap();
    let mut shell = test_shell(HookConfig::default());
    shell.history_path = path.clone();
    assert!(shell.history_provider.is_none());

    shell.enter_interactive();
    let provider = shell.history_provider.as_ref().unwrap().clone();
    assert_eq!(
        provider.borrow_mut().entries().unwrap(),
        ["interactive-entry"]
    );
    shell.execute_line("history -s gap10-face-probe").unwrap();
    assert!(
        provider
            .borrow_mut()
            .entries()
            .unwrap()
            .contains(&"gap10-face-probe".to_string()),
        "the session history builtin must write into the provider installed through the face"
    );
    assert!(
        shell.session_mut().history_entries().is_none(),
        "no second (engine) history list may be created while a provider is installed"
    );
    provider.borrow_mut().clear().unwrap();
    shell.enter_interactive();
    assert!(Rc::ptr_eq(
        &provider,
        shell.history_provider.as_ref().unwrap()
    ));
    assert!(provider.borrow_mut().entries().unwrap().is_empty());
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "interactive-entry\n"
    );
}

#[test]
fn interactive_histfile_defaults_to_the_host_history_backing_file() {
    // niubash#571: a GNU interactive shell always has a HISTFILE
    // default, and the bare `history -a/-w/-r/-n` forms resolve their
    // filename from it. The REPL used to unset HISTFILE, so every bare
    // form failed with `filename not specified` and bash-it-style
    // per-prompt hooks broke at the first leg.
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    let mut shell = test_shell(HookConfig::default());
    shell.history_path = path.clone();

    shell.enter_interactive();
    assert_eq!(
        shell.session_mut().variables().resolved_value("HISTFILE"),
        Some(path.to_string_lossy().into_owned()),
        "HISTFILE must name the provider's backing file, not be unset"
    );
}

#[test]
fn issue888_exported_histfile_seeds_the_backing_file() {
    // niubash#888 (owner decision D6, 2026-11-04): an exported
    // HISTFILE is a legitimate startup seed. With no configured
    // path, the resolution the constructor runs names the exported
    // file as the session's backing file, the provider loads it at
    // interactive entry, and HISTFILE still names it afterwards
    // (enter_interactive's assignment is a value no-op).
    use rubash::api::HistoryProvider;

    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let custom = temp.path().join("custom_hist");
    std::fs::write(&custom, "seeded-one\nseeded-two\n").unwrap();

    let seeded = resolve_history_path(
        None,
        Some(custom.to_string_lossy().into_owned()),
        temp.path(),
    );
    assert_eq!(seeded, custom);

    let mut shell = test_shell(HookConfig::default());
    shell.history_path = seeded;
    shell.enter_interactive();
    let provider = shell.history_provider.as_ref().unwrap().clone();
    assert_eq!(provider.borrow().backing_file(), Some(custom.clone()));
    assert_eq!(
        provider.borrow_mut().entries().unwrap(),
        ["seeded-one", "seeded-two"]
    );
    assert_eq!(
        shell.session_mut().variables().resolved_value("HISTFILE"),
        Some(custom.to_string_lossy().into_owned())
    );
}

#[test]
fn issue888_unset_or_empty_histfile_keeps_the_default() {
    // niubash#888: no exported value — or an empty one, which
    // names no file — leaves today's default untouched.
    let home = PathBuf::from("/home/tester");
    let default = home.join(".niubash_history");
    assert_eq!(resolve_history_path(None, None, &home), default);
    assert_eq!(
        resolve_history_path(None, Some(String::new()), &home),
        default
    );
}

#[test]
fn issue888_configured_path_outranks_the_exported_histfile() {
    // niubash#888: the seed applies only when no path is
    // configured; a configured path remains the file of record.
    let home = PathBuf::from("/home/tester");
    let configured = home.join("configured_hist");
    assert_eq!(
        resolve_history_path(
            Some(configured.clone()),
            Some("/elsewhere/exported_hist".to_string()),
            &home,
        ),
        configured
    );
}

#[test]
fn issue888_seeded_file_is_read_once_at_startup() {
    // niubash#888, on the standing GNU-semantics ruling
    // (niubash#773/#774): the backing file is read once at
    // startup, with session isolation afterwards. The seeded file
    // gets exactly that treatment — lines another process appends
    // mid-session do not leak into this session's list (explicit
    // `history -n`/`-r` aside).
    use rubash::api::HistoryProvider;

    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let custom = temp.path().join("custom_hist");
    std::fs::write(&custom, "at-startup\n").unwrap();

    let mut shell = test_shell(HookConfig::default());
    shell.history_path = resolve_history_path(
        None,
        Some(custom.to_string_lossy().into_owned()),
        temp.path(),
    );
    shell.enter_interactive();
    let provider = shell.history_provider.as_ref().unwrap().clone();
    assert_eq!(provider.borrow_mut().entries().unwrap(), ["at-startup"]);

    // An external writer appends after startup; the session's
    // list must not change.
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&custom)
        .unwrap();
    writeln!(file, "external-later").unwrap();
    drop(file);
    assert_eq!(provider.borrow_mut().entries().unwrap(), ["at-startup"]);
}

#[test]
fn issue660_history_option_gates_editor_recording_live() {
    // niubash#660: GNU `set +o history` stops recording until
    // `set -o history` (bashhist.c remember_on_history; verified
    // against bash 5.3.20 — including that the `set +o history`
    // line itself is still recorded and the `set -o history` line
    // is not, because the line is saved before it executes and
    // the snapshot turns at the following prompt boundary; the
    // sequence below mirrors that order).
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    let mut shell = test_shell(HookConfig::default());
    shell.history_path = path.clone();
    shell.enter_interactive();

    // The editor twin over the shell's shared state, gated the
    // way build_line_editor gates the instance it hands reedline.
    use ruline::History as _;
    let mut editor = crate::history::LiveFileBackedHistory::with_shared_state(
        shell.history_max_size,
        shell.history_state().unwrap(),
        shell.history_ledger().unwrap(),
    );
    editor.set_history_option_gate();

    editor
        .save(ruline::HistoryItem::from_command_line("before-off"))
        .unwrap();
    shell.execute_line("set +o history").unwrap();
    shell.refresh_history_settings();
    editor
        .save(ruline::HistoryItem::from_command_line("secret-while-off"))
        .unwrap();
    shell.execute_line("set -o history").unwrap();
    shell.refresh_history_settings();
    editor
        .save(ruline::HistoryItem::from_command_line("after-on"))
        .unwrap();

    // niubash#773: recording is memory-only; the file is written
    // at the session-end flush.
    shell.flush_session_history();
    let persisted = std::fs::read_to_string(&path).unwrap();
    assert!(persisted.contains("before-off"), "{persisted:?}");
    assert!(
        !persisted.contains("secret-while-off"),
        "line recorded despite `set +o history`: {persisted:?}"
    );
    assert!(persisted.contains("after-on"), "{persisted:?}");
}

#[test]
fn issue661_in_session_histfile_assignment_redirects_the_stream() {
    // niubash#661: GNU reads HISTFILE at the moment of each
    // operation it governs; an in-session `export HISTFILE=<new>`
    // moves later saves and the session-end write to the new
    // file, and the old file gains nothing after the switch.
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let a = temp.path().join("histA");
    let b = temp.path().join("histB");
    std::fs::write(&a, "seedA\n").unwrap();
    let mut shell = test_shell(HookConfig::default());
    shell.history_path = a.clone();
    shell.enter_interactive();
    assert!(!shell.take_history_redirect());

    let b_shell = b.to_string_lossy().replace('\\', "/");
    shell
        .execute_line(&format!("export HISTFILE='{b_shell}'"))
        .unwrap();
    shell.refresh_history_settings();
    assert!(
        shell.take_history_redirect(),
        "the redirect must signal the editor rebuild"
    );
    assert!(
        !shell.take_history_redirect(),
        "the signal is consumed once"
    );
    assert_eq!(shell.history_path, b);
    assert_eq!(
        std::fs::read_to_string(&b).unwrap(),
        "seedA\n",
        "the new file holds the session list at switch time"
    );
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "seedA\n");

    record_accepted_line(&shell, "after-redirect-marker");
    assert!(
        !std::fs::read_to_string(&b)
            .unwrap()
            .contains("after-redirect-marker"),
        "recording is memory-only (niubash#773): the save must not \
             land in the new file before a write face"
    );
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "seedA\n");

    shell.flush_session_history();
    assert!(std::fs::read_to_string(&b)
        .unwrap()
        .contains("after-redirect-marker"));
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "seedA\n");
}

/// Simulate what reedline does with an accepted line in production:
/// record it into the shared history (the provider's list) BEFORE the
/// line executes. rubash#1248's expansion resolves against this list.
fn record_accepted_line(shell: &Shell, line: &str) {
    use rubash::api::HistoryProvider;
    let provider = shell.history_provider.as_ref().unwrap().clone();
    provider.borrow_mut().append(line.to_string()).unwrap();
}

#[test]
fn interactive_bang_bang_reexecutes_the_previous_line() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let mut shell = test_shell(HookConfig::default());
    shell.history_path = temp.path().join("history");
    shell.enter_interactive();

    // A non-idempotent first line makes re-execution observable.
    assert_eq!(
        shell
            .execute_interactive_line("T1248=${T1248}alpha")
            .unwrap(),
        0
    );
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("T1248")
            .as_deref(),
        Some("alpha")
    );
    record_accepted_line(&shell, "T1248=${T1248}alpha");

    record_accepted_line(&shell, "!!");
    assert_eq!(shell.execute_interactive_line("!!").unwrap(), 0);
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("T1248")
            .as_deref(),
        Some("alphaalpha")
    );

    // The recorded raw `!!` was rewritten to the expansion, GNU-style.
    use rubash::api::HistoryProvider;
    let provider = shell.history_provider.as_ref().unwrap().clone();
    assert_eq!(
        provider.borrow_mut().entries().unwrap(),
        ["T1248=${T1248}alpha", "T1248=${T1248}alpha"]
    );

    // Quick substitution (^a^b) re-runs the previous line edited.
    record_accepted_line(&shell, "^alpha^beta");
    assert_eq!(shell.execute_interactive_line("^alpha^beta").unwrap(), 0);
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("T1248")
            .as_deref(),
        Some("alphaalphabeta")
    );
}

#[test]
fn interactive_failed_expansion_keeps_the_previous_exit_code() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let mut shell = test_shell(HookConfig::default());
    shell.history_path = temp.path().join("history");
    shell.enter_interactive();

    // GNU: a failed history expansion executes nothing and leaves $?
    // exactly as it was (verified against bash 5.3.20).
    assert_eq!(shell.execute_interactive_line("true").unwrap(), 0);
    assert_eq!(
        shell
            .execute_interactive_line("!no_such_event_1248")
            .unwrap(),
        0
    );
    assert_eq!(shell.execute_interactive_line("false").unwrap(), 1);
    assert_eq!(
        shell
            .execute_interactive_line("!no_such_event_1248")
            .unwrap(),
        1
    );
}

#[test]
fn interactive_set_plus_h_turns_expansion_off() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let mut shell = test_shell(HookConfig::default());
    shell.history_path = temp.path().join("history");
    shell.enter_interactive();

    assert_eq!(shell.execute_interactive_line("T1248=alpha").unwrap(), 0);
    record_accepted_line(&shell, "T1248=alpha");
    assert_eq!(shell.execute_interactive_line("set +H").unwrap(), 0);
    record_accepted_line(&shell, "!!");
    // With histexpand off, `!!` reaches the tokenizer literally and is
    // just an unknown command - the user's later `set +H` must win over
    // the default enter_interactive asserted.
    assert_eq!(shell.execute_interactive_line("!!").unwrap(), 127);
}

#[test]
fn noninteractive_lines_never_expand_history() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut shell = test_shell(HookConfig::default());
    // No enter_interactive: script / -c lines keep the literal text.
    assert_eq!(shell.execute_line("!!").unwrap(), 127);
}

#[test]
fn refresh_edit_mode_rc_vi_switches_at_startup() {
    // The standard bashrc line: `set -o vi` before the first prompt.
    let mut shell = test_shell(HookConfig::default());
    shell.session_mut().options().set("vi", true);
    assert_eq!(shell.refresh_edit_mode(), Some(EditorMode::Vi));
    assert_eq!(shell.editor_mode, EditorMode::Vi);
    // The normalization makes the flags exclusive, GNU-style: exactly
    // one of emacs/vi reads on.
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("__RUBASH_SETOPT_vi")
            .as_deref(),
        Some("1")
    );
    assert_ne!(
        shell
            .session_mut()
            .variables()
            .resolved_value("__RUBASH_SETOPT_emacs")
            .as_deref(),
        Some("1")
    );
}

#[test]
fn refresh_edit_mode_defaults_keep_configured_mode_quiet() {
    let mut shell = test_shell(HookConfig::default());
    // No engine flags at all: the configured default (emacs) stands and
    // no editor rebuild is signaled.
    assert_eq!(shell.refresh_edit_mode(), None);
    assert_eq!(shell.editor_mode, EditorMode::Emacs);
    // An explicit `set -o emacs` is also not a change.
    shell.session_mut().options().set("emacs", true);
    assert_eq!(shell.refresh_edit_mode(), None);
}

#[test]
fn refresh_edit_mode_live_flip_cycle_vi_emacs_vi() {
    // The mission journey: `set -o vi` mid-session, `set -o emacs`
    // returns, `set -o vi` again — the last writer must win every time
    // (GNU set.def:424 set_edit_mode rebinds editing-mode live through
    // readline bind.c:2092 sv_editmode).
    let mut shell = test_shell(HookConfig::default());
    shell.session_mut().options().set("vi", true);
    assert_eq!(shell.refresh_edit_mode(), Some(EditorMode::Vi));

    shell.session_mut().options().set("emacs", true);
    assert_eq!(shell.refresh_edit_mode(), Some(EditorMode::Emacs));

    // Without the exclusive write-back the vi flag would still read on
    // here and this flip would be invisible — the reason normalization
    // exists.
    shell.session_mut().options().set("vi", true);
    assert_eq!(shell.refresh_edit_mode(), Some(EditorMode::Vi));
}

#[test]
fn refresh_edit_mode_noop_flips_and_disables_keep_mode() {
    let mut shell = test_shell(HookConfig::default());
    shell.session_mut().options().set("vi", true);
    shell.refresh_edit_mode();
    // Re-asserting the active mode is not a change.
    shell.session_mut().options().set("vi", true);
    assert_eq!(shell.refresh_edit_mode(), None);
    // `set +o emacs` while vi is active: GNU's set_edit_mode ignores a
    // disable of the inactive option (set.def:436-441) — no keymap
    // change.
    shell.session_mut().options().set("emacs", false);
    assert_eq!(shell.refresh_edit_mode(), None);
    // An explicit `set -o emacs` is a new writer and must win.
    shell.session_mut().options().set("emacs", true);
    assert_eq!(shell.refresh_edit_mode(), Some(EditorMode::Emacs));
    shell.session_mut().options().set("vi", true);
    assert_eq!(shell.refresh_edit_mode(), Some(EditorMode::Vi));
    // `set +o <active>` is GNU's line-editing-off path (set.def:433-441,
    // not wired yet): flags drop to all-off, the mode stands.
    shell.session_mut().options().set("vi", false);
    assert_eq!(shell.refresh_edit_mode(), None);
    assert_eq!(shell.editor_mode, EditorMode::Vi);
    // ... and the next explicit writer still lands.
    shell.session_mut().options().set("emacs", true);
    assert_eq!(shell.refresh_edit_mode(), Some(EditorMode::Emacs));
}

#[test]
fn refresh_edit_mode_both_on_in_one_gap_resolves_vi() {
    // `set -o emacs; set -o vi` on one line between prompts: the order
    // is unrecoverable from the two flags; resolve toward the bashrc
    // idiom (documented tie-break).
    let mut shell = test_shell(HookConfig::default());
    shell.session_mut().options().set("emacs", true);
    shell.session_mut().options().set("vi", true);
    assert_eq!(shell.refresh_edit_mode(), Some(EditorMode::Vi));
    // The exclusive write-back re-lands the pair, so the next refresh
    // is a no-op.
    assert_eq!(shell.refresh_edit_mode(), None);
}

#[test]
fn refresh_edit_mode_engine_listing_stays_exclusive() {
    // GNU reports emacs/vi as exclusive views of one state
    // (get_edit_mode, set.def:446-451); after the product normalization
    // the engine's `set -o` listing must agree.
    let mut shell = test_shell(HookConfig::default());
    shell.session_mut().options().set("vi", true);
    shell.refresh_edit_mode();
    shell.session_mut().options().set("emacs", true);
    shell.refresh_edit_mode();
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("__RUBASH_SETOPT_emacs")
            .as_deref(),
        Some("1")
    );
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("__RUBASH_SETOPT_vi")
            .as_deref(),
        Some("0")
    );
    // GNU builtins/set.def:531-575 (mirrored by rubash fdeba5e3) lists all
    // enabled o_options[] in SHELLOPTS, including the active edit mode;
    // after exclusive normalization, SHELLOPTS must carry emacs and not vi.
    let shelopts = shell
        .session_mut()
        .variables()
        .resolved_value("SHELLOPTS")
        .unwrap_or_default();
    assert!(shelopts.split(':').any(|name| name == "emacs"));
    assert!(!shelopts.split(':').any(|name| name == "vi"));
}

#[test]
fn compatible_shell_path_env_is_explicit_and_non_empty() {
    let _lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    {
        let _guard = EnvVarGuard::unset(COMPATIBLE_SHELL_PATH_ENV);
        assert_eq!(compatible_shell_path_from_env(), None);
    }

    {
        let _guard = EnvVarGuard::set_value(COMPATIBLE_SHELL_PATH_ENV, "");
        assert_eq!(compatible_shell_path_from_env(), None);
    }

    let shell_path = std::env::temp_dir().join("niubash-compatible-shell.exe");
    let _guard = EnvVarGuard::set(COMPATIBLE_SHELL_PATH_ENV, &shell_path);
    assert_eq!(compatible_shell_path_from_env(), Some(shell_path));
}

#[test]
fn precmd_invokes_title_hooks_with_env_title() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();

    let mut shell = test_shell(HookConfig {
        title: std::rc::Rc::from(vec!["HOOK_TITLE=\"$NIU_TITLE\"".to_string()]),
        ..Default::default()
    });
    shell
        .session_mut()
        .variables()
        .set("NIU_TITLE", "custom-title");

    shell.run_precmd_hooks();

    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("HOOK_TITLE")
            .as_deref(),
        Some("custom-title"),
        "title hook should observe NIU_TITLE from the executor env"
    );
    assert!(
        shell
            .session_mut()
            .variables()
            .resolved_value("NIU_TITLE")
            .as_deref()
            .is_none(),
        "hook context env should be cleaned up after the hook runs"
    );
}

#[test]
fn issue596_hook_context_cleanup_uses_direct_unset() {
    // niubash#596: hook context teardown used to run a full
    // `execute_script("unset ...")` lex/parse/execute roundtrip on
    // every prompt. The direct `unset_env` path must be observably
    // identical: the hook sees the context vars set, and all of them
    // are gone afterwards (no script roundtrip involved).
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();

    let mut shell = test_shell(HookConfig::default());
    let hooks = ["HOOK_SAW_A=\"$CTX_A\"; HOOK_SAW_B=\"$CTX_B\"".to_string()];
    let context = [
        ("CTX_A", "alpha".to_string()),
        ("CTX_B", "beta".to_string()),
    ];
    shell.run_hook_scripts(&hooks, &context);

    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("HOOK_SAW_A")
            .as_deref(),
        Some("alpha")
    );
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("HOOK_SAW_B")
            .as_deref(),
        Some("beta")
    );
    assert!(
        shell
            .session_mut()
            .variables()
            .resolved_value("CTX_A")
            .as_deref()
            .is_none(),
        "context var CTX_A must be unset after the hook run"
    );
    assert!(
        shell
            .session_mut()
            .variables()
            .resolved_value("CTX_B")
            .as_deref()
            .is_none(),
        "context var CTX_B must be unset after the hook run"
    );
}

#[test]
fn precmd_invokes_title_hooks_with_pwd_fallback() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let temp = unique_temp_dir("niubash-title-pwd-fallback");
    std::fs::create_dir_all(&temp).unwrap();

    let mut shell = test_shell(HookConfig {
        title: std::rc::Rc::from(vec!["HOOK_TITLE=\"$NIU_TITLE\"".to_string()]),
        ..Default::default()
    });
    let target = shell_quote(&shell_display_path(&temp));
    shell
        .execute_interactive_line(&format!("cd {}", target))
        .unwrap();
    shell.execute_interactive_line("unset NIU_TITLE").unwrap();

    shell.run_precmd_hooks();

    let observed = shell
        .session_mut()
        .variables()
        .resolved_value("HOOK_TITLE")
        .unwrap_or_default();
    assert!(
        observed.contains("niubash-title-pwd-fallback"),
        "title hook should observe PWD as fallback, got: {observed:?}"
    );

    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn issue765_reread_init_file_bindings_reruns_only_bind_lines() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let temp = unique_temp_dir("niubash-reread-init-file");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        home.join(NIU_RC_FILE),
        "export NIUBASH_REREAD_MARK=first\nbind '\"\\C-o\": operate-and-get-next'\n",
    )
    .unwrap();
    std::fs::write(home.join(".inputrc"), "\"\\C-t\": transpose-chars\n").unwrap();
    let mut shell = test_shell(HookConfig::default());
    shell.home_dir = home.clone();
    // The bind line lands in the registry…
    assert_eq!(shell.reread_init_file_bindings(), 1);
    let entries = shell.session().bind_view().entries;
    assert!(entries.iter().any(|e| e.keyseq == "\\C-o"));
    // GNU's inputrc leg is re-read too ($INPUTRC/~/.inputrc).
    assert!(
        entries.iter().any(|e| e.keyseq == "\\C-t"),
        "inputrc binding must be re-read: {entries:?}"
    );
    // …while the export line is startup state, not bind state,
    // and does not re-run.
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("NIUBASH_REREAD_MARK")
            .as_deref(),
        None
    );
    // Editing the rc and re-reading picks the new binding up.
    std::fs::write(home.join(NIU_RC_FILE), "bind '\"\\C-g\": abort'\n").unwrap();
    assert_eq!(shell.reread_init_file_bindings(), 1);
    let entries = shell.session().bind_view().entries;
    assert!(entries.iter().any(|e| e.keyseq == "\\C-g"));
    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn issue767_shell_expand_line_expands_history_alias_and_words() {
    let mut shell = test_shell(HookConfig::default());
    // test_shell builds a bare session; the interactive entry
    // asserts histexpand on (enter_interactive, mirroring
    // bashhist.c's HISTEXPAND_DEFAULT) — do the same here.
    shell.session_mut().options().set("histexpand", true);
    shell
        .execute_line("alias greet='echo hello'")
        .expect("alias registers");
    shell
        .execute_line("ISSUE767_NAME=world")
        .expect("variable registers");
    let history = vec!["echo first".to_string(), "greet again".to_string()];
    // History expansion runs first: !! is the newest entry,
    // whose alias then expands, in the same pass (bashline.c
    // shell_expand_line's order).
    assert_eq!(
        shell.shell_expand_line("!!", &history).as_deref(),
        Some("echo hello again")
    );
    // Alias + word expansion on a plain line.
    assert_eq!(
        shell
            .shell_expand_line("greet $ISSUE767_NAME", &history)
            .as_deref(),
        Some("echo hello world")
    );
    // GNU expand_word splits unquoted expansions on IFS and
    // rejoins with single spaces; a quoted expansion stays one
    // word; filename globbing is NOT part of the pipeline
    // (subst.c: "filename globbing is *NOT* done for word or
    // string expansion").
    shell
        .execute_line("ISSUE767_SPACED='a  b'")
        .expect("spaced variable registers");
    assert_eq!(
        shell
            .shell_expand_line("echo $ISSUE767_SPACED", &history)
            .as_deref(),
        Some("echo a b")
    );
    assert_eq!(
        shell
            .shell_expand_line("echo \"$ISSUE767_SPACED\"", &history)
            .as_deref(),
        Some("echo a  b")
    );
    assert_eq!(
        shell.shell_expand_line("echo *", &history).as_deref(),
        Some("echo *")
    );
    // A failed history expansion leaves the line unexpanded:
    // the caller keeps the buffer as it stood.
    assert_eq!(shell.shell_expand_line("!nosuch", &history), None);
    // With histexpand off (a user's `set +H`), the history
    // step is gated and `!!` stays literal.
    shell.session_mut().options().set("histexpand", false);
    assert_eq!(
        shell.shell_expand_line("!!", &history).as_deref(),
        Some("!!")
    );
}

#[test]
fn shell_expand_and_requote_preserves_fields_after_history_and_alias_expansion() {
    let mut shell = test_shell(HookConfig::default());
    shell.session_mut().options().set("histexpand", true);
    shell.execute_line("alias greet='echo hello'").unwrap();
    shell.execute_line("SPACED='a  b'").unwrap();
    let history = vec![r#"greet "$SPACED" $SPACED "" *"#.to_string()];
    assert_eq!(
        shell
            .expand_readline_buffer("!!", &history, true)
            .as_deref(),
        Some("echo hello 'a  b' a b '' '*'")
    );
    assert_eq!(
        shell.expand_readline_buffer("!nosuch", &history, true),
        None
    );
}

#[test]
fn burndown_history_expand_line_expands_only_history() {
    let mut shell = test_shell(HookConfig::default());
    shell.session_mut().options().set("histexpand", true);
    shell
        .execute_line("alias greet='echo hello'")
        .expect("alias registers");
    shell
        .execute_line("ISSUE_BURNDOWN_NAME=world")
        .expect("variable registers");
    let history = vec!["echo first".to_string(), "greet again".to_string()];

    // bashline.c:2902 history_expand_line -> pre_process_line:
    // the `!!` designator expands, but the alias in the resulting
    // line is NOT expanded (that is shell-expand-line's later
    // stage) and neither are words.
    assert_eq!(
        shell.history_expand_line("!!", &history).as_deref(),
        Some("greet again")
    );
    assert_eq!(
        shell
            .history_expand_line("greet $ISSUE_BURNDOWN_NAME", &history)
            .as_deref(),
        Some("greet $ISSUE_BURNDOWN_NAME")
    );
    // A failed designator leaves the line as it was (GNU's
    // cleanup_expansion_error path clears the message and keeps
    // the buffer).
    assert_eq!(shell.history_expand_line("!nosuch", &history), None);
    // `set +H` gates the stage, exactly as pre_process_line does.
    shell.session_mut().options().set("histexpand", false);
    assert_eq!(
        shell.history_expand_line("!!", &history).as_deref(),
        Some("!!")
    );
}

#[test]
fn missing_primary_rc_ignores_other_rc_files_without_modifying_them() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let temp = unique_temp_dir("niubash-primary-only-defaults");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let original = "export NIU_IGNORED_RC_TEST=loaded\nalias ignored_rc_alias='echo loaded'\n";
    for name in [".zshrc", ".kshrc", ".bashrc"] {
        std::fs::write(home.join(name), original).unwrap();
    }
    for repl in [true, false] {
        let mut shell = test_shell(HookConfig::default());
        shell.home_dir = home.clone();
        let default_prompt = shell.session_mut().variables().resolved_value("PS1");
        assert_eq!(shell.startup_rc_path(), None);
        for _ in 0..2 {
            shell.run_startup_files(repl);
            assert_eq!(
                shell
                    .session_mut()
                    .variables()
                    .resolved_value("NIU_IGNORED_RC_TEST")
                    .as_deref(),
                None
            );
            assert!(!shell.aliases.contains_key("ignored_rc_alias"));
            assert_eq!(
                shell
                    .session_mut()
                    .variables()
                    .resolved_value("PS1")
                    .as_deref(),
                default_prompt.as_deref()
            );
            assert!(!home.join(NIU_RC_FILE).exists());
            for name in [".zshrc", ".kshrc", ".bashrc"] {
                assert_eq!(std::fs::read_to_string(home.join(name)).unwrap(), original);
            }
        }
    }
    let _ = std::fs::remove_dir_all(temp);
}
#[test]
fn standard_prompt_does_not_expose_private_use_markers() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = Shell::new().unwrap();
    shell.run_precmd_hooks();
    let rendered = ruline::Prompt::render_prompt_left(&shell.prompt).into_owned();

    assert!(
        !rendered
            .chars()
            .any(|ch| (0xE000..=0xE0FF).contains(&(ch as u32))),
        "prompt contains a raw-byte marker: {rendered:?}"
    );
}

#[test]
fn niubashrc_runs_once_for_repl_startup_shell_customization() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let temp = unique_temp_dir("niubash-winshrc-startup");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        home.join(NIU_RC_FILE),
        r#"
export NIU_RC_VALUE=from-rc
alias hello='echo from-alias'
"#,
    )
    .unwrap();

    let mut shell = test_shell(HookConfig::default());
    shell.home_dir = home;
    shell.run_startup_rc();

    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("NIU_RC_VALUE")
            .as_deref(),
        Some("from-rc")
    );
    assert_eq!(
        shell.aliases.get("hello").map(String::as_str),
        Some("echo from-alias")
    );
    assert_eq!(shell.execute_interactive_line("hello").unwrap(), 0);
    assert!(shell
        .session_mut()
        .variables()
        .resolved_value("NIU_REPL_STARTUP")
        .as_deref()
        .is_none());

    let _ = std::fs::remove_dir_all(temp);
}

#[test]
fn primary_rc_is_the_only_automatic_startup_file() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let temp = unique_temp_dir("niubash-primary-only-startup");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let ignored = "export NIU_IGNORED_RC_TEST=loaded\n";
    for name in [".zshrc", ".kshrc", ".bashrc"] {
        std::fs::write(home.join(name), ignored).unwrap();
    }
    for (primary, expected) in [
        ("export NIU_PRIMARY_RC_TEST=primary\n", Some("primary")),
        ("", None),
        ("if then\n", None),
    ] {
        std::fs::write(home.join(NIU_RC_FILE), primary).unwrap();
        let mut shell = test_shell(HookConfig::default());
        shell.home_dir = home.clone();
        assert_eq!(shell.startup_rc_path(), Some(home.join(NIU_RC_FILE)));
        shell.run_startup_rc();
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("NIU_PRIMARY_RC_TEST")
                .as_deref(),
            expected
        );
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("NIU_IGNORED_RC_TEST")
                .as_deref(),
            None
        );
        assert_eq!(
            std::fs::read_to_string(home.join(NIU_RC_FILE)).unwrap(),
            primary
        );
        for name in [".zshrc", ".kshrc", ".bashrc"] {
            assert_eq!(std::fs::read_to_string(home.join(name)).unwrap(), ignored);
        }
    }
    let _ = std::fs::remove_dir_all(temp);
}

#[test]
fn startup_rc_override_and_norc_leave_ignored_rc_files_untouched() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let temp = unique_temp_dir("niubash-rc-selection-read-only");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let original = "export NIU_LEGACY_SELECTION_TEST=legacy\n";
    for name in [".zshrc", ".kshrc", ".bashrc"] {
        std::fs::write(home.join(name), original).unwrap();
    }
    let custom = home.join("custom.rc");
    std::fs::write(&custom, "export NIU_CUSTOM_SELECTION_TEST=custom\n").unwrap();

    for no_rc in [true, false] {
        let mut shell = test_shell(HookConfig::default());
        shell.home_dir = home.clone();
        shell.no_rc = no_rc;
        shell.rc_file = Some(custom.clone());
        shell.run_interactive_startup_rc();
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("NIU_LEGACY_SELECTION_TEST")
                .as_deref(),
            None
        );
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("NIU_CUSTOM_SELECTION_TEST")
                .as_deref(),
            if no_rc { None } else { Some("custom") }
        );
        assert!(!home.join(NIU_RC_FILE).exists());
        for name in [".zshrc", ".kshrc", ".bashrc"] {
            assert_eq!(std::fs::read_to_string(home.join(name)).unwrap(), original);
        }
    }

    let _ = std::fs::remove_dir_all(temp);
}

#[test]
fn non_interactive_env_is_noop_when_unset() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let _niu_guard = EnvVarGuard::unset("NIU_ENV");
    let _bash_guard = EnvVarGuard::unset("BASH_ENV");

    let temp = unique_temp_dir("niubash-env-noop");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("agent.env"), "export NIU_AGENT_ENV=loaded\n").unwrap();

    let mut shell = test_shell(HookConfig::default());
    shell.home_dir = home.clone();
    let _ = shell.source_non_interactive_env();

    assert!(shell
        .session_mut()
        .variables()
        .resolved_value("NIU_AGENT_ENV")
        .as_deref()
        .is_none());

    let _ = std::fs::remove_dir_all(temp);
}

#[test]
fn niu_env_sources_agent_init_file() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let _bash_guard = EnvVarGuard::unset("BASH_ENV");

    let temp = unique_temp_dir("niubash-env-niu");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let env_file = home.join("agent.env");
    std::fs::write(
        &env_file,
        "export NIU_AGENT_ENV=loaded\nalias ga='echo agent'\n",
    )
    .unwrap();

    let _niu_guard = EnvVarGuard::set("NIU_ENV", &env_file);

    let mut shell = test_shell(HookConfig::default());
    shell.home_dir = home;
    let _ = shell.source_non_interactive_env();

    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("NIU_AGENT_ENV")
            .as_deref(),
        Some("loaded")
    );
    // Aliases defined in the env file work in subsequent commands.
    assert_eq!(shell.execute_script("ga").unwrap(), 0);

    let _ = std::fs::remove_dir_all(temp);
}

#[test]
fn bash_env_sources_when_niu_env_unset() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let _niu_guard = EnvVarGuard::unset("NIU_ENV");

    let temp = unique_temp_dir("niubash-env-bash");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let env_file = home.join("agent.env");
    std::fs::write(&env_file, "export NIU_AGENT_ENV=bash-loaded\n").unwrap();

    let _bash_guard = EnvVarGuard::set("BASH_ENV", &env_file);

    let mut shell = test_shell(HookConfig::default());
    shell.home_dir = home;
    let _ = shell.source_non_interactive_env();

    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("NIU_AGENT_ENV")
            .as_deref(),
        Some("bash-loaded")
    );

    let _ = std::fs::remove_dir_all(temp);
}

/// niubash#512: `BASH_ENV=/dev/null` is the standard idiom for
/// neutralizing startup files. GNU bash sources it silently (a
/// readable character device is an empty file to maybe_execute_file);
/// the loader must not refuse it as "Is a directory" — only a real
/// directory gets that diagnostic. The refusal printed to stderr and
/// returned before sourcing, so the observable contract here is that
/// the env step completes and the shell runs its command normally.
#[cfg(unix)]
#[test]
fn bash_env_dev_null_sources_silently() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let _niu_guard = EnvVarGuard::unset("NIU_ENV");

    let temp = unique_temp_dir("niubash-env-devnull");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();

    let _bash_guard = EnvVarGuard::set_value("BASH_ENV", "/dev/null");

    let mut shell = test_shell(HookConfig::default());
    shell.home_dir = home;
    let exit = shell.source_non_interactive_env();

    assert!(exit.is_none());
    assert_eq!(shell.execute_script("echo ok").unwrap(), 0);

    let _ = std::fs::remove_dir_all(temp);
}

/// niubash#513: a `shopt -s extglob` that lexically FOLLOWS a `case`
/// must not open the parse gate for that case. GNU reads one line at
/// a time (parse.y:5466 gates pattern chars on the gate in effect at
/// read time), so the first case is a syntax error (rc 2) and nothing
/// in it runs, even though the same input enables extglob later.
#[test]
fn extglob_flip_later_in_script_does_not_open_parse_gate_for_earlier_case() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();

    let mut shell = test_shell(HookConfig::default());
    // The non-interactive entry points (#513's `-c`/script faces)
    // construct with expand_aliases off (Shell::new_with_script_name);
    // test_shell defaults it on for REPL-shaped tests, which would
    // route this script to the engine's grouped reader instead of the
    // host tokenize+parse route under test.
    shell.session_mut().options().set("expand_aliases", false);
    let code = shell
        .execute_script(
            "R=none; case abc in +([a-z])) R=m1;; *) R=no;; esac; \
                 shopt -s extglob; case abc in +([a-z])) R=m2;; *) R=no2;; esac",
        )
        .unwrap();

    assert_eq!(code, 2, "the gated-off case is a syntax error");
    // GNU parses a whole line before executing any of it, so the
    // assignment on the same line as the rejected case is discarded
    // with the line and neither case body runs.
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("R")
            .as_deref(),
        None,
        "no case body may run"
    );
}

/// Control for the #513 gate restore: a `shopt -s extglob` on its OWN
/// line still opens the gate for the NEXT line's case (GNU's
/// line-at-a-time cadence), and a later `shopt -u extglob` line
/// closes it again for the line after that.
#[test]
fn extglob_flip_on_earlier_line_opens_gate_for_later_lines() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();

    let mut shell = test_shell(HookConfig::default());
    shell.session_mut().options().set("expand_aliases", false);
    let code = shell
        .execute_script(
            "shopt -s extglob\n\
                 case abc in +([a-z])) R=m1;; *) R=no;; esac\n\
                 shopt -u extglob\n\
                 case abc in +([a-z])) R=m2;; *) R=no2;; esac",
        )
        .unwrap();

    assert_eq!(code, 2, "the case after `shopt -u extglob` errors");
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("R")
            .as_deref(),
        Some("m1"),
        "the case under the opened gate matched; the gated-off one did not run"
    );
}

#[test]
fn niu_env_takes_precedence_over_bash_env() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();

    let temp = unique_temp_dir("niubash-env-precedence");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let niu_file = home.join("niu.env");
    let bash_file = home.join("bash.env");
    std::fs::write(&niu_file, "export NIU_AGENT_ENV=from-niu\n").unwrap();
    std::fs::write(&bash_file, "export NIU_AGENT_ENV=from-bash\n").unwrap();

    let _niu_guard = EnvVarGuard::set("NIU_ENV", &niu_file);
    let _bash_guard = EnvVarGuard::set("BASH_ENV", &bash_file);

    let mut shell = test_shell(HookConfig::default());
    shell.home_dir = home;
    let _ = shell.source_non_interactive_env();

    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("NIU_AGENT_ENV")
            .as_deref(),
        Some("from-niu")
    );

    let _ = std::fs::remove_dir_all(temp);
}

#[test]
fn non_interactive_env_expands_tilde_in_path() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let _bash_guard = EnvVarGuard::unset("BASH_ENV");

    let temp = unique_temp_dir("niubash-env-tilde");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        home.join("agent.env"),
        "export NIU_AGENT_ENV=tilde-loaded\n",
    )
    .unwrap();

    let _niu_guard = EnvVarGuard::set_value("NIU_ENV", "~/agent.env");

    let mut shell = test_shell(HookConfig::default());
    shell.home_dir = home;
    let _ = shell.source_non_interactive_env();

    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("NIU_AGENT_ENV")
            .as_deref(),
        Some("tilde-loaded")
    );

    let _ = std::fs::remove_dir_all(temp);
}

#[test]
fn non_interactive_env_ignores_empty_value() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let _bash_guard = EnvVarGuard::unset("BASH_ENV");

    let temp = unique_temp_dir("niubash-env-empty");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        home.join("agent.env"),
        "export NIU_AGENT_ENV=should-not-load\n",
    )
    .unwrap();

    let _niu_guard = EnvVarGuard::set_value("NIU_ENV", "");

    let mut shell = test_shell(HookConfig::default());
    shell.home_dir = home;
    let _ = shell.source_non_interactive_env();

    assert!(shell
        .session_mut()
        .variables()
        .resolved_value("NIU_AGENT_ENV")
        .as_deref()
        .is_none());

    let _ = std::fs::remove_dir_all(temp);
}
#[test]
fn user_bindkeys_load_from_rc_and_widgets_round_trip() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let temp = unique_temp_dir("niubash-user-widget-bindkeys");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        home.join(NIU_RC_FILE),
        r#"
NIU_BINDKEYS="Ctrl+X:niu_fzf_file
Alt+G:niu_git_status"

niu_fzf_file() {
    NIU_WIDGET_RESULT="picked:${#NIU_WIDGET_BUFFER}"
}
"#,
    )
    .unwrap();

    let mut shell = Shell::new().unwrap();
    shell.home_dir = home;
    shell.run_startup_rc();
    shell.load_user_widget_bindings();

    assert_eq!(shell.user_widget_bindings.len(), 2);
    assert_eq!(shell.user_widget_bindings[0].key.as_deref(), Some("Ctrl+X"));
    assert_eq!(shell.user_widget_bindings[0].widget, "niu_fzf_file");
    assert_eq!(shell.user_widget_bindings[1].key.as_deref(), Some("Alt+G"));

    assert!(shell.widget_function_available("niu_fzf_file"));

    let outcome = shell.run_widget_function("niu_fzf_file", "hello", 5);
    assert_eq!(outcome.buffer.as_deref(), Some("picked:5"));
    assert!(!outcome.accept);
    assert_eq!(outcome.cursor, None);
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("NIU_WIDGET_RESULT")
            .as_deref(),
        None
    );
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("NIU_WIDGET_BUFFER")
            .as_deref(),
        None
    );

    let _ = std::fs::remove_dir_all(temp);
}

#[test]
fn engine_bind_x_registered_via_rc_runs_with_readline_protocol() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let temp = unique_temp_dir("niubash-engine-bind-x");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        home.join(NIU_RC_FILE),
        r#"
bind -x '"\C-r": __fzf_history_stub'
__fzf_history_stub() {
    if [ -n "$READLINE_LINE" ]; then
        READLINE_LINE="picked:$READLINE_LINE"
    else
        READLINE_LINE="picked-empty"
    fi
    READLINE_POINT=${#READLINE_LINE}
}
"#,
    )
    .unwrap();

    let mut shell = Shell::new().unwrap();
    shell.home_dir = home;
    shell.run_startup_rc();
    shell.load_engine_bindings();

    // The bind -x registration survived rc sourcing into the
    // registry snapshot the editor mirrors.
    assert_eq!(shell.engine_bindings.len(), 1);
    assert_eq!(shell.engine_bindings[0].keyseq, r#"\C-r"#);
    assert!(matches!(
        &shell.engine_bindings[0].kind,
        BindKindView::Execute { command }
            if command == "__fzf_history_stub"
    ));

    // fzf CTRL-R shape: the command reads READLINE_LINE and writes
    // the selection back; the outcome replaces the edit buffer.
    let outcome = shell.run_bind_x_command(0, "typed", 5);
    assert_eq!(outcome.buffer.as_deref(), Some("picked:typed"));
    assert_eq!(outcome.cursor, Some("picked:typed".len()));
    assert!(!outcome.accept, "bind -x never submits the line");

    // Empty-buffer press, cursor clamped to the new line's end.
    let outcome = shell.run_bind_x_command(0, "", 0);
    assert_eq!(outcome.buffer.as_deref(), Some("picked-empty"));
    assert_eq!(outcome.cursor, Some("picked-empty".len()));

    // GNU unbinds the READLINE_* variables after the command
    // (bashline.c:4573 unbind_readline_variables).
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("READLINE_LINE")
            .as_deref(),
        None
    );
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("READLINE_POINT")
            .as_deref(),
        None
    );

    // Registry generation moved by the rc `bind` call: the REPL uses
    // it to rebuild the mirrored keymaps before the next prompt.
    assert!(shell.engine_bind_generation > 0);

    let _ = std::fs::remove_dir_all(temp);
}

#[test]
fn bind_x_point_update_without_line_change_and_unset_line_keep_buffer() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = Shell::new().unwrap();
    shell
        .execute_interactive_line(r#"bind -x '"\C-t": READLINE_POINT=2'"#)
        .unwrap();
    shell
        .execute_interactive_line(r#"bind -x '"\C-y": unset READLINE_LINE'"#)
        .unwrap();
    shell.load_engine_bindings();
    let outcome = shell.run_bind_x_command(0, "hello", 5);
    assert_eq!(outcome.buffer, None);
    assert_eq!(outcome.cursor, Some(2));
    let unset_outcome = shell.run_bind_x_command(1, "hello", 5);
    assert_eq!(unset_outcome.buffer, None);
}

/// GNU's readline order: the rc runs first, then `$INPUTRC` /
/// `~/.inputrc` is read, so its variables and bindings are in the
/// engine snapshot the editor mirrors and its `set editing-mode`
/// seeds the startup mode.
#[test]
fn inputrc_variables_and_bindings_apply_after_the_rc() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let temp = unique_temp_dir("niubash-inputrc");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join(NIU_RC_FILE), r#"bind '"\C-g": redisplay'"#).unwrap();
    std::fs::write(
        home.join(".inputrc"),
        "set editing-mode vi\nset keyseq-timeout 120\n\"\\C-t\": transpose-chars\n",
    )
    .unwrap();
    let _home_guard = EnvVarGuard::set("HOME", &home);
    let _inputrc_guard = EnvVarGuard::unset("INPUTRC");

    let mut shell = Shell::new().unwrap();
    shell.home_dir = home;
    shell.run_startup_rc();
    shell.load_engine_bindings();
    shell.refresh_edit_mode();

    assert_eq!(shell.editor_mode, EditorMode::Vi);
    assert_eq!(
        shell
            .session()
            .bind_view()
            .variables
            .iter()
            .find(|(name, _)| name == "keyseq-timeout")
            .map(|(_, value)| value.as_str()),
        Some("120")
    );
    assert!(
        shell
            .engine_bindings
            .iter()
            .any(|entry| entry.keyseq == r"\C-t"),
        "the inputrc binding must be in the mirrored snapshot: {:?}",
        shell.engine_bindings
    );
    assert!(
        shell
            .engine_bindings
            .iter()
            .any(|entry| entry.keyseq == r"\C-g"),
        "the rc binding must still be present: {:?}",
        shell.engine_bindings
    );

    let _ = std::fs::remove_dir_all(temp);
}

/// niubash#849: a finished `niu setup` leaves the apply marker and
/// a re-written rc carrying NIU_BINDKEYS / NIU_COMPDEFS lines. The
/// re-apply must re-read those declarations (the four startup
/// readers), not just re-source the rc: before the fix the new
/// bindings/compdefs stayed inert until an unrelated engine-bind
/// change triggered a rebuild.
#[test]
fn issue849_setup_reapply_rereads_bindkeys_and_compdefs() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let temp = unique_temp_dir("niubash-issue849-apply");
    let home = temp.join("home");
    std::fs::create_dir_all(home.join(".niubash")).unwrap();
    std::fs::write(
        home.join(NIU_RC_FILE),
        "NIU_BINDKEYS=\"Ctrl+X:niu_fzf_file\"\nNIU_COMPDEFS=\"git:niu_git_comp\"\n",
    )
    .unwrap();
    std::fs::write(home.join(".niubash").join("setup-apply-pending"), "").unwrap();

    let mut shell = Shell::new().unwrap();
    shell.home_dir = home;
    assert!(shell.user_widget_bindings.is_empty());
    assert!(shell.compdefs.is_empty());

    shell.apply_setup_config_if_pending();

    assert_eq!(
        shell.user_widget_bindings.len(),
        1,
        "the re-apply must re-read NIU_BINDKEYS from the re-sourced rc"
    );
    assert_eq!(shell.user_widget_bindings[0].widget, "niu_fzf_file");
    assert_eq!(
        shell.compdefs,
        vec![("git".to_string(), "niu_git_comp".to_string())],
        "the re-apply must re-read NIU_COMPDEFS from the re-sourced rc"
    );
    assert!(
        !shell.user_declarations_stale(),
        "after the re-apply readers run, the declarations are current"
    );

    let _ = std::fs::remove_dir_all(temp);
}

/// niubash#849: NIU_BINDKEYS / NIU_COMPDEFS join the staleness
/// check — a changed declaration alone (no engine-bind generation
/// movement) must read as stale so the REPL rebuilds the editor.
#[test]
fn issue849_user_declarations_join_the_staleness_check() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let temp = unique_temp_dir("niubash-issue849-stale");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();

    let mut shell = Shell::new().unwrap();
    shell.home_dir = home;
    shell
        .session_mut()
        .variables()
        .set("NIU_BINDKEYS", "Ctrl+X:niu_fzf_file");
    shell.load_user_widget_bindings();
    shell.load_user_compdefs();
    assert!(!shell.user_declarations_stale());

    shell
        .session_mut()
        .variables()
        .set("NIU_BINDKEYS", "Alt+G:niu_git_status");
    assert!(
        shell.user_declarations_stale(),
        "a NIU_BINDKEYS change alone must be stale"
    );
    shell.load_user_widget_bindings();
    assert!(!shell.user_declarations_stale());

    shell
        .session_mut()
        .variables()
        .set("NIU_COMPDEFS", "git:niu_git_comp");
    assert!(
        shell.user_declarations_stale(),
        "a NIU_COMPDEFS change alone must be stale"
    );

    let _ = std::fs::remove_dir_all(temp);
}

#[test]
fn user_compdefs_load_from_rc_and_run_in_engine() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let temp = unique_temp_dir("niubash-user-compdefs");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        home.join(NIU_RC_FILE),
        r#"
NIU_COMPDEFS="git:niu_git_comp"

niu_git_comp() {
    NIU_COMP_RESULT="w:${NIU_COMP_WORDS}|c:${NIU_COMP_CWORD}"
}
"#,
    )
    .unwrap();

    let mut shell = Shell::new().unwrap();
    shell.home_dir = home;
    shell.run_startup_rc();
    shell.load_user_compdefs();

    assert_eq!(shell.compdefs.len(), 1);
    assert_eq!(shell.compdefs[0].0, "git");
    assert_eq!(shell.compdefs[0].1, "niu_git_comp");

    // GAP-7 (niubash#863): the compdef call runs through one
    // completion attempt's function face (the retired
    // `Shell::run_compdef_function`'s guard form), and the
    // result channel is unset once the attempt has dropped —
    // the driver-side cleanup `Shell::drive_completion`
    // performs for the pipeline.
    let candidates = {
        let mut attempt = shell.session_mut().begin_completion_attempt();
        crate::completion::completer::run_compdef_through_attempt(
            &mut attempt,
            "niu_git_comp",
            &["git".to_string(), "co".to_string()],
            1,
        )
    };
    shell.session_mut().variables().unset("NIU_COMP_RESULT");
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].0, "w:git co|c:1");
    assert_eq!(candidates[0].1, None);
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("NIU_COMP_RESULT")
            .as_deref(),
        None
    );
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("NIU_COMP_WORDS")
            .as_deref(),
        None
    );

    let _ = std::fs::remove_dir_all(temp);
}

#[test]
fn niu_compdefs_directory_entries_load_completion_files() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let temp = unique_temp_dir("niubash-compdefs-dir");
    let home = temp.join("home");
    let defs = temp.join("compdefs");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&defs).unwrap();
    // Native TOML: same schema as the embedded applet definitions.
    std::fs::write(
        defs.join("mytool.toml"),
        r#"command = "mytool"
description = "fixture command"

[[flags]]
long = "--fixture-flag"
description = "declared in the completion dir"
"#,
    )
    .unwrap();
    // Standard bash completion script: statically parsed (opts= line plus
    // a case block), the file body is never executed.
    std::fs::write(
        defs.join("bashtool.bash"),
        r#"_bashtool() {
    local opts
    opts="-h -V --verbose --output"
    case "${prev}" in
        --output|-o)
            COMPREPLY=($(compgen -f "${cur}"))
            return 0
            ;;
        *)
            COMPREPLY=()
            ;;
    esac
}
complete -F _bashtool bashtool
"#,
    )
    .unwrap();

    let defs_forward = defs.to_string_lossy().replace('\\', "/");
    std::fs::write(
        home.join(NIU_RC_FILE),
        format!(
            r#"
NIU_COMPDEFS="{defs_forward}"

niu_fixture_comp() {{
    NIU_COMP_RESULT="alpha"
}}
NIU_COMPDEFS="$NIU_COMPDEFS
mytool2:niu_fixture_comp"
"#
        ),
    )
    .unwrap();

    let mut shell = Shell::new().unwrap();
    shell.home_dir = home;
    shell.run_startup_rc();
    shell.load_user_compdefs();

    // The `command:function` pair in the same variable still reaches the
    // function layer.
    assert_eq!(
        shell.compdefs,
        vec![("mytool2".to_string(), "niu_fixture_comp".to_string())]
    );
    // Both definition files from the declared directory serve flag
    // candidates through the same completion state the probe reads.
    assert!(
        shell
            .completion_probe("mytool -", 10)
            .contains(&"--fixture-flag".to_string()),
        "TOML definition from the NIU_COMPDEFS directory must serve flags"
    );
    assert!(
        shell
            .completion_probe("bashtool -", 10)
            .contains(&"--verbose".to_string()),
        "bash completion import from the NIU_COMPDEFS directory must serve flags"
    );

    let _ = std::fs::remove_dir_all(temp);
}

#[test]
fn niu_env_compspecs_reach_the_completion_surface() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let _bash_guard = EnvVarGuard::unset("BASH_ENV");

    let temp = unique_temp_dir("niubash-env-compspec");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let env_file = home.join("agent.env");
    std::fs::write(
        &env_file,
        r#"
complete -W 'status switch merge rebase' envtool
_envtooldyn_hook() {
    COMPREPLY=()
}
complete -F _envtooldyn_hook envtooldyn
"#,
    )
    .unwrap();

    let _niu_guard = EnvVarGuard::set("NIU_ENV", &env_file);

    let mut shell = Shell::new().unwrap();
    shell.home_dir = home;
    let _ = shell.source_non_interactive_env();

    // Issue #307: `complete` registrations from NIU_ENV land in the
    // engine compspec registry — the state `--completion-probe` serves
    // candidates from. The `-F` registration itself is visible here;
    // turning the -F hook into Tab candidates is the rubash engine
    // follow-up, so candidate flow is covered by the -W compspec and the
    // binary probe tests.
    assert!(shell.session().has_compspec("envtool"));
    assert!(shell.session().has_compspec("envtooldyn"));

    let _ = std::fs::remove_dir_all(temp);
}

#[test]
fn run_startup_rc_syncs_process_path_from_executor() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    // run_startup_rc writes the executor PATH into the process env by
    // design; capture and restore it so this test neither sees nor
    // leaves a caller PATH.
    let _path_guard = EnvVarGuard::capture("PATH");
    let temp = unique_temp_dir("niubash-rc-path-sync");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    // Simulate a user rc that appends a new directory to PATH.
    let extra_dir = temp.join("extra-bin");
    std::fs::create_dir_all(&extra_dir).unwrap();
    let forward = extra_dir.to_string_lossy().replace('\\', "/");
    std::fs::write(
        home.join(NIU_RC_FILE),
        format!("export PATH=\"$PATH:{}\"", forward),
    )
    .unwrap();

    let mut shell = test_shell(HookConfig::default());
    shell.home_dir = home;
    shell.run_startup_rc();

    // After rc, std::env must reflect the executor PATH (including the new dir).
    let process_path = std::env::var("PATH").unwrap_or_default();
    #[cfg(windows)]
    {
        let normalized_extra = forward.to_uppercase().replace('/', "\\");
        assert!(
                process_path.to_uppercase().contains(&normalized_extra),
                "std::env PATH should contain the new directory after run_startup_rc;              got: {}",
                process_path
            );
    }
    #[cfg(not(windows))]
    assert!(
        process_path.contains(&forward),
        "std::env PATH should contain the new directory after run_startup_rc; got: {}",
        process_path
    );

    let _ = std::fs::remove_dir_all(temp);
}

#[test]
fn native_command_not_found_lines_drop_package_search_hints_by_default() {
    // niubash#249: rg owns a compiled-in executable-tool recipe, so the
    // targeted install hint stays; the winget/scoop/choco search block
    // is gone under the default (off) policy — even when every
    // third-party manager is installed.
    let lines = native_command_not_found_hint_lines("rg", |command| {
        matches!(command, "winget" | "scoop" | "choco")
    });

    #[cfg(windows)]
    assert!(
        lines.contains(&"niubash: try 'wpm install ripgrep' to add rg".to_string()),
        "{lines:?}"
    );
    #[cfg(not(windows))]
    assert!(
        lines.iter().any(|line| line.contains("to add rg")),
        "{lines:?}"
    );
    assert!(
        !lines.iter().any(|line| line.contains("wpm install awk")),
        "command-layer and application-tool channels must not cross: {lines:?}"
    );
    assert!(
        !lines.iter().any(|line| line.contains("search hints")),
        "package search hints are opt-in (niubash#249): {lines:?}"
    );
    for manager in ["winget", "scoop", "choco"] {
        assert!(
            !lines.iter().any(|line| line.contains(manager)),
            "third-party managers are never recommended: {lines:?}"
        );
    }
}

#[test]
fn typo_gets_no_package_hint_by_default_issue_249_repro() {
    // owner repro (niubash#249): `% win` printed the command-not-found
    // line and then a winget search advertisement. Under the default
    // policy the hint channel contributes zero lines — the executor's
    // GNU one-liner is the whole output.
    let lines = native_command_not_found_hint_lines("win", |command| {
        matches!(command, "winget" | "scoop" | "choco")
    });
    assert!(lines.is_empty(), "{lines:?}");
}

#[test]
fn command_not_found_hint_wpm_opt_in_suggests_only_wpm_for_near_misses() {
    // Opt-in channel (`NIU_COMMAND_NOT_FOUND_HINT=wpm`):
    // only wpm is ever named, and only when the word is a
    // high-confidence near-miss — dropping the last character hits a
    // known package command name (jq) or an installed command (rg).
    #[cfg(windows)]
    {
        let lines = native_command_not_found_hint_lines_with_policy(
            "jqq",
            |_| false,
            CommandNotFoundHint::Wpm,
        );
        assert_eq!(
            lines,
            vec![
                "niubash: package search hints:".to_string(),
                "  wpm search --name 'jqq'".to_string(),
            ]
        );

        let lines = native_command_not_found_hint_lines_with_policy(
            "rgt",
            |command| command == "rg",
            CommandNotFoundHint::Wpm,
        );
        assert_eq!(
            lines,
            vec![
                "niubash: package search hints:".to_string(),
                "  wpm search --name 'rgt'".to_string(),
            ]
        );
    }
    // wpm does not exist off Windows: the string must never surface
    // there, even with the switch set.
    #[cfg(not(windows))]
    {
        let lines = native_command_not_found_hint_lines_with_policy(
            "jqq",
            |_| true,
            CommandNotFoundHint::Wpm,
        );
        assert!(lines.is_empty(), "{lines:?}");
    }
}

#[test]
fn command_not_found_hint_wpm_opt_in_stays_silent_for_arbitrary_typos() {
    // Trigger tightening (niubash#249): "win" minus its last character
    // ("wi") hits neither an installed command nor a known package
    // command name — a pure typo gets no hint even with the channel on.
    let lines = native_command_not_found_hint_lines_with_policy(
        "win",
        |command| matches!(command, "winget" | "scoop" | "choco"),
        CommandNotFoundHint::Wpm,
    );
    assert!(lines.is_empty(), "{lines:?}");
}

#[test]
fn shell_field_gates_command_not_found_hint_emission() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Default (off): a miss contributes no hint lines at all.
    {
        let shell = test_shell(HookConfig::default());
        assert_eq!(shell.command_not_found_hint, CommandNotFoundHint::Off);
        CHANNEL_CAPTURE.with(|slot| *slot.borrow_mut() = Some(Vec::new()));
        shell.print_command_not_found_hints("win");
        let captured = CHANNEL_CAPTURE.with(|slot| slot.borrow_mut().take());
        assert!(
            captured.unwrap_or_default().is_empty(),
            "default policy must stay silent (niubash#249)"
        );
    }
    // Opt-in (wpm): the near-miss suggestion lands on stderr, wpm only.
    #[cfg(windows)]
    {
        let mut shell = test_shell(HookConfig::default());
        shell.command_not_found_hint = CommandNotFoundHint::Wpm;
        CHANNEL_CAPTURE.with(|slot| *slot.borrow_mut() = Some(Vec::new()));
        shell.print_command_not_found_hints("jqq");
        let captured = CHANNEL_CAPTURE.with(|slot| slot.borrow_mut().take());
        let captured = captured.expect("capture disarmed");
        assert!(
            captured
                .iter()
                .all(|(channel, _)| *channel == ShellChannel::Stderr),
            "hints are stderr-only: {captured:?}"
        );
        let text: String = captured
            .into_iter()
            .map(|(_, bytes)| String::from_utf8(bytes).unwrap())
            .collect();
        assert_eq!(
            text,
            "niubash: package search hints:\n  wpm search --name 'jqq'\n"
        );
        assert!(!text.contains("winget"));
    }
}

#[test]
fn native_command_not_found_hint_lines_include_wpm_without_search() {
    // awk is bundled Unix command layer: wpm keeps managing it, and the
    // hint stays wpm-only (Windows builds; the wpm channel compiles only
    // there).
    #[cfg(windows)]
    {
        let lines = native_command_not_found_hint_lines("awk", |_| false);

        assert_eq!(lines, vec!["niubash: try 'wpm install awk' to add awk"]);
    }
    // On other platforms the command layer has no wpm channel at all.
    #[cfg(not(windows))]
    {
        let lines = native_command_not_found_hint_lines("awk", |_| false);
        assert!(lines.is_empty(), "{lines:?}");
    }
}

#[test]
fn plugin_recipe_hints_stay_cross_platform_and_recipe_backed() {
    // Every hint here must name a compiled-in recipe row (a dead verb
    // would be worse than no hint) — guarded by name against the seed
    // index so a renamed recipe fails loudly.
    for (command, recipe) in [
        ("rg", "ripgrep"),
        ("fd", "fd"),
        ("fzf", "fzf"),
        ("bat", "bat"),
        ("eza", "eza"),
        ("zoxide", "zoxide"),
        ("dust", "dust"),
        ("duf", "duf"),
        ("erd", "erdtree"),
        ("direnv", "direnv"),
        ("starship", "starship"),
    ] {
        assert_eq!(plugin_recipe_for_command(command), Some(recipe));
        assert!(
            crate::plugins::recipes::recipe(recipe).is_some_and(|row| {
                matches!(
                    row.driver,
                    Some(crate::plugins::recipes::RecipeDriver::Download { .. })
                )
            }),
            "hint recipe '{recipe}' for '{command}' has no executable-tool row in the seed index"
        );
        let lines = native_command_not_found_hint_lines(command, |_| false);
        // The platform's primary install command is named directly
        // (wpm on Windows, a native manager elsewhere).
        let first = crate::plugins::recipes::first_recommendation(recipe)
            .unwrap_or_else(|| panic!("{recipe}: no recommendation"));
        assert!(
            lines
                .iter()
                .any(|line| line.contains(&format!("try '{first}'"))),
            "{command}: expected '{first}' in {lines:?}"
        );
    }
}

#[test]
fn native_command_not_found_lines_skip_package_hints_for_paths() {
    let lines = native_command_not_found_hint_lines("./missing", |_| true);

    assert!(lines.is_empty(), "{lines:?}");
}
#[test]
fn interactive_lineno_advances_across_fast_reader_and_multiline_inputs() {
    let _env_lock = PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let temp = unique_temp_dir("niubash-interactive-line-base");
    std::fs::create_dir_all(&temp).unwrap();
    let mut shell = test_shell(HookConfig::default());
    shell.history_path = temp.join("history");
    shell.enter_interactive();
    shell.execute_interactive_line("FIRST=$LINENO").unwrap();
    shell
        .execute_interactive_line("alias mark='SECOND=$LINENO'")
        .unwrap();
    shell.execute_interactive_line("mark").unwrap();
    shell
        .execute_interactive_script("\nFOURTH=$LINENO\nFIFTH=$LINENO\n")
        .unwrap();
    shell.execute_interactive_line("SIXTH=$LINENO").unwrap();
    for (name, expected) in [
        ("FIRST", "1"),
        ("SECOND", "3"),
        ("FOURTH", "5"),
        ("FIFTH", "6"),
        ("SIXTH", "7"),
    ] {
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value(name)
                .as_deref(),
            Some(expected),
            "{name}"
        );
    }
    shell
        .execute_interactive_line("shopt -u expand_aliases")
        .unwrap();
    shell.execute_interactive_line("OFF_LINE=$LINENO").unwrap();
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("OFF_LINE")
            .as_deref(),
        Some("9")
    );
    drop(shell);
    let _ = std::fs::remove_dir_all(temp);
}

#[test]
fn interactive_alias_cli_disable_survives_repl_entry() {
    let _env_lock = PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let temp = unique_temp_dir("niubash-alias-cli-disable");
    std::fs::create_dir_all(&temp).unwrap();
    let mut shell = test_shell(HookConfig::default());
    shell.history_path = temp.join("history");
    let invocation = rubash::invocation::ShellInvocation::parse(&[
        "-i".into(),
        "+O".into(),
        "expand_aliases".into(),
    ])
    .unwrap();
    shell.apply_invocation_before_startup(&invocation).unwrap();
    shell.enter_interactive();
    assert!(shell.session_mut().options().get("expand_aliases") != Some(true));
    drop(shell);
    let _ = std::fs::remove_dir_all(temp);
}

#[test]
fn interactive_same_line_alias_waits_for_next_submission() {
    let _env_lock = PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let temp = unique_temp_dir("niubash-alias-read-boundary");
    std::fs::create_dir_all(&temp).unwrap();
    let mut shell = test_shell(HookConfig::default());
    shell.history_path = temp.join("history");
    shell.enter_interactive();
    assert_eq!(
        shell
            .execute_interactive_line(
                "alias nextprompt='NIU_ALIAS_BOUNDARY_RESULT=next'; nextprompt"
            )
            .unwrap(),
        127
    );
    assert!(shell
        .session_mut()
        .variables()
        .resolved_value("NIU_ALIAS_BOUNDARY_RESULT")
        .is_none());
    assert_eq!(shell.execute_interactive_line("nextprompt").unwrap(), 0);
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("NIU_ALIAS_BOUNDARY_RESULT")
            .as_deref(),
        Some("next")
    );
    drop(shell);
    let _ = std::fs::remove_dir_all(temp);
}

#[test]
fn live_alias_executes_after_separate_interactive_submissions() {
    let _env_lock = PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let temp = unique_temp_dir("niubash-live-alias");
    std::fs::create_dir_all(&temp).unwrap();
    let mut shell = test_shell(HookConfig::default());
    shell.history_path = temp.join("history");
    shell.enter_interactive();
    assert_eq!(
        shell
            .execute_interactive_line("alias ll='NIU_LIVE_ALIAS_RESULT=expanded'")
            .unwrap(),
        0
    );
    assert!(shell.session_mut().options().get("expand_aliases") == Some(true));
    assert!(shell
        .session_mut()
        .variables()
        .resolved_value("__RUBASH_ALIAS_STREAMED")
        .is_none());
    assert_eq!(
        shell.aliases.get("ll").map(String::as_str),
        Some("NIU_LIVE_ALIAS_RESULT=expanded")
    );
    assert_eq!(shell.execute_interactive_line("alias ll").unwrap(), 0);
    assert_eq!(shell.execute_interactive_line("ll").unwrap(), 0);
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("NIU_LIVE_ALIAS_RESULT")
            .as_deref(),
        Some("expanded")
    );
    drop(shell);
    let _ = std::fs::remove_dir_all(temp);
}

/// #863 slice 1 parity pin: the two production probes that used to
/// read `Executor::alias_expansion_enabled` (the interactive
/// reader-batch admission and the script driver's alias routing)
/// now read `options().get("expand_aliases")` through the session
/// contract. The executor predicate hand-parses the serialized
/// shopt state while the view reads the same state through the
/// shopt machinery; this pin holds the two reads equal across
/// every flip shape the seams can take — plain shopt flips both
/// ways and the POSIX-mode fold, where the engine folds
/// posixly_correct into the shopt state itself.
#[test]
fn expand_aliases_options_view_matches_executor_predicate() {
    let _env_lock = PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());

    let assert_parity = |shell: &mut Shell, stage: &str| {
        let view_enabled = shell.session_mut().options().get("expand_aliases") == Some(true);
        let shopt_enabled = shell
            .session_mut()
            .run("shopt -q expand_aliases", &RunOptions::default())
            .expect("shopt probe runs")
            .status
            == 0;
        assert_eq!(
            view_enabled, shopt_enabled,
            "options view and shopt -q expand_aliases disagree at {stage}"
        );
    };

    assert_parity(&mut shell, "test_shell default");
    shell.session_mut().options().set("expand_aliases", false);
    assert_parity(&mut shell, "shopt off");
    shell.session_mut().options().set("expand_aliases", true);
    assert_parity(&mut shell, "shopt on");
    shell.session_mut().options().set("posix", true);
    assert_parity(&mut shell, "posix fold on");
    shell.session_mut().options().set("expand_aliases", false);
    assert_parity(&mut shell, "shopt off under posix");
    shell.session_mut().options().set("posix", false);
    assert_parity(&mut shell, "posix fold off");
}

#[test]
fn alias_mirror_tracks_successful_interactive_alias_commands() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());

    shell
        .execute_interactive_line("alias gst='git status'")
        .unwrap();
    assert_eq!(
        shell.aliases.get("gst").map(String::as_str),
        Some("git status")
    );

    shell.execute_interactive_line("unalias gst").unwrap();
    assert!(!shell.aliases.contains_key("gst"));
}

#[test]
fn completion_state_tracks_shell_local_variables_after_interactive_source() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());

    shell
        .execute_interactive_line("SOURCE_COMPLETION_VAR=from-source")
        .unwrap();

    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("SOURCE_COMPLETION_VAR")
            .as_deref(),
        Some("from-source")
    );
    assert!(shell
        .completion_probe("$SOURCE_COMPLETION", "$SOURCE_COMPLETION".len())
        .contains(&"$SOURCE_COMPLETION_VAR".to_string()));
}

/// GAP-4 (niubash#863): line-interleaved changes are visible to
/// completion IMMEDIATELY — a variable and a function defined
/// after the last refresh point are candidates on the very next
/// probe with NO `update_completion_state` call in between,
/// because the completer captures `Session::completion_view`
/// live. This is the property the retired snapshot machine
/// could only approximate (and the reason niubash#594's
/// fingerprint-gate pin, which asserted the gate's skip-rebuild
/// bookkeeping on the snapshot fields themselves, retired with
/// it: the gate is gone, the observable contract — readers
/// never see stale state — is asserted here and by the
/// `issue594_completion_state_tracks_*` pins below).
#[test]
fn gap4_completion_reads_live_view_without_sync() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());

    shell.update_completion_state();
    // Define AFTER the refresh point, then probe without any
    // further update call: under the snapshot these candidates
    // could not exist until the next line's sync ran.
    shell
        .execute_script("GAP4_LIVE_VAR=now\ngap4livefn() { true; }\n")
        .unwrap();
    assert!(
        shell
            .completion_probe("$GAP4_LIVE_V", "$GAP4_LIVE_V".len())
            .contains(&"$GAP4_LIVE_VAR".to_string()),
        "a variable defined after the last sync must complete live"
    );
    assert!(
        shell
            .completion_probe("gap4livef", "gap4livef".len())
            .contains(&"gap4livefn".to_string()),
        "a function defined after the last sync must complete live"
    );

    // And the reverse direction is live too: unsetting removes
    // the candidate with no sync in between.
    shell
        .execute_script("unset GAP4_LIVE_VAR\nunset -f gap4livefn\n")
        .unwrap();
    assert!(!shell
        .completion_probe("$GAP4_LIVE_V", "$GAP4_LIVE_V".len())
        .contains(&"$GAP4_LIVE_VAR".to_string()));
    assert!(!shell
        .completion_probe("gap4livef", "gap4livef".len())
        .contains(&"gap4livefn".to_string()));
}

/// niubash#840: the completion behavior was write-once — seeded
/// into the shared state at construction and never re-synced, so a
/// behavior resolved mid-session (the setup re-apply path
/// re-resolves it with the menu/autosuggest/highlighting settings)
/// never reached the completer. `update_completion_state` now
/// copies the shell's current behavior on every sync.
#[test]
fn issue840_completion_behavior_resyncs_on_every_update() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    assert_eq!(
        shell.completion_state.lock().unwrap().behavior,
        CompletionBehavior::default()
    );

    let changed = CompletionBehavior {
        case_sensitive: true,
        match_mode: crate::completion::CompletionMatchMode::Substring,
        max_command_results: Some(3),
    };
    shell.completion_behavior = changed;
    shell.update_completion_state();
    assert_eq!(shell.completion_state.lock().unwrap().behavior, changed);

    // Not write-once in either direction: resolving back to the
    // default reaches the state on the next sync too.
    shell.completion_behavior = CompletionBehavior::default();
    shell.update_completion_state();
    assert_eq!(
        shell.completion_state.lock().unwrap().behavior,
        CompletionBehavior::default()
    );

    // The completer observes the re-synced behavior: a
    // case-sensitive shell no longer completes a function name
    // from a differently-cased prefix.
    shell
        .execute_interactive_line("Issue840Fn() { true; }")
        .unwrap();
    assert!(shell
        .completion_probe("issue840f", "issue840f".len())
        .contains(&"Issue840Fn".to_string()));
    shell.completion_behavior = changed;
    assert!(!shell
        .completion_probe("issue840f", "issue840f".len())
        .contains(&"Issue840Fn".to_string()));
}

#[test]
fn issue594_completion_state_tracks_function_define_and_unset() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());

    shell
        .execute_interactive_line("issue594fn() { true; }")
        .unwrap();
    assert!(shell
        .completion_probe("issue594f", "issue594f".len())
        .contains(&"issue594fn".to_string()));

    shell
        .execute_interactive_line("unset -f issue594fn")
        .unwrap();
    assert!(!shell
        .completion_probe("issue594f", "issue594f".len())
        .contains(&"issue594fn".to_string()));
}

#[test]
fn issue833_poisoned_completion_state_lock_still_updates() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());

    // GAP-4 (niubash#863): the variable's presence is read from
    // the live view through the probe — the snapshot field this
    // pin used to assert on retired with the snapshot machine.
    shell
        .execute_interactive_line("ISSUE833_VAR=before")
        .unwrap();
    assert!(shell
        .completion_probe("$ISSUE833_VA", "$ISSUE833_VA".len())
        .contains(&"$ISSUE833_VAR".to_string()));

    // Poison the completion_state lock the way a panic in a
    // writer would: the guard drops during unwind.
    let state = shell.completion_state.clone();
    let handle = std::thread::spawn(move || {
        let _guard = state.lock().unwrap();
        panic!("issue833: deliberate completion_state poison");
    });
    assert!(handle.join().is_err());
    assert!(
        shell.completion_state.lock().is_err(),
        "the lock must actually be poisoned for this pin to mean anything"
    );

    // Before the fix, every later update_completion_state was
    // skipped silently and the host faces froze at their
    // pre-poison values. The refresh must still land (through
    // the recovered guard), and the completer — whose engine
    // faces no longer pass through this lock at all — must
    // still serve the new variable.
    shell
        .execute_interactive_line("ISSUE833_VAR=after")
        .unwrap();
    shell.update_completion_state();
    let state = shell
        .completion_state
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    assert_eq!(
        state.tmp_base,
        shell.session().resolve_shell_path("/tmp"),
        "the host-carried refresh must land despite the poison"
    );
    drop(state);
    assert!(shell
        .completion_probe("$ISSUE833_VA", "$ISSUE833_VA".len())
        .contains(&"$ISSUE833_VAR".to_string()));
}

#[test]
fn issue594_completion_state_tracks_alias_and_env_value_changes() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());

    shell
        .execute_interactive_line("alias i594ll='ls -la'")
        .unwrap();
    assert!(shell
        .completion_probe("i594l", "i594l".len())
        .contains(&"i594ll".to_string()));

    shell.execute_interactive_line("unalias i594ll").unwrap();
    assert!(!shell
        .completion_probe("i594l", "i594l".len())
        .contains(&"i594ll".to_string()));

    // GAP-4 (niubash#863): the env half reads the live view
    // through the probe — the snapshot field this pin used to
    // read directly retired with the snapshot machine. The
    // observable contract is unchanged: the completer tracks
    // the value's define (and, via the probe's candidate set,
    // its presence) as lines run.
    shell.execute_interactive_line("ISSUE594_V=alpha").unwrap();
    assert!(shell
        .completion_probe("$ISSUE594_", "$ISSUE594_".len())
        .contains(&"$ISSUE594_V".to_string()));
    shell.execute_interactive_line("ISSUE594_V=beta").unwrap();
    assert!(shell
        .completion_probe("$ISSUE594_", "$ISSUE594_".len())
        .contains(&"$ISSUE594_V".to_string()));
    // The captured view carries the CURRENT value, not the
    // first one the old snapshot would have gated on.
    let view = shell.session().completion_view();
    assert_eq!(
        view.env
            .iter()
            .find(|(name, _)| name == "ISSUE594_V")
            .map(|(_, value)| value.as_str()),
        Some("beta")
    );
}

// GAP-4 (niubash#863): the niubash#594 host fingerprint pin
// (`issue594_completion_env_fingerprint_is_stable_and_change_sensitive`)
// retired with the helper it pinned — the host no longer derives
// an env fingerprint for its snapshot gate, because there is no
// snapshot and no gate. The fingerprint contract itself (same
// state ⇒ same fingerprint, any change ⇒ different) moved to the
// engine's `CompletionView::env_fingerprint`, pinned engine-side
// in rubash's GAP-4 consumer tests; the highlighter's memo
// retirement on env change is pinned by the niubash#574 tests.

#[test]
fn execute_interactive_script_runs_multiline_compound_blocks() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());

    shell.execute_interactive_line("HTTP_CODE=200").unwrap();
    let code = shell
        .execute_interactive_script("if [ $HTTP_CODE -eq 200 ]; then\n  RESULT=OK\nfi")
        .unwrap();

    assert_eq!(code, 0);
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("RESULT")
            .as_deref(),
        Some("OK")
    );
}

#[test]
fn shell_path_to_host_path_converts_drive_style_paths() {
    if cfg!(windows) {
        assert_eq!(
            shell_path_to_host_path("/c/Users/me/project"),
            "C:/Users/me/project"
        );
        assert_eq!(shell_path_to_host_path("/d"), "D:/");
    } else {
        assert_eq!(
            shell_path_to_host_path("/c/Users/me/project"),
            "/c/Users/me/project"
        );
    }
}

#[test]
fn host_path_to_shell_path_uses_windows_native_drive_paths() {
    if cfg!(windows) {
        assert_eq!(
            host_path_to_shell_path(r"C:\Users\me\project"),
            "C:/Users/me/project"
        );
        assert_eq!(
            host_path_to_shell_path("C:/Users/me/project"),
            "C:/Users/me/project"
        );
    } else {
        assert_eq!(
            host_path_to_shell_path("/home/me/project"),
            "/home/me/project"
        );
    }
}

#[test]
fn resolve_shell_path_argument_expands_current_user_tilde() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("niubash-tilde-path");
    let home = temp.join("home");
    let _home_guard = EnvVarGuard::set("HOME", &home);
    let _userprofile_guard = EnvVarGuard::set("USERPROFILE", &home);

    assert_eq!(
        host_display_path(&resolve_shell_path_argument("C:/work", "~")),
        host_display_path(&home)
    );
    assert_eq!(
        host_display_path(&resolve_shell_path_argument("C:/work", "~/dir/file.txt")),
        host_display_path(&home.join("dir").join("file.txt"))
    );
    assert_eq!(
        host_display_path(&resolve_shell_path_argument("C:/work", r"~\dir\file.txt")),
        host_display_path(&home.join("dir").join("file.txt"))
    );
    assert_eq!(
        host_display_path(&resolve_shell_path_argument("C:/work", "~other/file.txt")),
        host_display_path(&PathBuf::from("C:/work").join("~other").join("file.txt"))
    );
}

#[test]
fn shell_home_dir_accepts_shell_style_userprofile() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _home_guard = EnvVarGuard::set_value("HOME", "");
    let _userprofile_guard = EnvVarGuard::set_value("USERPROFILE", "/c/Users/example");

    let home = shell_home_dir().unwrap();
    if cfg!(windows) {
        assert_eq!(host_display_path(&home), "C:/Users/example");
    } else {
        assert_eq!(host_display_path(&home), "/c/Users/example");
    }
}

/// niubash#302: the shared resolver honors `HOME` isolation on every
/// platform — an explicit `HOME` override wins over `USERPROFILE`
/// (the pre-#302 Windows order preferred the system profile, which
/// leaked HOME-only sandboxes back into the real home).
#[test]
fn shell_home_dir_prefers_home_env_over_userprofile() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("niubash-userprofile-home-precedence");
    let home = temp.join("home");
    let userprofile = temp.join("userprofile");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&userprofile).unwrap();
    let _home_guard = EnvVarGuard::set("HOME", &home);
    let _userprofile_guard = EnvVarGuard::set("USERPROFILE", &userprofile);

    assert_eq!(
        crate::path_utils::normalize_existing_host_path(shell_home_dir().unwrap()),
        crate::path_utils::normalize_existing_host_path(home.clone())
    );

    let _ = std::fs::remove_dir_all(temp);
}

#[test]
fn startup_rc_uses_shell_style_userprofile_when_home_is_empty() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("niubash-shell-style-home-startup");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join(NIU_RC_FILE), "export NIU_RC_SOURCE=primary\n").unwrap();
    let host_home = host_display_path(&home);
    let shell_style_home =
        if cfg!(windows) && host_home.len() >= 2 && host_home.as_bytes()[1] == b':' {
            let drive = (host_home.as_bytes()[0] as char).to_ascii_lowercase();
            format!("/{drive}{}", &host_home[2..])
        } else {
            host_home
        };
    let _home_guard = EnvVarGuard::set_value("HOME", "");
    let _userprofile_guard = EnvVarGuard::set_value("USERPROFILE", &shell_style_home);

    let mut shell = Shell::new().unwrap();
    shell.run_startup_rc();

    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("NIU_RC_SOURCE")
            .as_deref(),
        Some("primary")
    );
    if cfg!(windows) {
        assert!(
            shell
                .session_mut()
                .variables()
                .resolved_value("HOME")
                .is_some_and(|value| is_windows_drive_path(&value)),
            "HOME should be Windows-native for external tools, got {:?}",
            shell
                .session_mut()
                .variables()
                .resolved_value("HOME")
                .as_deref()
        );
    }
}

#[test]
fn windows_drive_only_paths_normalize_to_drive_root() {
    if cfg!(windows) {
        assert_eq!(windows_drive_path_to_slash_drive("C:"), Some("/c/".into()));
        assert_eq!(
            windows_drive_path_to_slash_drive("C:/Users/me"),
            Some("/c/Users/me".into())
        );
    } else {
        assert_eq!(windows_drive_path_to_slash_drive("C:"), None);
    }
}

#[test]
fn bare_windows_drive_commands_rewrite_to_cd_drive_root() {
    let tokens = tokenize("c:; echo keep");
    let mut ast = parse(&tokens);
    normalize_bare_windows_drive_commands(&mut ast);

    if cfg!(windows) {
        assert_eq!(ast.commands[0].words, vec!["cd", "C:/"]);
        assert_eq!(
            ast.commands[0].word_kinds,
            vec![TokenKind::Word, TokenKind::Word]
        );
        assert_eq!(ast.commands[0].word_metadata.len(), 2);
        assert_eq!(ast.commands[1].words, vec!["echo", "keep"]);
    } else {
        assert_eq!(ast.commands[0].words, vec!["c:"]);
    }
}

#[test]
fn windows_drive_normalization_descends_into_and_or_lists() {
    let tokens = tokenize("cd c: && c:");
    let mut ast = parse(&tokens);
    normalize_bare_windows_drive_commands(&mut ast);
    normalize_cd_windows_drive_args(&mut ast);

    if cfg!(windows) {
        let and_or_list = ast.commands[0].and_or_list.as_ref().unwrap();
        assert_eq!(and_or_list.commands[0].words, vec!["cd", "/c/"]);
        assert_eq!(and_or_list.commands[1].words, vec!["cd", "/c/"]);
    } else {
        let and_or_list = ast.commands[0].and_or_list.as_ref().unwrap();
        assert_eq!(and_or_list.commands[0].words, vec!["cd", "c:"]);
        assert_eq!(and_or_list.commands[1].words, vec!["c:"]);
    }
}

#[test]
fn cd_slash_drive_args_normalize_to_windows_roots() {
    let tokens = tokenize("cd /d && cd /e/projects");
    let mut ast = parse(&tokens);
    normalize_cd_windows_drive_args(&mut ast);

    if cfg!(windows) {
        let and_or_list = ast.commands[0].and_or_list.as_ref().unwrap();
        assert_eq!(and_or_list.commands[0].words, vec!["cd", "D:/"]);
        assert_eq!(and_or_list.commands[1].words, vec!["cd", "E:/projects"]);
    } else {
        let and_or_list = ast.commands[0].and_or_list.as_ref().unwrap();
        assert_eq!(and_or_list.commands[0].words, vec!["cd", "/d"]);
        assert_eq!(and_or_list.commands[1].words, vec!["cd", "/e/projects"]);
    }
}

#[test]
fn process_path_from_shell_path_list_converts_msys_drive_entries() {
    let _lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let session = Session::builder().build().expect("test session builds");
    if cfg!(windows) {
        assert_eq!(
            process_path_from_shell_path_list("/c/Users/me/bin;C:/Windows/System32", &session),
            r"C:\Users\me\bin;C:\Windows\System32"
        );
    } else {
        let path = ":/home/me/bin::/usr/bin:";
        let actual = process_path_from_shell_path_list(path, &session);
        assert!(matches!(actual, std::borrow::Cow::Borrowed(_)));
        assert_eq!(actual, path);
    }
}

#[test]
fn path_sync_matches_snapshot_resolver_after_session_changes() {
    let _lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut session = Session::builder().build().expect("test session builds");
    for temp in ["D:/one", "D:/two words"] {
        session.variables().set("TMPDIR", temp);
        let snapshot: HashMap<_, _> = session.environment_full().into_iter().collect();
        for entry in [
            "/tmp",
            "/usr/bin",
            "/c/a b",
            "/mnt/d/tools",
            "C:/bin",
            "rel",
        ] {
            assert_eq!(
                vec![session.resolve_shell_path(entry)],
                Session::resolve_shell_path_process_entries_from_env(entry, &snapshot),
                "{entry} with TMPDIR={temp}"
            );
        }
        let path = ":/tmp::/usr/bin;C:/bin:/c/a b:";
        let expected = if cfg!(windows) {
            split_shell_path_list(path)
                .iter()
                .flat_map(|s| Session::resolve_shell_path_process_entries_from_env(s, &snapshot))
                .map(|p| p.to_string_lossy().replace('/', "\\"))
                .collect::<Vec<_>>()
                .join(";")
        } else {
            path.to_owned()
        };
        assert_eq!(process_path_from_shell_path_list(path, &session), expected);
    }
}

/// Windows-only: `is_windows_drive_colon` is gated on cfg!(windows), so
/// off Windows every ':' is a separator and `D:/repo/bin` is two entries.
/// The drive-prefix preservation is a Win32 PATH parsing contract.
#[cfg(windows)]
#[test]
fn split_shell_path_list_preserves_windows_drive_colons() {
    assert_eq!(
        split_shell_path_list("D:/repo/bin:D:/sdk/tools:/usr/bin"),
        vec![
            "D:/repo/bin".to_string(),
            "D:/sdk/tools".to_string(),
            "/usr/bin".to_string(),
        ]
    );
    assert_eq!(
        split_shell_path_list("C:/Windows;D:\\Tools:/c/bin"),
        vec![
            "C:/Windows".to_string(),
            "D:\\Tools".to_string(),
            "/c/bin".to_string(),
        ]
    );
    if cfg!(windows) {
        assert_eq!(
            split_shell_path_list("D:/repo/bin"),
            vec!["D:/repo/bin".to_string()]
        );
    }
}

#[cfg(windows)]
#[test]
fn installed_winuxcmd_root_maps_host_path_helpers() {
    // Mutates the process env (NIU_ROOT): serialize with every other
    // env-touching test (Windows env races — wt61).
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _root_guard = EnvVarGuard::set_value("NIU_ROOT", "");
    let root = unique_temp_dir("niubash-installed-root");
    let configured = root.join("root");
    let winuxcmd = configured.join("usr/bin/winuxcmd.exe");
    std::fs::create_dir_all(winuxcmd.parent().unwrap()).unwrap();
    std::fs::write(&winuxcmd, b"test").unwrap();
    let shell_root = prepare_shell_root(Some(&winuxcmd)).unwrap();
    assert_eq!(shell_root, Some(configured.clone()));
    // niubash#758: the payload root carries the /dev/shm scratch
    // directory from first provisioning.
    assert!(configured.join("dev").join("shm").is_dir());
    // niubash#352: the probe-first provisioning still lays down the
    // whole tree, a re-run over an existing tree is a no-op, and a
    // leaf removed between starts comes back on the next one.
    let provisioned = ["bin", "usr/bin", "usr/local/bin", "etc", "var", "dev/shm"];
    for relative in provisioned {
        assert!(configured.join(relative).is_dir(), "{relative} missing");
    }
    std::fs::remove_dir(configured.join("etc")).unwrap();
    std::fs::remove_dir(configured.join("dev").join("shm")).unwrap();
    assert_eq!(
        prepare_shell_root(Some(&winuxcmd)).unwrap(),
        Some(configured.clone())
    );
    for relative in provisioned {
        assert!(
            configured.join(relative).is_dir(),
            "{relative} not restored"
        );
    }

    let mut env = HashMap::new();
    env.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        configured.to_string_lossy().to_string(),
    );
    let mut session = Session::builder().build().expect("test session builds");
    session
        .variables()
        .set("__RUBASH_SHELL_ROOT", &configured.to_string_lossy());
    assert_eq!(
        process_path_from_shell_path_list("/usr/bin:/bin", &session),
        format!(
            r"{}\usr\bin;{}\bin",
            configured.display(),
            configured.display()
        )
    );
    assert_eq!(
        Session::resolve_shell_path_from_env("/etc", &env),
        configured.join("etc")
    );
    assert_eq!(
        host_path_to_shell_path_with_root(
            &configured.join("etc").to_string_lossy(),
            Some(&configured),
        ),
        "/etc"
    );

    let _ = std::fs::remove_dir_all(root);
}

#[cfg(windows)]
#[test]
fn installed_shell_root_is_published_to_the_child_environment() {
    // Mutates the process env (NIU_ROOT): serialize with every other
    // env-touching test (Windows env races — wt61).
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _root_guard = EnvVarGuard::set_value("NIU_ROOT", "");
    let root = unique_temp_dir("niubash-published-root");

    // An absent root leaves the environment alone.
    publish_process_shell_root(None);
    assert!(std::env::var_os("NIU_ROOT").is_none_or(|value| value.is_empty()));

    // A derived root becomes a real process variable, which is what a
    // bundled WinuxCmd applet reads through native_path.cppm::
    // shell_ns::root before it resolves `/usr/bin` in the shell tree.
    publish_process_shell_root(Some(&root));
    assert_eq!(
        std::env::var_os("NIU_ROOT").map(PathBuf::from),
        Some(root.clone())
    );

    // A root the process already carries (MSIX, or a parent session)
    // is never overwritten.
    let other = unique_temp_dir("niubash-other-root");
    publish_process_shell_root(Some(&other));
    assert_eq!(std::env::var_os("NIU_ROOT").map(PathBuf::from), Some(root));

    let _ = std::fs::remove_dir_all(other);
}

/// niubash#1144: an all-users install tree refuses unelevated writes.
/// That refusal may cost one directory's POSIX spelling, never the
/// session; every other creation failure still fails the start.
#[test]
fn shell_root_skeleton_absorbs_only_read_only_tree_refusals() {
    let dir = Path::new(r"C:\Program Files\Niubash\winuxcmd\etc");
    assert!(tolerate_read_only_tree(dir, Ok(())).is_ok());
    for kind in [
        std::io::ErrorKind::PermissionDenied,
        std::io::ErrorKind::ReadOnlyFilesystem,
    ] {
        assert!(
            tolerate_read_only_tree(dir, Err(std::io::Error::from(kind))).is_ok(),
            "{kind:?} is a read-only tree's refusal and must be absorbed"
        );
    }
    for kind in [
        std::io::ErrorKind::AlreadyExists,
        std::io::ErrorKind::NotFound,
        std::io::ErrorKind::Other,
    ] {
        let error = tolerate_read_only_tree(dir, Err(std::io::Error::from(kind))).unwrap_err();
        assert_eq!(error.kind(), kind, "{kind:?} must still fail the start");
    }
}

/// A writable root receives every directory of the skeleton the
/// installer also provisions, and re-provisioning is a no-op.
#[test]
fn shell_root_skeleton_provisions_every_listed_directory() {
    let root = unique_temp_dir("niubash-skeleton-root");
    provision_shell_root_skeleton(&root).unwrap();
    for relative in SHELL_ROOT_SKELETON {
        assert!(root.join(relative).is_dir(), "{relative} was not created");
    }
    provision_shell_root_skeleton(&root).unwrap();
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn comspec_is_published_under_its_canonical_spelling() {
    // Mutates the process env (COMSPEC/ComSpec): serialize with every
    // other env-touching test (Windows env races — wt61).
    // Declaration order matters on Windows: the block holds one
    // case-insensitive entry, so the mixed-case guard must drop last to
    // restore the original `ComSpec` spelling (guards drop in reverse
    // declaration order).
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _mixed_guard = EnvVarGuard::unset("ComSpec");
    let _canonical_guard = EnvVarGuard::unset("COMSPEC");

    // No ComSpec at all: nothing is mirrored.
    assert_eq!(comspec_mirror_value(), None);

    // An explicit canonical COMSPEC always wins. It must be written
    // while no entry exists: on Windows the env block keeps the
    // FIRST spelling for a name, so a `set_var("COMSPEC")` issued
    // after a `ComSpec` entry only updates that entry's value and
    // the canonical spelling never materializes — the very trap the
    // retired env-rename design fell into.
    {
        let _explicit = EnvVarGuard::set_value("COMSPEC", r"C:\explicit-993\cmd.exe");
        assert_eq!(comspec_mirror_value(), None);
        let mut session = Session::builder().build().expect("test session builds");
        mirror_comspec_canonical(&mut session);
        assert_eq!(
            session.variables().resolved_value("COMSPEC").as_deref(),
            Some(r"C:\explicit-993\cmd.exe")
        );
    }

    // A mixed-case ComSpec supplies the mirror's value. The process
    // env is never mutated — SetEnvironmentVariableW keeps the first
    // spelling, so the session carries the mirror instead.
    let _comspec_guard = EnvVarGuard::set_value("ComSpec", r"C:\fake-993\cmd.exe");
    assert_eq!(
        comspec_mirror_value().as_deref(),
        Some(r"C:\fake-993\cmd.exe")
    );

    // The session seed gives `$COMSPEC` the import face — exported —
    // while `$ComSpec` stays imported under the same value.
    let mut session = Session::builder().build().expect("test session builds");
    mirror_comspec_canonical(&mut session);
    assert_eq!(
        session.variables().resolved_value("COMSPEC").as_deref(),
        Some(r"C:\fake-993\cmd.exe")
    );
    assert_eq!(
        session.variables().resolved_value("ComSpec").as_deref(),
        Some(r"C:\fake-993\cmd.exe")
    );
    assert!(
        session
            .environment()
            .iter()
            .any(|(name, value)| name == "COMSPEC" && value == r"C:\fake-993\cmd.exe"),
        "the mirrored COMSPEC must be exported, the face an env import carries"
    );
}

#[test]
fn parameter_pattern_removal_wins_before_equals_in_pattern() {
    // The `=` and `\"` inside the pattern body are pattern text, not
    // assignment syntax — rubash parses them natively now.
    let script = r##"line='<rect x="0" fill="#fe0000"/>'; rest=${line#*fill=\"}; printf '%s\n' "${rest%%\"*}""##;
    let script = normalize_native_windows_path_literals(script);

    let mut shell = test_shell(HookConfig::default());
    assert_eq!(shell.execute_script(&script).unwrap(), 0);
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("rest")
            .as_deref(),
        Some("#fe0000\"/>")
    );
}

#[test]
fn native_windows_path_literals_are_normalized_before_tokenize() {
    if cfg!(windows) {
        assert_eq!(
            normalize_native_windows_path_literals(r"ls C:\Users\me"),
            r"ls C:\\Users\\me"
        );
        assert_eq!(
            normalize_native_windows_path_literals(r"ls --root=C:\Users\me"),
            r"ls --root=C:\\Users\\me"
        );
        assert_eq!(
            normalize_native_windows_path_literals(r"echo foo\ bar C:\Users\me"),
            r"echo foo\ bar C:\\Users\\me"
        );
        assert_eq!(
            normalize_native_windows_path_literals(r"echo 'C:\Users\me'"),
            r"echo 'C:\Users\me'"
        );
        assert_eq!(
            normalize_native_windows_path_literals(r"echo http:\example"),
            r"echo http:\example"
        );
    } else {
        assert_eq!(
            normalize_native_windows_path_literals(r"ls C:\Users\me"),
            r"ls C:\Users\me"
        );
    }
}

#[test]
fn native_windows_path_literals_survive_rubash_tokenize() {
    if !cfg!(windows) {
        return;
    }

    let line = normalize_native_windows_path_literals(r"ls C:\Users\me; echo C:\Users\me");
    let tokens = tokenize(&line);
    let mut ast = parse(&tokens);
    normalize_cd_windows_drive_args(&mut ast);
    normalize_winuxcmd_slash_drive_args(&mut ast);

    assert_eq!(ast.commands[0].words[1], "C:\x14Users\x14me");
    assert_eq!(ast.commands[1].words[1], "C:\x14Users\x14me");
}

#[test]
fn winuxcmd_slash_drive_args_are_translated_for_path_commands() {
    let tokens = tokenize(
            "ls /c/Users; mktemp /c/Users/test.XXXXXX.tmp; echo /c/Users; RealPath.Exe /c/Users; sha256sum /c/Users/file; ln /c/Users/a /c/Users/b; printf /c/Users; mkdir -p /c/Users/tmp && mktemp /c/Users/tmp/test.XXXXXX.tmp",
        );
    let mut ast = parse(&tokens);
    normalize_winuxcmd_slash_drive_args(&mut ast);

    if cfg!(windows) {
        assert_eq!(ast.commands[0].words[1], "C:/Users");
        assert_eq!(ast.commands[1].words[1], "C:/Users/test.XXXXXX.tmp");
        assert_eq!(ast.commands[2].words[1], "/c/Users");
        assert_eq!(ast.commands[3].words[1], "C:/Users");
        assert_eq!(ast.commands[4].words[1], "C:/Users/file");
        assert_eq!(ast.commands[5].words[1], "C:/Users/a");
        assert_eq!(ast.commands[5].words[2], "C:/Users/b");
        assert_eq!(ast.commands[6].words[1], "/c/Users");
        let and_or_list = ast.commands[7].and_or_list.as_ref().unwrap();
        assert_eq!(and_or_list.commands[0].words[2], "C:/Users/tmp");
        assert_eq!(
            and_or_list.commands[1].words[1],
            "C:/Users/tmp/test.XXXXXX.tmp"
        );
    } else {
        assert_eq!(ast.commands[0].words[1], "/c/Users");
        assert_eq!(ast.commands[1].words[1], "/c/Users/test.XXXXXX.tmp");
        assert_eq!(ast.commands[2].words[1], "/c/Users");
        assert_eq!(ast.commands[3].words[1], "/c/Users");
        assert_eq!(ast.commands[4].words[1], "/c/Users/file");
        assert_eq!(ast.commands[5].words[1], "/c/Users/a");
        assert_eq!(ast.commands[5].words[2], "/c/Users/b");
        assert_eq!(ast.commands[6].words[1], "/c/Users");
        let and_or_list = ast.commands[7].and_or_list.as_ref().unwrap();
        assert_eq!(and_or_list.commands[0].words[2], "/c/Users/tmp");
        assert_eq!(
            and_or_list.commands[1].words[1],
            "/c/Users/tmp/test.XXXXXX.tmp"
        );
    }
}

#[test]
fn winuxcmd_pattern_operands_are_not_slash_drive_translated() {
    let tokens = tokenize(
            "grep -F \"/h/\" /c/Users/file; grep /h/ /c/Users/file; grep -e /h/ /c/Users/file; grep -f /c/patfile /c/Users/file; grep -A 2 /h/ /c/Users/file; sed /h/d /c/Users/file; awk /h/ /c/Users/file; find /c/Users -name /h/ -print; find /e/ -maxdepth 1",
        );
    let mut ast = parse(&tokens);
    normalize_winuxcmd_slash_drive_args(&mut ast);

    if cfg!(windows) {
        assert_eq!(ast.commands[0].words[2], "/h/");
        assert_eq!(ast.commands[0].words[3], "C:/Users/file");
        assert_eq!(ast.commands[1].words[1], "/h/");
        assert_eq!(ast.commands[1].words[2], "C:/Users/file");
        assert_eq!(ast.commands[2].words[2], "/h/");
        assert_eq!(ast.commands[2].words[3], "C:/Users/file");
        assert_eq!(ast.commands[3].words[2], "C:/patfile");
        assert_eq!(ast.commands[3].words[3], "C:/Users/file");
        assert_eq!(ast.commands[4].words[1], "-A");
        assert_eq!(ast.commands[4].words[2], "2");
        assert_eq!(ast.commands[4].words[3], "/h/");
        assert_eq!(ast.commands[4].words[4], "C:/Users/file");
        assert_eq!(ast.commands[5].words[1], "/h/d");
        assert_eq!(ast.commands[5].words[2], "C:/Users/file");
        assert_eq!(ast.commands[6].words[1], "/h/");
        assert_eq!(ast.commands[6].words[2], "C:/Users/file");
        assert_eq!(ast.commands[7].words[1], "C:/Users");
        assert_eq!(ast.commands[7].words[3], "/h/");
        assert_eq!(ast.commands[8].words[1], "E:/");
    } else {
        assert_eq!(ast.commands[0].words[2], "/h/");
        assert_eq!(ast.commands[0].words[3], "/c/Users/file");
        assert_eq!(ast.commands[3].words[2], "/c/patfile");
        assert_eq!(ast.commands[4].words[3], "/h/");
        assert_eq!(ast.commands[5].words[1], "/h/d");
        assert_eq!(ast.commands[6].words[1], "/h/");
        assert_eq!(ast.commands[7].words[1], "/c/Users");
        assert_eq!(ast.commands[7].words[3], "/h/");
        assert_eq!(ast.commands[8].words[1], "/e/");
    }
}

#[test]
fn filesystem_blind_string_tools_keep_slash_drive_operands_verbatim() {
    // niubash#346(c): dirname/basename never stat their operand, so a
    // POSIX-shaped NAME such as /a/b is display text, not a drive form.
    // The host must not fold it to A:/b before rubash's own mask runs
    // (rubash argv_data_primary_positions exempts the same two tools).
    let tokens =
        tokenize("dirname /a/b; basename /a/b/c.txt; dirname -z /a/b /usr/bin/seq; dirname a/b");
    let mut ast = parse(&tokens);
    normalize_winuxcmd_slash_drive_args(&mut ast);

    assert_eq!(ast.commands[0].words[1], "/a/b");
    assert_eq!(ast.commands[1].words[1], "/a/b/c.txt");
    assert_eq!(ast.commands[2].words[1], "-z");
    assert_eq!(ast.commands[2].words[2], "/a/b");
    assert_eq!(ast.commands[2].words[3], "/usr/bin/seq");
    assert_eq!(ast.commands[3].words[1], "a/b");
}

#[test]
fn shim_rewrite_preserves_quoted_glob_carriers() {
    // Phase 0 (host-semantic-layer-elimination): the host must not strip
    // rubash's \x11 quoted-glob carrier from token values — the executor
    // decodes it at the argv boundary, and stripping it here made
    // `echo a\*b` glob-expand. Host consumers decode via
    // rubash::decode_to_visible_text instead.
    let mut tokens = tokenize(r"grep a\*b file; echo c\?d");
    rewrite_winuxcmd_command_shims(&mut tokens, false);
    let ast = parse(&tokens);
    assert!(ast.commands[0].words[1].contains('\x11'));
    assert!(ast.commands[1].words[1].contains('\x11'));
    assert_eq!(decode_to_visible_text(&ast.commands[0].words[1]), "a*b");
    assert_eq!(decode_to_visible_text(&ast.commands[1].words[1]), "c?d");
}

#[test]
fn interactive_terminal_grep_colors_force_pipeline_final_stage() {
    if !cfg!(windows) {
        return;
    }

    let mut tokens = tokenize("ls -la | grep map");
    rewrite_winuxcmd_command_shims(&mut tokens, true);
    let ast = parse(&tokens);
    let pipeline = ast.commands[0].pipeline_command.as_ref().unwrap();

    assert_eq!(
        pipeline.stages[1].words,
        vec!["grep.exe", "--color=always", "map"]
    );
}

#[test]
fn interactive_terminal_grep_colors_preserve_explicit_color_choice() {
    if !cfg!(windows) {
        return;
    }

    let mut tokens = tokenize("ls -la | grep --color=never map");
    rewrite_winuxcmd_command_shims(&mut tokens, true);
    let ast = parse(&tokens);
    let pipeline = ast.commands[0].pipeline_command.as_ref().unwrap();

    assert_eq!(
        pipeline.stages[1].words,
        vec!["grep.exe", "--color=never", "map"]
    );
}

#[test]
fn interactive_terminal_grep_colors_force_grep_exe_pipeline_stage() {
    if !cfg!(windows) {
        return;
    }

    let mut tokens = tokenize("ls -la | grep.exe map");
    rewrite_winuxcmd_command_shims(&mut tokens, true);
    let ast = parse(&tokens);
    let pipeline = ast.commands[0].pipeline_command.as_ref().unwrap();

    assert_eq!(
        pipeline.stages[1].words,
        vec!["grep.exe", "--color=always", "map"]
    );
}

#[test]
fn interactive_terminal_grep_colors_skip_redirected_stdout() {
    if !cfg!(windows) {
        return;
    }

    let mut tokens = tokenize("ls -la | grep map > out.txt");
    rewrite_winuxcmd_command_shims(&mut tokens, true);
    let ast = parse(&tokens);
    let pipeline = ast.commands[0].pipeline_command.as_ref().unwrap();

    assert_eq!(pipeline.stages[1].words, vec!["grep.exe", "map"]);
}

#[test]
fn interactive_terminal_grep_colors_force_simple_terminal_grep() {
    if !cfg!(windows) {
        return;
    }

    let mut tokens = tokenize("grep map README.md");
    rewrite_winuxcmd_command_shims(&mut tokens, true);
    let ast = parse(&tokens);

    assert_eq!(
        ast.commands[0].words,
        vec!["grep.exe", "--color=always", "map", "README.md"]
    );
}

#[test]
fn script_grep_rewrite_forces_external_grep_without_color() {
    if !cfg!(windows) {
        return;
    }

    let mut tokens = tokenize("printf \"abc\\n\" | grep -E \"a.+c\"");
    rewrite_winuxcmd_command_shims(&mut tokens, false);
    let ast = parse(&tokens);
    let pipeline = ast.commands[0].pipeline_command.as_ref().unwrap();

    // The `+` stays behind rubash's \x11 data carrier until the executor
    // decodes it at the argv boundary; the host sees the transport form.
    assert_eq!(
        pipeline.stages[1].words,
        vec!["grep.exe", "-E", "a.\u{11}+c"]
    );
    assert_eq!(decode_to_visible_text(&pipeline.stages[1].words[2]), "a.+c");
}

#[test]
fn file_commands_are_not_rewritten_or_claimed_as_niubash_builtins() {
    if !cfg!(windows) {
        return;
    }

    let mut tokens = tokenize("rm -rf -- '-p'; cat file; cp src dst");
    rewrite_winuxcmd_command_shims(&mut tokens, false);
    let ast = parse(&tokens);

    assert_eq!(ast.commands[0].words, vec!["rm", "-rf", "--", "-p"]);
    assert!(niubash_builtin_words(&ast.commands[0]).is_none());
    assert!(niubash_builtin_words(&ast.commands[1]).is_none());
    assert!(niubash_builtin_words(&ast.commands[2]).is_none());
}

#[test]
fn source_and_file_commands_are_not_claimed_as_niubash_builtins() {
    let mut tokens = tokenize(
            "cat file; chmod +w file; cp src dst; kill -l; mkdir -p dir; mkfifo pipe; pwd; rm -rf dir; rmdir dir; self-update --check; source file; touch file",
        );
    rewrite_winuxcmd_command_shims(&mut tokens, false);
    let ast = parse(&tokens);

    let names: Vec<_> = ast
        .commands
        .iter()
        .map(|command| niubash_builtin_words(command).map(|(name, _)| name))
        .collect();
    assert_eq!(
        names,
        vec![None, None, None, None, None, None, None, None, None, None, None, None,]
    );
}

#[test]
fn self_update_repl_commands_are_not_shell_builtins() {
    let ast = parse(&tokenize("self-update --check; update-niubash --dry-run"));

    let names: Vec<_> = ast
        .commands
        .iter()
        .map(|command| niubash_builtin_words(command).map(|(name, _)| name))
        .collect();
    assert_eq!(names, vec![None, None]);
}

/// niubash#574: the probe-memo invalidation trigger sees `hash`/`wpm`
/// at any command position and ignores them elsewhere.
#[test]
fn probe_memo_invalidation_tracks_hash_and_wpm_words() {
    for line in [
        "hash -r",
        "hash",
        "hash -d ls",
        "hash -p /x y",
        "wpm install eza",
        "wpm.exe remove eza",
        "WPM update",
        "ls; hash -d foo | cat",
        "ls && wpm list",
        "PATH=/tmp wpm index update",
    ] {
        assert!(
            line_touches_command_resolution(&tokenize(line)),
            "expected {line:?} to invalidate the probe memo"
        );
    }
    for line in [
        "echo hash",
        "echo wpm install eza",
        "hashish -r",
        "pwpm install eza",
        "ls -la",
        "type hash",
    ] {
        assert!(
            !line_touches_command_resolution(&tokenize(line)),
            "expected {line:?} not to invalidate the probe memo"
        );
    }
}

#[test]
fn file_helpers_stay_on_path_resolution_surface() {
    if !cfg!(windows) {
        return;
    }

    let mut tokens = tokenize("cat file; chmod +x script; cp -R src dst; mkdir -p dir; mkfifo pipe; rm -rf dir; rmdir dir; touch -t 202001010000 file");
    rewrite_winuxcmd_command_shims(&mut tokens, false);
    let ast = parse(&tokens);

    assert_eq!(ast.commands[0].words[0], "cat");
    assert_eq!(ast.commands[1].words[0], "chmod");
    assert_eq!(ast.commands[2].words[0], "cp");
    assert_eq!(ast.commands[3].words[0], "mkdir");
    assert_eq!(ast.commands[4].words[0], "mkfifo");
    assert_eq!(ast.commands[5].words[0], "rm");
    assert_eq!(ast.commands[6].words[0], "rmdir");
    assert_eq!(ast.commands[7].words[0], "touch");
    for command in &ast.commands {
        assert!(niubash_builtin_words(command).is_none());
    }
}

#[test]
fn builtin_prefix_does_not_fabricate_file_builtins() {
    if !cfg!(windows) {
        return;
    }

    let mut tokens = tokenize("builtin rm -- '-p'");
    rewrite_winuxcmd_command_shims(&mut tokens, false);
    let ast = parse(&tokens);

    assert_eq!(ast.commands[0].words, vec!["builtin", "rm", "--", "-p"]);
    assert!(niubash_builtin_words(&ast.commands[0]).is_none());
}

#[test]
fn setopt_delegates_to_rubash_builtin_surface() {
    let ast = parse(&tokenize(
        "setopt hist_ignore_space; builtin setopt prompt_subst; command unsetopt prompt_subst",
    ));

    assert!(niubash_builtin_words(&ast.commands[0]).is_none());
    assert!(niubash_builtin_words(&ast.commands[1]).is_none());
    assert!(niubash_builtin_words(&ast.commands[2]).is_none());
}
#[test]
fn pwd_delegates_to_rubash_without_winuxcmd_path_dependency() {
    if !cfg!(windows) {
        return;
    }

    let mut tokens = tokenize("pwd; builtin pwd; command pwd");
    rewrite_winuxcmd_command_shims(&mut tokens, false);
    let ast = parse(&tokens);

    assert_eq!(ast.commands[0].words, vec!["pwd"]);
    assert_eq!(ast.commands[1].words, vec!["builtin", "pwd"]);
    assert_eq!(ast.commands[2].words, vec!["command", "pwd"]);
    assert!(niubash_builtin_words(&ast.commands[0]).is_none());
    assert!(niubash_builtin_words(&ast.commands[1]).is_none());
    assert!(niubash_builtin_words(&ast.commands[2]).is_none());
}

#[test]
fn redirected_pwd_uses_rubash_redirection_path() {
    if !cfg!(windows) {
        return;
    }

    let ast = parse(&tokenize("pwd > out.txt"));

    assert!(niubash_builtin_words(&ast.commands[0]).is_none());
}

#[test]
fn interactive_cd_syncs_process_cwd_and_normalizes_pwd() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let temp = unique_temp_dir("niubash-cwd-sync");
    let target = temp.join("target");
    std::fs::create_dir_all(&target).unwrap();

    let mut shell = test_shell(HookConfig::default());
    let target_shell_path = shell_display_path(&target);
    let code = shell
        .execute_interactive_line(&format!("cd {}", shell_quote(&target_shell_path)))
        .unwrap();
    assert_eq!(
        code,
        0,
        "cd failed, PWD={:?}, target={target_shell_path}",
        shell
            .session_mut()
            .variables()
            .resolved_value("PWD")
            .as_deref()
    );

    let completion_cwd = shell
        .completion_state
        .lock()
        .unwrap()
        .current_dir
        .canonicalize()
        .unwrap();
    assert_eq!(
        completion_cwd,
        target.canonicalize().unwrap(),
        "completion cwd did not sync, PWD={:?}",
        shell
            .session_mut()
            .variables()
            .resolved_value("PWD")
            .as_deref()
    );
    if cfg!(windows) {
        // rubash#556 (P0 #537): $PWD/`pwd` render the POSIX persona form
        // unconditionally — the native-style hatch is retired, and the
        // form must not depend on which route executed the cd.
        let pwd = shell
            .session_mut()
            .variables()
            .resolved_value("PWD")
            .unwrap_or_default();
        let expected_persona = format!(
            "/{}{}",
            (target_shell_path.as_bytes()[0] as char).to_ascii_lowercase(),
            &target_shell_path[2..]
        );
        assert_eq!(
            pwd, expected_persona,
            "PWD must render the POSIX persona form (rubash#556/#537), got {pwd:?}"
        );
    } else {
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("PWD")
                .as_deref(),
            Some(target_shell_path.as_str())
        );
    }

    let _ = std::fs::remove_dir_all(temp);
}

#[test]
fn execute_line_syncs_cd_before_following_windows_child_command() {
    if !cfg!(windows) {
        return;
    }

    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let temp = unique_temp_dir("niubash-cwd-sequence");
    let start = temp.join("start");
    let target = start.join("target");
    let bin = temp.join("bin");
    let log = temp.join("cwdprobe.txt");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    write_fake_cwd_probe(&bin, &host_display_path(&log));

    // RAII env guards: a panicking assert must not leak this
    // test's PATH/PATHEXT into the shared test process.
    let mut paths = vec![bin.clone()];
    if let Some(old_path) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&old_path));
    }
    let new_path = std::env::join_paths(paths).unwrap();
    let _path_guard = EnvVarGuard::set("PATH", std::path::Path::new(&new_path));
    let _pathext_guard = EnvVarGuard::set_value("PATHEXT", ".COM;.EXE;.BAT;.CMD");
    std::env::set_current_dir(&start).unwrap();

    let mut shell = test_shell(HookConfig::default());
    let code = shell.execute_line("cd target; cwdprobe").unwrap();

    assert_eq!(code, 0);
    let observed = std::fs::read_to_string(&log).unwrap();
    let observed = host_path_to_shell_path(observed.trim());
    let expected = shell_display_path(&target);
    // temp_dir() may spell the fixture root with its 8.3 alias
    // (RUNNER~1) while the child's %CD% reports the long form, so
    // compare the canonicalized directories (the completion-cwd
    // assert above does the same) instead of the spellings.
    let observed_dir = std::path::PathBuf::from(shell_path_to_host_path(&observed));
    assert_eq!(
        observed_dir.canonicalize().unwrap(),
        target.canonicalize().unwrap(),
        "native child cwd mismatch: observed={observed:?}, expected={expected:?}"
    );
    assert!(
        same_shell_dir(
            shell
                .session_mut()
                .variables()
                .resolved_value("PWD")
                .as_deref()
                .unwrap_or_default(),
            &expected
        ),
        "executor PWD mismatch: {:?}, expected={expected:?}",
        shell
            .session_mut()
            .variables()
            .resolved_value("PWD")
            .as_deref()
    );

    let _ = std::fs::remove_dir_all(temp);
}

#[test]
fn bash_prompt_command_updates_ps1_before_prompt_render() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let _columns_guard = EnvVarGuard::set_value("COLUMNS", "80");
    let mut shell = test_shell(HookConfig::default());
    shell.session_mut().variables().set(
        "PROMPT_COMMAND",
        "PS1=\"status:$? cols:${COLUMNS:-missing}> \"",
    );
    shell.session_mut().set_last_status(7);

    shell.run_precmd_hooks();

    match &shell.prompt {
        PromptBackend::Bash(prompt) => {
            assert_eq!(prompt.render_prompt_left(), "status:7 cols:80> ");
        }
        _ => panic!("expected Bash prompt backend"),
    }
    assert_eq!(shell.session().last_status(), 7);
}

#[test]
fn one_shot_shell_uses_a_terminal_free_prompt_backend() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let shell = Shell::new_one_shot().expect("one-shot shell should initialize");

    assert!(shell.one_shot);
    assert!(matches!(shell.prompt, PromptBackend::Template(_)));
}

#[test]
fn command_shell_keeps_normal_startup_without_editor_plugins() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let command = Shell::new_for_command().expect("command shell");
    assert!(!command.one_shot);
    assert!(command.completion_state.lock().unwrap().plugins.is_empty());
    drop(command);

    for constructor in [Shell::new, Shell::new_for_stdin_script] {
        let editor = constructor().expect("editor shell");
        assert!(!editor.completion_state.lock().unwrap().plugins.is_empty());
    }
}

#[test]
fn issue562_stdin_fast_shell_skips_repl_only_init() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut shell = Shell::new_for_stdin_script_fast().expect("stdin fast shell should initialize");

    // The #562 fast path carries the same REPL-free construction as a
    // one-shot shell: placeholder prompt backend, no completion scan.
    assert!(shell.one_shot);
    assert!(matches!(shell.prompt, PromptBackend::Template(_)));
    // …but the stdin naming contract is the stdin one, not the -c one:
    // no script name is pre-bound, so the caller binds argv[0] itself
    // (see run_stdin_script's __RUBASH_SCRIPT_NAME binding).
    assert!(shell
        .session_mut()
        .variables()
        .resolved_value("__RUBASH_SCRIPT_NAME")
        .is_none());
}

#[test]
fn issue562_stdin_full_shell_keeps_repl_capable_init() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut shell = Shell::new_for_stdin_script().expect("stdin shell should initialize");

    // The full stdin constructor stays promotable to the REPL (-i or a
    // terminal stdio set), so it must NOT take the fast path.
    assert!(!shell.one_shot);
    assert!(shell
        .session_mut()
        .variables()
        .resolved_value("__RUBASH_SCRIPT_NAME")
        .is_none());
}

#[test]
fn bash_ps1_prompt_escapes_render_from_executor_state() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    shell
        .session_mut()
        .variables()
        .set("PS1", "user:\\u host:\\h dir:\\w \\\\$ ");
    shell.session_mut().variables().set("PS2", "more> ");

    shell.run_precmd_hooks();

    match &shell.prompt {
        PromptBackend::Bash(prompt) => {
            let left = prompt.render_prompt_left();
            assert!(left.contains("user:"), "{left}");
            assert!(left.contains("host:"), "{left}");
            assert!(left.contains("dir:"), "{left}");
            assert!(!left.contains("\\u"), "{left}");
            assert_eq!(prompt.render_prompt_multiline_indicator(), "more> ");
        }
        _ => panic!("expected Bash prompt backend"),
    }
}

#[test]
fn enter_interactive_discards_foreign_inherited_ps1() {
    // unixwin/niubash#117 (reopened): the Git Bash session PS1 exported
    // into child processes must not be adopted by an interactive shell.
    // enter_interactive runs before the startup rc, so discarding there
    // leaves a PS1 set by the user's own rc fully in charge.
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let history_dir = tempfile::tempdir().unwrap();
    let mut shell = test_shell(HookConfig::default());
    shell.history_path = history_dir.path().join("first-history");
    shell
        .session_mut()
        .variables()
        .set("PS1", r"\[\033]0;x\007\]`__git_ps1` $ ");

    shell.enter_interactive();

    // The foreign value is gone from the environment, so no prompt path
    // (REPL sync or engine interactive stdin) can expand `__git_ps1`.
    // Entry then seeds the GNU compiled-in default (niubash#672),
    // read back through the same variables face the seed wrote.
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("PS1")
            .as_deref(),
        Some(GNU_DEFAULT_PS1)
    );
    // The shell's own theme backend is untouched by the discard.
    assert!(matches!(shell.prompt, PromptBackend::Template(_)));

    // A PS1 without Git Bash session machinery is user content and must
    // survive into prompt adoption exactly as before.
    let mut plain = test_shell(HookConfig::default());
    plain.history_path = history_dir.path().join("plain-history");
    plain.session_mut().variables().set("PS1", r"\u@\h:\w\$ ");
    plain.enter_interactive();
    assert_eq!(
        plain
            .session_mut()
            .variables()
            .resolved_value("PS1")
            .as_deref(),
        Some(r"\u@\h:\w\$ ")
    );
    plain.sync_bash_prompt_from_env();
    assert!(matches!(plain.prompt, PromptBackend::Bash(_)));
}

/// niubash#672: with no PS1 anywhere, interactive entry seeds the
/// GNU compiled-in default as a plain variable — visible to probes
/// (`${PS1:+...}`, `declare -p PS1`) — while the product floor
/// keeps rendering: the seed is not a §14.5 prompt claim. A user
/// write afterwards claims the slot through the ordinary path.
#[test]
fn enter_interactive_seeds_gnu_default_ps1_without_claiming_the_floor() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let history_dir = tempfile::tempdir().unwrap();
    let mut shell = test_shell(HookConfig::default());
    shell.history_path = history_dir.path().join("history");
    shell.session_mut().variables().unset("PS1");

    shell.enter_interactive();

    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("PS1")
            .as_deref(),
        Some(GNU_DEFAULT_PS1)
    );
    assert!(!shell.prompt_slot_claimed());
    shell.run_precmd_hooks();
    assert!(
        matches!(shell.prompt, PromptBackend::Template(_)),
        "the floor keeps rendering under the seeded default"
    );

    shell.session_mut().variables().set("PS1", "mine> ");
    assert!(shell.prompt_slot_claimed());
    shell.run_precmd_hooks();
    assert!(matches!(shell.prompt, PromptBackend::Bash(_)));
}

/// The left prompt the REPL's next editor read renders (one
/// `prompt_for_display` pass).
fn issue1125_display_left(shell: &mut Shell) -> String {
    ruline::Prompt::render_prompt_left(&shell.prompt_for_display()).into_owned()
}

/// niubash#1125: only a PS1 that still carries the seeded skeleton
/// once, as a real escape run, splits into floor-decoration halves.
#[test]
fn issue1125_split_seeded_ps1_accepts_one_intact_skeleton() {
    assert_eq!(split_seeded_ps1(GNU_DEFAULT_PS1), Some(("", "")));
    assert_eq!(split_seeded_ps1(r"(src9) \s-\v\$ "), Some(("(src9) ", "")));
    // VS Code's wrapper, with the literal ESC/BEL bytes its
    // `$(__vsc_prompt_start)` substitution leaves in the value.
    assert_eq!(
        split_seeded_ps1("\\[\x1b]633;A\x07\\]\\s-\\v\\$ \\[\x1b]633;B\x07\\]"),
        Some(("\\[\x1b]633;A\x07\\]", "\\[\x1b]633;B\x07\\]"))
    );
    // An odd backslash run before the match: `\\` then literal `s-...`.
    assert_eq!(split_seeded_ps1(r"x\\s-\v\$ "), None);
    // An even run is a literal backslash, then the real skeleton.
    assert_eq!(split_seeded_ps1(r"x\\\s-\v\$ "), Some((r"x\\", "")));
    // Two copies compose; they do not wrap.
    assert_eq!(split_seeded_ps1(r"\s-\v\$ \s-\v\$ "), None);
    // No skeleton: an ordinary claim, whatever its prefix looks like.
    assert_eq!(split_seeded_ps1(r"(env) \u@\h:\w\$ "), None);
    assert_eq!(split_seeded_ps1(""), None);
}

/// niubash#1125: an additive wrapper around the seeded default — a
/// Python venv `activate`, then VS Code shell integration's OSC 633
/// marks around that — keeps the slot unclaimed, and the floor renders
/// inside the wrapper on both surfaces: the editor's per-pass display
/// prompt and `self.prompt`, which the no-editing reader prints
/// directly. Restoring the bare seed (`deactivate`) drops the
/// decoration; a wrapper-shaped PS1 without the skeleton still claims.
#[test]
fn issue1125_venv_and_vscode_wrappers_decorate_floor_prompt() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let history_dir = tempfile::tempdir().unwrap();
    let mut shell = test_shell(HookConfig::default());
    shell.history_path = history_dir.path().join("history");
    shell.session_mut().variables().unset("PS1");

    shell.enter_interactive();
    assert!(!shell.prompt_slot_claimed());
    shell.run_precmd_hooks();
    let bare = issue1125_display_left(&mut shell);

    // 1. Python venv activation wraps the seeded PS1.
    shell
        .execute_interactive_line(r#"PS1="(src9) ${PS1:-}""#)
        .unwrap();
    assert!(
        !shell.prompt_slot_claimed(),
        "a venv prefix around the seeded default must keep the floor"
    );
    shell.run_precmd_hooks();
    assert!(matches!(shell.prompt, PromptBackend::Template(_)));
    let rendered = issue1125_display_left(&mut shell);
    assert_eq!(rendered, format!("(src9) {bare}"));
    let direct = ruline::Prompt::render_prompt_left(&shell.prompt).into_owned();
    assert_eq!(direct, rendered, "the no-editing reader's surface");

    // 2. VS Code shell integration wraps the prefixed PS1 in OSC 633 A/B.
    shell
        .execute_interactive_line(r#"PS1='\[\e]633;A\a\]'"$PS1"'\[\e]633;B\a\]'"#)
        .unwrap();
    assert!(
        !shell.prompt_slot_claimed(),
        "OSC 633 marks around the venv-wrapped default must keep the floor"
    );
    shell.run_precmd_hooks();
    let rendered = issue1125_display_left(&mut shell);
    assert_eq!(
        rendered,
        format!("\x1b]633;A\x07(src9) {bare}\x1b]633;B\x07"),
        "the marks wrap the floor, readline ignore markers stripped"
    );

    // 3. `deactivate` restores the bare seed: the decoration is gone.
    shell.session_mut().variables().set("PS1", GNU_DEFAULT_PS1);
    assert!(!shell.prompt_slot_claimed());
    shell.run_precmd_hooks();
    assert_eq!(issue1125_display_left(&mut shell), bare);
    let direct = ruline::Prompt::render_prompt_left(&shell.prompt).into_owned();
    assert_eq!(direct, bare);

    // 4. A prefix on a PS1 that dropped the skeleton is a claim.
    shell.session_mut().variables().set("PS1", "(src9) mine> ");
    assert!(shell.prompt_slot_claimed());
    shell.run_precmd_hooks();
    assert!(matches!(shell.prompt, PromptBackend::Bash(_)));
    assert_eq!(issue1125_display_left(&mut shell), "(src9) mine> ");
}

/// niubash#1125: the wrapper text is expanded once per prompt pass,
/// as GNU decodes the whole PS1 once per prompt — a wrapper's
/// `$((...))`/`$(...)` side effects must not run again when the REPL
/// takes the pass's display prompt.
#[test]
fn issue1125_floor_decoration_expands_once_per_prompt_pass() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let history_dir = tempfile::tempdir().unwrap();
    let mut shell = test_shell(HookConfig::default());
    shell.history_path = history_dir.path().join("history");
    shell.session_mut().variables().unset("PS1");
    shell.enter_interactive();

    shell
        .execute_interactive_line(r#"n=0; PS1='[$((n+=1))] '"$PS1""#)
        .unwrap();
    assert!(!shell.prompt_slot_claimed());
    for pass in 1..=2 {
        shell.run_precmd_hooks();
        let rendered = issue1125_display_left(&mut shell);
        assert!(
            rendered.starts_with(&format!("[{pass}] ")),
            "pass {pass}: {rendered:?}"
        );
        assert_eq!(
            shell.session().variable_value("n"),
            Some(pass.to_string()),
            "pass {pass}: the wrapper must expand exactly once"
        );
    }
}

/// niubash#1125 on the Windows factory face: `prompt_for_display`
/// rebuilds the gitbash floor every pass, and the rebuild must carry
/// the decoration the pass's pre-prompt sync expanded.
#[cfg(windows)]
#[test]
fn issue1125_gitbash_rebuild_carries_the_floor_decoration() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Outside any worktree: the factory face renders without a branch
    // segment and starts no background segment refresh. The guard is
    // declared after the directory so the cwd is restored before the
    // directory is removed.
    let work = tempfile::tempdir().unwrap();
    let _cwd_guard = CwdGuard::capture();
    std::env::set_current_dir(work.path()).unwrap();
    let mut shell = test_shell(HookConfig::default());
    shell.history_path = work.path().join("history");
    let factory = PromptBackend::Bash(BashPrompt::new(String::new(), String::new()));
    shell.floor_prompt = factory.clone();
    shell.prompt = factory;
    shell.gitbash_prompt_active = true;
    shell.session_mut().variables().unset("PS1");
    shell.enter_interactive();
    shell.run_precmd_hooks();
    let bare = issue1125_display_left(&mut shell);
    assert!(
        bare.ends_with("$ ") && !bare.starts_with("(src9)"),
        "the undecorated factory face renders: {bare:?}"
    );

    shell
        .execute_interactive_line(r#"PS1="(src9) ${PS1:-}""#)
        .unwrap();
    shell.run_precmd_hooks();
    let display = shell.prompt_for_display();
    assert!(matches!(display, PromptBackend::Bash(_)));
    let rendered = ruline::Prompt::render_prompt_left(&display).into_owned();
    assert!(
        rendered.starts_with("(src9) ") && rendered.ends_with("$ "),
        "the rebuilt factory face renders inside the wrapper: {rendered:?}"
    );

    shell.session_mut().variables().set("PS1", GNU_DEFAULT_PS1);
    shell.run_precmd_hooks();
    let rendered = issue1125_display_left(&mut shell);
    assert!(!rendered.starts_with("(src9)"), "{rendered:?}");
}

/// Defaults-as-floor (design §14.5): a PS1 written *after* interactive
/// entry — the provenance an enabled framework has when its guarded
/// loader block runs inside the startup rc — is never eligible for the
/// #117 foreign-inheritance discard, even when its text happens to
/// carry Git Bash session markers. The discard is provenance-gated
/// (inherited env only, once, before any rc); framework recognition
/// must never grow another content-detector.
#[test]
fn framework_ps1_set_after_interactive_entry_is_never_discarded() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let history_dir = tempfile::tempdir().unwrap();
    let mut shell = test_shell(HookConfig::default());
    shell.history_path = history_dir.path().join("history");
    shell.enter_interactive();
    // Simulate a framework theme block sourced from the rc. The value
    // deliberately reuses #117's marker shapes to prove ordering, not
    // content, is the guard.
    shell
        .session_mut()
        .variables()
        .set("PS1", r"\u@\h $MSYSTEM \w `__git_ps1` $ ");
    shell.run_precmd_hooks();
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("PS1")
            .as_deref(),
        Some(r"\u@\h $MSYSTEM \w `__git_ps1` $ "),
        "a framework-set PS1 must keep full effect"
    );
    assert!(
        matches!(shell.prompt, PromptBackend::Bash(_)),
        "the claim renders through the bash-compatible channel"
    );
}

/// Defaults-as-floor (§14.5): releasing the claim (unset/empty PS1 —
/// `niu plugin disable`, theme off, plain `unset PS1`) restores the
/// product floor instead of freezing the last claimed face.
#[test]
fn prompt_claim_release_restores_the_floor() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    shell.session_mut().variables().set("PS1", "claimed-face> ");
    shell.run_precmd_hooks();
    match &shell.prompt {
        PromptBackend::Bash(prompt) => {
            assert_eq!(prompt.render_prompt_left(), "claimed-face> ");
        }
        _ => panic!("expected the claim to render"),
    }

    shell.session_mut().variables().unset("PS1");
    shell.run_precmd_hooks();
    match &shell.prompt {
        PromptBackend::Template(floor) => {
            let left = ruline::Prompt::render_prompt_left(floor).into_owned();
            assert!(!left.contains("claimed-face"), "{left}");
        }
        _ => panic!("expected the product floor after release"),
    }

    // Re-claim after release still wins (claim/release/claim cycle).
    shell.session_mut().variables().set("PS1", "reclaimed> ");
    shell.run_precmd_hooks();
    match &shell.prompt {
        PromptBackend::Bash(prompt) => {
            assert_eq!(prompt.render_prompt_left(), "reclaimed> ");
        }
        _ => panic!("expected re-claim to render"),
    }
}

/// Defaults-as-floor (§14.5): PROMPT_COMMAND is a hook, not a claim.
/// Hook-only frameworks (oh-my-bash's `history` plugin registers
/// `history -a` without any theme) must not displace the product floor
/// with a placeholder PS1; the hook still runs every prompt.
#[test]
fn hook_only_prompt_command_keeps_the_floor() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    shell
        .session_mut()
        .variables()
        .set("PROMPT_COMMAND", "NIU_HOOK_RAN=1");

    shell.run_precmd_hooks();

    assert!(
        matches!(shell.prompt, PromptBackend::Template(_)),
        "a hook without PS1 must not claim the prompt slot"
    );
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("NIU_HOOK_RAN")
            .as_deref(),
        Some("1"),
        "the hook still ran before the prompt"
    );
}

// ---- niubash#592 (S2): per-pass Vcs computation gates ----
//
// The acceptance probe of the S2 design (its §6): integer spawn
// counts only, read off the `read_status` call counter — the
// prompt's single git spawn point, one call per spawn. Every probe
// eprintln!s its integers so the numbers land in the test log
// verbatim. The fixtures drive real git; under the cluster's Wine
// shim (a `git.exe` answering --version with a marker and serving
// `status` from a state file) the same tests run with the state
// file standing in for repository state.

/// Run `git` in `dir` (fixture plumbing, mirroring git_prompt's
/// test helper); `false` means git is unusable here and the
/// fixture must abort quietly.
#[cfg(windows)]
fn git_ok(dir: &std::path::Path, args: &[&str]) -> bool {
    std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// A one-commit repository whose branch is `branch`.
#[cfg(windows)]
fn repo_on_branch(dir: &std::path::Path, branch: &str) -> bool {
    let init = format!("--initial-branch={branch}");
    git_ok(dir, &["init", "--quiet", &init, "."])
        && git_ok(dir, &["commit", "--quiet", "--allow-empty", "-m", "init"])
}

/// True when PATH's git is the niubash#592 Wine shim: it answers
/// --version with a marker and serves `status` from the state file
/// named by `NIU592_GIT_STATE`.
#[cfg(windows)]
fn shim_git_in_use() -> bool {
    std::process::Command::new("git")
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).contains("niu592-shim"))
        .unwrap_or(false)
}

/// Point the Wine shim's canned `status` at `branch` (clean tree).
/// A no-op outside shim runs (real git needs no state file).
#[cfg(windows)]
fn write_shim_state(branch: &str) {
    if let Ok(state) = std::env::var("NIU592_GIT_STATE") {
        let _ = std::fs::write(
            state,
            format!(
                "# branch.oid 1111111111111111111111111111111111111111\n\
                     # branch.head {branch}\n"
            ),
        );
    }
}

#[cfg(windows)]
fn segments_shell_with_vcs() -> Shell {
    let mut shell = test_shell(HookConfig::default());
    shell.prompt = PromptBackend::Segments(SegmentPromptAdapter::new(SegmentPrompt::new(
        SegmentPromptConfig {
            left_elements: vec![SegmentId::Vcs],
            right_elements: Vec::new(),
            separator: " ".to_string(),
            prompt_symbol: "$".to_string(),
            preset: None,
        },
    )));
    shell
}

#[cfg(windows)]
fn render_left_of(prompt: &PromptBackend) -> String {
    ruline::Prompt::render_prompt_left(prompt).into_owned()
}

/// rubash#2859 host adoption chain: a Shell whose prompt draws
/// the BackgroundJobs segment renders the count the Session
/// reports, through the production per-pass path
/// (`execute_interactive_line` mutates the job table,
/// `prompt_for_display` stamps the pass's clone from
/// `Session::background_job_count()`, the prompt renders the
/// stamp). A background job shows; killed + waited (reaped) it
/// disappears; a stopped job counts (the state the foreground
/// ^Z stop lands in — the flip itself is engine behavior, pinned
/// by the r70 slice-4 PTY pins); a disowned job leaves.
#[test]
fn issue2859_background_jobs_segment_follows_session_jobs() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut shell = test_shell(HookConfig::default());
    shell.prompt = PromptBackend::Segments(SegmentPromptAdapter::new(SegmentPrompt::new(
        SegmentPromptConfig {
            left_elements: vec![SegmentId::BackgroundJobs, SegmentId::PromptChar],
            right_elements: Vec::new(),
            separator: " ".to_string(),
            prompt_symbol: "$".to_string(),
            preset: None,
        },
    )));
    let render = |shell: &mut Shell| {
        ruline::Prompt::render_prompt_left(&shell.prompt_for_display()).into_owned()
    };
    // No jobs: no segment.
    assert!(
        !render(&mut shell).contains("1&"),
        "no jobs → no BackgroundJobs segment"
    );
    // A real background job shows on the next pass.
    shell
        .execute_interactive_line("sleep 30 &")
        .expect("bg line");
    assert!(
        render(&mut shell).contains("1&"),
        "one running background job → segment shows 1&"
    );
    // Kill + wait (the reap): the segment leaves with the job.
    shell
        .execute_interactive_line("kill %1 2>/dev/null; wait 2>/dev/null")
        .expect("cleanup line");
    assert!(
        !render(&mut shell).contains("1&"),
        "killed + reaped job → no segment"
    );
    // A stopped background job counts (Q-B (a): Stopped is in
    // the counted set, the same set a ^Z-stopped foreground job
    // lands in once the stop flips it to background).
    shell
        .execute_interactive_line("sleep 5 &")
        .expect("bg line");
    shell
        .execute_interactive_line("kill -STOP %1")
        .expect("stop line");
    // The intervening builtin is the observation event that
    // applies the deferred Stopped mark (rubash#1494).
    shell.execute_interactive_line(":").expect("observe line");
    assert!(
        render(&mut shell).contains("1&"),
        "stopped background job → segment shows 1&"
    );
    // Resume + disown: the job leaves the table and the segment.
    // (The disowned `sleep 5` is running again and exits on its
    // own within seconds; nothing is left stopped or tracked.)
    shell
        .execute_interactive_line("kill -CONT %1")
        .expect("cont line");
    shell
        .execute_interactive_line("disown")
        .expect("disown line");
    assert!(
        !render(&mut shell).contains("1&"),
        "disowned job → no segment"
    );
}

/// niubash#842: on every platform (this pin is deliberately NOT
/// windows-gated — the bug was a windows-only body), a worktree-only
/// edit is invisible to the fingerprint, and ONE interactive line
/// must land the command-cycle mark that refreshes the segment.
/// Before the un-gating, the Unix half of this sequence served
/// "main" forever: no mark, no refresh, no dirty star.
#[test]
fn issue842_interactive_line_invalidates_git_prompt_segment() {
    fn git(dir: &std::path::Path, args: &[&str]) -> bool {
        std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("tracked.txt"), b"v1").unwrap();
    if !git(
        tmp.path(),
        &["init", "--quiet", "--initial-branch=main", "."],
    ) || !git(tmp.path(), &["add", "tracked.txt"])
        || !git(tmp.path(), &["commit", "--quiet", "-m", "add"])
    {
        return; // git unusable on this machine: abort quietly
    }
    std::env::set_current_dir(tmp.path()).unwrap();
    let key = crate::git_prompt_cache::worktree_key_for(tmp.path()).unwrap();
    // Settle the cold entry: one spawn, clean segment.
    let _ = crate::git_prompt_cache::branch_segment(tmp.path());
    assert!(crate::git_prompt_cache::wait_for_segment_cache_idle(
        std::time::Duration::from_secs(30)
    ));
    assert_eq!(
        crate::git_prompt_cache::branch_segment(tmp.path()).as_deref(),
        Some("main")
    );
    assert_eq!(crate::git_prompt_cache::read_status_call_count(&key), 1);
    // A worktree-only edit moves neither HEAD nor the index: the
    // fingerprint cannot see it, and without a cycle mark nothing
    // refreshes.
    std::fs::write(tmp.path().join("tracked.txt"), b"v2").unwrap();
    assert_eq!(
        crate::git_prompt_cache::branch_segment(tmp.path()).as_deref(),
        Some("main")
    );
    assert_eq!(crate::git_prompt_cache::read_status_call_count(&key), 1);
    // One interactive line lands the mark on this platform too:
    // exactly one background refresh, and the star appears.
    let mut shell = test_shell(HookConfig::default());
    shell.execute_interactive_line("true").unwrap();
    let _ = crate::git_prompt_cache::branch_segment(tmp.path());
    assert!(crate::git_prompt_cache::wait_for_segment_cache_idle(
        std::time::Duration::from_secs(30)
    ));
    assert_eq!(
        crate::git_prompt_cache::read_status_call_count(&key),
        2,
        "the command cycle costs exactly one refresh after the un-gating"
    );
    assert_eq!(
        crate::git_prompt_cache::branch_segment(tmp.path()).as_deref(),
        Some("main*")
    );
}

/// niubash#947: the segments backend is reachable from the shipped
/// product surface. A `~/.niubashrc` that exports the NIU_PROMPT_*
/// knobs selects the segment floor through the real startup path
/// (`Shell::new` → `run_startup_rc` → env sync), and the segment it
/// configures renders its producer (BackgroundJobs ← the Session's
/// `background_job_count`, rubash#2859) on the production
/// `prompt_for_display` pass.
#[test]
fn issue947_rc_export_selects_the_segments_floor_prompt() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut names = vec!["PS1"];
    names.extend_from_slice(crate::config::PROMPT_SELECTION_ENVS);
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&names);
    for name in &names {
        std::env::remove_var(name);
    }
    let temp = unique_temp_dir("niubash-issue947-rc");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        home.join(NIU_RC_FILE),
        "export NIU_PROMPT_STYLE=segments\n\
             export NIU_PROMPT_SEGMENT_PRESET=lean\n\
             export NIU_PROMPT_LEFT_ELEMENTS='backgroundjobs promptchar'\n",
    )
    .unwrap();

    let mut shell = Shell::new().unwrap();
    assert!(
        !matches!(shell.prompt, PromptBackend::Segments(_)),
        "no selection before the rc runs"
    );
    shell.home_dir = home;
    shell.run_startup_rc();
    assert!(
        matches!(shell.prompt, PromptBackend::Segments(_)),
        "the rc's NIU_PROMPT_STYLE=segments must select the segment prompt"
    );
    assert!(matches!(shell.floor_prompt, PromptBackend::Segments(_)));
    assert!(!shell.gitbash_prompt_active);

    let render = |shell: &mut Shell| {
        ruline::Prompt::render_prompt_left(&shell.prompt_for_display()).into_owned()
    };
    assert!(!render(&mut shell).contains("1&"), "no jobs → no segment");
    shell
        .execute_interactive_line("sleep 30 &")
        .expect("bg line");
    assert!(
        render(&mut shell).contains("1&"),
        "the configured BackgroundJobs segment renders in the selected backend"
    );
    shell
        .execute_interactive_line("kill %1 2>/dev/null; wait 2>/dev/null")
        .expect("cleanup line");
    let _ = std::fs::remove_dir_all(temp);
}

/// niubash#947: an interactive export switches the floor from the
/// next prompt; a PS1 claim still owns the slot (design §14.5) and
/// releasing it restores the newly selected floor; `unset` returns
/// to the factory floor.
#[test]
fn issue947_interactive_selection_respects_ps1_claims_and_unset() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut names = vec!["PS1"];
    names.extend_from_slice(crate::config::PROMPT_SELECTION_ENVS);
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&names);
    for name in &names {
        std::env::remove_var(name);
    }
    let mut shell = test_shell(HookConfig::default());
    shell.execute_interactive_line("unset PS1").unwrap();

    shell
        .execute_interactive_line("export NIU_PROMPT_STYLE=segments")
        .unwrap();
    assert!(matches!(shell.prompt, PromptBackend::Segments(_)));
    assert_eq!(std::env::var("NIU_PROMPT_STYLE").as_deref(), Ok("segments"));

    // A claim displaces the floor; a style change under the claim
    // only rebuilds the floor.
    shell.execute_interactive_line("PS1='claimed> '").unwrap();
    shell.sync_bash_prompt_from_env();
    assert!(matches!(shell.prompt, PromptBackend::Bash(_)));
    shell
        .execute_interactive_line("NIU_PROMPT_STYLE=template")
        .unwrap();
    assert!(matches!(shell.prompt, PromptBackend::Bash(_)));
    assert!(matches!(shell.floor_prompt, PromptBackend::Template(_)));
    shell
        .execute_interactive_line("NIU_PROMPT_STYLE=segments")
        .unwrap();
    assert!(matches!(shell.floor_prompt, PromptBackend::Segments(_)));
    shell.execute_interactive_line("unset PS1").unwrap();
    shell.sync_bash_prompt_from_env();
    assert!(
        matches!(shell.prompt, PromptBackend::Segments(_)),
        "releasing the claim restores the selected floor"
    );

    // Unset: the factory floor returns (gitbash on Windows, the
    // template elsewhere) and the process env is reconciled.
    shell
        .execute_interactive_line("unset NIU_PROMPT_STYLE")
        .unwrap();
    assert!(std::env::var_os("NIU_PROMPT_STYLE").is_none());
    assert!(!matches!(shell.prompt, PromptBackend::Segments(_)));
    assert_eq!(shell.gitbash_prompt_active, cfg!(windows));
}

/// niubash#947: one-shot shells never consult the prompt selection
/// (no prompt, no diagnostics in a `niu -c` run).
#[test]
fn issue947_one_shot_shell_ignores_prompt_selection() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["NIU_PROMPT_STYLE"]);
    std::env::set_var("NIU_PROMPT_STYLE", "segments");
    let mut shell = Shell::new_one_shot().expect("one-shot shell");
    assert!(matches!(shell.prompt, PromptBackend::Template(_)));
    shell.sync_niu_environment_from_engine();
    assert!(matches!(shell.prompt, PromptBackend::Template(_)));
}

/// niubash#846: an interactive `export` lands in the session env
/// only — the per-line re-sync must mirror it into the process
/// env channels the prompt readers consult, in the SAME session:
/// a sync-list knob (`NIU_COMPLETION_STYLE`) and an open-family
/// Custom segment value (`NIU_SEGMENT_*`). Unsetting the segment
/// value in the session must also un-feed the segment.
#[test]
fn issue846_interactive_export_resyncs_prompt_channels() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env_restore =
        crate::test_support::ProcessEnvRestore::new(&["NIU_COMPLETION_STYLE", "NIU_SEGMENT_T846"]);
    std::env::remove_var("NIU_COMPLETION_STYLE");
    std::env::remove_var("NIU_SEGMENT_T846");
    let mut shell = test_shell(HookConfig::default());
    shell
        .execute_interactive_line("export NIU_COMPLETION_STYLE=gnu NIU_SEGMENT_T846=segval")
        .unwrap();
    assert_eq!(
        std::env::var("NIU_COMPLETION_STYLE").as_deref(),
        Ok("gnu"),
        "the sync-list knob must reach the process env after one interactive line"
    );
    assert_eq!(
        std::env::var("NIU_SEGMENT_T846").as_deref(),
        Ok("segval"),
        "the NIU_SEGMENT_* family must be mirrored after one interactive line"
    );
    shell
        .execute_interactive_line("unset NIU_SEGMENT_T846")
        .unwrap();
    assert!(
        std::env::var("NIU_SEGMENT_T846").is_err(),
        "a session unset must un-feed the Custom segment (reconciled mirror)"
    );
}

/// niubash#846: the prompt's duration channels have a real
/// producer — after a line executes, the precmd pass publishes
/// the host-measured duration under both historical spellings,
/// next to the already-produced last-exit-code channel.
#[test]
fn issue846_precmd_publishes_measured_command_duration() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&[
        "NIU_CMD_EXEC_TIME_MS",
        "NIU_LAST_COMMAND_DURATION",
        "NIU_LAST_EXIT_CODE",
    ]);
    std::env::remove_var("NIU_CMD_EXEC_TIME_MS");
    std::env::remove_var("NIU_LAST_COMMAND_DURATION");
    let mut shell = test_shell(HookConfig::default());
    assert_eq!(shell.last_command_duration_ms, None, "nothing executed yet");
    shell.execute_interactive_line("false").unwrap();
    assert!(
        shell.last_command_duration_ms.is_some(),
        "executing a line records its measured duration"
    );
    shell.run_precmd_hooks();
    let segment_ms: u64 = std::env::var("NIU_CMD_EXEC_TIME_MS")
        .expect("the segment channel must be published by the precmd pass")
        .parse()
        .expect("the published duration is a plain millisecond count");
    let template_ms: u64 = std::env::var("NIU_LAST_COMMAND_DURATION")
        .expect("the template channel must be published by the precmd pass")
        .parse()
        .expect("the published duration is a plain millisecond count");
    assert_eq!(
        segment_ms, template_ms,
        "both spellings carry the one measurement"
    );
    assert_eq!(
        std::env::var("NIU_LAST_EXIT_CODE").as_deref(),
        Ok("1"),
        "the exit-code channel keeps publishing the real last status"
    );
}

/// Probe cells 1+2 (§6) and the §5 rows they cover (first frame,
/// ordinary pass, repaint storm, completion/resize repaints — all
/// repaints of the handed-out prompt), under the niubash#685
/// revision of the S2 contract: a pass never computes and never
/// waits — the first pass launches ONE background refresh and
/// renders without the segment, repaints re-read the stamp, and
/// later passes are cache hits that add zero spawns while the
/// fingerprint is unchanged and no command cycle intervenes.
#[cfg(windows)]
#[test]
fn issue592_probe_repaint_storm_and_pass_budget() {
    let tmp = tempfile::tempdir().unwrap();
    if !repo_on_branch(tmp.path(), "main") {
        return;
    }
    write_shim_state("main");
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    std::env::set_current_dir(tmp.path()).unwrap();
    let mut shell = segments_shell_with_vcs();
    // Keyed by the worktree as resolved from the process cwd —
    // the same derivation `prompt_for_display` feeds the cache.
    let key = crate::git_prompt::worktree_key_for(&std::env::current_dir().unwrap()).unwrap();

    // Cell 1 / first frame: the cold pass renders without the
    // segment (it does not wait for git), a repaint storm re-reads
    // the stamp, and exactly one background spawn lands the value.
    let prompt = shell.prompt_for_display();
    assert!(
        !render_left_of(&prompt).contains("main"),
        "the cold pass must not wait for the segment"
    );
    for _ in 0..10 {
        let _ = render_left_of(&prompt);
        let _ = ruline::Prompt::render_prompt_right(&prompt);
    }
    assert!(crate::git_prompt_cache::wait_for_segment_cache_idle(
        std::time::Duration::from_secs(30)
    ));
    let after_storm = crate::git_prompt_cache::read_status_call_count(&key);
    eprintln!("issue592 probe cell1 (#685): after_10_repaints_spawns={after_storm}");
    assert_eq!(after_storm, 1, "one background spawn; repaints never spawn");

    // Cell 2: K further passes, each with its own repaint storm,
    // are cache hits — the total stays at one spawn.
    for k in 2..=4usize {
        let p = shell.prompt_for_display();
        for _ in 0..5 {
            let _ = render_left_of(&p);
        }
        assert!(render_left_of(&p).contains("main"));
        let total = crate::git_prompt_cache::read_status_call_count(&key);
        eprintln!("issue592 probe cell2 (#685): passes={k} total_spawns={total}");
        assert_eq!(total, 1, "pass {k} must be a cache hit");
    }
}

/// Probe cell 5 (§6, the §3.4 ordering invariant), as revised by
/// niubash#685: the S2 shape reflected a hook's repository change
/// in the SAME pass by computing synchronously after the hooks —
/// that computation is exactly the per-pass wait #685 removes.
/// The revised invariant: hooks still run before the pass, the
/// pass detects the change (the fingerprint under real git, the
/// command-cycle mark for the hook itself under any git) and
/// launches ONE background refresh while rendering the cached
/// value, and the hook's branch is visible from the NEXT pass.
#[cfg(windows)]
#[test]
fn issue592_probe_hook_change_visible_next_pass() {
    let tmp = tempfile::tempdir().unwrap();
    if !repo_on_branch(tmp.path(), "main") {
        return;
    }
    write_shim_state("main");
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    std::env::set_current_dir(tmp.path()).unwrap();
    let mut shell = segments_shell_with_vcs();
    shell.sync_executor_pwd_from_process_cwd();
    let key = crate::git_prompt::worktree_key_for(&std::env::current_dir().unwrap()).unwrap();

    // Settle the cache on the pre-hook value.
    let _ = shell.prompt_for_display();
    assert!(crate::git_prompt_cache::wait_for_segment_cache_idle(
        std::time::Duration::from_secs(30)
    ));
    let before = shell.prompt_for_display();
    assert!(render_left_of(&before).contains("main"));
    assert_eq!(crate::git_prompt_cache::read_status_call_count(&key), 1);

    // REPL order: hooks first, prompt second. Under the Wine shim
    // the "repository change" is the canned status flipping to the
    // new branch (rewritten by the hook itself, via a builtin so
    // the hook needs no external command); with real git the hook
    // switches branch for real.
    let hook = if shim_git_in_use() {
        let state = std::env::var("NIU592_GIT_STATE").unwrap();
        format!(
            "printf '# branch.oid 1111111111111111111111111111111111111111\\n\
                 # branch.head hooked\\n' > \"{state}\""
        )
    } else {
        "git checkout --quiet -b hooked".to_string()
    };
    shell.session_mut().variables().set("PROMPT_COMMAND", &hook);
    shell.run_precmd_hooks();

    // The pass after the hook renders the cached (pre-hook) value
    // — it never waits — and exactly one background spawn lands
    // the hook's branch for the next pass.
    let prompt = shell.prompt_for_display();
    let left = render_left_of(&prompt);
    assert!(crate::git_prompt_cache::wait_for_segment_cache_idle(
        std::time::Duration::from_secs(30)
    ));
    let spawns = crate::git_prompt_cache::read_status_call_count(&key);
    eprintln!("issue592 probe cell5 (#685): total_spawns={spawns} pass_after_hook={left:?}");
    assert_eq!(
        spawns, 2,
        "the hook cycle costs exactly one background spawn"
    );
    assert!(
        left.contains("main") && !left.contains("hooked"),
        "the pass after the hook serves the cached value: {left:?}"
    );
    let next = shell.prompt_for_display();
    assert!(
        render_left_of(&next).contains("hooked"),
        "the hook's branch is visible from the next pass"
    );
    assert_eq!(crate::git_prompt_cache::read_status_call_count(&key), 2);
}

/// §5 rows "empty Enter" / "prompt Ctrl+C": both return to the
/// loop top and take a fresh prompt with no command cycle in
/// between (repl.rs: the empty-line `continue`, the CtrlC branch's
/// `continue` — neither reaches `execute_interactive_line`), so
/// consecutive passes with nothing between them are their exact
/// shape. Under niubash#685 they are all cache hits: the first
/// pass's one background spawn is the only one. (The S2-era
/// expectation — each such pass computes once — is superseded; a
/// command that DID run, even one interrupted mid-flight, goes
/// through the command-cycle mark instead and costs one
/// background refresh, pinned in git_prompt's own tests.)
#[cfg(windows)]
#[test]
fn issue592_consecutive_passes_hit_the_cache() {
    let tmp = tempfile::tempdir().unwrap();
    if !repo_on_branch(tmp.path(), "main") {
        return;
    }
    write_shim_state("main");
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    std::env::set_current_dir(tmp.path()).unwrap();
    let mut shell = segments_shell_with_vcs();
    let key = crate::git_prompt::worktree_key_for(&std::env::current_dir().unwrap()).unwrap();
    for m in 1..=3usize {
        let p = shell.prompt_for_display();
        let _ = render_left_of(&p);
        assert!(crate::git_prompt_cache::wait_for_segment_cache_idle(
            std::time::Duration::from_secs(30)
        ));
        let total = crate::git_prompt_cache::read_status_call_count(&key);
        eprintln!("issue592 probe empty-enter shape (#685): passes={m} total_spawns={total}");
        assert_eq!(total, 1, "pass {m} must be served by the one landing");
    }
    let p = shell.prompt_for_display();
    assert!(render_left_of(&p).contains("main"));
}

/// Probe cell 3 (§6) / §5 "outside a repository" row: no pass and
/// no repaint ever spawns, and the segment stays empty. (Under
/// #685 the count is keyed by resolved worktree; outside a
/// repository there is none — `find_worktree` short-circuits
/// before the cache or the spawn point can be reached, which the
/// `None` key pins structurally.)
#[cfg(windows)]
#[test]
fn issue592_outside_repository_never_spawns() {
    let tmp = tempfile::tempdir().unwrap();
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    std::env::set_current_dir(tmp.path()).unwrap();
    let mut shell = segments_shell_with_vcs();
    assert!(crate::git_prompt_cache::worktree_key_for(tmp.path()).is_none());
    for _ in 0..3 {
        let p = shell.prompt_for_display();
        for _ in 0..4 {
            let _ = render_left_of(&p);
        }
        assert_eq!(render_left_of(&p), "");
    }
    let total = crate::git_prompt::read_status_call_count(tmp.path());
    eprintln!("issue592 probe cell3: outside_repo_total_spawns={total}");
    assert_eq!(total, 0, "outside a repository nothing may spawn");
}

/// Probe cell 4 (§6) and the §5 "cd" row, under niubash#685: the
/// root and a subdirectory of one repository share the root's
/// cache entry (the key is the resolved worktree), so the
/// subdirectory pass is a hit at no extra spawn; moving to
/// another repository is cold there — the first pass renders
/// without the segment, one background spawn lands it, and the
/// next pass shows it.
#[cfg(windows)]
#[test]
fn issue592_subdir_matches_root_and_cd_recomputes_next_pass() {
    let repo_a = tempfile::tempdir().unwrap();
    if !repo_on_branch(repo_a.path(), "main") {
        return;
    }
    let repo_b = tempfile::tempdir().unwrap();
    if !repo_on_branch(repo_b.path(), "other") {
        return;
    }
    let sub = repo_a.path().join("sub");
    std::fs::create_dir(&sub).unwrap();
    write_shim_state("main");
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = segments_shell_with_vcs();

    std::env::set_current_dir(repo_a.path()).unwrap();
    let key_a = crate::git_prompt::worktree_key_for(&std::env::current_dir().unwrap()).unwrap();
    let _ = shell.prompt_for_display();
    assert!(crate::git_prompt_cache::wait_for_segment_cache_idle(
        std::time::Duration::from_secs(30)
    ));
    let at_root = render_left_of(&shell.prompt_for_display());
    let after_root = crate::git_prompt::read_status_call_count(&key_a);
    std::env::set_current_dir(&sub).unwrap();
    let at_sub = render_left_of(&shell.prompt_for_display());
    let after_sub = crate::git_prompt::read_status_call_count(&key_a);
    eprintln!(
        "issue592 probe cell4 (#685): root_spawns={after_root} subdir_spawns={after_sub} \
             identical={}",
        at_root == at_sub
    );
    assert_eq!(after_root, 1);
    assert_eq!(after_sub, 1, "the subdirectory pass is a cache hit");
    assert_eq!(at_root, at_sub, "same repository, same segment");
    assert!(at_root.contains("main"));

    write_shim_state("other");
    std::env::set_current_dir(repo_b.path()).unwrap();
    let key_b = crate::git_prompt::worktree_key_for(&std::env::current_dir().unwrap()).unwrap();
    let cold_b = render_left_of(&shell.prompt_for_display());
    assert!(
        !cold_b.contains("other"),
        "the first pass in a new repository does not wait: {cold_b:?}"
    );
    assert!(crate::git_prompt_cache::wait_for_segment_cache_idle(
        std::time::Duration::from_secs(30)
    ));
    let at_b = render_left_of(&shell.prompt_for_display());
    let total_b = crate::git_prompt::read_status_call_count(&key_b);
    eprintln!("issue592 probe cd row (#685): repo_b_spawns={total_b} segment_b={at_b:?}");
    assert_eq!(total_b, 1, "the cd costs exactly one background spawn");
    assert!(at_b.contains("other"), "{at_b:?}");
    assert_eq!(crate::git_prompt::read_status_call_count(&key_a), 1);
}

/// niubash#352: the factory floor face no longer reads the git
/// segment while the shell is constructed. A full-constructor shell
/// that never renders a prompt — `niu script.sh`, the `bash script`
/// face git hooks reach, the stdin route — spawns no `git status`
/// (in a console-less session that probe also took a console of its
/// own), and the REPL's interactive entry still warms the cache
/// exactly once, so the first prompt shows the branch.
#[cfg(windows)]
#[test]
fn issue352_constructor_spawns_no_git_probe_until_interactive_entry() {
    let tmp = tempfile::tempdir().unwrap();
    if !repo_on_branch(tmp.path(), "main") {
        return;
    }
    write_shim_state("main");
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut names = vec!["PS1"];
    names.extend_from_slice(crate::config::PROMPT_SELECTION_ENVS);
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&names);
    for name in &names {
        std::env::remove_var(name);
    }
    let _cwd_guard = CwdGuard::capture();
    std::env::set_current_dir(tmp.path()).unwrap();
    let key = crate::git_prompt::worktree_key_for(&std::env::current_dir().unwrap()).unwrap();

    let mut shell = Shell::new().unwrap();
    assert!(shell.gitbash_prompt_active, "the factory floor face");
    assert!(crate::git_prompt_cache::wait_for_segment_cache_idle(
        std::time::Duration::from_secs(30)
    ));
    assert_eq!(
        crate::git_prompt_cache::read_status_call_count(&key),
        0,
        "constructing the shell must not probe git"
    );

    shell.enter_interactive();
    assert!(crate::git_prompt_cache::wait_for_segment_cache_idle(
        std::time::Duration::from_secs(30)
    ));
    assert_eq!(
        crate::git_prompt_cache::read_status_call_count(&key),
        1,
        "interactive entry warms the cache exactly once"
    );
    let first = render_left_of(&shell.prompt_for_display());
    assert!(
        first.contains("main"),
        "the first prompt finds the warmed segment: {first:?}"
    );
    assert_eq!(crate::git_prompt_cache::read_status_call_count(&key), 1);
}

/// starship's claim shape (src/init/starship.bash): PROMPT_COMMAND names
/// a precmd function that assigns PS1 itself. Because the hook runs
/// before the backend sync, the PS1 claim is visible in the same render
/// cycle — the floor steps aside on the very first starship prompt.
#[test]
fn starship_style_precmd_hook_claims_via_ps1_same_cycle() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    shell
        .execute_line("starship_precmd() { PS1='starship-face> '; }")
        .unwrap();
    shell
        .execute_line("PROMPT_COMMAND=starship_precmd")
        .unwrap();

    shell.run_precmd_hooks();

    match &shell.prompt {
        PromptBackend::Bash(prompt) => {
            assert_eq!(prompt.render_prompt_left(), "starship-face> ");
        }
        _ => panic!("expected starship's PS1 claim to render"),
    }
}

#[test]
fn bash_ps0_runs_before_interactive_command() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    // GNU subst.c:9050 parameter_brace_substring returns NULL before
    // verify_substring_values evaluates the offset when the parameter
    // is unset, so the offset's arithmetic assignment never runs for
    // an unset STARSHIP_START_TIME (rubash#3024 carries the same
    // short-circuit: an unset variable's offsets are never expanded).
    // The parameter must be set — even to a sentinel — for the offset
    // to be evaluated at all; without this preset the PS0 expansion
    // leaves the variable unset and the assertion below reads None.
    shell
        .session_mut()
        .variables()
        .set("STARSHIP_START_TIME", "0");
    shell.session_mut().variables().set(
        "PS0",
        "${STARSHIP_START_TIME:$((STARSHIP_START_TIME=12345,0)):0}",
    );

    assert_eq!(shell.execute_interactive_line(":").unwrap(), 0);

    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("STARSHIP_START_TIME")
            .as_deref(),
        Some("12345")
    );
}

/// unixwin/niubash#190: PS0's decoded output must go to the stderr
/// channel (GNU eval.c:176 writes stderr), with stdout left untouched —
/// `cmd 2>/dev/null` drops the PS0 bytes while `cmd > file` stays clean.
#[test]
fn bash_ps0_expansion_targets_stderr_and_stdout_stays_clean() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    shell.session_mut().variables().set("PS0", "PS0-EXPANDED ");

    // Arm the capture, run one interactive line, then disarm — on panic
    // too, so the thread-local never leaks into a later test.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        CHANNEL_CAPTURE.with(|slot| *slot.borrow_mut() = Some(Vec::new()));
        shell.execute_interactive_line(":").unwrap();
    }));
    let captured = CHANNEL_CAPTURE.with(|slot| slot.borrow_mut().take());
    if let Err(payload) = result {
        std::panic::resume_unwind(payload);
    }
    let captured = captured.expect("capture disarmed");

    assert!(
        captured
            .iter()
            .all(|(channel, _)| *channel == ShellChannel::Stderr),
        "PS0 expansion must never write the stdout channel: {captured:?}"
    );
    assert_eq!(
        captured,
        vec![(ShellChannel::Stderr, b"PS0-EXPANDED ".to_vec())],
        "decoded PS0 bytes land on stderr exactly once"
    );
}

#[test]
fn restricted_startup_finishes_before_greeting_and_precmd_hooks() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let temp = unique_temp_dir("niubash-restricted-hooks");
    std::fs::create_dir_all(&temp).unwrap();
    std::fs::write(temp.join(NIU_RC_FILE), "cd .\nSTARTUP_CD=$?\n").unwrap();
    let mut shell = test_shell(HookConfig {
        greeting: std::rc::Rc::from(vec!["cd .; GREETING_CD=$?".into()]),
        precmd: std::rc::Rc::from(vec!["cd .; PRECMD_CD=$?".into()]),
        ..HookConfig::default()
    });
    shell.home_dir = temp.clone();
    let invocation = rubash::invocation::ShellInvocation::parse(&["-r".into()]).unwrap();
    shell.apply_invocation_before_startup(&invocation).unwrap();
    shell.run_startup_rc();
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("STARTUP_CD")
            .as_deref(),
        Some("0")
    );
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("GREETING_CD")
            .as_deref(),
        Some("1")
    );
    shell.run_precmd_hooks();
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("PRECMD_CD")
            .as_deref(),
        Some("1")
    );
    // niubash#863 GAP-12: finish_startup now runs the Session
    // face, which retains the invocation (no host take
    // anymore); the observable is that restrictions are live
    // after the startup chain, and a second finish is a no-op
    // (the face is idempotent).
    assert_eq!(
        shell.session_mut().options().get("restricted"),
        Some(true),
        "restrictions are live after the startup chain"
    );
    shell.finish_startup();
    assert_eq!(
        shell.session_mut().options().get("restricted"),
        Some(true),
        "a second finish is a no-op (GAP-12 idempotence)"
    );
    std::fs::remove_dir_all(temp).unwrap();
}

/// niubash#863 GAP-12: the apply face writes the LIVE shape —
/// `applied_invocation_shape()` is the applied invocation,
/// while the declared `invocation_shape()` is still the
/// construction-time declaration (a test shell declares
/// nothing). The host classification follows the applied
/// login half, and the carrier projection is written.
#[test]
fn issue863_gap12_apply_live_read_pairing() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();

    let mut shell = test_shell(HookConfig::default());
    // Declared shape before any apply: the construction-time
    // declaration (nothing declared).
    let declared = shell.session_mut().invocation_shape();
    assert!(!declared.interactive);
    assert!(!declared.login);

    let invocation =
        rubash::invocation::ShellInvocation::parse(&["-i".into(), "-l".into()]).unwrap();
    shell.apply_invocation_before_startup(&invocation).unwrap();

    // Live shape is the applied invocation, not the declaration.
    let live = shell.session_mut().applied_invocation_shape();
    assert!(live.interactive, "applied shape is interactive");
    assert!(live.login, "applied shape is login");
    // Declared shape is untouched by the apply.
    let declared_after = shell.session_mut().invocation_shape();
    assert_eq!(
        declared_after, declared,
        "apply does not rewrite the declaration"
    );
    // Host classification follows the applied login half.
    assert!(shell.login_shell_active());
    // Carrier projection written by the apply.
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("__RUBASH_LOGIN_SHELL")
            .as_deref(),
        Some("1")
    );
}

/// niubash#863 GAP-12: the restore arm rides
/// `Session::remove_env` — a marked login carrier is removed
/// (env entry + typed login flag both clear) and a recorded
/// value is restored through the set arm.
#[test]
fn issue863_gap12_restore_arm_removes_carrier() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();

    let mut shell = test_shell(HookConfig::default());
    shell.session_mut().mark_login_shell();
    assert!(
        shell.session_mut().applied_invocation_shape().login,
        "mark arms the typed login flag"
    );
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("__RUBASH_LOGIN_SHELL")
            .as_deref(),
        Some("1")
    );

    restore_executor_env(shell.session_mut(), "__RUBASH_LOGIN_SHELL", None);
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("__RUBASH_LOGIN_SHELL")
            .as_deref(),
        None,
        "restore arm removes the carrier"
    );
    assert!(
        !shell.session_mut().applied_invocation_shape().login,
        "restore arm clears the typed login flag"
    );

    restore_executor_env(
        shell.session_mut(),
        "__RUBASH_LOGIN_SHELL",
        Some("1".to_string()),
    );
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("__RUBASH_LOGIN_SHELL")
            .as_deref(),
        Some("1"),
        "restore arm reinstates a recorded value"
    );
}

/// niubash#863 GAP-12: the construction scrub rides
/// `Session::remove_env` — a parent session's exported shape
/// carriers never survive construction: the env entries are
/// gone and the typed flags stay clear. Process env is
/// restored on every path (panic included).
#[test]
fn issue863_gap12_construction_scrub_removes_inherited_carriers() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();

    let old_login = std::env::var("__RUBASH_LOGIN_SHELL").ok();
    let old_interactive = std::env::var("__RUBASH_INTERACTIVE").ok();
    std::env::set_var("__RUBASH_LOGIN_SHELL", "1");
    std::env::set_var("__RUBASH_INTERACTIVE", "1");
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut shell = Shell::new().unwrap();
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("__RUBASH_LOGIN_SHELL")
                .as_deref(),
            None,
            "inherited login carrier is scrubbed at construction"
        );
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("__RUBASH_INTERACTIVE")
                .as_deref(),
            None,
            "inherited interactive carrier is scrubbed at construction"
        );
        let live = shell.session_mut().applied_invocation_shape();
        assert!(!live.login, "scrubbed session is not login");
        assert!(!live.interactive, "scrubbed session is not interactive");
    }));
    match old_login {
        Some(value) => std::env::set_var("__RUBASH_LOGIN_SHELL", value),
        None => std::env::remove_var("__RUBASH_LOGIN_SHELL"),
    }
    match old_interactive {
        Some(value) => std::env::set_var("__RUBASH_INTERACTIVE", value),
        None => std::env::remove_var("__RUBASH_INTERACTIVE"),
    }
    if let Err(payload) = result {
        std::panic::resume_unwind(payload);
    }
}

/// niubash#863 GAP-13: `Shell::register_macro_binding` rides
/// `Session::register_binding` — the macro lands in the same
/// registry the `bind` builtin writes, so a `bind_view` taken
/// afterwards shows the entry (keymap resolved, kind
/// round-trips) and the generation moved by exactly one.
/// Re-registering the same sequence replaces in place and bumps
/// the generation again; an empty keyseq is refused with no
/// generation move.
#[test]
fn issue863_gap13_register_macro_binding_reads_back_through_bind_view() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();

    let mut shell = test_shell(HookConfig::default());
    let before = shell.session().bind_view().generation;
    assert!(shell.register_macro_binding("\\C-t", "PLUGIN-TEXT", "emacs-standard"));
    let view = shell.session().bind_view();
    assert_eq!(
        view.generation,
        before + 1,
        "one registration bumps the generation once"
    );
    let entry = view
        .entries
        .iter()
        .find(|e| e.keyseq == "\\C-t")
        .expect("registered macro reads back through bind_view");
    assert_eq!(entry.keymap, "emacs-standard");
    assert_eq!(
        entry.kind,
        BindKindView::Macro {
            text: "PLUGIN-TEXT".to_string()
        },
        "macro kind round-trips through the face"
    );

    // Re-register: replace in place, generation +1 again.
    assert!(shell.register_macro_binding("\\C-t", "PLUGIN-TEXT-2", "emacs-standard"));
    let view = shell.session().bind_view();
    assert_eq!(view.generation, before + 2);
    let found: Vec<_> = view
        .entries
        .iter()
        .filter(|e| e.keyseq == "\\C-t")
        .collect();
    assert_eq!(
        found.len(),
        1,
        "re-register replaces in place, no duplicate"
    );
    assert_eq!(
        found[0].kind,
        BindKindView::Macro {
            text: "PLUGIN-TEXT-2".to_string()
        }
    );

    // Empty keyseq refused, generation untouched.
    assert!(!shell.register_macro_binding("", "NOPE", "emacs-standard"));
    assert_eq!(shell.session().bind_view().generation, before + 2);
}

/// niubash#863 GAP-13: `Session::initialize_readline` reads the
/// inputrc once — a second call after the file changed is a
/// no-op (re-reading is the separate `bind -f` route). Pinned
/// through the host's `load_engine_bindings` call site, which is
/// the production caller: the first load installs the file's
/// macro, the second load (after an edit) leaves the registry
/// exactly as it was.
#[test]
fn issue863_gap13_initialize_readline_second_call_is_noop() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();

    let temp = tempfile::tempdir().unwrap();
    let inputrc = temp.path().join("inputrc");
    std::fs::write(&inputrc, "\"\\C-t\": \"INPUTRC-V1\"\n").unwrap();
    let _inputrc_guard = EnvVarGuard::set("INPUTRC", &inputrc);

    let mut shell = test_shell(HookConfig::default());
    shell.load_engine_bindings();
    let view = shell.session().bind_view();
    assert_eq!(
        view.entries
            .iter()
            .find(|e| e.keyseq == "\\C-t")
            .map(|e| &e.kind),
        Some(&BindKindView::Macro {
            text: "INPUTRC-V1".to_string()
        }),
        "first load installs the inputrc macro"
    );
    let generation = view.generation;
    // Rewrite the file, then load again: the second initialize
    // is a no-op, the registry must not move.
    std::fs::write(&inputrc, "\"\\C-t\": \"INPUTRC-V2\"\n").unwrap();
    shell.load_engine_bindings();
    let view = shell.session().bind_view();
    assert_eq!(
        view.generation, generation,
        "second load must not re-read the file"
    );
    assert_eq!(
        view.entries
            .iter()
            .find(|e| e.keyseq == "\\C-t")
            .map(|e| &e.kind),
        Some(&BindKindView::Macro {
            text: "INPUTRC-V1".to_string()
        }),
        "the first file's macro survives the second load"
    );
}

/// niubash#863 GAP-13: `Session::is_known_keymap` is the plain
/// membership test the `[keymap]` parser consults — all eight GNU
/// names pass, and lookalikes (case, affixes, the normalized
/// `vi-movement`, empty) fail. No alias folding happens here:
/// folding belongs to the register path inside the engine.
#[test]
fn issue863_gap13_is_known_keymap_true_and_false_sets() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let shell = test_shell(HookConfig::default());
    for name in [
        "emacs",
        "emacs-standard",
        "emacs-meta",
        "emacs-ctlx",
        "vi",
        "vi-move",
        "vi-command",
        "vi-insert",
    ] {
        assert!(
            shell.session().is_known_keymap(name),
            "{name} is a known keymap"
        );
    }
    for name in [
        "",
        "VI",
        "Vi-Insert",
        "emacs-standard ",
        " emacs",
        "bogus",
        "vi-movement",
    ] {
        assert!(
            !shell.session().is_known_keymap(name),
            "{name} must not be a known keymap"
        );
    }
}

/// niubash#422: on the login posix face (`sh -l -i`), an `exit` in the
/// `$ENV` file ends the startup BEFORE the login tail — greeting hooks
/// (and the completion sync) must not run after the file already ended
/// the invocation. GNU 5.3.0 oracle (WSL `sh -l -i`, $ENV = "echo
/// ENV-RAN; exit 7"): the marker prints, the shell exits 7, the first
/// prompt never renders (the no-exit control does render it). The same
/// early return the profile and rc exit paths take.
#[test]
fn login_posix_env_exit_skips_the_greeting_startup_tail() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let env_file = temp.path().join("env422.src");
    std::fs::write(&env_file, "export ENV_RAN=$((2+3))\nexit 7\n").unwrap();
    let mut shell = test_shell(HookConfig {
        greeting: std::rc::Rc::from(vec!["export GREETING_RAN=$((6*7))".into()]),
        ..HookConfig::default()
    });
    shell.home_dir = temp.path().to_path_buf();
    // The `sh -l -i` shape: posix mode (invoked as sh) plus the
    // host login classification, REPL dispatch (the greeting tail
    // only runs with repl). rubash#2129: the classification is
    // host state (`own_login_shell`), not the env carrier this
    // test used to plant.
    shell
        .session_mut()
        .variables()
        .set("__RUBASH_POSIX_MODE", "1");
    shell.own_login_shell = true;
    shell
        .session_mut()
        .variables()
        .set("ENV", &env_file.to_string_lossy());
    let exit = shell.run_startup_files(true);
    assert_eq!(
        exit,
        Some(7),
        "the ENV file's exit status is the startup status"
    );
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("ENV_RAN")
            .as_deref(),
        Some("5"),
        "the ENV file itself ran"
    );
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("GREETING_RAN")
            .as_deref(),
        None,
        "no greeting hook may run after the ENV exit jump"
    );
    assert_ne!(
        shell
            .session_mut()
            .variables()
            .resolved_value("NIU_REPL_STARTUP")
            .as_deref(),
        Some("1"),
        "the REPL startup marker must not leak past the jump"
    );
}

/// Control for the jump above: the same face WITHOUT the ENV exit still
/// runs the greeting tail (the guard is the exit jump, not the face).
#[test]
fn login_posix_env_without_exit_still_runs_the_greeting_tail() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let env_file = temp.path().join("env422ctl.src");
    std::fs::write(&env_file, "export ENV_RAN=$((2+3))\n").unwrap();
    let mut shell = test_shell(HookConfig {
        greeting: std::rc::Rc::from(vec!["export GREETING_RAN=$((6*7))".into()]),
        ..HookConfig::default()
    });
    shell.home_dir = temp.path().to_path_buf();
    shell
        .session_mut()
        .variables()
        .set("__RUBASH_POSIX_MODE", "1");
    // rubash#2129: host login classification, not the env carrier.
    shell.own_login_shell = true;
    shell
        .session_mut()
        .variables()
        .set("ENV", &env_file.to_string_lossy());
    let exit = shell.run_startup_files(true);
    assert_eq!(exit, None);
    assert_eq!(
        shell
            .session_mut()
            .variables()
            .resolved_value("GREETING_RAN")
            .as_deref(),
        Some("42")
    );
}

#[test]
fn interactive_list_and_alias_exits_record_session_jump() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    shell.enter_interactive();

    // `;`-bearing submissions take the engine's grouped reader route:
    // the grouped driver reports the top-level unwind (niubash R1).
    assert_eq!(shell.execute_interactive_line("true; exit 3").unwrap(), 3);
    assert_eq!(shell.take_session_exit_jump(), Some(3));

    // An alias expanding to `exit` reaches the same reader route.
    shell.execute_interactive_line("alias bye=exit").unwrap();
    assert_eq!(shell.take_session_exit_jump(), None);
    assert_eq!(shell.execute_interactive_line("bye 3").unwrap(), 3);
    assert_eq!(shell.take_session_exit_jump(), Some(3));

    // A plain successful line leaves no jump behind.
    assert_eq!(shell.execute_interactive_line("echo alive").unwrap(), 0);
    assert_eq!(shell.take_session_exit_jump(), None);
}

#[test]
fn interactive_function_exit_jumps_but_subshell_and_echo_do_not() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    shell.enter_interactive();

    // Two-line form: the definition carries no jump, the bare call runs
    // through execute_ast and the body's `exit` unwinds to the top.
    shell.execute_interactive_line("f(){ exit 4; }").unwrap();
    assert_eq!(shell.take_session_exit_jump(), None);
    assert_eq!(shell.execute_interactive_line("f").unwrap(), 4);
    assert_eq!(shell.take_session_exit_jump(), Some(4));

    // GNU's subshell boundary contains the jump (verified bash:
    // `(exit 3)` leaves the interactive session running).
    assert_eq!(shell.execute_interactive_line("(exit 5)").unwrap(), 5);
    assert_eq!(shell.take_session_exit_jump(), None);

    // `echo exit` is just a command whose argument happens to be the
    // word `exit`.
    assert_eq!(shell.execute_interactive_line("echo exit").unwrap(), 0);
    assert_eq!(shell.take_session_exit_jump(), None);
}

#[test]
fn interactive_diagnosed_and_parse_error_shapes_keep_the_session() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    shell.enter_interactive();

    // bash 5.3: `exit abc` reports `numeric argument required` and the
    // command fails with 2 while the shell continues (rubash pins the
    // 5.3 probe D semantics) — no unwind, no session end.
    assert_eq!(shell.execute_interactive_line("exit abc").unwrap(), 2);
    assert_eq!(shell.take_session_exit_jump(), None);

    // GNU CHECK_HELPOPT: `exit --help` prints the help and reports the
    // usage status from the builtin itself, without jumping.
    let code = shell.execute_interactive_line("exit --help").unwrap();
    assert_eq!(code, 2);
    assert_eq!(shell.take_session_exit_jump(), None);

    // An interactive syntax error discards its group only and the
    // session keeps running (eval.c:202-205) — the parse-abort
    // ExitCode(2) must not read as an exit jump.
    let code = shell.execute_interactive_line("echo )bad").unwrap();
    assert_eq!(code, 2);
    assert_eq!(shell.take_session_exit_jump(), None);
}

/// niubash#863 (slice 2): the reader batch's stop semantics, pinned
/// per outcome class. Since GAP-1 (rubash#2795) the mapping under
/// test is the classification-based one: `execute_interactive_reader_batch`
/// consumes the grouped driver's published classification and stops
/// iff `stop.is_some()` (see the migration note on that fn). These
/// pins lock the values that mapping produces per outcome class,
/// and they fail if the submissions below stop taking the grouped
/// route or the route's classification drifts. The parse-error
/// pins double as the route proof: the host's plain parse route
/// drops the stray `)` and would run the line with status 0
/// instead of discarding the group at status 2.
#[test]
fn issue863_reader_batch_parse_error_discards_group_and_keeps_session() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    shell.enter_interactive();

    // Errexit off: a syntax error in a `;` batch discards the
    // failing group and ends the submission at 2; the session
    // keeps running (the driver's parse-abort arm: the
    // classification's stop stays None).
    let code = shell
        .execute_interactive_line("echo ok; echo )bad")
        .unwrap();
    assert_eq!(code, 2);
    assert_eq!(shell.take_session_exit_jump(), None);
    assert_eq!(shell.execute_interactive_line("echo alive").unwrap(), 0);
    assert_eq!(shell.take_session_exit_jump(), None);
}

#[test]
fn issue863_reader_batch_errexit_break_ends_the_session() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    shell.enter_interactive();

    // Control: the same batch with errexit off runs to completion.
    assert_eq!(
        shell.execute_interactive_line("false; echo ran").unwrap(),
        0
    );
    assert_eq!(shell.take_session_exit_jump(), None);

    assert_eq!(shell.execute_interactive_line("set -e").unwrap(), 0);
    assert_eq!(shell.take_session_exit_jump(), None);
    // The failing first command now breaks the batch (ERREXIT):
    // the grouped driver's classification adjudicates the stop
    // as ErrexitBreak and the REPL must end the session with the
    // failing status instead of prompting again.
    assert_eq!(
        shell
            .execute_interactive_line("false; echo unreachable")
            .unwrap(),
        1
    );
    assert_eq!(shell.take_session_exit_jump(), Some(1));
}

#[test]
fn issue863_reader_batch_exit_under_errexit_keeps_jump_and_status() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    shell.enter_interactive();

    assert_eq!(shell.execute_interactive_line("set -e").unwrap(), 0);
    assert_eq!(shell.take_session_exit_jump(), None);
    // A real `exit` with a nonzero status under armed errexit
    // classifies as ExitJump — the jump outranks the errexit
    // verdict in the driver's decomposition (GAP-1) — and the
    // session ends, with the exit's own status (rubash#2535: the
    // jump payload, not the crossed traps' restored `$?`).
    assert_eq!(shell.execute_interactive_line("true; exit 3").unwrap(), 3);
    assert_eq!(shell.take_session_exit_jump(), Some(3));
}

#[test]
fn issue863_reader_batch_inverted_last_command_is_errexit_exempt() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    shell.enter_interactive();

    assert_eq!(shell.execute_interactive_line("set -e").unwrap(), 0);
    assert_eq!(shell.take_session_exit_jump(), None);
    // GNU execute_cmd.c:652-656: `! CMD` gains CMD_IGNORE_RETURN
    // under errexit — the batch ends with the inverted status 1
    // and the session lives. The exemption is applied inside the
    // engine's shared errexit verdict (the classification carries
    // `last_inverted` as a reported fact); a host-side
    // reconstruction of the stop bool from status + errexit alone
    // would end the session here — which is why the host consumes
    // the classification instead.
    let code = shell.execute_interactive_line("echo ok; ! true").unwrap();
    assert_eq!(code, 1);
    assert_eq!(shell.take_session_exit_jump(), None);
}

#[test]
fn issue863_reader_batch_parse_error_under_errexit_ends_the_session() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    shell.enter_interactive();

    assert_eq!(shell.execute_interactive_line("set -e").unwrap(), 0);
    assert_eq!(shell.take_session_exit_jump(), None);
    // The parse error's own arm is a discard, but its status
    // trips the errexit break, which propagates (the grouped
    // driver's documented split, verified against GNU's
    // PROMPT_COMMAND behavior): the session ends at 2.
    let code = shell
        .execute_interactive_line("echo ok; echo )bad")
        .unwrap();
    assert_eq!(code, 2);
    assert_eq!(shell.take_session_exit_jump(), Some(2));
}

#[test]
fn interactive_submission_drops_a_stale_session_jump() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    shell.enter_interactive();

    // A non-REPL script run (startup re-source shape, niubash#180) may
    // record a jump; the next interactive submission must not inherit it.
    assert_eq!(shell.execute_script("exit 9").unwrap(), 9);
    assert_eq!(shell.session_exit_jump, Some(9));
    assert_eq!(shell.execute_interactive_line("echo hi").unwrap(), 0);
    assert_eq!(shell.take_session_exit_jump(), None);
}

/// niubash#698 setup: make `sleep` resolvable for the pins below.
/// The engine's sleep fast path is an emulated external
/// (rubash#1545): it stands in for the PATH binary and inherits
/// its resolvability, so in an environment with no `sleep`
/// command the name is a 127, exactly as GNU's PATH search
/// adjudicates it — and nothing blocks for the delivery to
/// interrupt. The installed product always resolves it (the
/// winuxcmd command links are niubash's PATH floor), so the pins
/// install the same condition hermetically: a `sleep.exe`
/// placeholder in a temp dir prepended to the session PATH.
/// When the fast path answers, the placeholder is never spawned;
/// the in-process emulation is the product's answer for a
/// resolvable `sleep`. Returns the dir to keep it alive.
#[cfg(windows)]
fn issue698_make_sleep_resolvable(shell: &mut Shell) -> PathBuf {
    let dir = unique_temp_dir("niu-issue698-sleep-link");
    std::fs::create_dir_all(&dir).expect("create sleep link dir");
    std::fs::write(dir.join("sleep.exe"), b"placeholder").expect("write sleep placeholder");
    let old_path = shell
        .session_mut()
        .variables()
        .resolved_value("PATH")
        .unwrap_or_default();
    shell
        .session_mut()
        .variables()
        .set("PATH", &format!("{};{}", dir.display(), old_path));
    dir
}

/// niubash#698: an untrapped Ctrl+C delivered while a foreground
/// command runs in an interactive session ends the command with
/// $?=130 and returns to the prompt (GNU jobs.c:3064 wait_for:
/// the interrupt settles the foreground job, the session lives).
/// The defect was the whole shell exiting rc=130: the mid-wait
/// mailbox drain classified the delivery as an exit jump because
/// the DISCARD classification (rubash#1662, completed for the
/// mid-wait drain by rubash#2145) never reached this boundary.
/// The delivery here is the genuine Windows face both real
/// senders use — the console handler and the ForegroundWatch
/// both end at `script_driver::inject_console_ctrl_c`, the
/// engine mailbox note this test injects from a side thread.
/// Windows-only: the note is the Windows transport; on unix the
/// kernel delivers SIGINT and the engine's guards route it.
#[cfg(windows)]
#[test]
fn issue698_untrapped_ctrl_c_during_foreground_command_keeps_the_session() {
    use std::time::{Duration, Instant};
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    shell.enter_interactive();
    let _sleep_link = issue698_make_sleep_resolvable(&mut shell);

    let injector = std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(300));
        rubash::api::ConsoleSignalHandle::new().console_interrupt();
    });
    let started = Instant::now();
    let code = shell.execute_interactive_line("sleep 10").unwrap();
    injector.join().unwrap();
    assert_eq!(code, 130, "the interrupted command settles at 128+SIGINT");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the foreground sleep must abort on the delivery, not run to completion"
    );
    assert_eq!(
        shell.take_session_exit_jump(),
        None,
        "an untrapped interactive Ctrl+C is a discard, not a session exit"
    );
    // The session survives: the next submission runs normally.
    assert_eq!(shell.execute_interactive_line("true").unwrap(), 0);
}

/// niubash#698 control arm: the trapped path was never broken —
/// with `trap '' INT` the same delivery during a foreground
/// command is ignored and the command runs to completion; the
/// shell survives with the command's own status.
#[cfg(windows)]
#[test]
fn issue698_ignored_ctrl_c_during_foreground_command_completes_it() {
    use std::time::{Duration, Instant};
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    shell.enter_interactive();
    let _sleep_link = issue698_make_sleep_resolvable(&mut shell);
    assert_eq!(shell.execute_interactive_line("trap '' INT").unwrap(), 0);

    let injector = std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(300));
        rubash::api::ConsoleSignalHandle::new().console_interrupt();
    });
    let started = Instant::now();
    let code = shell.execute_interactive_line("sleep 2").unwrap();
    injector.join().unwrap();
    assert_eq!(code, 0);
    assert!(
        started.elapsed() >= Duration::from_millis(1800),
        "an ignored INT must not cut the command short"
    );
    assert_eq!(shell.take_session_exit_jump(), None);
}

/// niubash#698 boundary arm: the SAME delivery on the
/// non-interactive surface keeps the exit classification — a
/// script/`-c` shell dies at 128+SIGINT. Only the interactive
/// session converts the unwind into a discard; this is the
/// distinction the delivery/executor boundary must keep.
#[cfg(windows)]
#[test]
fn issue698_untrapped_ctrl_c_in_a_script_keeps_the_exit_classification() {
    use std::time::{Duration, Instant};
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    // No enter_interactive: `__RUBASH_INTERACTIVE` stays unset.
    let _sleep_link = issue698_make_sleep_resolvable(&mut shell);

    let injector = std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(300));
        rubash::api::ConsoleSignalHandle::new().console_interrupt();
    });
    let started = Instant::now();
    let code = shell.execute_script("sleep 10").unwrap();
    injector.join().unwrap();
    assert_eq!(code, 130);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the delivery must still abort the blocked wait promptly"
    );
    assert!(
        shell.take_script_exit_jump(),
        "a non-interactive untrapped INT unwinds as a shell exit"
    );
}

/// niubash#1215: a console Ctrl-\ (the terminal's SIGQUIT) offered
/// through the host seam while a foreground command runs in an
/// interactive session kills that job with SIGQUIT — `$? = 131` and
/// the synchronous `Quit` notice — while the shell survives and
/// takes the next line (GNU jobs.c:3064 wait_for's shape, where the
/// terminal delivers SIGQUIT to the foreground process group and
/// the interactive shell's own SIGQUIT stays SIG_IGN, sig.c:333).
/// The delivery here is the genuine Windows face the ForegroundWatch
/// dispatches — `ConsoleSignalHandle::offer_console_quit`, the engine
/// face of rubash#4607 — injected from a side thread exactly like
/// the issue698 Ctrl+C pins above. The `exec 2>` capture is the
/// rubash issue4607 regression's own mechanism: the notice is the
/// engine's stderr write. Windows-only: the seam is the Windows
/// transport (on unix the kernel delivers SIGQUIT itself).
#[cfg(windows)]
#[test]
fn issue1215_console_ctrl_quit_during_foreground_command_kills_job_with_131() {
    use std::time::{Duration, Instant};
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    shell.enter_interactive();
    let _sleep_link = issue698_make_sleep_resolvable(&mut shell);
    let err_dir = unique_temp_dir("niu-issue1215-quit-err");
    std::fs::create_dir_all(&err_dir).expect("create quit stderr dir");
    let err_file = err_dir.join("err.txt");
    // The Quit notice is the engine's stderr write; point the
    // session's stderr at a file to capture it (the rubash issue4607
    // regression's own capture; the forward-slash rewrite keeps the
    // redirect word off the Windows backslash escapes).
    let err_target = err_file.display().to_string().replace('\\', "/");
    assert_eq!(
        shell
            .execute_interactive_line(&format!("exec 2>{err_target}"))
            .unwrap(),
        0
    );

    let injector = std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(300));
        rubash::api::ConsoleSignalHandle::new().offer_console_quit()
    });
    let started = Instant::now();
    let code = shell.execute_interactive_line("sleep 10").unwrap();
    let accepted = injector.join().unwrap();
    assert!(
        accepted,
        "the foreground wait's quit window must take the request"
    );
    assert_eq!(
        code, 131,
        "the foreground sleep dies by SIGQUIT (128+SIGQUIT)"
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the foreground sleep must die on the quit request, not run to completion"
    );
    assert_eq!(
        shell.take_session_exit_jump(),
        None,
        "an interactive Ctrl-\\ is the foreground job's death, not a session exit"
    );
    // The session survives: the next submission runs normally.
    assert_eq!(shell.execute_interactive_line("true").unwrap(), 0);
    assert!(
        std::fs::read_to_string(&err_file)
            .unwrap_or_default()
            .contains("Quit"),
        "expected the Quit signal notice on the session stderr"
    );
    let _ = std::fs::remove_dir_all(&err_dir);
}

/// niubash#1215 refusal arm: with no foreground wait holding a quit
/// window (the shell owns the terminal — prompt idle, or between
/// commands of the same line) the engine refuses the request and the
/// press is a no-op, GNU's interactive SIG_IGN (sig.c:333): no
/// delivery, no self-signal, no notice, and the shell answers the
/// next line as usual.
#[cfg(windows)]
#[test]
fn issue1215_console_ctrl_quit_with_no_foreground_wait_is_a_no_op() {
    use std::time::Duration;
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    shell.enter_interactive();
    let _sleep_link = issue698_make_sleep_resolvable(&mut shell);

    assert!(
        !rubash::api::ConsoleSignalHandle::new().offer_console_quit(),
        "no quit window: the shell's SIG_IGN drops the Ctrl-\\"
    );
    // After a foreground command settled, its window is closed too:
    // a late press is refused the same way.
    assert_eq!(shell.execute_interactive_line("sleep 2").unwrap(), 0);
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        !rubash::api::ConsoleSignalHandle::new().offer_console_quit(),
        "a closed window must not leak acceptance to the next offer"
    );
    assert_eq!(shell.execute_interactive_line("true").unwrap(), 0);
    assert_eq!(shell.take_session_exit_jump(), None);
}

/// niubash#1215 ignored-SIGQUIT arm (the rubash issue4607 regression's
/// host-face twin): with `trap '' QUIT` the foreground child inherits
/// SIG_IGN across exec, so no quit window arms, the engine refuses
/// mid-wait and the command runs to completion — the press is the
/// no-op the ignore asked for. `trap - QUIT` restores the window.
#[cfg(windows)]
#[test]
fn issue1215_trap_ignore_makes_console_ctrl_quit_a_no_op_and_trap_minus_restores_it() {
    use std::time::{Duration, Instant};
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    shell.enter_interactive();
    let _sleep_link = issue698_make_sleep_resolvable(&mut shell);
    assert_eq!(shell.execute_interactive_line("trap '' QUIT").unwrap(), 0);

    let injector = std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(300));
        rubash::api::ConsoleSignalHandle::new().offer_console_quit()
    });
    let started = Instant::now();
    let code = shell.execute_interactive_line("sleep 2").unwrap();
    let accepted = injector.join().unwrap();
    assert!(
        !accepted,
        "trap '' QUIT must suppress the foreground quit window"
    );
    assert_eq!(code, 0);
    assert!(
        started.elapsed() >= Duration::from_millis(1800),
        "an ignored SIGQUIT must not cut the command short"
    );
    assert_eq!(shell.execute_interactive_line("trap - QUIT").unwrap(), 0);

    let injector = std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(300));
        rubash::api::ConsoleSignalHandle::new().offer_console_quit()
    });
    let started = Instant::now();
    let code = shell.execute_interactive_line("sleep 10").unwrap();
    let accepted = injector.join().unwrap();
    assert!(
        accepted,
        "trap - QUIT must restore the foreground quit window"
    );
    assert_eq!(code, 131);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the restored quit window must kill the foreground sleep"
    );
    assert_eq!(shell.take_session_exit_jump(), None);
}

/// niubash#863 (slice 2): the reader-batch route's signal-discard
/// arm. An untrapped Ctrl+C during a foreground command inside a
/// `;` batch is a DISCARD (rubash#1662): the batch's group
/// machinery consumes the classification without arming the exit
/// jump, so the session prompts again — the stop-semantics class
/// the classification-based mapping keeps jump-free (the
/// classification's signal_discard stands, its stop stays None). The
/// returned code is deliberately not asserted: whether the
/// gatherer hands the reader one group or two decides if the
/// trailing `echo` still runs after the discard (an engine-side
/// grouping nuance, recorded in the slice-2 report), while the
/// session-end signal this pin locks is the same either way.
/// Windows-only, like the issue698 pins: the delivery is the
/// console-handler mailbox note.
#[cfg(windows)]
#[test]
fn issue863_reader_batch_ctrl_c_during_foreground_command_keeps_the_session() {
    use std::time::{Duration, Instant};
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    shell.enter_interactive();
    let _sleep_link = issue698_make_sleep_resolvable(&mut shell);

    let injector = std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(300));
        rubash::api::ConsoleSignalHandle::new().console_interrupt();
    });
    let started = Instant::now();
    let _code = shell
        .execute_interactive_line("sleep 10; echo after")
        .unwrap();
    injector.join().unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the foreground sleep must abort on the delivery, not run to completion"
    );
    assert_eq!(
        shell.take_session_exit_jump(),
        None,
        "an untrapped interactive Ctrl+C is a discard, not a session exit"
    );
    // The session survives: the next submission runs normally.
    assert_eq!(shell.execute_interactive_line("true").unwrap(), 0);
}

pub(super) fn test_shell(hooks: HookConfig) -> Shell {
    let mut session = Session::builder().build().expect("test session builds");
    session.options().set("expand_aliases", true);
    let mut shell = Shell {
        session: Some(session),
        completion_state: Arc::new(Mutex::new(CompletionState::new(PathBuf::from(".")))),
        completion_behavior: CompletionBehavior::default(),
        prompt: PromptBackend::Template(NiubashPrompt::new(None, None)),
        gitbash_prompt_active: false,
        prompt_selection: crate::config::PromptSelection::default(),
        vcs_pass_seq: 0,
        ps1_seeded_default: false,
        last_terminal_size: None,
        floor_prompt: PromptBackend::Template(NiubashPrompt::new(None, None)),
        home_dir: PathBuf::from("."),
        shell_root: None,
        machine_shell_root: None,
        history_path: PathBuf::from(".niubash_history"),
        history_max_size: 10000,
        history_ignore_space_prefixed: false,
        history_provider: None,
        history_redirect_armed: false,
        history_redirect_pending_editor_rebuild: false,
        menu_config: MenuConfig::default(),
        editor_mode: EditorMode::Emacs,
        command_not_found_hint: CommandNotFoundHint::Off,
        edit_flags_seen: None,
        autosuggest: AutosuggestConfig::default(),
        syntax_highlighting: SyntaxHighlightConfig::default(),
        native_widgets: NativeWidgetConfig::default(),
        native_widget_bindings: Vec::new(),
        user_widget_bindings: Vec::new(),
        engine_bindings: Vec::new(),
        engine_bind_generation: 0,
        user_bindkeys_seen: None,
        user_compdefs_seen: None,
        edit_mode_rebuild_pending: false,
        compdefs: Vec::new(),
        config_completion_dirs: Vec::new(),
        hooks,
        aliases: HashMap::new(),
        last_interactive_command: None,
        last_interactive_exit_code: None,
        last_command_duration_ms: None,
        line_editor: None,
        bash_prompt_command_running: false,
        interactive_lines_read: 0,
        interactive: false,
        no_rc: false,
        no_profile: false,
        rc_file: None,
        no_editing: false,
        own_login_shell: false,
        respawned_child: false,
        invoked_as_rbash: false,
        script_exit_jump: false,
        session_exit_jump: None,
        ignoreeof_eof_count: 0,
        exit_stopped_jobs_warned: false,
        one_shot: false,
    };
    shell.sync_executor_pwd_from_process_cwd();
    shell
}

pub(super) fn unique_temp_dir(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("{}-{}-{}", prefix, std::process::id(), nanos))
}

fn shell_display_path(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn host_display_path(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

struct EnvVarGuard {
    key: &'static str,
    previous: Option<std::ffi::OsString>,
}

impl EnvVarGuard {
    /// Record the current value without changing it; Drop restores it.
    /// For code under test that mutates the process environment itself
    /// (e.g. run_startup_rc syncing PATH) and must not leak into the
    /// caller's environment.
    fn capture(key: &'static str) -> Self {
        Self {
            key,
            previous: std::env::var_os(key),
        }
    }

    fn set(key: &'static str, value: &std::path::Path) -> Self {
        let previous = std::env::var_os(key);
        std::env::set_var(key, value);
        Self { key, previous }
    }

    fn set_value(key: &'static str, value: &str) -> Self {
        let previous = std::env::var_os(key);
        std::env::set_var(key, value);
        Self { key, previous }
    }

    fn unset(key: &'static str) -> Self {
        let previous = std::env::var_os(key);
        std::env::remove_var(key);
        Self { key, previous }
    }
}

impl Drop for EnvVarGuard {
    fn drop(&mut self) {
        match &self.previous {
            Some(value) => std::env::set_var(self.key, value),
            None => std::env::remove_var(self.key),
        }
    }
}

pub(super) struct CwdGuard {
    previous: PathBuf,
}

impl CwdGuard {
    pub(super) fn capture() -> Self {
        Self {
            previous: std::env::current_dir().unwrap(),
        }
    }
}

impl Drop for CwdGuard {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(&self.previous);
    }
}

fn write_fake_cwd_probe(bin: &std::path::Path, log_path: &str) {
    let script = format!("@echo off\r\n>\"{}\" echo %CD%\r\nexit /b 0\r\n", log_path);
    std::fs::write(bin.join("cwdprobe.cmd"), script).unwrap();
}
