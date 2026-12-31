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
