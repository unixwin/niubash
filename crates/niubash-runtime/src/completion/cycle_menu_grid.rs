//! Pure grid geometry and menu-select cursor movement for [`super::CycleMenu`].
//!
//! Extracted from `completion/cycle_menu.rs` (niubash#894) to separate the
//! zsh `domenuselect` grid math (`CycleGrid`, `grid_move`, `step_*`) from the
//! reedline `Menu` integration and terminal rendering.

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
    pub(super) fn cell(&self, len: usize, row: usize, x: usize) -> Option<usize> {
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
