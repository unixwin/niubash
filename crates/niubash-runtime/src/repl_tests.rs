use super::*;
use ruline::Menu;
use std::collections::HashSet;

#[test]
fn emacs_keybindings_keep_ctrl_r_history_search_and_tab_completion() {
    let mut keybindings = default_emacs_keybindings();
    add_menu_keybindings(&mut keybindings, CompletionInteraction::Insert);
    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('r')),
        Some(ReedlineEvent::SearchHistory)
    );
    assert!(matches!(
        keybindings.find_binding(KeyModifiers::NONE, KeyCode::Tab),
        Some(ReedlineEvent::UntilFound(_))
    ));
}

#[test]
fn history_exclusion_prefix_tracks_ignore_space_config() {
    assert_eq!(history_exclusion_prefix(false), None);
    assert_eq!(history_exclusion_prefix(true), Some(" ".to_string()));
}

#[test]
fn repl_reserved_commands_cover_exit_logout_and_self_update_words() {
    for word in ["exit", "logout", "self-update", "update-niubash"] {
        assert!(is_repl_reserved_command(word), "{word} should be reserved");
    }
    // Case-sensitive, matching the REPL's own exact-match intercepts.
    assert!(!is_repl_reserved_command("Self-Update"));
    assert!(!is_repl_reserved_command("self_update"));
    assert!(!is_repl_reserved_command("ls"));
}

#[test]
fn classify_self_update_exit_only_exits_repl_on_handoff_sentinel() {
    assert_eq!(
        classify_self_update_exit(Some(SELF_UPDATE_HANDOFF_EXIT_CODE)),
        SelfUpdateHandoff {
            exit_code: 0,
            installer_launched: true,
        }
    );
    assert_eq!(
        classify_self_update_exit(Some(0)),
        SelfUpdateHandoff {
            exit_code: 0,
            installer_launched: false,
        }
    );
    assert_eq!(
        classify_self_update_exit(Some(1)),
        SelfUpdateHandoff {
            exit_code: 1,
            installer_launched: false,
        }
    );
    assert_eq!(
        classify_self_update_exit(None),
        SelfUpdateHandoff {
            exit_code: 1,
            installer_launched: false,
        }
    );
}

#[test]
fn repl_exit_status_accepts_exit_and_logout_with_a_status_argument() {
    assert_eq!(repl_exit_status("exit", 0), Some(0));
    assert_eq!(repl_exit_status("  exit  ", 0), Some(0));
    assert_eq!(repl_exit_status("exit", 1), Some(1));
    assert_eq!(repl_exit_status("exit", 258), Some(2));
    assert_eq!(repl_exit_status("exit 3", 1), Some(3));
    assert_eq!(repl_exit_status("exit 3;", 1), Some(3));
    assert_eq!(repl_exit_status("logout", 0), Some(0));
    assert_eq!(repl_exit_status("logout", 5), Some(5));
    assert_eq!(repl_exit_status("logout 7", 1), Some(7));
    // GNU get_exitstat skips one leading `--`.
    assert_eq!(repl_exit_status("exit --", 0), Some(0));
    assert_eq!(repl_exit_status("exit --", 1), Some(1));
    assert_eq!(repl_exit_status("exit -- 9", 1), Some(9));
    // Eight-bit truncation, same as the engine's exit builtin.
    assert_eq!(repl_exit_status("exit 258", 0), Some(2));
    assert_eq!(repl_exit_status("exit -1", 0), Some(255));
}

#[test]
fn repl_exit_status_leaves_diagnosed_shapes_to_the_engine() {
    // bash 5.3 reports these and keeps the session alive, so the REPL
    // must not terminate on them.
    assert_eq!(repl_exit_status("exit abc", 0), None);
    assert_eq!(repl_exit_status("exit 3 4", 0), None);
    assert_eq!(repl_exit_status("exit 3 4;", 0), None);
    // Not exit/logout at all.
    assert_eq!(repl_exit_status("echo exit 3", 0), None);
    assert_eq!(repl_exit_status("exit3", 0), None);
    assert_eq!(repl_exit_status("", 0), None);
}

#[test]
fn configured_list_menu_preserves_menu_name() {
    let menu = configured_list_menu(
        "custom_menu",
        12,
        MenuConfig {
            completion_page_size: 12,
            history_page_size: 7,
            max_entry_lines: 3,
            completion_style: CompletionStyle::default(),
            completion_interaction: CompletionInteraction::Insert,
        },
    );

    assert_eq!(menu.name(), "custom_menu");
}

/// niubash#832: every completion style's menu raises the shared
/// menu_open flag while it is active — the hinter stand-down used
/// to reach only the cycle and column menus, so the GNU / Ide /
/// List / Inline menus painted under the ghost text (and Right
/// accepted the ghost instead of navigating the grid).
#[test]
fn issue832_every_completion_style_raises_the_menu_open_flag() {
    use std::sync::atomic::Ordering;
    for style in [
        CompletionStyle::Gnu,
        CompletionStyle::Ide,
        CompletionStyle::Column,
        CompletionStyle::List,
        CompletionStyle::Inline,
    ] {
        for interaction in [CompletionInteraction::Insert, CompletionInteraction::Select] {
            let flag = Arc::new(AtomicBool::new(false));
            let config = MenuConfig {
                completion_page_size: 10,
                history_page_size: 7,
                max_entry_lines: 3,
                completion_style: style,
                completion_interaction: interaction,
            };
            let mut menu =
                configured_completion_menu(COMPLETION_MENU, config, "", flag.clone(), None);
            assert!(
                !flag.load(Ordering::Relaxed),
                "{style:?}/{interaction:?}: the flag must start down"
            );
            menu.menu_event(ruline::MenuEvent::Activate(false));
            assert!(
                menu.is_active(),
                "{style:?}/{interaction:?}: the menu must be active"
            );
            assert!(
                flag.load(Ordering::Relaxed),
                "{style:?}/{interaction:?}: an open menu must raise the flag"
            );
            menu.menu_event(ruline::MenuEvent::Deactivate);
            assert!(
                !flag.load(Ordering::Relaxed),
                "{style:?}/{interaction:?}: the flag must fall with the menu"
            );
        }
    }
}

#[test]
fn completion_menu_passes_full_buffer_not_only_difference() {
    // When FromStr calls configure the completion-list menu, only_buffer_difference
    // must be false so that the completer sees the entire input line including the
    // command word and any text before the cursor. Otherwise `cd repo<Tab>` would
    // only get `repo` (and worse, `cmak<Tab>` after menu activation would only get
    // `k`, producing irrelevant PATH suggestions like `kill` or `klist`).
    let completion_menu = configured_list_menu(COMPLETION_MENU, 10, MenuConfig::default());
    assert_eq!(completion_menu.name(), COMPLETION_MENU);
}

#[test]
fn history_menu_uses_full_buffer_for_search() {
    let history_menu = configured_list_menu(HISTORY_MENU, 7, MenuConfig::default());
    assert_eq!(history_menu.name(), HISTORY_MENU);
}

#[test]
fn repl_input_complete_tracks_if_blocks() {
    // GAP-9 (niubash#863): re-pointed at the engine's
    // completeness face (`Session::needs_more_input`) read
    // through a live shell; assertions unchanged from the
    // retired host scanner's pin set.
    let shell = crate::shell::Shell::new().unwrap();
    let complete = |input: &str| !shell.session().needs_more_input(input);
    assert!(!complete("if [ $HTTP_CODE -eq 200 ]; then"));
    assert!(!complete("if [ $HTTP_CODE -eq 200 ]; then\n  echo OK"));
    assert!(complete("if [ $HTTP_CODE -eq 200 ]; then\n  echo OK\nfi"));
    assert!(complete("if [ $HTTP_CODE -eq 200 ]; then echo OK; fi"));
}

#[test]
fn repl_input_complete_tracks_loop_and_case_blocks() {
    // GAP-9 (niubash#863): re-pointed at the engine's
    // completeness face (`Session::needs_more_input`) read
    // through a live shell; assertions unchanged from the
    // retired host scanner's pin set.
    let shell = crate::shell::Shell::new().unwrap();
    let complete = |input: &str| !shell.session().needs_more_input(input);
    assert!(!complete("for item in a b; do"));
    assert!(complete("for item in a b; do\n  echo $item\ndone"));

    assert!(complete("for ((i=0; i<height; i++)); do\n  echo $i\ndone"));
    assert!(!complete("for ((i=0; i<height; i++); do\n  echo $i\ndone"));

    assert!(!complete("while true; do"));
    assert!(complete("while true; do\n  break\ndone"));

    assert!(!complete("case $x in"));
    assert!(complete(
        "case $x in\n  a) echo A ;;\n  *) echo other ;;\nesac"
    ));
}

#[test]
fn repl_input_complete_tracks_functions_and_brace_groups() {
    // GAP-9 (niubash#863): re-pointed at the engine's
    // completeness face (`Session::needs_more_input`) read
    // through a live shell; assertions unchanged from the
    // retired host scanner's pin set.
    let shell = crate::shell::Shell::new().unwrap();
    let complete = |input: &str| !shell.session().needs_more_input(input);
    assert!(!complete("hello()"));
    assert!(!complete("hello() {"));
    assert!(complete("hello() {\n  echo hi\n}"));
    assert!(complete("{ echo hi; }"));
}

#[test]
fn repl_validator_holds_incomplete_input_in_the_buffer() {
    // Enter on an unfinished command must not submit: the validator keeps
    // the buffer open so multi-line input stays editable (arrows work
    // across lines) until the last line completes it.
    // GAP-9 (niubash#863): the validator carries the editor
    // shell handle and reads the engine's completeness face.
    let shell = std::rc::Rc::new(std::cell::RefCell::new(crate::shell::Shell::new().unwrap()));
    let validator = ReplValidator::new(shell);
    assert!(matches!(
        validator.validate("echo \"unterminated"),
        ValidationResult::Incomplete
    ));
    assert!(matches!(
        validator.validate("echo one \\"),
        ValidationResult::Incomplete
    ));
    assert!(matches!(
        validator.validate("if true; then"),
        ValidationResult::Incomplete
    ));
    assert!(matches!(
        validator.validate("echo done"),
        ValidationResult::Complete
    ));
    assert!(matches!(
        validator.validate("echo one \\\n  two"),
        ValidationResult::Complete
    ));
}

#[test]
fn repl_input_complete_tracks_quotes_and_list_continuations() {
    // GAP-9 (niubash#863): re-pointed at the engine's
    // completeness face (`Session::needs_more_input`) read
    // through a live shell; assertions unchanged from the
    // retired host scanner's pin set.
    let shell = crate::shell::Shell::new().unwrap();
    let complete = |input: &str| !shell.session().needs_more_input(input);
    assert!(!complete("echo \"unterminated"));
    assert!(complete("echo \"terminated\""));
    assert!(!complete("echo one |"));
    assert!(complete("echo one |\n  grep one"));
    assert!(!complete("echo one \\"));
    assert!(complete("echo one \\\n  two"));
}

#[test]
fn repl_input_complete_tracks_heredoc_delimiters() {
    // GAP-9 (niubash#863): re-pointed at the engine's
    // completeness face (`Session::needs_more_input`) read
    // through a live shell; assertions unchanged from the
    // retired host scanner's pin set.
    let shell = crate::shell::Shell::new().unwrap();
    let complete = |input: &str| !shell.session().needs_more_input(input);
    // The engine treats a lone << operator line as an unterminated
    // here-doc body (bash parse.y gather_here_documents pulls the body
    // from the input stream before executing), so the REPL must keep
    // reading instead of submitting the line alone.
    assert!(!complete("cat > out.txt <<'EOF'"));
    assert!(!complete("cat > out.txt <<\"EOF\""));
    assert!(!complete("cat > out.txt <<EOF"));
    assert!(!complete("cat > out.txt <<-EOF"));
    assert!(!complete("cat <<A <<'B'\nA-body\nA"));
    assert!(complete("cat > out.txt <<'EOF'\nbody A\nEOF"));
    assert!(complete("cat > out.txt <<EOF\nbody A\nEOF"));
    // A << inside quotes is not a here-doc operator.
    assert!(complete("echo \"<<EOF\""));
}

#[test]
fn repl_input_complete_ignores_heredoc_body_syntax() {
    // GAP-9 (niubash#863): re-pointed at the engine's
    // completeness face (`Session::needs_more_input`) read
    // through a live shell; assertions unchanged from the
    // retired host scanner's pin set.
    let shell = crate::shell::Shell::new().unwrap();
    let complete = |input: &str| !shell.session().needs_more_input(input);
    // Block keywords inside a here-doc body are opaque data (git-summary's
    // usage() body contains `... repos; if omitted, ...`, which used to
    // push a phantom `fi` block and wedge the REPL in continuation mode).
    assert!(complete("f() {\ncat <<EOF\nx; if y\nEOF\n}"));
    assert!(complete("cat <<EOF\nx; if y\nEOF"));
    assert!(complete("cat <<'EOF'\nbody with \"quotes && (parens)\nEOF"));
    // <<- strips leading tabs from the delimiter line only.
    assert!(complete("cat <<-EOF\n\tindented; if x\n\tEOF"));
    // Sequential multi-heredoc gathering.
    assert!(complete("cat <<E1 <<E2\nA; if a\nB; fi b\nE1\nE2"));
    // A here-string is not a heredoc; its payload stays code.
    assert!(!complete("cat <<< \"unterminated"));
    // Unterminated bodies still keep the REPL reading.
    assert!(!complete("cat <<EOF\nnever closed"));
    // A delimiter line with trailing text is body data, not a delimiter.
    assert!(!complete("cat <<EOF\nbody\nEOF trailing\nmore"));
}

#[test]
fn repl_input_complete_ignores_shell_comments() {
    // GAP-9 (niubash#863): re-pointed at the engine's
    // completeness face (`Session::needs_more_input`) read
    // through a live shell; assertions unchanged from the
    // retired host scanner's pin set.
    let shell = crate::shell::Shell::new().unwrap();
    let complete = |input: &str| !shell.session().needs_more_input(input);
    assert!(complete("# 11. 条件判断 (if)"));
    assert!(complete("# case/esac/function() are comments"));
    assert!(complete("# 11. 条件判断 (if)\nprintf \"ok\\n\""));
    assert!(complete("echo foo#bar"));
    assert!(complete("echo foo # if (comment)"));
    assert!(!complete("if true; then\n  # fi in comment"));
    assert!(complete("if true; then\n  # fi in comment\n  echo ok\nfi"));
}

/// NEW with the GAP-9 host migration (captain adjudication
/// Q-C): the posix delta is a deliberate behavior delta of
/// this GAP. Completeness is now derived in the session's
/// posix mode — the mode of the reader that will consume the
/// line. Inside "${...}", a `'` opens a quote in default
/// mode (more input) and is literal in posix mode
/// (complete); the retired host scanner was posix-blind and
/// answered the default-mode verdict under both modes.
#[test]
fn repl_input_complete_posix_arm_quote_inside_dollar_brace() {
    let mut shell = crate::shell::Shell::new().unwrap();
    assert!(shell.session().needs_more_input("echo \"${x'}\""));
    assert!(shell.execute_script("set -o posix").is_ok());
    assert!(!shell.session().needs_more_input("echo \"${x'}\""));
}

#[test]
fn vi_keybindings_keep_ctrl_r_history_search_and_tab_completion() {
    let mut insert = default_vi_insert_keybindings();
    let mut normal = default_vi_normal_keybindings();
    add_menu_keybindings(&mut insert, CompletionInteraction::Insert);
    add_menu_keybindings(&mut normal, CompletionInteraction::Insert);

    for keybindings in [insert, normal] {
        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('r')),
            Some(ReedlineEvent::SearchHistory)
        );
        assert!(matches!(
            keybindings.find_binding(KeyModifiers::NONE, KeyCode::Tab),
            Some(ReedlineEvent::UntilFound(_))
        ));
    }
}

#[cfg(not(target_os = "android"))]
#[test]
fn default_keybindings_keep_ctrl_c_as_interrupt_and_add_ctrl_v_paste() {
    let mut emacs = default_emacs_keybindings();
    add_system_clipboard_keybindings(&mut emacs);
    assert_eq!(
        emacs.find_binding(KeyModifiers::CONTROL, KeyCode::Char('c')),
        Some(ReedlineEvent::CtrlC)
    );
    assert_eq!(
        emacs.find_binding(KeyModifiers::CONTROL, KeyCode::Char('v')),
        Some(ReedlineEvent::Edit(vec![EditCommand::PasteSystem]))
    );
}

#[cfg(not(target_os = "android"))]
#[test]
fn vi_insert_keybindings_add_ctrl_v_paste() {
    let mut insert = default_vi_insert_keybindings();
    add_system_clipboard_keybindings(&mut insert);
    assert_eq!(
        insert.find_binding(KeyModifiers::CONTROL, KeyCode::Char('v')),
        Some(ReedlineEvent::Edit(vec![EditCommand::PasteSystem]))
    );
}

/// niubash#132: the system-clipboard paste binding must be registered
/// in every keymap set `build_edit_mode` ships — Emacs, Vi insert and
/// Vi normal — not just the two sets the original fix's tests sampled.
#[cfg(not(target_os = "android"))]
#[test]
fn issue132_system_clipboard_paste_bound_in_all_keymap_sets() {
    let mut emacs = default_emacs_keybindings();
    let mut vi_insert = default_vi_insert_keybindings();
    let mut vi_normal = default_vi_normal_keybindings();
    add_system_clipboard_keybindings(&mut emacs);
    add_system_clipboard_keybindings(&mut vi_insert);
    add_system_clipboard_keybindings(&mut vi_normal);
    for keybindings in [emacs, vi_insert, vi_normal] {
        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('v')),
            Some(ReedlineEvent::Edit(vec![EditCommand::PasteSystem]))
        );
    }
}

#[test]
fn native_widget_preset_adds_autosuggest_accept_binding() {
    let mut keybindings = default_emacs_keybindings();
    let config = NativeWidgetConfig {
        enabled: true,
        presets: vec!["autosuggestions".to_string()],
        import_bindkeys: false,
    };

    add_native_widget_keybindings(&mut keybindings, NativeKeymapTarget::Emacs, &config, &[]);

    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char(' ')),
        Some(ReedlineEvent::HistoryHintComplete)
    );
}

#[test]
fn native_widget_imports_recognized_bindkey_widgets() {
    let mut keybindings = default_emacs_keybindings();
    let config = NativeWidgetConfig {
        enabled: true,
        presets: Vec::new(),
        import_bindkeys: true,
    };
    let bindings = vec![native_widget_binding("^ ", None, "autosuggest-accept")];

    add_bundle_widget_keybindings(
        &mut keybindings,
        NativeKeymapTarget::Emacs,
        &config,
        &bindings,
    );

    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char(' ')),
        Some(ReedlineEvent::HistoryHintComplete)
    );
}

#[test]
fn native_widget_imports_named_bundle_key_syntax() {
    let mut keybindings = default_emacs_keybindings();
    let config = NativeWidgetConfig {
        enabled: true,
        presets: Vec::new(),
        import_bindkeys: true,
    };
    let bindings = vec![
        native_widget_binding("Ctrl+A", Some("emacs"), "beginning-of-line"),
        native_widget_binding("Alt+B", Some("emacs"), "backward-word"),
        native_widget_binding("Shift+Tab", Some("emacs"), "menu-previous"),
    ];

    add_bundle_widget_keybindings(
        &mut keybindings,
        NativeKeymapTarget::Emacs,
        &config,
        &bindings,
    );

    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('a')),
        Some(edit_event(EditCommand::MoveToLineStart { select: false }))
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('b')),
        Some(edit_event(EditCommand::MoveWordLeft { select: false }))
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::SHIFT, KeyCode::BackTab),
        Some(ReedlineEvent::MenuPrevious)
    );
}

#[test]
fn native_widget_bindkeys_respect_vi_keymaps() {
    let mut insert = default_vi_insert_keybindings();
    let mut normal = default_vi_normal_keybindings();
    let config = NativeWidgetConfig {
        enabled: true,
        presets: Vec::new(),
        import_bindkeys: true,
    };
    let bindings = vec![native_widget_binding(
        "^F",
        Some("viins"),
        "autosuggest-accept",
    )];

    add_bundle_widget_keybindings(
        &mut insert,
        NativeKeymapTarget::ViInsert,
        &config,
        &bindings,
    );
    add_bundle_widget_keybindings(
        &mut normal,
        NativeKeymapTarget::ViNormal,
        &config,
        &bindings,
    );

    assert_eq!(
        insert.find_binding(KeyModifiers::CONTROL, KeyCode::Char('f')),
        Some(ReedlineEvent::HistoryHintComplete)
    );
    assert_ne!(
        normal.find_binding(KeyModifiers::CONTROL, KeyCode::Char('f')),
        Some(ReedlineEvent::HistoryHintComplete)
    );
}

#[test]
fn native_widget_maps_history_substring_arrows_to_history_navigation() {
    let mut keybindings = default_emacs_keybindings();
    let config = NativeWidgetConfig {
        enabled: true,
        presets: Vec::new(),
        import_bindkeys: true,
    };
    let bindings = vec![
        native_widget_binding("^[[A", None, "history-substring-search-up"),
        native_widget_binding("^[[B", None, "history-substring-search-down"),
    ];

    add_bundle_widget_keybindings(
        &mut keybindings,
        NativeKeymapTarget::Emacs,
        &config,
        &bindings,
    );

    // The substring-search widgets now deliver the real GNU search
    // (`HistorySearch`, anchored off): an empty buffer still walks
    // history like Up/Down did, a typed prefix filters it.
    assert_eq!(
        keybindings.find_binding(KeyModifiers::NONE, KeyCode::Up),
        Some(ReedlineEvent::HistorySearch {
            direction: Direction::Backward,
            anchored: false,
        })
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::NONE, KeyCode::Down),
        Some(ReedlineEvent::HistorySearch {
            direction: Direction::Forward,
            anchored: false,
        })
    );
}

#[test]
fn native_widget_maps_standard_editor_widgets_to_reedline_events() {
    let mut keybindings = default_emacs_keybindings();
    let config = NativeWidgetConfig {
        enabled: true,
        presets: Vec::new(),
        import_bindkeys: true,
    };
    let bindings = vec![
        native_widget_binding("^A", None, "beginning-of-line"),
        native_widget_binding("^E", None, "end-of-line"),
        native_widget_binding("^[b", None, "backward-word"),
        native_widget_binding("\\ef", None, "forward-word"),
        native_widget_binding("^K", None, "kill-line"),
        native_widget_binding("^L", None, "clear-screen"),
        native_widget_binding("^M", None, "accept-line"),
        native_widget_binding("^I", None, "expand-or-complete"),
    ];

    add_bundle_widget_keybindings(
        &mut keybindings,
        NativeKeymapTarget::Emacs,
        &config,
        &bindings,
    );

    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('a')),
        Some(edit_event(EditCommand::MoveToLineStart { select: false }))
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('e')),
        Some(edit_event(EditCommand::MoveToLineEnd { select: false }))
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('b')),
        Some(edit_event(EditCommand::MoveWordLeft { select: false }))
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('f')),
        Some(edit_event(EditCommand::MoveWordRight { select: false }))
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('k')),
        Some(edit_event(EditCommand::CutToLineEnd))
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('l')),
        Some(ReedlineEvent::ClearScreen)
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::NONE, KeyCode::Enter),
        Some(ReedlineEvent::Enter)
    );
    assert!(matches!(
        keybindings.find_binding(KeyModifiers::NONE, KeyCode::Tab),
        Some(ReedlineEvent::UntilFound(_))
    ));
}

#[test]
fn native_widget_maps_bash_history_navigation_aliases() {
    // GNU's real history-search widgets deliver the `HistorySearch`
    // machine — anchored for `history-search-*`, substring for
    // `history-substring-search-*` — instead of plain traversal.
    assert_eq!(
        native_widget_event("history-search-backward"),
        Some(ReedlineEvent::HistorySearch {
            direction: Direction::Backward,
            anchored: true,
        })
    );
    assert_eq!(
        native_widget_event("history-search-forward"),
        Some(ReedlineEvent::HistorySearch {
            direction: Direction::Forward,
            anchored: true,
        })
    );
    assert_eq!(
        native_widget_event("history-substring-search-up"),
        Some(ReedlineEvent::HistorySearch {
            direction: Direction::Backward,
            anchored: false,
        })
    );
    assert_eq!(
        native_widget_event("history-substring-search-down"),
        Some(ReedlineEvent::HistorySearch {
            direction: Direction::Forward,
            anchored: false,
        })
    );
    // The plain traversal spellings keep `Up`/`Down`.
    for widget in ["up-line-or-history", "previous-history"] {
        assert_eq!(native_widget_event(widget), Some(ReedlineEvent::Up));
    }
    for widget in ["down-line-or-history", "next-history"] {
        assert_eq!(native_widget_event(widget), Some(ReedlineEvent::Down));
    }
}

/// The GNU meta-keymap completion commands that the pinned editor's
/// own defaults do not carry are installed by the host baseline, not
/// only by a `bind` at startup: M-* (insert-completions) has no
/// engine-registry entry on a fresh shell, so without this table the
/// key fell through and M-* was a no-op. M-g rides the readline host
/// channel (glob-complete-word → Session::glob_filename). M-? and M-=
/// (possible-completions) are list-only — the GNU menu distinguishes
/// the engine's PossibleCompletions activation from a TAB and leaves
/// the line untouched.
#[test]
fn gnu_default_command_bindings_install_meta_completion_keys() {
    let mut keybindings = default_emacs_keybindings();
    add_gnu_command_default_keybindings(&mut keybindings, NativeKeymapTarget::Emacs);
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('*')),
        Some(ReedlineEvent::InsertCompletions)
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('?')),
        Some(ReedlineEvent::PossibleCompletions)
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('=')),
        Some(ReedlineEvent::PossibleCompletions)
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('g')),
        Some(ReedlineEvent::ExecuteHostCommand(format!(
            "{}glob-complete-word",
            READLINE_HOST_COMMAND_PREFIX
        )))
    );
}

/// The residue of GNU's default bind table that the host still
/// cannot deliver, per group. This is a **shrink-only** pin:
/// mapping one of these names (or teaching `parse_key_sequence`
/// one of the terminal spellings) must delete its entry here, so
/// the list doubles as the parity burn-down. Adding an entry is a
/// regression unless a new GNU table row arrived with it.
///
/// Groups:
/// - `forward-search-history` (`\C-s`): the editor has
///   `ReedlineEvent::SearchHistory` for reverse incremental search
///   only; direction-aware incremental search still needs a ruline
///   event (see the issue).
///
/// Delivered in this batch and removed from the list:
/// `glob-complete-word` (`\eg`) through the engine's
/// `Session::glob_filename` and the host readline channel;
/// `complete-hostname` (`\e@`) from `/etc/hosts` plus the local
/// hostname; `complete-username` (`\e~`) from `/etc/passwd`; and
/// `complete-into-braces` (`\e{`) via the bracecomp.c port.
///
/// Delivered in earlier batches: `abort` (`\C-g`) as a host command
/// that dings without touching the line; `history-expand-line`
/// (`\e^`) on the same channel; and `do-lowercase-version`
/// (`\eA`–`\eN`, `\eP`–`\eZ`) at dispatch time (the editor
/// lowercases modified keys, and the chord layer folds an
/// ESC-prefixed uppercase partner).
///
/// The CSI modified-arrow/Delete spellings (`\e[1;3C`, `\e[1;5C`,
/// `\e[5C`, `\e[3;5~`, ...) are delivered: `parse_key_sequence`
/// maps them to the same KeyCode+modifier chords the terminal
/// layer sends.
/// GNU default spellings the editor consumes before key dispatch:
/// reedline's bracketed-paste envelope turns `\e[200~`…`\e[201~`
/// into paste data (`Reedline::use_bracketed_paste`; the raw CSI
/// sequence never reaches a keymap), so it is not a binding and
/// must not be faked as one. The gate below still requires the
/// bridge to *report* it, then excludes exactly this list.
const EDITOR_CONSUMED_GNU_DEFAULTS: &[&str] = &["\\e[200~"];

/// niubash#731 batch 2: empty — `\C-s` was the last documented
/// gap; `forward-search-history` now delivers through ruline's
/// direction-aware isearch.
const KNOWN_UNMAPPED_GNU_DEFAULTS: &[&str] = &[];

/// niubash#768: identity pin for the engine table the gate below
/// mirrors. The table is owned by rubash
/// (`DEFAULT_FUNCTION_BINDINGS`) and niu CI builds against rubash
/// master at run time (`.github/workflows/ci.yml` clones the
/// sibling checkout when the job starts), so a rubash table
/// expansion reaches niu CI the moment it merges — ahead of the
/// bridge arms that deliver the new names. In that window the
/// mirror assert failed wholesale on every niu PR (docs-only
/// #762 twice in a row, #757, #760, #764), which read as a flaky
/// test; it was a true positive with the wrong attribution.
/// There is no shared state to race on this path: the bridge is
/// pure functions over this const table and a per-call keymap,
/// and the failing subsets matched, name for name, the bridge
/// arms each branch's base predated. This pin fails FIRST in a
/// drift window and names the drift; when it holds, a failure of
/// the mirror assert is a bridge regression in this repo. Update
/// the pin in the same change that delivers (or retires) bridge
/// arms for a changed table — never to silence a red.
const ENGINE_BIND_TABLE_ROWS: usize = 403;
const ENGINE_BIND_TABLE_FUNCTION_NAMES: &[&str] = &[
    "abort",
    "accept-line",
    "backward-char",
    "backward-delete-char",
    "backward-kill-line",
    "backward-kill-word",
    "backward-word",
    "beginning-of-history",
    "beginning-of-line",
    "bracketed-paste-begin",
    "call-last-kbd-macro",
    "capitalize-word",
    "character-search",
    "character-search-backward",
    "clear-display",
    "clear-screen",
    "complete",
    "complete-command",
    "complete-filename",
    "complete-hostname",
    "complete-into-braces",
    "complete-username",
    "complete-variable",
    "delete-char",
    "delete-horizontal-space",
    "digit-argument",
    "display-shell-version",
    "do-lowercase-version",
    "downcase-word",
    "dynamic-complete-history",
    "edit-and-execute-command",
    "end-kbd-macro",
    "end-of-history",
    "end-of-line",
    "exchange-point-and-mark",
    "execute-named-command",
    "forward-char",
    "forward-search-history",
    "forward-word",
    "glob-complete-word",
    "glob-expand-word",
    "glob-list-expansions",
    "history-expand-line",
    "insert-comment",
    "insert-completions",
    "insert-last-argument",
    "kill-line",
    "kill-word",
    "next-history",
    "non-incremental-forward-search-history",
    "non-incremental-reverse-search-history",
    "operate-and-get-next",
    "possible-command-completions",
    "possible-completions",
    "possible-filename-completions",
    "possible-hostname-completions",
    "possible-username-completions",
    "possible-variable-completions",
    "previous-history",
    "quoted-insert",
    "re-read-init-file",
    "reverse-search-history",
    "revert-line",
    "self-insert",
    "set-mark",
    "shell-backward-word",
    "shell-expand-line",
    "shell-forward-word",
    "shell-kill-word",
    "shell-transpose-words",
    "spell-correct-word",
    "start-kbd-macro",
    "tilde-expand",
    "transpose-chars",
    "transpose-words",
    "undo",
    "unix-line-discard",
    "unix-word-rubout",
    "upcase-word",
    "yank",
    "yank-last-arg",
    "yank-nth-arg",
    "yank-pop",
];

/// niubash#630 gap list: the **whole GNU default bind table** must
/// mirror. rust line: the engine's `DEFAULT_FUNCTION_BINDINGS` (read
/// through `rubash::api::bind`) is the table `bind -p` prints for a
/// fresh bash 5.3, so feeding it through the bridge is the
/// compatibility gate for "GNU habits as the default".
///
/// Everything deliverable must land — Home/End/Delete spellings,
/// `\C-r` reverse-search, `\C-t` transpose, the PgUp/PgDn history
/// jumps, and this batch's `\e&`/`\e~`/`\ex` host commands. The
/// entries in [`KNOWN_UNMAPPED_GNU_DEFAULTS`] are the documented,
/// grouped residue; any *new* unmapped key is a regression.
#[test]
fn gnu_default_bind_table_mirrors_except_known_gaps() {
    let entries: Vec<rubash::api::BindEntryView> = rubash::api::bind::DEFAULT_FUNCTION_BINDINGS
        .iter()
        .map(|(keyseq, name)| rubash::api::BindEntryView {
            keyseq: (*keyseq).to_string(),
            bytes: decode_keyseq_bytes(keyseq).unwrap_or_default(),
            kind: rubash::api::BindKindView::Function {
                name: (*name).to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        })
        .collect();

    // niubash#768: table-identity gate (see the pin above). Runs
    // before the mirror so an engine-table drift window reports
    // as drift, not as a wholesale bridge collapse.
    assert_eq!(
        entries.len(),
        ENGINE_BIND_TABLE_ROWS,
        "engine bind table row count drifted from the pin: rubash's \
         DEFAULT_FUNCTION_BINDINGS changed — deliver the new rows in \
         the bridge (or retire dead arms) and update \
         ENGINE_BIND_TABLE_ROWS / ENGINE_BIND_TABLE_FUNCTION_NAMES \
         in the same change"
    );
    let mut table_names: Vec<&str> = entries
        .iter()
        .map(|entry| match &entry.kind {
            rubash::api::BindKindView::Function { name } => name.as_str(),
            _ => unreachable!("this gate feeds function entries only"),
        })
        .collect();
    table_names.sort_unstable();
    table_names.dedup();
    assert_eq!(
        table_names.as_slice(),
        ENGINE_BIND_TABLE_FUNCTION_NAMES,
        "engine bind table function set drifted from the pin: rubash's \
         DEFAULT_FUNCTION_BINDINGS changed — deliver the new names in \
         the bridge (or retire dead arms) and update \
         ENGINE_BIND_TABLE_ROWS / ENGINE_BIND_TABLE_FUNCTION_NAMES \
         in the same change"
    );

    let mut keybindings = default_emacs_keybindings();
    let unusable =
        add_engine_bind_keybindings(&mut keybindings, NativeKeymapTarget::Emacs, &entries);
    let all_unmapped: Vec<String> = unusable.into_iter().map(|bind| bind.keyseq).collect();
    // The bracketed-paste marker is genuinely unconsumed by the
    // keymap — the editor's paste envelope owns it. Pin that
    // exclusion too, so it cannot silently grow or vanish.
    let mut editor_consumed: Vec<String> = all_unmapped
        .iter()
        .filter(|keyseq| EDITOR_CONSUMED_GNU_DEFAULTS.contains(&keyseq.as_str()))
        .cloned()
        .collect();
    editor_consumed.sort();
    assert_eq!(
        editor_consumed,
        vec!["\\e[200~".to_string()],
        "only the editor-consumed bracketed-paste marker may leave the keymap"
    );
    let mut unmapped: Vec<String> = all_unmapped
        .into_iter()
        .filter(|keyseq| !EDITOR_CONSUMED_GNU_DEFAULTS.contains(&keyseq.as_str()))
        .collect();
    unmapped.sort();
    let expected: Vec<String> = KNOWN_UNMAPPED_GNU_DEFAULTS
        .iter()
        .map(|keyseq| (*keyseq).to_string())
        .collect();
    assert_eq!(
        unmapped, expected,
        "GNU default table must mirror except the documented gaps"
    );

    // Spot-check the terminal spellings that used to be rejected: the
    // action, not just "no warning".
    assert_eq!(
        keybindings.find_binding(KeyModifiers::NONE, KeyCode::Home),
        Some(edit_event(EditCommand::MoveToLineStart { select: false }))
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::NONE, KeyCode::End),
        Some(edit_event(EditCommand::MoveToLineEnd { select: false }))
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::NONE, KeyCode::Delete),
        Some(edit_event(EditCommand::Delete))
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('r')),
        Some(ReedlineEvent::SearchHistory)
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('t')),
        Some(edit_event(EditCommand::SwapGraphemes))
    );
    let host = |name: &str| {
        Some(ReedlineEvent::ExecuteHostCommand(format!(
            "{}{}",
            READLINE_HOST_COMMAND_PREFIX, name
        )))
    };
    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('g')),
        host("abort")
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('^')),
        host("history-expand-line")
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('!')),
        host("complete-command")
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('$')),
        host("complete-variable")
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('/')),
        host("complete-filename")
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('@')),
        host("complete-hostname")
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('~')),
        host("complete-username")
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('{')),
        host("complete-into-braces")
    );
    // do-lowercase-version installs no flat binding: Meta-A stays
    // unbound while Meta-B keeps its own command (the default
    // table lists \eB before \eF, so a flat insert would have
    // overwritten this).
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('a')),
        None
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('b')),
        Some(edit_event(EditCommand::MoveWordLeft { select: false }))
    );
}

/// GNU `do-lowercase-version` (text.c:1179, dispatched at
/// readline.c:916-922) is a dispatch rule, not a bindable command:
/// the bridge must leave the lowercase Meta slots alone, and the
/// ESC-meta layer must fold an uppercase partner to the lowercase
/// Meta key. This is what the 25 `\eA`–`\eN`/`\eP`–`\eZ` default
/// rows deliver.
#[test]
fn gnu_uppercase_meta_keys_fall_back_to_lowercase_commands() {
    use crossterm29::event::{Event, KeyEvent};
    let inner = Emacs::new(default_emacs_keybindings());
    // The real ALT binding set for the letters this test presses.
    let alt: HashSet<KeyCode> = [KeyCode::Char('b'), KeyCode::Char('f')]
        .into_iter()
        .collect();
    let partner = Event::Key(KeyEvent::new(KeyCode::Char('B'), KeyModifiers::NONE));
    let lookahead: Lookahead = Box::new(move |_| Some(partner.clone()));
    let mut mode = ChordEditMode::new(
        Box::new(inner),
        Vec::new(),
        alt,
        Some(lookahead),
        TEST_KEYSEQ_TIMEOUT,
    );
    assert_eq!(
        mode.parse_event(chord_test_key(KeyCode::Esc, KeyModifiers::NONE)),
        edit_event(EditCommand::MoveWordLeft { select: false }),
        "ESC B must dispatch Meta-b (backward-word), not insert B"
    );

    // A lowercase form with no ALT binding is not synthesized: GNU
    // keeps the unbound Meta key (and dings).
    assert_eq!(meta_fallback_key(KeyCode::Char('A'), &HashSet::new()), None);
    assert_eq!(
        meta_fallback_key(KeyCode::Char('B'), &HashSet::from([KeyCode::Char('b')])),
        Some(KeyCode::Char('b'))
    );
    // Non-letters pass through unchanged when ALT-bound.
    assert_eq!(
        meta_fallback_key(KeyCode::Right, &HashSet::from([KeyCode::Right])),
        Some(KeyCode::Right)
    );
}

/// niubash#630 gap list: GNU readline functions the editor can already
/// deliver must mirror when a user re-binds them in an rc file. Before
/// this, `bind '"\C-t": transpose-chars'` (and the word-case pair, and
/// `unix-word-rubout`) landed in the unknown-widget sentinel and were
/// reported as "function is not in the host's deliverable set".
#[test]
fn native_widget_maps_deliverable_gnu_readline_names() {
    assert_eq!(
        native_widget_event("transpose-chars"),
        Some(edit_event(EditCommand::SwapGraphemes))
    );
    assert_eq!(
        native_widget_event("upcase-word"),
        Some(edit_event(EditCommand::UppercaseWord))
    );
    assert_eq!(
        native_widget_event("downcase-word"),
        Some(edit_event(EditCommand::LowercaseWord))
    );
    assert_eq!(
        native_widget_event("unix-word-rubout"),
        Some(edit_event(EditCommand::CutWordLeft))
    );
    // `complete` shares the TAB completion event (menu first, then the
    // editor's own completion), never the host-command sentinel.
    match native_widget_event("complete") {
        Some(ReedlineEvent::UntilFound(events)) => {
            assert!(matches!(events.first(), Some(ReedlineEvent::Menu(_))));
        }
        other => panic!("complete must map to the completion event, got {other:?}"),
    }
    // GNU's editing-mode toggles are session-level switches, delivered
    // as `SwitchMode` (the standby machine built by `build_line_editor`
    // accepts the target).
    assert_eq!(
        native_widget_event("vi-editing-mode"),
        Some(ReedlineEvent::SwitchMode(PromptEditMode::Vi(
            PromptViMode::Insert
        )))
    );
    assert_eq!(
        native_widget_event("emacs-editing-mode"),
        Some(ReedlineEvent::SwitchMode(PromptEditMode::Emacs))
    );

    // A genuinely undeliverable name still falls through to the
    // shell-function-widget sentinel (the bridge reports those).
    assert!(matches!(
        native_widget_event("no_such_readline_fn"),
        Some(ReedlineEvent::ExecuteHostCommand(_))
    ));
}

/// niubash#765: the dump commands and re-read-init-file are
/// readline functions performed by the host, so their names map
/// to the readline host-command sentinel — never to the
/// shell-function widget sentinel.
#[test]
fn issue765_readline_host_commands_use_readline_sentinel() {
    for name in [
        "dump-functions",
        "dump-macros",
        "dump-variables",
        "re-read-init-file",
    ] {
        assert_eq!(
            native_widget_event(name),
            Some(ReedlineEvent::ExecuteHostCommand(format!(
                "{}{}",
                READLINE_HOST_COMMAND_PREFIX, name
            ))),
            "{name} must ride the readline host channel"
        );
    }
}

/// This batch's GNU default functions ride the readline host
/// channel — never the shell-function widget sentinel. `abort`
/// (util.c rl_abort) and `history-expand-line` (bashline.c)
/// and the context-specific completion entry points all need the
/// live session/editor, so the host performs them.
#[test]
fn readline_burndown_host_commands_use_readline_sentinel() {
    for name in [
        "abort",
        "history-expand-line",
        "complete-command",
        "complete-variable",
        "complete-filename",
        "complete-hostname",
        "complete-username",
        "complete-into-braces",
        "glob-complete-word",
    ] {
        assert_eq!(
            native_widget_event(name),
            Some(ReedlineEvent::ExecuteHostCommand(format!(
                "{}{}",
                READLINE_HOST_COMMAND_PREFIX, name
            ))),
            "{name} must ride the readline host channel"
        );
    }
    assert!(
        crate::readline_commands::HOST_COMMAND_NAMES.contains(&"abort"),
        "abort is a readline host command"
    );
    assert!(
        crate::readline_commands::funmap_names().contains(&"history-expand-line"),
        "the dump must list history-expand-line"
    );
}

/// niubash#765: the GNU default C-x C-r chord for
/// re-read-init-file joins the chord layer, and the dump lists
/// every funmap name in GNU's plain form.
#[test]
fn issue765_gnu_defaults_and_dump_lines() {
    let chords = gnu_default_chord_bindings();
    assert!(
        chords.iter().any(|chord| {
            chord.keys
                == vec![
                    (KeyModifiers::CONTROL, KeyCode::Char('x')),
                    (KeyModifiers::CONTROL, KeyCode::Char('r')),
                ]
        }),
        "C-x C-r must be a default chord"
    );

    // No user bindings: defaults only. The engine default table
    // carries several terminal spellings of beginning-of-line
    // (\C-a plus the Home terminfo sequences), and the dumper
    // caps a line at five seqs in table order — assert the claim,
    // not one full spelling, so a table growth upstream does not
    // break this pin.
    let lines = dump_function_lines(&[]);
    let beginning_of_line = lines
        .iter()
        .find(|line| line.starts_with("beginning-of-line can be found on "))
        .expect("beginning-of-line must be bound in the default table");
    assert!(
        beginning_of_line.contains("\"\\C-a\""),
        "the C-a default must be reported: {beginning_of_line}"
    );
    assert!(lines.contains(&"re-read-init-file can be found on \"\\C-x\\C-r\".".to_string()));
    assert!(lines.contains(&"dump-functions is not bound to any keys".to_string()));
    // Sorted like rl_funmap_names.
    let mut sorted = lines.clone();
    sorted.sort();
    assert_eq!(lines, sorted);

    // A user function binding joins its function's list, and a
    // macro rebind of a default seq retires the function claim.
    let entries = vec![
        rubash::api::BindEntryView {
            keyseq: "\\C-o".to_string(),
            bytes: decode_keyseq_bytes("\\C-o").unwrap_or_default(),
            kind: rubash::api::BindKindView::Function {
                name: "operate-and-get-next".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        },
        rubash::api::BindEntryView {
            keyseq: "\\C-a".to_string(),
            bytes: decode_keyseq_bytes("\\C-a").unwrap_or_default(),
            kind: rubash::api::BindKindView::Macro {
                text: "home".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        },
    ];
    let lines = dump_function_lines(&entries);
    assert!(lines.contains(&"operate-and-get-next can be found on \"\\C-o\".".to_string()));
    // The \C-a claim is retired; the other default spellings
    // remain (the table also carries \eOH/\e[H terminfo forms).
    let beginning_of_line = lines
        .iter()
        .find(|line| line.starts_with("beginning-of-line can be found on "))
        .expect("the other beginning-of-line defaults remain");
    assert!(
        !beginning_of_line.contains("\"\\C-a\""),
        "the macro rebind must retire the C-a claim: {beginning_of_line}"
    );

    // The GNU default spellings parse as single keys: plain
    // meta forms and the combined meta-control form.
    assert_eq!(
        parse_key_sequence("\\M-~"),
        Some((KeyModifiers::ALT, KeyCode::Char('~')))
    );
    assert_eq!(
        parse_key_sequence("\\M-\\C-e"),
        Some((
            KeyModifiers::CONTROL | KeyModifiers::ALT,
            KeyCode::Char('e')
        ))
    );
    assert_eq!(
        parse_key_sequence("\\M-\\C-i"),
        Some((
            KeyModifiers::CONTROL | KeyModifiers::ALT,
            KeyCode::Char('i')
        ))
    );
}

/// niubash#766: tilde-expand and execute-named-command map to
/// the readline host channel, and their GNU default keys land
/// in the emacs baseline now that the names are delivered.
/// insert-comment stays the #731 host composite.
#[test]
fn issue766_tilde_expand_and_execute_named_command_are_host_delivered() {
    for name in ["tilde-expand", "execute-named-command"] {
        assert_eq!(
            native_widget_event(name),
            Some(ReedlineEvent::ExecuteHostCommand(format!(
                "{}{}",
                READLINE_HOST_COMMAND_PREFIX, name
            ))),
            "{name} must ride the readline host channel"
        );
    }
    assert!(matches!(
        native_widget_event("insert-comment"),
        Some(ReedlineEvent::Multiple(_))
    ));

    // Seeded from the editor defaults, mirroring production
    // (`build_keymap_for_target` layers over the reedline defaults):
    // the C-g expectation below follows the editor's own table.
    let mut keybindings = ruline::default_emacs_keybindings();
    add_gnu_command_default_keybindings(&mut keybindings, NativeKeymapTarget::Emacs);
    let tilde_event =
        ReedlineEvent::ExecuteHostCommand(format!("{}tilde-expand", READLINE_HOST_COMMAND_PREFIX));
    // emacs_keymap.c binds both M-& and M-~ to rl_tilde_expand, but
    // bashline.c:565-569 replaces M-~ with bash_complete_username, so
    // only M-& keeps tilde-expand.
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('&')),
        Some(tilde_event)
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('x')),
        Some(ReedlineEvent::ExecuteHostCommand(format!(
            "{}execute-named-command",
            READLINE_HOST_COMMAND_PREFIX
        )))
    );
    // This batch's host commands are real default bindings, not
    // gate-only translations.
    let host = |name: &str| {
        ReedlineEvent::ExecuteHostCommand(format!("{}{}", READLINE_HOST_COMMAND_PREFIX, name))
    };
    // C-g follows the editor default (#811): with a native abort
    // default (ruline#15 shape, C-g bound to the editor's abort
    // event) the native binding survives; under older pins the
    // host-command override is the abort surface.
    if ruline::default_emacs_keybindings()
        .find_binding(KeyModifiers::CONTROL, KeyCode::Char('g'))
        .is_some_and(|event| event == ReedlineEvent::Esc)
    {
        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('g')),
            Some(ReedlineEvent::Esc)
        );
    } else {
        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('g')),
            Some(host("abort"))
        );
    }
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('^')),
        Some(host("history-expand-line"))
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('!')),
        Some(host("complete-command"))
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('$')),
        Some(host("complete-variable"))
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('/')),
        Some(host("complete-filename"))
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('@')),
        Some(host("complete-hostname"))
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('~')),
        Some(host("complete-username"))
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('{')),
        Some(host("complete-into-braces"))
    );

    // The vi target carries none of the emacs defaults.
    let mut vi = Keybindings::default();
    add_gnu_command_default_keybindings(&mut vi, NativeKeymapTarget::ViInsert);
    assert_eq!(vi.find_binding(KeyModifiers::ALT, KeyCode::Char('~')), None);
}

/// niubash#767: shell-expand-line and dynamic-complete-history
/// map to the readline host channel, and their GNU default keys
/// (M-C-e, M-TAB in both its spellings) bind in the emacs
/// baseline now that the names are delivered.
#[test]
fn issue767_shell_expand_and_history_complete_are_host_delivered() {
    for name in [
        "shell-expand-line",
        "shell-expand-and-requote-line",
        "dynamic-complete-history",
    ] {
        assert_eq!(
            native_widget_event(name),
            Some(ReedlineEvent::ExecuteHostCommand(format!(
                "{}{}",
                READLINE_HOST_COMMAND_PREFIX, name
            ))),
            "{name} must ride the readline host channel"
        );
    }

    let mut keybindings = Keybindings::default();
    add_gnu_command_default_keybindings(&mut keybindings, NativeKeymapTarget::Emacs);
    assert_eq!(
        keybindings.find_binding(
            KeyModifiers::CONTROL | KeyModifiers::ALT,
            KeyCode::Char('e')
        ),
        Some(ReedlineEvent::ExecuteHostCommand(format!(
            "{}shell-expand-line",
            READLINE_HOST_COMMAND_PREFIX
        )))
    );
    let history_event = ReedlineEvent::ExecuteHostCommand(format!(
        "{}dynamic-complete-history",
        READLINE_HOST_COMMAND_PREFIX
    ));
    assert_eq!(
        keybindings.find_binding(
            KeyModifiers::CONTROL | KeyModifiers::ALT,
            KeyCode::Char('i')
        ),
        Some(history_event.clone())
    );
    // The byte shape terminals actually send for Meta-TAB.
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Tab),
        Some(history_event)
    );
}

/// niubash#811: the GNU `abort` default binding is search-aware. When
/// the pinned editor delivers its abort natively for C-g (the
/// ruline#15 shape: the default emacs table binds the key to the
/// editor's abort event, so the engine's search dispatchers restore
/// the pre-search line — the T2 F3 face), the host layer must NOT
/// override it with the host-command channel: a host override
/// replaces the search abort with a plain bell and strands the
/// active search. Under older pins (C-g natively `Edit(Redo)`) the
/// host override is the only GNU abort surface those pins can
/// deliver, so it stays. The test reads the pinned editor's actual
/// default table and asserts the layer followed it. Under pin
/// 8351932 that was the override arm; since the ruline pin rose to
/// 92bbb10f (ruline#26 keymap parity, the ruline#15 shape) the
/// native arm is the live one. The composition mirrors production
/// (`build_keymap_for_target` layers the GNU defaults over the
/// editor's own default table), so the table is seeded from the
/// editor defaults rather than empty.
#[test]
fn issue811_c_g_abort_binding_follows_the_editor_default() {
    let native_abort = ruline::default_emacs_keybindings()
        .find_binding(KeyModifiers::CONTROL, KeyCode::Char('g'))
        .is_some_and(|event| event == ReedlineEvent::Esc);
    let mut keybindings = ruline::default_emacs_keybindings();
    add_gnu_command_default_keybindings(&mut keybindings, NativeKeymapTarget::Emacs);
    let bound = keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('g'));
    if native_abort {
        assert_eq!(
            bound,
            Some(ReedlineEvent::Esc),
            "a native abort default must survive the host layer"
        );
    } else {
        assert_eq!(
            bound,
            Some(ReedlineEvent::ExecuteHostCommand(format!(
                "{}abort",
                READLINE_HOST_COMMAND_PREFIX
            ))),
            "without a native abort default the host override is the GNU surface"
        );
    }
}

/// Second niubash#630 batch: readline functions deliverable only since
/// the reedline fork gained `Suspend`/`QuotedInsert`/`OverwriteMode`/
/// `CharSearch`/the yank-arg pair/`OperateAndGetNext`/the kbd-macro
/// trio/the numeric-argument events/`ClearScrollback`/`OpenEditor` and
/// the `EditCommand` additions (`YankPop`, `SwapWords`,
/// `CapitalizeWord`, `ExchangePointAndMark`, `RevertLine`,
/// `CutFilenameLeft`, `DeleteHorizontalSpace`). Every arm below must
/// produce the real event shape, not the unknown-widget sentinel.
#[test]
fn native_widget_maps_fork_delivered_gnu_readline_names() {
    // EditCommand-backed arms.
    assert_eq!(
        native_widget_event("yank-pop"),
        Some(edit_event(EditCommand::YankPop))
    );
    assert_eq!(
        native_widget_event("transpose-words"),
        Some(edit_event(EditCommand::SwapWords))
    );
    assert_eq!(
        native_widget_event("capitalize-word"),
        Some(edit_event(EditCommand::CapitalizeWord))
    );
    assert_eq!(
        native_widget_event("exchange-point-and-mark"),
        Some(edit_event(EditCommand::ExchangePointAndMark))
    );
    assert_eq!(
        native_widget_event("revert-line"),
        Some(edit_event(EditCommand::RevertLine))
    );
    assert_eq!(
        native_widget_event("delete-horizontal-space"),
        Some(edit_event(EditCommand::DeleteHorizontalSpace))
    );
    for widget in ["unix-filename-rubout", "vi-filename-rubout"] {
        assert_eq!(
            native_widget_event(widget),
            Some(edit_event(EditCommand::CutFilenameLeft))
        );
    }
    assert_eq!(
        native_widget_event("tab-insert"),
        Some(edit_event(EditCommand::InsertChar('\t')))
    );

    // ReedlineEvent-backed arms.
    assert_eq!(
        native_widget_event("quoted-insert"),
        Some(ReedlineEvent::QuotedInsert)
    );
    assert_eq!(
        native_widget_event("operate-and-get-next"),
        Some(ReedlineEvent::OperateAndGetNext)
    );
    assert_eq!(
        native_widget_event("overwrite-mode"),
        Some(ReedlineEvent::OverwriteMode(None))
    );
    assert_eq!(
        native_widget_event("start-kbd-macro"),
        Some(ReedlineEvent::StartKbdMacro)
    );
    assert_eq!(
        native_widget_event("end-kbd-macro"),
        Some(ReedlineEvent::EndKbdMacro)
    );
    assert_eq!(
        native_widget_event("call-last-kbd-macro"),
        Some(ReedlineEvent::CallLastKbdMacro)
    );
    assert_eq!(
        native_widget_event("character-search"),
        Some(ReedlineEvent::CharSearch {
            direction: Direction::Forward
        })
    );
    assert_eq!(
        native_widget_event("character-search-backward"),
        Some(ReedlineEvent::CharSearch {
            direction: Direction::Backward
        })
    );
    // bashline.c:491 registers rl_yank_last_arg under the
    // insert-last-argument name; funmap.c carries yank-last-arg.
    for widget in ["yank-last-arg", "insert-last-argument"] {
        assert_eq!(
            native_widget_event(widget),
            Some(ReedlineEvent::YankLastArg { count: None })
        );
    }
    assert_eq!(
        native_widget_event("yank-nth-arg"),
        Some(ReedlineEvent::YankNthArg { count: 1 })
    );
    assert_eq!(
        native_widget_event("digit-argument"),
        Some(ReedlineEvent::DigitArgument(None))
    );
    assert_eq!(
        native_widget_event("universal-argument"),
        Some(ReedlineEvent::UniversalArgument)
    );
    assert_eq!(
        native_widget_event("clear-display"),
        Some(ReedlineEvent::ClearScrollback)
    );
    assert_eq!(
        native_widget_event("edit-and-execute-command"),
        Some(ReedlineEvent::OpenEditor)
    );

    // `insert-comment` is the composite: go to line start, insert
    // `# `, accept the line.
    assert_eq!(
        native_widget_event("insert-comment"),
        Some(ReedlineEvent::Multiple(vec![
            ReedlineEvent::Edit(vec![
                EditCommand::MoveToLineStart { select: false },
                EditCommand::InsertString("# ".to_string()),
            ]),
            ReedlineEvent::Enter,
        ]))
    );
}

/// niubash#835: `menu-complete-backward` used to fall through to
/// the shell-function widget sentinel and be swallowed — a dead
/// key via NIU_BINDKEYS/bundle binds. It now dispatches the
/// backward-cycling composition: step the open menu backwards,
/// opening it when closed (and it counts as delivered, so GNU
/// default bindings for it can land).
#[test]
fn issue835_menu_complete_backward_dispatches_backward_cycling() {
    match native_widget_event("menu-complete-backward") {
        Some(ReedlineEvent::UntilFound(events)) => {
            assert_eq!(
                events,
                vec![
                    ReedlineEvent::MenuPrevious,
                    ReedlineEvent::Menu(COMPLETION_MENU.to_string()),
                ]
            );
        }
        other => panic!(
            "menu-complete-backward must dispatch the backward-cycling \
             composition, got {other:?}"
        ),
    }
    assert!(gnu_name_is_delivered("menu-complete-backward"));
}

/// niubash#844: `\xHH` macro escapes name raw bytes. Decoding
/// them as `byte as char` widened every byte >= 0x80 into a
/// two-byte UTF-8 sequence — mojibake in the normalized text and
/// in any KeySequence/insert replay built from it.
#[test]
fn issue844_hex_escapes_decode_as_bytes_not_chars() {
    // The UTF-8 spelling of `é` survives as `é` (one char, two
    // bytes) — the byte-as-char decode produced `Ã©` (four bytes).
    assert_eq!(normalize_macro_escapes(r"\xc3\xa9"), "é");
    assert_eq!(normalize_macro_escapes(r"\xc3\xa9").len(), 2);
    // Plain text around the escapes is untouched, and a lone
    // non-UTF-8 byte degrades through from_utf8_lossy instead of
    // widening into U+00E9.
    assert_eq!(normalize_macro_escapes(r"a\xc3\xa9b"), "aéb");
    assert_eq!(normalize_macro_escapes(r"\xe9"), "\u{fffd}");
    // ASCII escapes and the other spellings keep their meaning.
    assert_eq!(normalize_macro_escapes(r"\x41\x42"), "AB");
    assert_eq!(normalize_macro_escapes(r"\e"), "\u{1b}");
    assert_eq!(normalize_macro_escapes(r"\n"), "\n");
    // Fewer than two hex digits keeps the escape literal.
    assert_eq!(normalize_macro_escapes(r"\xg1"), r"\xg1");
    assert_eq!(normalize_macro_escapes(r"\x"), r"\x");
}

/// niubash#850: three host arms named the wrong editor command
/// for their GNU function. `yank` must be `EditCommand::Yank`
/// (YankPop in the editor gates on the last edit being Yank /
/// YankPop — `PasteCutBufferBefore` made M-y permanently
/// inapplicable after a niu yank); `exchange-point-and-mark`
/// must be the mark command the editor's own C-x C-x delivers,
/// not the selection-anchor flip; the `insert-comment` composite
/// must insert `# `, the `RL_COMMENT_BEGIN_DEFAULT` string the
/// editor's M-# inserts.
#[test]
fn issue850_host_mappings_match_the_editors_own_commands() {
    assert_eq!(
        native_widget_event("yank"),
        Some(edit_event(EditCommand::Yank))
    );
    assert_eq!(
        native_widget_event("exchange-point-and-mark"),
        Some(edit_event(EditCommand::ExchangePointAndMark))
    );
    // The C-x C-x chord entry delivers the same command as the
    // named arm — one GNU function, one command, every path.
    let chord = gnu_default_chord_bindings()
        .into_iter()
        .find(|chord| {
            chord.keys
                == vec![
                    (KeyModifiers::CONTROL, KeyCode::Char('x')),
                    (KeyModifiers::NONE, KeyCode::Char('x')),
                ]
        })
        .expect("the C-x C-x chord entry exists");
    assert_eq!(chord.event, edit_event(EditCommand::ExchangePointAndMark));
    assert_eq!(
        native_widget_event("insert-comment"),
        Some(ReedlineEvent::Multiple(vec![
            ReedlineEvent::Edit(vec![
                EditCommand::MoveToLineStart { select: false },
                EditCommand::InsertString("# ".to_string()),
            ]),
            ReedlineEvent::Enter,
        ]))
    );
}

/// niubash#731 (K3 widening): GNU readline names the editor could
/// already express but the bridge still dropped — the remaining
/// word transforms, the cycling completion, the scrollback clear,
/// the comment-and-accept composition, the literal tab, and GNU's
/// own substring-search spellings. `redraw-current-line` (the
/// #630 K3 note) is pinned here too: it already maps to `Repaint`.
/// Names with no editor expression (kill-ring rotation, the mark
/// register, prefix arguments...) keep the sentinel, so the
/// bridge keeps reporting them instead of mis-delivering.
#[test]
fn issue731_native_widget_maps_widened_gnu_names() {
    assert_eq!(
        native_widget_event("capitalize-word"),
        Some(edit_event(EditCommand::CapitalizeWord))
    );
    assert_eq!(
        native_widget_event("transpose-words"),
        Some(edit_event(EditCommand::SwapWords))
    );
    assert_eq!(
        native_widget_event("clear-display"),
        Some(ReedlineEvent::ClearScrollback)
    );
    assert_eq!(
        native_widget_event("redraw-current-line"),
        Some(ReedlineEvent::Repaint)
    );
    assert_eq!(
        native_widget_event("tab-insert"),
        Some(edit_event(EditCommand::InsertChar('\t')))
    );
    assert_eq!(
        native_widget_event("insert-comment"),
        Some(ReedlineEvent::Multiple(vec![
            ReedlineEvent::Edit(vec![
                EditCommand::MoveToLineStart { select: false },
                EditCommand::InsertString("# ".to_string()),
            ]),
            ReedlineEvent::Enter,
        ]))
    );
    // `menu-complete` shares the completion event, like `complete`.
    match native_widget_event("menu-complete") {
        Some(ReedlineEvent::UntilFound(events)) => {
            assert!(matches!(events.first(), Some(ReedlineEvent::Menu(_))));
        }
        other => panic!("menu-complete must map to the completion event, got {other:?}"),
    }
    assert_eq!(
        native_widget_event("history-substring-search-backward"),
        Some(ReedlineEvent::HistorySearch {
            direction: Direction::Backward,
            anchored: false,
        })
    );
    assert_eq!(
        native_widget_event("history-substring-search-forward"),
        Some(ReedlineEvent::HistorySearch {
            direction: Direction::Forward,
            anchored: false,
        })
    );
    // The fork's descending-gap batch delivered `set-mark`,
    // `possible-completions`, `insert-completions` and the
    // non-incremental search pair as real events.
    assert_eq!(
        native_widget_event("set-mark"),
        Some(edit_event(EditCommand::SetMark))
    );
    assert_eq!(
        native_widget_event("possible-completions"),
        Some(ReedlineEvent::PossibleCompletions)
    );
    assert_eq!(
        native_widget_event("insert-completions"),
        Some(ReedlineEvent::InsertCompletions)
    );
    assert_eq!(
        native_widget_event("non-incremental-forward-search-history"),
        Some(ReedlineEvent::NonIncrementalSearch {
            direction: Direction::Forward,
            prompt_char: ':',
            pattern: false,
        })
    );
    assert_eq!(
        native_widget_event("non-incremental-reverse-search-history"),
        Some(ReedlineEvent::NonIncrementalSearch {
            direction: Direction::Backward,
            prompt_char: ':',
            pattern: false,
        })
    );
    // `abort` is a host readline command (GNU's rl_abort clears
    // the pending command and dings, never the line), so it rides
    // the readline sentinel rather than the shell-function widget
    // sentinel.
    assert_eq!(
        native_widget_event("abort"),
        Some(ReedlineEvent::ExecuteHostCommand(format!(
            "{}abort",
            READLINE_HOST_COMMAND_PREFIX
        )))
    );
    // The #731 classifier residual the fork already expresses:
    // the region/word copy set, the macro print, the non-incremental
    // again pair, the screen-line moves, and the clipboard paste.
    assert_eq!(
        native_widget_event("kill-region"),
        Some(edit_event(EditCommand::KillRegion))
    );
    assert_eq!(
        native_widget_event("copy-region-as-kill"),
        Some(edit_event(EditCommand::CopyRegionAsKill))
    );
    assert_eq!(
        native_widget_event("copy-backward-word"),
        Some(edit_event(EditCommand::CopyWordLeft))
    );
    assert_eq!(
        native_widget_event("copy-forward-word"),
        Some(edit_event(EditCommand::CopyWordRight))
    );
    assert_eq!(
        native_widget_event("print-last-kbd-macro"),
        Some(ReedlineEvent::PrintLastKbdMacro)
    );
    assert_eq!(
        native_widget_event("non-incremental-forward-search-history-again"),
        Some(ReedlineEvent::NonIncrementalSearchAgain {
            direction: Direction::Forward,
        })
    );
    assert_eq!(
        native_widget_event("non-incremental-reverse-search-history-again"),
        Some(ReedlineEvent::NonIncrementalSearchAgain {
            direction: Direction::Backward,
        })
    );
    assert_eq!(
        native_widget_event("next-screen-line"),
        Some(edit_event(EditCommand::MoveLineDown { select: false }))
    );
    assert_eq!(
        native_widget_event("previous-screen-line"),
        Some(edit_event(EditCommand::MoveLineUp { select: false }))
    );
    #[cfg(not(target_os = "android"))]
    assert_eq!(
        native_widget_event("paste-from-clipboard"),
        Some(edit_event(EditCommand::PasteSystem))
    );
}

/// niubash#731 residual vi faces: the funmap names GNU binds in
/// the vi keymaps deliver their bound-key sequence through the
/// ruline `ViKeys` seam; the bound-key-reading names
/// (`vi-char-search`/`vi-search`/`vi-search-again`/`vi-arg-digit`)
/// lower to `ViKeys` of the pressed character at bind time.
#[test]
fn issue731_vi_family_names_deliver_vi_keys() {
    use rubash::api::{BindEntryView as BindEntry, BindKindView as BindKind};
    let vi_keys = |s: &str| ReedlineEvent::ViKeys(s.chars().collect());
    for (name, seq) in [
        ("vi-append-mode", "a"),
        ("vi-append-eol", "A"),
        ("vi-back-to-indent", "^"),
        ("vi-backward-word", "b"),
        ("vi-bword", "b"),
        ("vi-prev-word", "b"),
        ("vi-backward-bigword", "B"),
        ("vi-bWord", "B"),
        ("vi-forward-word", "w"),
        ("vi-fword", "w"),
        ("vi-forward-bigword", "W"),
        ("vi-fWord", "W"),
        ("vi-next-word", "W"),
        ("vi-end-word", "e"),
        ("vi-eword", "e"),
        ("vi-end-bigword", "E"),
        ("vi-eWord", "E"),
        ("vi-change-case", "~"),
        ("vi-change-char", "s"),
        ("vi-change-to", "c"),
        ("vi-column", "|"),
        ("vi-delete", "x"),
        ("vi-delete-to", "d"),
        ("vi-fetch-history", "G"),
        ("vi-first-print", "0"),
        ("vi-goto-mark", "`"),
        ("vi-insert-beg", "I"),
        ("vi-insertion-mode", "i"),
        ("vi-match", "%"),
        ("vi-overstrike", "R"),
        ("vi-put", "p"),
        ("vi-replace", "r"),
        ("vi-rubout", "X"),
        ("vi-set-mark", "m"),
        ("vi-subst", "S"),
        ("vi-undo", "u"),
        ("vi-yank-to", "y"),
    ] {
        assert_eq!(
            native_widget_event(name),
            Some(vi_keys(seq)),
            "{name} must deliver ViKeys({seq:?})"
        );
    }
    assert_eq!(
        native_widget_event("vi-movement-mode"),
        Some(ReedlineEvent::Multiple(vec![
            edit_event(EditCommand::Move(ruline::MotionTarget::Grapheme(
                Direction::Backward,
            ))),
            ReedlineEvent::SwitchMode(PromptEditMode::Vi(PromptViMode::Normal)),
        ]))
    );
    assert_eq!(
        native_widget_event("vi-overstrike-delete"),
        Some(edit_event(EditCommand::Backspace))
    );
    assert_eq!(
        native_widget_event("vi-redo"),
        Some(edit_event(EditCommand::Redo))
    );
    assert_eq!(
        native_widget_event("vi-unix-word-rubout"),
        Some(edit_event(EditCommand::CutWordLeft))
    );
    assert_eq!(
        native_widget_event("vi-yank-arg"),
        Some(ReedlineEvent::YankLastArg { count: None })
    );
    assert_eq!(
        native_widget_event("vi-yank-pop"),
        Some(edit_event(EditCommand::YankPop))
    );
    assert_eq!(
        native_widget_event("vi-edit-and-execute-command"),
        Some(ReedlineEvent::OpenEditor)
    );
    assert_eq!(
        native_widget_event("vi-eof-maybe"),
        Some(ReedlineEvent::CtrlD)
    );
    assert_eq!(
        native_widget_event("fetch-history"),
        Some(ReedlineEvent::FetchHistory { count: None })
    );
    assert_eq!(native_widget_event("vi-complete"), Some(completion_event()));
    assert_eq!(
        native_widget_event("bash-vi-complete"),
        Some(completion_event())
    );
    assert_eq!(
        native_widget_event("old-menu-complete"),
        Some(completion_event())
    );
    // Bound-key names: the pressed char is the injected sequence.
    let function = |keyseq: &str, name: &str| BindEntry {
        keyseq: keyseq.to_string(),
        bytes: decode_keyseq_bytes(keyseq).unwrap_or_default(),
        kind: BindKind::Function {
            name: name.to_string(),
        },
        keymap: "vi-command".to_string(),
        dump: String::new(),
    };
    let mut keybindings = default_vi_normal_keybindings();
    let entries = vec![
        function("f", "vi-char-search"),
        function("?", "vi-search"),
        function("N", "vi-search-again"),
        function("3", "vi-arg-digit"),
    ];
    add_engine_bind_keybindings(&mut keybindings, NativeKeymapTarget::ViNormal, &entries);
    for (c, name) in [
        ('f', "vi-char-search"),
        ('?', "vi-search"),
        ('N', "vi-search-again"),
        ('3', "vi-arg-digit"),
    ] {
        assert_eq!(
            keybindings.find_binding(KeyModifiers::NONE, KeyCode::Char(c)),
            Some(vi_keys(&c.to_string())),
            "{name} bound to {c:?} must inject that char"
        );
    }
    for name in [
        "vi-char-search",
        "vi-search",
        "vi-search-again",
        "vi-arg-digit",
        "vi-append-mode",
        "fetch-history",
        "vi-eof-maybe",
    ] {
        assert!(gnu_name_is_delivered(name), "{name} must be delivered");
    }
}

/// niubash#731 batch 2: the byte/input-layer names deliver the
/// ruline faces, `forward-search-history` opens a forward
/// isearch, and the three session names ride the host channel.
#[test]
fn issue731_batch2_names_deliver() {
    assert_eq!(
        native_widget_event("forward-byte"),
        Some(edit_event(EditCommand::Move(ruline::MotionTarget::Byte(
            Direction::Forward
        ))))
    );
    assert_eq!(
        native_widget_event("backward-byte"),
        Some(edit_event(EditCommand::Move(ruline::MotionTarget::Byte(
            Direction::Backward
        ))))
    );
    assert_eq!(
        native_widget_event("forward-backward-delete-char"),
        Some(edit_event(EditCommand::RuboutOrDelete))
    );
    assert_eq!(
        native_widget_event("arrow-key-prefix"),
        Some(ReedlineEvent::ArrowKeyPrefix)
    );
    assert_eq!(
        native_widget_event("skip-csi-sequence"),
        Some(ReedlineEvent::SkipCsiSequence)
    );
    assert_eq!(
        native_widget_event("forward-search-history"),
        Some(ReedlineEvent::ForwardSearchHistory)
    );
    for name in ["tty-status", "export-completions", "vi-tilde-expand"] {
        assert_eq!(
            native_widget_event(name),
            Some(ReedlineEvent::ExecuteHostCommand(format!(
                "{}{}",
                READLINE_HOST_COMMAND_PREFIX, name
            ))),
            "{name} must ride the readline host channel"
        );
        assert!(gnu_name_is_delivered(name), "{name} must be delivered");
    }
    for name in [
        "forward-byte",
        "backward-byte",
        "forward-backward-delete-char",
        "arrow-key-prefix",
        "skip-csi-sequence",
        "forward-search-history",
    ] {
        assert!(gnu_name_is_delivered(name), "{name} must be delivered");
    }
}

/// niubash#731: `self-insert` is key-dependent — the bridge
/// delivers it as inserting the bound key's own character (a
/// control key inserts its control byte), on the flat path and
/// at the end of a chord alike; a key with no character of its
/// own stays an actionable drop.
#[test]
fn issue731_self_insert_inserts_the_bound_key() {
    use rubash::api::{BindEntryView as BindEntry, BindKindView as BindKind};
    let function = |keyseq: &str, name: &str| BindEntry {
        keyseq: keyseq.to_string(),
        bytes: decode_keyseq_bytes(keyseq).unwrap_or_default(),
        kind: BindKind::Function {
            name: name.to_string(),
        },
        keymap: "emacs-standard".to_string(),
        dump: String::new(),
    };
    let mut keybindings = default_emacs_keybindings();
    let entries = vec![
        function("x", "self-insert"),
        function(r"\C-a", "self-insert"),
        function(r"\e[5~", "self-insert"),
    ];
    let unusable =
        add_engine_bind_keybindings(&mut keybindings, NativeKeymapTarget::Emacs, &entries);
    assert_eq!(
        keybindings.find_binding(KeyModifiers::NONE, KeyCode::Char('x')),
        Some(edit_event(EditCommand::InsertString("x".to_string())))
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('a')),
        Some(edit_event(EditCommand::InsertString("\u{1}".to_string())))
    );
    // PgUp carries no character: recorded, not delivered.
    assert_eq!(unusable.len(), 1);
    assert_eq!(unusable[0].keyseq, r"\e[5~");

    // Chord-final self-insert inserts the chord's last key.
    let (chords, _) = collect_chord_bindings(
        &[function(r"\C-xa", "self-insert")],
        NativeKeymapTarget::Emacs,
        0,
    );
    assert_eq!(chords.len(), 1);
    assert_eq!(
        chords[0].event,
        edit_event(EditCommand::InsertString("a".to_string()))
    );
}

/// niubash#731: a `quoted-insert` bind is delivered by the chord
/// layer's quote state — it is neither flat-bound nor recorded
/// as dropped — and its sequences (single key or chain) are
/// collected per keymap target.
#[test]
fn issue731_quoted_insert_bind_is_collected_not_dropped() {
    use rubash::api::{BindEntryView as BindEntry, BindKindView as BindKind};
    let function = |keyseq: &str, keymap: Option<&str>, name: &str| BindEntry {
        keyseq: keyseq.to_string(),
        bytes: decode_keyseq_bytes(keyseq).unwrap_or_default(),
        kind: BindKind::Function {
            name: name.to_string(),
        },
        keymap: keymap.unwrap_or("emacs-standard").to_string(),
        dump: String::new(),
    };
    let entries = vec![
        function(r"\C-v", Some("emacs-standard"), "quoted-insert"),
        function(r"\C-x\C-q", None, "quoted-insert"),
        function(r"\C-g", None, "no-such-fn"),
    ];
    let mut keybindings = default_emacs_keybindings();
    let unusable =
        add_engine_bind_keybindings(&mut keybindings, NativeKeymapTarget::Emacs, &entries);
    assert_eq!(
        unusable,
        vec![UnusableBind {
            keyseq: r"\C-g".to_string(),
            reason: UnusableBindReason::Other,
        }],
        "only the genuinely unknown function is recorded"
    );
    assert_eq!(
        collect_quote_sequences(&entries, NativeKeymapTarget::Emacs),
        vec![
            vec![(KeyModifiers::CONTROL, KeyCode::Char('v'))],
            vec![
                (KeyModifiers::CONTROL, KeyCode::Char('x')),
                (KeyModifiers::CONTROL, KeyCode::Char('q')),
            ],
        ]
    );
    // Keymap-targeted collection does not leak across keymaps.
    assert!(collect_quote_sequences(&entries, NativeKeymapTarget::ViInsert).is_empty());
    // And with no quoted-insert binds the layer stays empty.
    let plain = vec![function(r"\C-g", None, "redisplay")];
    assert!(collect_quote_sequences(&plain, NativeKeymapTarget::Emacs).is_empty());
}

/// niubash#731: with a quote sequence registered, the quoting
/// key arms the state and the next key inserts literally — a
/// bound key inserts its byte instead of firing, and a quoted
/// ESC is data, not a meta prefix. The state spends itself on
/// exactly one key.
#[test]
fn issue731_quoted_insert_inserts_the_next_key_literally() {
    let inner = Emacs::new(default_emacs_keybindings());
    let mut mode = ChordEditMode::new(
        Box::new(inner),
        Vec::new(),
        HashSet::new(),
        None,
        TEST_KEYSEQ_TIMEOUT,
    )
    .with_quote_sequences(vec![vec![(KeyModifiers::CONTROL, KeyCode::Char('v'))]]);

    // C-v arms; C-a (bound to line-start) inserts its byte.
    assert_eq!(
        mode.parse_event(chord_test_key(KeyCode::Char('v'), KeyModifiers::CONTROL)),
        ReedlineEvent::None
    );
    assert_eq!(
        mode.parse_event(chord_test_key(KeyCode::Char('a'), KeyModifiers::CONTROL)),
        edit_event(EditCommand::InsertString("\u{1}".to_string()))
    );
    // Disarmed again: C-a is the inner machine's own binding.
    assert_eq!(
        mode.parse_event(chord_test_key(KeyCode::Char('a'), KeyModifiers::CONTROL)),
        edit_event(EditCommand::MoveToLineStart { select: false })
    );
    // A quoted ESC inserts the ESC byte (it is not meta-folded).
    assert_eq!(
        mode.parse_event(chord_test_key(KeyCode::Char('v'), KeyModifiers::CONTROL)),
        ReedlineEvent::None
    );
    assert_eq!(
        mode.parse_event(chord_test_key(KeyCode::Esc, KeyModifiers::NONE)),
        edit_event(EditCommand::InsertString("\u{1b}".to_string()))
    );
    // A quoted key with no character of its own is simply spent.
    assert_eq!(
        mode.parse_event(chord_test_key(KeyCode::Char('v'), KeyModifiers::CONTROL)),
        ReedlineEvent::None
    );
    assert_eq!(
        mode.parse_event(chord_test_key(KeyCode::Up, KeyModifiers::NONE)),
        ReedlineEvent::None
    );
    assert_eq!(
        mode.parse_event(chord_test_key(KeyCode::Char('a'), KeyModifiers::CONTROL)),
        edit_event(EditCommand::MoveToLineStart { select: false })
    );
}

/// niubash#731 (the #704 review's chord observation ②): the
/// keyseq-timeout window restarts at each parked key — GNU
/// waits per key, so a three-key chord typed steadily, each
/// gap inside the window but the total past it, still fires.
/// (Under the old first-key accounting the prefix expired
/// before the third key and the chord never completed.)
#[test]
fn issue731_chord_timeout_restarts_at_each_key() {
    use crossterm29::event::{KeyCode as Code, KeyModifiers as Mods};
    let inner = Emacs::new(default_emacs_keybindings());
    let chords = vec![ChordBinding {
        keys: vec![
            (Mods::CONTROL, Code::Char('x')),
            (Mods::NONE, Code::Char('a')),
            (Mods::NONE, Code::Char('b')),
        ],
        event: edit_event(EditCommand::InsertString("TRIPLE".to_string())),
    }];
    let mut mode = ChordEditMode::new(
        Box::new(inner),
        chords,
        HashSet::new(),
        None,
        Duration::from_millis(600),
    );
    assert_eq!(
        mode.parse_event(chord_test_key(Code::Char('x'), Mods::CONTROL)),
        ReedlineEvent::Pending
    );
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(
        mode.parse_event(chord_test_key(Code::Char('a'), Mods::NONE)),
        ReedlineEvent::Pending
    );
    std::thread::sleep(Duration::from_millis(300));
    // ~700 ms since the first key (past the 600 ms window),
    // ~300 ms since the second: only the per-key deadline lets
    // the chord complete.
    assert_eq!(
        mode.parse_event(chord_test_key(Code::Char('b'), Mods::NONE)),
        edit_event(EditCommand::InsertString("TRIPLE".to_string()))
    );
}

/// niubash#731 (the #704 review's chord observation ①): the parked
/// prefix declares itself through `has_pending_sequence`, so the
/// engine's own deadline poll flushes it on idle — GNU's timed
/// read inside `_rl_dispatch_subseq` fires with no partner key.
/// The flush replays the parked units through the inner machine:
/// a lone `C-x` delivers its own binding once the window passes.
#[test]
fn issue731_chord_prefix_flushes_on_idle_via_engine_deadline() {
    use crossterm29::event::KeyCode as Code;
    let mut keybindings = default_emacs_keybindings();
    keybindings.add_binding(
        KeyModifiers::CONTROL,
        Code::Char('x'),
        edit_event(EditCommand::InsertString("SINGLE".to_string())),
    );
    let inner = Emacs::new(keybindings);
    let chords = vec![ChordBinding {
        keys: vec![
            (KeyModifiers::CONTROL, Code::Char('x')),
            (KeyModifiers::NONE, Code::Char('z')),
        ],
        event: edit_event(EditCommand::InsertString("QUICK".to_string())),
    }];
    let mut mode = ChordEditMode::new(
        Box::new(inner),
        chords,
        HashSet::new(),
        None,
        TEST_KEYSEQ_TIMEOUT,
    );
    assert_eq!(
        mode.parse_event(chord_test_key(Code::Char('x'), KeyModifiers::CONTROL)),
        ReedlineEvent::Pending
    );
    // The park reports itself so the engine can poll with the
    // deadline; GNU needs no partner to time the sequence out.
    assert!(mode.has_pending_sequence());
    // The deadline firing replays the parked prefix — the C-x's
    // own binding lands, exactly the late-key flush — and nothing
    // is left pending for the next prompt.
    assert_eq!(
        mode.flush_pending_sequence(),
        edit_event(EditCommand::InsertString("SINGLE".to_string()))
    );
    assert!(!mode.has_pending_sequence());
    // A second flush is inert.
    assert_eq!(mode.flush_pending_sequence(), ReedlineEvent::None);
}

/// niubash#731: `keyseq-timeout 0` is GNU's wait-forever spelling —
/// a parked prefix must never arm the engine's deadline, or the
/// prefix would flush after a literal zero-length wait.
#[test]
fn issue731_chord_zero_timeout_never_arms_deadline() {
    let inner = Emacs::new(default_emacs_keybindings());
    let chords = vec![ChordBinding {
        keys: vec![
            (KeyModifiers::CONTROL, KeyCode::Char('x')),
            (KeyModifiers::NONE, KeyCode::Char('z')),
        ],
        event: edit_event(EditCommand::InsertString("QUICK".to_string())),
    }];
    let mut mode = ChordEditMode::new(
        Box::new(inner),
        chords,
        HashSet::new(),
        None,
        Duration::ZERO,
    );
    assert_eq!(
        mode.parse_event(chord_test_key(KeyCode::Char('x'), KeyModifiers::CONTROL)),
        ReedlineEvent::Pending
    );
    assert!(
        !mode.has_pending_sequence(),
        "keyseq-timeout 0 waits forever: the deadline must stay off"
    );
}

/// niubash#731: a sequence abandoned mid-read must not leak into
/// the next prompt — `reset_pending_sequence` drops the parked
/// prefix wholesale.
#[test]
fn issue731_chord_reset_drops_abandoned_prefix() {
    let inner = Emacs::new(default_emacs_keybindings());
    let chords = vec![ChordBinding {
        keys: vec![
            (KeyModifiers::CONTROL, KeyCode::Char('x')),
            (KeyModifiers::NONE, KeyCode::Char('z')),
        ],
        event: edit_event(EditCommand::InsertString("QUICK".to_string())),
    }];
    let mut mode = ChordEditMode::new(
        Box::new(inner),
        chords,
        HashSet::new(),
        None,
        TEST_KEYSEQ_TIMEOUT,
    );
    assert_eq!(
        mode.parse_event(chord_test_key(KeyCode::Char('x'), KeyModifiers::CONTROL)),
        ReedlineEvent::Pending
    );
    mode.reset_pending_sequence();
    assert!(!mode.has_pending_sequence());
    assert_eq!(mode.flush_pending_sequence(), ReedlineEvent::None);
    // The next key starts fresh — `z` alone is no chord completion.
    assert_ne!(
        mode.parse_event(chord_test_key(KeyCode::Char('z'), KeyModifiers::NONE)),
        edit_event(EditCommand::InsertString("QUICK".to_string())),
        "a reset prefix must not complete the chord"
    );
}

/// niubash#731 K3 host-channel widening: every GNU name that
/// needs the live session (version banner, candidate listing,
/// pathname expansion, alias/history expansion stages, dabbrev,
/// shellword motion/kill/transpose, dirspell) rides the readline
/// host command channel — none may fall to the unknown-widget
/// sentinel or pretend a native event.
#[test]
fn issue731_host_channel_names_route_through_the_sentinel() {
    for name in [
        "display-shell-version",
        "possible-command-completions",
        "possible-variable-completions",
        "possible-filename-completions",
        "possible-hostname-completions",
        "possible-username-completions",
        "glob-expand-word",
        "glob-list-expansions",
        "delete-char-or-list",
        "alias-expand-line",
        "history-and-alias-expand-line",
        "magic-space",
        "dabbrev-expand",
        "shell-forward-word",
        "shell-backward-word",
        "shell-kill-word",
        "shell-backward-kill-word",
        "shell-transpose-words",
        "spell-correct-word",
    ] {
        assert_eq!(
            native_widget_event(name),
            Some(ReedlineEvent::ExecuteHostCommand(format!(
                "{}{}",
                READLINE_HOST_COMMAND_PREFIX, name
            ))),
            "{name} must ride the readline host channel"
        );
    }
}

/// spell.c's distance-1 test: same spelling, one insertion, one
/// deletion, one substitution, one adjacent transposition — two
/// edits is too far.
#[test]
fn issue731_dirspell_distance_one_window() {
    assert!(edit_distance_within_one("cat", "cat"));
    assert!(edit_distance_within_one("cat", "cats")); // insert
    assert!(edit_distance_within_one("cats", "cat")); // delete
    assert!(edit_distance_within_one("cat", "car")); // change
    assert!(edit_distance_within_one("cat", "cta")); // transpose
    assert!(!edit_distance_within_one("cat", "cutlery"));
    assert!(!edit_distance_within_one("cat", "dog"));
    assert!(!edit_distance_within_one("cat", "cuty")); // two edits
}

/// dirspell corrects the misspelled component in place and leaves
/// the spelled-right ones alone — and declines when nothing is
/// within one edit.
#[test]
fn issue731_dirspell_corrects_only_misspelled_components() {
    let root = std::env::temp_dir().join(format!("niu-dirspell-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("alpha/beta")).expect("stage dirspell tree");
    let corrected = spell_correct_path("alpa/beta", &root).expect("one-transposition fix");
    assert_eq!(corrected, "alpha/beta");
    assert_eq!(
        spell_correct_path("alpha/beta", &root),
        Some("alpha/beta".to_string()),
        "an already-correct word is returned unchanged"
    );
    assert_eq!(
        spell_correct_path("zzzzzz", &root),
        None,
        "no candidate within one edit → GNU dings"
    );
    let _ = std::fs::remove_dir_all(&root);
}

fn native_widget_binding(key: &str, keymap: Option<&str>, widget: &str) -> NativeWidgetBinding {
    NativeWidgetBinding {
        widget: widget.to_string(),
        function: None,
        key: Some(key.to_string()),
        keymap: keymap.map(str::to_string),
        source_file: None,
        line: None,
        origin: "test".to_string(),
    }
}

#[test]
fn native_widget_unknown_widget_becomes_host_command_sentinel() {
    let mut keybindings = default_emacs_keybindings();
    let config = NativeWidgetConfig {
        enabled: true,
        presets: Vec::new(),
        import_bindkeys: true,
    };
    let bindings = vec![native_widget_binding("^X", None, "niu_fzf_file")];

    add_bundle_widget_keybindings(
        &mut keybindings,
        NativeKeymapTarget::Emacs,
        &config,
        &bindings,
    );

    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('x')),
        Some(ReedlineEvent::ExecuteHostCommand(format!(
            "{}niu_fzf_file",
            WIDGET_HOST_COMMAND_PREFIX
        )))
    );
}

#[test]
fn bundle_widget_bindings_apply_even_when_feature_flag_disabled() {
    let mut keybindings = default_emacs_keybindings();
    let config = NativeWidgetConfig {
        enabled: false,
        presets: Vec::new(),
        import_bindkeys: true,
    };
    let bindings = vec![native_widget_binding(
        "Ctrl+R",
        None,
        "history-incremental-search-backward",
    )];

    add_bundle_widget_keybindings(
        &mut keybindings,
        NativeKeymapTarget::Emacs,
        &config,
        &bindings,
    );

    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('r')),
        Some(ReedlineEvent::SearchHistory)
    );
}

#[test]
fn parse_user_bindkeys_parses_multiline_entries() {
    let value = "# comment line\nCtrl+X:niu_fzf_file\n\n   Alt+G : niu_git_status \nmalformed-no-colon\n:missing-key\nmissing-widget:\n";
    let bindings = parse_user_bindkeys(value);

    assert_eq!(bindings.len(), 2);
    assert_eq!(bindings[0].key.as_deref(), Some("Ctrl+X"));
    assert_eq!(bindings[0].widget, "niu_fzf_file");
    assert_eq!(bindings[0].keymap, None);
    assert_eq!(bindings[0].origin, "user");
    assert_eq!(bindings[1].key.as_deref(), Some("Alt+G"));
    assert_eq!(bindings[1].widget, "niu_git_status");
}

#[test]
fn parse_user_bindkeys_accepts_empty_value() {
    assert!(parse_user_bindkeys("").is_empty());
}

#[test]
fn user_widget_bindings_apply_without_pack_gate() {
    let mut keybindings = default_emacs_keybindings();
    let bindings =
        parse_user_bindkeys("Ctrl+G:niu_git_status\nCtrl+R:history-incremental-search-backward");

    add_user_widget_keybindings(&mut keybindings, &bindings);

    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('g')),
        Some(ReedlineEvent::ExecuteHostCommand(format!(
            "{}niu_git_status",
            WIDGET_HOST_COMMAND_PREFIX
        )))
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('r')),
        Some(ReedlineEvent::SearchHistory)
    );
}

#[test]
fn user_widget_bindings_apply_to_both_vi_keymaps() {
    let mut insert = default_vi_insert_keybindings();
    let mut normal = default_vi_normal_keybindings();
    let bindings = parse_user_bindkeys("Ctrl+G:niu_git_status");

    add_user_widget_keybindings(&mut insert, &bindings);
    add_user_widget_keybindings(&mut normal, &bindings);

    let expected = Some(ReedlineEvent::ExecuteHostCommand(format!(
        "{}niu_git_status",
        WIDGET_HOST_COMMAND_PREFIX
    )));
    assert_eq!(
        insert.find_binding(KeyModifiers::CONTROL, KeyCode::Char('g')),
        expected
    );
    assert_eq!(
        normal.find_binding(KeyModifiers::CONTROL, KeyCode::Char('g')),
        expected
    );
}

#[test]
fn bindx_invocation_parses_indexed_sentinels() {
    assert_eq!(
        BindXInvocation::parse("__niu_bindx 0"),
        Some(BindXInvocation { index: 0 })
    );
    assert_eq!(
        BindXInvocation::parse("__niu_bindx 12"),
        Some(BindXInvocation { index: 12 })
    );
    assert_eq!(BindXInvocation::parse("__niu_bindx "), None);
    assert_eq!(BindXInvocation::parse("__niu_bindx x"), None);
    assert_eq!(BindXInvocation::parse("__niu_bindx 1 2"), None);
    assert_eq!(BindXInvocation::parse("echo __niu_bindx 1"), None);
    assert_eq!(BindXInvocation::parse("__niu_widget niu_fzf_file"), None);
}

#[test]
fn parse_key_sequence_reads_gnu_bind_forms() {
    // The GNU bind/inputrc forms plugins actually write
    // (fzf key-bindings.bash: '\C-r', '\C-s', '\e[200~' family).
    assert_eq!(
        parse_key_sequence(r#"\C-r"#),
        Some((KeyModifiers::CONTROL, KeyCode::Char('r')))
    );
    assert_eq!(
        parse_key_sequence(r#"\C-o"#),
        Some((KeyModifiers::CONTROL, KeyCode::Char('o')))
    );
    assert_eq!(
        parse_key_sequence(r#"\M-b"#),
        Some((KeyModifiers::ALT, KeyCode::Char('b')))
    );
    // Multi-key sequences are not representable as a single reedline
    // binding: the bridge warns and skips them.
    assert_eq!(parse_key_sequence(r#"\C-x\C-f"#), None);
    assert_eq!(
        parse_key_sequence(r#"\e[A"#),
        Some((KeyModifiers::NONE, KeyCode::Up))
    );
}

#[test]
fn parse_key_sequence_805_byte_spellings_agree() {
    // niubash#805: the keyseq is a byte string in GNU. Every
    // spelling of the same byte lands on the same key — in
    // particular the bytes the input layer reports as named
    // keys. ble.sh binds its decode hooks by byte (`\C-m` is its
    // Enter hook); spelled `\C-` these used to land on
    // Char('m')/Char('i') + CONTROL, keys no terminal sends.
    assert_eq!(
        parse_key_sequence(r"\C-m"),
        Some((KeyModifiers::NONE, KeyCode::Enter))
    );
    assert_eq!(
        parse_key_sequence(r"\C-i"),
        Some((KeyModifiers::NONE, KeyCode::Tab))
    );
    assert_eq!(
        parse_key_sequence(r"\C-?"),
        Some((KeyModifiers::NONE, KeyCode::Backspace))
    );
    assert_eq!(
        parse_key_sequence("\r"),
        Some((KeyModifiers::NONE, KeyCode::Enter))
    );
    // The raw-byte and octal/hex spellings of C-u (ble.sh binds
    // its uvw hooks with $'\025'-style raw bytes).
    assert_eq!(
        parse_key_sequence("\u{15}"),
        Some((KeyModifiers::CONTROL, KeyCode::Char('u')))
    );
    assert_eq!(
        parse_key_sequence(r"\025"),
        Some((KeyModifiers::CONTROL, KeyCode::Char('u')))
    );
    assert_eq!(
        parse_key_sequence(r"\x15"),
        Some((KeyModifiers::CONTROL, KeyCode::Char('u')))
    );
    // Generalized CSI: the full modifier matrix, not a fixed
    // table of popular sequences.
    assert_eq!(
        parse_key_sequence(r"\e[1;5A"),
        Some((KeyModifiers::CONTROL, KeyCode::Up))
    );
    assert_eq!(
        parse_key_sequence(r"\e[1;2B"),
        Some((KeyModifiers::SHIFT, KeyCode::Down))
    );
    assert_eq!(
        parse_key_sequence(r"\e[1;3D"),
        Some((KeyModifiers::ALT, KeyCode::Left))
    );
    assert_eq!(
        parse_key_sequence(r"\e[3;5~"),
        Some((KeyModifiers::CONTROL, KeyCode::Delete))
    );
    assert_eq!(
        parse_key_sequence(r"\e[Z"),
        Some((KeyModifiers::SHIFT, KeyCode::BackTab))
    );
    assert_eq!(
        parse_key_sequence(r"\e[15~"),
        Some((KeyModifiers::NONE, KeyCode::F(5)))
    );
    assert_eq!(
        parse_key_sequence(r"\eOP"),
        Some((KeyModifiers::NONE, KeyCode::F(1)))
    );
    // The caret spelling of ESC (zsh bindkeys form, which the
    // bundle widget path feeds through here).
    assert_eq!(
        parse_key_sequence("^[[A"),
        Some((KeyModifiers::NONE, KeyCode::Up))
    );
    // Undeliverable shapes stay unparseable (recorded, not bound):
    // the paste markers are the input layer's own, and a lone
    // high byte names no key event.
    assert_eq!(parse_key_sequence(r"\e[200~"), None);
    assert_eq!(parse_key_sequence(r"\200"), None);
    assert_eq!(parse_key_sequence(r"\e\200"), None);
    // Meta forms keep the letter: no Enter/Tab fold under ESC.
    assert_eq!(
        parse_key_sequence(r"\e\C-m"),
        Some((
            KeyModifiers::CONTROL | KeyModifiers::ALT,
            KeyCode::Char('m')
        ))
    );
    assert_eq!(
        parse_key_sequence(r"\M-\C-i"),
        Some((
            KeyModifiers::CONTROL | KeyModifiers::ALT,
            KeyCode::Char('i')
        ))
    );
}

#[test]
fn engine_bind_805_blesh_shapes_land_or_leave_a_record() {
    // niubash#805: the bind shapes ble.sh actually registers —
    // byte-spelled bind -x hooks and ESC-prefixed macros — must
    // either land on the key the terminal delivers or leave a
    // dropped record; nothing vanishes silently.
    let mut keybindings = default_emacs_keybindings();
    let entries = vec![
        // ble's Enter hook, spelled the way its binder writes it.
        rubash::api::BindEntryView {
            keyseq: r"\C-m".to_string(),
            bytes: decode_keyseq_bytes(r"\C-m").unwrap_or_default(),
            kind: rubash::api::BindKindView::Execute {
                command: "ble-decode-enter".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        },
        // ble's C-u hook in the raw-byte spelling.
        rubash::api::BindEntryView {
            keyseq: "\u{15}".to_string(),
            bytes: decode_keyseq_bytes("\u{15}").unwrap_or_default(),
            kind: rubash::api::BindKindView::Execute {
                command: "ble-decode-ctrl-u".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        },
        // A lone high byte: undeliverable, recorded as dropped.
        rubash::api::BindEntryView {
            keyseq: r"\201".to_string(),
            bytes: decode_keyseq_bytes(r"\201").unwrap_or_default(),
            kind: rubash::api::BindKindView::Execute {
                command: "ble-decode-high-byte".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        },
        // GNU's shell-backward-word default on a chain-shaped
        // keyseq — host-delivered since the niubash#731 widening,
        // so it lands on the readline host channel rather than
        // the dropped record.
        rubash::api::BindEntryView {
            keyseq: r"\e\C-b".to_string(),
            bytes: decode_keyseq_bytes(r"\e\C-b").unwrap_or_default(),
            kind: rubash::api::BindKindView::Function {
                name: "shell-backward-word".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        },
    ];
    let (unusable, dropped) = add_engine_bind_keybindings_recorded(
        &mut keybindings,
        NativeKeymapTarget::Emacs,
        &entries,
        0,
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::NONE, KeyCode::Enter),
        Some(ReedlineEvent::ExecuteHostCommand(
            "__niu_bindx 0".to_string()
        )),
        "the \\C-m bind -x hook must land on Enter"
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('u')),
        Some(ReedlineEvent::ExecuteHostCommand(
            "__niu_bindx 1".to_string()
        )),
        "the raw-byte C-u bind -x hook must land on C-u"
    );
    assert!(
        unusable.is_empty(),
        "no ble-shaped bind may be reported unusable: {unusable:?}"
    );
    assert_eq!(
        keybindings.find_binding(
            KeyModifiers::CONTROL | KeyModifiers::ALT,
            KeyCode::Char('b')
        ),
        Some(ReedlineEvent::ExecuteHostCommand(format!(
            "{}shell-backward-word",
            READLINE_HOST_COMMAND_PREFIX
        ))),
        "the delivered host function must land on M-C-b, not drop"
    );
    let dropped_keyseqs: Vec<&str> = dropped.iter().map(|bind| bind.keyseq.as_str()).collect();
    assert_eq!(dropped_keyseqs, vec![r"\201"]);
}

#[test]
fn parse_chord_sequence_splits_readline_chains() {
    // bash's `\C-x\C-e` and fzf's `\C-\e(` are chords; single units are
    // the flat keymap's business.
    assert_eq!(
        parse_chord_sequence(r"\C-x\C-e"),
        Some(vec![
            (KeyModifiers::CONTROL, KeyCode::Char('x')),
            (KeyModifiers::CONTROL, KeyCode::Char('e')),
        ])
    );
    // `\C-\e(` is NOT Ctrl-\ + `e` + `(`: rl_translate_keyseq
    // (lib/readline/bind.c) treats `\C-` as a flag on the next
    // translated character, and `\e` translates to ESC, whose
    // control form is ESC itself — the byte string is ESC + `(`,
    // one Meta key. Verified against GNU bash 5.3.20: after
    // `bind '"\C-\e(": redraw-current-line'`, `bind -q` reports
    // the binding as `"\e("`. The old pin codified the previous
    // splitter's unit-wise reading, not GNU's (corrected
    // 2026-11-02, niubash#805 work).
    assert_eq!(
        parse_key_sequence(r"\C-\e("),
        Some((KeyModifiers::ALT, KeyCode::Char('(')))
    );
    assert_eq!(
        parse_chord_sequence(r"\C-\e("),
        Some(vec![
            (KeyModifiers::NONE, KeyCode::Esc),
            (KeyModifiers::NONE, KeyCode::Char('(')),
        ])
    );
    // Terminal-sequence units split correctly.
    assert_eq!(
        parse_chord_sequence(r"\e[1~\C-a"),
        Some(vec![
            (KeyModifiers::NONE, KeyCode::Home),
            (KeyModifiers::CONTROL, KeyCode::Char('a')),
        ])
    );
    // Single key, malformed tail, empty: not chords.
    assert_eq!(parse_chord_sequence(r"\C-x"), None);
    assert_eq!(parse_chord_sequence(r"\C-x\C-"), None);
    assert_eq!(parse_chord_sequence(""), None);
}

fn chord_test_key(code: KeyCode, modifiers: KeyModifiers) -> ReedlineRawEvent {
    use crossterm29::event::{Event, KeyEvent};
    ReedlineRawEvent::try_from(Event::Key(KeyEvent::new(code, modifiers))).unwrap()
}

const TEST_KEYSEQ_TIMEOUT: Duration = Duration::from_millis(DEFAULT_KEYSEQ_TIMEOUT_MS);

#[test]
fn escape_partner_without_a_meta_binding_is_delivered_now() {
    use crossterm29::event::{Event, KeyEvent};
    let inner = Emacs::new(default_emacs_keybindings());
    // Only `c` has an ALT binding, so ESC + Down is not a meta fold.
    let alt: HashSet<KeyCode> = [KeyCode::Char('c')].into_iter().collect();
    let partner = Event::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    let lookahead: Lookahead = Box::new(move |_| Some(partner.clone()));
    let mut mode = ChordEditMode::new(
        Box::new(inner),
        Vec::new(),
        alt,
        Some(lookahead),
        TEST_KEYSEQ_TIMEOUT,
    );

    let event = mode.parse_event(chord_test_key(KeyCode::Esc, KeyModifiers::NONE));
    match event {
        ReedlineEvent::Multiple(events) => assert_eq!(
            events.len(),
            2,
            "ESC and the peeked key must both be delivered at once"
        ),
        other => panic!("expected ESC + Down as one batch, got {other:?}"),
    }
}

#[test]
fn folded_meta_uppercase_event_reaches_the_lowercase_binding() {
    // niubash#805: the input layer folds ESC + `X` into one
    // Alt+Shift+Char('X') event; GNU resolves it through
    // do-lowercase-version to the Meta-x binding. ble.sh's
    // ESC-prefixed macros for uppercase partners ride on this.
    let mut keybindings = default_emacs_keybindings();
    keybindings.add_binding(
        KeyModifiers::ALT,
        KeyCode::Char('x'),
        edit_event(EditCommand::InsertString("META-X".to_string())),
    );
    let inner = Emacs::new(keybindings);
    let mut mode = ChordEditMode::new(
        Box::new(inner),
        Vec::new(),
        HashSet::new(),
        None,
        TEST_KEYSEQ_TIMEOUT,
    );
    let event = mode.parse_event(chord_test_key(
        KeyCode::Char('X'),
        KeyModifiers::ALT | KeyModifiers::SHIFT,
    ));
    assert_eq!(
        event,
        edit_event(EditCommand::InsertString("META-X".to_string()))
    );
}

#[test]
fn a_key_that_is_both_binding_and_prefix_waits_for_the_chord() {
    let mut keybindings = default_emacs_keybindings();
    keybindings.add_binding(
        KeyModifiers::CONTROL,
        KeyCode::Char('x'),
        edit_event(EditCommand::InsertString("SINGLE".to_string())),
    );
    let inner = Emacs::new(keybindings);
    let chords = vec![ChordBinding {
        keys: vec![
            (KeyModifiers::CONTROL, KeyCode::Char('x')),
            (KeyModifiers::NONE, KeyCode::Char('z')),
        ],
        event: edit_event(EditCommand::InsertString("QUICK".to_string())),
    }];
    let mut mode = ChordEditMode::new(
        Box::new(inner),
        chords,
        HashSet::new(),
        None,
        TEST_KEYSEQ_TIMEOUT,
    );

    // The key is parked even though it has its own binding.
    assert_eq!(
        mode.parse_event(chord_test_key(KeyCode::Char('x'), KeyModifiers::CONTROL)),
        ReedlineEvent::Pending
    );
    assert_eq!(
        mode.parse_event(chord_test_key(KeyCode::Char('z'), KeyModifiers::NONE)),
        edit_event(EditCommand::InsertString("QUICK".to_string()))
    );

    // Past the timeout the single binding fires, then the key stands alone.
    assert_eq!(
        mode.parse_event(chord_test_key(KeyCode::Char('x'), KeyModifiers::CONTROL)),
        ReedlineEvent::Pending
    );
    std::thread::sleep(TEST_KEYSEQ_TIMEOUT + std::time::Duration::from_millis(50));
    match mode.parse_event(chord_test_key(KeyCode::Char('z'), KeyModifiers::NONE)) {
        ReedlineEvent::Multiple(events) => assert!(
            events.contains(&edit_event(EditCommand::InsertString("SINGLE".to_string()))),
            "the expired prefix replays its own binding: {events:?}"
        ),
        other => panic!("expected the single binding then the key, got {other:?}"),
    }
}

#[test]
fn chord_prefix_expires_after_the_keyseq_timeout() {
    use crossterm29::event::{Event, KeyCode as Code, KeyEvent, KeyModifiers as Mods};
    let inner = Emacs::new(default_emacs_keybindings());
    let chords = vec![ChordBinding {
        keys: vec![
            (Mods::CONTROL, Code::Char('x')),
            (Mods::NONE, Code::Char('z')),
        ],
        event: edit_event(EditCommand::InsertString("QUICK".to_string())),
    }];
    let mut mode = ChordEditMode::new(
        Box::new(inner),
        chords,
        HashSet::new(),
        None,
        TEST_KEYSEQ_TIMEOUT,
    );
    let key = |code, modifiers| {
        ReedlineRawEvent::try_from(Event::Key(KeyEvent::new(code, modifiers))).unwrap()
    };
    // Inside the window: parked, then completed.
    assert_eq!(
        mode.parse_event(key(Code::Char('x'), Mods::CONTROL)),
        ReedlineEvent::Pending
    );
    assert_eq!(
        mode.parse_event(key(Code::Char('z'), Mods::NONE)),
        edit_event(EditCommand::InsertString("QUICK".to_string()))
    );
    // Past the window: the prefix is replayed on its own, the key is fresh.
    assert_eq!(
        mode.parse_event(key(Code::Char('x'), Mods::CONTROL)),
        ReedlineEvent::Pending
    );
    std::thread::sleep(TEST_KEYSEQ_TIMEOUT + std::time::Duration::from_millis(50));
    let event = mode.parse_event(key(Code::Char('z'), Mods::NONE));
    assert_ne!(
        event,
        edit_event(EditCommand::InsertString("QUICK".to_string())),
        "an expired prefix must not complete a chord"
    );
}

#[test]
fn chord_index_matches_exact_prefix_and_mismatch() {
    let chord = |keys: &[(KeyModifiers, KeyCode)], text: &str| ChordBinding {
        keys: keys.to_vec(),
        event: edit_event(EditCommand::InsertString(text.to_string())),
    };
    let ctrl_x = (KeyModifiers::CONTROL, KeyCode::Char('x'));
    let z = (KeyModifiers::NONE, KeyCode::Char('z'));
    let e = (KeyModifiers::NONE, KeyCode::Char('e'));
    let ctrl_a = (KeyModifiers::CONTROL, KeyCode::Char('a'));
    let b = (KeyModifiers::NONE, KeyCode::Char('b'));
    let index = ChordIndex::new(&[
        chord(&[ctrl_x, z], "first"),
        // Duplicate sequences keep the LAST binding (niubash#848):
        // the vec is built lowest-layer-first in the DESIGN §5.3
        // order, so the later entry is the higher layer's win —
        // the flat keymap's last-write-wins, not the old
        // `iter().find()` first-match scan.
        chord(&[ctrl_x, z], "second"),
        chord(&[ctrl_x, z, e], "longer"),
        chord(&[ctrl_a, b], "other"),
    ]);

    assert_eq!(
        index.exact(&[ctrl_x, z]),
        Some(edit_event(EditCommand::InsertString("second".to_string())))
    );
    assert_eq!(
        index.exact(&[ctrl_x, z, e]),
        Some(edit_event(EditCommand::InsertString("longer".to_string())))
    );
    assert_eq!(index.exact(&[ctrl_x]), None, "only full sequences match");
    assert_eq!(index.exact(&[ctrl_x, z, e, z]), None);

    assert!(index.is_prefix(&[ctrl_x]));
    assert!(
        index.is_prefix(&[]),
        "the empty prefix keeps the old scan's edge case"
    );
    assert!(
        index.is_prefix(&[ctrl_x, z]),
        "an exact sequence that prefixes a longer chord still waits"
    );
    assert!(index.is_prefix(&[ctrl_a]));
    assert!(
        !index.is_prefix(&[ctrl_x, z, e]),
        "a leaf chord is not a prefix"
    );
    assert!(!index.is_prefix(&[ctrl_x, b]), "mismatched tail");
    assert!(!index.is_prefix(&[e]), "unrelated key");
}

/// niubash#848: the chord vec is built lowest-layer-first in the
/// DESIGN §5.3 order (GNU defaults < engine `bind` script chords <
/// plugin chords), and the index resolves an exact sequence to the
/// HIGHEST layer that claimed it — a plugin `rl_bind_keyseq` on a
/// GNU/engine-claimed sequence (here C-x e, the GNU kbd-macro
/// chord) must fire, not die behind the default. Before the fix
/// the order was engine → GNU → plugin with first-match kept, so
/// the plugin chord never won.
#[test]
fn issue848_plugin_chord_beats_gnu_and_engine_chords() {
    let chord = |keys: &[(KeyModifiers, KeyCode)], text: &str| ChordBinding {
        keys: keys.to_vec(),
        event: edit_event(EditCommand::InsertString(text.to_string())),
    };
    let cx_e = [
        (KeyModifiers::CONTROL, KeyCode::Char('x')),
        (KeyModifiers::CONTROL, KeyCode::Char('e')),
    ];
    // The build order `build_edit_mode` now produces: defaults,
    // then engine, then plugin.
    let index = ChordIndex::new(&[
        chord(&cx_e, "gnu-default"),
        chord(&cx_e, "engine-bind"),
        chord(&cx_e, "plugin"),
    ]);
    assert_eq!(
        index.exact(&cx_e),
        Some(edit_event(EditCommand::InsertString("plugin".to_string()))),
        "the plugin (highest) layer must win the claimed sequence"
    );
    // Without a plugin claim the engine (Script) still beats the
    // GNU default, per the same §5.3 order.
    let index = ChordIndex::new(&[chord(&cx_e, "gnu-default"), chord(&cx_e, "engine-bind")]);
    assert_eq!(
        index.exact(&cx_e),
        Some(edit_event(EditCommand::InsertString(
            "engine-bind".to_string()
        )))
    );
    // And the real GNU defaults really do claim the C-x family
    // (the kbd-macro spelling C-x e is pushed unconditionally by
    // `gnu_default_chord_bindings`), so the collision class above
    // is the live one, not a synthetic shape.
    let cx_macro_e = [
        (KeyModifiers::CONTROL, KeyCode::Char('x')),
        (KeyModifiers::NONE, KeyCode::Char('e')),
    ];
    assert!(
        gnu_default_chord_bindings()
            .iter()
            .any(|binding| binding.keys == cx_macro_e),
        "GNU defaults claim C-x e (call-last-kbd-macro)"
    );
}

/// niubash#851: the vi chord layer must carry the GNU C-x chords
/// too — `gnu_default_chord_bindings` used to be fed only into
/// the emacs arm, so under `set -o vi` C-x C-r / C-x C-e and the
/// kbd-macro chords did not exist, while GNU's vi maps carry
/// them.
#[test]
fn issue851_vi_chords_carry_the_gnu_cx_family() {
    let config = NativeWidgetConfig::default();
    let (_, _, parts) = build_edit_mode(
        EditorMode::Vi,
        &config,
        &[],
        &[],
        &[],
        0,
        CompletionInteraction::Insert,
    );
    let cx_macro_e = [
        (KeyModifiers::CONTROL, KeyCode::Char('x')),
        (KeyModifiers::NONE, KeyCode::Char('e')),
    ];
    assert!(
        parts.chords.iter().any(|chord| chord.keys == cx_macro_e),
        "vi chords must include the GNU C-x e kbd-macro chord, got {} chords",
        parts.chords.len()
    );
    // And the vi set is a superset of the GNU defaults layer,
    // exactly like the emacs arm's.
    for gnu in gnu_default_chord_bindings() {
        assert!(
            parts.chords.iter().any(|chord| chord.keys == gnu.keys),
            "vi chords missing GNU default {:?}",
            gnu.keys
        );
    }
}

/// niubash#852: the paste-chunk fallback arms on dumb-class
/// terminals (no bracketed paste: a pasted newline would execute
/// its line-by-line), and ONLY there — capable terminals and an
/// unset TERM keep the bracketed-paste path untouched.
#[test]
fn issue852_dumb_term_arms_the_paste_chunk_fallback() {
    assert!(term_is_dumb_class(Some("dumb")));
    assert!(term_is_dumb_class(Some("DUMB")));
    assert!(term_is_dumb_class(Some("unknown")));
    assert!(term_is_dumb_class(Some("dumb-color")));
    assert!(!term_is_dumb_class(Some("xterm-256color")));
    assert!(!term_is_dumb_class(Some("screen")));
    assert!(!term_is_dumb_class(Some("linux")));
    assert!(!term_is_dumb_class(Some("")));
    assert!(!term_is_dumb_class(None));
}

#[test]
fn zero_keyseq_timeout_waits_forever() {
    let inner = Emacs::new(default_emacs_keybindings());
    let chords = vec![ChordBinding {
        keys: vec![
            (KeyModifiers::CONTROL, KeyCode::Char('x')),
            (KeyModifiers::NONE, KeyCode::Char('z')),
        ],
        event: edit_event(EditCommand::InsertString("QUICK".to_string())),
    }];
    let mut mode = ChordEditMode::new(
        Box::new(inner),
        chords,
        HashSet::new(),
        None,
        Duration::ZERO,
    );
    assert_eq!(
        mode.parse_event(chord_test_key(KeyCode::Char('x'), KeyModifiers::CONTROL)),
        ReedlineEvent::Pending
    );
    std::thread::sleep(TEST_KEYSEQ_TIMEOUT + std::time::Duration::from_millis(50));
    assert_eq!(
        mode.parse_event(chord_test_key(KeyCode::Char('z'), KeyModifiers::NONE)),
        edit_event(EditCommand::InsertString("QUICK".to_string())),
        "0 is readline's wait-forever spelling"
    );
}

#[test]
fn custom_keyseq_timeout_replaces_the_default_window() {
    let inner = Emacs::new(default_emacs_keybindings());
    let chords = vec![ChordBinding {
        keys: vec![
            (KeyModifiers::CONTROL, KeyCode::Char('x')),
            (KeyModifiers::NONE, KeyCode::Char('z')),
        ],
        event: edit_event(EditCommand::InsertString("QUICK".to_string())),
    }];
    let mut mode = ChordEditMode::new(
        Box::new(inner),
        chords,
        HashSet::new(),
        None,
        Duration::from_millis(40),
    );
    assert_eq!(
        mode.parse_event(chord_test_key(KeyCode::Char('x'), KeyModifiers::CONTROL)),
        ReedlineEvent::Pending
    );
    std::thread::sleep(Duration::from_millis(80));
    let event = mode.parse_event(chord_test_key(KeyCode::Char('z'), KeyModifiers::NONE));
    assert_ne!(
        event,
        edit_event(EditCommand::InsertString("QUICK".to_string())),
        "the configured 40 ms window must expire before 80 ms"
    );
}

#[test]
fn chord_edit_mode_normalizes_capslock_control_and_alt_chars() {
    let inner = Emacs::new(default_emacs_keybindings());
    let chords = vec![ChordBinding {
        keys: vec![
            (KeyModifiers::CONTROL, KeyCode::Char('x')),
            (KeyModifiers::CONTROL, KeyCode::Char('t')),
        ],
        event: ReedlineEvent::ExecuteHostCommand("__niu_bindx 0".to_string()),
    }];
    let mut mode = ChordEditMode::new(
        Box::new(inner),
        chords,
        HashSet::new(),
        None,
        TEST_KEYSEQ_TIMEOUT,
    );
    // CapsLock on Windows conhost delivers uppercase Char('X')/Char('T')
    // with CONTROL and no SHIFT; both must match the lowercase chord.
    assert_eq!(
        mode.parse_event(chord_test_key(KeyCode::Char('X'), KeyModifiers::CONTROL)),
        ReedlineEvent::Pending
    );
    assert_eq!(
        mode.parse_event(chord_test_key(KeyCode::Char('T'), KeyModifiers::CONTROL)),
        ReedlineEvent::ExecuteHostCommand("__niu_bindx 0".to_string())
    );
}

#[test]
fn collect_chord_bindings_carries_events_and_bindx_indices() {
    use rubash::api::{BindEntryView as BindEntry, BindKindView as BindKind};
    let entries = vec![
        BindEntry {
            keyseq: r"\C-t".to_string(),
            bytes: decode_keyseq_bytes(r"\C-t").unwrap_or_default(),
            kind: BindKind::Execute {
                command: "flat".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        },
        BindEntry {
            keyseq: r"\C-x\C-e".to_string(),
            bytes: decode_keyseq_bytes(r"\C-x\C-e").unwrap_or_default(),
            kind: BindKind::Execute {
                command: "chord".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        },
        BindEntry {
            keyseq: r"\C-x\C-r".to_string(),
            bytes: decode_keyseq_bytes(r"\C-x\C-r").unwrap_or_default(),
            kind: BindKind::Macro {
                text: "reload".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        },
    ];
    let (chords, _) = collect_chord_bindings(&entries, NativeKeymapTarget::Emacs, 0);
    assert_eq!(chords.len(), 2);
    assert_eq!(
        chords[0].event,
        ReedlineEvent::ExecuteHostCommand(format!("{BINDX_HOST_COMMAND_PREFIX}1"))
    );
    assert_eq!(
        chords[1].event,
        edit_event(EditCommand::InsertString("reload".to_string()))
    );
}

#[test]
fn char_offset_to_byte_walks_multibyte_boundaries() {
    assert_eq!(char_offset_to_byte("", 0), 0);
    assert_eq!(char_offset_to_byte("abc", 1), 1);
    assert_eq!(char_offset_to_byte("abc", 9), 3, "clamps past end");
    // READLINE_POINT is a CHARACTER offset (bashline.c:4540
    // readline_get_char_offset): two CJK chars in, byte 6 out.
    assert_eq!(char_offset_to_byte("中文x", 2), 6);
    assert_eq!(char_offset_to_byte("中文x", 3), 7);
}

#[test]
fn engine_bind_entries_mirror_into_reedline_keybindings() {
    let mut keybindings = default_emacs_keybindings();
    let entries = vec![
        rubash::api::BindEntryView {
            keyseq: r#"\C-r"#.to_string(),
            bytes: decode_keyseq_bytes(r#"\C-r"#).unwrap_or_default(),
            kind: rubash::api::BindKindView::Execute {
                command: "__fzf_history__".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        },
        rubash::api::BindEntryView {
            keyseq: r#"\C-t"#.to_string(),
            bytes: decode_keyseq_bytes(r#"\C-t"#).unwrap_or_default(),
            kind: rubash::api::BindKindView::Macro {
                text: "ins-macro".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        },
        rubash::api::BindEntryView {
            keyseq: r#"\C-o"#.to_string(),
            bytes: decode_keyseq_bytes(r#"\C-o"#).unwrap_or_default(),
            kind: rubash::api::BindKindView::Function {
                name: "accept-line".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        },
        // Unknown readline function name: GNU silently drops it
        // (wt100 probe), so the bridge reports it unusable.
        rubash::api::BindEntryView {
            keyseq: r#"\C-g"#.to_string(),
            bytes: decode_keyseq_bytes(r#"\C-g"#).unwrap_or_default(),
            kind: rubash::api::BindKindView::Function {
                name: "no-such-fn".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        },
        // Multi-key sequence: reedline cannot represent it.
        rubash::api::BindEntryView {
            keyseq: r#"\C-x\C-f"#.to_string(),
            bytes: decode_keyseq_bytes(r#"\C-x\C-f"#).unwrap_or_default(),
            kind: rubash::api::BindKindView::Execute {
                command: "multi".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        },
        // vi-insert keymap entry must not land on the emacs keymap
        // (\C-6 is unbound in the emacs defaults, so a hit would be
        // ours and ours alone).
        rubash::api::BindEntryView {
            keyseq: r#"\C-6"#.to_string(),
            bytes: decode_keyseq_bytes(r#"\C-6"#).unwrap_or_default(),
            kind: rubash::api::BindKindView::Execute {
                command: "vi-only".to_string(),
            },
            keymap: "vi-insert".to_string(),
            dump: String::new(),
        },
    ];

    let unusable =
        add_engine_bind_keybindings(&mut keybindings, NativeKeymapTarget::Emacs, &entries);

    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('r')),
        Some(ReedlineEvent::ExecuteHostCommand(
            "__niu_bindx 0".to_string()
        ))
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('t')),
        Some(edit_event(EditCommand::InsertString(
            "ins-macro".to_string()
        )))
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('o')),
        Some(ReedlineEvent::Enter)
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('6')),
        None,
        "vi-insert entry must not bind on the emacs keymap"
    );
    assert_eq!(
        unusable,
        vec![UnusableBind {
            keyseq: r"\C-g".to_string(),
            reason: UnusableBindReason::Other,
        }],
        "the chord entry is delivered by the chord layer, not dropped"
    );
}

/// The keyseqs out of an unusable list that the bridge would
/// actually print as startup warnings (niubash#612).
fn warned_keyseqs(unusable: &[UnusableBind]) -> Vec<&str> {
    unusable
        .iter()
        .filter(|bind| !bind.reason.is_structural())
        .map(|bind| bind.keyseq.as_str())
        .collect()
}

// niubash#612, motivating instance: the two workaround shapes in
// fzf's `--bash` script (a chained-sequence bind and the `\C-z`
// editing-mode toggles) are recorded with structural reasons and
// produce no warning, while the same script's working `bind -x`
// entries still mirror.
#[test]
fn issue612_fzf_workaround_binds_drop_silently() {
    use rubash::api::{BindEntryView as BindEntry, BindKindView as BindKind};
    let function = |keyseq: &str, keymap: &str, name: &str| BindEntry {
        keyseq: keyseq.to_string(),
        bytes: decode_keyseq_bytes(keyseq).unwrap_or_default(),
        kind: BindKind::Function {
            name: name.to_string(),
        },
        keymap: keymap.to_string(),
        dump: String::new(),
    };
    // Verbatim from fzf 0.74.5 `shell/key-bindings.bash`.
    let workarounds = vec![
        function(r"\C-\e(", "emacs-standard", "redraw-current-line"),
        function(r"\C-z", "vi-command", "emacs-editing-mode"),
        function(r"\C-z", "vi-insert", "emacs-editing-mode"),
        function(r"\C-z", "emacs-standard", "vi-editing-mode"),
    ];
    // Nothing in fzf's workaround set is dropped any more: the `\C-z`
    // toggles map onto `SwitchMode`, and the `\C-\e(` chord is
    // delivered by `ChordEditMode`.

    for (target, mut keybindings, expected) in [
        (
            NativeKeymapTarget::Emacs,
            default_emacs_keybindings(),
            Vec::new(),
        ),
        (
            NativeKeymapTarget::ViInsert,
            default_vi_insert_keybindings(),
            Vec::new(),
        ),
        (
            NativeKeymapTarget::ViNormal,
            default_vi_normal_keybindings(),
            Vec::new(),
        ),
    ] {
        let unusable = add_engine_bind_keybindings(&mut keybindings, target, &workarounds);
        assert_eq!(unusable, expected, "recorded list on {target:?}");
        assert_eq!(
            warned_keyseqs(&unusable),
            Vec::<&str>::new(),
            "no warnings on {target:?}"
        );
    }

    // The same script's working binds are untouched: they land as
    // bindx host-command triggers at their registry indices.
    let mut keybindings = default_emacs_keybindings();
    let mut entries = vec![
        BindEntry {
            keyseq: r"\C-t".to_string(),
            bytes: decode_keyseq_bytes(r"\C-t").unwrap_or_default(),
            kind: BindKind::Execute {
                command: "fzf-file-widget".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        },
        BindEntry {
            keyseq: r"\C-r".to_string(),
            bytes: decode_keyseq_bytes(r"\C-r").unwrap_or_default(),
            kind: BindKind::Execute {
                command: "__fzf_history__".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        },
        BindEntry {
            keyseq: r"\ec".to_string(),
            bytes: decode_keyseq_bytes(r"\ec").unwrap_or_default(),
            kind: BindKind::Execute {
                command: "__fzf_cd__".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        },
    ];
    entries.extend(workarounds);
    let unusable =
        add_engine_bind_keybindings(&mut keybindings, NativeKeymapTarget::Emacs, &entries);
    assert_eq!(warned_keyseqs(&unusable), Vec::<&str>::new());
    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('t')),
        Some(ReedlineEvent::ExecuteHostCommand(
            "__niu_bindx 0".to_string()
        ))
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('r')),
        Some(ReedlineEvent::ExecuteHostCommand(
            "__niu_bindx 1".to_string()
        ))
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('c')),
        Some(ReedlineEvent::ExecuteHostCommand(
            "__niu_bindx 2".to_string()
        ))
    );
}

// niubash#630 closed both structural classes: chained sequences are
// delivered by `ChordEditMode` (the chord layer), editing-mode toggles
// by `SwitchMode`, and `redraw-current-line` maps to `Repaint`. What
// still warns is exactly what a user can act on: an unknown function
// and a genuinely undeliverable byte shape. (A dangling modifier
// used to be the "malformed" case; since GAP-3 the engine's
// canonical bytes rule, and GNU reads it as C-@ — it binds.)
#[test]
fn issue612_structural_classes_are_gone() {
    use rubash::api::{BindEntryView as BindEntry, BindKindView as BindKind};
    let mut keybindings = default_emacs_keybindings();
    let entries = vec![
        // A chord: delivered by the chord layer, never dropped.
        BindEntry {
            keyseq: r"\C-x\C-a".to_string(),
            bytes: decode_keyseq_bytes(r"\C-x\C-a").unwrap_or_default(),
            kind: BindKind::Execute {
                command: "hypothetical-tool-cmd".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        },
        // A chord macro, same.
        BindEntry {
            keyseq: r"\C-b\C-b".to_string(),
            bytes: decode_keyseq_bytes(r"\C-b\C-b").unwrap_or_default(),
            kind: BindKind::Macro {
                text: "xx".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        },
        // A mode toggle: maps to SwitchMode.
        BindEntry {
            keyseq: r"\C-q".to_string(),
            bytes: decode_keyseq_bytes(r"\C-q").unwrap_or_default(),
            kind: BindKind::Function {
                name: "vi-editing-mode".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        },
        // A deliverable readline function: maps to Repaint.
        BindEntry {
            keyseq: r"\C-y".to_string(),
            bytes: decode_keyseq_bytes(r"\C-y").unwrap_or_default(),
            kind: BindKind::Function {
                name: "redraw-current-line".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        },
        // Unknown function name: actionable, still warns.
        BindEntry {
            keyseq: r"\C-g".to_string(),
            bytes: decode_keyseq_bytes(r"\C-g").unwrap_or_default(),
            kind: BindKind::Function {
                name: "no-such-fn".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        },
        // Dangling modifier: the retired host decoder called
        // this malformed and warned; the engine's canonical
        // bytes are the authority since GAP-3, and GNU
        // processes an incomplete `\C-` prefix as the prefix
        // for '\0' (rl_translate_keyseq, bind.c:516) — byte
        // 0x00, the deliverable C-@ key. It binds, silently.
        BindEntry {
            keyseq: r"\C-".to_string(),
            bytes: vec![0x00],
            kind: BindKind::Execute {
                command: "nul-cmd".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        },
    ];
    let unusable =
        add_engine_bind_keybindings(&mut keybindings, NativeKeymapTarget::Emacs, &entries);
    let reasons: Vec<UnusableBindReason> = unusable.iter().map(|bind| bind.reason).collect();
    assert_eq!(reasons, vec![UnusableBindReason::Other]);
    assert_eq!(warned_keyseqs(&unusable), vec![r"\C-g"]);
    // The dangling-`\C-` entry (index 5) landed on C-@.
    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char(' ')),
        Some(ReedlineEvent::ExecuteHostCommand(format!(
            "{BINDX_HOST_COMMAND_PREFIX}5"
        )))
    );
}

#[test]
fn engine_keymap_targets_split_vi_insert_and_normal() {
    // GAP-3 re-home: the old pin's `None` case (a no-`-m`
    // entry) no longer exists in the type — the bind view
    // carries the resolved name such an entry is stamped
    // with, "emacs-standard" under an emacs session.
    assert!(engine_keymap_applies(
        "emacs-standard",
        NativeKeymapTarget::Emacs
    ));
    assert!(!engine_keymap_applies(
        "emacs-standard",
        NativeKeymapTarget::ViInsert
    ));
    assert!(engine_keymap_applies(
        "vi-insert",
        NativeKeymapTarget::ViInsert
    ));
    assert!(engine_keymap_applies("vi", NativeKeymapTarget::ViNormal));
    assert!(engine_keymap_applies(
        "vi-command",
        NativeKeymapTarget::ViNormal
    ));
    assert!(!engine_keymap_applies(
        "vi-insert",
        NativeKeymapTarget::ViNormal
    ));
    assert!(engine_keymap_applies(
        "emacs-meta",
        NativeKeymapTarget::Emacs
    ));
}

// niubash#630, Appendix A snapshot-equivalence pin: with no
// engine binds and no precedence overlap, the layered registry
// build must produce exactly the keymap the pre-registry build
// order produced — the refactor is a move, not a behavior change.
#[test]
fn issue630_layered_build_matches_legacy_order() {
    let config = NativeWidgetConfig {
        enabled: true,
        presets: vec!["autosuggestions".to_string()],
        import_bindkeys: true,
    };
    let bundle = vec![native_widget_binding("^ ", None, "autosuggest-accept")];
    let user = vec![native_widget_binding("^F", None, "autosuggest-accept")];
    for (defaults, target, mode) in [
        (
            default_emacs_keybindings(),
            NativeKeymapTarget::Emacs,
            crate::keymap_registry::KeymapMode::Emacs,
        ),
        (
            default_vi_insert_keybindings(),
            NativeKeymapTarget::ViInsert,
            crate::keymap_registry::KeymapMode::ViInsert,
        ),
        (
            default_vi_normal_keybindings(),
            NativeKeymapTarget::ViNormal,
            crate::keymap_registry::KeymapMode::ViNormal,
        ),
    ] {
        // The pre-registry build order, verbatim, plus the
        // niubash#765/#766/#767 host-command defaults (a host
        // baseline layer the registry build gained with this
        // batch; the order relative to the other baseline
        // layers is the snapshot pin).
        let mut legacy = defaults.clone();
        add_menu_keybindings(&mut legacy, CompletionInteraction::Insert);
        add_system_clipboard_keybindings(&mut legacy);
        add_gnu_command_default_keybindings(&mut legacy, target);
        add_native_widget_keybindings(&mut legacy, target, &config, &bundle);
        add_bundle_widget_keybindings(&mut legacy, target, &config, &bundle);
        add_user_widget_keybindings(&mut legacy, &user);
        add_engine_bind_keybindings(&mut legacy, target, &[]);

        let (built, entries, dropped) = build_keymap_for_target(
            defaults,
            target,
            mode,
            &config,
            &bundle,
            &user,
            &[],
            CompletionInteraction::Insert,
        );
        assert_eq!(
            built.get_keybindings(),
            legacy.get_keybindings(),
            "keymap drift on {target:?}"
        );
        assert!(dropped.is_empty(), "no drops without engine binds");
        assert_eq!(
            entries.len(),
            built.get_keybindings().len(),
            "the registry lists exactly the effective table on {target:?}"
        );
    }
}

// niubash#630, the one deliberate precedence change (DESIGN §5.3):
// a user binding (NIU_BINDKEYS) now beats a script `bind` on the
// same key — before the registry build, the engine pass ran last
// and silently overrode the user. The registry records the win
// and what it shadowed.
#[test]
fn issue630_user_binding_beats_script_binding() {
    use rubash::api::{BindEntryView as BindEntry, BindKindView as BindKind};
    let config = NativeWidgetConfig::default();
    let engine = vec![BindEntry {
        keyseq: r"\C-g".to_string(),
        bytes: decode_keyseq_bytes(r"\C-g").unwrap_or_default(),
        kind: BindKind::Execute {
            command: "script-widget".to_string(),
        },
        keymap: "emacs-standard".to_string(),
        dump: String::new(),
    }];
    let user = vec![native_widget_binding("^G", None, "accept-line")];
    let (built, entries, dropped) = build_keymap_for_target(
        default_emacs_keybindings(),
        NativeKeymapTarget::Emacs,
        crate::keymap_registry::KeymapMode::Emacs,
        &config,
        &[],
        &user,
        &engine,
        CompletionInteraction::Insert,
    );
    assert!(dropped.is_empty());
    assert_eq!(
        built.find_binding(KeyModifiers::CONTROL, KeyCode::Char('g')),
        Some(ReedlineEvent::Enter),
        "the user's binding wins the slot"
    );
    let row = entries
        .iter()
        .find(|entry| entry.key_display == "\"\\C-g\"")
        .expect("registry row for the contested key");
    assert_eq!(
        row.source,
        crate::keymap_registry::KeymapSource::User {
            via: crate::keymap_registry::UserBindingVia::NiuBindkeys
        }
    );
    assert_eq!(
        row.shadowed,
        Some(crate::keymap_registry::KeymapSource::Script)
    );
    assert_eq!(row.action, "accept line");
}

// niubash#630: the recorded half of the bridge — dropped records
// classify by shape (DESIGN §6.1), and a key-script macro is
// recorded as mirrored-with-loss while its translation stays the
// pre-K3 literal insert.
#[test]
fn issue630_dropped_records_classify_by_shape() {
    use crate::keymap_registry::{DroppedKind, DroppedReason};
    use rubash::api::{BindEntryView as BindEntry, BindKindView as BindKind};
    let entry = |keyseq: &str, kind: BindKind| BindEntry {
        keyseq: keyseq.to_string(),
        bytes: decode_keyseq_bytes(keyseq).unwrap_or_default(),
        kind,
        keymap: "emacs-standard".to_string(),
        dump: String::new(),
    };
    let engine = vec![
        entry(
            r"\C-\e(",
            BindKind::Function {
                name: "redraw-current-line".to_string(),
            },
        ),
        entry(
            r"\C-z",
            BindKind::Function {
                name: "vi-editing-mode".to_string(),
            },
        ),
        // zoxide's response-sequence trick (DESIGN §3 #5).
        entry(
            r"\e[0n",
            BindKind::Execute {
                command: "__zoxide_hook".to_string(),
            },
        ),
        entry(
            r"\C-g",
            BindKind::Function {
                name: "no-such-readline-function".to_string(),
            },
        ),
        // fzf's Alt-C macro (DESIGN §3 #7): control escapes and a
        // command substitution — a key script, not text.
        entry(
            r"\ec",
            BindKind::Macro {
                text: r" \C-b\C-k \C-u`__fzf_cd__`\e\C-e".to_string(),
            },
        ),
        // The same macro in its stored form: the engine has
        // already translated the escapes to raw control bytes.
        entry(
            r"\C-x",
            BindKind::Macro {
                text: " \u{2}\u{b} __fzf_cd__".to_string(),
            },
        ),
    ];
    let (built, _entries, dropped) = build_keymap_for_target(
        default_emacs_keybindings(),
        NativeKeymapTarget::Emacs,
        crate::keymap_registry::KeymapMode::Emacs,
        &NativeWidgetConfig::default(),
        &[],
        &[],
        &engine,
        CompletionInteraction::Insert,
    );
    let shapes: Vec<(&str, DroppedReason)> = dropped
        .iter()
        .map(|bind| (bind.keyseq.as_str(), bind.reason))
        .collect();
    assert_eq!(
        shapes,
        vec![
            (r"\e[0n", DroppedReason::ResponseSequence),
            (r"\C-g", DroppedReason::UnknownFunction),
        ],
        "the chord, the mode toggle and both macros are delivered now"
    );
    assert_eq!(dropped[0].kind, DroppedKind::Execute);
    // K3: a script macro is replay, not literal text. The written
    // `\ec` form decodes to the same bytes the stored form carries:
    // space, C-b, C-k, C-u, `__fzf_cd__`, Alt-Ctrl-e — a
    // `KeySequence`, not an InsertString.
    let alt_c = built
        .find_binding(KeyModifiers::ALT, KeyCode::Char('c'))
        .expect("the fzf macro stays bound");
    let ReedlineEvent::KeySequence(keys) = alt_c else {
        panic!("the script macro replays, it does not insert text: {alt_c:?}")
    };
    assert!(keys.iter().any(|key| {
        key.modifier == KeyModifiers::CONTROL && key.key_code == KeyCode::Char('b')
    }));
    // The stored form (raw control bytes) decodes identically.
    let ctrl_x = built
        .find_binding(KeyModifiers::CONTROL, KeyCode::Char('x'))
        .expect("the stored-form macro stays bound");
    assert!(
        matches!(ctrl_x, ReedlineEvent::KeySequence(_)),
        "raw-byte macros replay too: {ctrl_x:?}"
    );
}

// niubash#834: entries the keymap filter used to swallow before
// any recording path — a typo'd `-m` name, a bind for the
// session's inactive keymap, a no-`-m` bind under `set -o vi` —
// now land in the registry's dropped records, classified by
// whether the keymap name exists at all.
#[test]
fn issue834_keymap_filtered_binds_are_recorded() {
    use crate::keymap_registry::{DroppedReason, KeymapMode};
    use rubash::api::{BindEntryView as BindEntry, BindKindView as BindKind};
    let entry = |keyseq: &str, keymap: Option<&str>, name: &str| BindEntry {
        keyseq: keyseq.to_string(),
        bytes: decode_keyseq_bytes(keyseq).unwrap_or_default(),
        kind: BindKind::Function {
            name: name.to_string(),
        },
        keymap: keymap.unwrap_or("emacs-standard").to_string(),
        dump: String::new(),
    };
    let dropped_for = |target: NativeKeymapTarget, mode: KeymapMode, engine: &[BindEntry]| {
        let defaults = match target {
            NativeKeymapTarget::Emacs => default_emacs_keybindings(),
            NativeKeymapTarget::ViInsert => default_vi_insert_keybindings(),
            NativeKeymapTarget::ViNormal => default_vi_normal_keybindings(),
        };
        build_keymap_for_target(
            defaults,
            target,
            mode,
            &NativeWidgetConfig::default(),
            &[],
            &[],
            engine,
            CompletionInteraction::Insert,
        )
        .2
    };

    // `bind -m emac` — a keymap name the host does not know.
    let dropped = dropped_for(
        NativeKeymapTarget::Emacs,
        KeymapMode::Emacs,
        &[entry(r"\C-t", Some("emac"), "transpose-chars")],
    );
    assert_eq!(dropped.len(), 1);
    assert_eq!(dropped[0].reason, DroppedReason::KeymapMismatch);
    assert_eq!(dropped[0].keyseq, r"\C-t");

    // A real keymap, but not this session's: `-m vi-insert`
    // under an emacs build.
    let dropped = dropped_for(
        NativeKeymapTarget::Emacs,
        KeymapMode::Emacs,
        &[entry(r"\C-t", Some("vi-insert"), "transpose-chars")],
    );
    assert_eq!(dropped.len(), 1);
    assert_eq!(dropped[0].reason, DroppedReason::NotActiveKeymap);

    // No `-m` at all under a vi build: GNU routes it to the
    // emacs map, which a vi session never builds.
    let dropped = dropped_for(
        NativeKeymapTarget::ViInsert,
        KeymapMode::ViInsert,
        &[entry(r"\C-t", None, "transpose-chars")],
    );
    assert_eq!(dropped.len(), 1);
    assert_eq!(dropped[0].reason, DroppedReason::NotActiveKeymap);

    // A sibling map of the same session is delivery, not a
    // drop: `-m vi-insert` seen from the vi-normal build lands
    // in the insert map.
    let dropped = dropped_for(
        NativeKeymapTarget::ViNormal,
        KeymapMode::ViNormal,
        &[entry(r"\C-t", Some("vi-insert"), "transpose-chars")],
    );
    assert!(
        dropped.is_empty(),
        "a sibling-map bind must not be recorded: {dropped:?}"
    );
}

// niubash#834: the chord layer's silent `continue`s — an unknown
// function name and a keyless `self-insert` — produce dropped
// records; `quoted-insert` stays record-free by design (the
// quote state delivers it).
#[test]
fn issue834_chord_layer_drops_are_recorded() {
    use crate::keymap_registry::DroppedReason;
    use rubash::api::{BindEntryView as BindEntry, BindKindView as BindKind};
    let function = |keyseq: &str, name: &str| BindEntry {
        keyseq: keyseq.to_string(),
        bytes: decode_keyseq_bytes(keyseq).unwrap_or_default(),
        kind: BindKind::Function {
            name: name.to_string(),
        },
        keymap: "emacs-standard".to_string(),
        dump: String::new(),
    };
    let entries = vec![
        function(r"\C-x\C-t", "unknown-fn"),
        // PageUp carries no character of its own.
        function(r"\C-x\e[5~", "self-insert"),
        function(r"\C-x\C-v", "quoted-insert"),
    ];
    let (chords, dropped) = collect_chord_bindings(&entries, NativeKeymapTarget::Emacs, 0);
    assert!(chords.is_empty());
    let shapes: Vec<(&str, DroppedReason)> = dropped
        .iter()
        .map(|bind| (bind.keyseq.as_str(), bind.reason))
        .collect();
    assert_eq!(
        shapes,
        vec![
            (r"\C-x\C-t", DroppedReason::UnknownFunction),
            (r"\C-x\e[5~", DroppedReason::UnknownFunction),
        ]
    );
}

// niubash#834: a bundle widget binding with a malformed key or
// an unknown widget name produces a dropped record (the user
// path's parity), instead of the bundle path's old silent
// return.
#[test]
fn issue834_bundle_widget_binding_drops_are_recorded() {
    use crate::keymap_registry::DroppedReason;
    let binding = |key: &str, widget: &str| NativeWidgetBinding {
        widget: widget.to_string(),
        function: None,
        key: Some(key.to_string()),
        keymap: None,
        source_file: None,
        line: None,
        origin: "test".to_string(),
    };
    let mut keybindings = default_emacs_keybindings();

    // `\C-x\C-f` is a chord — not a single key a bundle binding
    // can carry.
    let drop = apply_bundle_widget_binding(
        &mut keybindings,
        NativeKeymapTarget::Emacs,
        &binding(r"\C-x\C-f", "autosuggest-accept"),
    )
    .expect("a malformed bundle key is recorded");
    assert_eq!(drop.reason, DroppedReason::UnparseableKeyseq);
    assert_eq!(drop.target_name.as_deref(), Some("autosuggest-accept"));

    // An unknown bundle widget name is NOT a drop: on current
    // master semantics any unknown name is a shell-function
    // widget (native_widget_event's default arm), so the bundle
    // path binds it as one. (The tranche's original pin expected
    // an UnknownFunction drop here; that arm of
    // apply_bundle_widget_binding is unreachable since the
    // function-widget default landed. A function widget whose
    // function is missing is recorded by the dead-widget path —
    // see issue834_missing_widget_function_is_a_dead_widget_drop.)
    let bound = apply_bundle_widget_binding(
        &mut keybindings,
        NativeKeymapTarget::Emacs,
        &binding(r"\C-t", "no-such-widget"),
    );
    assert!(bound.is_none());
    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('t')),
        Some(ReedlineEvent::ExecuteHostCommand(format!(
            "{WIDGET_HOST_COMMAND_PREFIX}no-such-widget"
        )))
    );

    // A deliverable binding records nothing and binds.
    let ok = apply_bundle_widget_binding(
        &mut keybindings,
        NativeKeymapTarget::Emacs,
        &binding(r"\C-t", "autosuggest-accept"),
    );
    assert!(ok.is_none());
    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('t')),
        Some(ReedlineEvent::HistoryHintComplete)
    );
}

// niubash#834: a `__niu_widget` sentinel naming a function the
// shell does not have is a surfaced drop (DeadWidget), not a
// swallowed NotSentinel.
#[test]
fn issue834_missing_widget_function_is_a_dead_widget_drop() {
    let shell = Rc::new(RefCell::new(Shell::new().unwrap()));
    let mut editor = Reedline::create();
    let outcome = run_host_sentinel(&shell, &mut editor, "__niu_widget no_such_widget_fn_834");
    assert!(matches!(outcome, SentinelOutcome::DeadWidget));
    // A payload that is not a sentinel at all still falls
    // through untouched.
    let outcome = run_host_sentinel(&shell, &mut editor, "echo hello");
    assert!(matches!(outcome, SentinelOutcome::NotSentinel));
}

// niubash#843(a): the history read no longer collapses a
// backend error into an empty vec — the Result IS the pin: a
// healthy editor answers Ok, and the type forces every caller
// to distinguish failure from "no history".
#[test]
fn issue843_editor_history_entries_distinguishes_error_from_empty() {
    let editor = Reedline::create();
    let entries = editor_history_entries(&editor)
        .expect("a healthy history backend answers Ok, not a collapsed empty vec");
    assert!(entries.is_empty());
}

// niubash#843(d): unknown native-widget preset names are named,
// not silently ignored; the one known preset still binds.
#[test]
fn issue843_unknown_native_widget_presets_are_named() {
    let presets = vec![
        "autosuggestions".to_string(),
        "autosugestions".to_string(),
        "fuzzy".to_string(),
    ];
    assert_eq!(
        unknown_native_widget_presets(&presets),
        vec!["autosugestions", "fuzzy"]
    );
    let mut keybindings = default_emacs_keybindings();
    add_native_widget_preset_keybindings(&mut keybindings, &presets);
    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char(' ')),
        Some(ReedlineEvent::HistoryHintComplete)
    );
}

// niubash#843(e): a layer that REMOVES a slot (the plugin
// layer's rl_unbind_key path) clears the slot's registry stack,
// so `niu help keys` stops listing the key as bound.
#[test]
fn issue843_layer_removal_clears_registry_stack() {
    let mut builder = LayeredKeymap::new(default_emacs_keybindings());
    // Ctrl-R is a reedline default (history search).
    builder.layer(
        crate::keymap_registry::KeymapSource::Script,
        |keybindings| {
            keybindings.remove_binding(KeyModifiers::CONTROL, KeyCode::Char('r'));
        },
    );
    let (keybindings, stacks) = builder.finish();
    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('r')),
        None
    );
    assert!(
        !stacks
            .iter()
            .any(|((modifiers, code), _)| *modifiers == KeyModifiers::CONTROL
                && *code == KeyCode::Char('r')),
        "a removed slot must not keep a registry stack: {stacks:?}"
    );
}

// niubash#843(e): plugin unbinds reach the quote layer — an
// unbound quoted-insert sequence no longer arms the quote.
#[test]
fn issue843_quote_sequences_respect_plugin_unbinds() {
    let ctrl_v = vec![(KeyModifiers::CONTROL, KeyCode::Char('v'))];
    let chord = vec![
        (KeyModifiers::CONTROL, KeyCode::Char('x')),
        (KeyModifiers::CONTROL, KeyCode::Char('v')),
    ];
    let mut sequences = vec![ctrl_v.clone(), chord.clone()];
    retain_unbound_quote_sequences(&mut sequences, &[ctrl_v]);
    assert_eq!(sequences, vec![chord]);
}

// niubash#843(g): a layer that rebinds a slot to the IDENTICAL
// event still wrote last, so the registry stack must record the
// write — a before/after value diff cannot see it, and
// `niu help keys` kept crediting the earlier layer.
#[test]
fn issue843_identical_rebind_records_the_later_layer() {
    use crate::keymap_registry::{entries_from_stacks, KeymapMode, KeymapSource, UserBindingVia};
    let ctrl_r = (KeyModifiers::CONTROL, KeyCode::Char('r'));
    let defaults = default_emacs_keybindings();
    let default_event = defaults
        .find_binding(ctrl_r.0, ctrl_r.1)
        .expect("Ctrl-R is a reedline default");
    assert_eq!(default_event, ReedlineEvent::SearchHistory);
    let user = KeymapSource::User {
        via: UserBindingVia::NiuBindkeys,
    };
    let stack_of = |stacks: &crate::keymap_registry::KeymapStacks| {
        stacks
            .iter()
            .find(|((modifiers, code), _)| (*modifiers, *code) == ctrl_r)
            .map(|(_, stack)| stack.clone())
            .expect("Ctrl-R keeps a registry stack")
    };

    // Cell 1: the script layer rebinds the default's slot to the
    // identical event — attribution must move to the script layer.
    let mut builder = LayeredKeymap::new(defaults.clone());
    builder.layer(KeymapSource::Script, |keybindings| {
        keybindings.add_binding(ctrl_r.0, ctrl_r.1, default_event.clone());
    });
    let (keybindings, stacks) = builder.finish();
    assert_eq!(
        keybindings.find_binding(ctrl_r.0, ctrl_r.1),
        Some(default_event.clone())
    );
    let stack = stack_of(&stacks);
    assert_eq!(
        stack.last().map(|(source, _)| source),
        Some(&KeymapSource::Script),
        "an identical-event rebind is still a write: {stack:?}"
    );
    let entries = entries_from_stacks(KeymapMode::Emacs, stacks, &[]);
    let attributed: Vec<_> = entries
        .iter()
        .filter(|entry| entry.source == KeymapSource::Script)
        .collect();
    assert_eq!(attributed.len(), 1, "exactly the rebound slot moves");
    assert_eq!(attributed[0].shadowed, None);

    // Cell 2: the host baseline moves the slot to a different
    // event, then the user layer rebinds THAT event identically —
    // the user layer wins, and the shadowed report still names
    // the default layer (the nearest lower DIFFERENT event).
    let other_event = ReedlineEvent::CtrlC;
    assert_ne!(other_event, default_event);
    let mut builder = LayeredKeymap::new(defaults.clone());
    builder.layer(KeymapSource::HostBaseline, |keybindings| {
        keybindings.add_binding(ctrl_r.0, ctrl_r.1, other_event.clone());
    });
    builder.layer(user.clone(), |keybindings| {
        keybindings.add_binding(ctrl_r.0, ctrl_r.1, other_event.clone());
    });
    let (_, stacks) = builder.finish();
    let stack = stack_of(&stacks);
    assert_eq!(
        stack.last().map(|(source, _)| source),
        Some(&user),
        "the identical rebind of the new event is the last write: {stack:?}"
    );
    let entries = entries_from_stacks(KeymapMode::Emacs, stacks, &[]);
    let attributed: Vec<_> = entries
        .iter()
        .filter(|entry| entry.source == user)
        .collect();
    assert_eq!(attributed.len(), 1);
    assert_eq!(attributed[0].shadowed, Some(KeymapSource::Default));

    // Cell 3 (control): a value-changing rebind with no identical
    // rewrite keeps the changing layer's attribution.
    let mut builder = LayeredKeymap::new(defaults.clone());
    builder.layer(KeymapSource::HostBaseline, |keybindings| {
        keybindings.add_binding(ctrl_r.0, ctrl_r.1, other_event.clone());
    });
    let (_, stacks) = builder.finish();
    let stack = stack_of(&stacks);
    assert_eq!(
        stack.last().map(|(source, _)| source),
        Some(&KeymapSource::HostBaseline)
    );

    // Cell 4 (control, #843(e) interplay): a removal clears the
    // stack, and a later layer rebinding even the ORIGINAL event
    // starts a fresh stack owned by that layer alone.
    let mut builder = LayeredKeymap::new(defaults.clone());
    builder.layer(KeymapSource::Script, |keybindings| {
        keybindings.remove_binding(ctrl_r.0, ctrl_r.1);
    });
    builder.layer(user.clone(), |keybindings| {
        keybindings.add_binding(ctrl_r.0, ctrl_r.1, default_event.clone());
    });
    let (_, stacks) = builder.finish();
    let stack = stack_of(&stacks);
    assert_eq!(stack, vec![(user, default_event)]);
}

#[test]
fn k3_script_macro_decodes_keystrokes() {
    use rubash::api::{BindEntryView as BindEntry, BindKindView as BindKind};
    // fzf Alt-C, stored form: " \x02\x0b \x15`__fzf_cd__`\x1b\x05\x1br\r"
    // = space C-b C-k space C-u `__fzf_cd__` M-C-e M-r Enter.
    let entry = BindEntry {
        keyseq: r"\ec".to_string(),
        bytes: decode_keyseq_bytes(r"\ec").unwrap_or_default(),
        kind: BindKind::Macro {
            text: " \u{2}\u{b} \u{15}`__fzf_cd__`\u{1b}\u{5}\u{1b}r\r".to_string(),
        },
        keymap: "emacs-standard".to_string(),
        dump: String::new(),
    };
    let (built, _, dropped) = build_keymap_for_target(
        default_emacs_keybindings(),
        NativeKeymapTarget::Emacs,
        crate::keymap_registry::KeymapMode::Emacs,
        &NativeWidgetConfig::default(),
        &[],
        &[],
        std::slice::from_ref(&entry),
        CompletionInteraction::Insert,
    );
    assert!(dropped.is_empty(), "a replayable macro is not dropped");
    let ReedlineEvent::KeySequence(keys) = built
        .find_binding(KeyModifiers::ALT, KeyCode::Char('c'))
        .expect("bound")
    else {
        panic!("expected KeySequence")
    };
    let at = |i: usize| (keys[i].modifier, keys[i].key_code);
    assert_eq!(at(0), (KeyModifiers::NONE, KeyCode::Char(' ')));
    assert_eq!(at(1), (KeyModifiers::CONTROL, KeyCode::Char('b')));
    assert_eq!(at(2), (KeyModifiers::CONTROL, KeyCode::Char('k')));
    assert_eq!(at(4), (KeyModifiers::CONTROL, KeyCode::Char('u')));
    // `__fzf_cd__` is literal text keys, then Alt+Ctrl-e, Alt-r, Enter.
    assert_eq!(
        *keys.last().unwrap(),
        KeyCombination {
            modifier: KeyModifiers::NONE,
            key_code: KeyCode::Enter
        }
    );
    assert!(keys.iter().any(|key| key
        == &KeyCombination {
            modifier: KeyModifiers::CONTROL | KeyModifiers::ALT,
            key_code: KeyCode::Char('e')
        }));
}

// niubash#630, K4: the `[keymap].bind` rule parser takes the bind
// builtin's own argument strings — plain, macro, -x and -m forms —
// through the engine's parsers (no second grammar), and refuses
// everything that cannot register a binding, with the reason.
// niubash#863 GAP-13: the `-m` name check rides the Session face,
// so the test builds one session and passes it in.
#[test]
fn issue630_keymap_bind_rule_parser_forms() {
    use rubash::api::BindKindView as BindKind;
    let session = Session::builder().build().expect("test session builds");
    let entry = parse_keymap_bind_rule(&session, r#""\C-g": redisplay"#).expect("function form");
    assert_eq!(entry.keyseq, r"\C-g");
    assert_eq!(
        entry.kind,
        BindKind::Function {
            name: "redisplay".to_string()
        }
    );
    assert_eq!(entry.keymap, None);

    let entry = parse_keymap_bind_rule(&session, r#""\C-g": "ins-text""#).expect("macro form");
    assert_eq!(
        entry.kind,
        BindKind::Macro {
            text: "ins-text".to_string()
        }
    );

    let entry = parse_keymap_bind_rule(&session, r#"-x "\C-t": my-cmd"#).expect("-x form");
    assert_eq!(entry.keyseq, r"\C-t");
    assert_eq!(
        entry.kind,
        BindKind::Execute {
            command: "my-cmd".to_string()
        }
    );

    let entry =
        parse_keymap_bind_rule(&session, r#"-m vi-insert "\C-g": redisplay"#).expect("-m form");
    assert_eq!(entry.keymap.as_deref(), Some("vi-insert"));

    let entry = parse_keymap_bind_rule(&session, r#"-m emacs-standard -x "\C-r": hist-widget"#)
        .expect("-m + -x form");
    assert_eq!(entry.keymap.as_deref(), Some("emacs-standard"));
    assert_eq!(
        entry.kind,
        BindKind::Execute {
            command: "hist-widget".to_string()
        }
    );

    // Refusals: each names why; none of them parses partially.
    for (spec, needle) in [
        ("", "empty"),
        ("hello", "missing separator"),
        (r#"-r "\C-t""#, "unbind"),
        ("-p", "unsupported bind option"),
        (
            r#"-m no-such-keymap "\C-g": redisplay"#,
            "invalid keymap name",
        ),
        ("set completion-ignore-case on", "readline variables"),
        (r#""\C-g""#, "no key sequence terminator"),
    ] {
        let err = parse_keymap_bind_rule(&session, spec).expect_err("must refuse");
        assert!(
            err.contains(needle),
            "spec {spec:?} refused with {err:?}, expected a mention of {needle:?}"
        );
    }

    // The unbind parser: one key, in bind spelling, quoted or bare;
    // a chain names no single key and is refused whole.
    assert_eq!(
        parse_keymap_unbind_key(r#""\C-t""#),
        Ok((KeyModifiers::CONTROL, KeyCode::Char('t')))
    );
    assert_eq!(
        parse_keymap_unbind_key(r"\C-t"),
        Ok((KeyModifiers::CONTROL, KeyCode::Char('t')))
    );
    assert!(parse_keymap_unbind_key(r#""\C-x\C-f""#).is_err());
    assert!(parse_keymap_unbind_key("").is_err());
}

#[test]
fn keymap_bind_rule_prefix_meta_renders_as_function() {
    // Rendering for `BindingSpec::Keymap` (rubash#2993): `prefix-meta`
    // binds the key to a whole keymap (GNU bind.c:1845 ISKMAP), which
    // the host contract cannot yet value — until rubash#3013 adds a
    // keymap-valued view kind, the rule renders as the `prefix-meta`
    // function name, the same rendering the engine's own view layer
    // chose. This rides the explicit `BindingSpec::Keymap` arm in
    // `parse_keymap_bind_rule` — the test pins that rendering.
    use rubash::api::BindKindView as BindKind;
    let session = Session::builder().build().expect("test session builds");
    let entry =
        parse_keymap_bind_rule(&session, r#""\C-t": prefix-meta"#).expect("prefix-meta form");
    assert_eq!(entry.keyseq, r"\C-t");
    assert_eq!(
        entry.kind,
        BindKind::Function {
            name: "prefix-meta".to_string()
        }
    );
    assert_eq!(entry.keymap, None);
}

#[test]
fn widget_invocation_parse_accepts_only_sentinel_lines() {
    assert_eq!(
        WidgetInvocation::parse("__niu_widget niu_fzf_file"),
        Some(WidgetInvocation {
            function: "niu_fzf_file".to_string()
        })
    );
    assert_eq!(WidgetInvocation::parse("__niu_widget "), None);
    assert_eq!(WidgetInvocation::parse("__niu_widget  spaced name"), None);
    assert_eq!(WidgetInvocation::parse("__niu_widget "), None);
    assert_eq!(WidgetInvocation::parse("echo __niu_widget foo"), None);
    assert_eq!(WidgetInvocation::parse("ls -la"), None);
}

#[test]
fn widget_invocation_parse_handles_multibyte_names() {
    let name = "niu_中文widget";
    assert_eq!(
        WidgetInvocation::parse(&format!("{}{}", WIDGET_HOST_COMMAND_PREFIX, name)),
        Some(WidgetInvocation {
            function: name.to_string()
        })
    );
}

// ---- PasteChunkEditMode (Windows paste-chunk detection, niubash#202/#284) ----
//
// The detection layer is compiled everywhere but armed only when
// `paste_chunk_detection()` is true (Windows, or a dumb-class
// `TERM` on Unix per niubash#852); on capable Unix terminals the
// editor uses bracketed paste and `translate_event` delegates
// untouched. Tests that pin the rewrite state machine are
// therefore Windows-only (`#[cfg(windows)]`); the cross-platform
// wrapper/menu and console-record mapping tests below stay
// runnable on every host.

fn paste_key(
    code: crossterm29::event::KeyCode,
    modifiers: crossterm29::event::KeyModifiers,
) -> ReedlineRawEvent {
    ReedlineRawEvent::try_from(crossterm29::event::Event::Key(
        crossterm29::event::KeyEvent::new(code, modifiers),
    ))
    .expect("press key events convert")
}

/// A detector whose Enter lookahead reads a scripted queue instead of
/// the live console. `events` model what the console input queue holds
/// at the moment the detector decides a bare Enter. Built on the
/// product-default column completion style (niubash#486: its Enter
/// stays bare inside the TAB window — the engine's menu first-refusal
/// commits the highlighted candidate).
fn paste_detector_with_queue(events: Vec<crossterm29::event::Event>) -> PasteChunkEditMode {
    paste_detector_and_queue(events).0
}

/// [`paste_detector_with_queue`] plus the queue's own handle, so a test
/// can feed events as the dispatch progresses — the real console queue
/// keeps growing while the feed arrives (each pasted CRLF queues its LF
/// partner behind its CR).
fn paste_detector_and_queue(
    events: Vec<crossterm29::event::Event>,
) -> (
    PasteChunkEditMode,
    std::sync::Arc<std::sync::Mutex<VecDeque<crossterm29::event::Event>>>,
) {
    paste_detector_and_queue_for_style(events, CompletionStyle::Column)
}

/// [`paste_detector_and_queue`] under an explicit completion style —
/// the niubash#373 dismissal prefix is a GNU-style shape, so the tests
/// that pin it need a GNU detector (niubash#486).
fn paste_detector_and_queue_for_style(
    events: Vec<crossterm29::event::Event>,
    completion_style: CompletionStyle,
) -> (
    PasteChunkEditMode,
    std::sync::Arc<std::sync::Mutex<VecDeque<crossterm29::event::Event>>>,
) {
    use std::sync::{Arc, Mutex};
    let queue = Arc::new(Mutex::new(VecDeque::from(events)));
    let detector = PasteChunkEditMode::with_scripted_queue(
        Box::new(Emacs::new(default_emacs_keybindings())),
        queue.clone(),
        completion_style,
    );
    (detector, queue)
}

/// The common case: the queue behind the Enter is empty (a human's
/// submit, a ConPTY driver's `send_line`, an expect script).
fn paste_detector() -> PasteChunkEditMode {
    paste_detector_with_queue(Vec::new())
}

/// [`paste_detector`] under the GNU completion style — the style whose
/// Enter inside the TAB window still carries the niubash#373 dismissal
/// prefix.
fn gnu_paste_detector() -> PasteChunkEditMode {
    paste_detector_and_queue_for_style(Vec::new(), CompletionStyle::Gnu).0
}

fn cr() -> ReedlineRawEvent {
    paste_key(
        crossterm29::event::KeyCode::Enter,
        crossterm29::event::KeyModifiers::NONE,
    )
}

/// A TAB key press — the completion menu's opener and the start of the
/// dismissal-prefix window (niubash#373).
fn tab() -> ReedlineRawEvent {
    paste_key(
        crossterm29::event::KeyCode::Tab,
        crossterm29::event::KeyModifiers::NONE,
    )
}

/// A Ctrl+R chord — the history-search verb. The ENTER that follows it
/// belongs to the search: the dismissal prefix must never ride it.
fn ctrl_r() -> ReedlineRawEvent {
    paste_key(
        crossterm29::event::KeyCode::Char('r'),
        crossterm29::event::KeyModifiers::CONTROL,
    )
}

#[cfg(windows)]
fn lf() -> ReedlineRawEvent {
    paste_key(
        crossterm29::event::KeyCode::Enter,
        crossterm29::event::KeyModifiers::CONTROL,
    )
}

/// The LF partner as the raw console event the scripted queue holds
/// (`Event::Key`, not the reedline wrapper `lf()` produces).
#[cfg(windows)]
fn lf_key_event() -> crossterm29::event::Event {
    crossterm29::event::Event::Key(crossterm29::event::KeyEvent::new(
        crossterm29::event::KeyCode::Enter,
        crossterm29::event::KeyModifiers::CONTROL,
    ))
}

/// A bare CR as the raw console event the scripted queue holds — the
/// KEY_EVENT record ConPTY synthesizes for a fed `\r` byte and the only
/// line-break shape a Windows Terminal paste delivers (niubash#341).
fn cr_key_event() -> crossterm29::event::Event {
    crossterm29::event::Event::Key(crossterm29::event::KeyEvent::new(
        crossterm29::event::KeyCode::Enter,
        crossterm29::event::KeyModifiers::NONE,
    ))
}

/// A bare text key press as the raw console event.
fn char_key_event(ch: char) -> crossterm29::event::Event {
    crossterm29::event::Event::Key(crossterm29::event::KeyEvent::new(
        crossterm29::event::KeyCode::Char(ch),
        crossterm29::event::KeyModifiers::NONE,
    ))
}

/// Flatten a translated event tree the way reedline's
/// `process_input_batch` flattens `Multiple` before dispatching.
fn flatten_reedline_events(event: ReedlineEvent, out: &mut Vec<ReedlineEvent>) {
    match event {
        ReedlineEvent::Multiple(events) => {
            for event in events {
                flatten_reedline_events(event, out);
            }
        }
        other => out.push(other),
    }
}

/// Drive the detector through reedline's read-loop protocol (reedline
/// 0.50.0 `src/engine.rs`): (R1) batch-read console events and stop the
/// batch at a bare Enter (`completed()`, engine.rs:1052-1067); (R2)
/// convert the WHOLE batch through `parse_event` before dispatching
/// anything (`process_input_batch`, engine.rs:1201-1246); (R3) dispatch
/// until the first `Exits` — a submitted buffer — and drop the rest of
/// the batch (engine.rs:1246-1258). `slices` refill the scripted
/// console queue at batch boundaries, the way a ConPTY feed's write
/// slices keep arriving while the shell processes the previous batch.
/// Returns the submitted buffers in order plus the final unsubmitted
/// buffer. The R1/R2/R3 interplay is where niubash#341 lost bytes: this
/// harness is the protocol-level reproduction.
fn run_reedline_batch_protocol(
    mode: &mut PasteChunkEditMode,
    queue: &std::sync::Arc<std::sync::Mutex<VecDeque<crossterm29::event::Event>>>,
    slices: &mut VecDeque<Vec<crossterm29::event::Event>>,
) -> (Vec<String>, String) {
    let mut submitted = Vec::new();
    let mut buffer = String::new();
    'session: loop {
        // R1, first event of the batch: reedline blocks here; a slice
        // refill models the feed's next write arriving.
        while queue.lock().expect("test queue").is_empty() {
            match slices.pop_front() {
                Some(slice) => {
                    queue.lock().expect("test queue").extend(slice);
                }
                None => break 'session,
            }
        }
        let mut batch: Vec<crossterm29::event::Event> = Vec::new();
        while let Some(event) = queue.lock().expect("test queue").pop_front() {
            let stops_batch = match &event {
                crossterm29::event::Event::Key(key) => is_bare_enter(key),
                _ => false,
            };
            batch.push(event);
            if stops_batch {
                break;
            }
        }
        // R2: the whole batch is converted before anything dispatches.
        let mut flat: Vec<ReedlineEvent> = Vec::new();
        for raw in batch {
            let Ok(raw) = ReedlineRawEvent::try_from(raw) else {
                continue;
            };
            flatten_reedline_events(mode.parse_event(raw), &mut flat);
        }
        // R3: dispatch; the first Exits drops the rest of the batch.
        for event in flat {
            match event {
                ReedlineEvent::Edit(commands) => {
                    for command in commands {
                        match command {
                            EditCommand::InsertChar(c) => buffer.push(c),
                            EditCommand::InsertString(s) => buffer.push_str(&s),
                            other => {
                                panic!("sim: unexpected edit command {other:?}")
                            }
                        }
                    }
                }
                ReedlineEvent::Enter => {
                    submitted.push(std::mem::take(&mut buffer));
                    continue 'session;
                }
                _ => {}
            }
        }
    }
    (submitted, buffer)
}

/// The text the detector's dispatches deliver to the edit buffer across
/// a whole WT KEY_EVENT paste: submitted buffers joined at their Enter
/// boundaries, then the final unsubmitted buffer.
fn reassemble_protocol_text(submitted: &[String], final_buffer: &str) -> String {
    let mut text = submitted.join("\n");
    if !final_buffer.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(final_buffer);
    }
    text
}

/// niubash#341, the owner's Windows Terminal corruption as a
/// protocol-level regression. A WT paste reaches niubash as per-char
/// KEY_EVENT records with a bare CR per line break — no LF partner
/// ever exists, and an empty line is two consecutive CRs (`\r\r`).
/// Sliced the way ConPTY's write slices cut a paste (here: after the
/// empty line, then mid-line), the empty line's second CR used to be
/// parked in the pushback by the Enter probe; reedline translated it
/// into a batch-leading Enter on the next batch, and the first-Exits
/// drop shredded the batch's queued text — `if is_even 10; then`
/// executed as `_even 10; then`. Every byte must survive instead.
#[test]
fn wt_bare_cr_paste_survives_reedline_batch_protocol_341() {
    let script = "}\r\rif is_even 10; then\r  echo \"10 是偶数\"\rfi\r";
    let events: Vec<crossterm29::event::Event> = script
        .chars()
        .map(|ch| match ch {
            '\r' => cr_key_event(),
            other => char_key_event(other),
        })
        .collect();
    // Slice cuts matching the observed corruption: the `\r\r` adjacency
    // lands in one ConPTY write, the next line's prefix in the next.
    let slices: VecDeque<Vec<crossterm29::event::Event>> = VecDeque::from(vec![
        events[0..3].to_vec(),
        events[3..9].to_vec(),
        events[9..].to_vec(),
    ]);
    let (mut detector, queue) = paste_detector_and_queue(Vec::new());
    let mut slices = slices;
    let (submitted, final_buffer) = run_reedline_batch_protocol(&mut detector, &queue, &mut slices);
    let expected = script.replace('\r', "\n");
    let expected = expected.strip_suffix('\n').expect("script ends in a CR");
    let actual = reassemble_protocol_text(&submitted, &final_buffer);
    assert_eq!(
        actual, expected,
        "the WT KEY_EVENT paste lost or altered bytes across the batch boundary"
    );
    assert!(
        submitted
            .iter()
            .chain(std::iter::once(&final_buffer))
            .any(|line| line.contains("if is_even 10; then")),
        "the if line must reach the editor intact, not as `_even 10; then`"
    );
}

/// The same corruption shape with the ConPTY slice cut at EVERY event
/// boundary: no matter where the feed's writes split the stream, the
/// protocol delivers the script byte for byte.
#[test]
fn wt_bare_cr_paste_survives_every_slice_cut_341() {
    let script = "a=1\r\rif true; then\r\techo branch\rfi\r";
    let events: Vec<crossterm29::event::Event> = script
        .chars()
        .map(|ch| match ch {
            '\r' => cr_key_event(),
            other => char_key_event(other),
        })
        .collect();
    for cut in 0..events.len() {
        let (mut detector, queue) = paste_detector_and_queue(Vec::new());
        let mut slices = VecDeque::from(vec![events[..cut].to_vec(), events[cut..].to_vec()]);
        let (submitted, final_buffer) =
            run_reedline_batch_protocol(&mut detector, &queue, &mut slices);
        let expected = script.replace('\r', "\n");
        let expected = expected.strip_suffix('\n').expect("script ends in a CR");
        assert_eq!(
            reassemble_protocol_text(&submitted, &final_buffer),
            expected,
            "slice cut at event {cut} lost or altered bytes"
        );
    }
}

/// A `\r\r\r` run — a line break followed by TWO empty lines — folds
/// correctly and survives the protocol byte for byte at every slice
/// cut: the probe consumes the first pair as two breaks, and the third
/// CR (no partner behind it) submits what preceded it. The boundary the
/// pair-fold must not over- or under-count.
#[test]
fn wt_bare_cr_paste_survives_triple_cr_run_341() {
    let script = "a=1\r\r\recho ok\r";
    let events: Vec<crossterm29::event::Event> = script
        .chars()
        .map(|ch| match ch {
            '\r' => cr_key_event(),
            other => char_key_event(other),
        })
        .collect();
    for cut in 0..events.len() {
        let (mut detector, queue) = paste_detector_and_queue(Vec::new());
        let mut slices = VecDeque::from(vec![events[..cut].to_vec(), events[cut..].to_vec()]);
        let (submitted, final_buffer) =
            run_reedline_batch_protocol(&mut detector, &queue, &mut slices);
        let expected = script.replace('\r', "\n");
        let expected = expected.strip_suffix('\n').expect("script ends in a CR");
        assert_eq!(
            reassemble_protocol_text(&submitted, &final_buffer),
            expected,
            "slice cut at event {cut} lost or altered bytes across the \\r\\r\\r run"
        );
    }
}

/// The owner's shape under a THREE-write feed: every pair of independent
/// slice cuts on a short script — the two-cut generalization of the
/// sweep above. No delivery split may lose or reorder a byte.
#[test]
fn wt_bare_cr_paste_survives_every_two_cut_split_341() {
    let script = "x=1\r\rif true; then\r\techo branch\rfi\r";
    let events: Vec<crossterm29::event::Event> = script
        .chars()
        .map(|ch| match ch {
            '\r' => cr_key_event(),
            other => char_key_event(other),
        })
        .collect();
    let expected = script.replace('\r', "\n");
    let expected = expected.strip_suffix('\n').expect("script ends in a CR");
    for cut1 in 0..events.len() {
        for cut2 in cut1..events.len() {
            let (mut detector, queue) = paste_detector_and_queue(Vec::new());
            let mut slices = VecDeque::from(vec![
                events[..cut1].to_vec(),
                events[cut1..cut2].to_vec(),
                events[cut2..].to_vec(),
            ]);
            let (submitted, final_buffer) =
                run_reedline_batch_protocol(&mut detector, &queue, &mut slices);
            assert_eq!(
                reassemble_protocol_text(&submitted, &final_buffer),
                expected,
                "slice cuts at events {cut1}/{cut2} lost or altered bytes"
            );
        }
    }
}

/// Age the burst clock so the next parsed event starts a new burst.
fn expire_burst(detector: &mut PasteChunkEditMode) {
    detector.last_event = Some(Instant::now() - PASTE_CHUNK_GAP - Duration::from_millis(1));
}

/// Dispatch the next event the scripted queue holds — what reedline's
/// read loop does after a probe requeued to the stream's head
/// (niubash#806: the body-evidence key rides the same queue the
/// probes read, so the driver pops it exactly as the live loop would).
#[cfg(windows)]
fn dispatch_queued(
    detector: &mut PasteChunkEditMode,
    queue: &std::sync::Arc<std::sync::Mutex<VecDeque<crossterm29::event::Event>>>,
) -> ReedlineEvent {
    let event = queue
        .lock()
        .expect("test queue")
        .pop_front()
        .expect("queue holds the next event");
    detector.parse_event(ReedlineRawEvent::try_from(event).expect("queued key converts"))
}

#[cfg(windows)]
#[test]
fn paste_chunk_detector_absorbs_crlf_paste_and_flushes_on_gap() {
    // Typing before the paste is delegated normally.
    let mut detector = paste_detector();
    for ch in "abc".chars() {
        let event = detector.parse_event(paste_key(
            crossterm29::event::KeyCode::Char(ch),
            crossterm29::event::KeyModifiers::NONE,
        ));
        assert!(
            matches!(event, ReedlineEvent::Edit(_)),
            "typed char must reach the editor"
        );
    }
    assert!(detector.pending.is_none());

    // The paste's first line break arrives as the CRLF pair: the CR is
    // dispatched while its LF partner is still queued (reedline's batch
    // stops at the bare CR, so the LF is always behind it) — and with
    // the burst BODY queued behind the pair (one write, the paste's
    // second line "de" riding the queue — the niubash#806 body
    // evidence). The pair plus body is paste data: the chunk opens
    // with the pair's one line break, the LF is consumed with it, the
    // body evidence requeues to the stream's head, and reedline never
    // sees the Enter.
    let (mut detector, queue) = paste_detector_and_queue(vec![
        lf_key_event(),
        char_key_event('d'),
        char_key_event('e'),
    ]);
    assert!(matches!(detector.parse_event(cr()), ReedlineEvent::None));
    assert_eq!(detector.pending.as_deref(), Some("\n"));
    assert!(
        detector.pushback.is_empty(),
        "the LF partner is consumed and the evidence requeued, not parked"
    );

    // Further burst text is absorbed quietly — the requeued evidence
    // key first (reedline reads the stream next), then the rest.
    assert!(matches!(
        dispatch_queued(&mut detector, &queue),
        ReedlineEvent::None
    ));
    assert!(matches!(
        dispatch_queued(&mut detector, &queue),
        ReedlineEvent::None
    ));
    assert_eq!(detector.pending.as_deref(), Some("\nde"));

    // The next pasted CRLF: the feed queues its LF partner behind its
    // CR (one console write — the real queue shape), the CR folds the
    // pair's one newline, and the partner is consumed with it — the LF
    // never dispatches as its own event (niubash#308).
    queue.lock().expect("test queue").push_back(lf_key_event());
    assert!(matches!(detector.parse_event(cr()), ReedlineEvent::None));
    assert_eq!(
        detector.pending.as_deref(),
        Some("\nde\n"),
        "the CRLF pair is one line break"
    );
    assert!(
        detector.pushback.is_empty(),
        "the interior LF partner is consumed, not pushed back"
    );

    // A lone Ctrl+J dispatched mid-burst (no CR head: an LF-only feed,
    // or the second break of adjacent newlines) is a real line break.
    assert!(matches!(detector.parse_event(lf()), ReedlineEvent::None));
    assert_eq!(detector.pending.as_deref(), Some("\nde\n\n"));

    // After the burst settles, the chunk is flushed as ONE insert and
    // the user's own Enter (empty queue behind it) still submits the
    // buffer — a BARE Enter: no TAB preceded it, so the dismissal
    // window is closed (niubash#373) and history search or any other
    // flow keeps the plain event its handler implements.
    expire_burst(&mut detector);
    let event = detector.parse_event(cr());
    match event {
        ReedlineEvent::Multiple(events) => {
            assert_eq!(events.len(), 2, "flush insert followed by the submit");
            assert!(matches!(&events[0], ReedlineEvent::Edit(_)));
            assert!(matches!(&events[1], ReedlineEvent::Enter));
        }
        other => panic!("expected flush + submit, got {other:?}"),
    }
    assert!(detector.pending.is_none());
}

/// niubash#308, the regression itself: a paste whose body arrived
/// complete (every break a CRLF pair), then the user's Enter lands
/// within the burst window — `send(paste_crlf + "\r")`, one write. The
/// trailing bare CR has NO LF partner behind it (silence in the queue),
/// so it is the submit, not more paste data: the chunk flushes and
/// submits in ONE batch on the FIRST Enter. The pre-#308 behavior
/// pushed the Enter into the chunk as a newline and nothing executed
/// until a second Enter.
#[cfg(windows)]
#[test]
fn paste_chunk_detector_enter_in_paste_burst_submits_the_chunk() {
    let (mut detector, queue) = paste_detector_and_queue(vec![
        lf_key_event(),
        char_key_event('e'),
        char_key_event('c'),
        char_key_event('h'),
        char_key_event('o'),
        char_key_event(' '),
        char_key_event('h'),
        char_key_event('i'),
    ]);
    // The paste body: the CRLF pair plus the body behind it (one
    // write) opens the chunk (partner consumed, body evidence
    // requeued), then the requeued text is absorbed as it dispatches.
    assert!(matches!(detector.parse_event(cr()), ReedlineEvent::None));
    for expected in [
        "\ne",
        "\nec",
        "\nech",
        "\necho",
        "\necho ",
        "\necho h",
        "\necho hi",
    ] {
        assert!(matches!(
            dispatch_queued(&mut detector, &queue),
            ReedlineEvent::None
        ));
        assert_eq!(detector.pending.as_deref(), Some(expected));
    }

    // The user's Enter, microseconds after the last paste key (one
    // burst, empty queue behind it — the scripted queue is drained).
    let event = detector.parse_event(cr());
    match event {
        ReedlineEvent::Multiple(events) => {
            assert_eq!(events.len(), 2, "chunk insert followed by the submit");
            assert!(
                matches!(
                    &events[0],
                    ReedlineEvent::Edit(commands)
                        if matches!(
                            commands.as_slice(),
                            [EditCommand::InsertString(chunk)]
                                if chunk == "\necho hi"
                        )
                ),
                "the buffered chunk lands whole, Enter never becomes data"
            );
            assert!(matches!(&events[1], ReedlineEvent::Enter));
        }
        other => panic!("expected flush + submit, got {other:?}"),
    }
    assert!(detector.pending.is_none());
    assert!(detector.pushback.is_empty());
}

/// The data half of niubash#308: an Enter INSIDE the pasted block — its
/// CR with the LF partner queued right behind it, the real CRLF-feed
/// queue shape — stays paste data mid-burst. Only the partner-less bare
/// CR (block complete) submits.
#[cfg(windows)]
#[test]
fn paste_chunk_detector_interior_crlf_pair_stays_data_mid_burst() {
    let (mut detector, queue) = paste_detector_and_queue(vec![
        lf_key_event(),
        char_key_event('a'),
        char_key_event('b'),
    ]);
    assert!(matches!(detector.parse_event(cr()), ReedlineEvent::None));
    for expected in ["\na", "\nab"] {
        assert!(matches!(
            dispatch_queued(&mut detector, &queue),
            ReedlineEvent::None
        ));
        assert_eq!(detector.pending.as_deref(), Some(expected));
    }
    // Interior break: the feed queues the LF partner behind its CR.
    queue.lock().expect("test queue").push_back(lf_key_event());
    assert!(
        matches!(detector.parse_event(cr()), ReedlineEvent::None),
        "an interior CR with its LF partner queued is data, not a submit"
    );
    assert_eq!(detector.pending.as_deref(), Some("\nab\n"));
    assert!(
        detector.pushback.is_empty(),
        "the partner is consumed with its CR"
    );
    assert!(detector.pending.is_some(), "the burst continues buffering");
}

/// The text that reaches reedline when the pasted block `input` is fed
/// through the detector, reassembled from the translated events (typed
/// edits + flushed chunk inserts). Models the console queue the way one
/// WriteConsoleInput burst delivers it: the WHOLE block sits in the
/// queue before the first dispatch, every `\n` directly after a `\r`
/// is that CR's LF partner, queued behind it in the same write and
/// consumed by the CR's probe (niubash#308) — it never dispatches as
/// its own event; a `\n` after a `\n` is a lone Ctrl+J. The driver
/// loop pops the queue front and dispatches it, exactly what reedline's
/// read loop does against the live console queue (and what it does
/// with a key a probe requeued to the stream's head, niubash#806).
#[cfg(windows)]
fn feed_paste_burst(input: &str) -> String {
    let (mut detector, queue) = paste_detector_and_queue(Vec::new());
    let mut reassembled = String::new();
    fn append_event_text(event: &ReedlineEvent, out: &mut String) {
        match event {
            ReedlineEvent::Edit(commands) => {
                for command in commands {
                    match command {
                        EditCommand::InsertChar(c) => out.push(*c),
                        EditCommand::InsertString(s) => out.push_str(s),
                        other => {
                            panic!("unexpected edit command in paste reassembly: {other:?}")
                        }
                    }
                }
            }
            ReedlineEvent::Multiple(events) => {
                for event in events {
                    append_event_text(event, out);
                }
            }
            // The user's submit Enter is not paste data.
            ReedlineEvent::Enter => {}
            // The menu-dismissal prefix of a wrapped submit
            // (niubash#373) — not paste data either.
            ReedlineEvent::Esc => {}
            ReedlineEvent::None => {}
            other => panic!("unexpected event in paste reassembly: {other:?}"),
        }
    }
    // The one-write queue: chars as text keys, `\r\n` pairs as a CR
    // with its LF partner queued behind it, a lone `\n` as Ctrl+J.
    // Order is feed order — the CR comes first, its LF partner rides
    // behind it, so the CR's probe claims the pair.
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        let events: Vec<crossterm29::event::Event> = match ch {
            '\r' => {
                let mut events = vec![cr_key_event()];
                if chars.peek() == Some(&'\n') {
                    chars.next();
                    events.push(lf_key_event());
                }
                events
            }
            '\n' => vec![lf_key_event()],
            c => vec![char_key_event(c)],
        };
        queue.lock().expect("test queue").extend(events);
    }
    // Dispatch everything the queue holds, in order.
    loop {
        let next = queue.lock().expect("test queue").pop_front();
        let Some(raw) = next else { break };
        let event =
            detector.parse_event(ReedlineRawEvent::try_from(raw).expect("queued key converts"));
        append_event_text(&event, &mut reassembled);
    }
    // The burst settles; the user's Enter flushes the chunk and submits
    // — a BARE Enter: the paste flow never opened the TAB window
    // (niubash#373), so the submit stays the plain shape every
    // downstream handler (history search included) implements.
    expire_burst(&mut detector);
    let event = detector.parse_event(cr());
    match &event {
        ReedlineEvent::Multiple(events) => {
            assert_eq!(events.len(), 2, "flush insert then submit: {event:?}");
            assert!(matches!(&events[0], ReedlineEvent::Edit(_)));
            assert!(matches!(events[1], ReedlineEvent::Enter));
        }
        other => panic!("expected flush + submit, got {other:?}"),
    }
    append_event_text(&event, &mut reassembled);
    reassembled
}

/// niubash#291: the line after an EMPTY line in a pasted chunk keeps
/// every byte. The exact reported burst — `echo one\r\n\r\necho two\r
/// \n\n`, then a separate submit Enter — must reach reedline byte for
/// byte: whatever the chunk's line handling does at the `\n\n`
/// boundary, reassembly may not lose the `e` of `echo two`.
#[cfg(windows)]
#[test]
fn paste_chunk_reassembles_empty_line_paste_byte_exact() {
    let input = "echo one\r\n\r\necho two\r\n\n";
    let reassembled = feed_paste_burst(input);
    assert_eq!(
        reassembled,
        input.replace("\r\n", "\n"),
        "the pasted block lost or altered bytes at the empty-line boundary"
    );
}

/// Two consecutive empty lines inside the chunk: both boundaries stay
/// byte-exact (no break lost, none doubled).
#[cfg(windows)]
#[test]
fn paste_chunk_reassembles_two_consecutive_empty_lines_byte_exact() {
    let input = "echo one\r\n\r\n\r\necho two\r\n\n";
    let reassembled = feed_paste_burst(input);
    assert_eq!(
        reassembled,
        input.replace("\r\n", "\n"),
        "the pasted block lost or altered bytes across two empty lines"
    );
}

/// An indented line right after an empty line: leading spaces are data,
/// not a swallow-into-the-previous-line cue.
#[cfg(windows)]
#[test]
fn paste_chunk_reassembles_indented_line_after_empty_line_byte_exact() {
    let input = "echo one\r\n\r\n  echo two\r\n\n";
    let reassembled = feed_paste_burst(input);
    assert_eq!(
        reassembled,
        input.replace("\r\n", "\n"),
        "the indented line after the empty line lost or altered bytes"
    );
}

/// Control: the same shape WITHOUT the empty line (pure CRLF block) —
/// guards that whatever the empty-line handling does, the plain block
/// stays byte-exact too.
#[cfg(windows)]
#[test]
fn paste_chunk_reassembles_crlf_block_without_empty_lines_byte_exact() {
    let input = "echo one\r\necho two\r\n";
    let reassembled = feed_paste_burst(input);
    assert_eq!(
        reassembled,
        input.replace("\r\n", "\n"),
        "the plain CRLF block lost or altered bytes"
    );
}

/// niubash#308 adjacency: typeahead (not an LF partner) queued behind a
/// bare CR that lands on a pending chunk. The chunk flushes and submits,
/// and the typeahead key goes back to the input stream's head at the
/// submit (niubash#417), so it lands, in order, in the NEXT line's
/// buffer — GNU typeahead semantics, never absorption.
#[cfg(windows)]
#[test]
fn paste_chunk_detector_pending_enter_with_typeahead_behind_submits_in_order() {
    let (mut detector, queue) = paste_detector_and_queue(vec![lf_key_event(), char_key_event('v')]);
    assert!(matches!(detector.parse_event(cr()), ReedlineEvent::None));
    assert!(matches!(
        dispatch_queued(&mut detector, &queue),
        ReedlineEvent::None
    ));
    // The next command's first key is already queued when the user's
    // Enter dispatches (back-to-back writes).
    queue
        .lock()
        .expect("test queue")
        .push_back(crossterm29::event::Event::Key(
            crossterm29::event::KeyEvent::new(
                crossterm29::event::KeyCode::Char('z'),
                crossterm29::event::KeyModifiers::NONE,
            ),
        ));
    let event = detector.parse_event(cr());
    match event {
        ReedlineEvent::Multiple(events) => {
            assert_eq!(events.len(), 2, "flush insert followed by the submit");
            assert!(matches!(&events[0], ReedlineEvent::Edit(_)));
            assert!(matches!(&events[1], ReedlineEvent::Enter));
        }
        other => panic!("expected flush + submit, got {other:?}"),
    }
    assert!(detector.pending.is_none());
    // The probe-parked 'z' went back to the input stream at the submit —
    // the accepted command's engine `read` must be able to reach it
    // (niubash#417); nothing stays parked in-process.
    assert!(
        detector.pushback.is_empty(),
        "the typeahead is requeued, not parked"
    );
    {
        let requeued = queue.lock().expect("test queue");
        assert_eq!(requeued.len(), 1, "'z' is back at the stream's head");
        assert!(matches!(
            requeued.front(),
            Some(crossterm29::event::Event::Key(key))
                if matches!(key.code, crossterm29::event::KeyCode::Char('z'))
        ));
    }
    // reedline re-reads the requeued key as the next raw event: an edit
    // of the fresh line, not lost paste data.
    let event = detector.parse_event(paste_key(
        crossterm29::event::KeyCode::Char('z'),
        crossterm29::event::KeyModifiers::NONE,
    ));
    assert!(
        matches!(event, ReedlineEvent::Edit(_)),
        "the requeued 'z' edits the fresh line: {event:?}"
    );
    // And the key typed after it ('w') follows in order.
    let event = detector.parse_event(paste_key(
        crossterm29::event::KeyCode::Char('w'),
        crossterm29::event::KeyModifiers::NONE,
    ));
    assert!(matches!(event, ReedlineEvent::Edit(_)));
    assert!(detector.pushback.is_empty());
}

/// niubash#284, the regression itself: a fast "text + Enter" burst with
/// NOTHING queued behind the Enter is a typed submit, not a paste —
/// whatever the burst clock says. ConPTY drivers, expect scripts and
/// fast human typists all feed exactly this shape.
#[test]
fn paste_chunk_detector_lets_a_fast_typed_enter_submit() {
    let mut detector = paste_detector();
    // Characters parsed microseconds apart (one burst, no gap), Enter
    // right behind the last one.
    for ch in "echo hi".chars() {
        if ch == ' ' {
            continue;
        }
        let event = detector.parse_event(paste_key(
            crossterm29::event::KeyCode::Char(ch),
            crossterm29::event::KeyModifiers::NONE,
        ));
        assert!(matches!(event, ReedlineEvent::Edit(_)));
    }
    let event = detector.parse_event(cr());
    assert!(
        matches!(event, ReedlineEvent::Enter),
        "the first Enter of a typed line must submit, not be absorbed: {event:?}"
    );
    assert!(detector.pending.is_none());
    assert!(detector.pushback.is_empty());
}

#[test]
fn paste_chunk_detector_lets_a_lone_enter_submit() {
    let mut detector = paste_detector();
    let event = detector.parse_event(paste_key(
        crossterm29::event::KeyCode::Enter,
        crossterm29::event::KeyModifiers::NONE,
    ));
    assert!(
        matches!(event, ReedlineEvent::Enter),
        "typed submit must pass through"
    );
    assert!(detector.pending.is_none());
}

#[test]
fn paste_chunk_detector_does_not_swallow_enter_after_a_stale_burst() {
    let mut detector = paste_detector();
    for ch in "abc".chars() {
        detector.parse_event(paste_key(
            crossterm29::event::KeyCode::Char(ch),
            crossterm29::event::KeyModifiers::NONE,
        ));
    }
    // The burst fully settles before the user presses Enter. Timing no
    // longer decides submits at all (niubash#284) — the structural rule
    // covers this shape too — but the shape stays pinned: silence
    // behind the Enter is a submit.
    expire_burst(&mut detector);
    let event = detector.parse_event(cr());
    assert!(
        matches!(event, ReedlineEvent::Enter),
        "silence behind the Enter is a submit: {event:?}"
    );
    assert!(detector.pending.is_none());
}

/// Typeahead behind a typed Enter (a driver's next send_line, a
/// script's next line): the Enter submits, and the queued text goes
/// back to the input stream's head at the submit (niubash#417), so it
/// lands, in order, in the NEXT line's buffer — GNU typeahead
/// semantics, never absorption into a paste chunk.
#[test]
fn paste_chunk_detector_submits_enter_with_typeahead_behind_it() {
    let (mut detector, queue) = paste_detector_and_queue(vec![char_key_event('c')]);
    for ch in "cmd1".chars() {
        detector.parse_event(paste_key(
            crossterm29::event::KeyCode::Char(ch),
            crossterm29::event::KeyModifiers::NONE,
        ));
    }
    let event = detector.parse_event(cr());
    assert!(
        matches!(event, ReedlineEvent::Enter),
        "a CR whose queued follower is not an LF is a typed submit: {event:?}"
    );
    // niubash#417: the probe-parked 'c' went back to the input stream
    // at the submit — the accepted command's engine `read` (the queue's
    // next reader) must be able to reach it.
    assert!(
        detector.pushback.is_empty(),
        "the typeahead is requeued, not parked in-process"
    );
    {
        let requeued = queue.lock().expect("test queue");
        assert_eq!(requeued.len(), 1, "'c' is back at the stream's head");
        assert!(
            matches!(
                requeued.front(),
                Some(crossterm29::event::Event::Key(key))
                    if matches!(key.code, crossterm29::event::KeyCode::Char('c'))
            ),
            "'c' is requeued verbatim"
        );
    }

    // reedline re-reads the requeued 'c' as the next raw event, then
    // 'm': both edits of the fresh line, in order, no paste absorption.
    for ch in ['c', 'm'] {
        let event = detector.parse_event(paste_key(
            crossterm29::event::KeyCode::Char(ch),
            crossterm29::event::KeyModifiers::NONE,
        ));
        assert!(
            matches!(event, ReedlineEvent::Edit(_)),
            "requeued '{ch}' edits the fresh line: {event:?}"
        );
    }
    assert!(detector.pushback.is_empty());
}

/// niubash#417, the head-vs-tail distinction this fix rides on: the
/// probe parks the FIRST key queued behind the submit Enter, and any
/// keys behind THAT stay in the queue. The requeue must land the parked
/// key back in FRONT of them (the order the typist produced), never
/// behind — a tail append would let line 2's `ead` run before the
/// parked `r` of `read` and shred the burst.
#[test]
fn paste_chunk_detector_submit_requeues_parked_typeahead_at_stream_head_417() {
    let (mut detector, queue) =
        paste_detector_and_queue(vec![char_key_event('r'), char_key_event('!')]);
    detector.parse_event(paste_key(
        crossterm29::event::KeyCode::Char('e'),
        crossterm29::event::KeyModifiers::NONE,
    ));
    // The submit Enter: the probe parks 'r' (the next line's first
    // key); '!' is still queued behind it.
    let event = detector.parse_event(cr());
    assert!(
        matches!(event, ReedlineEvent::Enter),
        "typeahead behind the Enter is a typed submit: {event:?}"
    );
    assert!(detector.pushback.is_empty());
    // The queue reads [parked 'r', still-queued '!'] — the exact order
    // the typist produced.
    {
        let requeued = queue.lock().expect("test queue");
        let codes: Vec<char> = requeued
            .iter()
            .filter_map(|event| match event {
                crossterm29::event::Event::Key(key) => match key.code {
                    crossterm29::event::KeyCode::Char(ch) => Some(ch),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        assert_eq!(
            codes,
            vec!['r', '!'],
            "the parked key is re-queued AHEAD of what was queued behind it"
        );
    }
}

/// A bare Ctrl+J (the console's shape for a fed LF) with no chunk
/// pending is a paste newline by itself: it opens the chunk instead of
/// reaching reedline (humans do not submit with Ctrl+J).
#[cfg(windows)]
#[test]
fn paste_chunk_detector_opens_chunk_on_lf_alone() {
    let mut detector = paste_detector();
    assert!(matches!(detector.parse_event(lf()), ReedlineEvent::None));
    assert_eq!(detector.pending.as_deref(), Some("\n"));
    // Burst text continues to be absorbed.
    assert!(matches!(
        detector.parse_event(paste_key(
            crossterm29::event::KeyCode::Char('x'),
            crossterm29::event::KeyModifiers::NONE
        )),
        ReedlineEvent::None
    ));
    assert_eq!(detector.pending.as_deref(), Some("\nx"));
}

/// ConPTY focus flicker between pasted lines must not hide the LF
/// partner from the lookahead — nor the burst body behind it
/// (niubash#806): the CR still identifies as paste.
#[cfg(windows)]
#[test]
fn paste_chunk_detector_skips_flicker_to_find_lf_partner() {
    let (mut detector, queue) = paste_detector_and_queue(vec![
        crossterm29::event::Event::FocusGained,
        crossterm29::event::Event::FocusLost,
        lf_key_event(),
        char_key_event('x'),
    ]);
    for ch in "abc".chars() {
        detector.parse_event(paste_key(
            crossterm29::event::KeyCode::Char(ch),
            crossterm29::event::KeyModifiers::NONE,
        ));
    }
    assert!(matches!(detector.parse_event(cr()), ReedlineEvent::None));
    assert_eq!(detector.pending.as_deref(), Some("\n"));
    assert!(detector.pushback.is_empty(), "flicker is inert");
    // The body evidence behind the flicker keeps the chunk a paste;
    // its requeued key absorbs on its own dispatch.
    assert!(matches!(
        dispatch_queued(&mut detector, &queue),
        ReedlineEvent::None
    ));
    assert_eq!(detector.pending.as_deref(), Some("\nx"));
}

/// niubash#420: at chunk-OPEN a CR behind a CR is TWO TYPEAHEAD SUBMITS
/// in one pty write — a driver's `send("cmd\r\r")`, an expect script's
/// back-to-back Enters, the Ctrl+R accept-Enter followed by the
/// submit-Enter. The bytes are IDENTICAL to the WT KEY_EVENT empty-line
/// paste (niubash#341), so a CR partner alone is no longer paste
/// evidence: the first CR SUBMITS and the probe-consumed partner goes
/// back into the input stream (the #417 requeue face — a
/// pushback would cross reedline's batch boundary: R2 translates it as
/// a batch-leading Enter and R3's first-Exits drop shreds the batch's
/// queued text, the #341 byte loss). The requeued CR then submits the
/// empty line — or, in the Ctrl+R flow, submits the loaded match — on
/// its own dispatch.
#[test]
fn paste_chunk_detector_open_cr_pair_submits_and_requeues_420() {
    let (mut detector, queue) = paste_detector_and_queue(vec![cr_key_event()]);
    detector.parse_event(paste_key(
        crossterm29::event::KeyCode::Char('c'),
        crossterm29::event::KeyModifiers::NONE,
    ));
    assert!(
        matches!(detector.parse_event(cr()), ReedlineEvent::Enter),
        "a CR with a bare CR queued behind it at chunk-open is a typed submit"
    );
    assert!(
        detector.pending.is_none(),
        "no chunk opens without paste evidence"
    );
    assert!(
        detector.pushback.is_empty(),
        "a bare CR must never be parked in the pushback"
    );
    // The partner CR went back to the HEAD of the input stream, not
    // into the void and not into the pushback.
    let requeued = queue.lock().expect("test queue");
    assert_eq!(requeued.len(), 1, "the partner CR is requeued verbatim");
    assert!(matches!(
        requeued.front(),
        Some(crossterm29::event::Event::Key(key)) if is_bare_enter(key)
    ));
}

/// niubash#1171: a CRLF pair sliced WIDER than the probe budget at
/// the paste's FIRST break. The CR submits line 1 (its LF partner is
/// not yet queued for the probe); the submitted line's engine `read`
/// consumes line 2 from the kernel queue; the orphaned LF then
/// reaches the editor with the paste's last line still behind it.
/// The LF must NOT open a chunk — the tail line dispatches on its
/// own and submits with its own CR. (The owner's fruit paste: line 1
/// ran, `read` ate line 2, line 3 stranded in the edit buffer.)
#[cfg(windows)]
#[test]
fn paste_chunk_detector_orphan_lf_after_submit_dropped_1171() {
    let (mut detector, _queue) = paste_detector_and_queue(vec![]);
    for ch in "read x".chars() {
        detector.parse_event(paste_key(
            crossterm29::event::KeyCode::Char(ch),
            crossterm29::event::KeyModifiers::NONE,
        ));
    }
    assert!(
        matches!(detector.parse_event(cr()), ReedlineEvent::Enter),
        "the sliced pair's CR is a typed submit"
    );
    // The orphaned LF: dropped as line-ending noise — no chunk, no
    // park, no requeue.
    assert!(matches!(detector.parse_event(lf()), ReedlineEvent::None));
    assert!(
        detector.pending.is_none(),
        "the orphan LF must not open a chunk over the paste's tail"
    );
    assert!(detector.pushback.is_empty());
    // The tail line types into the fresh buffer and submits with its
    // own CR — nothing stranded.
    for ch in "echo y".chars() {
        detector.parse_event(paste_key(
            crossterm29::event::KeyCode::Char(ch),
            crossterm29::event::KeyModifiers::NONE,
        ));
    }
    assert!(matches!(detector.parse_event(cr()), ReedlineEvent::Enter));
    assert!(detector.pending.is_none());
}

/// niubash#1171: the orphan drop is strictly adjacent — an LF that
/// arrives after any other editor key opens its burst as before (an
/// LF-only paste begun right after a typed submit still folds).
#[cfg(windows)]
#[test]
fn paste_chunk_detector_lf_after_other_key_still_opens_chunk_1171() {
    let (mut detector, _queue) = paste_detector_and_queue(vec![]);
    assert!(matches!(detector.parse_event(cr()), ReedlineEvent::Enter));
    detector.parse_event(paste_key(
        crossterm29::event::KeyCode::Char('x'),
        crossterm29::event::KeyModifiers::NONE,
    ));
    assert!(matches!(detector.parse_event(lf()), ReedlineEvent::None));
    assert_eq!(
        detector.pending.as_deref(),
        Some("\n"),
        "an LF past the adjacency window opens its chunk as before"
    );
}

/// The #341 fold survives where paste evidence exists: a chunk opened
/// by an LF partner plus body (the ConPTY CRLF shape, niubash#806),
/// then a bare CR with a CR behind it MID-CHUNK — the WT empty line
/// inside a live paste — still folds as two line breaks of data.
#[cfg(windows)]
#[test]
fn paste_chunk_detector_midchunk_cr_pair_still_folds_341() {
    let (mut detector, queue) =
        paste_detector_and_queue(vec![lf_key_event(), char_key_event('a'), cr_key_event()]);
    // LF partner plus body opens the chunk; the evidence requeues.
    assert!(matches!(detector.parse_event(cr()), ReedlineEvent::None));
    assert_eq!(detector.pending.as_deref(), Some("\n"));
    assert!(matches!(
        dispatch_queued(&mut detector, &queue),
        ReedlineEvent::None
    ));
    assert_eq!(detector.pending.as_deref(), Some("\na"));
    // Mid-chunk: the bare CR's partner CR folds the empty line as data —
    // the incoming CR's break plus the partner's, after the LF.
    assert!(
        matches!(detector.parse_event(cr()), ReedlineEvent::None),
        "mid-chunk the CR pair is paste data"
    );
    assert_eq!(
        detector.pending.as_deref(),
        Some("\na\n\n"),
        "all three breaks fold inside the live paste"
    );
    assert!(detector.pushback.is_empty());
}

/// niubash#806 (R2): the CRLF pair ALONE at chunk-open — one write of
/// "cmd\r\n" and silence behind it — is a single machine-fed line, not
/// a paste's first line. The t4 evidence: pywinpty `write("echo
/// ok\r\n")` executed 0/5 (the line parked in the edit buffer until a
/// LATER Enter flushed it), while WSL GNU Bash 5.3 executes the same
/// write (the CR accepts the line; the LF gives a second, empty
/// accept). The pair and silence are indistinguishable from a
/// one-line paste's trailing break, and GNU typeahead semantics win
/// that tie — the #420 precedent, now for the LF partner: the CR
/// submits, and the consumed LF is dropped with it (requeueing it
/// would open a phantom paste chunk at the next prompt).
#[cfg(windows)]
#[test]
fn paste_chunk_detector_pair_alone_at_chunk_open_submits_806() {
    let (mut detector, queue) = paste_detector_and_queue(vec![lf_key_event()]);
    for ch in "echo ok".chars() {
        detector.parse_event(paste_key(
            crossterm29::event::KeyCode::Char(ch),
            crossterm29::event::KeyModifiers::NONE,
        ));
    }
    let event = detector.parse_event(cr());
    assert!(
        matches!(event, ReedlineEvent::Enter),
        "the pair and silence is one machine-fed line: the CR submits ({event:?})"
    );
    assert!(
        detector.pending.is_none(),
        "no chunk opens without burst body behind the pair"
    );
    assert!(detector.pushback.is_empty());
    assert!(
        queue.lock().expect("test queue").is_empty(),
        "the consumed LF is dropped, not requeued"
    );
}

/// The paste half of niubash#806: the pair WITH burst body behind it —
/// the next line's text queued behind the LF partner, the one-write
/// paste shape — still opens the chunk. The body evidence requeues to
/// the stream's head and dispatches on its own, so every fold arm
/// keeps its single owner.
#[cfg(windows)]
#[test]
fn paste_chunk_detector_pair_with_body_opens_chunk_806() {
    let (mut detector, queue) = paste_detector_and_queue(vec![
        lf_key_event(),
        char_key_event('d'),
        char_key_event('e'),
    ]);
    assert!(matches!(detector.parse_event(cr()), ReedlineEvent::None));
    assert_eq!(detector.pending.as_deref(), Some("\n"));
    // The requeued evidence rides the stream head; reedline reads it
    // next and the chunk absorbs it.
    assert!(matches!(
        dispatch_queued(&mut detector, &queue),
        ReedlineEvent::None
    ));
    assert_eq!(detector.pending.as_deref(), Some("\nd"));
    assert!(matches!(
        dispatch_queued(&mut detector, &queue),
        ReedlineEvent::None
    ));
    assert_eq!(detector.pending.as_deref(), Some("\nde"));
    assert!(detector.pushback.is_empty());
}

/// A BREAK behind the pair is burst body too — the paste whose second
/// line is empty ("x\r\n\r\n…"): the found CR requeues and its own
/// dispatch folds it mid-chunk (the #341 accounting keeps one owner).
/// The paste's own LF partner behind that CR is queued with it, the
/// one-write shape.
#[cfg(windows)]
#[test]
fn paste_chunk_detector_pair_with_break_behind_opens_chunk_806() {
    let (mut detector, queue) =
        paste_detector_and_queue(vec![lf_key_event(), cr_key_event(), lf_key_event()]);
    assert!(matches!(detector.parse_event(cr()), ReedlineEvent::None));
    assert_eq!(detector.pending.as_deref(), Some("\n"));
    // The requeued empty-line CR dispatches; its own probe claims its
    // LF partner and the pair folds as one break.
    assert!(matches!(
        dispatch_queued(&mut detector, &queue),
        ReedlineEvent::None
    ));
    assert_eq!(
        detector.pending.as_deref(),
        Some("\n\n"),
        "the empty line folds as one more break of the live paste"
    );
    assert!(detector.pushback.is_empty());
}

/// A chord behind the pair is not paste body (a paste is text and
/// breaks): GNU typeahead semantics (#420) — the CR submits and the
/// chord requeues to the stream's head for its own dispatch.
#[cfg(windows)]
#[test]
fn paste_chunk_detector_pair_with_chord_behind_submits_806() {
    let (mut detector, queue) = paste_detector_and_queue(vec![
        lf_key_event(),
        crossterm29::event::Event::Key(crossterm29::event::KeyEvent::new(
            crossterm29::event::KeyCode::Up,
            crossterm29::event::KeyModifiers::NONE,
        )),
    ]);
    let event = detector.parse_event(cr());
    assert!(
        matches!(event, ReedlineEvent::Enter),
        "a chord behind the pair is typeahead, not paste body: the CR submits"
    );
    assert!(detector.pending.is_none());
    assert!(detector.pushback.is_empty());
    let requeued = queue.lock().expect("test queue");
    assert_eq!(requeued.len(), 1, "the chord is requeued verbatim");
    assert!(matches!(
        requeued.front(),
        Some(crossterm29::event::Event::Key(key))
            if matches!(key.code, crossterm29::event::KeyCode::Up)
    ));
}

/// The pushback invariant behind #341, stated directly: whatever the
/// probe meets in the queue, the pushback may hold text keys and chords
/// — never a bare CR. At a submit the whole park empties into the input
/// stream's head (niubash#417), so what crosses a batch boundary is
/// never an unexamined CR.
#[test]
fn paste_chunk_detector_pushback_never_holds_a_bare_cr_341() {
    // Text behind the CR: typed submit, the text key requeued to the
    // stream's head — never parked past the batch boundary.
    let (mut detector, queue) = paste_detector_and_queue(vec![char_key_event('z')]);
    let event = detector.parse_event(cr());
    assert!(
        matches!(event, ReedlineEvent::Enter),
        "a CR with typeahead behind it is a typed submit: {event:?}"
    );
    assert!(
        detector.pushback.is_empty(),
        "a submit leaves nothing parked in the pushback (niubash#417)"
    );
    assert_eq!(queue.lock().expect("test queue").len(), 1);
    // A CR behind the CR at chunk-open: typed submit, the partner
    // requeued to the input stream's head — never the pushback
    // (niubash#420).
    let (mut detector, queue) = paste_detector_and_queue(vec![cr_key_event()]);
    assert!(matches!(detector.parse_event(cr()), ReedlineEvent::Enter));
    assert!(detector.pushback.is_empty());
    assert_eq!(queue.lock().expect("test queue").len(), 1);
}

#[test]
fn paste_chunk_detector_keeps_typing_out_of_the_chunk() {
    let mut detector = paste_detector();
    // Human-paced keystrokes (each after a full gap) never open a
    // pending chunk, even across many keystrokes.
    for ch in "echo hi".chars() {
        if ch == ' ' {
            continue;
        }
        expire_burst(&mut detector);
        detector.parse_event(paste_key(
            crossterm29::event::KeyCode::Char(ch),
            crossterm29::event::KeyModifiers::NONE,
        ));
        assert!(detector.pending.is_none());
    }
}

#[test]
fn console_key_record_classifier_distinguishes_paste_partners_and_typeahead_1171() {
    // Key releases and bare modifier presses are inert.
    assert_eq!(
        classify_console_key_record(false, 0x0D, 0x0D, 0),
        ConsoleKeyProbe::Inert
    );
    assert_eq!(
        classify_console_key_record(true, 0x11, 0, LEFT_CTRL_PRESSED_FLAG),
        ConsoleKeyProbe::Inert
    );
    // ConPTY LF partner (VK_RETURN + Ctrl) vs Windows Terminal lone CR.
    assert_eq!(
        classify_console_key_record(true, 0x0D, 0x0A, LEFT_CTRL_PRESSED_FLAG),
        ConsoleKeyProbe::LfPartner
    );
    assert_eq!(
        classify_console_key_record(true, 0x0D, 0x0D, 0),
        ConsoleKeyProbe::BareCr
    );
    // Plain text ('e', 'I') vs chords (Ctrl+R) and navigation (VK_UP).
    assert_eq!(
        classify_console_key_record(true, b'E' as u16, 'e' as u16, 0),
        ConsoleKeyProbe::PlainText
    );
    assert_eq!(
        classify_console_key_record(true, b'I' as u16, 'I' as u16, SHIFT_PRESSED_FLAG),
        ConsoleKeyProbe::PlainText
    );
    assert_eq!(
        classify_console_key_record(true, b'R' as u16, 0x12, LEFT_CTRL_PRESSED_FLAG),
        ConsoleKeyProbe::OtherPress
    );
    assert_eq!(
        classify_console_key_record(true, 0x26, 0, 0),
        ConsoleKeyProbe::OtherPress
    );
}

#[test]
fn paste_chunk_newline_key_matches_cr_and_lf_variants() {
    assert!(is_bare_enter(&crossterm29::event::KeyEvent::new(
        crossterm29::event::KeyCode::Enter,
        crossterm29::event::KeyModifiers::NONE
    )));
    // The LF of a pasted CRLF surfaces as Enter + CONTROL on the
    // console input path.
    assert!(is_bare_enter(&crossterm29::event::KeyEvent::new(
        crossterm29::event::KeyCode::Enter,
        crossterm29::event::KeyModifiers::CONTROL
    )));
    assert!(!is_bare_enter(&crossterm29::event::KeyEvent::new(
        crossterm29::event::KeyCode::Enter,
        crossterm29::event::KeyModifiers::ALT
    )));
    assert!(!is_bare_enter(&crossterm29::event::KeyEvent::new(
        crossterm29::event::KeyCode::Char('m'),
        crossterm29::event::KeyModifiers::NONE
    )));
}

// ---- #417 writeback face: the event→console-record synthesis ----

fn synth(
    code: crossterm29::event::KeyCode,
    modifiers: crossterm29::event::KeyModifiers,
) -> Vec<KeyRecordFields> {
    key_press_records(&crossterm29::event::KeyEvent::new(code, modifiers))
}

/// A plain character decodes from uChar; the VK carries the
/// letter/digit identity. Uppercase rides the SHIFT state exactly like
/// the record conhost synthesizes for shift+letter.
#[test]
fn key_records_synthesize_plain_characters() {
    assert_eq!(
        synth(
            crossterm29::event::KeyCode::Char('e'),
            crossterm29::event::KeyModifiers::NONE
        ),
        vec![KeyRecordFields {
            virtual_key_code: b'E' as u16,
            unicode_char: 'e' as u16,
            control_key_state: 0,
        }]
    );
    assert_eq!(
        synth(
            crossterm29::event::KeyCode::Char('Z'),
            crossterm29::event::KeyModifiers::SHIFT
        ),
        vec![KeyRecordFields {
            virtual_key_code: b'Z' as u16,
            unicode_char: 'Z' as u16,
            control_key_state: SHIFT_PRESSED_FLAG,
        }]
    );
    // A symbol has no layout-independent VK: the readers decode from
    // uChar (VK 0 falls through both parsers' special-key tables).
    assert_eq!(
        synth(
            crossterm29::event::KeyCode::Char('!'),
            crossterm29::event::KeyModifiers::SHIFT
        )
        .first()
        .map(|r| (r.virtual_key_code, r.unicode_char)),
        Some((0, '!' as u16))
    );
}

/// A control chord round-trips the conhost convention the console
/// parser produced it with: control code in uChar, base letter in the
/// VK, LEFT_CTRL_PRESSED in the state — so crossterm's parser re-derives
/// the same event and the engine's reader decodes the same byte.
///
/// niubash#434: the delivery shape crossterm 0.29 hands the probe is
/// Char(letter) + CONTROL — its own parse of conhost's control-code
/// record — and the mapping must key on it. Keyed on the control-code
/// char alone the arm never fired on Windows and the writeback carried
/// the letter, so a raw-byte reader saw 'r' instead of 0x12.
#[test]
fn key_records_synthesize_control_chords() {
    let expected = vec![KeyRecordFields {
        virtual_key_code: b'R' as u16,
        unicode_char: 0x12,
        control_key_state: LEFT_CTRL_PRESSED_FLAG,
    }];
    // The production shape: Char(letter) + CONTROL.
    assert_eq!(
        synth(
            crossterm29::event::KeyCode::Char('r'),
            crossterm29::event::KeyModifiers::CONTROL
        ),
        expected
    );
    // Case of the delivered letter is the keyboard's business, not the
    // chord's: the record is the base letter + the control code.
    assert_eq!(
        synth(
            crossterm29::event::KeyCode::Char('R'),
            crossterm29::event::KeyModifiers::CONTROL
        ),
        expected
    );
    // The parser's own uChar arm shape (a control-code char) maps to the
    // same record.
    assert_eq!(
        synth(
            crossterm29::event::KeyCode::Char('\u{12}'),
            crossterm29::event::KeyModifiers::CONTROL
        ),
        expected
    );
    // A chord letter with SHIFT rides the shift flag next to the ctrl
    // one — the re-derivation reads the case back from it.
    assert_eq!(
        synth(
            crossterm29::event::KeyCode::Char('R'),
            crossterm29::event::KeyModifiers::CONTROL | crossterm29::event::KeyModifiers::SHIFT
        ),
        vec![KeyRecordFields {
            virtual_key_code: b'R' as u16,
            unicode_char: 0x12,
            control_key_state: LEFT_CTRL_PRESSED_FLAG | SHIFT_PRESSED_FLAG,
        }]
    );
    // Every letter maps to its control code — the full 0x01..=0x1A span
    // a raw-byte reader can be handed back.
    for (letter, code) in ('a'..='z').zip(0x01u16..=0x1A) {
        let record = &synth(
            crossterm29::event::KeyCode::Char(letter),
            crossterm29::event::KeyModifiers::CONTROL,
        )[0];
        assert_eq!(record.virtual_key_code, u16::from(b'A') + code - 1);
        assert_eq!(record.unicode_char, code);
        assert_eq!(record.control_key_state, LEFT_CTRL_PRESSED_FLAG);
    }
}

/// The crossterm 0.29 Windows parse (`parse_key_event_record`) of the
/// records the mapping emits, for the control-chord shape: the uChar
/// lands in the parser's `0x00..=0x1f` arm, which re-derives the
/// character from the VK (`get_char_for_key` — a zeroed key state
/// through ToUnicode, so the letter never taints; the case comes from
/// the record's SHIFT flag alone) and takes the modifiers from the
/// state. The parser itself is `pub(crate)` in crossterm, so the
/// event-level round trip is asserted through this transcription of its
/// decision.
#[cfg(test)]
fn parse_back_control_chord(record: &KeyRecordFields) -> crossterm29::event::KeyEvent {
    use crossterm29::event::{KeyCode, KeyEvent, KeyModifiers};
    assert!(
        (0x01..=0x1F).contains(&record.unicode_char),
        "not a control-code uChar: {record:?}"
    );
    assert!(
        (record.virtual_key_code as u8).is_ascii_uppercase(),
        "not a letter VK: {record:?}"
    );
    let mut modifiers = KeyModifiers::empty();
    if record.control_key_state & SHIFT_PRESSED_FLAG != 0 {
        modifiers |= KeyModifiers::SHIFT;
    }
    if record.control_key_state & LEFT_CTRL_PRESSED_FLAG != 0 {
        modifiers |= KeyModifiers::CONTROL;
    }
    if record.control_key_state & LEFT_ALT_PRESSED_FLAG != 0 {
        modifiers |= KeyModifiers::ALT;
    }
    let mut ch = (record.virtual_key_code as u8).to_ascii_lowercase() as char;
    if record.control_key_state & SHIFT_PRESSED_FLAG != 0 {
        ch = ch.to_ascii_uppercase();
    }
    KeyEvent::new(KeyCode::Char(ch), modifiers)
}

/// Event-level round trip (niubash#434): the synthesized Ctrl+R record
/// parses back to exactly the chord the probe consumed — the #417
/// writeback can requeue a parked chord without reedline ever seeing a
/// different event, while a byte-level reader gets the original
/// control byte.
#[test]
fn control_chord_records_round_trip_through_the_console_parse() {
    for (letter, _code) in ('a'..='z').zip(0x01u16..=0x1A) {
        let delivered = crossterm29::event::KeyEvent::new(
            crossterm29::event::KeyCode::Char(letter),
            crossterm29::event::KeyModifiers::CONTROL,
        );
        let record = &key_press_records(&delivered)[0];
        assert_eq!(
            parse_back_control_chord(record),
            delivered,
            "Ctrl+{letter} did not round-trip"
        );
    }
    // The chord with SHIFT: the re-derived event keeps it.
    let shifted = crossterm29::event::KeyEvent::new(
        crossterm29::event::KeyCode::Char('R'),
        crossterm29::event::KeyModifiers::CONTROL | crossterm29::event::KeyModifiers::SHIFT,
    );
    assert_eq!(
        parse_back_control_chord(&key_press_records(&shifted)[0]),
        shifted
    );
}

/// Special keys ride the VKs of crossterm's own parse table (the exact
/// inverse mapping); BackTab is decided from VK_TAB + SHIFT.
#[test]
fn key_records_synthesize_special_keys() {
    assert_eq!(
        synth(
            crossterm29::event::KeyCode::Left,
            crossterm29::event::KeyModifiers::NONE
        )
        .first()
        .map(|r| (r.virtual_key_code, r.unicode_char)),
        Some((0x25, 0))
    );
    assert_eq!(
        synth(
            crossterm29::event::KeyCode::F(12),
            crossterm29::event::KeyModifiers::NONE
        )
        .first()
        .map(|r| r.virtual_key_code),
        Some(0x7B)
    );
    let back_tab = synth(
        crossterm29::event::KeyCode::BackTab,
        crossterm29::event::KeyModifiers::SHIFT,
    );
    assert_eq!(back_tab.len(), 1);
    assert_eq!(back_tab[0].virtual_key_code, 0x09);
    assert_eq!(
        back_tab[0].control_key_state, SHIFT_PRESSED_FLAG,
        "BackTab round-trips as VK_TAB + SHIFT"
    );
}

/// A non-BMP character is one record per UTF-16 unit, so crossterm's
/// surrogate assembly reproduces the original Char event.
#[test]
fn key_records_split_non_bmp_characters_into_surrogate_units() {
    let records = synth(
        crossterm29::event::KeyCode::Char('\u{10437}'),
        crossterm29::event::KeyModifiers::NONE,
    );
    let units: Vec<u16> = records.iter().map(|r| r.unicode_char).collect();
    assert_eq!(units, vec![0xD801, 0xDC37]);
}

/// Releases and shapes the console parser cannot produce never map —
/// they could never be parked here to begin with.
#[test]
fn key_records_drop_releases_and_unparseable_codes() {
    let mut release = crossterm29::event::KeyEvent::new(
        crossterm29::event::KeyCode::Char('x'),
        crossterm29::event::KeyModifiers::NONE,
    );
    release.kind = crossterm29::event::KeyEventKind::Release;
    assert!(key_press_records(&release).is_empty());
    assert!(synth(
        crossterm29::event::KeyCode::Null,
        crossterm29::event::KeyModifiers::NONE
    )
    .is_empty());
}

/// niubash#373 CR round: the menu-dismissal Esc rides an Enter ONLY
/// inside the TAB window, and (niubash#486) only under the GNU
/// completion style. Outside the window the Enter stays a bare
/// `ReedlineEvent::Enter` — reedline 0.52 routes whole `Multiple`
/// batches to the history-search handler while Ctrl+R is active, and
/// that handler drops `Multiple(_)` as `Inapplicable`, so an
/// unconditionally wrapped Enter turned Ctrl+R's accepting Enter into a
/// dead key (the search match never loaded). A CONTROL chord (the
/// Ctrl+R itself) ends the window.
#[test]
fn paste_chunk_wrapper_dismissal_esc_rides_only_the_gnu_tab_window() {
    // No TAB since the last submit: the Enter stays bare — the shape
    // history search (and every non-completion flow) requires. True
    // under every completion style.
    for completion_style in [CompletionStyle::Column, CompletionStyle::Gnu] {
        let (mut detector, _queue) =
            paste_detector_and_queue_for_style(Vec::new(), completion_style);
        let event = detector.parse_event(cr());
        assert!(
            matches!(event, ReedlineEvent::Enter),
            "an Enter outside the TAB window must stay bare ({completion_style:?}): {event:?}"
        );
    }

    // TAB opens the window: the GNU style's follow-up Enter carries
    // the dismissal — its printed list reports `is_active` with no
    // selectable candidate, so a bare Enter would die in the engine's
    // no-op `MenuAccept`.
    let mut detector = gnu_paste_detector();
    detector.parse_event(tab());
    let event = detector.parse_event(cr());
    match &event {
        ReedlineEvent::Multiple(events) => {
            assert_eq!(events.len(), 2, "{event:?}");
            assert!(matches!(&events[0], ReedlineEvent::Esc));
            assert!(matches!(&events[1], ReedlineEvent::Enter));
        }
        other => panic!("expected dismissal + submit, got {other:?}"),
    }

    // The window closed with that submit: the next Enter is bare again.
    let event = detector.parse_event(cr());
    assert!(
        matches!(event, ReedlineEvent::Enter),
        "the window ended with the wrapped submit: {event:?}"
    );

    // A CONTROL chord ends the window without a submit: TAB, Ctrl+R,
    // Enter — the Enter belongs to the search and stays bare.
    let mut detector = gnu_paste_detector();
    detector.parse_event(tab());
    detector.parse_event(ctrl_r());
    let event = detector.parse_event(cr());
    assert!(
        matches!(event, ReedlineEvent::Enter),
        "a chord-cleared window must leave the search's Enter bare: {event:?}"
    );
}

/// niubash#486: under an interactive menu style the Enter inside the
/// TAB window stays BARE — reedline's `menu_took_the_key` (`MenuAccept`)
/// gives the open menu its first refusal and commits the highlighted
/// candidate into the editable line (the 1.1.0 behavior); a second
/// Enter then submits. The #373 wrap would dismiss the menu WITHOUT
/// committing — the regression this issue reports.
#[test]
fn paste_chunk_wrapper_interactive_menu_enter_stays_bare_for_the_accept() {
    for completion_style in [
        CompletionStyle::Column,
        CompletionStyle::List,
        CompletionStyle::Ide,
        CompletionStyle::Inline,
    ] {
        let (mut detector, _queue) =
            paste_detector_and_queue_for_style(Vec::new(), completion_style);
        detector.parse_event(tab());
        let event = detector.parse_event(cr());
        assert!(
            matches!(event, ReedlineEvent::Enter),
            "inside the TAB window an interactive menu's Enter must stay bare \
             ({completion_style:?}) so the engine can commit the candidate: {event:?}"
        );

        // The next Enter (the committed line's submit) is bare too.
        let event = detector.parse_event(cr());
        assert!(
            matches!(event, ReedlineEvent::Enter),
            "the follow-up submit stays bare ({completion_style:?}): {event:?}"
        );
    }
}

/// niubash#631: a detector carrying a cycle session cell, plus the
/// cell itself so a test can publish the session state the
/// CycleMenu would have published.
fn cycle_detector() -> (PasteChunkEditMode, SharedCycleSession) {
    let (detector, _queue) =
        paste_detector_and_queue_for_style(Vec::new(), CompletionStyle::Column);
    let session: SharedCycleSession = std::sync::Arc::new(std::sync::Mutex::new(
        crate::completion::cycle_menu::CycleSession::default(),
    ));
    (detector.with_cycle_session(Some(session.clone())), session)
}

/// Publish a live, spliced cycle session over the line `git ch`
/// (the state the CycleMenu leaves after TAB #1 on `git ch`).
fn arm_cycle_session(session: &SharedCycleSession, spliced: bool) {
    let mut state = session.lock().unwrap();
    state.open = true;
    state.snapshot = Some(crate::completion::cycle_menu::CycleSnapshot {
        buffer: "git ch".to_string(),
        cursor: 6,
    });
    state.spliced = spliced;
}

fn esc() -> ReedlineRawEvent {
    paste_key(
        crossterm29::event::KeyCode::Esc,
        crossterm29::event::KeyModifiers::NONE,
    )
}

#[test]
fn issue631_tab_binding_shape_follows_the_interaction_axis() {
    // insert: the pre-#631 binding, byte for byte — open the menu,
    // falling back to the engine's Complete edit.
    let mut insert_map = default_emacs_keybindings();
    add_menu_keybindings(&mut insert_map, CompletionInteraction::Insert);
    assert_eq!(
        insert_map.find_binding(KeyModifiers::NONE, KeyCode::Tab),
        Some(ReedlineEvent::UntilFound(vec![
            ReedlineEvent::Menu(COMPLETION_MENU.to_string()),
            ReedlineEvent::Edit(vec![EditCommand::Complete]),
        ]))
    );
    // cycle: TAB is MenuNext first (advance an open menu), falling
    // through to opening the menu when none is open.
    let mut cycle_map = default_emacs_keybindings();
    add_menu_keybindings(&mut cycle_map, CompletionInteraction::Cycle);
    assert_eq!(
        cycle_map.find_binding(KeyModifiers::NONE, KeyCode::Tab),
        Some(ReedlineEvent::UntilFound(vec![
            ReedlineEvent::MenuNext,
            ReedlineEvent::Menu(COMPLETION_MENU.to_string()),
        ]))
    );
    // Shift-TAB navigates backwards under both interactions.
    for map in [insert_map, cycle_map] {
        assert_eq!(
            map.find_binding(KeyModifiers::SHIFT, KeyCode::BackTab),
            Some(ReedlineEvent::MenuPrevious)
        );
    }
}

#[test]
fn issue631_wrapper_esc_rolls_back_a_spliced_cycle_session() {
    let (mut detector, session) = cycle_detector();
    arm_cycle_session(&session, true);
    detector.parse_event(tab());
    let event = detector.parse_event(esc());
    match &event {
        ReedlineEvent::Multiple(events) => {
            assert_eq!(events.len(), 2, "{event:?}");
            // Restore first, then the Esc that closes the menu.
            assert_eq!(
                events[0],
                ReedlineEvent::Edit(crate::completion::cycle_menu::rollback_edits(
                    &crate::completion::cycle_menu::CycleSnapshot {
                        buffer: "git ch".to_string(),
                        cursor: 6,
                    },
                ))
            );
            assert!(matches!(&events[1], ReedlineEvent::Esc));
        }
        other => panic!("expected rollback + Esc, got {other:?}"),
    }
    // The session was consumed: no second rollback can fire.
    assert!(!session.lock().unwrap().is_open());
}

#[test]
fn issue631_wrapper_esc_without_a_splice_stays_a_plain_esc() {
    let (mut detector, session) = cycle_detector();
    arm_cycle_session(&session, false);
    detector.parse_event(tab());
    let event = detector.parse_event(esc());
    assert!(
        matches!(event, ReedlineEvent::Esc),
        "nothing was spliced, so nothing rolls back: {event:?}"
    );
    assert!(!session.lock().unwrap().is_open());
}

/// niubash#821: the Enter inside a live cycle session stays BARE —
/// the #631 wrap (`Multiple[MenuAccept, Enter]`, the one-press
/// accept-and-run) is gone. The engine's submit first refusal
/// (`menu_took_the_key` → `MenuAccept`) now decides with the exact
/// menu state: a live session takes the key (accept, menu closes,
/// editing continues) and only a SECOND Enter submits.
#[test]
fn issue821_wrapper_enter_stays_bare_inside_a_live_cycle_session() {
    let (mut detector, session) = cycle_detector();
    arm_cycle_session(&session, true);
    detector.parse_event(tab());
    let event = detector.parse_event(cr());
    assert!(
        matches!(event, ReedlineEvent::Enter),
        "inside a live session the Enter must reach the engine bare so \
         its open-menu first refusal can accept: {event:?}"
    );

    // No live session (cell attached but closed): the Enter stays
    // bare too — the #486 first-refusal shape decides, not a wrap.
    let (mut detector, session) = cycle_detector();
    assert!(!session.lock().unwrap().is_open());
    detector.parse_event(tab());
    let event = detector.parse_event(cr());
    assert!(
        matches!(event, ReedlineEvent::Enter),
        "no live cycle session, no accept wrap: {event:?}"
    );
}

/// Publish a live cycle session the way the CycleMenu leaves it
/// after TAB #1 on `git ch`: candidates frozen, candidate 1 in
/// the line (region 4..12), snapshot span 4..6.
fn arm_cycle_session_with_candidates(session: &SharedCycleSession) {
    use crate::completion::cycle_menu::CycleCandidate;
    let mut state = session.lock().unwrap();
    state.open = true;
    state.snapshot = Some(crate::completion::cycle_menu::CycleSnapshot {
        buffer: "git ch".to_string(),
        cursor: 6,
    });
    state.spliced = true;
    state.candidates = vec![
        CycleCandidate {
            value: "checkout".to_string(),
            append_whitespace: false,
        },
        CycleCandidate {
            value: "cherry".to_string(),
            append_whitespace: false,
        },
    ];
    state.span = (4, 6);
    state.index = 0;
    state.region = (4, 12);
    state.nav_seq = 0;
}

#[test]
fn issue631_wrapper_tab_issues_the_navigation_splice_itself() {
    let (mut detector, session) = cycle_detector();
    arm_cycle_session_with_candidates(&session);

    // TAB: the wrapper returns the whole-line splice to candidate
    // 2 directly — no MenuNext reaches the bindings, so the line
    // and the grid highlight can never sit a paint apart.
    let event = detector.parse_event(tab());
    assert_eq!(
        event,
        ReedlineEvent::Edit(crate::completion::cycle_menu::whole_line_edits(
            "git cherry",
            10,
        ))
    );
    {
        let state = session.lock().unwrap();
        assert_eq!(state.index, 1);
        assert_eq!(state.region, (4, 10));
        assert_eq!(state.nav_seq, 1);
    }
    // TAB again wraps to candidate 1; Shift-TAB wraps back.
    let event = detector.parse_event(tab());
    assert_eq!(
        event,
        ReedlineEvent::Edit(crate::completion::cycle_menu::whole_line_edits(
            "git checkout",
            12,
        ))
    );
    let event = detector.parse_event(paste_key(
        crossterm29::event::KeyCode::BackTab,
        crossterm29::event::KeyModifiers::SHIFT,
    ));
    assert_eq!(
        event,
        ReedlineEvent::Edit(crate::completion::cycle_menu::whole_line_edits(
            "git cherry",
            10,
        ))
    );
    let state = session.lock().unwrap();
    assert_eq!(state.index, 1);
    assert_eq!(state.nav_seq, 3);
}

// niubash#833 carry-over: a poisoned cycle-session lock recovers
// the state (unwrap_or_else(into_inner)) instead of
// cycle_navigation_edits silently yielding None — TAB still
// navigates the live session.
#[test]
fn issue833_poisoned_cycle_session_still_navigates() {
    let (mut detector, session) = cycle_detector();
    arm_cycle_session_with_candidates(&session);
    // Poison the session mutex: a panicking holder, the shape
    // the #833 recovery idiom exists for.
    let poisoner = session.clone();
    let handle = std::thread::spawn(move || {
        let _guard = poisoner.lock().unwrap();
        panic!("poison the cycle session for the #833 pin");
    });
    assert!(handle.join().is_err());
    assert!(session.lock().is_err(), "the mutex must be poisoned");

    let event = detector.parse_event(tab());
    assert_eq!(
        event,
        ReedlineEvent::Edit(crate::completion::cycle_menu::whole_line_edits(
            "git cherry",
            10,
        ))
    );
    let state = session.lock().unwrap_or_else(|e| e.into_inner());
    assert_eq!(state.index, 1);
}

/// The menu-select session the CycleMenu publishes after TAB #1
/// (niubash#778): three candidates, candidate 0 spliced and
/// highlighted.
fn arm_select_session_with_three_candidates(session: &SharedCycleSession) {
    use crate::completion::cycle_menu::CycleCandidate;
    let mut state = session.lock().unwrap();
    state.open = true;
    state.select_mode = true;
    state.snapshot = Some(crate::completion::cycle_menu::CycleSnapshot {
        buffer: "git ch".to_string(),
        cursor: 6,
    });
    state.spliced = true;
    state.candidates = vec![
        CycleCandidate {
            value: "checkout".to_string(),
            append_whitespace: false,
        },
        CycleCandidate {
            value: "cherry".to_string(),
            append_whitespace: false,
        },
        CycleCandidate {
            value: "cherry-pick".to_string(),
            append_whitespace: false,
        },
    ];
    state.span = (4, 6);
    state.index = 0;
    state.region = (4, 12);
    state.nav_seq = 0;
}

#[test]
fn issue778_select_down_moves_to_candidate_1_and_up_wraps_to_the_last() {
    let (mut detector, session) = cycle_detector();
    arm_select_session_with_three_candidates(&session);

    // Down from the TAB-#1 highlight (index 0) is candidate 1 —
    // spliced by the wrapper in THIS key batch, so the line and the
    // grid highlight move together.
    let event = detector.parse_event(paste_key(
        crossterm29::event::KeyCode::Down,
        crossterm29::event::KeyModifiers::NONE,
    ));
    assert_eq!(
        event,
        ReedlineEvent::Edit(crate::completion::cycle_menu::whole_line_edits(
            "git cherry",
            10,
        ))
    );
    {
        let state = session.lock().unwrap();
        assert!(state.is_open(), "the arrow navigates, it does not close");
        assert_eq!(state.index, 1);
        assert_eq!(state.region, (4, 10));
        assert_eq!(state.nav_seq, 1);
    }

    // Up steps back to candidate 0, then up again wraps to the last.
    let event = detector.parse_event(paste_key(
        crossterm29::event::KeyCode::Up,
        crossterm29::event::KeyModifiers::NONE,
    ));
    assert_eq!(
        event,
        ReedlineEvent::Edit(crate::completion::cycle_menu::whole_line_edits(
            "git checkout",
            12,
        ))
    );
    let event = detector.parse_event(paste_key(
        crossterm29::event::KeyCode::Up,
        crossterm29::event::KeyModifiers::NONE,
    ));
    assert_eq!(
        event,
        ReedlineEvent::Edit(crate::completion::cycle_menu::whole_line_edits(
            "git cherry-pick",
            15,
        ))
    );
    let state = session.lock().unwrap();
    assert_eq!(state.index, 2);
    assert_eq!(state.region, (4, 15));
    assert_eq!(state.nav_seq, 3);
}

/// A 3-column, 2-row select session over `c0`..`c4` (niubash#778):
/// the last column is one cell short, exactly the painted geometry
/// (`c0 c2 c4 / c1 c3`) and the zsh `domenuselect` cell table.
fn arm_select_grid_session(session: &SharedCycleSession) {
    use crate::completion::cycle_menu::{CycleCandidate, CycleGrid};
    let mut state = session.lock().unwrap();
    state.open = true;
    state.select_mode = true;
    state.snapshot = Some(crate::completion::cycle_menu::CycleSnapshot {
        buffer: "c".to_string(),
        cursor: 1,
    });
    state.spliced = true;
    state.candidates = (0..5)
        .map(|index| CycleCandidate {
            value: format!("c{index}"),
            append_whitespace: false,
        })
        .collect();
    state.span = (0, 1);
    state.index = 0;
    state.region = (0, 2);
    state.grid = CycleGrid {
        rows: 2,
        mcols: 12,
        starts: vec![0, 4, 8],
        fields: vec![4, 4, 4],
    };
    state.mcol = 0;
    state.wish_col = 0;
    state.nav_seq = 0;
}

#[test]
fn issue778_select_arrow_grid_splices_every_step_like_zsh() {
    // The same 3x2-short-last-column walk as the menu unit test,
    // driven through the wrapper: every arrow's target is spliced in
    // THAT key batch, so the line never lags the grid highlight. The
    // expected sequence is zsh 5.9.2 under a PTY for this list
    // (Src/Zle/complist.c domenuselect, mcol/wishcol + adjust_mcol).
    let (mut detector, session) = cycle_detector();
    arm_select_grid_session(&session);
    let arrow = |code| paste_key(code, crossterm29::event::KeyModifiers::NONE);
    use crossterm29::event::KeyCode;
    let walk = [
        (KeyCode::Down, "c1"),
        (KeyCode::Down, "c2"),
        (KeyCode::Down, "c3"),
        (KeyCode::Right, "c1"),
        (KeyCode::Right, "c3"),
        (KeyCode::Right, "c1"),
        (KeyCode::Left, "c4"),
        (KeyCode::Up, "c3"),
        (KeyCode::Up, "c2"),
        (KeyCode::Up, "c1"),
        (KeyCode::Left, "c4"),
        (KeyCode::Right, "c1"),
        (KeyCode::Up, "c0"),
        (KeyCode::Down, "c1"),
    ];
    for (step, (code, expected)) in walk.into_iter().enumerate() {
        let event = detector.parse_event(arrow(code));
        assert_eq!(
            event,
            ReedlineEvent::Edit(crate::completion::cycle_menu::whole_line_edits(expected, 2)),
            "step {step} ({code:?})"
        );
        let state = session.lock().unwrap();
        assert_eq!(state.index, expected[1..].parse::<usize>().unwrap());
        assert_eq!(state.nav_seq as usize, step + 1);
        assert!(state.is_open(), "arrow navigation keeps the menu open");
    }
}

#[test]
fn issue778_arrows_keep_their_normal_translation_without_a_menu() {
    // The wrapper only intercepts arrows inside a live select
    // session; the default bindings keep MenuUp/Down/Left/Right
    // first with the line/history fallback, so nothing is stolen.
    let mut map = default_emacs_keybindings();
    add_menu_keybindings(&mut map, CompletionInteraction::Select);
    assert_eq!(
        map.find_binding(KeyModifiers::NONE, KeyCode::Up),
        Some(ReedlineEvent::UntilFound(vec![
            ReedlineEvent::MenuUp,
            ReedlineEvent::Up,
        ]))
    );
    assert_eq!(
        map.find_binding(KeyModifiers::NONE, KeyCode::Down),
        Some(ReedlineEvent::UntilFound(vec![
            ReedlineEvent::MenuDown,
            ReedlineEvent::Down,
        ]))
    );
    assert_eq!(
        map.find_binding(KeyModifiers::NONE, KeyCode::Left),
        Some(ReedlineEvent::UntilFound(vec![
            ReedlineEvent::MenuLeft,
            ReedlineEvent::Left,
        ]))
    );
    assert_eq!(
        map.find_binding(KeyModifiers::NONE, KeyCode::Right),
        Some(ReedlineEvent::UntilFound(vec![
            ReedlineEvent::HistoryHintComplete,
            ReedlineEvent::MenuRight,
            ReedlineEvent::Right,
        ]))
    );

    // With a closed session the same keys reach the bindings.
    let (mut detector, session) = cycle_detector();
    assert!(!session.lock().unwrap().is_open());
    let event = detector.parse_event(paste_key(
        crossterm29::event::KeyCode::Down,
        crossterm29::event::KeyModifiers::NONE,
    ));
    assert_eq!(
        event,
        ReedlineEvent::UntilFound(vec![ReedlineEvent::MenuDown, ReedlineEvent::Down])
    );
}

#[test]
fn issue778_select_up_from_the_first_highlight_wraps_to_the_last() {
    let (mut detector, session) = cycle_detector();
    arm_select_session_with_three_candidates(&session);

    let event = detector.parse_event(paste_key(
        crossterm29::event::KeyCode::Up,
        crossterm29::event::KeyModifiers::NONE,
    ));
    assert_eq!(
        event,
        ReedlineEvent::Edit(crate::completion::cycle_menu::whole_line_edits(
            "git cherry-pick",
            15,
        ))
    );
    let state = session.lock().unwrap();
    assert_eq!(state.index, 2);
    assert_eq!(state.nav_seq, 1);
}

#[test]
fn issue778_cycle_interaction_keeps_the_arrows_on_the_line() {
    // The arrow capture is a menu-select feature: under `cycle`
    // the same key still ends the session and keeps its normal
    // line/history translation.
    let (mut detector, session) = cycle_detector();
    arm_cycle_session_with_candidates(&session);
    let event = detector.parse_event(paste_key(
        crossterm29::event::KeyCode::Down,
        crossterm29::event::KeyModifiers::NONE,
    ));
    assert!(
        !matches!(event, ReedlineEvent::Edit(_)),
        "cycle mode does not splice on Down: {event:?}"
    );
    assert!(!session.lock().unwrap().is_open());
}

#[test]
fn issue631_wrapper_edit_key_ends_the_cycle_session_as_accepted() {
    let (mut detector, session) = cycle_detector();
    arm_cycle_session(&session, true);
    // A plain character is an edit on the spliced candidate: the
    // session ends (accepted in place) at translation time, so a
    // following Esc is a plain menu-close Esc with no rollback.
    detector.parse_event(paste_key(
        crossterm29::event::KeyCode::Char('x'),
        crossterm29::event::KeyModifiers::NONE,
    ));
    assert!(!session.lock().unwrap().is_open());
    let event = detector.parse_event(esc());
    assert!(
        matches!(event, ReedlineEvent::Esc),
        "the accepted session leaves nothing to roll back: {event:?}"
    );
}

/// niubash#1129: one engine `bind` row on the EOF key for KEYMAP.
fn issue1129_ctrl_d_entry(
    keymap: &str,
    kind: rubash::api::BindKindView,
) -> rubash::api::BindEntryView {
    rubash::api::BindEntryView {
        keyseq: r"\C-d".to_string(),
        bytes: decode_keyseq_bytes(r"\C-d").unwrap_or_default(),
        kind,
        keymap: keymap.to_string(),
        dump: String::new(),
    }
}

/// niubash#1129: GNU's pre-dispatch VEOF check (readline.c:677)
/// keeps Ctrl+D's EOF whatever the key is bound to. Restating the
/// emacs default `"\C-d": delete-char` (every `bind -p` dump does)
/// used to install a plain delete — Ctrl+D did nothing at an empty
/// prompt. Built for every keymap target, the slot carries `CtrlD`
/// (EOF on an empty line, delete-char otherwise), while the
/// registry still lists the script binding as written.
#[test]
fn issue1129_restated_delete_char_on_the_eof_key_keeps_eof() {
    use crate::keymap_registry::{KeymapMode, KeymapSource};
    use rubash::api::BindKindView as BindKind;
    let delete_char = || BindKind::Function {
        name: "delete-char".to_string(),
    };
    for (defaults, target, mode, keymap) in [
        (
            default_emacs_keybindings(),
            NativeKeymapTarget::Emacs,
            KeymapMode::Emacs,
            "emacs-standard",
        ),
        (
            default_vi_insert_keybindings(),
            NativeKeymapTarget::ViInsert,
            KeymapMode::ViInsert,
            "vi-insert",
        ),
        (
            default_vi_normal_keybindings(),
            NativeKeymapTarget::ViNormal,
            KeymapMode::ViNormal,
            "vi-command",
        ),
    ] {
        let engine = vec![issue1129_ctrl_d_entry(keymap, delete_char())];
        let (built, entries, dropped) = build_keymap_for_target(
            defaults,
            target,
            mode,
            &NativeWidgetConfig::default(),
            &[],
            &[],
            &engine,
            CompletionInteraction::Insert,
        );
        assert!(dropped.is_empty(), "{keymap}: {dropped:?}");
        assert_eq!(
            built.find_binding(KeyModifiers::CONTROL, KeyCode::Char('d')),
            Some(ReedlineEvent::CtrlD),
            "{keymap}: the EOF key keeps GNU's VEOF contract"
        );
        let row = entries
            .iter()
            .find(|entry| entry.key_display == "\"\\C-d\"")
            .unwrap_or_else(|| panic!("{keymap}: registry row for the EOF key"));
        assert_eq!(row.source, KeymapSource::Script, "{keymap}");
    }
}

/// niubash#1129: the rule is the EOF key's alone — `delete-char` on
/// any other key stays a plain delete (GNU's `rl_delete` dings at an
/// empty line there), and the unrebound default stays `CtrlD`.
#[test]
fn issue1129_veof_rule_leaves_other_keys_and_the_default_alone() {
    use rubash::api::{BindEntryView as BindEntry, BindKindView as BindKind};
    let engine = vec![BindEntry {
        keyseq: r"\C-o".to_string(),
        bytes: decode_keyseq_bytes(r"\C-o").unwrap_or_default(),
        kind: BindKind::Function {
            name: "delete-char".to_string(),
        },
        keymap: "emacs-standard".to_string(),
        dump: String::new(),
    }];
    let (built, _, dropped) = build_keymap_for_target(
        default_emacs_keybindings(),
        NativeKeymapTarget::Emacs,
        crate::keymap_registry::KeymapMode::Emacs,
        &NativeWidgetConfig::default(),
        &[],
        &[],
        &engine,
        CompletionInteraction::Insert,
    );
    assert!(dropped.is_empty(), "{dropped:?}");
    assert_eq!(
        built.find_binding(KeyModifiers::CONTROL, KeyCode::Char('o')),
        Some(edit_event(EditCommand::Delete))
    );
    assert_eq!(
        built.find_binding(KeyModifiers::CONTROL, KeyCode::Char('d')),
        Some(ReedlineEvent::CtrlD)
    );
    // The pure rule: CtrlD itself and editor-native events other
    // than delete-char keep their binding.
    assert_eq!(veof_key_event(ReedlineEvent::CtrlD), None);
    assert_eq!(
        veof_key_event(edit_event(EditCommand::KillLine)),
        None,
        "editor-native bindings other than delete-char are not rewritten"
    );
    assert_eq!(
        veof_key_event(edit_event(EditCommand::Delete)),
        Some(ReedlineEvent::CtrlD)
    );
}

/// niubash#1129: a host-routed binding of the EOF key (`bind -x`, a
/// host readline command, a plugin ABI binding) is wrapped once in
/// the VEOF prefix; the REPL resolves it against the live line.
#[test]
fn issue1129_host_routed_eof_key_binding_is_wrapped_and_resolved() {
    use rubash::api::BindKindView as BindKind;
    let engine = vec![issue1129_ctrl_d_entry(
        "emacs-standard",
        BindKind::Execute {
            command: "echo widget".to_string(),
        },
    )];
    let (built, _, dropped) = build_keymap_for_target(
        default_emacs_keybindings(),
        NativeKeymapTarget::Emacs,
        crate::keymap_registry::KeymapMode::Emacs,
        &NativeWidgetConfig::default(),
        &[],
        &[],
        &engine,
        CompletionInteraction::Insert,
    );
    assert!(dropped.is_empty(), "{dropped:?}");
    let inner = format!("{BINDX_HOST_COMMAND_PREFIX}0");
    let wrapped = format!("{VEOF_HOST_COMMAND_PREFIX}{inner}");
    assert_eq!(
        built.find_binding(KeyModifiers::CONTROL, KeyCode::Char('d')),
        Some(ReedlineEvent::ExecuteHostCommand(wrapped.clone()))
    );
    // Wrapping is idempotent: an already-wrapped slot is left alone.
    assert_eq!(
        veof_key_event(ReedlineEvent::ExecuteHostCommand(wrapped.clone())),
        None
    );
    // delete-char-or-list (a host readline command) takes the same route.
    let listing = format!("{READLINE_HOST_COMMAND_PREFIX}delete-char-or-list");
    assert_eq!(
        veof_key_event(ReedlineEvent::ExecuteHostCommand(listing.clone())),
        Some(ReedlineEvent::ExecuteHostCommand(format!(
            "{VEOF_HOST_COMMAND_PREFIX}{listing}"
        )))
    );

    // Empty line: GNU's EOF. Non-empty: the bound command itself.
    assert_eq!(
        resolve_veof_signal(Signal::HostCommand(wrapped.clone()), true),
        Signal::CtrlD
    );
    assert_eq!(
        resolve_veof_signal(Signal::HostCommand(wrapped), false),
        Signal::HostCommand(inner.clone())
    );
    // Unwrapped payloads and every other signal pass through.
    assert_eq!(
        resolve_veof_signal(Signal::HostCommand(inner.clone()), true),
        Signal::HostCommand(inner)
    );
    for signal in [
        Signal::CtrlD,
        Signal::CtrlC,
        Signal::Success(String::new()),
        Signal::ExternalBreak(String::new()),
    ] {
        assert_eq!(resolve_veof_signal(signal.clone(), true), signal);
    }
}

/// niubash#1129: the `--noediting` reader's canonical VEOF rule for
/// a cooked console line — Ctrl+D at the start of the line is EOF,
/// after text it is a flush (the unit vanishes from the line).
#[test]
fn issue1129_cooked_console_veof_follows_the_canonical_discipline() {
    assert_eq!(cooked_console_veof("\u{4}\r\n"), None);
    assert_eq!(cooked_console_veof("\u{4}"), None);
    assert_eq!(cooked_console_veof("\u{4}echo late\r\n"), None);
    assert_eq!(
        cooked_console_veof("ab\u{4}cd\r\n").as_deref(),
        Some("abcd\r\n")
    );
    assert_eq!(
        cooked_console_veof("  \u{4}\r\n").as_deref(),
        Some("  \r\n")
    );
    assert_eq!(
        cooked_console_veof("echo ok\r\n").as_deref(),
        Some("echo ok\r\n")
    );
}
