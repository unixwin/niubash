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
