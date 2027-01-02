use super::*;
use ruline::{CompletionResult, Span, UndoBehavior};
use unicode_width::UnicodeWidthStr;

/// A prefix completer that INCLUDES the exact typed word among its
/// candidates — the shape niubash's real completer produces (reedline's
/// `DefaultCompleter` drops the exact match, which no niubash completer
/// does, and that would fake a lone candidate out of an ambiguous set).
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

/// Drive an engine Activate through the paint-time dispatch. The real
/// `update_working_details` records `painter.screen_width()` first
/// (defaulting to 80 here — reedline's `Painter` constructor is
/// crate-private) and then forwards to the same [`GnuMenu::drain_events`].
fn activate(menu: &mut GnuMenu, editor: &mut Editor, completer: &mut dyn Completer) {
    menu.menu_event(MenuEvent::Activate(false));
    menu.drain_events(editor, completer);
}

/// Drive an engine Edit (a TAB that fell through the already-active Menu
/// arm, or a keystroke) the same way.
fn edit_event(menu: &mut GnuMenu, editor: &mut Editor, completer: &mut dyn Completer) {
    menu.menu_event(MenuEvent::Edit(false));
    menu.drain_events(editor, completer);
}

#[test]
fn tab1_splices_common_prefix_and_stays_quiet() {
    let mut completer = PrefixCompleter::new(&["checkout", "checkouts"]);
    let mut menu = GnuMenu::default();
    let mut editor = editor_with("che");

    activate(&mut menu, &mut editor, &mut completer);

    assert_eq!(
        editor.get_buffer(),
        "checkout",
        "TAB #1 completes the shared prefix"
    );
    assert!(!menu.is_active(), "no list after TAB #1");
    assert_eq!(menu.phase, GnuPhase::Attempted);
    assert_eq!(menu.menu_string(10, false), "", "nothing printed yet");
}

/// Drive the engine's `ReedlineEvent::PossibleCompletions` shape: it
/// activates the menu and refreshes the values directly, then the paint
/// cycle drains the queued `Activate`.
fn list_only(menu: &mut GnuMenu, editor: &mut Editor, completer: &mut dyn Completer) {
    menu.menu_event(MenuEvent::Activate(false));
    menu.update_values(editor, completer);
    menu.drain_events(editor, completer);
}

/// GNU `rl_possible_completions` (M-? / M-=) prints the candidates and
/// leaves `rl_line_buffer`/`rl_point` untouched — unlike TAB, it never
/// splices the common prefix.
#[test]
fn possible_completions_lists_without_splicing_the_prefix() {
    let mut completer = PrefixCompleter::new(&["alpha.txt", "alpine.txt"]);
    let mut menu = GnuMenu::default();
    let mut editor = editor_with("cat al");

    list_only(&mut menu, &mut editor, &mut completer);

    assert_eq!(editor.get_buffer(), "cat al", "M-? never edits the line");
    assert_eq!(
        editor.line_buffer().insertion_point(),
        6,
        "M-? never moves point"
    );
    assert!(menu.is_active(), "the candidate list is on screen");
    assert_eq!(menu.phase, GnuPhase::Listed);
    let list = menu.menu_string(10, false);
    assert!(list.contains("alpha.txt"), "{list}");
    assert!(list.contains("alpine.txt"), "{list}");
}

/// A single candidate is still printed: possible-completions lists, it
/// does not accept the way TAB #1 does.
#[test]
fn possible_completions_lists_a_lone_candidate_without_accepting() {
    let mut completer = PrefixCompleter::new(&["alpha.txt"]);
    let mut menu = GnuMenu::default();
    let mut editor = editor_with("cat alph");

    list_only(&mut menu, &mut editor, &mut completer);

    assert_eq!(editor.get_buffer(), "cat alph");
    assert!(menu.is_active());
    assert!(menu.menu_string(10, false).contains("alpha.txt"));
}

/// After TAB #1 spliced `alp`, M-? lists the set anchored on that
/// buffer without touching it again.
#[test]
fn possible_completions_after_a_prefix_attempt_keeps_the_buffer() {
    let mut completer = PrefixCompleter::new(&["alpha.txt", "alpine.txt"]);
    let mut menu = GnuMenu::default();
    let mut editor = editor_with("cat al");

    activate(&mut menu, &mut editor, &mut completer);
    assert_eq!(editor.get_buffer(), "cat alp");

    list_only(&mut menu, &mut editor, &mut completer);
    assert_eq!(editor.get_buffer(), "cat alp", "M-? re-splices nothing");
    assert_eq!(editor.line_buffer().insertion_point(), 7);
    assert!(menu.is_active());
}

#[test]
fn tab1_with_no_prefix_extension_still_anchors_the_attempt() {
    // `gi` against [git, gift]: the common prefix IS the typed word —
    // GNU rings the bell and waits for the second TAB. So does niu,
    // minus the bell.
    let mut completer = PrefixCompleter::new(&["git", "gift"]);
    let mut menu = GnuMenu::default();
    let mut editor = editor_with("gi");

    activate(&mut menu, &mut editor, &mut completer);

    assert_eq!(editor.get_buffer(), "gi");
    assert!(!menu.is_active());
    assert_eq!(menu.phase, GnuPhase::Attempted);
}

#[test]
fn lone_candidate_completes_without_listing() {
    let mut completer = PrefixCompleter::new(&["checkout"]);
    let mut menu = GnuMenu::default();
    let mut editor = editor_with("che");

    activate(&mut menu, &mut editor, &mut completer);

    assert_eq!(
        editor.get_buffer(),
        "checkout",
        "lone candidate completes outright"
    );
    assert!(!menu.is_active(), "a lone candidate never lists");
}

#[test]
fn ambiguous_second_tab_lists_and_stays_put() {
    let mut completer = PrefixCompleter::new(&["checkout", "checkouts"]);
    let mut menu = GnuMenu::default();
    let mut editor = editor_with("check");

    // TAB #1: the shared prefix "checkout" splices in.
    activate(&mut menu, &mut editor, &mut completer);
    assert_eq!(editor.get_buffer(), "checkout");
    assert!(!menu.is_active());

    // TAB #2 on the unchanged line: the list prints, menu turns active.
    activate(&mut menu, &mut editor, &mut completer);
    assert!(menu.is_active(), "TAB #2 on an unchanged line lists");
    assert_eq!(menu.phase, GnuPhase::Listed);
    let listed = menu.menu_string(20, false);
    assert!(
        listed.contains("checkout"),
        "list carries the candidates: {listed:?}"
    );
    assert!(
        listed.contains("checkouts"),
        "list carries the candidates: {listed:?}"
    );
    // The line itself is untouched by listing (non-interactive list).
    assert_eq!(editor.get_buffer(), "checkout");
}

#[test]
fn third_tab_keeps_the_list() {
    let mut completer = PrefixCompleter::new(&["checkout", "checkouts"]);
    let mut menu = GnuMenu::default();
    let mut editor = editor_with("check");
    activate(&mut menu, &mut editor, &mut completer);
    activate(&mut menu, &mut editor, &mut completer);
    assert!(menu.is_active());

    // TAB #3 arrives as an Edit event (the engine falls through its
    // already-active Menu arm) with an unchanged buffer: list stays.
    edit_event(&mut menu, &mut editor, &mut completer);
    assert!(menu.is_active(), "unchanged line keeps the list up");
    assert_eq!(menu.phase, GnuPhase::Listed);
}

#[test]
fn typing_dismisses_the_list_and_next_tab_starts_fresh() {
    let mut completer = PrefixCompleter::new(&["checkout", "checkouts"]);
    let mut menu = GnuMenu::default();
    let mut editor = editor_with("check");
    activate(&mut menu, &mut editor, &mut completer);
    activate(&mut menu, &mut editor, &mut completer);
    assert!(menu.is_active());

    // The user types more: the engine delivers an Edit event per key.
    editor.edit_buffer(
        |line| line.set_buffer("checkoutx".to_string()),
        UndoBehavior::CreateUndoPoint,
    );
    edit_event(&mut menu, &mut editor, &mut completer);

    assert!(!menu.is_active(), "an edit dismisses the printed list");
    assert_eq!(menu.phase, GnuPhase::Idle);

    // The next TAB is a fresh attempt, not a re-list: `checkoutx` has no
    // candidates, so the attempt lands quiet and stays harmless.
    activate(&mut menu, &mut editor, &mut completer);
    assert_eq!(editor.get_buffer(), "checkoutx", "no match, no edit");
    assert!(!menu.is_active());
    assert_eq!(menu.phase, GnuPhase::Idle);
}

#[test]
fn changed_line_between_tabs_retries_instead_of_listing() {
    let mut completer = PrefixCompleter::new(&["checkout", "checkouts"]);
    let mut menu = GnuMenu::default();
    let mut editor = editor_with("che");
    activate(&mut menu, &mut editor, &mut completer);
    assert_eq!(menu.phase, GnuPhase::Attempted);

    // The user rejects the prefix and retypes before the second TAB.
    editor.edit_buffer(
        |line| line.set_buffer("cheque".to_string()),
        UndoBehavior::CreateUndoPoint,
    );
    activate(&mut menu, &mut editor, &mut completer);

    assert!(
        !menu.is_active(),
        "a changed line must not turn the next TAB into a list"
    );
    assert_eq!(menu.phase, GnuPhase::Idle, "no candidates for `cheque`");
}

#[test]
fn empty_completion_quiets_the_menu() {
    let mut completer = PrefixCompleter::new(&["checkout"]);
    let mut menu = GnuMenu::default();
    let mut editor = editor_with("zz");

    activate(&mut menu, &mut editor, &mut completer);

    assert_eq!(editor.get_buffer(), "zz", "no match, no edit");
    assert!(!menu.is_active());
    assert_eq!(menu.phase, GnuPhase::Idle);
}

/// Drive ONE engine TAB the way the reedline engine actually dispatches
/// it (fork `engine.rs`, the `ReedlineEvent::Menu` arm): `menu_event`
/// queues the `Activate`, then `decide_menu_completion` calls
/// `can_partially_complete` — all BEFORE the batch's repaint.
/// `update_working_details` is deliberately NOT driven here: the engine
/// composes the frame's line strings from the editor before that hook
/// runs, so whatever the menu has not done by the end of this helper is
/// absent from the frame the user sees for this TAB.
fn dispatch_tab(menu: &mut GnuMenu, editor: &mut Editor, completer: &mut dyn Completer) {
    menu.menu_event(MenuEvent::Activate(false));
    let _ = menu.can_partially_complete(false, editor, completer);
}

/// niubash#713: the TAB #1 splice must already be in the buffer when the
/// engine composes the frame — no subsequent keypress, no paint-time
/// drain. Deferring the splice to `update_working_details` painted it
/// one frame late: the buffer was right, the screen was not, until the
/// next keypress repainted.
#[test]
fn tab1_splice_is_in_the_frame_without_a_second_keypress() {
    let mut completer = PrefixCompleter::new(&["checkout", "checkouts"]);
    let mut menu = GnuMenu::default();
    let mut editor = editor_with("che");

    dispatch_tab(&mut menu, &mut editor, &mut completer);

    assert_eq!(
        editor.get_buffer(),
        "checkout",
        "the common prefix must be spliced at dispatch time, in this frame"
    );
    assert_eq!(menu.phase, GnuPhase::Attempted);
    assert!(!menu.is_active(), "no list after TAB #1");

    // The paint-time drain that still follows in the same frame must
    // not apply the same TAB a second time.
    menu.drain_events(&mut editor, &mut completer);
    assert_eq!(editor.get_buffer(), "checkout");
    assert_eq!(menu.phase, GnuPhase::Attempted);
}

/// niubash#713, the reporter's exact shape: a lone candidate completes
/// outright — and must be visible in the TAB's own frame.
#[test]
fn tab1_lone_candidate_is_in_the_frame_without_a_second_keypress() {
    let mut completer = PrefixCompleter::new(&["Desktop/"]);
    let mut menu = GnuMenu::default();
    let mut editor = editor_with("Desk");

    dispatch_tab(&mut menu, &mut editor, &mut completer);

    assert_eq!(editor.get_buffer(), "Desktop/");
    assert!(!menu.is_active(), "a lone candidate never lists");

    menu.drain_events(&mut editor, &mut completer);
    assert_eq!(editor.get_buffer(), "Desktop/");
}

/// niubash#713, TAB #2 leg: the list decision is dispatch-time too —
/// the menu is active and renderable in TAB #2's own frame, on top of
/// the line TAB #1 spliced in TAB #1's frame.
#[test]
fn tab2_list_is_up_in_the_same_frame() {
    let mut completer = PrefixCompleter::new(&["checkout", "checkouts"]);
    let mut menu = GnuMenu::default();
    let mut editor = editor_with("check");

    dispatch_tab(&mut menu, &mut editor, &mut completer);
    assert_eq!(editor.get_buffer(), "checkout");
    dispatch_tab(&mut menu, &mut editor, &mut completer);

    assert!(menu.is_active(), "TAB #2 lists in its own frame");
    assert_eq!(menu.phase, GnuPhase::Listed);
    assert!(menu.menu_string(20, false).contains("checkouts"));

    menu.drain_events(&mut editor, &mut completer);
    assert!(menu.is_active(), "the drain must not un-list TAB #2");
    assert_eq!(editor.get_buffer(), "checkout");
}

/// niubash#537: `menu_event` must not lose a queued `Activate` when an
/// `Edit` lands in the same engine batch — the engine repaints once per
/// batch, so TAB + a typed char (a burst, or fast typing) arrive before
/// `update_working_details` runs. `handle_menu_event` already flipped
/// `active` on the Activate's dispatch; if the Edit then overwrote the
/// pending Activate, the menu stayed `active` with the phase machine
/// never engaged — a phantom menu eating navigation keys and Enter.
#[test]
fn same_batch_activate_then_edit_leaves_no_phantom_menu() {
    let mut completer = PrefixCompleter::new(&["checkout", "checkouts"]);
    let mut menu = GnuMenu::default();
    let mut editor = editor_with("che");

    // One batch: TAB's Activate, then the typed char's Edit — both
    // queued, neither processed until the (single) repaint drains.
    menu.menu_event(MenuEvent::Activate(false));
    menu.menu_event(MenuEvent::Edit(false));
    menu.drain_events(&mut editor, &mut completer);

    assert!(
        !menu.is_active(),
        "the menu must not stay active — no list was ever printed"
    );
    // The Activate ran too: the common prefix spliced into the line
    // before the trailing edit's word could be re-queried or the
    // attempt dropped entirely.
    assert_eq!(menu.phase, GnuPhase::Attempted);
}

/// The same race, opposite order kept honest: a menu that reached
/// `Listed` and then saw a buffer-changing edit must reset, not linger.
#[test]
fn listed_then_edit_in_one_batch_dismisses() {
    let mut completer = PrefixCompleter::new(&["checkout", "checkouts"]);
    let mut menu = GnuMenu::default();
    let mut editor = editor_with("check");
    activate(&mut menu, &mut editor, &mut completer);
    activate(&mut menu, &mut editor, &mut completer);
    assert!(menu.is_active());
    editor.edit_buffer(
        |line| line.set_buffer("checkoutx".to_string()),
        UndoBehavior::CreateUndoPoint,
    );
    menu.menu_event(MenuEvent::Edit(false));
    menu.drain_events(&mut editor, &mut completer);
    assert!(!menu.is_active());
    assert_eq!(menu.phase, GnuPhase::Idle);
}

#[test]
fn deactivate_resets_the_state_machine() {
    let mut completer = PrefixCompleter::new(&["checkout", "checkouts"]);
    let mut menu = GnuMenu::default();
    let mut editor = editor_with("che");
    activate(&mut menu, &mut editor, &mut completer);
    assert_eq!(menu.phase, GnuPhase::Attempted);

    // Esc/Enter route through MenuEvent::Deactivate (engine
    // deactivate_menus): the anchored attempt must not leak into the
    // next line.
    menu.menu_event(MenuEvent::Deactivate);
    assert_eq!(menu.phase, GnuPhase::Idle);
    assert!(!menu.is_active());
    assert_eq!(menu.anchor_buffer, None);
}

#[test]
fn column_layout_matches_gnu_geometry() {
    // field = longest + 2; columns = width / field (min 1, at most one
    // per candidate); rows ceil(count / columns).
    assert_eq!(column_layout(3, 5, 21), (3, 1), "21 / 7 = 3 columns");
    assert_eq!(column_layout(3, 5, 20), (2, 2), "20 / 7 = 2 columns");
    assert_eq!(
        column_layout(3, 5, 6),
        (1, 3),
        "field wider than the terminal: one column"
    );
    assert_eq!(column_layout(1, 5, 7), (1, 1));
    assert_eq!(
        column_layout(0, 0, 80),
        (1, 1),
        "degenerate input stays safe"
    );
    assert_eq!(
        column_layout(10, 1, 80),
        (10, 1),
        "columns never exceed the candidate count"
    );
}

#[test]
fn packed_layout_keeps_a_long_outlier_from_flattening_the_grid() {
    // niubash#741's reproducer shape: one 40-char name among short
    // ones. GNU uniform math at field=42 fits 120/42 = 2 columns;
    // the packed layout isolates the outlier in its own column and
    // keeps far more.
    let mut widths: Vec<usize> = (0..30).map(|_| 4).collect();
    widths.push(40);
    let (columns, rows, col_widths) = packed_column_layout(&widths, 120);
    assert!(columns >= 3, "packed layout stays multi-column: {columns}");
    assert_eq!(col_widths.len(), columns);
    // niubash#829's quarter cap: the 40-wide outlier is over a
    // quarter of 120, so its column is capped at 30 and the cell is
    // middle-truncated at render — an overlong entry must not pin
    // the column count down.
    assert!(
        *col_widths.iter().max().unwrap() <= 30,
        "the outlier's column is capped at a quarter of the window: {col_widths:?}"
    );
    assert_eq!(rows, 31_usize.div_ceil(columns));

    // Rendered: short names share rows — never a one-per-line list.
    let values: Vec<String> = (0..30).map(|i| format!("f{i:02}")).collect();
    let mut values: Vec<&str> = values.iter().map(String::as_str).collect();
    values.push("veryverylongcandidatenamethatkeepsgoing1234");
    let mut widths: Vec<usize> = (0..30).map(|_| 3).collect();
    widths.push(42);
    let rendered = render_list_packed(&values, &widths, 120, 30);
    let first_line = rendered.lines().next().unwrap();
    assert!(
        first_line.matches("f0").count() + first_line.matches("f1").count() >= 2,
        "multiple short candidates share a row:\n{rendered}"
    );
}

#[test]
fn packed_layout_all_wide_set_truncates_instead_of_collapsing() {
    // Every candidate wider than half the terminal: the uncapped
    // packed geometry is one column, but niubash#741's zsh-parity
    // ruling truncates instead of collapsing. #829's quarter cap
    // (20 at 80) seats all three truncated cells, and the width
    // fill then grows the fields to the full window.
    // (This assertion replaces the #744-era "same floor as GNU"
    // pin, whose floor is the collapse the reopened issue
    // rejects.)
    let widths = [60usize, 62, 58];
    let (columns, _rows, col_widths) = packed_column_layout(&widths, 80);
    assert_eq!(columns, 3);
    assert!(col_widths.iter().all(|width| *width <= 26));
    assert_eq!(reserved_span(&col_widths), 80);
}

/// The reserved span of a layout: every column's width plus the
/// inter-column gutters — the cells the grid occupies before the
/// renderer trims the trailing padding.
fn reserved_span(col_widths: &[usize]) -> usize {
    col_widths.iter().sum::<usize>() + GNU_COLUMN_GUTTER * col_widths.len().saturating_sub(1)
}

/// zsh's default complist geometry for the same widths
/// (`compresult.c:1635-1637`: `g->width = glong + CM_SPACE`,
/// `g->cols = zterm_columns / g->width` capped at the match count)
/// — what the owner's zsh 5.9 captures pin (4 columns, 23-wide
/// fields, 92 reserved cells at 100; 2 columns at 60).
fn zsh_uniform_span(widths: &[usize], terminal: usize) -> (usize, usize) {
    let longest = widths.iter().copied().max().unwrap_or(0);
    let field = longest.max(1) + GNU_COLUMN_GUTTER;
    let columns = (terminal / field).max(1).min(widths.len().max(1));
    (columns, columns * field - GNU_COLUMN_GUTTER)
}

/// The issue #829 fixture widths in the completer's painted order
/// (directories first, then files), as the PTY matrix measures
/// them: b-dir/ c1dir/ c2longdir/ then the `a*` files sorted.
fn issue829_mixed_widths() -> Vec<usize> {
    [
        6, 6, 9, 2, 3, 4, 5, 2, 2, 3, 4, 5, 6, 8, 9, 2, 14, 12, 21, 3, 7,
    ]
    .to_vec()
}

#[test]
fn issue829_no_degenerate_empty_columns() {
    // The pre-fix column-count search returned layouts with empty
    // trailing columns (21 entries at 2 rows internally laid out 18
    // columns, 7 empty): the painted tokens were the dense layout's
    // but the search charged gutters for phantoms. Now every column
    // holds data: columns == ceil(count / rows) for the returned
    // depth.
    let widths = issue829_mixed_widths();
    let (columns, rows, col_widths) = packed_column_layout(&widths, 120);
    assert_eq!(columns, 21_usize.div_ceil(rows), "no empty columns");
    assert!(columns >= 2);
    assert!(col_widths.iter().all(|width| *width > 0));
}

#[test]
fn issue829_packed_layout_fills_the_available_width() {
    // The width under-utilization half of #829: the packed search
    // stopped at 99 of 120 cells on this fixture (zsh's uniform
    // layout reserves 113). The leftover is now distributed into
    // the column widths, zsh's own leftover step being
    // compresult.c:1880-1886.
    let widths = issue829_mixed_widths();
    for terminal in [60usize, 100, 120] {
        let (columns, _rows, col_widths) = packed_column_layout(&widths, terminal);
        let (zsh_columns, zsh_span) = zsh_uniform_span(&widths, terminal);
        assert!(
            columns >= zsh_columns,
            "columns >= zsh at {terminal}: {columns} < {zsh_columns}"
        );
        assert!(
            reserved_span(&col_widths) >= zsh_span,
            "reserved span >= zsh at {terminal}: {} < {zsh_span}",
            reserved_span(&col_widths)
        );
    }
    // A multi-column layout fills the window exactly.
    let (columns, _rows, col_widths) = packed_column_layout(&widths, 120);
    assert!(columns >= 2);
    assert_eq!(reserved_span(&col_widths), 120);
}

#[test]
fn issue829_long_cluster_does_not_drag_the_grid_back_to_two_skinny_columns() {
    // The owner's home-directory shape: a cluster of long
    // registry-log names among short dotfiles/dirs. The pre-fix
    // packed layout landed at 2 columns using 61 of 100 cells at
    // 100 columns. zsh's uniform rule reserves
    // cols*(longest+2)-2; the packed layout must keep at least
    // zsh's column count AND fill the window.
    let shorts: Vec<usize> = [
        6, 6, 2, 2, 2, 2, 2, 2, 2, 2, 4, 5, 8, 8, 8, 3, 9, 10, 4, 8, 4,
    ]
    .to_vec();
    let longs: Vec<usize> = [48usize, 48, 48, 34, 42, 14, 14, 39].to_vec();
    let mut widths = shorts;
    widths.extend(longs);
    for terminal in [100usize, 120] {
        let (columns, _rows, col_widths) = packed_column_layout(&widths, terminal);
        let (zsh_columns, zsh_span) = zsh_uniform_span(&widths, terminal);
        assert!(
            columns >= zsh_columns,
            "columns >= zsh at {terminal}: {columns} < {zsh_columns}"
        );
        assert!(
            reserved_span(&col_widths) >= zsh_span,
            "reserved span >= zsh at {terminal}: {} < {zsh_span}",
            reserved_span(&col_widths)
        );
        assert!(columns >= 2, "never collapses below two: {columns}");
    }
}

#[test]
fn issue829_overlong_outlier_is_capped_at_a_quarter_of_the_window() {
    // The owner's home-dir shape (niubash#829, second ruling): 160
    // ordinary names plus a cluster of registry-log outliers up to
    // 94 cells wide. At 200 columns the cap is 50 — the layout must
    // be the same set's layout with every width pre-capped at 50,
    // and the outliers must not hold the grid at two columns.
    let mut widths: Vec<usize> = (0..160).map(|i| 3 + (i * 7) % 18).collect();
    widths.extend([94usize, 94, 68, 68, 68, 60, 58, 57]);
    let (columns, rows, col_widths) = packed_column_layout(&widths, 200);
    assert!(
        columns >= 6,
        "one 94-wide outlier cannot hold a 200-cell window at 2 columns: {columns}"
    );
    let capped50: Vec<usize> = widths.iter().map(|w| (*w).min(50)).collect();
    assert_eq!(
        packed_column_layout(&capped50, 200),
        (columns, rows, col_widths),
        "every width is capped at a quarter of the window (50 at 200)"
    );

    // At 120 the quarter cap is 30.
    let (columns, rows, col_widths) = packed_column_layout(&widths, 120);
    let capped30: Vec<usize> = widths.iter().map(|w| (*w).min(30)).collect();
    assert_eq!(
        packed_column_layout(&capped30, 120),
        (columns, rows, col_widths),
        "every width is capped at a quarter of the window (30 at 120)"
    );

    // Rendered: overlong cells are cut in the middle, and no
    // painted line exceeds the window.
    let values: Vec<String> = widths
        .iter()
        .enumerate()
        .map(|(i, w)| {
            let mut s = format!("{i:03}");
            while s.len() < *w {
                s.push('x');
            }
            s
        })
        .collect();
    let refs: Vec<&str> = values.iter().map(String::as_str).collect();
    let rendered = render_list_packed(&refs, &widths, 200, 50);
    assert!(
        rendered.contains('…'),
        "overlong cells are marked truncated:\n{rendered}"
    );
    for line in rendered.split("\r\n") {
        assert!(
            visible_width(line) <= 200,
            "rendered line fits 200 columns: {line:?}"
        );
    }
}

#[test]
fn issue829_narrow_window_still_fits_two_capped_columns() {
    // W=30: the quarter cap (20) cannot seat two 25-wide entries
    // (20 + 20 + gutter > 30), so the two-column fallback cap
    // (30 - 2) / 2 = 14 takes over and both cells truncate.
    let (columns, _rows, col_widths) = packed_column_layout(&[25, 25], 30);
    assert_eq!(columns, 2);
    assert!(col_widths.iter().all(|width| *width <= 14));
}

#[test]
fn issue829_scrolled_window_slices_the_full_layout() {
    // The scroll window renders rows [top, top+visible) of the FULL
    // layout — cells keep their unscrolled positions (zsh
    // `dolist`: complist.c:1048), never a re-laid shallow grid.
    let values: Vec<String> = (0..8).map(|i| format!("v{i}")).collect();
    let widths = vec![2usize; 8];
    let refs: Vec<&str> = values.iter().map(String::as_str).collect();
    // 4 columns x 2 rows at 14 cells (exact fit: no width fill).
    let (columns, rows, _) = packed_column_layout(&widths, 14);
    assert_eq!((columns, rows), (4, 2));
    // Top of the layout, one visible row.
    assert_eq!(
        render_list_packed_scrolled(&refs, &widths, 14, 1, 0),
        "v0  v2  v4  v6"
    );
    // Scrolled one row down: the SAME columns, second row.
    assert_eq!(
        render_list_packed_scrolled(&refs, &widths, 14, 1, 1),
        "v1  v3  v5  v7"
    );
    // A top past the layout clamps to the last window.
    assert_eq!(
        render_list_packed_scrolled(&refs, &widths, 14, 1, 9),
        "v1  v3  v5  v7"
    );
    // Two visible rows: the whole grid, unscrolled bytes.
    assert_eq!(
        render_list_packed_scrolled(&refs, &widths, 14, 2, 0),
        "v0  v2  v4  v6\r\nv1  v3  v5  v7"
    );
}

#[test]
fn render_list_is_byte_exact_column_major() {
    // One row, three columns; every cell pads to field width (5 + 2),
    // the line-end trim drops only the trailing gutter.
    let values = ["alpha", "beta", "gamma"];
    let widths = [5, 4, 5];
    assert_eq!(render_list(&values, &widths, 21, 10), "alpha  beta   gamma");

    // Two rows, two columns: down first (alpha, beta | gamma).
    assert_eq!(
        render_list(&values, &widths, 14, 10),
        "alpha  gamma\r\nbeta"
    );

    // Clipped to one available line: the grid refills at rows=1, so the
    // first row carries the first two candidates in order.
    assert_eq!(render_list(&values, &widths, 14, 1), "alpha  beta");

    // Empty input renders nothing.
    assert_eq!(render_list(&[], &[], 80, 10), "");
}

/// Strip CSI escape sequences (the only kind the menu styles emit)
/// so a rendered grid's visible widths can be measured.
fn strip_csi(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            if chars.next() == Some('[') {
                for inner in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&inner) {
                        break;
                    }
                }
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn visible_width(text: &str) -> usize {
    UnicodeWidthStr::width(strip_csi(text).as_str())
}

/// Build `count` display values whose widths cycle through
/// `lo..=hi` (deterministic, unsorted), each value a distinct
/// letter-run so grid cells stay recognizable in assertions.
fn spread_values(count: usize, lo: usize, hi: usize, tag: char) -> Vec<String> {
    (0..count)
        .map(|i| {
            let w = lo + (i * 7) % (hi - lo + 1);
            let mut s = format!("{tag}{i:03}");
            while s.len() < w {
                s.push('x');
            }
            s
        })
        .collect()
}

#[test]
fn issue741_plain_geometry_stays_multi_column() {
    // The healthy baseline the collapse must not disturb: 90
    // candidates with display widths spread over 4..=28 (the
    // issue's home-dir shape) lay out multi-column and render
    // untruncated.
    let values = spread_values(90, 4, 28, 'f');
    let widths: Vec<usize> = values.iter().map(|v| v.width()).collect();
    let (columns, _rows, _col_widths) = packed_column_layout(&widths, 120);
    assert_eq!(columns, 4, "plain 90-item geometry at 120 columns");
    let (columns, _rows, _col_widths) = packed_column_layout(&widths, 200);
    assert_eq!(columns, 6, "plain 90-item geometry at 200 columns");

    let refs: Vec<&str> = values.iter().map(String::as_str).collect();
    let rendered = render_list_packed(&refs, &widths, 120, 30);
    assert!(
        !rendered.contains('…'),
        "no cell is truncated in the plain geometry:\n{rendered}"
    );
    for line in rendered.split("\r\n") {
        assert!(
            visible_width(line) <= 120,
            "line fits the terminal: {line:?}"
        );
    }
    let first_line = rendered.split("\r\n").next().unwrap();
    assert!(
        first_line.matches('f').count() >= 2,
        "multiple candidates share the first row:\n{rendered}"
    );
}

#[test]
fn issue741_single_wide_outlier_keeps_at_least_two_columns() {
    // One display-width-100 candidate among 20..=28-wide
    // companions: any second column next to the outlier's busts
    // the uncapped budget at both 120 and 80, so the pre-fix
    // packed layout bottoms out at one column.
    let mut values = spread_values(89, 20, 28, 'o');
    values.push("z".repeat(100));
    let widths: Vec<usize> = values.iter().map(|v| v.width()).collect();
    let refs: Vec<&str> = values.iter().map(String::as_str).collect();
    for terminal in [120usize, 80] {
        let (columns, _rows, _col_widths) = packed_column_layout(&widths, terminal);
        assert!(
            columns >= 2,
            "outlier set keeps >= 2 columns at {terminal}: got {columns}"
        );
        let rendered = render_list_packed(&refs, &widths, terminal, 100);
        assert!(
            rendered.contains('…'),
            "the outlier is visibly truncated at {terminal}:\n{rendered}"
        );
        for line in rendered.split("\r\n") {
            assert!(
                visible_width(line) <= terminal,
                "rendered line fits {terminal} columns: {line:?}"
            );
        }
    }
}

#[test]
fn issue741_prefix_inflated_set_keeps_at_least_two_columns() {
    // Every display value carries the same 40-cell prefix (the
    // typed directory part of the completed word): widths
    // 50..=68 across the whole set. Each column's max is ~68, so
    // two columns already bust 120 uncapped — the pre-fix layout
    // returns a single column.
    let prefix = "d/".repeat(20);
    let values: Vec<String> = spread_values(90, 10, 28, 'n')
        .iter()
        .map(|name| format!("{prefix}{name}"))
        .collect();
    let widths: Vec<usize> = values.iter().map(|v| v.width()).collect();
    assert!(widths.iter().all(|w| (50..=68).contains(w)));
    let (columns, _rows, _col_widths) = packed_column_layout(&widths, 120);
    assert!(
        columns >= 2,
        "prefix-inflated set keeps >= 2 columns: got {columns}"
    );
    let refs: Vec<&str> = values.iter().map(String::as_str).collect();
    let rendered = render_list_packed(&refs, &widths, 120, 100);
    assert!(
        rendered.contains('…'),
        "overlong cells are visibly truncated:\n{rendered}"
    );
    for line in rendered.split("\r\n") {
        assert!(
            visible_width(line) <= 120,
            "rendered line fits the terminal: {line:?}"
        );
    }
    // Middle truncation keeps the tail of each display value —
    // the file-name part after the shared prefix — on screen.
    // (#829's quarter cap cuts deeper than the old two-column
    // bound, so the pin uses a short-name cell whose suffix still
    // survives; a mid-width marker like "n089" falls into the cut.)
    assert!(
        rendered.contains("n088"),
        "a truncated cell still shows its distinguishing tail:\n{rendered}"
    );
}

#[test]
fn issue741_styled_outlier_truncates_without_splitting_escapes() {
    // CycleMenu pre-styles cells (LS_COLORS / selection reverse):
    // the styled string's escapes must survive truncation whole,
    // with only the visible text cut.
    let styled = format!("\u{1b}[1;34m{}\u{1b}[0m", "y".repeat(100));
    let mut values: Vec<String> = spread_values(11, 20, 28, 's');
    values.push(styled);
    let widths: Vec<usize> = values.iter().map(|v| strip_csi(v).width()).collect();
    let refs: Vec<&str> = values.iter().map(String::as_str).collect();
    let rendered = render_list_packed(&refs, &widths, 80, 100);
    assert!(
        rendered.contains("\u{1b}[1;34m"),
        "the style prefix survives intact:\n{rendered:?}"
    );
    assert!(
        rendered.contains("\u{1b}[0m"),
        "the style suffix survives intact:\n{rendered:?}"
    );
    assert!(
        rendered.contains('…'),
        "truncation is marked:\n{rendered:?}"
    );
    for line in rendered.split("\r\n") {
        assert!(
            visible_width(line) <= 80,
            "rendered line fits the terminal: {line:?}"
        );
    }
    let (columns, _rows, _col_widths) = packed_column_layout(&widths, 80);
    assert!(columns >= 2, "styled outlier set keeps >= 2 columns");
}

#[test]
fn issue741_lone_overwide_candidate_truncates_to_the_terminal() {
    // A single candidate wider than the terminal: one column is
    // correct, but the cell must be cut to the terminal width
    // instead of overflowing the line.
    let values = ["x".repeat(200)];
    let widths = [200usize];
    let refs: Vec<&str> = values.iter().map(String::as_str).collect();
    let (columns, _rows, _col_widths) = packed_column_layout(&widths, 80);
    assert_eq!(columns, 1);
    let rendered = render_list_packed(&refs, &widths, 80, 10);
    assert!(rendered.contains('…'), "the lone cell is marked truncated");
    assert_eq!(visible_width(&rendered), 80);
}

#[test]
fn issue741_truncate_display_cuts_the_middle_and_keeps_escapes() {
    // Under the cap: untouched.
    assert_eq!(truncate_display("short", 5, 10), "short");
    // Middle cut: head and tail split the budget around the
    // one-column marker.
    assert_eq!(truncate_display("abcdefghij", 10, 5), "ab…ij");
    assert_eq!(truncate_display("abcdefghij", 10, 6), "ab…hij");
    // Cap of 1 is the marker alone.
    assert_eq!(truncate_display("abc", 3, 1), "…");
    // A styled cell keeps its prefix and suffix whole.
    assert_eq!(
        truncate_display("\u{1b}[31mabcdefghij\u{1b}[0m", 10, 5),
        "\u{1b}[31mab…ij\u{1b}[0m"
    );
    // Wide characters are measured in columns, never split: each
    // kana is 2 wide, so cap 5 fits one head + marker + one tail.
    assert_eq!(truncate_display("あいうえお", 10, 5), "あ…お");
}

#[test]
fn menu_required_lines_tracks_the_listed_rows() {
    let mut completer = PrefixCompleter::new(&["checkout", "checkouts"]);
    let mut menu = GnuMenu::default();
    let mut editor = editor_with("che");
    assert_eq!(
        menu.menu_required_lines(80),
        0,
        "quiet before the first TAB"
    );

    activate(&mut menu, &mut editor, &mut completer);
    assert_eq!(menu.menu_required_lines(80), 0, "still quiet after TAB #1");

    activate(&mut menu, &mut editor, &mut completer);
    assert_eq!(
        menu.menu_required_lines(80),
        1,
        "two candidates share one 80-col row"
    );
}

#[test]
fn show_all_lists_on_first_tab_and_keeps_the_prefix_edit() {
    for (typed, expected) in [("cmd f", "cmd foo"), ("cmd foo", "cmd foo")] {
        let mut editor = editor_with(typed);
        let mut completer = PrefixCompleter::new(&["foo1", "foo2"]);
        let mut menu = GnuMenu::default().with_listing(Listing::new(
            &[
                ("show-all-if-ambiguous".into(), "on".into()),
                ("completion-display-width".into(), "0".into()),
            ],
            false,
            |_| panic!("paged list must use the painter"),
        ));
        dispatch_tab(&mut menu, &mut editor, &mut completer);
        assert_eq!(editor.get_buffer(), expected);
        assert!(menu.is_active());
        assert_eq!(menu.menu_required_lines(240), 2);
        assert_eq!(menu.menu_string(24, false), "foo1\r\nfoo2");
        editor.edit_buffer(
            |line| line.set_buffer("cmd foo1".into()),
            UndoBehavior::CreateUndoPoint,
        );
        edit_event(&mut menu, &mut editor, &mut completer);
        assert!(!menu.is_active());
    }
}

#[test]
fn dumb_unpaged_listing_prints_all_rows_once_per_tab_only_for_ambiguity() {
    use std::sync::{Arc, Mutex};
    let printed = Arc::new(Mutex::new(Vec::new()));
    let sink = printed.clone();
    let mut menu = GnuMenu::default().with_listing(Listing::new(
        &[
            ("show-all-if-ambiguous".into(), "on".into()),
            ("page-completions".into(), "off".into()),
            ("completion-display-width".into(), "0".into()),
            ("completion-query-items".into(), "-1".into()),
        ],
        true,
        move |list| sink.lock().unwrap().push(list.to_owned()),
    ));
    let mut completer = PrefixCompleter {
        values: (0..110).map(|n| format!("foo{n:03}")).collect(),
    };
    let expected = completer.values.join("\r\n");
    let mut editor = editor_with("cmd ");
    for n in 1..=2 {
        dispatch_tab(&mut menu, &mut editor, &mut completer);
        menu.drain_events(&mut editor, &mut completer);
        assert!(!menu.is_active());
        assert_eq!(editor.get_buffer(), "cmd foo");
        let lists = printed.lock().unwrap();
        assert_eq!(lists.len(), n);
        assert_eq!(lists[n - 1], expected);
    }
    let mut editor = editor_with("cmd x");
    dispatch_tab(&mut menu, &mut editor, &mut completer);
    assert_eq!(editor.get_buffer(), "cmd x");
    completer.values = vec!["xyz".into()];
    dispatch_tab(&mut menu, &mut editor, &mut completer);
    assert_eq!(editor.get_buffer(), "cmd xyz");
    assert_eq!(printed.lock().unwrap().len(), 2);
}
