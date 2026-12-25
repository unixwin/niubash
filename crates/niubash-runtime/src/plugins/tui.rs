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

#[path = "tui_render.rs"]
mod tui_render;
use tui_render::body_height;
pub use tui_render::{
    clip_line, display_width, frame_plain_text, pad_line, render, strip_ansi, Frame,
};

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

include!("tui_runtime.rs");

#[cfg(test)]
#[path = "tui_tests.rs"]
mod tests;
