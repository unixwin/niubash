use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

struct EnvRestore {
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
}

impl EnvRestore {
    fn capture(names: &[&'static str]) -> Self {
        Self {
            saved: names
                .iter()
                .map(|name| (*name, std::env::var_os(name)))
                .collect(),
        }
    }
}

impl Drop for EnvRestore {
    fn drop(&mut self) {
        for (name, value) in &self.saved {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "niu-config-{tag}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

#[test]
fn issue947_prompt_selection_applies_valid_values() {
    let selection = PromptSelection {
        style: Some(" Segments ".to_string()),
        segment_preset: Some("LEAN".to_string()),
        left_elements: Some("(dir, git backgroundjobs)".to_string()),
        right_elements: Some("time".to_string()),
    };
    let mut shell = ShellConfig::default();
    selection.apply_to(&mut shell);
    assert_eq!(shell.prompt_style.as_deref(), Some("segments"));
    assert_eq!(shell.segment_preset.as_deref(), Some("lean"));
    assert_eq!(
        shell.left_prompt_elements,
        Some(vec![
            "dir".to_string(),
            "git".to_string(),
            "backgroundjobs".to_string()
        ])
    );
    assert_eq!(shell.right_prompt_elements, Some(vec!["time".to_string()]));
}

#[test]
fn issue947_prompt_selection_rejects_invalid_values_softly() {
    let selection = PromptSelection {
        style: Some("powerline".to_string()),
        segment_preset: Some("nope".to_string()),
        left_elements: Some("dir bogus".to_string()),
        right_elements: None,
    };
    let mut shell = ShellConfig::default();
    selection.apply_to(&mut shell);
    assert_eq!(shell.prompt_style, None, "invalid style keeps the default");
    assert_eq!(
        shell.segment_preset, None,
        "invalid preset keeps the default"
    );
    assert_eq!(shell.left_prompt_elements, Some(vec!["dir".to_string()]));
    assert_eq!(shell.right_prompt_elements, None);
}

#[test]
fn issue947_prompt_selection_reads_the_niu_prompt_env_family() {
    let _guard = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _restore = EnvRestore::capture(PROMPT_SELECTION_ENVS);
    for name in PROMPT_SELECTION_ENVS {
        std::env::remove_var(name);
    }
    assert_eq!(PromptSelection::from_env(), PromptSelection::default());
    std::env::set_var(PROMPT_STYLE_ENV, "segments");
    std::env::set_var(PROMPT_SEGMENT_PRESET_ENV, "  ");
    let selection = PromptSelection::from_env();
    assert_eq!(selection.style.as_deref(), Some("segments"));
    assert_eq!(selection.segment_preset, None, "blank values are unset");
}

#[test]
fn completion_style_parse_accepts_valid_values() {
    assert_eq!(CompletionStyle::parse("gnu"), Some(CompletionStyle::Gnu));
    assert_eq!(
        CompletionStyle::parse("readline"),
        Some(CompletionStyle::Gnu)
    );
    assert_eq!(CompletionStyle::parse("GNU"), Some(CompletionStyle::Gnu));
    assert_eq!(
        CompletionStyle::parse("column"),
        Some(CompletionStyle::Column)
    );
    assert_eq!(CompletionStyle::parse("col"), Some(CompletionStyle::Column));
    assert_eq!(
        CompletionStyle::parse("grid"),
        Some(CompletionStyle::Column)
    );
    assert_eq!(CompletionStyle::parse("list"), Some(CompletionStyle::List));
    assert_eq!(
        CompletionStyle::parse("vertical"),
        Some(CompletionStyle::List)
    );
    assert_eq!(
        CompletionStyle::parse("inline"),
        Some(CompletionStyle::Inline)
    );
    assert_eq!(
        CompletionStyle::parse("cycle"),
        Some(CompletionStyle::Inline)
    );
    assert_eq!(
        CompletionStyle::parse("menu"),
        Some(CompletionStyle::Inline)
    );
}

#[test]
fn completion_style_parse_rejects_invalid() {
    assert_eq!(CompletionStyle::parse("invalid"), None);
    assert_eq!(CompletionStyle::parse(""), None);
    assert_eq!(
        CompletionStyle::parse("COLUMN"),
        Some(CompletionStyle::Column)
    );
}

#[test]
fn completion_style_default_is_column() {
    assert_eq!(CompletionStyle::default(), CompletionStyle::Column);
}

#[test]
fn completion_style_as_str_round_trips_through_parse() {
    for style in [
        CompletionStyle::Gnu,
        CompletionStyle::Ide,
        CompletionStyle::Column,
        CompletionStyle::List,
        CompletionStyle::Inline,
    ] {
        assert_eq!(CompletionStyle::parse(style.as_str()), Some(style));
    }
}

#[test]
fn menu_config_default_completion_style() {
    let config = MenuConfig::default();
    assert_eq!(config.completion_style, CompletionStyle::Column);
    assert_eq!(config.completion_interaction, CompletionInteraction::Select);
}

#[test]
fn completion_style_env_resolves_and_invalid_falls_back() {
    let _lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _restore = EnvRestore::capture(&[COMPLETION_STYLE_ENV]);
    std::env::remove_var(COMPLETION_STYLE_ENV);
    assert_eq!(
        resolve_completion_style(),
        (CompletionStyle::Column, SettingSource::Default)
    );
    std::env::set_var(COMPLETION_STYLE_ENV, "list");
    assert_eq!(
        resolve_completion_style(),
        (CompletionStyle::List, SettingSource::Env)
    );
    std::env::set_var(COMPLETION_STYLE_ENV, "winget");
    assert_eq!(
        resolve_completion_style(),
        (CompletionStyle::Column, SettingSource::Default),
        "an invalid env value falls back to the built-in default"
    );
}

#[test]
fn completion_interaction_env_resolves_and_invalid_falls_back() {
    let _lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _restore = EnvRestore::capture(&[COMPLETION_INTERACTION_ENV]);
    std::env::remove_var(COMPLETION_INTERACTION_ENV);
    assert_eq!(
        resolve_completion_interaction(),
        (CompletionInteraction::Select, SettingSource::Default)
    );
    std::env::set_var(COMPLETION_INTERACTION_ENV, "insert");
    assert_eq!(
        resolve_completion_interaction(),
        (CompletionInteraction::Insert, SettingSource::Env)
    );
    std::env::set_var(COMPLETION_INTERACTION_ENV, "spiral");
    assert_eq!(
        resolve_completion_interaction(),
        (CompletionInteraction::Select, SettingSource::Default)
    );
}

#[test]
fn command_not_found_hint_env_resolves_and_invalid_falls_back() {
    let _lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _restore = EnvRestore::capture(&[COMMAND_NOT_FOUND_HINT_ENV]);
    std::env::remove_var(COMMAND_NOT_FOUND_HINT_ENV);
    assert_eq!(
        resolve_command_not_found_hint_with_source(),
        (CommandNotFoundHint::Off, SettingSource::Default)
    );
    std::env::set_var(COMMAND_NOT_FOUND_HINT_ENV, "wpm");
    assert_eq!(
        resolve_command_not_found_hint_with_source(),
        (CommandNotFoundHint::Wpm, SettingSource::Env)
    );
    std::env::set_var(COMMAND_NOT_FOUND_HINT_ENV, "winget");
    assert_eq!(
        resolve_command_not_found_hint_with_source(),
        (CommandNotFoundHint::Off, SettingSource::Default)
    );
}

#[test]
fn rc_policy_env_resolves_and_invalid_fails_closed() {
    let _lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _restore = EnvRestore::capture(&[RC_POLICY_ENV]);
    std::env::remove_var(RC_POLICY_ENV);
    assert_eq!(
        resolve_rc_policy_with_source(),
        (RcPolicy::PrimaryOnly, SettingSource::Default)
    );
    std::env::set_var(RC_POLICY_ENV, "bashrc-fallback");
    assert_eq!(
        resolve_rc_policy_with_source(),
        (RcPolicy::BashrcFallback, SettingSource::Env)
    );
    for invalid in ["bashrc", "fallback", "", "primary-only; rm -rf"] {
        std::env::set_var(RC_POLICY_ENV, invalid);
        assert_eq!(
            resolve_rc_policy_with_source(),
            (RcPolicy::PrimaryOnly, SettingSource::Default),
            "{invalid:?} must fail closed"
        );
    }
}

#[test]
fn inputrc_sets_editor_mode_and_keyseq_timeout() {
    let _lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let home = temp_dir("inputrc");
    std::fs::create_dir_all(&home).unwrap();
    let _restore = EnvRestore::capture(&["HOME", "INPUTRC", "TERM"]);
    std::env::set_var("HOME", &home);
    std::env::remove_var("INPUTRC");
    std::env::remove_var("TERM");
    std::fs::write(
        home.join(".inputrc"),
        "set editing-mode vi\nset keyseq-timeout 120\n\"\\C-g\": redisplay\n",
    )
    .unwrap();
    assert_eq!(
        resolve_editor_mode_from_inputrc(),
        (EditorMode::Vi, SettingSource::Inputrc)
    );
    assert_eq!(
        resolve_keyseq_timeout_from_inputrc(),
        (120, SettingSource::Inputrc)
    );
    // $INPUTRC wins over ~/.inputrc, exactly like readline.
    let other = home.join("custom.inputrc");
    std::fs::write(&other, "set editing-mode emacs\nset keyseq-timeout 250\n").unwrap();
    std::env::set_var("INPUTRC", &other);
    assert_eq!(
        resolve_editor_mode_from_inputrc(),
        (EditorMode::Emacs, SettingSource::Inputrc)
    );
    assert_eq!(
        resolve_keyseq_timeout_from_inputrc(),
        (250, SettingSource::Inputrc)
    );
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn inputrc_absent_keeps_defaults() {
    let _lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let home = temp_dir("no-inputrc");
    std::fs::create_dir_all(&home).unwrap();
    let _restore = EnvRestore::capture(&["HOME", "INPUTRC"]);
    std::env::set_var("HOME", &home);
    std::env::remove_var("INPUTRC");
    assert_eq!(
        resolve_editor_mode_from_inputrc(),
        (EditorMode::Emacs, SettingSource::Default)
    );
    assert_eq!(
        resolve_keyseq_timeout_from_inputrc(),
        (DEFAULT_KEYSEQ_TIMEOUT_MS, SettingSource::Default)
    );
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn setting_rows_render_value_and_source() {
    let _lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let home = temp_dir("rows");
    std::fs::create_dir_all(&home).unwrap();
    let _restore = EnvRestore::capture(&[
        "HOME",
        "INPUTRC",
        COMPLETION_STYLE_ENV,
        COMPLETION_INTERACTION_ENV,
        COMMAND_NOT_FOUND_HINT_ENV,
        RC_POLICY_ENV,
    ]);
    std::env::set_var("HOME", &home);
    std::env::remove_var("INPUTRC");
    std::env::remove_var(COMPLETION_STYLE_ENV);
    std::env::remove_var(COMPLETION_INTERACTION_ENV);
    std::env::remove_var(COMMAND_NOT_FOUND_HINT_ENV);
    std::env::remove_var(RC_POLICY_ENV);
    std::fs::write(home.join(".inputrc"), "set editing-mode vi\n").unwrap();
    std::env::set_var(COMPLETION_STYLE_ENV, "ide");

    let rows = setting_rows();
    let style = rows
        .iter()
        .find(|row| row.key == COMPLETION_STYLE_KEY)
        .unwrap();
    assert_eq!(style.render(), "completion.style = ide (env)");
    let editor = rows.iter().find(|row| row.key == EDITOR_MODE_KEY).unwrap();
    assert_eq!(editor.render(), "editing-mode = vi (inputrc)");
    let policy = rows.iter().find(|row| row.key == RC_POLICY_KEY).unwrap();
    assert_eq!(
        policy.render(),
        "startup.rc-policy = primary-only (default)"
    );
    assert_eq!(setting_row(COMPLETION_STYLE_ENV).unwrap().value, "ide");
    assert!(setting_row("no.such.key").is_none());
    let _ = std::fs::remove_dir_all(&home);
}

fn write_legacy_config(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, text).unwrap();
}

#[test]
fn migrate_translates_keys_appends_rc_and_renames_once() {
    let _lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let home = temp_dir("migrate");
    std::fs::create_dir_all(&home).unwrap();
    let legacy = home.join("config.toml");
    let _restore = EnvRestore::capture(&["HOME", "NIU_CONFIG"]);
    std::env::set_var("HOME", &home);
    std::env::set_var("NIU_CONFIG", &legacy);
    write_legacy_config(
        &legacy,
        r#"
schema = "niubash:config@0.1.0"
command-not-found-hint = "wpm"

[completion]
style = "ide"
interaction = "insert"

[startup]
rc-policy = "bashrc-fallback"

[keymap]
bind = ['"\C-g": redisplay', '-x "\C-t": my-cmd']
unbind = ['"\C-a"']
"#,
    );
    let report = migrate_legacy_config()
        .unwrap()
        .expect("legacy file exists");
    assert_eq!(report.legacy_path, legacy);
    // The shared home resolver normalizes an existing home before
    // joining (on Windows that expands the temp dir's 8.3 short name,
    // e.g. RUNNER~1 -> runneradmin), so the expectation must be
    // normalized the same way before comparing paths.
    assert_eq!(
        report.rc_path,
        crate::path_utils::normalize_existing_host_path(home.join(".niubashrc"))
    );
    assert!(report.rc_changed);
    assert_eq!(
        report.lines,
        vec![
            "export NIU_COMMAND_NOT_FOUND_HINT=wpm".to_string(),
            "export NIU_COMPLETION_STYLE=ide".to_string(),
            "export NIU_COMPLETION_INTERACTION=insert".to_string(),
            "export NIU_RC_POLICY=bashrc-fallback".to_string(),
            r#"bind '"\C-g": redisplay'"#.to_string(),
            r#"bind '-x "\C-t": my-cmd'"#.to_string(),
            r#"bind -r '"\C-a"'"#.to_string(),
        ]
    );
    assert!(!legacy.exists(), "the old file must be renamed");
    let backup = report.backup_path.unwrap();
    assert!(backup.exists());
    let backup_name = backup.file_name().unwrap().to_string_lossy().into_owned();
    assert!(
        backup_name.starts_with("config.toml.migrated-"),
        "{backup_name}"
    );
    let rc = std::fs::read_to_string(home.join(".niubashrc")).unwrap();
    assert!(rc.contains("# >>> niu config migrate >>>"), "{rc}");
    assert!(rc.contains("export NIU_COMPLETION_STYLE=ide"), "{rc}");
    assert!(rc.contains(r#"bind '"\C-g": redisplay'"#), "{rc}");
    assert!(rc.contains("# <<< niu config migrate <<<"), "{rc}");

    // Re-running after the rename finds nothing and appends nothing.
    assert!(migrate_legacy_config().unwrap().is_none());
    assert_eq!(
        std::fs::read_to_string(home.join(".niubashrc")).unwrap(),
        rc
    );

    // Re-running with the same marker (a restored file) updates in
    // place instead of duplicating the block.
    write_legacy_config(&legacy, "[completion]\nstyle = \"gnu\"\n");
    let report = migrate_legacy_config().unwrap().unwrap();
    let rc = std::fs::read_to_string(home.join(".niubashrc")).unwrap();
    assert_eq!(
        rc.matches("# >>> niu config migrate >>>").count(),
        1,
        "{rc}"
    );
    assert!(rc.contains("export NIU_COMPLETION_STYLE=gnu"), "{rc}");
    assert!(report.rc_changed);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn a4_03_migrate_reports_unknown_keys_and_sections_as_skipped() {
    let _lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let home = temp_dir("migrate-unknown");
    std::fs::create_dir_all(&home).unwrap();
    let legacy = home.join("config.toml");
    let _restore = EnvRestore::capture(&["HOME", "NIU_CONFIG"]);
    std::env::set_var("HOME", &home);
    std::env::set_var("NIU_CONFIG", &legacy);
    write_legacy_config(
        &legacy,
        r#"
boguskey = "x"

[completion]
style = "list"
bogus-inner = 1

[history]
size = 5000
"#,
    );
    let report = migrate_legacy_config()
        .unwrap()
        .expect("legacy file exists");
    // The known key still migrates…
    assert_eq!(
        report.lines,
        vec!["export NIU_COMPLETION_STYLE=list".to_string()]
    );
    // …and every stranger is reported, not silently dropped.
    assert!(
        report.skipped.iter().any(|s| s.contains("boguskey")),
        "{:?}",
        report.skipped
    );
    assert!(
        report
            .skipped
            .iter()
            .any(|s| s.contains("completion.bogus-inner")),
        "{:?}",
        report.skipped
    );
    assert!(
        report.skipped.iter().any(|s| s.contains("history")),
        "{:?}",
        report.skipped
    );
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn migrate_refuses_malformed_file_and_leaves_it_in_place() {
    let _lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let home = temp_dir("migrate-bad");
    std::fs::create_dir_all(&home).unwrap();
    let legacy = home.join("config.toml");
    let _restore = EnvRestore::capture(&["HOME", "NIU_CONFIG"]);
    std::env::set_var("HOME", &home);
    std::env::set_var("NIU_CONFIG", &legacy);
    write_legacy_config(&legacy, "[completion\nstyle = ");
    let err = migrate_legacy_config().expect_err("malformed config must refuse");
    assert!(format!("{err:#}").contains("could not parse"), "{err:#}");
    assert!(legacy.exists(), "the old bytes stay untouched");
    assert!(!home.join(".niubashrc").exists());
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn migrate_reports_unknown_values_as_skipped() {
    let _lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let home = temp_dir("migrate-skip");
    std::fs::create_dir_all(&home).unwrap();
    let legacy = home.join("config.toml");
    let _restore = EnvRestore::capture(&["HOME", "NIU_CONFIG"]);
    std::env::set_var("HOME", &home);
    std::env::set_var("NIU_CONFIG", &legacy);
    write_legacy_config(
        &legacy,
        "command-not-found-hint = \"winget\"\n[completion]\nstyle = \"nope\"\n",
    );
    let report = migrate_legacy_config().unwrap().unwrap();
    assert!(report.lines.is_empty());
    assert_eq!(report.skipped.len(), 2);
    assert!(!home.join(".niubashrc").exists(), "nothing to write");
    assert!(!legacy.exists());
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn advise_rc_policy_never_writes_the_rc() {
    let _lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let home = temp_dir("policy");
    std::fs::create_dir_all(&home).unwrap();
    let _restore = EnvRestore::capture(&["HOME"]);
    std::env::set_var("HOME", &home);
    // No primary rc: selecting fallback must not create one (that
    // would suppress the fallback it selects) — the pick is an
    // instruction, as it always was for this case.
    assert_eq!(
        advise_rc_policy(RcPolicy::BashrcFallback),
        RcPolicyAdvice::Instruction("export NIU_RC_POLICY=bashrc-fallback".to_string())
    );
    assert!(!home.join(".niubashrc").exists());

    // An existing rc is answered with the same instruction and stays
    // byte-identical (niubash#359: setup never edits the user rc).
    std::fs::write(home.join(".niubashrc"), "# mine\n").unwrap();
    assert_eq!(
        advise_rc_policy(RcPolicy::BashrcFallback),
        RcPolicyAdvice::Instruction("export NIU_RC_POLICY=bashrc-fallback".to_string())
    );
    assert_eq!(
        std::fs::read_to_string(home.join(".niubashrc")).unwrap(),
        "# mine\n"
    );
    assert_eq!(
        advise_rc_policy(RcPolicy::PrimaryOnly),
        RcPolicyAdvice::Default
    );
    assert_eq!(
        std::fs::read_to_string(home.join(".niubashrc")).unwrap(),
        "# mine\n"
    );

    // An rc carrying an earlier release's marked policy block is
    // reported as stale and left byte-identical in BOTH directions:
    // niu no longer edits or removes the block; the user does.
    let (path, _) = upsert_primary_rc_block(
        "niu setup rc-policy",
        "Personal-rc policy selected by `niu setup --rc-policy`.",
        &["export NIU_RC_POLICY=bashrc-fallback".to_string()],
    )
    .unwrap();
    let with_block = std::fs::read_to_string(home.join(".niubashrc")).unwrap();
    assert_eq!(
        advise_rc_policy(RcPolicy::BashrcFallback),
        RcPolicyAdvice::StaleBlock {
            path: path.clone(),
            replace_with: Some("export NIU_RC_POLICY=bashrc-fallback".to_string()),
        }
    );
    assert_eq!(
        advise_rc_policy(RcPolicy::PrimaryOnly),
        RcPolicyAdvice::StaleBlock {
            path,
            replace_with: None,
        }
    );
    assert_eq!(
        std::fs::read_to_string(home.join(".niubashrc")).unwrap(),
        with_block,
        "the stale block stays byte-identical — advice never writes"
    );
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn utc_timestamp_is_filename_safe_and_ordered() {
    let stamp = utc_timestamp();
    assert_eq!(stamp.len(), 16, "{stamp}");
    assert!(stamp.ends_with('Z'));
    assert!(!stamp.contains(':'));
    // 2026-10-30 is a known civil date (day 0 = 1970-01-01).
    let (y, m, d) = civil_from_days(20_756);
    assert_eq!((y, m, d), (2026, 10, 30));
}
