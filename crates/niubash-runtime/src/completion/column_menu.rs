//! Column-style completion menu: reedline's [`ColumnarMenu`] with the niubash
//! stop rule.
//!
//! Behavior contract (owner ruling 2026-10-26; zsh/bash parity):
//!
//! * **TAB #1** splices the longest common prefix and then *stops* — the
//!   menu deactivates itself instead of lingering on the re-queried set.
//!   Typing `cd proj` and pressing TAB lands on `cd projects/` with no
//!   grid; the window where the user may just want to stop (or press Enter
//!   to run exactly what is on the line) is never skipped.
//! * **TAB #2** re-activates on the settled line and shows the grid (the
//!   children of `projects/`, the ambiguous set, …).
//! * A TAB that splices **nothing** (no common prefix beyond the typed
//!   text) leaves the menu up — the grid is the disambiguation aid there,
//!   same as before.
//!
//! This mirrors [`crate::completion::gnu_menu::GnuMenu`], whose TAB #1 also
//! deactivates itself so the next TAB routes a fresh `Activate`. The only
//! difference is the render surface: column grid here, printed transcript
//! list there.
//!
//! Implementation note: the deactivation applies **only** to the fresh
//! `Activate` path (`can_partially_complete` reached straight after a TAB
//! with no active menu). Arrow-key navigation (`MenuNext`/`MenuPrevious`),
//! `Edit` batches, and repaints clear the one-shot flag first and delegate
//! untouched, so in-menu navigation keeps working exactly as reedline
//! defines it.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use ruline::{ColumnarMenu, Completer, Editor, Menu, MenuEvent, MenuSettings, Painter, Suggestion};

/// [`ColumnarMenu`] wrapper enforcing the stop-after-splice rule.
pub struct ColumnMenu {
    inner: ColumnarMenu,
    /// Shared with the history autosuggest hinter: true while the grid is
    /// on screen. The hinter stands down instead of painting a ghost over
    /// the same word (fish parity).
    menu_open: Arc<AtomicBool>,
    /// Set by `menu_event(Activate)`, cleared by any other menu event and
    /// after the first `can_partially_complete` call. While set, a
    /// successful splice deactivates the menu.
    fresh_activation: bool,
}

impl ColumnMenu {
    pub fn new(inner: ColumnarMenu, menu_open: Arc<AtomicBool>) -> Self {
        Self {
            inner,
            menu_open,
            fresh_activation: false,
        }
    }
}

impl Menu for ColumnMenu {
    fn settings(&self) -> &MenuSettings {
        self.inner.settings()
    }

    fn name(&self) -> &str {
        self.inner.name()
    }

    fn is_active(&self) -> bool {
        self.inner.is_active()
    }

    fn set_active(&mut self, active: bool) {
        self.inner.set_active(active);
    }

    fn clear_input(&mut self) {
        self.inner.clear_input();
    }

    fn on_activate(&mut self) {
        self.inner.on_activate();
    }

    fn on_deactivate(&mut self) {
        self.inner.on_deactivate();
    }

    fn handle_menu_event(&mut self, event: &MenuEvent) {
        self.inner.handle_menu_event(event);
    }

    fn menu_event(&mut self, event: MenuEvent) {
        // Only a fresh Activate arms the one-shot stop rule; every other
        // event (navigation, edits, deactivation) disarms it so the
        // in-menu flows keep reedline's exact behavior.
        let fresh = matches!(event, MenuEvent::Activate(_));
        self.fresh_activation = fresh;
        self.menu_open.store(fresh, Ordering::Relaxed);
        self.inner.menu_event(event);
    }

    fn can_quick_complete(&self) -> bool {
        self.inner.can_quick_complete()
    }

    fn can_partially_complete(
        &mut self,
        values_updated: bool,
        editor: &mut Editor,
        completer: &mut dyn Completer,
    ) -> bool {
        let armed = self.fresh_activation;
        self.fresh_activation = false;
        let spliced = self
            .inner
            .can_partially_complete(values_updated, editor, completer);
        if armed && spliced && !self.inner.results_are_provisional() {
            // TAB #1 landed a splice: stop here (zsh/bash parity) instead
            // of lingering on the re-queried set. The next TAB re-activates
            // fresh and shows the grid. Full deactivation path, same as a
            // received `Deactivate`.
            self.menu_event(MenuEvent::Deactivate);
        }
        spliced
    }

    fn update_values(&mut self, editor: &mut Editor, completer: &mut dyn Completer) {
        self.inner.update_values(editor, completer);
    }

    fn reset_position(&mut self) {
        self.inner.reset_position();
    }

    fn update_working_details(
        &mut self,
        editor: &mut Editor,
        completer: &mut dyn Completer,
        painter: &Painter,
    ) {
        self.inner
            .update_working_details(editor, completer, painter);
    }

    fn replace_in_buffer(&self, editor: &mut Editor) {
        self.inner.replace_in_buffer(editor);
    }

    fn menu_required_lines(&self, terminal_columns: u16) -> u16 {
        self.inner.menu_required_lines(terminal_columns)
    }

    fn menu_string(&self, available_lines: u16, use_ansi_coloring: bool) -> String {
        self.inner.menu_string(available_lines, use_ansi_coloring)
    }

    fn min_rows(&self) -> u16 {
        self.inner.min_rows()
    }

    fn get_values(&self) -> &[Suggestion] {
        self.inner.get_values()
    }

    fn results_are_provisional(&self) -> bool {
        self.inner.results_are_provisional()
    }

    fn is_awaiting_first_answer(&self) -> bool {
        self.inner.is_awaiting_first_answer()
    }

    fn is_visible(&self) -> bool {
        self.inner.is_visible()
    }

    fn set_cursor_pos(&mut self, pos: (u16, u16)) {
        self.inner.set_cursor_pos(pos);
    }
}

#[cfg(test)]
#[path = "column_menu_tests.rs"]
mod column_menu_tests;
