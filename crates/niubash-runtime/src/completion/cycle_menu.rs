//! Cycle interaction for TAB completion (niubash#631): the
//! `completion.interaction = cycle`/`select` behaviors — `select`
//! (zsh menu-select) is the default since niubash#742's ruling,
//! superseding the 2026-10-28 `cycle` pick.
//!
//! Behavior contract (DESIGN §7, as ruled):
//!
//! * **TAB #1** queries the candidates once, puts the *first candidate*
//!   into the line (not the common prefix — cycling replaces the
//!   prefix-commit of the `insert` interaction) and shows the candidate
//!   grid with that candidate highlighted — the first TAB is already a
//!   selection (niubash#778): no unselected frame, no "first navigate
//!   picks an edge" step. The candidate set is frozen
//!   for the whole session: it was computed against the line as typed,
//!   and re-querying after a splice would narrow it to the spliced
//!   candidate's own matches.
//! * **Further TABs / Shift-TABs** move the highlight linearly
//!   through the set with wrap-around (a full loop lands back on the
//!   first candidate), splicing each highlighted candidate into the
//!   line in place of the previous one. **Under menu-select the arrow
//!   keys navigate the painted grid** (niubash#778): Down / Up move one
//!   painted line, Right / Left one painted cell column. This follows
//!   zsh `domenuselect` (`Src/Zle/complist.c`): the walk carries
//!   `mcol`/`wishcol`, skips padding/empty cells via `adjust_mcol`,
//!   wraps every movement at the edges (zshmodules: "All movement
//!   functions wrap around at the edges"), and therefore handles a
//!   short last column by falling back to the nearest occupied cell.
//!   From the TAB-#1 highlight (index 0) Down steps down a row. The
//!   splice itself is issued by the edit-mode
//!   wrapper at key-translation time (see [`CycleSession::nav_seq`]):
//!   a menu-side splice could only run at paint time, in
//!   `update_working_details`, and the painter composes the frame's
//!   input line *before* that hook — the line would lag the grid's
//!   highlight by a full paint on every TAB. This menu keeps the
//!   fallback splice for a navigation event delivered straight to it.
//! * **Any other edit key** ends the session as *accepted in place*:
//!   the candidate in the line stays and the key applies on top of it.
//! * **Enter** accepts the highlighted candidate WITHOUT running the
//!   line (niubash#821, the zsh complist / fish shape — superseding the
//!   #631 one-press accept-and-run): the key reaches the engine bare,
//!   whose submit first refusal dispatches `MenuAccept` — this menu's
//!   accept is a no-op splice (the highlighted candidate is already in
//!   the line) followed by `Deactivate`, which ends the session and
//!   leaves the line editable; a SECOND Enter submits. A menu with
//!   nothing to accept (empty set, provisional answer) declines the
//!   refusal and the Enter runs the line as typed.
//! * **Esc** rolls the line back to its pre-completion snapshot. That
//!   one is completed by the edit-mode wrapper
//!   (`PasteChunkEditMode`), not here: a reedline `Menu` never sees raw
//!   keys, and at `Deactivate` time it is handed no `Editor`, so the
//!   rollback edit cannot be issued from the menu. The menu publishes
//!   the session (snapshot + "a candidate is in the line") into the
//!   shared [`CycleSession`] cell; the wrapper consumes it at key
//!   translation time — synchronously, before the engine sees the key —
//!   which is what makes the rollback exact even inside a key burst.
//!
//! A decorator over the presentation menus was weighed and rejected:
//! reedline's stock menus expose no selected index, re-query on every
//! event (narrowing the frozen set), and recompute spans against a
//! buffer the cycling itself mutates. So under `interaction = cycle` /
//! `select` this menu owns the frozen set and renders the configured
//! *presentation* style's shape: the packed column grid (or its
//! description-forced vertical column), the ide popup, or the vertical
//! list. The interaction axis still owns selection/splicing; the GNU
//! style is exempt from the interaction axis entirely (its printed list
//! is the literal readline shape).

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use ruline::menu_functions::completer_input;
use ruline::{
    Completer, CompletionResult, EditCommand, Editor, InputMode, Menu, MenuEvent, MenuSettings,
    Painter, Suggestion, UndoBehavior,
};
use unicode_width::UnicodeWidthStr;

use super::gnu_menu::{
    packed_column_layout, render_list_packed_scrolled, truncate_display, GNU_COLUMN_GUTTER,
};
use crate::config::CompletionStyle;

/// The line as it stood when a cycle session began: what Esc restores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CycleSnapshot {
    /// The whole buffer (cycle completion is a whole-line snapshot —
    /// the pre-completion state is the only well-defined rollback
    /// target once candidates have been spliced in and out).
    pub buffer: String,
    /// The cursor's byte offset in `buffer`.
    pub cursor: usize,
}

/// One frozen candidate, as the edit-mode wrapper needs it for the
/// navigation splice it issues (the display side stays in the menu).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CycleCandidate {
    /// The replacement text (without the whitespace suffix — the
    /// splice adds it per `append_whitespace`).
    pub value: String,
    /// Whether accepting/cycling onto this candidate appends a space.
    pub append_whitespace: bool,
}

impl CycleCandidate {
    /// The text a splice of this candidate puts into the line.
    pub fn splice_text(&self) -> String {
        let mut text = self.value.clone();
        if self.append_whitespace {
            text.push(' ');
        }
        text
    }
}

/// The painted grid as zsh's `menuselect` sees it: terminal cells, not
/// candidate indices. Each candidate column starts at `starts[col]` and
/// occupies `fields[col]` cells (content + the GNU gutter); `mcols` is
/// the terminal width. `Src/Zle/complist.c` (`domenuselect`,
/// `adjust_mcol`, and the movement labels around L2940-3210) navigates
/// this cell table, which is what makes a short last column behave the
/// way zsh does. Mirrored here only as geometry — no zsh code.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CycleGrid {
    /// Data rows of the packed layout.
    pub rows: usize,
    /// Terminal cell columns per row (`zterm_columns` in zsh).
    pub mcols: usize,
    /// Start cell column of every candidate column.
    pub starts: Vec<usize>,
    /// Cell width of every candidate column.
    pub fields: Vec<usize>,
}

impl CycleGrid {
    /// The candidate column count.
    pub fn columns(&self) -> usize {
        self.starts.len()
    }

    /// The candidate at `(row, x)`, or `None` for a padding/empty cell.
    fn cell(&self, len: usize, row: usize, x: usize) -> Option<usize> {
        if row >= self.rows || x >= self.mcols {
            return None;
        }
        for (col, (&start, &field)) in self.starts.iter().zip(&self.fields).enumerate() {
            let end = start.saturating_add(field).min(self.mcols);
            if x >= start && x < end {
                let index = col * self.rows + row;
                return (index < len).then_some(index);
            }
        }
        None
    }

    /// The top-left cell of an index.
    pub fn position(&self, index: usize) -> (usize, usize) {
        let rows = self.rows.max(1);
        let col = (index / rows).min(self.starts.len().saturating_sub(1));
        (index % rows, self.starts.get(col).copied().unwrap_or(0))
    }
}

/// A direction in the painted grid (niubash#778). TAB / Shift-TAB are
/// deliberately not here: they stay linear next/previous.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridMove {
    Up,
    Down,
    Left,
    Right,
}

/// A navigation key for the cycle menu: TAB / Shift-TAB stay linear,
/// the arrow keys walk the painted grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CycleMove {
    Linear(isize),
    Grid(GridMove),
}

/// Move the menu selection one painted grid step, mirroring zsh
/// `domenuselect` (`Src/Zle/complist.c`): Up/Down move one line and
/// Left/Right one terminal column; all four wrap at the edges, and the
/// `wishcol` cell is carried through vertical movement. The cell walk
/// skips padding and empty cells, so a short last column falls back to
/// the nearest candidate instead of stepping into the void. Returns
/// `(candidate index, mcol, wish_col)`.
pub fn grid_move(
    grid: &CycleGrid,
    len: usize,
    index: usize,
    mcol: usize,
    wish_col: usize,
    movement: GridMove,
) -> (usize, usize, usize) {
    if len == 0 {
        return (0, 0, 0);
    }
    if grid.rows == 0 || grid.starts.is_empty() || grid.mcols == 0 {
        // No painted layout yet: preserve the historical linear fallback.
        let next = match movement {
            GridMove::Up | GridMove::Left => (index + len - 1) % len,
            GridMove::Down | GridMove::Right => (index + 1) % len,
        };
        return (next, mcol, wish_col);
    }
    let (row, start) = grid.position(index);
    // A full wrap may cross an empty row/column twice; the budget keeps a
    // degenerate one-column grid terminating instead of spinning.
    let mut budget = 8 * (grid.mcols + grid.rows + len + 1);
    let (next_row, next_col, next_wish) = match movement {
        GridMove::Down => step_down(grid, len, row, mcol, wish_col, &mut budget),
        GridMove::Up => step_up(grid, len, row, mcol, wish_col, &mut budget),
        GridMove::Right => step_right(grid, len, row, mcol, wish_col, &mut budget),
        GridMove::Left => step_left(grid, len, row, mcol, wish_col, &mut budget),
    };
    let next_index = grid
        .cell(len, next_row, next_col)
        .unwrap_or_else(|| grid.cell(len, row, start).unwrap_or(index));
    (next_index, next_col, next_wish)
}

/// zsh `adjust_mcol`: the nearest occupied cell to `wish` on `row`; the
/// left/right tie is broken by the distance from the current `mcol`.
fn adjust_mcol(
    grid: &CycleGrid,
    len: usize,
    row: usize,
    wish: usize,
    mcol: usize,
) -> Option<usize> {
    let wish = wish.min(grid.mcols.saturating_sub(1));
    let left = (0..=wish).rev().find(|x| grid.cell(len, row, *x).is_some());
    let right = (wish..grid.mcols).find(|x| grid.cell(len, row, *x).is_some());
    match (left, right) {
        (None, None) => None,
        (Some(p), None) => Some(p),
        (None, Some(n)) => Some(n),
        (Some(p), Some(n)) => {
            if (mcol as isize - p as isize) < (n as isize - mcol as isize) {
                Some(p)
            } else {
                Some(n)
            }
        }
    }
}

fn step_down(
    grid: &CycleGrid,
    len: usize,
    row: usize,
    mcol: usize,
    wish: usize,
    budget: &mut usize,
    // wrap flags are threaded through the diagonal `goto` edges
) -> (usize, usize, usize) {
    let mut wrap = 0u8;
    step_down_with(grid, len, row, mcol, wish, &mut wrap, budget)
}

fn step_down_with(
    grid: &CycleGrid,
    len: usize,
    start_row: usize,
    start_col: usize,
    wish: usize,
    wrap: &mut u8,
    budget: &mut usize,
) -> (usize, usize, usize) {
    let mut row = start_row;
    let mut col = start_col;
    loop {
        if *budget == 0 {
            return (start_row, start_col, wish);
        }
        *budget -= 1;
        if row == grid.rows.saturating_sub(1) {
            if *wrap & 2 != 0 {
                row = start_row;
                col = start_col;
                break;
            }
            row = 0;
            *wrap |= 1;
        } else {
            row += 1;
        }
        if let Some(next) = adjust_mcol(grid, len, row, wish, col) {
            col = next;
            break;
        }
    }
    if *wrap == 1 {
        return step_right_with(grid, len, row, col, wish, wrap, budget);
    }
    (row, col, wish)
}

fn step_up(
    grid: &CycleGrid,
    len: usize,
    row: usize,
    mcol: usize,
    wish: usize,
    budget: &mut usize,
) -> (usize, usize, usize) {
    let mut wrap = 0u8;
    step_up_with(grid, len, row, mcol, wish, &mut wrap, budget)
}

fn step_right(
    grid: &CycleGrid,
    len: usize,
    row: usize,
    mcol: usize,
    wish: usize,
    budget: &mut usize,
) -> (usize, usize, usize) {
    let mut wrap = 0u8;
    step_right_with(grid, len, row, mcol, wish, &mut wrap, budget)
}

fn step_right_with(
    grid: &CycleGrid,
    len: usize,
    start_row: usize,
    start_col: usize,
    _wish: usize,
    wrap: &mut u8,
    budget: &mut usize,
) -> (usize, usize, usize) {
    let row = start_row;
    let mut col = start_col;
    let current = grid.cell(len, row, col);
    loop {
        if *budget == 0 {
            return (start_row, start_col, start_col);
        }
        *budget -= 1;
        if col == grid.mcols.saturating_sub(1) {
            if *wrap & 1 != 0 {
                col = start_col;
                break;
            }
            col = 0;
            *wrap |= 2;
        } else {
            col += 1;
        }
        match grid.cell(len, row, col) {
            Some(index) if Some(index) != current => break,
            _ => {}
        }
    }
    let wish = col;
    if *wrap == 2 {
        return step_down_with(grid, len, row, col, wish, wrap, budget);
    }
    (row, col, wish)
}

fn step_left(
    grid: &CycleGrid,
    len: usize,
    row: usize,
    mcol: usize,
    wish: usize,
    budget: &mut usize,
) -> (usize, usize, usize) {
    let mut wrap = 0u8;
    step_left_with(grid, len, row, mcol, wish, &mut wrap, budget)
}

fn step_left_with(
    grid: &CycleGrid,
    len: usize,
    start_row: usize,
    start_col: usize,
    wish: usize,
    wrap: &mut u8,
    budget: &mut usize,
) -> (usize, usize, usize) {
    let row = start_row;
    let mut col = start_col;
    let mut wish = wish;
    let current = grid.cell(len, row, col);
    loop {
        if *budget == 0 {
            return (start_row, start_col, wish);
        }
        *budget -= 1;
        if col == 0 {
            if *wrap & 1 != 0 {
                col = start_col;
                break;
            }
            col = grid.mcols.saturating_sub(1);
            *wrap |= 2;
        } else {
            col -= 1;
        }
        match grid.cell(len, row, col) {
            Some(index) if Some(index) != current => break,
            _ => {}
        }
    }
    wish = col;
    if *wrap == 2 {
        let last = grid.mcols.saturating_sub(1);
        col = adjust_mcol(grid, len, row, last, last).unwrap_or(col);
        wish = last;
        return step_up_with(grid, len, row, col, wish, wrap, budget);
    }
    (row, col, wish)
}

fn step_up_with(
    grid: &CycleGrid,
    len: usize,
    start_row: usize,
    start_col: usize,
    wish: usize,
    wrap: &mut u8,
    budget: &mut usize,
) -> (usize, usize, usize) {
    let mut row = start_row;
    let mut col = start_col;
    let mut wish = wish;
    loop {
        if *budget == 0 {
            return (start_row, start_col, wish);
        }
        *budget -= 1;
        if row == 0 {
            if *wrap & 2 != 0 {
                row = start_row;
                col = start_col;
                break;
            }
            row = grid.rows.saturating_sub(1);
            *wrap |= 1;
        } else {
            row -= 1;
        }
        if let Some(next) = adjust_mcol(grid, len, row, wish, col) {
            col = next;
            break;
        }
    }
    if *wrap == 1 {
        if col == wish {
            // Up at the top row takes zsh's `goto left` edge transition
            // (complist.c L3014-3025). From the first column that Left
            // wraps to the right edge; the `wrap == 2` adjustment
            // (complist.c L3181-3196) then selects the bottom-right
            // cell, which is where the merged matrix pins Up. The
            // adjustment already resolves a short last column to the
            // nearest occupied cell, so stop there instead of entering
            // the follow-up `goto up` that would climb to the top row.
            if col == 0 {
                let last = grid.mcols.saturating_sub(1);
                if let Some(target) = adjust_mcol(grid, len, row, last, last) {
                    return (row, target, last);
                }
            }
            return step_left_with(grid, len, row, col, wish, wrap, budget);
        }
        wish = col;
    }
    (row, col, wish)
}

/// The session state shared between [`CycleMenu`] (publisher) and the
/// edit-mode wrapper (consumer). The menu owns the session's truth;
/// the wrapper reads/consumes it for the keys the menu cannot finish
/// itself: TAB / Shift-TAB navigation (spliced by the wrapper at key
/// translation time — a menu-side splice lands in
/// `update_working_details`, whose frame the painter has already
/// composed the input line for, so the line would lag the highlight
/// by a full paint), Esc rollback, and
/// edit-key accept-in-place. (Enter needs no wrapper help since
/// niubash#821: the engine's submit first refusal accepts through the
/// menu itself.)
#[derive(Debug, Default)]
pub struct CycleSession {
    /// A cycle session is live: the menu is open over a frozen set.
    pub open: bool,
    /// The pre-completion snapshot, published when the session begins.
    pub snapshot: Option<CycleSnapshot>,
    /// A candidate has been spliced into the line — there is something
    /// an Esc would need to roll back. TAB #1 splices candidate 0, so
    /// this is true for every live session with a menu (the lone
    /// candidate session ends at once instead).
    pub spliced: bool,
    /// The interaction that opened the session: under `select`
    /// (niubash#778) the arrow keys navigate the menu as well as
    /// TAB / Shift-TAB; under `cycle` they keep their line/history
    /// meaning.
    pub select_mode: bool,
    /// The frozen candidate set, in cycle order.
    pub candidates: Vec<CycleCandidate>,
    /// The replaced span in the *snapshot* buffer: mid-session the
    /// current buffer is always the snapshot with this span replaced
    /// by the current candidate's splice text (any other edit ends
    /// the session), which is what makes the wrapper's whole-line
    /// navigation splice a pure string computation.
    pub span: (usize, usize),
    /// The highlighted candidate's index into `candidates`.
    pub index: usize,
    /// The byte range in the *current* buffer the current candidate's
    /// splice text occupies.
    pub region: (usize, usize),
    /// The painted grid geometry (niubash#778), column-major
    /// (`index = column * rows + row`). Published by the menu at
    /// session start and on every repaint; empty before the first
    /// layout.
    pub grid: CycleGrid,
    /// The selection's terminal cell column (zsh `mcol`) and the cell
    /// carried through vertical moves (`wishcol`).
    pub mcol: usize,
    pub wish_col: usize,
    /// How many navigation splices the wrapper has issued this
    /// session. Each one reaches the menu as an `Edit` event (the
    /// engine reports the wrapper's edit to the active menu); the
    /// menu consumes one sequence number per such echo to tell it
    /// apart from a genuine user edit, which ends the session.
    pub nav_seq: u64,
}

impl CycleSession {
    fn begin(
        &mut self,
        snapshot: CycleSnapshot,
        candidates: Vec<CycleCandidate>,
        span: (usize, usize),
        select_mode: bool,
    ) {
        self.open = true;
        self.snapshot = Some(snapshot);
        self.spliced = false;
        self.select_mode = select_mode;
        self.candidates = candidates;
        self.span = span;
        self.index = 0;
        self.region = span;
        self.grid = CycleGrid::default();
        self.mcol = 0;
        self.wish_col = 0;
        self.nav_seq = 0;
    }

    fn mark_spliced(&mut self, region: (usize, usize)) {
        self.spliced = true;
        self.region = region;
    }

    fn end(&mut self) {
        self.open = false;
        self.snapshot = None;
        self.spliced = false;
        self.select_mode = false;
        self.candidates = Vec::new();
        self.index = 0;
        self.grid = CycleGrid::default();
        self.mcol = 0;
        self.wish_col = 0;
        self.nav_seq = 0;
    }

    /// Whether a session is live (the edit-mode wrapper's Enter gate).
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Consume the session for an Esc: returns the snapshot to roll
    /// back to when a candidate was actually spliced into the line,
    /// and ends the session either way — an Esc always closes the
    /// cycle menu, spliced or not, and no later key may act on the
    /// consumed state.
    pub fn take_rollback(&mut self) -> Option<CycleSnapshot> {
        let rollback = if self.open && self.spliced {
            self.snapshot.clone()
        } else {
            None
        };
        self.end();
        rollback
    }

    /// End the session without a rollback (an edit key accepted the
    /// candidate in place). No-op when no session is live.
    pub fn end_if_open(&mut self) {
        if self.open {
            self.end();
        }
    }
}

/// The shared cell, created per editor build and handed to both the
/// menu and the edit-mode wrapper.
pub type SharedCycleSession = Arc<Mutex<CycleSession>>;

/// The edit batch that puts `buffer` on the line with the cursor at
/// `cursor`: clear, insert, reposition. This is the whole-buffer
/// replacement shape the widget outcome path already uses — a
/// select-then-insert construction was tried first for the rollback
/// and does not replace the selection in this editor (the snapshot
/// landed appended to the spliced line; PTY transcript in the cluster
/// report). Both the Esc rollback and the wrapper's navigation
/// splice are whole-line rewrites, so they share the constructor.
pub fn whole_line_edits(buffer: &str, cursor: usize) -> Vec<EditCommand> {
    vec![
        EditCommand::Clear,
        EditCommand::InsertString(buffer.to_string()),
        EditCommand::MoveToPosition {
            position: cursor,
            select: false,
        },
    ]
}

/// The edit commands that restore `snapshot` in the editor. Pure
/// constructor — the wrapper prepends these to the Esc's own
/// translation, so the restore and the menu close land in one engine
/// batch, restore first.
pub fn rollback_edits(snapshot: &CycleSnapshot) -> Vec<EditCommand> {
    whole_line_edits(&snapshot.buffer, snapshot.cursor)
}

/// niubash#829: the first painted row of the grid's full layout — zsh
/// complist's `mlbeg`. zsh scrolls it so the selected line stays in
/// the visible window (`complist.c:2497-2502` pulls it back above the
/// selection, `complist.c:2519-2523` pushes it forward, step 1;
/// `complist.c:1048 dolist` paints `[mlbeg, mlend)`). `sticky` is the
/// previously painted window: a selection that already fits must not
/// jog the view, only a selection off either edge moves it.
fn scrolled_top(sticky: usize, layout_rows: usize, visible: usize, row: usize) -> usize {
    let max_top = layout_rows.saturating_sub(visible);
    let mut top = sticky.min(max_top);
    if row < top {
        top = row;
    }
    if row >= top + visible {
        top = row + 1 - visible;
    }
    top.min(max_top)
}

/// The cycle-interaction completion menu. See the [module docs](self).
///
/// Like [`super::gnu_menu::GnuMenu`], it carries a [`MenuSettings`]
/// (the engine routes menu events by `settings().name`) and queues
/// engine events for processing where an `Editor` is reachable —
/// with one difference: `Activate` is *also* drained from
/// [`Menu::can_partially_complete`], the engine's event-path hook, so
/// the session (and its shared-cell publication) exists before the
/// next raw key is translated. Navigation events are applied at paint
/// time, like the GNU menu's.
pub struct CycleMenu {
    settings: MenuSettings,
    active: bool,
    /// Engine events queued by [`CycleMenu::menu_event`], processed
    /// FIFO (the GnuMenu deque discipline: a single slot let a trailing
    /// Edit overwrite a pending Activate and desync `active`).
    events: VecDeque<MenuEvent>,
    /// The frozen candidate set of the live session.
    values: Vec<Suggestion>,
    /// Display widths parallel to `values` (ANSI-free display text).
    display_widths: Vec<usize>,
    /// The highlighted candidate's index into `values`.
    index: usize,
    /// zsh `mcol` / `wishcol`: the selection's painted cell column,
    /// carried through vertical moves (niubash#778).
    mcol: usize,
    wish_col: usize,
    /// Whether the live session has begun (snapshot taken, first
    /// candidate spliced). Before that, an activation may still be
    /// waiting for its first answer (`Pending`).
    session_begun: bool,
    /// An `Activate` was processed but produced no values yet.
    activation_pending: bool,
    /// The completer has been asked for the current activation —
    /// a `Pending` answer must not make the drain ask twice for the
    /// same TAB (the settle's `update_values` is the re-ask path).
    queried: bool,
    /// The byte range in the *current* buffer the next splice
    /// replaces: the snapshot span at session start, thereafter the
    /// previously spliced candidate's extent.
    region: (usize, usize),
    /// Navigation echoes already consumed (see
    /// [`CycleSession::nav_seq`]): an `Edit` event whose sequence
    /// number is still outstanding is the wrapper's navigation splice
    /// arriving, not a user edit.
    echoes_seen: u64,
    /// Whether the last query's answer may still be superseded
    /// (`Pending` / `Stale`): such a set navigates normally but the
    /// engine refuses to accept from it.
    provisional: bool,
    /// The shared session cell (see the module docs).
    session: SharedCycleSession,
    /// The grid-visibility flag the autosuggest hinter reads (the
    /// ColumnMenu discipline: raised on Activate, lowered on any
    /// other menu event, so the ghost text stands down while the
    /// grid is on screen).
    menu_open: Option<Arc<AtomicBool>>,
    /// Terminal width seen at the last paint; 80 before the first.
    terminal_columns: usize,
    /// niubash#742: the zsh menu-select interaction. Since niubash#778
    /// TAB #1 splices candidate 0 under both interactions; the flag is
    /// published to [`CycleSession`] so the wrapper lets the arrow keys
    /// navigate a `select` menu too.
    select_mode: bool,
    /// The presentation style this interaction menu paints. The stocks
    /// menus are replaced here so the candidate set stays frozen while
    /// cycling; the style still owns the shape (grid, description column,
    /// vertical list). `gnu` never reaches this menu.
    style: CompletionStyle,
    /// Whether a candidate is currently spliced into the line. TAB #1
    /// sets it (niubash#778); it only goes false when a session ends.
    has_selection: bool,
    /// zsh `mlbeg` (niubash#829): the first painted row of the grid's
    /// full layout, scrolled so the highlighted row stays inside the
    /// visible window. A `Cell` because the clamp needs the frame's
    /// `available_lines`, which only exists at paint time.
    scroll_top: Cell<usize>,
}

impl CycleMenu {
    pub fn new(session: SharedCycleSession) -> Self {
        Self {
            settings: MenuSettings::default(),
            active: false,
            events: VecDeque::new(),
            values: Vec::new(),
            display_widths: Vec::new(),
            index: 0,
            mcol: 0,
            wish_col: 0,
            session_begun: false,
            activation_pending: false,
            queried: false,
            region: (0, 0),
            echoes_seen: 0,
            provisional: false,
            session,
            menu_open: None,
            terminal_columns: 80,
            select_mode: false,
            has_selection: false,
            style: CompletionStyle::Column,
            scroll_top: Cell::new(0),
        }
    }

    /// Enable the zsh menu-select form (niubash#742).
    #[must_use]
    pub fn with_select_mode(mut self, on: bool) -> Self {
        self.select_mode = on;
        self
    }

    /// Choose the presentation shape painted inside the interaction menu.
    #[must_use]
    pub fn with_style(mut self, style: CompletionStyle) -> Self {
        self.style = style;
        self
    }

    /// Name the menu (the engine routes `ReedlineEvent::Menu(name)` by it).
    #[must_use]
    pub fn with_name(mut self, name: &str) -> Self {
        self.settings = self.settings.with_name(name);
        self
    }

    /// Attach the grid-visibility flag shared with the hinter.
    #[must_use]
    pub fn with_menu_open_flag(mut self, menu_open: Arc<AtomicBool>) -> Self {
        self.menu_open = Some(menu_open);
        self
    }

    /// The completer input: the buffer up to the cursor (reedline's
    /// `CursorPrefix` mode, what every niubash completion menu uses).
    fn completer_query(editor: &Editor) -> (String, usize) {
        completer_input(
            editor.get_buffer(),
            editor.line_buffer().insertion_point(),
            None,
            InputMode::CursorPrefix,
        )
    }

    /// Fetch the candidate set for the current line. Only ever called
    /// outside a begun session — the set is frozen once cycling starts.
    fn query(&mut self, editor: &mut Editor, completer: &mut dyn Completer) {
        self.queried = true;
        let (input, pos) = Self::completer_query(editor);
        let (result, _base_ranges) = completer.complete_with_base_ranges(&input, pos);
        match result {
            CompletionResult::Fresh { suggestions, .. } => {
                self.provisional = false;
                self.adopt(suggestions);
            }
            CompletionResult::Stale { suggestions, .. } => {
                self.provisional = true;
                self.adopt(suggestions);
            }
            CompletionResult::Pending => {
                self.provisional = true;
                self.display_widths = Vec::new();
                self.values = Vec::new();
            }
        }
    }

    fn adopt(&mut self, suggestions: Arc<[Suggestion]>) {
        self.display_widths = suggestions
            .iter()
            .map(|suggestion| suggestion.display_value().width())
            .collect();
        self.values = suggestions.to_vec();
    }

    /// Publish the grid geometry the arrow keys navigate (niubash#778):
    /// the same [`packed_column_layout`] the painter renders — columns
    /// fill column-major, so Left/Right step one column (`rows`
    /// candidates) and Up/Down one row (one candidate). The wrapper
    /// reads this at key-translation time to splice the target in the
    /// same batch; zsh wraps every movement at the grid edges
    /// (zshmodules: "All movement functions wrap around at the edges"),
    /// which the modulo arithmetic preserves.
    fn publish_grid(&self) {
        let mcols = self.terminal_columns.max(1);
        let (_, rows, col_widths) = packed_column_layout(&self.display_widths, mcols);
        let fields: Vec<usize> = col_widths
            .iter()
            .map(|width| (*width).max(1) + GNU_COLUMN_GUTTER)
            .collect();
        let mut starts = Vec::with_capacity(fields.len());
        let mut x: usize = 0;
        for field in &fields {
            starts.push(x);
            x = x.saturating_add(*field);
        }
        let grid = CycleGrid {
            rows,
            mcols,
            starts,
            fields,
        };
        // niubash#832 (the #833 discipline, carried over from T1):
        // every session-cell lock in this file recovers a poisoned
        // lock instead of silently skipping — the cell is plain data,
        // and a frozen `if let Ok` here would wedge the cycle menu
        // for the rest of the session.
        let mut session = self.session.lock().unwrap_or_else(|e| e.into_inner());
        if session.open && session.grid != grid {
            // A resize (or the first paint) changed the columns:
            // re-anchor the highlight to the same candidate's cell.
            // Unchanged geometry preserves zsh's `wishcol` across
            // paints.
            let (_, start) = grid.position(session.index);
            session.grid = grid;
            session.mcol = start;
            session.wish_col = start;
        }
    }

    /// The painted layout's cell position for an index (top-left cell).
    fn grid_position(&self, index: usize) -> (usize, usize) {
        let mcols = self.terminal_columns.max(1);
        let (_, rows, col_widths) = packed_column_layout(&self.display_widths, mcols);
        let rows = rows.max(1);
        let fields: Vec<usize> = col_widths
            .iter()
            .map(|width| (*width).max(1) + GNU_COLUMN_GUTTER)
            .collect();
        let col = (index / rows).min(fields.len().saturating_sub(1));
        let start = fields.iter().take(col).sum::<usize>();
        (index % rows, start)
    }

    /// Begin the session over the current values: snapshot the line,
    /// publish the session to the shared cell, splice candidate 0 and
    /// highlight it in the grid (niubash#778: the first TAB is already
    /// a selection — there is no unselected first frame). A lone
    /// candidate completes outright and ends the session at once
    /// (GNU/zsh shape — nothing left to cycle).
    fn begin_session(&mut self, editor: &mut Editor) {
        let snapshot = CycleSnapshot {
            buffer: editor.get_buffer().to_string(),
            cursor: editor.line_buffer().insertion_point(),
        };
        let span = self.values[0].span;
        self.region = (span.start, span.end);
        self.index = 0;
        self.mcol = 0;
        self.wish_col = 0;
        self.echoes_seen = 0;
        self.scroll_top.set(0);
        self.session_begun = true;
        self.activation_pending = false;
        let candidates: Vec<CycleCandidate> = self
            .values
            .iter()
            .map(|suggestion| CycleCandidate {
                value: suggestion.value.clone(),
                append_whitespace: suggestion.append_whitespace,
            })
            .collect();
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .begin(
                snapshot,
                candidates,
                (span.start, span.end),
                self.select_mode,
            );
        self.publish_grid();
        if self.values.len() == 1 {
            // A lone candidate completes outright and ends the session
            // at once (GNU/zsh shape — nothing left to cycle, under
            // select as well: menu-select has no menu for one match).
            self.splice(editor);
            self.has_selection = true;
            self.end_session();
        } else {
            // niubash#778 / the #742 owner contract: TAB #1 puts the
            // FIRST candidate into the line and paints the grid with it
            // highlighted. `select` and `cycle` share this shape — the
            // old "menu-select opens unselected, the splice waits for
            // the first navigate" frame left the first TAB with an
            // empty grid selection and the typed prefix still in the
            // line (P0 #778: the owner's menu-select expects the same
            // splice-on-first-TAB as zsh).
            self.splice(editor);
            self.has_selection = true;
        }
    }

    /// Splice the highlighted candidate into the line, replacing the
    /// tracked region, and land the cursor at the end of the splice.
    /// `append_whitespace` is honored exactly like a stock accept: a
    /// trailing space joins the replacement (and the region), so the
    /// next cycle step replaces it too instead of accumulating spaces.
    fn splice(&mut self, editor: &mut Editor) {
        let Some(suggestion) = self.values.get(self.index) else {
            return;
        };
        let mut text = suggestion.value.clone();
        if suggestion.append_whitespace {
            text.push(' ');
        }
        let (start, end) = self.region;
        let new_end = start + text.len();
        editor.edit_buffer(
            |buffer| {
                buffer.replace_range(start..end, &text);
                buffer.set_insertion_point(new_end);
            },
            UndoBehavior::CreateUndoPoint,
        );
        self.region = (start, new_end);
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .mark_spliced(self.region);
    }

    /// End the session (any reason): the menu closes and the shared
    /// cell is cleared, so no later key can act on a stale snapshot.
    /// The buffer is left exactly as it stands — ending a session
    /// never edits the line; the rollback is the wrapper's Esc path,
    /// driven by the snapshot the cell held *before* this clear.
    fn end_session(&mut self) {
        self.active = false;
        self.session_begun = false;
        self.activation_pending = false;
        self.queried = false;
        self.echoes_seen = 0;
        self.values = Vec::new();
        self.display_widths = Vec::new();
        self.index = 0;
        self.mcol = 0;
        self.wish_col = 0;
        self.provisional = false;
        self.has_selection = false;
        self.scroll_top.set(0);
        // The grid is gone — stand the autosuggest hinter back up.
        // Sessions that end without a Deactivate event (empty answers)
        // would otherwise leave the ghost suppressed for the rest of
        // the line.
        if let Some(menu_open) = &self.menu_open {
            menu_open.store(false, Ordering::Relaxed);
        }
        self.session.lock().unwrap_or_else(|e| e.into_inner()).end();
    }

    /// Back to factory state (the `Deactivate` path via `clear_input`).
    fn reset(&mut self) {
        self.events.clear();
        self.end_session();
    }

    /// TAB #1: query (unless the engine's `update_values` just did),
    /// then begin the session over whatever the query produced. No
    /// candidates: the TAB was inert, the menu closes at once.
    ///
    /// niubash#927: an empty or whitespace-only buffer before the
    /// cursor completes exactly like any other word — the completer
    /// is consulted with the empty word (GNU: an empty-line TAB lists
    /// the `-E` wordlist, a whitespace-only line at EOL takes `-I`).
    /// This supersedes niubash#742's bare-TAB indent, which spliced a
    /// four-space indent here and never reached the completer.
    fn apply_activate(&mut self, editor: &mut Editor, completer: &mut dyn Completer) {
        if self.session_begun {
            return;
        }
        self.activation_pending = true;
        if self.values.is_empty() && !self.queried {
            self.query(editor, completer);
        }
        if self.values.is_empty() {
            // Nothing to cycle (yet): a `Pending` answer keeps the
            // activation pending for the deferred settle; a final
            // empty answer closes the menu — an empty cycle session
            // must never wedge the editor (niubash#373's shape).
            if !self.provisional {
                self.end_session();
            }
            return;
        }
        self.begin_session(editor);
    }

    /// Move the highlight by one step and splice the newly highlighted
    /// candidate. TAB / Shift-TAB step linearly (niubash#778 keeps that
    /// product rule); the arrow keys navigate the painted cell grid with
    /// zsh's wrap semantics (see [`grid_move`]).
    fn apply_navigate(&mut self, editor: &mut Editor, movement: CycleMove) {
        if !self.session_begun {
            // Belt and braces for a late first answer: if values are
            // somehow on hand for a pending activation, this TAB
            // begins the session instead of navigating a void.
            if self.activation_pending && !self.values.is_empty() {
                self.begin_session(editor);
            }
            return;
        }
        if self.values.is_empty() {
            return;
        }
        let (index, mcol, wish_col) = match movement {
            CycleMove::Linear(delta) => {
                let len = self.values.len() as isize;
                let index = (self.index as isize + delta).rem_euclid(len) as usize;
                let (_, start) = self.grid_position(index);
                (index, start, start)
            }
            CycleMove::Grid(direction) => {
                let len = self.values.len();
                let session = self.session.lock().unwrap_or_else(|e| e.into_inner());
                let (index, mcol, wish_col) = if session.open {
                    grid_move(
                        &session.grid,
                        len,
                        self.index,
                        session.mcol,
                        session.wish_col,
                        direction,
                    )
                } else {
                    (self.index, 0, 0)
                };
                (index, mcol, wish_col)
            }
        };
        // TAB #1 already highlighted candidate 0 (niubash#778), so
        // every navigate steps from the current highlight; there is no
        // unselected-open edge case left to special-case.
        self.index = index;
        self.mcol = mcol;
        self.wish_col = wish_col;
        self.has_selection = true;
        self.splice(editor);
        // The wrapper normally drives navigation itself (see
        // `CycleSession::nav_seq`); this menu-local path is the
        // fallback for a MenuNext/MenuPrevious/MenuUp/MenuDown/
        // MenuLeft/MenuRight delivered straight to the menu (a user
        // binding, say). Mirror the outcome into
        // the cell so the wrapper's view stays truthful — without a
        // nav_seq bump: no Edit echo follows a menu-side splice.
        let mut session = self.session.lock().unwrap_or_else(|e| e.into_inner());
        session.index = self.index;
        session.region = self.region;
        session.mcol = self.mcol;
        session.wish_col = self.wish_col;
    }

    /// An edit landed while the menu was up. Two kinds arrive here:
    /// the wrapper's navigation splice (an echo — the session
    /// continues; sync the highlight from the shared cell), and a
    /// genuine user edit, whose arrival breaks the session's frozen
    /// premise (spans against the snapshot line), so the session ends
    /// as accepted-in-place: the candidate in the line stays, the
    /// edit already applied on top of it.
    fn apply_edit(&mut self) {
        let session = self.session.lock().unwrap_or_else(|e| e.into_inner());
        if session.open && self.echoes_seen < session.nav_seq {
            self.echoes_seen += 1;
            self.index = session.index;
            self.region = session.region;
            self.mcol = session.mcol;
            self.wish_col = session.wish_col;
            return;
        }
        drop(session);
        self.end_session();
    }

    /// Run every queued engine event in arrival order.
    fn drain_events(&mut self, editor: &mut Editor, completer: &mut dyn Completer) {
        while let Some(event) = self.events.pop_front() {
            match event {
                MenuEvent::Activate(_) => self.apply_activate(editor, completer),
                // TAB / Shift-TAB stay linear, as ruled (niubash#778).
                MenuEvent::NextElement => self.apply_navigate(editor, CycleMove::Linear(1)),
                MenuEvent::PreviousElement => self.apply_navigate(editor, CycleMove::Linear(-1)),
                // Arrow keys: one painted row / cell column, with zsh's
                // mcol/wishcol edge wrap (niubash#778).
                MenuEvent::MoveUp => self.apply_navigate(editor, CycleMove::Grid(GridMove::Up)),
                MenuEvent::MoveDown => self.apply_navigate(editor, CycleMove::Grid(GridMove::Down)),
                MenuEvent::MoveLeft => self.apply_navigate(editor, CycleMove::Grid(GridMove::Left)),
                MenuEvent::MoveRight => {
                    self.apply_navigate(editor, CycleMove::Grid(GridMove::Right))
                }
                MenuEvent::Edit(_) => self.apply_edit(),
                // Deactivate was applied by `handle_menu_event`
                // (set_active + clear_input); nothing is left to do.
                _ => {}
            }
        }
    }
}

impl CycleMenu {
    /// Whether any candidate carries a description (the column style's
    /// documented switch to a single vertical description column).
    fn has_descriptions(&self) -> bool {
        self.values.iter().any(|suggestion| {
            suggestion
                .description
                .as_deref()
                .is_some_and(|description| !description.trim().is_empty())
        })
    }

    /// Render the interaction menu in the configured presentation style.
    ///
    /// The candidate set/selection index stay here (they are the interaction
    /// contract); only the painted shape follows `completion.style`:
    ///
    /// * `column` — packed grid, or one vertical column with descriptions
    ///   when any candidate carries one (docs/src/advanced-usage.md);
    /// * `ide` — packed popup; descriptions ride beside their value;
    /// * `list` — one vertical row per candidate, descriptions included;
    /// * `inline` — packed grid (the line already cycles in place).
    ///
    /// Returns the painted string and its line count.
    fn render_menu(
        &self,
        terminal_columns: usize,
        available_lines: u16,
        use_ansi_coloring: bool,
    ) -> (String, u16) {
        if !self.session_begun || self.values.is_empty() {
            return (String::new(), 0);
        }
        let has_descriptions = self.has_descriptions();
        let show_description = has_descriptions
            && matches!(
                self.style,
                CompletionStyle::Column | CompletionStyle::Ide | CompletionStyle::List
            );
        let selected_style = nu_ansi_term::Style::new()
            .fg(nu_ansi_term::Color::Green)
            .bold()
            .reverse();
        let mut cells = Vec::with_capacity(self.values.len());
        let mut widths = Vec::with_capacity(self.values.len());
        for (position, suggestion) in self.values.iter().enumerate() {
            let mut text = suggestion.display_value().to_string();
            if show_description {
                if let Some(description) = suggestion.description.as_deref() {
                    if !description.trim().is_empty() {
                        text.push_str("  ");
                        text.push_str(description);
                    }
                }
            }
            widths.push(text.width());
            let painted = if !use_ansi_coloring {
                text
            } else if self.has_selection && position == self.index {
                let style = suggestion
                    .style
                    .map(|style| style.bold().reverse())
                    .unwrap_or(selected_style);
                format!("{}{}{}", style.prefix(), text, style.suffix())
            } else if let Some(style) = suggestion.style {
                format!("{}{}{}", style.prefix(), text, style.suffix())
            } else {
                text
            };
            cells.push(painted);
        }

        let vertical = self.style == CompletionStyle::List
            || (self.style == CompletionStyle::Column && has_descriptions);
        // The scroll window only advances on a real paint. The
        // `menu_required_lines` probe re-renders with `u16::MAX`
        // available lines (everything fits, `scrolled_top` collapses to
        // 0); letting it write back would reset the window between
        // every pair of paints and jog the view (niubash#829).
        let probe = available_lines == u16::MAX;
        if vertical {
            // niubash#829: the vertical list windows the same way the
            // grid does — rows [top, top + available) of the full list,
            // scrolled to keep the highlighted row on screen (zsh's
            // `mlbeg` rule is list-shaped, not grid-shaped).
            let layout_rows = cells.len().max(1);
            let visible = layout_rows.min(available_lines.max(1) as usize).max(1);
            let top = scrolled_top(self.scroll_top.get(), layout_rows, visible, self.index);
            if !probe {
                self.scroll_top.set(top);
            }
            (
                render_vertical_cells(&cells, &widths, terminal_columns, top, visible),
                visible as u16,
            )
        } else {
            let (_, rows, _) = packed_column_layout(&widths, terminal_columns.max(1));
            // niubash#829: scroll the visible window after the zsh rule
            // so the highlighted entry's row is always painted — the
            // pre-fix renderer froze the window at rows 0..available and
            // the highlight vanished past `columns * available` entries.
            let visible = rows.min(available_lines.max(1) as usize).max(1);
            let (highlight_row, _) = self.grid_position(self.index);
            let top = scrolled_top(self.scroll_top.get(), rows, visible, highlight_row);
            if !probe {
                self.scroll_top.set(top);
            }
            let values: Vec<&str> = cells.iter().map(String::as_str).collect();
            (
                render_list_packed_scrolled(
                    &values,
                    &widths,
                    terminal_columns,
                    available_lines,
                    top,
                ),
                rows.min(u16::MAX as usize) as u16,
            )
        }
    }
}

/// Paint a one-candidate-per-row list, clipping to `visible` rows from
/// `top` (niubash#829's scroll window) and truncating over-wide cells
/// (the same middle cut the packed grid uses).
fn render_vertical_cells(
    cells: &[String],
    widths: &[usize],
    terminal_columns: usize,
    top: usize,
    visible: usize,
) -> String {
    let end = (top + visible).min(cells.len());
    let mut out = String::new();
    for (painted, index) in (top..end).enumerate() {
        let text = truncate_display(
            cells.get(index).map(String::as_str).unwrap_or(""),
            widths.get(index).copied().unwrap_or(0),
            terminal_columns,
        );
        out.push_str(text.trim_end());
        if painted + 1 < end - top {
            out.push_str("\r\n");
        }
    }
    out
}

impl Menu for CycleMenu {
    fn settings(&self) -> &MenuSettings {
        &self.settings
    }

    fn is_active(&self) -> bool {
        self.active
    }

    fn set_active(&mut self, active: bool) {
        self.active = active;
    }

    fn clear_input(&mut self) {
        self.reset();
    }

    fn menu_event(&mut self, event: MenuEvent) {
        if let Some(menu_open) = &self.menu_open {
            // The hinter flag tracks grid visibility: up on Activate,
            // down on Deactivate. Unlike the ColumnMenu discipline
            // (any other event lowers it), a navigation *echo* Edit
            // must not lower it — the grid is still on screen — while
            // a genuine Edit ends the session and lowers it.
            let raise = match &event {
                MenuEvent::Activate(_) => Some(true),
                MenuEvent::Deactivate => Some(false),
                MenuEvent::Edit(_) => {
                    let echo_pending = {
                        let session = self.session.lock().unwrap_or_else(|e| e.into_inner());
                        session.open && self.echoes_seen < session.nav_seq
                    };
                    if echo_pending {
                        None
                    } else {
                        Some(false)
                    }
                }
                _ => None,
            };
            if let Some(raise) = raise {
                menu_open.store(raise, Ordering::Relaxed);
            }
        }
        self.handle_menu_event(&event);
        self.events.push_back(event);
    }

    fn can_quick_complete(&self) -> bool {
        // A lone candidate must NOT turn the next TAB into Enter (the
        // engine's MenuNext lone-value conversion reads this flag):
        // TAB cycles, Enter is the user's own key.
        false
    }

    fn can_partially_complete(
        &mut self,
        _values_updated: bool,
        editor: &mut Editor,
        completer: &mut dyn Completer,
    ) -> bool {
        // The event-path drain: an Activate queued by `menu_event`
        // begins the session HERE, synchronously, so the shared cell
        // is already published when the next raw key is translated
        // (the wrapper's Esc/Enter decisions read it). Navigation
        // events are not in the queue yet at this hook (the engine
        // calls it before `menu_event(NextElement)`), so this is a
        // no-op for them. The stock common-prefix splice stays off —
        // cycling owns the buffer; returning false is the contract.
        self.drain_events(editor, completer);
        false
    }

    fn update_values(&mut self, editor: &mut Editor, completer: &mut dyn Completer) {
        // The set is frozen once a session is live (or an activation
        // already holds values): re-querying would narrow it to the
        // spliced candidate's matches. Before that, this is where the
        // engine's Activate path fills the set.
        if self.session_begun || !self.values.is_empty() {
            return;
        }
        self.query(editor, completer);
        // A `Pending` first answer left the activation pending with
        // the Activate event already consumed; the deferred settle
        // replays through here, so this is where that session begins
        // — no queued event remains to begin it.
        if self.activation_pending && !self.values.is_empty() {
            self.begin_session(editor);
        }
    }

    fn reset_position(&mut self) {
        self.index = 0;
        // A reset position is a fresh selection: the window rides back
        // to the top of the list with it (zsh resets `mlbeg` per list).
        self.scroll_top.set(0);
    }

    fn update_working_details(
        &mut self,
        editor: &mut Editor,
        completer: &mut dyn Completer,
        painter: &Painter,
    ) {
        self.terminal_columns = painter.screen_width() as usize;
        if self.session_begun {
            self.publish_grid();
        }
        self.drain_events(editor, completer);
    }

    fn replace_in_buffer(&self, _editor: &mut Editor) {
        // Accept is a deliberate no-op: the highlighted candidate is
        // already in the line (that is the cycle form). The engine's
        // Deactivate right after ends the session.
    }

    fn menu_required_lines(&self, terminal_columns: u16) -> u16 {
        if !self.session_begun {
            return 0;
        }
        let (_, rows) = self.render_menu(terminal_columns as usize, u16::MAX, false);
        rows
    }

    fn menu_string(&self, available_lines: u16, use_ansi_coloring: bool) -> String {
        self.render_menu(self.terminal_columns, available_lines, use_ansi_coloring)
            .0
    }

    fn min_rows(&self) -> u16 {
        self.menu_required_lines(self.terminal_columns as u16)
    }

    fn get_values(&self) -> &[Suggestion] {
        &self.values
    }

    fn results_are_provisional(&self) -> bool {
        self.provisional
    }

    fn is_awaiting_first_answer(&self) -> bool {
        self.active && self.activation_pending && self.values.is_empty()
    }
}

#[cfg(test)]
#[path = "cycle_menu_tests.rs"]
mod tests;
