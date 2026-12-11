use super::*;
use std::path::PathBuf;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ch(c: char) -> KeyEvent {
    key(KeyCode::Char(c))
}

fn row(id: &str, kind: UiRowKind, state: &str, hint: &str) -> UiRow {
    UiRow {
        id: id.into(),
        kind,
        state: state.into(),
        hint: hint.into(),
    }
}

fn fake_sections() -> Vec<UiSection> {
    vec![
        UiSection {
            title: "Installed & ready \u{2014} sources".into(),
            rows: vec![
                row(
                    "oh-my-bash",
                    UiRowKind::Source { missing: false },
                    "ready",
                    "hint-a",
                ),
                row(
                    "bash-it",
                    UiRowKind::Source { missing: false },
                    "ready",
                    "hint-b",
                ),
            ],
            global: false,
        },
        UiSection {
            title: "Themes".into(),
            rows: vec![row(
                "agnoster",
                UiRowKind::Theme {
                    source_id: "oh-my-bash".into(),
                },
                "theme",
                "oh-my-bash",
            )],
            global: false,
        },
        UiSection {
            title: "Recipes \u{2014} plugins (not installed)".into(),
            rows: vec![
                row(
                    "z",
                    UiRowKind::Recipe {
                        installable: true,
                        installed: false,
                    },
                    "available",
                    "fast jumper",
                ),
                row(
                    "manual-thing",
                    UiRowKind::Recipe {
                        installable: false,
                        installed: false,
                    },
                    "available",
                    "no driver",
                ),
            ],
            global: false,
        },
        UiSection {
            title: "Collections".into(),
            rows: vec![row(
                "starter",
                UiRowKind::Collection { builtin: true },
                "built-in",
                "the starter set",
            )],
            global: false,
        },
        UiSection {
            title: "Global verbs".into(),
            rows: vec![row(
                "sync",
                UiRowKind::Collection { builtin: false },
                "global",
                "update every source",
            )],
            global: true,
        },
    ]
}

fn selected_id(model: &TuiModel) -> String {
    model.selected_row().expect("a row is selected").id.clone()
}

#[test]
fn issue186_m1_navigation_skips_section_headers_and_clamps() {
    let mut model = TuiModel::new(fake_sections());
    assert_eq!(selected_id(&model), "oh-my-bash");
    let mut walked = vec![selected_id(&model)];
    for _ in 0..6 {
        let effect = model.handle_key(ch('j'), 10);
        assert_eq!(effect, TuiEffect::SelectionChanged);
        walked.push(selected_id(&model));
    }
    assert_eq!(
        walked,
        [
            "oh-my-bash",
            "bash-it",
            "agnoster",
            "z",
            "manual-thing",
            "starter",
            "sync"
        ]
    );
    // Bottom end clamps: one more j changes nothing, reports no move.
    assert_eq!(model.handle_key(ch('j'), 10), TuiEffect::None);
    assert_eq!(selected_id(&model), "sync");
    // k walks back up; Down/Up arrows are the same moves.
    assert_eq!(model.handle_key(ch('k'), 10), TuiEffect::SelectionChanged);
    assert_eq!(selected_id(&model), "starter");
    assert_eq!(
        model.handle_key(key(KeyCode::Down), 10),
        TuiEffect::SelectionChanged
    );
    assert_eq!(selected_id(&model), "sync");
    assert_eq!(
        model.handle_key(key(KeyCode::Up), 10),
        TuiEffect::SelectionChanged
    );
    assert_eq!(selected_id(&model), "starter");
    // Key-release events never act (Windows terminals report them).
    let release = KeyEvent {
        code: KeyCode::Char('j'),
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Release,
        state: crossterm::event::KeyEventState::NONE,
    };
    assert_eq!(model.handle_key(release, 10), TuiEffect::None);
    assert_eq!(selected_id(&model), "starter");
}

#[test]
fn issue186_m1_page_home_end_moves() {
    let rows: Vec<UiRow> = (0..30)
        .map(|index| {
            row(
                &format!("src-{index:02}"),
                UiRowKind::Source { missing: false },
                "ready",
                "hint",
            )
        })
        .collect();
    let mut model = TuiModel::new(vec![UiSection {
        title: "Sources".into(),
        rows,
        global: false,
    }]);
    assert_eq!(selected_id(&model), "src-00");
    model.handle_key(key(KeyCode::PageDown), 5);
    assert_eq!(selected_id(&model), "src-05");
    model.handle_key(key(KeyCode::PageDown), 5);
    assert_eq!(selected_id(&model), "src-10");
    model.handle_key(key(KeyCode::PageUp), 5);
    assert_eq!(selected_id(&model), "src-05");
    model.handle_key(ch('G'), 5);
    assert_eq!(selected_id(&model), "src-29");
    // The scroll window follows the cursor.
    assert!(model.cursor >= model.scroll && model.cursor < model.scroll + 5);
    model.handle_key(ch('g'), 5);
    assert_eq!(selected_id(&model), "src-00");
    assert_eq!(model.scroll, 0);
}

#[test]
fn issue186_m1_quit_keys() {
    for quit_key in [
        ch('q'),
        key(KeyCode::Esc),
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
    ] {
        let mut model = TuiModel::new(fake_sections());
        assert_eq!(model.handle_key(quit_key, 10), TuiEffect::Quit);
        assert!(model.quit);
    }
}

#[test]
fn issue186_m1_help_bar_is_generated_from_the_key_table() {
    let bar = help_bar();
    for entry in TUI_KEYS {
        assert!(
            bar.contains(&format!("{} {}", entry.key, entry.label)),
            "help bar is missing table entry {entry:?}: {bar}"
        );
    }
    // The #186 keymap, as shipped for M1+M2.
    assert!(bar.contains("i install"));
    assert!(bar.contains("u update"));
    assert!(bar.contains("x remove"));
    assert!(bar.contains("p preview"));
    assert!(bar.contains("q quit"));
}

#[test]
fn issue186_m1_dispatch_maps_keys_to_verbs_per_row_kind() {
    // Recipe: i and Enter both dispatch add.
    let mut model = TuiModel::new(fake_sections());
    model.handle_key(ch('G'), 10); // sync row (global)
    model.handle_key(ch('k'), 10); // starter
    model.handle_key(ch('k'), 10); // manual-thing
    model.handle_key(ch('k'), 10); // z
    assert_eq!(selected_id(&model), "z");
    assert_eq!(
        model.handle_key(ch('i'), 10),
        TuiEffect::RunVerb {
            verb: "add",
            target: "z".into()
        }
    );
    assert_eq!(model.busy.as_deref(), Some("add z"));
    model.job_finished(Ok("installed".into()));
    assert_eq!(
        model.handle_key(key(KeyCode::Enter), 10),
        TuiEffect::RunVerb {
            verb: "add",
            target: "z".into()
        }
    );
    model.job_finished(Ok("installed".into()));

    // Source: u dispatches update; i explains instead of acting.
    model.handle_key(ch('g'), 10);
    assert_eq!(selected_id(&model), "oh-my-bash");
    assert_eq!(model.handle_key(ch('i'), 10), TuiEffect::None);
    assert!(model
        .status
        .as_deref()
        .unwrap()
        .contains("already installed"));
    assert_eq!(
        model.handle_key(ch('u'), 10),
        TuiEffect::RunVerb {
            verb: "update",
            target: "oh-my-bash".into()
        }
    );
    model.job_finished(Ok("updated".into()));

    // Theme: Enter enables, x disables (reversible — no confirm).
    model.handle_key(ch('j'), 10);
    model.handle_key(ch('j'), 10);
    assert_eq!(selected_id(&model), "agnoster");
    assert_eq!(
        model.handle_key(key(KeyCode::Enter), 10),
        TuiEffect::RunVerb {
            verb: "enable",
            target: "agnoster".into()
        }
    );
    model.job_finished(Ok("enabled".into()));
    assert_eq!(
        model.handle_key(ch('x'), 10),
        TuiEffect::RunVerb {
            verb: "disable",
            target: "agnoster".into()
        }
    );
    model.job_finished(Ok("disabled".into()));
    assert_eq!(model.handle_key(ch('u'), 10), TuiEffect::None);
    assert!(model
        .status
        .as_deref()
        .unwrap()
        .contains("with their source"));

    // Collection: Enter and i apply; the global row syncs on u/Enter.
    model.handle_key(ch('G'), 10);
    model.handle_key(ch('k'), 10);
    assert_eq!(selected_id(&model), "starter");
    assert_eq!(
        model.handle_key(ch('i'), 10),
        TuiEffect::RunVerb {
            verb: "apply",
            target: "starter".into()
        }
    );
    model.job_finished(Ok("applied".into()));
    model.handle_key(ch('j'), 10);
    assert_eq!(selected_id(&model), "sync");
    assert_eq!(
        model.handle_key(ch('u'), 10),
        TuiEffect::RunVerb {
            verb: "sync",
            target: "sync".into()
        }
    );
}

#[test]
fn issue186_m1_remove_needs_a_second_x_and_moving_cancels() {
    let mut model = TuiModel::new(fake_sections());
    assert_eq!(selected_id(&model), "oh-my-bash");
    assert_eq!(model.handle_key(ch('x'), 10), TuiEffect::None);
    assert!(model
        .status
        .as_deref()
        .unwrap()
        .contains("Press x again to confirm"));
    // Moving away cancels the armed confirmation.
    model.handle_key(ch('j'), 10);
    model.handle_key(ch('k'), 10);
    assert_eq!(selected_id(&model), "oh-my-bash");
    assert_eq!(model.handle_key(ch('x'), 10), TuiEffect::None);
    // Second x on the same row dispatches the removal.
    assert_eq!(
        model.handle_key(ch('x'), 10),
        TuiEffect::RunVerb {
            verb: "remove-source",
            target: "oh-my-bash".into()
        }
    );
}

#[test]
fn issue186_m1_busy_blocks_verbs_but_not_navigation() {
    let mut model = TuiModel::new(fake_sections());
    model.handle_key(ch('G'), 10);
    model.handle_key(ch('k'), 10);
    model.handle_key(ch('k'), 10);
    model.handle_key(ch('k'), 10);
    assert_eq!(selected_id(&model), "z");
    assert!(matches!(
        model.handle_key(ch('i'), 10),
        TuiEffect::RunVerb { .. }
    ));
    // While the add runs: verbs refuse with a busy note, j still moves.
    assert_eq!(model.handle_key(ch('u'), 10), TuiEffect::None);
    assert!(model.status.as_deref().unwrap().contains("busy: add z"));
    assert_eq!(model.handle_key(ch('j'), 10), TuiEffect::SelectionChanged);
    // A failed job surfaces the error and clears busy.
    model.job_finished(Err("network unreachable".into()));
    assert!(model.busy.is_none());
    assert_eq!(model.status.as_deref(), Some("failed: network unreachable"));
    // A landed job's summary becomes the status. (Selection sits on
    // manual-thing after the j above; step back to z first.)
    model.handle_key(ch('k'), 10);
    assert_eq!(selected_id(&model), "z");
    assert!(matches!(
        model.handle_key(ch('i'), 10),
        TuiEffect::RunVerb { .. }
    ));
    model.job_finished(Ok("installed 'z'".into()));
    assert_eq!(model.status.as_deref(), Some("installed 'z'"));
}

#[test]
fn issue186_m1_t_is_unbound_and_slash_points_at_m3() {
    let mut model = TuiModel::new(fake_sections());
    assert_eq!(model.handle_key(ch('t'), 10), TuiEffect::None);
    let status = model.status.as_deref().unwrap();
    assert!(status.contains("unbound"), "{status}");
    assert!(status.contains("trust"), "{status}");
    assert_eq!(model.handle_key(ch('/'), 10), TuiEffect::None);
    assert!(model.status.as_deref().unwrap().contains("M3"));
}

#[test]
fn issue186_m1_selection_survives_inventory_rebuild_by_id() {
    let mut model = TuiModel::new(fake_sections());
    model.handle_key(ch('G'), 10);
    model.handle_key(ch('k'), 10);
    model.handle_key(ch('k'), 10);
    model.handle_key(ch('k'), 10);
    assert_eq!(selected_id(&model), "z");
    // Reordered inventory: the selection follows the row id.
    let mut rebuilt = fake_sections();
    rebuilt.reverse();
    model.set_sections(rebuilt);
    assert_eq!(selected_id(&model), "z");
    // The selected row vanished: selection clamps to a live row.
    let mut shrunk = fake_sections();
    shrunk[2].rows.clear();
    model.set_sections(shrunk);
    assert!(model.selected_row().is_some());
}

#[test]
fn issue186_m1_enter_exit_steps_are_inverse_pairs() {
    let inverse = |step: TermStep| match step {
        TermStep::EnableRawMode => TermStep::DisableRawMode,
        TermStep::DisableRawMode => TermStep::EnableRawMode,
        TermStep::EnterAlternateScreen => TermStep::LeaveAlternateScreen,
        TermStep::LeaveAlternateScreen => TermStep::EnterAlternateScreen,
        TermStep::HideCursor => TermStep::ShowCursor,
        TermStep::ShowCursor => TermStep::HideCursor,
    };
    let expected_exit: Vec<TermStep> = enter_steps()
        .iter()
        .rev()
        .map(|step| inverse(*step))
        .collect();
    assert_eq!(exit_steps(), expected_exit);
}

#[test]
fn issue186_m1_render_snapshot_list_status_and_help() {
    let mut model = TuiModel::new(vec![
        UiSection {
            title: "Installed & ready \u{2014} sources".into(),
            rows: vec![row(
                "oh-my-bash",
                UiRowKind::Source { missing: false },
                "ready",
                "hint-a",
            )],
            global: false,
        },
        UiSection {
            title: "Recipes \u{2014} plugins (not installed)".into(),
            rows: vec![row(
                "z",
                UiRowKind::Recipe {
                    installable: true,
                    installed: false,
                },
                "available",
                "fast jumper",
            )],
            global: false,
        },
    ]);
    model.preview_visible = false;
    let frame = render(&model, 80, 12);
    let plain = frame_plain_text(&frame);
    assert_eq!(plain.len(), 12);
    let content: Vec<&str> = plain.iter().map(|line| line.trim_end()).collect();
    assert_eq!(
        content,
        [
            " niu plugin tui \u{2014} 2 rows, 1 sources installed",
            "\u{25b8} Installed & ready \u{2014} sources (1)",
            "\u{276f} [ready] oh-my-bash \u{2014} hint-a",
            "\u{25b8} Recipes \u{2014} plugins (not installed) (1)",
            "  [available] z \u{2014} fast jumper",
            "",
            "",
            "",
            "",
            "",
            "",
            " j/k move \u{00b7} i install \u{00b7} u update \u{00b7} x remove \u{00b7} Enter primary \u{00b7} p preview \u{00b7} q quit",
        ]
    );
    // Padded lines really are full width (title, status, help).
    assert_eq!(display_width(&plain[0]), 80);
    assert_eq!(display_width(&plain[10]), 80);
    assert_eq!(display_width(&plain[11]), 80);
    // The selected row renders as one reverse-video span run.
    assert!(frame[2].iter().all(|span| span.style == Style::CursorRow));
}

#[test]
fn issue186_m2_render_snapshot_side_pane_with_rounded_border() {
    let mut model = TuiModel::new(fake_sections());
    model.preview = Some(PreviewData {
        title: "oh-my-bash".into(),
        kind: PreviewKind::Static,
        lines: vec!["line one".into(), "line two".into()],
    });
    let frame = render(&model, 100, 14);
    let plain = frame_plain_text(&frame);
    assert_eq!(plain.len(), 14);
    // Body starts at frame line 1; the pane occupies columns 56..100.
    let pane_top: String = plain[1].chars().skip(56).collect();
    assert_eq!(
        pane_top,
        "\u{256d}\u{2500} Preview \u{2014} README \u{00b7} oh-my-bash \u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{256e}"
    );
    let pane_body: String = plain[2].chars().skip(56).collect();
    assert!(pane_body.starts_with("\u{2502} line one"), "{pane_body}");
    assert!(pane_body.ends_with('\u{2502}'));
    let pane_second: String = plain[3].chars().skip(56).collect();
    assert!(
        pane_second.starts_with("\u{2502} line two"),
        "{pane_second}"
    );
    // Body height is 11: the bottom border is the last body line.
    let pane_bottom: String = plain[11].chars().skip(56).collect();
    assert!(pane_bottom.starts_with('\u{2570}'), "{pane_bottom}");
    assert!(pane_bottom.ends_with('\u{256f}'));
    assert_eq!(display_width(&pane_bottom), 44);
    // The list still renders on the left of the same lines.
    assert!(plain[1].starts_with("\u{25b8} Installed & ready"));
}

#[test]
fn issue186_m2_render_snapshot_floating_pane_on_narrow_terminal() {
    let mut model = TuiModel::new(fake_sections());
    model.preview = Some(PreviewData {
        title: "z".into(),
        kind: PreviewKind::Static,
        lines: vec!["recipe: z".into()],
    });
    let frame = render(&model, 70, 16);
    let plain = frame_plain_text(&frame);
    // Pane is 60 wide starting at column 5, 9 tall starting at body
    // line 2 (frame line 3), floating over the list.
    let top = &plain[3];
    assert_eq!(top.chars().nth(5), Some('\u{256d}'));
    assert!(top.contains("Preview \u{2014} README \u{00b7} z"), "{top}");
    let bottom = &plain[11];
    assert_eq!(bottom.chars().nth(5), Some('\u{2570}'));
    // The list shows above and below the float.
    assert!(plain[1].starts_with("\u{25b8} Installed & ready"));
    assert!(!plain[15].is_empty()); // help bar intact
}

#[test]
fn issue186_m2_live_preview_lines_reach_the_pane_with_their_ansi() {
    let mut model = TuiModel::new(fake_sections());
    model.handle_key(ch('j'), 10);
    model.handle_key(ch('j'), 10);
    assert_eq!(selected_id(&model), "agnoster");
    let ps1 = "\u{1b}[32muser@host\u{1b}[0m ~/repo $".to_string();
    model.preview = Some(PreviewData {
        title: "agnoster".into(),
        kind: PreviewKind::LivePs1 {
            source_id: "oh-my-bash".into(),
            name: "agnoster".into(),
        },
        lines: vec![ps1.clone()],
    });
    let frame = render(&model, 100, 14);
    // The raw span keeps the prompt's own escape bytes verbatim...
    let raw: Vec<&Span> = frame
        .iter()
        .flatten()
        .filter(|span| span.style == Style::RawAnsi)
        .collect();
    assert_eq!(raw.len(), 1);
    assert!(raw[0].text.contains(&ps1), "{:?}", raw[0].text);
    // ...while the plain projection reads cleanly and the pane title
    // announces the live mode.
    let plain = frame_plain_text(&frame);
    assert!(plain[1].contains("LIVE PS1"));
    assert!(plain.iter().any(|line| line.contains("user@host")));
    // A still-rendering theme shows the shared placeholder instead.
    model.preview = Some(PreviewData {
        title: "agnoster".into(),
        kind: PreviewKind::LivePs1 {
            source_id: "oh-my-bash".into(),
            name: "agnoster".into(),
        },
        lines: vec![crate::plugins::theme_preview::RENDERING_PLACEHOLDER.to_string()],
    });
    let frame = render(&model, 100, 14);
    let plain = frame_plain_text(&frame);
    assert!(plain
        .iter()
        .any(|line| line.contains(crate::plugins::theme_preview::RENDERING_PLACEHOLDER)));
}

#[test]
fn issue186_m2_readme_and_static_cards() {
    // README reading: preference order + missing-tree behavior.
    let root = std::env::temp_dir().join(format!("niu-tui-186-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("README.md"), "# Title\n\nbody line\n").unwrap();
    let readme = readme_lines(&root).expect("README.md is found");
    assert_eq!(readme, ["# Title", "", "body line"]);
    assert!(readme_lines(&root.join("nope")).is_none());
    std::fs::remove_dir_all(&root).ok();

    // Source card: facts first, README after the rule; the fallback
    // note when the tree has none.
    let record = sources::SourceRecord {
        id: "oh-my-bash".into(),
        adapter: "oh-my-bash".into(),
        url: "https://github.com/ohmybash/oh-my-bash".into(),
        ref_name: "master".into(),
        version: "abc123".into(),
        path: PathBuf::from("/tmp/nowhere"),
        license: "MIT".into(),
        installed_at: "2026-10-01".into(),
        commit_sha: None,
        previous: None,
        spec_enabled: None,
        spec_theme: None,
    };
    let card = source_card_lines(&record, Some(vec!["# Hello".into()]));
    assert_eq!(card[0], "source: oh-my-bash");
    assert!(card.iter().any(|line| line.contains("README")));
    assert_eq!(card.last().map(String::as_str), Some("# Hello"));
    let bare = source_card_lines(&record, None);
    assert!(bare.last().unwrap().contains("no README"));

    // Recipe card: curated origin surfaces for catalog ids.
    let recipe = recipes::Recipe {
        id: "oh-my-bash".into(),
        category: recipes::RecipeCategory::Manager,
        summary: "a manager".into(),
        license: "MIT".into(),
        url: "https://example.invalid/oh-my-bash".into(),
        driver: Some(recipes::RecipeDriver::Git {
            kind: "oh-my-bash".into(),
            entry: None,
            origin: None,
        }),
        manager: None,
        asset_kind: None,
        asset: None,
    };
    let curated = catalog::catalog_entry("oh-my-bash");
    let card = recipe_card_lines(&recipe, curated.as_ref());
    assert!(card.iter().any(|line| line.starts_with("curated origin:")));
    assert!(card.iter().any(|line| line == "category: manager"));

    // Collection card: members listed, overflow summarized.
    let collection = distros::Collection {
        schema: None,
        name: "starter".into(),
        description: "the starter set".into(),
        entry: (0..20)
            .map(|index| distros::CollectionEntry {
                recipe: format!("r{index}"),
            })
            .collect(),
    };
    let card = collection_card_lines(&collection, "built-in");
    assert!(card.iter().any(|line| line.contains("20 recipes")));
    assert!(card.last().unwrap().contains("and 4 more"));
}

#[test]
fn issue186_m2_width_math_is_ansi_aware_and_never_splits_escapes() {
    assert_eq!(display_width("\u{1b}[32mabc\u{1b}[0m"), 3);
    assert_eq!(display_width("a\u{754c}b"), 4);
    assert_eq!(clip_line("abcdef", 4), "abc\u{2026}");
    let clipped = clip_line("\u{1b}[31mabcdef\u{1b}[0m", 4);
    assert!(clipped.starts_with("\u{1b}[31m"), "{clipped:?}");
    assert!(clipped.ends_with("\u{1b}[0m"), "{clipped:?}");
    assert_eq!(display_width(&clipped), 4);
    assert_eq!(pad_line("ab", 5), "ab   ");
    assert_eq!(strip_ansi("\u{1b}[1;36mhi\u{1b}[0m"), "hi");
}
