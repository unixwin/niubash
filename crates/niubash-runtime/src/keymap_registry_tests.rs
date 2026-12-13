mod tests {
    use super::super::*;
    use rubash::api::{BindEntryView as BindEntry, BindKindView as BindKind};

    fn engine_entry(keyseq: &str, kind: BindKind) -> BindEntry {
        // The registry paths under test read keyseq/kind only;
        // bytes and dump ride along inert (GAP-3 view shape).
        BindEntry {
            keyseq: keyseq.to_string(),
            bytes: Vec::new(),
            kind,
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        }
    }

    // niubash#843(c): with no home directory there is no state
    // path at all — never a fabricated ./.niubash/state.json under
    // the process cwd.
    #[test]
    fn issue843_state_path_is_none_without_a_home() {
        assert_eq!(state_path_for(None), None);
        assert_eq!(
            state_path_for(Some(PathBuf::from("/home/tester"))),
            Some(PathBuf::from("/home/tester/.niubash/state.json"))
        );
    }

    #[test]
    fn issue630_response_sequence_shape() {
        assert!(is_response_sequence(r"\e[0n"));
        assert!(is_response_sequence(r"\e[24;1R"));
        assert!(!is_response_sequence(r"\e[1;5A"));
        assert!(!is_response_sequence(r"\e[A"));
        assert!(!is_response_sequence(r"\C-t"));
        assert!(!is_response_sequence("x"));
    }

    #[test]
    fn issue630_script_macro_shape() {
        // fzf's Alt-C macro (DESIGN §3 #7): control escapes + backquotes.
        assert!(is_script_macro_text(r" \C-b\C-k \C-u`__fzf_cd__`\e\C-e"));
        assert!(is_script_macro_text("echo $(date)"));
        // The stored form: the engine translates `\C-` escapes to raw
        // control bytes before the host ever sees the macro.
        assert!(is_script_macro_text(" \u{2}\u{b} __fzf_cd__"));
        assert!(!is_script_macro_text("ins-macro"));
        assert!(!is_script_macro_text("tab\tand newline\nstay literal"));
        assert!(!is_script_macro_text(r#"literal \\ and \" text"#));
    }

    #[test]
    fn issue630_key_display_forms() {
        assert_eq!(
            key_display(KeyModifiers::CONTROL, KeyCode::Char('t')),
            "\"\\C-t\""
        );
        assert_eq!(
            key_display(KeyModifiers::ALT, KeyCode::Char('c')),
            "\"\\M-c\""
        );
        assert_eq!(key_display(KeyModifiers::NONE, KeyCode::Char('x')), "\"x\"");
        assert_eq!(key_display(KeyModifiers::NONE, KeyCode::Tab), "<Tab>");
        assert_eq!(
            key_display(KeyModifiers::SHIFT, KeyCode::BackTab),
            "<Shift-Tab>"
        );
        assert_eq!(key_display(KeyModifiers::CONTROL, KeyCode::Up), "<Ctrl-Up>");
    }

    #[test]
    fn issue630_action_summary_resolves_bindx() {
        let engine = vec![engine_entry(
            r"\C-t",
            BindKind::Execute {
                command: "fzf-file-widget".to_string(),
            },
        )];
        let event = ReedlineEvent::ExecuteHostCommand("__niu_bindx 0".to_string());
        assert_eq!(
            action_summary(&event, &engine),
            "host command: fzf-file-widget"
        );
        let widget = ReedlineEvent::ExecuteHostCommand("__niu_widget my_fn".to_string());
        assert_eq!(action_summary(&widget, &engine), "widget: my_fn");
        let insert = ReedlineEvent::Edit(vec![EditCommand::InsertString("abc".to_string())]);
        assert_eq!(action_summary(&insert, &engine), "insert text \"abc\"");
    }

    #[test]
    fn issue630_entries_winner_and_shadowed() {
        let combo = (KeyModifiers::CONTROL, KeyCode::Char('g'));
        let stacks = vec![(
            combo,
            vec![
                (
                    KeymapSource::Script,
                    ReedlineEvent::ExecuteHostCommand("__niu_bindx 0".to_string()),
                ),
                (
                    KeymapSource::User {
                        via: UserBindingVia::NiuBindkeys,
                    },
                    ReedlineEvent::Repaint,
                ),
            ],
        )];
        let entries = entries_from_stacks(KeymapMode::Emacs, stacks, &[]);
        assert_eq!(entries.len(), 1);
        assert_eq!(
            entries[0].source,
            KeymapSource::User {
                via: UserBindingVia::NiuBindkeys
            }
        );
        assert_eq!(entries[0].shadowed, Some(KeymapSource::Script));
        assert_eq!(entries[0].key_display, "\"\\C-g\"");
    }

    fn dropped(reason: DroppedReason, keyseq: &str, target: &str) -> DroppedBind {
        DroppedBind {
            keyseq: keyseq.to_string(),
            kind: DroppedKind::Function,
            target_name: Some(target.to_string()),
            reason,
            reminded: false,
        }
    }

    #[test]
    fn issue630_notices_structural_only_summary() {
        let new = vec![
            dropped(
                DroppedReason::ChainedSequence,
                r"\C-\e(",
                "redraw-current-line",
            ),
            dropped(
                DroppedReason::ModeToggleFunction,
                r"\C-z",
                "vi-editing-mode",
            ),
        ];
        let lines = startup_notices(&new);
        assert_eq!(lines.len(), 1, "summary only: {lines:?}");
        assert!(lines[0].contains("2 key bindings"));
        assert!(lines[0].contains(&keymap_help_command()));
    }

    #[test]
    fn issue630_notices_actionable_get_fixes() {
        let new = vec![dropped(
            DroppedReason::UnknownFunction,
            r"\C-g",
            "some-unknown-fn",
        )];
        let lines = startup_notices(&new);
        assert!(lines.len() >= 4, "{lines:?}");
        assert!(lines[1].contains("not applied"));
        assert!(lines[2].contains("fix (session): bind -x"));
        assert!(lines[3].contains("~/.niubashrc"));
        // The topic pointer is built from the single constant.
        assert!(lines[4].contains(&format!("niu help {KEYMAP_HELP_TOPIC}")));
    }

    #[test]
    fn issue630_notices_script_macro_has_no_summary() {
        let mut bind = dropped(DroppedReason::ScriptMacro, r"\ec", "macro text");
        bind.kind = DroppedKind::Macro;
        let lines = startup_notices(&[bind]);
        assert!(
            lines.iter().all(|line| !line.contains("were not applied")),
            "script macros are mirrored (lossily), not unapplied: {lines:?}"
        );
        assert!(lines.iter().any(|line| line.contains("key-script macro")));
        assert!(
            lines.iter().any(|line| line.contains("mirrored with loss")),
            "the headline says what actually happened: {lines:?}"
        );
    }

    #[test]
    fn issue630_publish_dedups_and_persists() {
        let dir =
            std::env::temp_dir().join(format!("niu-keymap-state-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        let registry = KeymapRegistry {
            generation: 3,
            editor_mode: "emacs".to_string(),
            entries: vec![],
            dropped: vec![dropped(
                DroppedReason::UnknownFunction,
                r"\C-g",
                "some-unknown-fn",
            )],
        };
        let first = publish_at(&path, registry.clone());
        assert!(!first.is_empty(), "first build surfaces the problem");
        let second = publish_at(&path, registry.clone());
        assert!(
            second.is_empty(),
            "same problem never nags twice: {second:?}"
        );
        let state = load_state_from(&path).expect("state persisted");
        assert_eq!(state.registry_generation, 3);
        assert!(state.dropped[0].reminded);
        // The problem disappears, then reappears with a different
        // target: a new problem, reminded again.
        let mut changed = registry.clone();
        changed.dropped = vec![dropped(
            DroppedReason::UnknownFunction,
            r"\C-g",
            "another-fn",
        )];
        let third = publish_at(&path, changed);
        assert!(!third.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn issue630_state_json_roundtrip() {
        // The persisted snapshot must round-trip through the persisted
        // JSON with every source shape present — including a bundle row
        // whose file/line were never recorded (None fields inside an
        // enum variant).
        let state = KeymapState {
            registry_generation: 7,
            editor_mode: "vi".to_string(),
            entries: vec![
                KeymapEntry {
                    mode: KeymapMode::ViInsert,
                    key_display: "\"x\"".to_string(),
                    action: "edit: InsertChar".to_string(),
                    source: KeymapSource::Bundle {
                        file: None,
                        line: None,
                    },
                    shadowed: None,
                },
                KeymapEntry {
                    mode: KeymapMode::Emacs,
                    key_display: "\"\\C-g\"".to_string(),
                    action: "accept line".to_string(),
                    source: KeymapSource::User {
                        via: UserBindingVia::NiuBindkeys,
                    },
                    shadowed: Some(KeymapSource::Script),
                },
            ],
            dropped: vec![dropped(
                DroppedReason::ChainedSequence,
                r"\C-x\C-f",
                "find-file",
            )],
        };
        let text = serde_json::to_string(&state).expect("state serializes to JSON");
        let back: KeymapState = serde_json::from_str(&text).expect("state parses back");
        assert_eq!(back, state);
    }

    #[test]
    fn issue630_topic_constant_single_source() {
        // The three faces — topics section, help rendering, reminder
        // lines — all carry the command built from the one constant.
        let command = keymap_help_command();
        assert!(help_topics_section().contains(&command));
        assert!(render_keymap_help(None).contains("How to change bindings"));
        let state = KeymapState {
            registry_generation: 1,
            editor_mode: "emacs".to_string(),
            entries: vec![],
            dropped: vec![dropped(
                DroppedReason::ChainedSequence,
                r"\C-x\C-f",
                "find-file",
            )],
        };
        let rendered = render_keymap_help(Some(&state));
        assert!(rendered.contains("Not applied (1)"));
        assert!(rendered.contains("chained key sequence"));
    }

    #[test]
    fn issue631_how_to_change_block_shows_both_completion_axes() {
        let block = how_to_change_block();
        assert!(block.contains("completion.style"), "{block}");
        assert!(block.contains("completion.interaction"), "{block}");
        assert!(block.contains("NIU_COMPLETION_INTERACTION"), "{block}");
        assert!(block.contains("~/.inputrc"), "{block}");
    }
}
