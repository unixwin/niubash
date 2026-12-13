//! `niu plugin tui` — the full-screen plugin manager (niubash#186).
//!
//! The lazy.nvim-shaped sibling of [`super::ui`]: same inventory, same
//! verbs, same discipline — the UI is a *view layer* and every mutation
//! goes through [`super::ui::apply_verb`], the one dispatch the CLI verbs
//! and the menu UI share. What this module adds is presentation only:
//!
//! - **M1** — crossterm alternate-buffer full screen with its own render
//!   loop (16ms tick), the [`super::ui::inventory`] sections as the list
//!   (category structure = section headers), single-key drive from one
//!   command table ([`TUI_KEYS`], the [`super::ui::UI_VERBS`] discipline:
//!   help is generated from the table so the two cannot drift), and a
//!   persistent help bar. Install/update/remove run on a worker thread;
//!   the loop never blocks on them, and the inventory is rebuilt when a
//!   job lands (the menu UI's rebuild-after-action rule).
//! - **M2** — a preview pane with a rounded border: beside the list on
//!   wide terminals, floating over it on narrow ones. Theme rows show the
//!   *live* prompt preview through the shared
//!   [`super::theme_preview::GalleryPreviews`] cache (isolated subprocess
//!   renders, sandboxed HOME, bounded timeout — the wt77 pipeline);
//!   source rows render the installed tree's README; recipe/collection
//!   rows render their index card (the static mode).
//!
//! Entering the TUI switches to the alternate screen and raw mode;
//! leaving (quit key, error, or panic unwind) restores both — the shell
//! session underneath is never touched. M3 (async task panel, fuzzy
//! search) and M4 (git status column, category tabs) are later phases of
//! #186; the `/` key and the task panel are deliberately absent here.
//!
//! The `t` key from the original #186 keymap is intentionally *unbound*:
//! it named the trust action, and the trust system was removed from the
//! product (owner red line 2026-10-28, removal PR #650) — there is no
//! trust state left to toggle. Pressing it explains exactly that.

use std::io::{IsTerminal, Write};
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use crossterm::{
    cursor,
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute, terminal,
};
use unicode_width::UnicodeWidthChar;

use super::theme_preview::GalleryPreviews;
use super::{catalog, distros, recipes, sources, ui};
use ui::{UiRow, UiRowKind, UiSection};

/// Render-loop tick (the #186 architecture fixes 16ms).
pub const TICK: Duration = Duration::from_millis(16);

/// At or above this terminal width the preview pane sits beside the list;
/// below it the preview floats over the list.
const SIDE_PANE_MIN_WIDTH: u16 = 90;

// ---------------------------------------------------------------------------
// Command table (the TUI_KEYS discipline: help is generated from this table)
// ---------------------------------------------------------------------------

/// One row of the TUI key table. `verb` is the [`ui::apply_verb`] id the
/// key dispatches for the row kinds it applies to, when it has one fixed
/// verb; context-dependent keys (Enter) describe themselves in `label`.
#[derive(Debug)]
pub struct TuiKey {
    pub key: &'static str,
    pub label: &'static str,
}

/// The single-key command table. The help bar is generated from this —
/// add a key here and the bar, the docs and the dispatch stay in step.
pub const TUI_KEYS: &[TuiKey] = &[
    TuiKey {
        key: "j/k",
        label: "move",
    },
    TuiKey {
        key: "i",
        label: "install",
    },
    TuiKey {
        key: "u",
        label: "update",
    },
    TuiKey {
        key: "x",
        label: "remove",
    },
    TuiKey {
        key: "Enter",
        label: "primary",
    },
    TuiKey {
        key: "p",
        label: "preview",
    },
    TuiKey {
        key: "q",
        label: "quit",
    },
];

/// The persistent help bar line, generated from [`TUI_KEYS`].
pub fn help_bar() -> String {
    TUI_KEYS
        .iter()
        .map(|entry| format!("{} {}", entry.key, entry.label))
        .collect::<Vec<_>>()
        .join(" · ")
}

// ---------------------------------------------------------------------------
// Model: pure state machine (no IO — the driver feeds it and executes effects)
// ---------------------------------------------------------------------------

/// What a key press asks the driver to do. The model never performs IO;
/// the driver runs verbs on a worker thread and rebuilds the inventory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TuiEffect {
    /// Nothing for the driver to do (pure model change, already applied).
    None,
    /// Leave the TUI.
    Quit,
    /// The selection moved: refresh the preview pane for the new row.
    SelectionChanged,
    /// Run one verb through [`ui::apply_verb`] (driver: worker thread).
    RunVerb { verb: &'static str, target: String },
}

/// Which static/live content the preview pane shows for the selected row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewKind {
    /// Index card / file content computed once per selection.
    Static,
    /// Live PS1 render of one theme, refreshed from the preview cache.
    LivePs1 { source_id: String, name: String },
}

/// The preview pane's content for the current selection.
#[derive(Debug, Clone)]
pub struct PreviewData {
    /// Pane title suffix: the row id (plus mode is rendered from `kind`).
    pub title: String,
    pub kind: PreviewKind,
    pub lines: Vec<String>,
}

/// One display line of the flattened list: a section header or a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FlatRef {
    Header(usize),
    Row(usize, usize),
}

/// The TUI state. All transitions go through [`TuiModel::handle_key`];
/// rendering is a pure function of the model plus terminal geometry.
pub struct TuiModel {
    sections: Vec<UiSection>,
    flat: Vec<FlatRef>,
    /// Index into `flat` of the selected row (always a `FlatRef::Row`
    /// when any row exists).
    cursor: usize,
    /// First visible flat line (the driver/render keeps it cursor-true).
    scroll: usize,
    pub preview_visible: bool,
    pub preview: Option<PreviewData>,
    /// Last action outcome or hint (status line, below the list).
    pub status: Option<String>,
    /// Label of the verb currently running on the worker thread.
    pub busy: Option<String>,
    /// Armed destructive confirmation: the target id a second `x` removes.
    confirm_remove: Option<String>,
    /// Monotonic tick count (spinner animation; the driver advances it).
    pub tick: u64,
    pub quit: bool,
}

impl TuiModel {
    pub fn new(sections: Vec<UiSection>) -> Self {
        let mut model = TuiModel {
            sections,
            flat: Vec::new(),
            cursor: 0,
            scroll: 0,
            preview_visible: true,
            preview: None,
            status: None,
            busy: None,
            confirm_remove: None,
            tick: 0,
            quit: false,
        };
        model.rebuild_flat(None);
        model
    }

    /// Replace the inventory (after a job lands, the view shows live
    /// state). The selection follows the previously selected row id when
    /// it still exists, and clamps into range when it does not.
    pub fn set_sections(&mut self, sections: Vec<UiSection>) {
        let keep = self.selected_row().map(|row| row.id.clone());
        self.sections = sections;
        self.rebuild_flat(keep.as_deref());
    }

    fn rebuild_flat(&mut self, keep_id: Option<&str>) {
        self.flat = Vec::new();
        for (section_index, section) in self.sections.iter().enumerate() {
            self.flat.push(FlatRef::Header(section_index));
            for row_index in 0..section.rows.len() {
                self.flat.push(FlatRef::Row(section_index, row_index));
            }
        }
        self.cursor = self
            .flat
            .iter()
            .position(|entry| matches!(entry, FlatRef::Row(..)))
            .unwrap_or(0);
        if let Some(id) = keep_id {
            if let Some(position) = self.flat.iter().position(|entry| match entry {
                FlatRef::Row(section, row) => self.sections[*section].rows[*row].id == id,
                FlatRef::Header(_) => false,
            }) {
                self.cursor = position;
            }
        }
        self.scroll = 0;
    }

    /// The currently selected row, if the inventory has any.
    pub fn selected_row(&self) -> Option<&UiRow> {
        match self.flat.get(self.cursor) {
            Some(FlatRef::Row(section, row)) => self.sections.get(*section)?.rows.get(*row),
            _ => None,
        }
    }

    /// Whether the selected row lives in the global-verbs pseudo section.
    fn selected_is_global(&self) -> bool {
        match self.flat.get(self.cursor) {
            Some(FlatRef::Row(section, _)) => self.sections.get(*section).is_some_and(|s| s.global),
            _ => false,
        }
    }

    fn row_positions(&self) -> Vec<usize> {
        self.flat
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| matches!(entry, FlatRef::Row(..)).then_some(index))
            .collect()
    }

    /// Move the selection by `delta` selectable rows (headers skipped,
    /// clamped at both ends).
    fn move_by(&mut self, delta: isize) {
        let positions = self.row_positions();
        if positions.is_empty() {
            return;
        }
        let rank = positions
            .iter()
            .position(|position| *position == self.cursor)
            .unwrap_or(0);
        let next = (rank as isize + delta).clamp(0, positions.len() as isize - 1) as usize;
        self.cursor = positions[next];
    }

    fn move_to_rank(&mut self, rank: usize) {
        let positions = self.row_positions();
        if let Some(position) = positions.get(rank) {
            self.cursor = *position;
        }
    }

    /// Keep `scroll` such that the cursor line is inside the viewport of
    /// `viewport_rows` flat lines. When scrolling up lands on a section's
    /// first row, the section header scrolls in with it: the header is
    /// that row's context line, and the reset view (`rebuild_flat`,
    /// scroll 0 with the selection on the first row) shows it — the
    /// scrolled-up view of the same selection must match.
    pub fn ensure_visible(&mut self, viewport_rows: usize) {
        if viewport_rows == 0 {
            return;
        }
        if self.cursor < self.scroll {
            self.scroll = if matches!(self.flat.get(self.cursor), Some(FlatRef::Row(_, 0))) {
                self.cursor.saturating_sub(1)
            } else {
                self.cursor
            };
        } else if self.cursor >= self.scroll + viewport_rows {
            self.scroll = self.cursor + 1 - viewport_rows;
        }
        let max_scroll = self.flat.len().saturating_sub(viewport_rows);
        if self.scroll > max_scroll {
            self.scroll = max_scroll;
        }
    }

    /// The verb the given key dispatches for the selected row, if any.
    /// `(verb, needs_confirm)` — removal confirms first, everything else
    /// runs immediately. Pure table work, shared by dispatch and tests.
    fn verb_for_key(&self, key: char) -> Option<(&'static str, bool)> {
        let row = self.selected_row()?;
        if self.selected_is_global() {
            return match key {
                'u' | '\n' => Some(("sync", false)),
                _ => None,
            };
        }
        match (&row.kind, key) {
            (
                UiRowKind::Recipe {
                    installable: true, ..
                },
                'i',
            ) => Some(("add", false)),
            (
                UiRowKind::Recipe {
                    installable: true, ..
                },
                '\n',
            ) => Some(("add", false)),
            (UiRowKind::Source { .. }, 'u') => Some(("update", false)),
            (UiRowKind::Source { .. }, '\n') => Some(("update", false)),
            (UiRowKind::Source { .. }, 'x') => Some(("remove-source", true)),
            (UiRowKind::Theme { .. }, '\n') => Some(("enable", false)),
            // Disabling a theme is its reversible "remove": no confirm.
            (UiRowKind::Theme { .. }, 'x') => Some(("disable", false)),
            (UiRowKind::Collection { .. }, 'i') => Some(("apply", false)),
            (UiRowKind::Collection { .. }, '\n') => Some(("apply", false)),
            _ => None,
        }
    }

    fn hint_for_key(&self, key: char) -> String {
        let Some(row) = self.selected_row() else {
            return "nothing to act on — the inventory is empty".into();
        };
        match (&row.kind, key) {
            (
                UiRowKind::Recipe {
                    installable: false, ..
                },
                'i' | '\n',
            ) => format!(
                "'{}' has no install driver — `niu plugin add {}` prints the package-manager route",
                row.id, row.id
            ),
            (UiRowKind::Recipe { .. }, 'u') => {
                format!("'{}' is not installed yet — press i to install", row.id)
            }
            (UiRowKind::Recipe { .. }, 'x') => {
                format!("'{}' is not installed — nothing to remove", row.id)
            }
            (UiRowKind::Source { .. }, 'i') => format!("'{}' is already installed", row.id),
            (UiRowKind::Theme { .. }, 'i') => {
                format!(
                    "themes activate, they do not install — Enter enables '{}'",
                    row.id
                )
            }
            (UiRowKind::Theme { .. }, 'u') => {
                "themes update with their source — select the source row and press u".into()
            }
            (UiRowKind::Collection { .. }, 'u' | 'x') => {
                "collections only apply — Enter installs every member".into()
            }
            _ => format!("that key does not apply to '{}'", row.id),
        }
    }

    /// One key press. `viewport_rows` is the list viewport height in flat
    /// lines (page moves and scroll maintenance need it).
    pub fn handle_key(&mut self, key: KeyEvent, viewport_rows: usize) -> TuiEffect {
        // Key-release events (Windows terminals report them) never act.
        if key.kind == KeyEventKind::Release {
            return TuiEffect::None;
        }
        if self.quit {
            return TuiEffect::None;
        }
        // Ctrl-C always leaves, busy or not (the worker is detached; its
        // verb keeps the same semantics as the CLI call it mirrors).
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
            return TuiEffect::Quit;
        }
        let before = self.cursor;
        let mut effect = TuiEffect::None;
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => {
                self.quit = true;
                return TuiEffect::Quit;
            }
            KeyCode::Char('j') | KeyCode::Down => self.move_by(1),
            KeyCode::Char('k') | KeyCode::Up => self.move_by(-1),
            KeyCode::PageDown => self.move_by(viewport_rows.max(1) as isize),
            KeyCode::PageUp => self.move_by(-(viewport_rows.max(1) as isize)),
            KeyCode::Char('g') | KeyCode::Home => self.move_to_rank(0),
            KeyCode::Char('G') | KeyCode::End => {
                let last = self.row_positions().len().saturating_sub(1);
                self.move_to_rank(last);
            }
            KeyCode::Char('p') => {
                self.preview_visible = !self.preview_visible;
                if self.preview_visible {
                    effect = TuiEffect::SelectionChanged;
                }
            }
            KeyCode::Char('t') => {
                self.status = Some(
                    "t is unbound: the trust system was removed from the product \
                     (2026-10-28) — there is no trust state to toggle"
                        .into(),
                );
            }
            KeyCode::Char('/') => {
                self.status = Some("fuzzy search arrives with M3 of #186".into());
            }
            KeyCode::Enter => return self.dispatch('\n', viewport_rows),
            KeyCode::Char(c @ ('i' | 'u' | 'x')) => return self.dispatch(c, viewport_rows),
            _ => {}
        }
        if self.cursor != before {
            self.confirm_remove = None;
            self.ensure_visible(viewport_rows);
            return TuiEffect::SelectionChanged;
        }
        effect
    }

    /// Action keys: resolve the verb for the selected row and either run
    /// it, arm its confirmation, or explain why it does not apply.
    fn dispatch(&mut self, key: char, viewport_rows: usize) -> TuiEffect {
        let Some(row) = self.selected_row().cloned() else {
            self.status = Some("nothing to act on — the inventory is empty".into());
            return TuiEffect::None;
        };
        if self.busy.is_some() {
            self.status = Some(format!(
                "busy: {} — wait for it to land before the next verb",
                self.busy.as_deref().unwrap_or_default()
            ));
            return TuiEffect::None;
        }
        let Some((verb, needs_confirm)) = self.verb_for_key(key) else {
            self.status = Some(self.hint_for_key(key));
            return TuiEffect::None;
        };
        if needs_confirm && self.confirm_remove.as_deref() != Some(row.id.as_str()) {
            self.confirm_remove = Some(row.id.clone());
            self.status = Some(format!(
                "remove '{}' — its tree and registry record are deleted. Press x again to confirm, any move to cancel",
                row.id
            ));
            return TuiEffect::None;
        }
        self.confirm_remove = None;
        let _ = viewport_rows;
        self.busy = Some(format!("{verb} {}", row.id));
        TuiEffect::RunVerb {
            verb,
            target: row.id.clone(),
        }
    }

    /// The worker thread landed: record the outcome; the driver rebuilds
    /// the inventory right after this (rebuild-after-action discipline).
    pub fn job_finished(&mut self, result: Result<String, String>) {
        self.busy = None;
        self.status = Some(match result {
            Ok(summary) => summary,
            Err(error) => format!("failed: {error}"),
        });
    }

    /// The text the status line shows: armed confirmation first, then the
    /// running job, then the last outcome/hint.
    pub fn status_line(&self) -> Option<String> {
        if self.confirm_remove.is_some() {
            return self.status.clone();
        }
        if let Some(busy) = &self.busy {
            return Some(format!("working: {busy} …"));
        }
        self.status.clone()
    }
}

// ---------------------------------------------------------------------------
// Rendering: pure functions of model + geometry. A frame is a grid of styled
// spans; the terminal writer translates spans to SGR, tests project them to
// plain text. Width math is unicode-width based and ANSI-aware (live preview
// lines carry the rendered prompt's color codes).
// ---------------------------------------------------------------------------

/// Span style vocabulary of the TUI frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Plain,
    Dim,
    Bold,
    Accent,
    Good,
    Bad,
    Warn,
    Border,
    /// The selected list row (reverse video in the terminal writer).
    CursorRow,
    /// Verbatim terminal bytes (live PS1 lines keep their own colors).
    RawAnsi,
}

/// One styled run of text inside a frame line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub style: Style,
}

impl Span {
    fn new(text: impl Into<String>, style: Style) -> Self {
        Span {
            text: text.into(),
            style,
        }
    }
}

/// A rendered frame: exactly `height` lines, each a span list whose total
/// display width is at most `width`.
pub type Frame = Vec<Vec<Span>>;

/// Display width of a string, ignoring ANSI CSI sequences.
pub fn display_width(text: &str) -> usize {
    let mut width = 0;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // CSI: ESC [ … final byte in @..~ — the sequence is invisible.
            if chars.clone().next() == Some('[') {
                chars.next();
                for next in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&next) {
                        break;
                    }
                }
                continue;
            }
            continue;
        }
        width += UnicodeWidthChar::width(c).unwrap_or(0);
    }
    width
}

/// Remove ANSI CSI sequences (plain-text projection for tests/logs).
pub fn strip_ansi(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.clone().next() == Some('[') {
                chars.next();
                for next in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&next) {
                        break;
                    }
                }
                continue;
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// Clip a string to at most `width` display columns. ANSI sequences are
/// never split; when an ANSI-bearing string is clipped, a reset is
/// appended so the color cannot bleed into the next span.
pub fn clip_line(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if display_width(text) <= width {
        return text.to_string();
    }
    let budget = width.saturating_sub(1); // room for the ellipsis
    let mut out = String::new();
    let mut used = 0;
    let mut has_ansi = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            has_ansi = true;
            out.push(c);
            out.push(chars.next().expect("peeked"));
            for next in chars.by_ref() {
                out.push(next);
                if ('\u{40}'..='\u{7e}').contains(&next) {
                    break;
                }
            }
            continue;
        }
        let w = UnicodeWidthChar::width(c).unwrap_or(0);
        if used + w > budget {
            break;
        }
        used += w;
        out.push(c);
    }
    out.push('\u{2026}');
    if has_ansi {
        out.push_str("\u{1b}[0m");
    }
    out
}

/// Pad a string with spaces to exactly `width` display columns (clipping
/// first when it is longer).
pub fn pad_line(text: &str, width: usize) -> String {
    let clipped = clip_line(text, width);
    let missing = width.saturating_sub(display_width(&clipped));
    format!("{clipped}{}", " ".repeat(missing))
}

/// Split one logical line into frame lines of at most `width` columns
/// (preview bodies wrap; list rows clip instead).
fn wrap_line(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![String::new()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut used = 0;
    for word in text.split_inclusive(' ') {
        let word_width = display_width(word);
        if used + word_width > width && used > 0 {
            lines.push(std::mem::take(&mut current));
            used = 0;
        }
        if word_width > width {
            // A single word longer than the pane: hard-clip it.
            if !current.is_empty() {
                lines.push(std::mem::take(&mut current));
            }
            lines.push(clip_line(word.trim_end(), width));
            used = 0;
            continue;
        }
        current.push_str(word);
        used += word_width;
    }
    lines.push(current.trim_end().to_string());
    lines
}

const SPINNER: &[char] = &[
    '\u{280b}', '\u{2819}', '\u{2839}', '\u{2838}', '\u{283c}', '\u{2834}', '\u{2826}', '\u{2827}',
    '\u{2807}', '\u{280f}',
];

/// Body height in lines for a terminal of `height` rows (title + status +
/// help take three).
fn body_height(height: u16) -> usize {
    (height as usize).saturating_sub(3).max(1)
}

/// Render the whole frame for a terminal of `width`x`height`.
pub fn render(model: &TuiModel, width: u16, height: u16) -> Frame {
    let width = width as usize;
    let height = height as usize;
    if width < 40 || height < 10 {
        let mut frame = vec![Vec::new(); height];
        if height > 0 && width > 0 {
            frame[0] = vec![Span::new(
                pad_line("terminal too small for the plugin TUI (need 40x10)", width),
                Style::Warn,
            )];
        }
        return frame;
    }
    let mut frame: Frame = Vec::with_capacity(height);
    frame.push(title_line(model, width));
    let body = body_height(height as u16);
    let list_lines = render_list(model, width, body);
    if model.preview_visible && model.preview.is_some() {
        if width as u16 >= SIDE_PANE_MIN_WIDTH {
            let list_width = (width * 55 / 100).max(40);
            let pane_width = width - list_width - 1;
            let pane = render_pane(model.preview.as_ref(), pane_width, body);
            for (index, list_line) in list_lines.into_iter().enumerate() {
                let mut composed = spans_to_width(list_line, list_width, Style::Plain);
                composed.push(Span::new(" ", Style::Plain));
                composed.extend(pane[index].clone());
                frame.push(composed);
            }
        } else {
            // Narrow terminal: the list renders full-width and the preview
            // floats over its center.
            let mut lines = list_lines;
            let pane_width = (width * 86 / 100).max(30);
            let pane_height = (body * 70 / 100).max(5).min(body);
            let pane = render_pane(model.preview.as_ref(), pane_width, pane_height);
            let top = (body - pane_height) / 2;
            let left = (width - pane_width) / 2;
            for (offset, pane_line) in pane.into_iter().enumerate() {
                let target = &mut lines[top + offset];
                let mut composed = spans_to_width(target.clone(), left, Style::Plain);
                composed.extend(pane_line);
                *target = composed;
            }
            frame.extend(lines);
        }
    } else {
        frame.extend(list_lines);
    }
    frame.push(status_line_render(model, width));
    frame.push(help_line(width));
    frame.truncate(height);
    while frame.len() < height {
        frame.push(Vec::new());
    }
    frame
}

/// Clip/pad a span list to exactly `width` display columns, preserving
/// styles span by span (the text of each span is clipped ANSI-aware).
/// Padding takes `fill`'s style — the cursor row pads in reverse video
/// so the selection band runs the full row width.
fn spans_to_width(spans: Vec<Span>, width: usize, fill: Style) -> Vec<Span> {
    let mut out = Vec::new();
    let mut used = 0;
    for span in spans {
        if used >= width {
            break;
        }
        let span_width = display_width(&span.text);
        if used + span_width <= width {
            used += span_width;
            out.push(span);
        } else {
            let clipped = clip_line(&span.text, width - used);
            used += display_width(&clipped);
            out.push(Span {
                text: clipped,
                style: span.style,
            });
        }
    }
    if used < width {
        out.push(Span::new(" ".repeat(width - used), fill));
    }
    out
}

fn title_line(model: &TuiModel, width: usize) -> Vec<Span> {
    let installed = model
        .sections
        .iter()
        .flat_map(|section| &section.rows)
        .filter(|row| matches!(row.kind, UiRowKind::Source { .. }))
        .count();
    let total: usize = model
        .sections
        .iter()
        .map(|section| section.rows.len())
        .sum();
    let mut text = format!(
        " niu plugin tui \u{2014} {} rows, {} sources installed ",
        total, installed
    );
    if let Some(busy) = &model.busy {
        let spinner = SPINNER[(model.tick as usize / 4) % SPINNER.len()];
        text.push_str(&format!(" \u{00b7} {spinner} {busy}"));
    }
    vec![Span::new(pad_line(&text, width), Style::Bold)]
}

fn render_list(model: &TuiModel, width: usize, body: usize) -> Vec<Vec<Span>> {
    let mut lines = Vec::with_capacity(body);
    let start = model.scroll.min(model.flat.len());
    for flat_index in start..(start + body).min(model.flat.len()) {
        match model.flat[flat_index] {
            FlatRef::Header(section) => {
                let section_ref = &model.sections[section];
                let text = format!(
                    "\u{25b8} {} ({})",
                    section_ref.title,
                    section_ref.rows.len()
                );
                lines.push(vec![Span::new(
                    pad_line(&text, width),
                    if section_ref.global {
                        Style::Dim
                    } else {
                        Style::Accent
                    },
                )]);
            }
            FlatRef::Row(section, row) => {
                let row_ref = &model.sections[section].rows[row];
                let selected = flat_index == model.cursor;
                let marker = if selected { "\u{276f}" } else { " " };
                let mark_style = match row_ref.state.as_str() {
                    "ready" | "active" => Style::Good,
                    "missing" => Style::Bad,
                    _ => Style::Dim,
                };
                let text_style = if selected {
                    Style::CursorRow
                } else {
                    Style::Plain
                };
                let mut spans = vec![
                    Span::new(format!("{marker} "), text_style),
                    Span::new(
                        format!("[{}] ", row_ref.state),
                        if selected {
                            Style::CursorRow
                        } else {
                            mark_style
                        },
                    ),
                    Span::new(format!("{} \u{2014} ", row_ref.id), text_style),
                    Span::new(
                        row_ref.hint.clone(),
                        if selected {
                            Style::CursorRow
                        } else {
                            Style::Dim
                        },
                    ),
                ];
                if selected {
                    // One style for the whole row keeps reverse video whole.
                    for span in &mut spans {
                        span.style = Style::CursorRow;
                    }
                }
                let fill = if selected {
                    Style::CursorRow
                } else {
                    Style::Plain
                };
                lines.push(spans_to_width(spans, width, fill));
            }
        }
    }
    while lines.len() < body {
        lines.push(Vec::new());
    }
    lines
}

/// The preview pane: rounded border, mode in the top border, body wrapped
/// to the inner width. Exactly `height` lines of `width` columns.
fn render_pane(preview: Option<&PreviewData>, width: usize, height: usize) -> Vec<Vec<Span>> {
    let mut lines = Vec::with_capacity(height);
    if width < 8 || height < 3 {
        return vec![Vec::new(); height];
    }
    let (title, body_lines): (String, Vec<String>) = match preview {
        Some(data) => {
            let mode = match &data.kind {
                PreviewKind::Static => "README",
                PreviewKind::LivePs1 { .. } => "LIVE PS1",
            };
            (
                format!(" Preview \u{2014} {} \u{00b7} {} ", mode, data.title),
                data.lines.clone(),
            )
        }
        None => (" Preview ".to_string(), vec!["(no selection)".into()]),
    };
    let inner = width - 2;
    let title_text = clip_line(&title, inner.saturating_sub(1));
    let dashes = inner.saturating_sub(display_width(&title_text) + 1);
    lines.push(vec![
        Span::new("\u{256d}\u{2500}", Style::Border),
        Span::new(title_text, Style::Border),
        Span::new("\u{2500}".repeat(dashes), Style::Border),
        Span::new("\u{256e}", Style::Border),
    ]);
    let inner_height = height - 2;
    let mut wrapped: Vec<String> = Vec::new();
    for line in &body_lines {
        if line.is_empty() {
            wrapped.push(String::new());
        } else {
            wrapped.extend(wrap_line(line, inner - 1));
        }
    }
    for index in 0..inner_height {
        let text = wrapped.get(index).cloned().unwrap_or_default();
        let is_live = matches!(
            preview.map(|data| &data.kind),
            Some(PreviewKind::LivePs1 { .. })
        );
        // Only lines actually carrying escape bytes go verbatim; plain
        // and blank lines of a live pane render as ordinary spans.
        let span_style = if is_live && text.contains('\u{1b}') {
            Style::RawAnsi
        } else {
            Style::Plain
        };
        lines.push(vec![
            Span::new("\u{2502} ", Style::Border),
            Span::new(pad_line(&text, inner - 1), span_style),
            Span::new("\u{2502}", Style::Border),
        ]);
    }
    lines.push(vec![Span::new(
        format!("\u{2570}{}\u{256f}", "\u{2500}".repeat(inner)),
        Style::Border,
    )]);
    lines
}

fn status_line_render(model: &TuiModel, width: usize) -> Vec<Span> {
    match model.status_line() {
        Some(text) => {
            let style = if model.confirm_remove.is_some() {
                Style::Warn
            } else if model.busy.is_some() {
                Style::Accent
            } else {
                Style::Dim
            };
            vec![Span::new(pad_line(&format!(" {text}"), width), style)]
        }
        None => vec![Span::new(" ".repeat(width), Style::Plain)],
    }
}

fn help_line(width: usize) -> Vec<Span> {
    vec![Span::new(
        pad_line(&format!(" {}", help_bar()), width),
        Style::Dim,
    )]
}

/// Plain-text projection of a frame (what snapshot tests compare and what
/// a log of the screen would show): styles dropped, ANSI stripped.
pub fn frame_plain_text(frame: &Frame) -> Vec<String> {
    frame
        .iter()
        .map(|line| {
            line.iter()
                .map(|span| strip_ansi(&span.text))
                .collect::<String>()
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Preview content: static cards + README (pure builders over data the
// driver fetches), live theme lines from the shared GalleryPreviews cache.
// ---------------------------------------------------------------------------

/// README candidates at a source tree root, in preference order.
const README_NAMES: &[&str] = &[
    "README.md",
    "README",
    "readme.md",
    "Readme.md",
    "README.txt",
];

/// Read a tree's README (first candidate that exists), capped so a huge
/// file cannot flood the pane model; the pane wraps/clips at render.
pub fn readme_lines(tree: &Path) -> Option<Vec<String>> {
    for name in README_NAMES {
        let path = tree.join(name);
        if let Ok(text) = std::fs::read_to_string(&path) {
            return Some(
                text.lines()
                    .take(200)
                    .map(|line| line.trim_end().to_string())
                    .collect(),
            );
        }
    }
    None
}

/// Static preview for a source row: the registry facts, then the tree's
/// README when one is on disk (the M2 static mode). Falls back to the
/// facts alone for missing trees and README-less trees.
pub fn source_card_lines(
    record: &sources::SourceRecord,
    readme: Option<Vec<String>>,
) -> Vec<String> {
    let mut lines = vec![
        format!("source: {}", record.id),
        format!("origin: {}", record.url),
        format!(
            "version: {} \u{00b7} ref: {}",
            record.version, record.ref_name
        ),
        format!("license: {}", record.license),
        format!("installed: {}", record.installed_at),
        String::new(),
    ];
    match readme {
        Some(readme) if !readme.is_empty() => {
            lines.push("\u{2500}\u{2500} README \u{2500}\u{2500}".into());
            lines.extend(readme);
        }
        _ => lines.push("(no README in the installed tree)".into()),
    }
    lines
}

/// Static preview for a recipe row: its index card, with the curated
/// catalog origin when the id is one of the curated managers.
pub fn recipe_card_lines(
    recipe: &recipes::Recipe,
    curated: Option<&catalog::CatalogEntry>,
) -> Vec<String> {
    let mut lines = vec![
        format!("recipe: {}", recipe.id),
        format!("category: {}", recipe.category.as_str()),
        recipe.summary.clone(),
        String::new(),
        format!("license: {}", recipe.license),
        format!("info: {}", recipe.url),
    ];
    if let Some(entry) = curated {
        lines.push(format!("curated origin: {}", entry.origin));
    }
    match &recipe.driver {
        Some(_) => lines.push("driver: git clone on `i` / Enter".into()),
        None => lines
            .push("driver: none \u{2014} `niu plugin add` prints the package-manager route".into()),
    }
    if let Some(manager) = &recipe.manager {
        lines.push(format!("rides on source: {manager}"));
    }
    lines
}

/// Static preview for a collection row: description plus its members.
pub fn collection_card_lines(collection: &distros::Collection, origin_label: &str) -> Vec<String> {
    let mut lines = vec![
        format!("collection: {} ({origin_label})", collection.name),
        collection.description.clone(),
        String::new(),
        format!("{} recipes:", collection.entry.len()),
    ];
    for entry in collection.entry.iter().take(16) {
        lines.push(format!("  - {}", entry.recipe));
    }
    if collection.entry.len() > 16 {
        lines.push(format!(
            "  \u{2026} and {} more",
            collection.entry.len() - 16
        ));
    }
    lines
}

/// Compute the preview for the model's current selection. Called by the
/// driver when the selection changes (and after inventory rebuilds);
/// live rows start from whatever the shared cache already holds.
fn compute_preview(model: &TuiModel, previews: &GalleryPreviews) -> Option<PreviewData> {
    let row = model.selected_row()?;
    if model.selected_is_global() {
        return Some(PreviewData {
            title: row.id.clone(),
            kind: PreviewKind::Static,
            lines: vec![
                format!("global verb: {}", row.id),
                row.hint.clone(),
                String::new(),
                "u or Enter runs it across every installed source.".into(),
            ],
        });
    }
    match &row.kind {
        UiRowKind::Theme { source_id } => Some(PreviewData {
            title: row.id.clone(),
            kind: PreviewKind::LivePs1 {
                source_id: source_id.clone(),
                name: row.id.clone(),
            },
            lines: previews.lines_for(source_id, &row.id, Duration::ZERO),
        }),
        UiRowKind::Source { .. } => {
            let record = sources::read_source_registry()
                .into_iter()
                .find(|record| record.id == row.id);
            let lines = match &record {
                Some(record) => {
                    let readme = if record.path.is_dir() {
                        readme_lines(&record.path)
                    } else {
                        None
                    };
                    source_card_lines(record, readme)
                }
                None => vec![format!("source '{}' is not in the registry", row.id)],
            };
            Some(PreviewData {
                title: row.id.clone(),
                kind: PreviewKind::Static,
                lines,
            })
        }
        UiRowKind::Recipe { .. } => {
            let lines = match recipes::recipes().iter().find(|recipe| recipe.id == row.id) {
                Some(recipe) => {
                    let curated = catalog::catalog_entry(&row.id);
                    recipe_card_lines(recipe, curated.as_ref())
                }
                None => vec![format!("recipe '{}' is not in the index", row.id)],
            };
            Some(PreviewData {
                title: row.id.clone(),
                kind: PreviewKind::Static,
                lines,
            })
        }
        UiRowKind::Collection { .. } => {
            let listing = distros::collections()
                .into_iter()
                .find(|listing| listing.collection.name == row.id);
            let lines = match &listing {
                Some(listing) => collection_card_lines(
                    &listing.collection,
                    match listing.origin {
                        distros::CollectionOrigin::Builtin => "built-in",
                        distros::CollectionOrigin::Imported { .. } => "imported",
                    },
                ),
                None => vec![format!("collection '{}' is not listed", row.id)],
            };
            Some(PreviewData {
                title: row.id.clone(),
                kind: PreviewKind::Static,
                lines,
            })
        }
    }
}

/// Prefetch live previews for the selected theme and the next theme row
/// after it, so arrow-key browsing finds renders already warm (the
/// wizard's neighbor-prefetch discipline, niubash#170).
fn prefetch_neighbors(model: &TuiModel, previews: &GalleryPreviews) {
    let Some(row) = model.selected_row() else {
        return;
    };
    let UiRowKind::Theme { source_id } = &row.kind else {
        return;
    };
    previews.prefetch(source_id, &row.id);
    // The next theme row in inventory order: browsing down finds it warm.
    let themes: Vec<(&str, &str)> = model
        .sections
        .iter()
        .flat_map(|section| &section.rows)
        .filter_map(|row| match &row.kind {
            UiRowKind::Theme { source_id } => Some((source_id.as_str(), row.id.as_str())),
            _ => None,
        })
        .collect();
    if let Some(index) = themes.iter().position(|(_, name)| *name == row.id) {
        if let Some((next_source, next_name)) = themes.get(index + 1) {
            previews.prefetch(next_source, next_name);
        }
    }
}

// ---------------------------------------------------------------------------
// Terminal guard + frame writer (the driver's terminal surface)
// ---------------------------------------------------------------------------

/// One terminal-mode step of entering or leaving the TUI. The sequences
/// are data so a test can prove every enter step has its inverse in the
/// exit sequence, in reverse order — the restoration contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TermStep {
    EnableRawMode,
    DisableRawMode,
    EnterAlternateScreen,
    LeaveAlternateScreen,
    HideCursor,
    ShowCursor,
}

pub fn enter_steps() -> Vec<TermStep> {
    vec![
        TermStep::EnableRawMode,
        TermStep::EnterAlternateScreen,
        TermStep::HideCursor,
    ]
}

pub fn exit_steps() -> Vec<TermStep> {
    vec![
        TermStep::ShowCursor,
        TermStep::LeaveAlternateScreen,
        TermStep::DisableRawMode,
    ]
}

fn apply_step(stdout: &mut impl Write, step: TermStep) -> std::io::Result<()> {
    match step {
        TermStep::EnableRawMode => terminal::enable_raw_mode(),
        TermStep::DisableRawMode => terminal::disable_raw_mode(),
        TermStep::EnterAlternateScreen => execute!(stdout, terminal::EnterAlternateScreen),
        TermStep::LeaveAlternateScreen => execute!(stdout, terminal::LeaveAlternateScreen),
        TermStep::HideCursor => execute!(stdout, cursor::Hide),
        TermStep::ShowCursor => execute!(stdout, cursor::Show),
    }
}

/// RAII terminal restoration: entering the TUI applies [`enter_steps`];
/// dropping the guard (quit, error return, or panic unwind) applies
/// [`exit_steps`], so the alternate screen and raw mode can never leak
/// into the shell session that resumes underneath.
pub struct TerminalGuard {
    stdout: std::io::Stdout,
}

impl TerminalGuard {
    pub fn enter() -> std::io::Result<Self> {
        let mut guard = TerminalGuard {
            stdout: std::io::stdout(),
        };
        for step in enter_steps() {
            apply_step(&mut guard.stdout, step)?;
        }
        guard.stdout.flush()?;
        Ok(guard)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        for step in exit_steps() {
            let _ = apply_step(&mut self.stdout, step);
        }
        let _ = self.stdout.flush();
    }
}

fn sgr_open(style: Style) -> &'static str {
    match style {
        Style::Plain => "\u{1b}[0m",
        Style::Dim => "\u{1b}[2m",
        Style::Bold => "\u{1b}[1m",
        Style::Accent => "\u{1b}[1;36m",
        Style::Good => "\u{1b}[32m",
        Style::Bad => "\u{1b}[31m",
        Style::Warn => "\u{1b}[33m",
        Style::Border => "\u{1b}[36m",
        Style::CursorRow => "\u{1b}[7;1m",
        Style::RawAnsi => "",
    }
}

/// Paint one frame: cursor home, then each line's spans with their SGR,
/// clearing whatever a longer previous frame left behind.
fn paint(stdout: &mut impl Write, frame: &Frame) -> std::io::Result<()> {
    let mut out = String::new();
    out.push_str("\u{1b}[H");
    for (index, line) in frame.iter().enumerate() {
        if index > 0 {
            out.push_str("\r\n");
        }
        out.push_str("\u{1b}[2K");
        let mut current = Style::Plain;
        for span in line {
            if span.style != current {
                if span.style == Style::RawAnsi {
                    out.push_str("\u{1b}[0m");
                } else {
                    out.push_str(sgr_open(span.style));
                }
                current = span.style;
            }
            out.push_str(&span.text);
            if span.style == Style::RawAnsi {
                current = Style::Plain;
            }
        }
        out.push_str("\u{1b}[0m");
    }
    stdout.write_all(out.as_bytes())?;
    stdout.flush()
}

// ---------------------------------------------------------------------------
// Driver: `niu plugin tui`
// ---------------------------------------------------------------------------

/// Full-screen plugin manager entry. Refuses non-terminal stdio the same
/// way [`ui::run_ui`] does (health-style: name the object and the
/// alternative), then runs the render loop until the quit key.
pub fn run_tui() -> anyhow::Result<()> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        let forms: Vec<&str> = ui::UI_VERBS.iter().map(|entry| entry.cli).collect();
        anyhow::bail!(
            "niu plugin tui needs an interactive terminal; \
             the menu form is `niu plugin ui`, and the same verbs exist on the CLI: {}",
            forms.join(" · ")
        );
    }
    let guard = TerminalGuard::enter()?;
    let result = event_loop();
    drop(guard);
    result
}

fn event_loop() -> anyhow::Result<()> {
    let mut model = TuiModel::new(ui::inventory());
    let previews = GalleryPreviews::new();
    model.preview = compute_preview(&model, &previews);
    prefetch_neighbors(&model, &previews);
    let (job_tx, job_rx) = mpsc::channel::<Result<String, String>>();
    let mut stdout = std::io::stdout();
    // niubash#852: a queried 0 dimension is not a size — resolve it
    // through the guarded fallback instead of `unwrap_or`, which
    // only covered a failed query.
    let (mut width, mut height) = crate::terminal::sane_terminal_size(terminal::size().ok());
    let mut dirty = true;

    loop {
        // Jobs land between ticks: record the outcome, rebuild the
        // inventory (live state), refresh the preview.
        while let Ok(result) = job_rx.try_recv() {
            model.job_finished(result);
            model.set_sections(ui::inventory());
            model.preview = compute_preview(&model, &previews);
            prefetch_neighbors(&model, &previews);
            dirty = true;
        }
        // A live preview still rendering repaints when its render lands.
        if let Some(preview) = &model.preview {
            if let PreviewKind::LivePs1 { source_id, name } = &preview.kind {
                let lines = previews.lines_for(source_id, name, Duration::ZERO);
                if lines != preview.lines {
                    model.preview = Some(PreviewData {
                        title: preview.title.clone(),
                        kind: preview.kind.clone(),
                        lines,
                    });
                    dirty = true;
                }
            }
        }
        if dirty {
            model.ensure_visible(body_height(height));
            let frame = render(&model, width, height);
            paint(&mut stdout, &frame)?;
            dirty = false;
        }
        if event::poll(TICK)? {
            match event::read()? {
                Event::Key(key) => {
                    let viewport = body_height(height);
                    match model.handle_key(key, viewport) {
                        TuiEffect::Quit => return Ok(()),
                        TuiEffect::SelectionChanged => {
                            model.preview = compute_preview(&model, &previews);
                            prefetch_neighbors(&model, &previews);
                            dirty = true;
                        }
                        TuiEffect::RunVerb { verb, target } => {
                            let tx = job_tx.clone();
                            std::thread::spawn(move || {
                                let result = ui::apply_verb(verb, &target)
                                    .map_err(|error| error.to_string());
                                let _ = tx.send(result);
                            });
                            dirty = true;
                        }
                        TuiEffect::None => {
                            dirty = true;
                        }
                    }
                }
                Event::Resize(new_width, new_height) => {
                    // niubash#852: a resize may also report a zero
                    // dimension mid-reconfigure; guard it the same way.
                    (width, height) =
                        crate::terminal::sane_terminal_size(Some((new_width, new_height)));
                    dirty = true;
                }
                _ => {}
            }
        }
        model.tick = model.tick.wrapping_add(1);
        if model.busy.is_some() {
            dirty = true; // spinner animation while a verb runs
        }
    }
}

// ---------------------------------------------------------------------------
// Pins (niubash#186): the model, key table, dispatch and renderer are pure,
// so M1/M2 behavior is pinned headlessly here. The ConPTY golden faces
// (real alternate-buffer entry/exit on Windows Terminal/conhost) are
// CI-verified — this module's terminal surface is the guard step pairs
// pinned below plus the driver's terminal check in run_tui.
// ---------------------------------------------------------------------------

#[cfg(test)]
#[path = "tui_tests.rs"]
mod tests;
