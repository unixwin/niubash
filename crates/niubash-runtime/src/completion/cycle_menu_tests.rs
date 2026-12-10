use super::*;
use ruline::{CompletionResult, Span};

/// The GnuMenu harness completer: candidates INCLUDE the exact
/// typed word, the shape niubash's real completer produces.
struct PrefixCompleter {
    values: Vec<String>,
}

impl PrefixCompleter {
    fn new(values: &[&str]) -> Self {
        Self {
            values: values.iter().map(|value| value.to_string()).collect(),
        }
    }
}

impl Completer for PrefixCompleter {
    fn complete(&mut self, line: &str, pos: usize) -> CompletionResult {
        let word_start = line[..pos].rfind(' ').map(|index| index + 1).unwrap_or(0);
        let word = &line[word_start..pos];
        let suggestions: Vec<Suggestion> = self
            .values
            .iter()
            .filter(|value| value.starts_with(word))
            .map(|value| Suggestion {
                value: value.clone(),
                display_override: None,
                description: None,
                style: None,
                extra: None,
                span: Span {
                    start: word_start,
                    end: pos,
                },
                append_whitespace: false,
                match_indices: None,
            })
            .collect();
        CompletionResult::fresh(suggestions)
    }
}

fn editor_with(buffer: &str) -> Editor {
    let mut editor = Editor::default();
    editor.edit_buffer(
        |line| line.set_buffer(buffer.to_string()),
        UndoBehavior::CreateUndoPoint,
    );
    editor
}

fn menu_with_session() -> (CycleMenu, SharedCycleSession) {
    let session: SharedCycleSession = Arc::new(Mutex::new(CycleSession::default()));
    (CycleMenu::new(Arc::clone(&session)), session)
}

/// Drive an Activate the way the engine does: `menu_event`, then
/// the event-path partial-completion hook.
fn activate(menu: &mut CycleMenu, editor: &mut Editor, completer: &mut dyn Completer) {
    menu.menu_event(MenuEvent::Activate(false));
    let _ = menu.can_partially_complete(false, editor, completer);
}

/// Drive a navigation event the way the engine does: the partial
/// hook first (a no-op for navigation), then `menu_event`, then
/// the paint-time drain.
fn navigate(
    menu: &mut CycleMenu,
    editor: &mut Editor,
    completer: &mut dyn Completer,
    event: MenuEvent,
) {
    let _ = menu.can_partially_complete(false, editor, completer);
    menu.menu_event(event);
    menu.drain_events(editor, completer);
}

/// niubash#832 (T1 carry-over, the #833 discipline): a poisoned
/// session cell must not freeze the cycle menu — every lock site
/// recovers the guard instead of silently skipping its work.
/// Here the cell is poisoned before the session ends: the
/// `end_session` clear and the `apply_edit` read must still land.
#[test]
fn issue832_poisoned_session_cell_still_recovers() {
    let (mut menu, session) = menu_with_session();
    {
        let mut state = session.lock().unwrap();
        state.open = true;
    }
    // Poison the cell: a panicking writer while holding the lock.
    let poisoner = session.clone();
    let _ = std::thread::spawn(move || {
        let _guard = poisoner.lock().unwrap();
        panic!("issue832 test poison");
    })
    .join();
    assert!(session.is_poisoned());

    menu.end_session();
    assert!(
        !session.lock().unwrap_or_else(|e| e.into_inner()).open,
        "end_session must still clear a poisoned cell"
    );

    // The Edit-echo read recovers too (it drives apply_edit's
    // session sync; a frozen read would end live sessions early).
    {
        let mut state = session.lock().unwrap_or_else(|e| e.into_inner());
        state.open = true;
        state.nav_seq = 1;
    }
    menu.apply_edit();
    assert_eq!(menu.echoes_seen, 1, "the echo sync must survive poison");
}

#[test]
fn issue631_first_tab_splices_first_candidate_and_publishes_snapshot() {
    let mut completer = PrefixCompleter::new(&["checkout", "cherry", "cherry-pick"]);
    let (mut menu, session) = menu_with_session();
    let mut editor = editor_with("git ch");

    activate(&mut menu, &mut editor, &mut completer);

    assert_eq!(editor.get_buffer(), "git checkout");
    assert!(menu.is_active());
    let session = session.lock().unwrap();
    assert!(session.open);
    assert!(session.spliced);
    assert_eq!(
        session.snapshot,
        Some(CycleSnapshot {
            buffer: "git ch".to_string(),
            cursor: 6,
        })
    );
}

#[test]
fn issue631_cycle_wraps_a_full_loop_back_to_the_start() {
    let mut completer = PrefixCompleter::new(&["checkout", "cherry", "cherry-pick"]);
    let (mut menu, _session) = menu_with_session();
    let mut editor = editor_with("git ch");

    activate(&mut menu, &mut editor, &mut completer);
    assert_eq!(editor.get_buffer(), "git checkout");
    navigate(
        &mut menu,
        &mut editor,
        &mut completer,
        MenuEvent::NextElement,
    );
    assert_eq!(editor.get_buffer(), "git cherry");
    navigate(
        &mut menu,
        &mut editor,
        &mut completer,
        MenuEvent::NextElement,
    );
    assert_eq!(editor.get_buffer(), "git cherry-pick");
    // The full loop: the third TAB lands back on the first candidate.
    navigate(
        &mut menu,
        &mut editor,
        &mut completer,
        MenuEvent::NextElement,
    );
    assert_eq!(editor.get_buffer(), "git checkout");
    // And Shift-TAB wraps backwards to the last candidate.
    navigate(
        &mut menu,
        &mut editor,
        &mut completer,
        MenuEvent::PreviousElement,
    );
    assert_eq!(editor.get_buffer(), "git cherry-pick");
}

#[test]
fn issue631_rollback_edits_restore_the_snapshot_line_and_cursor() {
    // The constructor is pinned structurally (the engine applies
    // the batch through `ReedlineEvent::Edit`; the end-to-end
    // restore is PTY-proven — see the cluster REPORT). The shape
    // is the contract: clear the line, insert the snapshot text,
    // put the cursor back at the snapshot offset.
    let snapshot = CycleSnapshot {
        buffer: "git ch".to_string(),
        cursor: 6,
    };
    assert_eq!(
        rollback_edits(&snapshot),
        vec![
            EditCommand::Clear,
            EditCommand::InsertString("git ch".to_string()),
            EditCommand::MoveToPosition {
                position: 6,
                select: false,
            },
        ]
    );
}

#[test]
fn issue631_edit_key_ends_the_session_as_accepted_in_place() {
    let mut completer = PrefixCompleter::new(&["checkout", "cherry"]);
    let (mut menu, session) = menu_with_session();
    let mut editor = editor_with("git ch");
    activate(&mut menu, &mut editor, &mut completer);
    assert_eq!(editor.get_buffer(), "git checkout");

    // A typed character lands on the spliced candidate; the menu's
    // Edit event ends the session without touching the buffer, and
    // the shared cell is cleared — a later Esc has nothing to roll
    // back.
    editor.edit_buffer(
        |buffer| buffer.insert_str("!"),
        UndoBehavior::CreateUndoPoint,
    );
    menu.menu_event(MenuEvent::Edit(false));
    menu.drain_events(&mut editor, &mut completer);

    assert_eq!(editor.get_buffer(), "git checkout!");
    assert!(!menu.is_active());
    let session = session.lock().unwrap();
    assert!(!session.open);
    assert!(session.snapshot.is_none());
}

#[test]
fn issue631_empty_candidate_set_closes_the_menu_at_once() {
    let mut completer = PrefixCompleter::new(&["checkout"]);
    let (mut menu, session) = menu_with_session();
    let mut editor = editor_with("git zz");
    activate(&mut menu, &mut editor, &mut completer);
    assert!(!menu.is_active());
    assert_eq!(editor.get_buffer(), "git zz");
    assert!(!session.lock().unwrap().open);
}

#[test]
fn issue631_lone_candidate_completes_outright_and_ends_the_session() {
    let mut completer = PrefixCompleter::new(&["checkout", "status"]);
    let (mut menu, session) = menu_with_session();
    let mut editor = editor_with("git che");
    activate(&mut menu, &mut editor, &mut completer);
    assert_eq!(editor.get_buffer(), "git checkout");
    assert!(!menu.is_active());
    assert!(!session.lock().unwrap().open);
}

/// A completer whose first answer is `Pending` and whose second
/// is the real set — the shape of a host completer whose answer
/// lands a frame after the TAB.
struct PendingOnceCompleter {
    inner: PrefixCompleter,
    asked: usize,
}

impl Completer for PendingOnceCompleter {
    fn complete(&mut self, line: &str, pos: usize) -> CompletionResult {
        self.asked += 1;
        if self.asked == 1 {
            return CompletionResult::Pending;
        }
        self.inner.complete(line, pos)
    }
}

#[test]
fn issue631_wrapper_navigation_echo_keeps_the_session_and_syncs_the_highlight() {
    let mut completer = PrefixCompleter::new(&["checkout", "cherry", "cherry-pick"]);
    let (mut menu, session) = menu_with_session();
    let mut editor = editor_with("git ch");
    activate(&mut menu, &mut editor, &mut completer);
    assert_eq!(editor.get_buffer(), "git checkout");

    // The wrapper's navigation lands: it splices candidate 2 into
    // the editor itself and records the move in the cell; the
    // engine then reports that edit to the menu as an Edit event.
    // The menu must read it as the session continuing (an echo),
    // sync its highlight, and stay open.
    {
        let mut state = session.lock().unwrap();
        state.index = 1;
        state.region = (4, 10);
        state.nav_seq = 1;
    }
    editor.edit_buffer(
        |buffer| {
            buffer.replace_range(4..12, "cherry");
            buffer.set_insertion_point(10);
        },
        UndoBehavior::CreateUndoPoint,
    );
    menu.menu_event(MenuEvent::Edit(false));
    menu.drain_events(&mut editor, &mut completer);
    assert!(menu.is_active());
    assert!(session.lock().unwrap().open);

    // The highlight really synced: a menu-local PreviousElement
    // steps from candidate 2 back to candidate 1.
    navigate(
        &mut menu,
        &mut editor,
        &mut completer,
        MenuEvent::PreviousElement,
    );
    assert_eq!(editor.get_buffer(), "git checkout");

    // A further Edit with no outstanding echo is a genuine user
    // edit: the session ends as accepted-in-place.
    menu.menu_event(MenuEvent::Edit(false));
    menu.drain_events(&mut editor, &mut completer);
    assert!(!menu.is_active());
    assert!(!session.lock().unwrap().open);
}

#[test]
fn issue631_pending_first_answer_begins_the_session_when_it_lands() {
    let mut completer = PendingOnceCompleter {
        inner: PrefixCompleter::new(&["checkout", "cherry"]),
        asked: 0,
    };
    let (mut menu, session) = menu_with_session();
    let mut editor = editor_with("git ch");

    // TAB: the answer is Pending — the menu is active but no
    // session has begun and nothing was spliced.
    activate(&mut menu, &mut editor, &mut completer);
    assert!(menu.is_active());
    assert!(menu.results_are_provisional());
    assert_eq!(editor.get_buffer(), "git ch");
    assert!(!session.lock().unwrap().open);

    // The deferred settle replays through update_values: the
    // session begins there, over the landed set.
    menu.update_values(&mut editor, &mut completer);
    assert_eq!(editor.get_buffer(), "git checkout");
    assert!(session.lock().unwrap().open);
}

#[test]
fn issue631_deactivate_clears_the_shared_session() {
    let mut completer = PrefixCompleter::new(&["checkout", "cherry"]);
    let (mut menu, session) = menu_with_session();
    let mut editor = editor_with("git ch");
    activate(&mut menu, &mut editor, &mut completer);
    assert!(session.lock().unwrap().open);
    menu.menu_event(MenuEvent::Deactivate);
    assert!(!menu.is_active());
    let session = session.lock().unwrap();
    assert!(!session.open);
    assert!(session.snapshot.is_none());
}

// ─── niubash#742: select (zsh menu-select) form ───────────────────

#[test]
fn issue778_select_first_tab_splices_and_paints_first_candidate_selected() {
    let mut completer = PrefixCompleter::new(&["checkout", "cherry", "cherry-pick"]);
    let (mut menu, session) = menu_with_session();
    menu = menu.with_select_mode(true);
    let mut editor = editor_with("git ch");

    activate(&mut menu, &mut editor, &mut completer);

    // The owner contract (#742, restated by #778): TAB #1 puts the
    // FIRST candidate into the line and paints the grid with it
    // highlighted. No unselected frame, no "wait for a navigate".
    assert!(menu.is_active());
    assert_eq!(editor.get_buffer(), "git checkout");
    {
        let session = session.lock().unwrap();
        assert!(session.open);
        assert!(session.spliced);
        assert!(session.select_mode);
        assert_eq!(session.index, 0);
        assert_eq!(
            session.snapshot,
            Some(CycleSnapshot {
                buffer: "git ch".to_string(),
                cursor: 6,
            })
        );
    }

    // The grid's first cell wears the selection style in the very
    // first paint after TAB.
    let selected = nu_ansi_term::Style::new()
        .fg(nu_ansi_term::Color::Green)
        .bold()
        .reverse();
    let menu_string = menu.menu_string(20, true);
    let styled = format!("{}checkout{}", selected.prefix(), selected.suffix());
    assert!(
        menu_string.contains(&styled),
        "first grid cell is selected on TAB #1:\n{menu_string:?}"
    );
}

#[test]
fn issue778_select_navigation_steps_from_the_first_tab_highlight() {
    let mut completer = PrefixCompleter::new(&["checkout", "cherry", "cherry-pick"]);
    let (mut menu, _session) = menu_with_session();
    menu = menu.with_select_mode(true);
    let mut editor = editor_with("git ch");
    activate(&mut menu, &mut editor, &mut completer);
    assert_eq!(editor.get_buffer(), "git checkout");

    // From index 0 a forward navigate steps to candidate 1 (it does
    // not "pick the first candidate" a second time).
    navigate(
        &mut menu,
        &mut editor,
        &mut completer,
        MenuEvent::NextElement,
    );
    assert_eq!(editor.get_buffer(), "git cherry");
    navigate(
        &mut menu,
        &mut editor,
        &mut completer,
        MenuEvent::NextElement,
    );
    assert_eq!(editor.get_buffer(), "git cherry-pick");
    // Next wraps to the first candidate.
    navigate(
        &mut menu,
        &mut editor,
        &mut completer,
        MenuEvent::NextElement,
    );
    assert_eq!(editor.get_buffer(), "git checkout");
}

#[test]
fn issue778_select_backward_navigate_wraps_to_the_last_candidate() {
    let mut completer = PrefixCompleter::new(&["checkout", "cherry", "cherry-pick"]);
    let (mut menu, _session) = menu_with_session();
    menu = menu.with_select_mode(true);
    let mut editor = editor_with("git ch");
    activate(&mut menu, &mut editor, &mut completer);
    assert_eq!(editor.get_buffer(), "git checkout");

    // Shift-TAB / Up from candidate 0 wraps backwards to the last.
    navigate(
        &mut menu,
        &mut editor,
        &mut completer,
        MenuEvent::PreviousElement,
    );
    assert_eq!(editor.get_buffer(), "git cherry-pick");
    // And forward from the last wraps back to the first.
    navigate(
        &mut menu,
        &mut editor,
        &mut completer,
        MenuEvent::NextElement,
    );
    assert_eq!(editor.get_buffer(), "git checkout");
}

/// The #778 arrow walk against a 3x2 grid whose last column is one
/// short (`c0..c4` at 10 terminal columns: `c0 c2 c4 / c1 c3`).
///
/// The expected index sequence is what zsh 5.9.2 produces under a
/// PTY for the same list and keys; the implementation follows
/// `Src/Zle/complist.c` `domenuselect` (mline/mcol/wishcol,
/// `adjust_mcol`, `src/Zle/complist.c:2940-3210`) and
/// `Doc/Zsh/mod_complist.yo:337-343,397` ("All movement functions
/// wrap around at the edges"). No zsh code is copied.
#[test]
fn issue778_arrow_grid_walk_matches_zsh_menuselect() {
    let mut completer = PrefixCompleter::new(&["c0", "c1", "c2", "c3", "c4"]);
    let (mut menu, session) = menu_with_session();
    menu = menu.with_select_mode(true);
    menu.terminal_columns = 10;
    let mut editor = editor_with("c");
    activate(&mut menu, &mut editor, &mut completer);
    assert_eq!(editor.get_buffer(), "c0");
    {
        let state = session.lock().unwrap();
        assert_eq!((state.grid.columns(), state.grid.rows), (3, 2));
        assert_eq!(state.grid.starts, vec![0, 4, 8]);
        assert_eq!(state.grid.mcols, 10);
        assert_eq!(state.grid.cell(5, 1, 8), None, "short last column cell");
    }

    let walk = [
        (MenuEvent::MoveDown, "c1"),
        (MenuEvent::MoveDown, "c2"),
        (MenuEvent::MoveDown, "c3"),
        (MenuEvent::MoveRight, "c1"),
        (MenuEvent::MoveRight, "c3"),
        (MenuEvent::MoveRight, "c1"),
        (MenuEvent::MoveLeft, "c4"),
        (MenuEvent::MoveUp, "c3"),
        (MenuEvent::MoveUp, "c2"),
        (MenuEvent::MoveUp, "c1"),
        (MenuEvent::MoveLeft, "c4"),
        (MenuEvent::MoveRight, "c1"),
        (MenuEvent::MoveUp, "c0"),
        (MenuEvent::MoveDown, "c1"),
    ];
    for (event, expected) in walk {
        navigate(&mut menu, &mut editor, &mut completer, event);
        assert_eq!(editor.get_buffer(), expected, "zsh menuselect grid walk");
    }
}

/// The merged matrix's 6-candidate, 40-column grid:
/// `cmp-aa/ cmp-cc/ cmp-ee/ / cmp-bb/ cmp-dd/ cmp-ff/`.
/// Up at the top row must follow zsh's `goto left` edge transition
/// (`Src/Zle/complist.c` L3014-3025) through the `wrap == 2`
/// adjustment (L3181-3196) and land on the bottom-right cell —
/// `cmp-ff/`, not the same column's `cmp-bb/`.
#[test]
fn issue778_up_at_top_wraps_to_bottom_right() {
    let mut completer = PrefixCompleter::new(&[
        "cmp-aa/", "cmp-bb/", "cmp-cc/", "cmp-dd/", "cmp-ee/", "cmp-ff/",
    ]);
    let (mut menu, session) = menu_with_session();
    menu = menu.with_select_mode(true);
    menu.terminal_columns = 40;
    let mut editor = editor_with("cd cmp-");
    activate(&mut menu, &mut editor, &mut completer);
    assert_eq!(editor.get_buffer(), "cd cmp-aa/");
    {
        let state = session.lock().unwrap();
        assert_eq!(state.grid.rows, 2);
        assert_eq!(state.index, 0);
    }

    navigate(&mut menu, &mut editor, &mut completer, MenuEvent::MoveUp);
    assert_eq!(editor.get_buffer(), "cd cmp-ff/");
    let state = session.lock().unwrap();
    assert_eq!(state.index, 5);
}

#[test]
fn issue778_select_left_right_are_a_no_op_in_a_single_column() {
    // A terminal too narrow for two cells after the #741 cap fits
    // one column (two rows): there is no neighbor column to move
    // to, so Left/Right are a no-op.
    let mut completer = PrefixCompleter::new(&["checkout", "cherry"]);
    let (mut menu, session) = menu_with_session();
    menu = menu.with_select_mode(true);
    menu.terminal_columns = 1;
    let mut editor = editor_with("git ch");
    activate(&mut menu, &mut editor, &mut completer);
    assert_eq!(editor.get_buffer(), "git checkout");
    {
        let state = session.lock().unwrap();
        assert_eq!((state.grid.columns(), state.grid.rows), (1, 2));
    }
    navigate(&mut menu, &mut editor, &mut completer, MenuEvent::MoveRight);
    assert_eq!(editor.get_buffer(), "git checkout");
    navigate(&mut menu, &mut editor, &mut completer, MenuEvent::MoveLeft);
    assert_eq!(editor.get_buffer(), "git checkout");
}

#[test]
fn issue742_select_lone_candidate_completes_outright() {
    let mut completer = PrefixCompleter::new(&["checkout", "status"]);
    let (mut menu, session) = menu_with_session();
    menu = menu.with_select_mode(true);
    let mut editor = editor_with("git che");
    activate(&mut menu, &mut editor, &mut completer);
    assert_eq!(editor.get_buffer(), "git checkout");
    assert!(!menu.is_active());
    assert!(!session.lock().unwrap().open);
}

#[test]
fn issue927_tab_on_empty_word_completes() {
    // niubash#927 (supersedes #742's bare-TAB indent): TAB on an
    // empty word queries the completer exactly like a non-empty
    // word — the first candidate is spliced and the session opens.
    let mut completer = PrefixCompleter::new(&["checkout", "cherry"]);
    let (mut menu, session) = menu_with_session();
    let mut editor = editor_with("");
    activate(&mut menu, &mut editor, &mut completer);
    assert_eq!(editor.get_buffer(), "checkout");
    assert!(menu.is_active());
    assert!(session.lock().unwrap().open);
    assert_eq!(menu.get_values().len(), 2);

    // A whitespace-only prefix completes the same way (the empty
    // word after the spaces is the completed word).
    let mut completer = PrefixCompleter::new(&["checkout", "cherry"]);
    let (mut menu, session) = menu_with_session();
    let mut editor = editor_with("  ");
    activate(&mut menu, &mut editor, &mut completer);
    assert_eq!(editor.get_buffer(), "  checkout");
    assert!(menu.is_active());
    assert!(session.lock().unwrap().open);
    assert_eq!(menu.get_values().len(), 2);
}

#[test]
fn issue742_tab_on_a_line_with_content_still_completes() {
    // `git ch` opens the candidate session (niubash#927: the
    // blank-prefix case completes the same way now).
    let mut completer = PrefixCompleter::new(&["checkout", "cherry"]);
    let (mut menu, _session) = menu_with_session();
    let mut editor = editor_with("git ch");
    activate(&mut menu, &mut editor, &mut completer);
    assert_eq!(editor.get_buffer(), "git checkout");
    assert!(menu.is_active());
}

// ─── presentation style inside the interaction menu ─────────────
fn styled_menu(style: CompletionStyle) -> (CycleMenu, Editor) {
    let mut completer = PrefixCompleter::new(&["start", "stop", "status"]);
    let (mut menu, _session) = menu_with_session();
    menu = menu.with_style(style);
    let mut editor = editor_with("m ");
    activate(&mut menu, &mut editor, &mut completer);
    for suggestion in menu.values.iter_mut() {
        suggestion.description = Some(format!("desc-{}", suggestion.value));
    }
    (menu, editor)
}

#[test]
fn style_column_with_descriptions_renders_one_vertical_column() {
    let (menu, _editor) = styled_menu(CompletionStyle::Column);
    let rendered = menu.menu_string(20, false);
    let lines: Vec<&str> = rendered.split("\r\n").collect();
    assert_eq!(lines.len(), 3, "one row per candidate:\n{rendered}");
    for (line, name) in lines.iter().zip(["start", "stop", "status"]) {
        assert!(line.contains(name), "missing {name} in {line:?}");
        assert!(
            line.contains(&format!("desc-{name}")),
            "missing description in {line:?}"
        );
    }
}

#[test]
fn style_list_with_descriptions_renders_one_vertical_column() {
    let (menu, _editor) = styled_menu(CompletionStyle::List);
    let rendered = menu.menu_string(20, false);
    let lines: Vec<&str> = rendered.split("\r\n").collect();
    assert_eq!(lines.len(), 3, "list is one row per candidate:\n{rendered}");
    assert!(rendered.contains("desc-start") && rendered.contains("desc-status"));
}

#[test]
fn style_ide_with_descriptions_keeps_a_popup_and_shows_them() {
    let (menu, _editor) = styled_menu(CompletionStyle::Ide);
    let rendered = menu.menu_string(20, false);
    assert!(
        !rendered.contains('\r'),
        "ide stays a packed popup:\n{rendered}"
    );
    for description in ["desc-start", "desc-stop", "desc-status"] {
        assert!(
            rendered.contains(description),
            "missing {description}:\n{rendered}"
        );
    }
}

// ─── niubash#743: LS_COLORS-style candidate coloring ──────────────

#[test]
fn issue743_unselected_cells_paint_the_candidate_style() {
    let mut completer = PrefixCompleter::new(&["checkout", "cherry"]);
    let (mut menu, _session) = menu_with_session();
    let mut editor = editor_with("git ch");
    activate(&mut menu, &mut editor, &mut completer);

    // Paint candidate 1 as a directory (bold blue).
    let dir_style = nu_ansi_term::Style::new()
        .fg(nu_ansi_term::Color::Blue)
        .bold();
    menu.values[1].style = Some(dir_style);

    let menu_string = menu.menu_string(20, true);
    let styled = format!("{}cherry{}", dir_style.prefix(), dir_style.suffix());
    assert!(
        menu_string.contains(&styled),
        "unselected cell keeps its file color:\n{menu_string:?}"
    );
    // The selected cell (index 0) wears the composed selection
    // style, not the plain text.
    assert!(menu_string.contains("checkout"));
}

#[test]
fn issue743_selected_cell_composes_file_color_with_selection() {
    let mut completer = PrefixCompleter::new(&["checkout", "cherry"]);
    let (mut menu, _session) = menu_with_session();
    let mut editor = editor_with("git ch");
    activate(&mut menu, &mut editor, &mut completer);

    let dir_style = nu_ansi_term::Style::new().fg(nu_ansi_term::Color::Blue);
    menu.values[0].style = Some(dir_style);
    let menu_string = menu.menu_string(20, true);

    // The selected styled cell: file color kept, bold + reverse added.
    let selected = dir_style.bold().reverse();
    let styled = format!("{}checkout{}", selected.prefix(), selected.suffix());
    assert!(
        menu_string.contains(&styled),
        "selected cell = file color + selection marker:\n{menu_string:?}"
    );
}

// ─── niubash#741: the rendered grid must not collapse ─────────

#[test]
fn issue741_menu_string_keeps_grid_with_wide_outlier() {
    // 30 candidates of width 24 plus one of width 100, at the
    // menu's default 80-column terminal: uncapped, any second
    // column next to the outlier's busts the budget and the grid
    // renders one-per-line (the #741 collapse). The layout must
    // truncate the outlier and keep at least two columns.
    let mut names: Vec<String> = (0..30)
        .map(|i| {
            let mut s = format!("c{i:02}");
            while s.len() < 24 {
                s.push('x');
            }
            s
        })
        .collect();
    names.push(format!("c{}", "z".repeat(99)));
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut completer = PrefixCompleter::new(&refs);
    let (mut menu, _session) = menu_with_session();
    menu = menu.with_select_mode(true);
    let mut editor = editor_with("c");
    activate(&mut menu, &mut editor, &mut completer);

    let rendered = menu.menu_string(100, false);
    assert!(
        rendered.contains('…'),
        "the wide outlier is visibly truncated:\n{rendered}"
    );
    let heads: Vec<String> = (0..30).map(|i| format!("c{i:02}")).collect();
    let multi = rendered
        .split("\r\n")
        .filter(|line| heads.iter().filter(|h| line.contains(h.as_str())).count() >= 2)
        .count();
    assert!(
        multi >= 1,
        "at least one grid row carries 2+ candidates (multi-column):\n{rendered}"
    );
}

#[test]
fn issue743_no_ansi_mode_strips_styles() {
    let mut completer = PrefixCompleter::new(&["checkout", "cherry"]);
    let (mut menu, _session) = menu_with_session();
    let mut editor = editor_with("git ch");
    activate(&mut menu, &mut editor, &mut completer);
    menu.values[1].style = Some(nu_ansi_term::Style::new().fg(nu_ansi_term::Color::Blue));
    let menu_string = menu.menu_string(20, false);
    assert!(!menu_string.contains('\u{1b}'));
}

// ─── niubash#829: the highlight page-follows ────────────────────

#[test]
fn issue829_scrolled_top_clamps_like_zsh_mlbeg() {
    // zsh complist.c:2497-2502 (pull `mlbeg` back above the
    // selection) and :2519-2523 (push it forward, clamped to
    // `mlines - space`), step 1. Sticky: a selection inside the
    // current window never moves it.
    let visible = 3;
    assert_eq!(scrolled_top(0, 10, visible, 0), 0, "in-page: sticky");
    assert_eq!(scrolled_top(4, 10, visible, 5), 4, "in-page: sticky");
    assert_eq!(scrolled_top(4, 10, visible, 9), 7, "past the end: push");
    assert_eq!(scrolled_top(4, 10, visible, 2), 2, "above the top: pull");
    assert_eq!(scrolled_top(9, 10, visible, 0), 0, "clamped at 0");
    assert_eq!(scrolled_top(0, 2, visible, 1), 0, "whole list fits");
}

#[test]
fn issue829_highlight_scrolls_into_view_and_back() {
    // 24 candidates ("cNN", three cells) at a 24-cell terminal: the
    // packed layout is 5 columns x 5 rows. A 2-line window shows
    // rows {0,1}; highlighting row 2 must scroll it in, and walking
    // back up must return the window to the top.
    let names: Vec<String> = (0..24).map(|i| format!("c{i:02}")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut completer = PrefixCompleter::new(&refs);
    let (mut menu, _session) = menu_with_session();
    menu = menu.with_select_mode(true);
    menu.terminal_columns = 24;
    let mut editor = editor_with("c");
    activate(&mut menu, &mut editor, &mut completer);

    // TAB #1 paints candidate 0 at the top of the window.
    let frame = menu.menu_string(2, false);
    let lines: Vec<&str> = frame.split("\r\n").collect();
    assert_eq!(lines.len(), 2, "window is two rows:\n{frame}");
    assert!(lines[0].contains("c00"), "row 0 painted:\n{frame}");
    assert!(lines[1].contains("c01"), "row 1 painted:\n{frame}");
    assert!(!frame.contains("c02"), "row 2 is off-window:\n{frame}");

    // Walk DOWN to candidate 2 (layout row 2): the window must
    // scroll so the highlight stays on screen.
    for _ in 0..2 {
        navigate(
            &mut menu,
            &mut editor,
            &mut completer,
            MenuEvent::NextElement,
        );
    }
    assert_eq!(editor.get_buffer(), "c02");
    let frame = menu.menu_string(2, false);
    let lines: Vec<&str> = frame.split("\r\n").collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].contains("c01"), "scrolled one row down:\n{frame}");
    assert!(
        lines[1].contains("c02"),
        "the highlight's row is painted:\n{frame}"
    );
    assert!(!frame.contains("c00"), "row 0 scrolled out:\n{frame}");

    // Walk back up: the window returns to the top of the list.
    for _ in 0..2 {
        navigate(
            &mut menu,
            &mut editor,
            &mut completer,
            MenuEvent::PreviousElement,
        );
    }
    let frame = menu.menu_string(2, false);
    assert!(
        frame.split("\r\n").next().unwrap().contains("c00"),
        "window back at the top:\n{frame}"
    );
}

#[test]
fn issue829_deep_selection_stays_visible_past_the_first_page() {
    // The PTY-measured #829 shape: a set deeper than the screen
    // froze its first page (the pre-fix clipped render dropped
    // every entry past `columns * available_lines`). Selecting
    // deep into the list must paint the highlighted entry's row.
    let names: Vec<String> = (0..60).map(|i| format!("d{i:02}")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut completer = PrefixCompleter::new(&refs);
    let (mut menu, session) = menu_with_session();
    menu = menu.with_select_mode(true);
    menu.terminal_columns = 24;
    let mut editor = editor_with("d");
    activate(&mut menu, &mut editor, &mut completer);
    {
        let state = session.lock().unwrap();
        // 60 three-cell candidates at 24 cells: 5 columns x 12 rows.
        assert_eq!((state.grid.columns(), state.grid.rows), (5, 12));
    }

    // Linear TAB walk to candidate 40 (layout row 0 of column 5 —
    // every column's row 0 is the FIRST painted row, so index 40
    // sits in the top painted row of the scrolled-to column...
    // deliberately far past the 3-line window's initial page).
    for _ in 0..40 {
        navigate(
            &mut menu,
            &mut editor,
            &mut completer,
            MenuEvent::NextElement,
        );
    }
    assert_eq!(editor.get_buffer(), "d40");
    let frame = menu.menu_string(3, false);
    assert!(
        frame.contains("d40"),
        "the deep selection is painted after scrolling:\n{frame}"
    );
    // And the window really moved: the list's first row is gone.
    assert!(
        !frame.split("\r\n").any(|line| line.contains("d00")),
        "the top row scrolled away:\n{frame}"
    );

    // A row-based walk down a column scrolls too: from candidate
    // 40 (row 0), Down lands on 41 (row 1) — still in-window; six
    // more Downs sit at row 7, past a 3-line window.
    for _ in 0..7 {
        navigate(&mut menu, &mut editor, &mut completer, MenuEvent::MoveDown);
    }
    let highlighted = session.lock().unwrap().index;
    let frame = menu.menu_string(3, false);
    assert!(
        frame.contains(names[highlighted].as_str()),
        "row-walked highlight {} stays painted:\n{frame}",
        names[highlighted]
    );
}
