//! GNU readline-style TAB completion (the opt-in `gnu` style).
//!
//! Behavior contract (owner ruling 2026-10-12; its default pick was
//! superseded by the owner ruling of 2026-10-14, which made `column`
//! the default from 1.4.0 on) — GNU readline's factory semantics, not
//! the interactive menus the other four styles draw:
//!
//! * **TAB #1** completes the longest common prefix of the candidates into
//!   the line (a lone candidate completes outright). With readline's
//!   `show-all-if-ambiguous`, this also lists multiple matches.
//! * **TAB #2 on an unchanged line** with an ambiguous set prints the
//!   candidates as width-adaptive columns — GNU `print_completions`
//!   geometry: the field width is the widest candidate plus a two-space
//!   gutter, the column count is what the terminal fits, entries fill
//!   column-major (down first) — and the prompt plus input line are
//!   repainted next to the list. The list is *printed output*, not a
//!   widget: nothing is selected, arrow keys stay on history, no popup.
//! * Further TABs on the same line keep the list up; any edit dismisses it
//!   and the next TAB starts a fresh attempt.
//!
//! Implementation rides reedline 0.52's `Menu` abstraction — the
//! "print + redraw" exit shape the owner asked the menu/painter layers to be
//! weighed against. The double-TAB state machine runs at event-dispatch
//! time, in [`Menu::can_partially_complete`] — the hook the engine calls
//! from its `Menu` event arm before the batch's repaint, where the editor
//! and completer are reachable. It must not run in
//! [`Menu::update_working_details`]: the engine composes the frame's line
//! strings from the editor *before* that paint-time hook, so a buffer
//! mutation there paints one frame late (niubash#713). Paint time keeps
//! only the queued edits and list-only activations. By default the painter
//! owns the list below the input. An unpaged dumb terminal needs sequential
//! output instead: it cannot address a grid or recover clipped rows.

use ruline::menu_functions::{completer_input, CompletionDisplay};
use ruline::{Completer, Editor, InputMode, Menu, MenuEvent, MenuSettings, Painter, Suggestion};
use unicode_width::UnicodeWidthChar;

/// Two-space gutter between completion columns — GNU readline separates
/// fields visually the same way (bash lists read `alpha  beta`).
pub(crate) const GNU_COLUMN_GUTTER: usize = 2;

/// Where the double-TAB state machine stands. `Attempted` is the GNU "prefix
/// completed, line unmodified" state that makes the next TAB print the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GnuPhase {
    /// No attempt in flight: the next TAB is a fresh prefix completion.
    Idle,
    /// An attempt landed (prefix spliced or lone candidate completed) and the
    /// line is unchanged since: the next TAB lists the candidates.
    Attempted,
    /// The candidate list is on screen (menu active). Further TABs keep it;
    /// any edit dismisses it.
    Listed,
}

type TranscriptPrinter = Box<dyn Fn(&str) + Send>;

/// Readline listing preferences from the editor's bind snapshot.
#[derive(Default)]
pub(crate) struct Listing {
    show_all: bool,
    width: Option<usize>,
    query_items: Option<usize>,
    transcript: Option<TranscriptPrinter>,
}

impl Listing {
    pub(crate) fn new(
        variables: &[(String, String)],
        dumb: bool,
        print: impl Fn(&str) + Send + 'static,
    ) -> Self {
        let get = |key: &str| {
            variables
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.as_str())
        };
        Self {
            show_all: get("show-all-if-ambiguous") == Some("on"),
            // Negative values mean terminal width and no query, respectively.
            width: get("completion-display-width").and_then(|v| v.parse().ok()),
            query_items: get("completion-query-items")
                .unwrap_or("100")
                .parse()
                .ok()
                .filter(|&n| n > 0),
            transcript: if dumb && get("page-completions") == Some("off") {
                Some(Box::new(print))
            } else {
                None
            },
        }
    }

    fn columns(&self, terminal: usize) -> usize {
        self.width.unwrap_or(terminal).min(terminal)
    }
}

/// The GNU-style completion menu. See the [module docs](self).
///
/// reedline 0.52 routes `Menu::name` / `Menu::indicator` through the
/// mandatory [`Menu::settings`], so this menu carries a [`MenuSettings`] and
/// its builders write the `name` / `marker` straight into it — the engine
/// routes `ReedlineEvent::Menu(name)` by `settings().name`, and the painter
/// swaps the prompt indicator for `settings().marker` while the list is up.
pub struct GnuMenu {
    settings: MenuSettings,
    listing: Listing,
    active: bool,
    /// Engine events queued by [`GnuMenu::menu_event`]. An `Activate` is
    /// normally consumed at dispatch time by
    /// [`GnuMenu::can_partially_complete`] (niubash#713); what reaches the
    /// paint-time drain in [`GnuMenu::update_working_details`] is the
    /// `Edit` traffic (and, for direct drives of this type, `Activate`s no
    /// dispatch hook consumed).
    ///
    /// The queue is a deque, not a single slot: `handle_menu_event` applies
    /// `Activate`'s `active` flip IMMEDIATELY, so a keystroke landing in the
    /// same engine batch after a TAB (a TAB pressed mid-burst, or typed
    /// faster than a repaint) is delivered here as an `Edit` while an
    /// `Activate` is still pending. A single slot let that `Edit` overwrite
    /// the `Activate` — the prefix splice never ran (the completion was
    /// silently lost) and `active` stayed true with the phase machine never
    /// engaged, leaving a phantom menu that ate navigation keys and Enter.
    events: std::collections::VecDeque<MenuEvent>,
    /// Candidates from the latest completion query, with display metrics.
    completions: CompletionDisplay,
    phase: GnuPhase,
    /// Buffer contents captured when the last attempt or list landed — the
    /// "line unmodified" anchor of the double-TAB semantics.
    anchor_buffer: Option<String>,
    /// Terminal width seen at the last paint; layout falls back to 80 before
    /// the first [`GnuMenu::update_working_details`].
    terminal_columns: usize,
    /// The queued `Activate` came from the engine's list-only
    /// `ReedlineEvent::PossibleCompletions` (M-? / M-=), not from a TAB.
    /// [`GnuMenu::update_values`] sets it: the engine's
    /// `list_possible_completions` activates the menu and refreshes the
    /// values directly, without the dispatch-time
    /// [`GnuMenu::can_partially_complete`] hook a TAB goes through, so the
    /// paint-time drain must print the candidates without splicing the
    /// common prefix (GNU `complete.c` `rl_possible_completions` never
    /// changes `rl_line_buffer` or point).
    list_only_activation: bool,
}

impl Default for GnuMenu {
    fn default() -> Self {
        Self {
            settings: MenuSettings::default(),
            listing: Listing::default(),
            active: false,
            events: std::collections::VecDeque::new(),
            completions: CompletionDisplay::default(),
            phase: GnuPhase::Idle,
            anchor_buffer: None,
            terminal_columns: 80,
            list_only_activation: false,
        }
    }
}

impl GnuMenu {
    pub(crate) fn with_listing(mut self, listing: Listing) -> Self {
        self.listing = listing;
        self
    }

    /// Name the menu (the engine routes `ReedlineEvent::Menu(name)` by it).
    #[must_use]
    pub fn with_name(mut self, name: &str) -> Self {
        self.settings = self.settings.with_name(name);
        self
    }

    /// Set the marker painted as the prompt indicator while the list is up.
    #[must_use]
    pub fn with_marker(mut self, marker: &str) -> Self {
        self.settings = self.settings.with_marker(marker);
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
}

/// Column layout for a GNU `print_completions` grid: the field width is the
/// widest candidate plus the two-space gutter; as many columns as the
/// terminal fits, at least one; rows ceil(count / columns). Returns
/// `(columns, rows)`.
pub(crate) fn column_layout(
    count: usize,
    longest: usize,
    terminal_columns: usize,
) -> (usize, usize) {
    let count = count.max(1);
    let field = longest.max(1).saturating_add(GNU_COLUMN_GUTTER);
    let columns = (terminal_columns / field).max(1).min(count);
    let rows = count.div_ceil(columns);
    (columns, rows)
}

/// niubash#741 — the zsh-family packed layout the interactive grid uses.
///
/// Entries still fill column-major like GNU, but each column's field is
/// the widest entry *in that column* (zsh's `list-packed` geometry), so
/// one long name cannot flatten the whole grid to a single column the
/// way the uniform field does — GNU math at `field = longest + gutter`
/// yields one column as soon as the longest candidate passes half the
/// terminal width, which is exactly the collapse this issue reports.
/// The largest column count whose rows still fit the terminal wins.
///
/// Returns `(columns, rows, col_widths)` — `col_widths[c]` is the max
/// display width among column `c`'s entries (gutter NOT included).
///
/// The uncapped search alone still collapses when *every* column is
/// wide — a set whose display values all carry a long shared prefix
/// (the typed directory part of the completed word rides in every
/// candidate's display value), or one outlier so wide that even the
/// narrowest second column no longer fits beside it. zsh's complist
/// answers that shape by truncating overlong entries, not by giving up
/// the grid. niubash#829 (owner ruling): a set with at least two
/// candidates always caps every entry width at a quarter of the window,
/// `max(20, terminal / 4)`, before the search — one overlong entry must
/// not pin the column count (the owner's 169-entry home dir measured a
/// 94-wide outlier flattening a 200-column window to two columns, one
/// ~100 cells wide), and [`render_list_packed`] cuts the overlong cell
/// text in the middle with `…` to match. When even the quarter-capped
/// search bottoms out below two columns (a narrow window where
/// quarter-width pairs cannot fit), the layout retries at the
/// two-column bound `(terminal - gutter) / 2`, which provably fits two
/// capped columns plus the gutter. A lone candidate skips both caps and
/// is bounded by the full terminal width only; sets whose entries are
/// all within the quarter cap lay out byte-identical to uncapped.
///
/// niubash#829 — two refinements, both measured against zsh 5.9
/// (`Src/Zle/compresult.c` `calclist`, the single-group no-zstyle
/// default the owner's captures pin):
///
/// * **No degenerate empty columns.** The old column-count search
///   could return more columns than the entry count fills at its row
///   depth (21 entries at 2 rows internally laid out 18 columns, 7 of
///   them empty), painting the same tokens as the filled layout while
///   charging the search gutters for the phantoms. The search now
///   walks row depths so every layout has `columns ==
///   ceil(count / rows)` — zsh's `tlines = (dcount + tcols - 1) /
///   tcols` normalization (`compresult.c:1724-1760`).
/// * **The leftover width is filled.** zsh's uniform layout uses
///   `cols * (longest + CM_SPACE) - CM_SPACE` cells (the measured
///   4 x 23 = 92 of 100), and its packed variant explicitly grows
///   column widths by the leftover `(max - g->totl + CM_SPACE) /
///   g->cols` (`compresult.c:1880-1886`). niubash's single group has
///   no second group to even out, so the growth target is the full
///   window — the "宽度利用不足" half of #829: the packed search alone
///   left up to a fifth of the terminal blank (measured 99 of 120 on
///   the issue's 21-entry fixture) while a single long cluster held
///   the column count down. A single-column layout keeps its width:
///   growth there only pads past the last cell, which the renderer
///   trims anyway.
pub(crate) fn packed_column_layout(
    widths: &[usize],
    terminal_columns: usize,
) -> (usize, usize, Vec<usize>) {
    if widths.len() >= 2 {
        let quarter_cap = (terminal_columns / 4).max(20).min(terminal_columns.max(1));
        let capped: Vec<usize> = widths
            .iter()
            .map(|width| (*width).min(quarter_cap))
            .collect();
        let (columns, rows, col_widths) = packed_layout_uncapped(&capped, terminal_columns);
        if columns >= 2 {
            return fill_available_width(columns, rows, col_widths, terminal_columns);
        }
        let cap = ((terminal_columns.saturating_sub(GNU_COLUMN_GUTTER)) / 2).max(1);
        let capped: Vec<usize> = widths.iter().map(|width| (*width).min(cap)).collect();
        let (columns, rows, col_widths) = packed_layout_uncapped(&capped, terminal_columns);
        return fill_available_width(columns, rows, col_widths, terminal_columns);
    }
    let (columns, rows, col_widths) = packed_layout_uncapped(widths, terminal_columns);
    let lone_overwide = col_widths.first().copied().unwrap_or(0) > terminal_columns;
    if !lone_overwide {
        return fill_available_width(columns, rows, col_widths, terminal_columns);
    }
    let capped: Vec<usize> = widths
        .iter()
        .map(|width| (*width).min(terminal_columns.max(1)))
        .collect();
    let (columns, rows, col_widths) = packed_layout_uncapped(&capped, terminal_columns);
    fill_available_width(columns, rows, col_widths, terminal_columns)
}

/// Grow the packed column widths so the painted grid fills the
/// terminal window (niubash#829; zsh's leftover-distribution step is
/// `compresult.c:1880-1886`). The growth lands in the inter-column
/// gutters — cells stay left-anchored in their fields, nothing new is
/// truncated (widths only grow), and the sum plus gutters never
/// exceeds the terminal.
fn fill_available_width(
    columns: usize,
    rows: usize,
    mut col_widths: Vec<usize>,
    terminal_columns: usize,
) -> (usize, usize, Vec<usize>) {
    if columns <= 1 || col_widths.is_empty() {
        return (columns, rows, col_widths);
    }
    let used = col_widths.iter().sum::<usize>() + GNU_COLUMN_GUTTER * columns.saturating_sub(1);
    let slack = terminal_columns.saturating_sub(used);
    if slack == 0 {
        return (columns, rows, col_widths);
    }
    let even = slack / columns;
    let remainder = slack % columns;
    for (index, width) in col_widths.iter_mut().enumerate() {
        *width += even + usize::from(index < remainder);
    }
    (columns, rows, col_widths)
}

/// The packed search over the widths exactly as given: the densest
/// row depth whose per-column maxima plus gutters fit the terminal,
/// at least one column. Searched by ROW depth (shallow first) rather
/// than by column count so no layout ever carries an empty trailing
/// column: at depth `rows` exactly `ceil(count / rows)` columns hold
/// data, matching zsh's fill (`compresult.c:1724-1760` fills `tcols`
/// columns `tlines` deep and shrinks `tcols` to the columns it used).
fn packed_layout_uncapped(widths: &[usize], terminal_columns: usize) -> (usize, usize, Vec<usize>) {
    let count = widths.len().max(1);
    for rows in 1..=count {
        let columns = count.div_ceil(rows);
        let mut col_widths = vec![0usize; columns];
        for (index, width) in widths.iter().enumerate() {
            let col = index / rows;
            col_widths[col] = col_widths[col].max(*width);
        }
        let total: usize =
            col_widths.iter().sum::<usize>() + GNU_COLUMN_GUTTER * columns.saturating_sub(1);
        if total <= terminal_columns {
            return (columns, rows, col_widths);
        }
    }
    // Even one column does not fit (a name wider than the terminal):
    // the single column it must take anyway.
    (1, count, vec![widths.iter().copied().max().unwrap_or(0)])
}

/// Render the candidate grid. `widths` are the per-candidate display widths
/// (ANSI-stripped) parallel to `values`; entries fill column-major (down
/// first, like bash); trailing padding is trimmed at line ends and the
/// return carries no trailing newline. When the rows cannot fit
/// `available_lines` the list is clipped to what fits — reedline has
/// already scrolled to make room up to the screen height, and GNU's
/// `--More--` paging needs an interaction channel a printed list must not
/// have.
pub(crate) fn render_list(
    values: &[&str],
    widths: &[usize],
    terminal_columns: usize,
    available_lines: u16,
) -> String {
    if values.is_empty() {
        return String::new();
    }
    let (columns, rows) = column_layout(
        values.len(),
        widths.iter().copied().max().unwrap_or(0),
        terminal_columns,
    );
    let field = widths.iter().copied().max().unwrap_or(0).max(1) + GNU_COLUMN_GUTTER;
    render_grid(values, widths, &vec![field; columns], rows, available_lines)
}

/// One lexical piece of a pre-styled cell: a whole escape sequence
/// (zero visible width, never split) or one visible character.
#[derive(Debug, Clone, Copy)]
enum CellToken<'a> {
    Escape(&'a str),
    Visible(char),
}

impl CellToken<'_> {
    fn visible_width(&self) -> usize {
        match self {
            CellToken::Escape(_) => 0,
            CellToken::Visible(ch) => UnicodeWidthChar::width(*ch).unwrap_or(0),
        }
    }
}

/// Split a pre-styled cell into escape sequences and visible
/// characters. Only CSI sequences (the SGR shape every style in play
/// emits) and two-byte escapes are recognized; anything else is
/// visible text.
fn cell_tokens(text: &str) -> Vec<CellToken<'_>> {
    let mut tokens = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(after_esc) = rest.strip_prefix('\u{1b}') {
            if let Some(csi) = after_esc.strip_prefix('[') {
                // CSI: parameter/intermediate bytes until a final byte
                // in 0x40..=0x7E.
                let end = csi
                    .char_indices()
                    .find(|(_, ch)| ('\u{40}'..='\u{7e}').contains(ch))
                    .map(|(index, ch)| index + ch.len_utf8())
                    .unwrap_or(csi.len());
                let seq_len = 2 + end;
                tokens.push(CellToken::Escape(&rest[..seq_len]));
                rest = &rest[seq_len..];
            } else if !after_esc.is_empty() {
                let ch_len = after_esc.chars().next().unwrap().len_utf8();
                tokens.push(CellToken::Escape(&rest[..1 + ch_len]));
                rest = &rest[1 + ch_len..];
            } else {
                tokens.push(CellToken::Escape(&rest[..1]));
                rest = &rest[1..];
            }
        } else {
            let ch = rest.chars().next().unwrap();
            tokens.push(CellToken::Visible(ch));
            rest = &rest[ch.len_utf8()..];
        }
    }
    tokens
}

/// niubash#741: cut a cell's visible text to `cap` columns, zsh-style,
/// when its plain width exceeds the cap. The cut is in the MIDDLE —
/// head and tail both survive — because the grid's overlong displays
/// are shared-prefix values (the typed directory part in front, the
/// distinguishing file name at the end): an end-only cut would show
/// ninety identical prefixes. A `…` marks the cut. Escape sequences
/// are copied whole and never counted, so a pre-styled cell keeps its
/// style prefix/suffix intact; only visible characters are dropped.
pub(crate) fn truncate_display(text: &str, plain_width: usize, cap: usize) -> String {
    if plain_width <= cap || cap == 0 {
        return text.to_string();
    }
    let tokens = cell_tokens(text);
    // One column pays for the marker; the rest splits head/tail.
    let budget = cap - 1;
    let head_budget = budget / 2;
    let tail_budget = budget - head_budget;

    // Head: escapes ride free; visible characters accumulate up to
    // the head budget and the walk stops at the first that overflows.
    let mut head_end = 0;
    let mut head_width = 0;
    for (index, token) in tokens.iter().enumerate() {
        match token {
            CellToken::Escape(_) => head_end = index + 1,
            CellToken::Visible(_) => {
                let width = token.visible_width();
                if head_width + width > head_budget {
                    break;
                }
                head_width += width;
                head_end = index + 1;
            }
        }
    }

    // Tail: the trailing escape run (a style suffix) always survives;
    // visible characters accumulate backwards up to the tail budget.
    let mut tail_start = tokens.len();
    while tail_start > 0 && matches!(tokens[tail_start - 1], CellToken::Escape(_)) {
        tail_start -= 1;
    }
    let mut tail_width = 0;
    let mut index = tail_start;
    while index > 0 {
        let token = &tokens[index - 1];
        if matches!(token, CellToken::Escape(_)) {
            index -= 1;
            continue;
        }
        let width = token.visible_width();
        if tail_width + width > tail_budget {
            break;
        }
        tail_width += width;
        index -= 1;
        tail_start = index;
    }
    // The two regions can only meet on escape tokens; never overlap.
    let tail_start = tail_start.max(head_end);

    let mut out = String::new();
    for token in &tokens[..head_end] {
        match token {
            CellToken::Escape(seq) => out.push_str(seq),
            CellToken::Visible(ch) => out.push(*ch),
        }
    }
    out.push('…');
    for token in &tokens[tail_start..] {
        match token {
            CellToken::Escape(seq) => out.push_str(seq),
            CellToken::Visible(ch) => out.push(*ch),
        }
    }
    out
}

/// niubash#741: same column-major render as [`render_list`], on the
/// packed layout — each column pads to ITS OWN widest entry. Cells
/// wider than their painted column (the capped layout's overlong
/// entries) are truncated to the column width. The unscrolled
/// (`top_row = 0`) window of [`render_list_packed_scrolled`]; kept for
/// the layout tests, which pin the full grid.
#[cfg(test)]
pub(crate) fn render_list_packed(
    values: &[&str],
    widths: &[usize],
    terminal_columns: usize,
    available_lines: u16,
) -> String {
    render_list_packed_scrolled(values, widths, terminal_columns, available_lines, 0)
}

/// niubash#829: the packed grid rendered through a scroll window.
///
/// zsh complist never re-lays the grid out to the visible height — it
/// keeps the full logical grid (`mlines` rows) and paints the window
/// `[mlbeg, mlend)` of it (`complist.c:1048 dolist`,
/// `complist.c:252 mlend = mlbeg + lines`), scrolling `mlbeg` so the
/// selected line stays on screen. The pre-#829 renderer instead
/// REFILLED the grid at `available_lines` rows when the layout was
/// deeper than the screen, which both moved every entry's cell and
/// silently dropped every entry past `columns * available_lines` —
/// the measured "highlight vanishes past index ~290 on a 29-line
/// window" of the 360-entry probe. Here `layout_rows` stays the full
/// depth; rows `[top_row, top_row + available_lines)` of the full
/// grid are painted, cells truncate against their layout column, and
/// the caller (the menu) owns scrolling `top_row` after the zsh rule.
pub(crate) fn render_list_packed_scrolled(
    values: &[&str],
    widths: &[usize],
    terminal_columns: usize,
    available_lines: u16,
    top_row: usize,
) -> String {
    if values.is_empty() {
        return String::new();
    }
    let (columns, layout_rows, col_widths) = packed_column_layout(widths, terminal_columns);
    let fields: Vec<usize> = col_widths
        .iter()
        .map(|w| (*w).max(1) + GNU_COLUMN_GUTTER)
        .collect();
    debug_assert_eq!(fields.len(), columns);
    let visible_rows = layout_rows.min(available_lines.max(1) as usize).max(1);
    let top = top_row.min(layout_rows.saturating_sub(visible_rows));
    let last_column = columns.saturating_sub(1);
    let column_of = |index: usize| (index / layout_rows.max(1)).min(last_column);
    let truncated: Vec<String> = values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            truncate_display(
                value,
                widths.get(index).copied().unwrap_or(0),
                col_widths[column_of(index)],
            )
        })
        .collect();
    let effective_widths: Vec<usize> = widths
        .iter()
        .enumerate()
        .map(|(index, width)| (*width).min(col_widths[column_of(index)]))
        .collect();
    let truncated_refs: Vec<&str> = truncated.iter().map(String::as_str).collect();
    render_grid_window(
        &truncated_refs,
        &effective_widths,
        &fields,
        layout_rows,
        top,
        visible_rows,
    )
}

/// Paint the slice `[top, top + visible)` of a `layout_rows`-deep
/// column-major grid: the window renderer zsh's `dolist` describes —
/// the index math keeps the FULL layout (`index = col * layout_rows +
/// row`), so a scrolled cell paints exactly where it lives in the
/// unscrolled grid.
fn render_grid_window(
    values: &[&str],
    widths: &[usize],
    fields: &[usize],
    layout_rows: usize,
    top: usize,
    visible: usize,
) -> String {
    let layout_rows = layout_rows.max(1);
    let end = (top + visible).min(layout_rows);
    let mut out = String::new();
    for row in top..end {
        let line = paint_grid_row(values, widths, fields, layout_rows, row);
        out.push_str(&line);
        if row + 1 < end {
            out.push_str("\r\n");
        }
    }
    out
}

/// One grid row: cells pad to their field, the line-end trailing
/// spaces are trimmed. Shared by [`render_grid`] (the GNU printed
/// list) and [`render_grid_window`] (the interactive window).
fn paint_grid_row(
    values: &[&str],
    widths: &[usize],
    fields: &[usize],
    layout_rows: usize,
    row: usize,
) -> String {
    let mut line = String::new();
    for (col, field) in fields.iter().enumerate() {
        let index = col * layout_rows + row;
        if index >= values.len() {
            continue;
        }
        let cell_width = widths.get(index).copied().unwrap_or(0);
        let pad = field.saturating_sub(cell_width).max(GNU_COLUMN_GUTTER);
        line.push_str(values[index]);
        let last_in_row = col + 1 == fields.len() || index + 1 >= values.len();
        if !last_in_row {
            for _ in 0..pad {
                line.push(' ');
            }
        }
    }
    while line.ends_with(' ') {
        line.pop();
    }
    line
}

/// Shared grid renderer for the GNU printed list: `fields[col]` is
/// column `col`'s field width (entry width + gutter). `rows` is the
/// unclipped layout depth; the emitted grid is clipped to
/// `available_lines` rows and REFILLED at that depth (the printed
/// list's pinned shape — a shallow re-fill shows the leading
/// candidates in order). The interactive grid uses
/// [`render_grid_window`] instead: it windows the full layout
/// (niubash#829, zsh `dolist`).
fn render_grid(
    values: &[&str],
    widths: &[usize],
    fields: &[usize],
    rows: usize,
    available_lines: u16,
) -> String {
    let rows = rows.min(available_lines.max(1) as usize).max(1);
    let mut out = String::new();
    for row in 0..rows {
        let line = paint_grid_row(values, widths, fields, rows, row);
        out.push_str(&line);
        if row + 1 < rows {
            // CRLF, not bare LF: reedline's painter prints `menu_string`
            // verbatim (upstream menus all emit "\r\n"); a bare '\n' drops
            // one row down without returning to column 0 on POSIX terminals
            // (the staircase), while Windows consoles coerce it — which is
            // why this only reproduced off-Windows.
            out.push_str("\r\n");
        }
    }
    out
}

impl GnuMenu {
    /// Back to factory state: inactive, no attempt anchored, no list.
    /// Pending engine events are dropped too — a deactivate must not let a
    /// pre-reset `Activate` replay on a later line.
    fn reset(&mut self) {
        self.active = false;
        self.phase = GnuPhase::Idle;
        self.anchor_buffer = None;
        self.completions = CompletionDisplay::default();
        self.events.clear();
        self.list_only_activation = false;
    }

    /// Fetch the candidates for the current line into `self.completions`.
    fn refresh_values(&mut self, editor: &mut Editor, completer: &mut dyn Completer) {
        let (input, pos) = Self::completer_query(editor);
        let (result, base_ranges) = completer.complete_with_base_ranges(&input, pos);
        if let Some(completions) = CompletionDisplay::from_result(result, &base_ranges, editor) {
            self.completions = completions;
        }
    }

    fn list_matches(&mut self) {
        self.phase = GnuPhase::Listed;
        self.active = true;
        if let Some(print) = &self.listing.transcript {
            // Don't flood the transcript past the query threshold. Keep
            // the bounded painter fallback until we can prompt for y/n.
            let count = self.completions.suggestions().len();
            if self.listing.query_items.is_none_or(|limit| count < limit) {
                print(&self.menu_string(u16::MAX, false));
                // Already printed. Release the menu so another Tab lists
                // again and Enter still submits the line.
                self.active = false;
            }
        }
    }

    /// Complete a fresh prefix or list the unchanged previous attempt.
    fn apply_activate(&mut self, editor: &mut Editor, completer: &mut dyn Completer) {
        let buffer = editor.get_buffer().to_string();
        self.refresh_values(editor, completer);
        let count = self.completions.suggestions().len();
        let unchanged = self.anchor_buffer.as_deref() == Some(buffer.as_str());

        // TAB #2/#3 semantics: the line was not touched since the last
        // attempt and the set is ambiguous — show (or keep) the printed list.
        if unchanged && count > 1 && matches!(self.phase, GnuPhase::Attempted | GnuPhase::Listed) {
            self.list_matches();
            return;
        }

        // Fresh attempt (TAB #1, or the line changed since the last one).
        match count {
            // Nothing to complete: GNU rings the bell; the list stays quiet.
            0 => self.reset(),
            // Lone candidate: complete it outright (GNU exact) — no list.
            1 => {
                self.completions.accept(0, editor, None);
                self.anchor_buffer = Some(editor.get_buffer().to_string());
                self.phase = GnuPhase::Attempted;
                self.active = false;
            }
            // Ambiguous: splice the shared prefix (no-op when the typed word
            // already is the prefix) and anchor the attempt for TAB #2.
            _ => {
                let _ = self.completions.common_prefix(editor);
                self.anchor_buffer = Some(editor.get_buffer().to_string());
                // GNU readline complete.c:470 rl_complete selects '!'
                // even when the common prefix extended the line.
                if self.listing.show_all {
                    self.list_matches();
                } else {
                    self.phase = GnuPhase::Attempted;
                    self.active = false;
                }
            }
        }
    }

    /// M-? / M-= (GNU `rl_possible_completions`): print the candidates and
    /// leave the line exactly as it was. No prefix splice, no lone-candidate
    /// accept, no point move — readline's possible-completions is a pure
    /// listing command. The phase becomes `Listed` so the painter draws the
    /// grid; the anchor is the untouched buffer, so any edit dismisses it.
    fn apply_list_only(&mut self, editor: &mut Editor, completer: &mut dyn Completer) {
        self.refresh_values(editor, completer);
        if self.completions.suggestions().is_empty() {
            // GNU rings the bell for an empty set; nothing to list.
            self.reset();
            return;
        }
        self.anchor_buffer = Some(editor.get_buffer().to_string());
        self.phase = GnuPhase::Listed;
        self.active = true;
    }

    /// Buffer edited while the list is on screen: a changed line dismisses
    /// the list (GNU's printed list belongs to the line it listed); an
    /// unchanged buffer (TAB #N's `Complete` lands here) keeps it up.
    fn apply_edit(&mut self, editor: &Editor) {
        if self.phase != GnuPhase::Listed {
            // `active` is only ever set by the Listed phase, so active-
            // without-list is desync (e.g. an Activate handle_menu_event
            // applied before its queued processing was superseded): the
            // phantom menu must release its claim on Enter/arrows.
            self.active = false;
            return;
        }
        if self.anchor_buffer.as_deref() != Some(editor.get_buffer()) {
            self.reset();
        }
    }

    /// Run every queued engine event in arrival order. Activated-at-
    /// dispatch events and the edits that trailed them in the same batch
    /// must both be seen: dropping the Activate left `active` desynced
    /// (niubash#537's phantom menu) and lost the prefix splice.
    fn drain_events(&mut self, editor: &mut Editor, completer: &mut dyn Completer) {
        while let Some(event) = self.events.pop_front() {
            match event {
                MenuEvent::Activate(_) if self.list_only_activation => {
                    self.list_only_activation = false;
                    self.apply_list_only(editor, completer);
                }
                MenuEvent::Activate(_) => self.apply_activate(editor, completer),
                MenuEvent::Edit(_) => self.apply_edit(editor),
                // Deactivate was applied by `handle_menu_event`; navigation
                // events never reach this menu (no arrow-key bindings) and must
                // not disturb the printed list if they ever do.
                _ => {}
            }
        }
    }
}

impl Menu for GnuMenu {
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
        self.handle_menu_event(&event);
        self.events.push_back(event);
    }

    fn can_quick_complete(&self) -> bool {
        false
    }

    fn can_partially_complete(
        &mut self,
        _values_updated: bool,
        editor: &mut Editor,
        completer: &mut dyn Completer,
    ) -> bool {
        // niubash#713: this hook is the engine's dispatch-time completion
        // slot — `decide_menu_completion` calls it from the `Menu` event
        // arm, BEFORE the batch's repaint. The GNU state machine runs HERE,
        // not in `update_working_details`: the engine composes the frame's
        // line strings from the editor before that paint-time hook runs, so
        // a splice deferred to it lands in the buffer after the frame was
        // already composed and only becomes visible at the NEXT keypress's
        // repaint — the one-frame-late TAB this issue reports. (The other
        // styles commit through this same hook, which is why only the GNU
        // style lagged.) The engine's own splice machinery stays off — the
        // state machine does its own accept/prefix work and the return
        // stays `false`.
        self.apply_activate(editor, completer);
        // The `Activate` this dispatch belongs to was queued by
        // `menu_event` moments earlier; it has now been applied, so drop
        // every pending `Activate` — the paint-time drain must not run the
        // same TAB twice. Queued `Edit`s keep their paint-time semantics.
        self.events
            .retain(|event| !matches!(event, MenuEvent::Activate(_)));
        self.list_only_activation = false;
        false
    }

    fn update_values(&mut self, editor: &mut Editor, completer: &mut dyn Completer) {
        // The engine's list_possible_completions calls this right after
        // queuing its `Activate`; a TAB's activation is consumed by
        // `can_partially_complete` before this hook and leaves no queued
        // `Activate` behind. Seeing one here therefore means the menu was
        // opened by M-? / M-= (or another listing call), which must not
        // splice the common prefix.
        if self
            .events
            .iter()
            .any(|event| matches!(event, MenuEvent::Activate(_)))
        {
            self.list_only_activation = true;
        }
        self.refresh_values(editor, completer);
    }

    fn reset_position(&mut self) {
        // Nothing is selectable; nothing to reset.
    }

    fn update_working_details(
        &mut self,
        editor: &mut Editor,
        completer: &mut dyn Completer,
        painter: &Painter,
    ) {
        self.terminal_columns = painter.screen_width() as usize;
        self.drain_events(editor, completer);
    }

    fn replace_in_buffer(&self, _editor: &mut Editor) {
        // No selection to accept — the GNU list is not navigable.
    }

    fn menu_required_lines(&self, terminal_columns: u16) -> u16 {
        if self.phase != GnuPhase::Listed {
            return 0;
        }
        let widths = &self.completions.display_widths;
        let (_, rows) = column_layout(
            widths.len(),
            widths.iter().copied().max().unwrap_or(0),
            self.listing.columns(terminal_columns as usize),
        );
        rows.min(u16::MAX as usize) as u16
    }

    fn menu_string(&self, available_lines: u16, _use_ansi_coloring: bool) -> String {
        if self.phase != GnuPhase::Listed {
            return String::new();
        }
        let suggestions = self.completions.suggestions();
        let values: Vec<&str> = suggestions.iter().map(Suggestion::display_value).collect();
        render_list(
            &values,
            &self.completions.display_widths,
            self.listing.columns(self.terminal_columns),
            available_lines,
        )
    }

    fn min_rows(&self) -> u16 {
        self.menu_required_lines(self.terminal_columns as u16)
    }

    fn get_values(&self) -> &[Suggestion] {
        self.completions.suggestions()
    }
}

#[cfg(test)]
#[path = "gnu_menu_tests.rs"]
mod tests;
