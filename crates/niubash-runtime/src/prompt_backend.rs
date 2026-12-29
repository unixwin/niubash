// Prompt backend enum selector and `reedline::Prompt` forwarding.
// Included from `prompt.rs` (niubash#894 split).

/// Backend selector for the prompt: legacy template engine or new segment engine.
#[derive(Clone)]
pub enum PromptBackend {
    Template(NiubashPrompt),
    Segments(SegmentPromptAdapter),
    Bash(BashPrompt),
}

impl PromptBackend {
    /// The floor decoration this face renders around its left prompt
    /// (niubash#1125); `None` on an undecorated floor and on a claimed
    /// PS1 face.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn floor_decoration(&self) -> Option<&FloorDecoration> {
        match self {
            PromptBackend::Template(prompt) => prompt.floor_decoration.as_ref(),
            PromptBackend::Segments(adapter) => adapter.floor_decoration.as_ref(),
            PromptBackend::Bash(prompt) => prompt.floor_decoration.as_ref(),
        }
    }

    /// Set the floor decoration this face renders around its left prompt
    /// (niubash#1125); `None` or an empty decoration clears it. Only floor
    /// faces are decorated: a claimed PS1 is rebuilt as a fresh
    /// `BashPrompt` every pass, which starts without one.
    pub(crate) fn set_floor_decoration(&mut self, decoration: Option<FloorDecoration>) {
        let decoration = decoration.filter(|decoration| !decoration.is_empty());
        match self {
            PromptBackend::Template(prompt) => prompt.floor_decoration = decoration,
            PromptBackend::Segments(adapter) => adapter.floor_decoration = decoration,
            PromptBackend::Bash(prompt) => prompt.floor_decoration = decoration,
        }
    }

    /// The live Vcs cell this pass's prompt renders through, if its
    /// face carries one (niubash#787): the stamped Segments face and
    /// the gitbash factory face do; a template prompt has no Vcs
    /// surface and a claimed PS1 is never re-stamped. The REPL
    /// registers the cell with the idle-repaint registry for the
    /// pass's `read_line`.
    pub(crate) fn live_vcs_cell(&self) -> Option<Arc<LiveVcsCell>> {
        match self {
            PromptBackend::Template(_) => None,
            PromptBackend::Segments(adapter) => adapter.inner.live_vcs_cell(),
            PromptBackend::Bash(prompt) => prompt.live_vcs_cell(),
        }
    }

    /// The vi-mode indicator strings a continuation read should carry.
    ///
    /// Only the template backend carries configured indicators; the segment
    /// and claimed-PS1 (Bash) backends render no indicator of their own
    /// (segments presets own their look; a claimed PS1 means the user's
    /// theme owns the prompt slot — GNU bash likewise ships no built-in
    /// indicator, vi-mode plugins add their own into PS1), so those use the
    /// default pair.
    pub(crate) fn vi_indicators(&self) -> (String, String) {
        match self {
            PromptBackend::Template(prompt) => (
                prompt.indicators.vi_insert.clone(),
                prompt.indicators.vi_normal.clone(),
            ),
            PromptBackend::Segments(_) | PromptBackend::Bash(_) => {
                let defaults = PromptIndicators::default();
                (defaults.vi_insert, defaults.vi_normal)
            }
        }
    }
}

impl Prompt for PromptBackend {
    fn render_prompt_left(&self) -> Cow<'_, str> {
        match self {
            PromptBackend::Template(p) => p.render_prompt_left(),
            PromptBackend::Segments(p) => p.render_prompt_left(),
            PromptBackend::Bash(p) => p.render_prompt_left(),
        }
    }

    fn render_prompt_right(&self) -> Cow<'_, str> {
        match self {
            PromptBackend::Template(p) => p.render_prompt_right(),
            PromptBackend::Segments(p) => p.render_prompt_right(),
            PromptBackend::Bash(p) => p.render_prompt_right(),
        }
    }

    fn render_prompt_indicator(&self, mode: PromptEditMode) -> Cow<'_, str> {
        match self {
            PromptBackend::Template(p) => p.render_prompt_indicator(mode),
            PromptBackend::Segments(p) => p.render_prompt_indicator(mode),
            PromptBackend::Bash(p) => p.render_prompt_indicator(mode),
        }
    }

    fn render_prompt_multiline_indicator(&self) -> Cow<'_, str> {
        match self {
            PromptBackend::Template(p) => p.render_prompt_multiline_indicator(),
            PromptBackend::Segments(p) => p.render_prompt_multiline_indicator(),
            PromptBackend::Bash(p) => p.render_prompt_multiline_indicator(),
        }
    }

    fn render_prompt_history_search_indicator(&self, search: PromptHistorySearch) -> Cow<'_, str> {
        match self {
            PromptBackend::Template(p) => p.render_prompt_history_search_indicator(search),
            PromptBackend::Segments(p) => p.render_prompt_history_search_indicator(search),
            PromptBackend::Bash(p) => p.render_prompt_history_search_indicator(search),
        }
    }

    fn get_indicator_color(&self) -> Color {
        // Must reach the backend: the editor renders through this enum, and
        // the default would paint the vi indicator in reedline's cyan even
        // though every backend wants the theme-neutral terminal default
        // (niubash#184).
        match self {
            PromptBackend::Template(p) => p.get_indicator_color(),
            PromptBackend::Segments(_) | PromptBackend::Bash(_) => Color::Default,
        }
    }
}
