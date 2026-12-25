// `BashPrompt` and foreign Git Bash PS1 detection extracted from `prompt.rs` (Refs #894).

/// Bash-compatible prompt values rendered from PS1/PS2 after the shell has run
/// public Bash prompt hooks such as PROMPT_COMMAND.
///
/// The rendered PS1 may carry the theme's own right-align cursor surgery
/// (`CSI 500 C` + `CSI n D`, oh-my-bash/bash-it powerline-multiline). The
/// line editor walks the prompt as a linear text run and strips ANSI, so the
/// surgery bytes detach its last-line visible width and row count from the
/// real render and the editing cursor lands away from the input line
/// (niubash#169). `BashPrompt::new` therefore splits the surgery at the
/// channel ([`crate::prompt_right_align::split_right_align`]): the aligned
/// tail is served through `render_prompt_right`, which the editor positions
/// from the tail's own escape-excluded visible width.
#[derive(Clone)]
pub struct BashPrompt {
    left: String,
    right: Option<String>,
    right_on_last_line: bool,
    multiline: String,
    /// The gitbash factory face's live Vcs channel (niubash#787).
    /// Only the factory-built prompt carries one — a claimed PS1
    /// never does: its git content, if any, is the theme's own
    /// business. When a segment refresh lands mid-pass, the landing
    /// re-stamps the cell and the next render rebuilds the prompt
    /// from the landed value instead of serving the stale bake.
    live: Option<LiveBashVcs>,
    /// The pass's PS1 wrapper text around the gitbash factory floor
    /// (niubash#1125). A claimed PS1 never carries one: the claim's own
    /// text already holds whatever it wraps.
    floor_decoration: Option<FloorDecoration>,
}

/// The gitbash factory face's rebuild closure (niubash#787):
/// re-renders the full (pre-split) prompt from a segment value.
type SegmentRebuild = Arc<dyn Fn(&Option<String>) -> String + Send + Sync>;

/// The prompt pieces one rebuild produces — (left, right,
/// right-on-last-line).
type RebuiltPieces = (String, Option<String>, bool);

/// The live Vcs state of a factory `BashPrompt` (niubash#787):
/// the shared segment cell, the segment value the baked strings
/// were built from, and the rebuild of the full prompt from a
/// segment value. The rebuild result is memoized so the left,
/// right and last-line renders of one repaint stay consistent.
#[derive(Clone)]
struct LiveBashVcs {
    cell: Arc<LiveVcsCell>,
    baked_segment: Arc<Mutex<Option<String>>>,
    rebuild: SegmentRebuild,
    rebuilt: Arc<Mutex<Option<RebuiltPieces>>>,
}

impl BashPrompt {
    pub fn new(left: String, multiline: String) -> Self {
        // niubash#431: a `set -o emacs`/`set -o vi` session (themes set
        // both) turns on the engine's `\[`/`\]` -> \x01/\x02 emission, and
        // the raw bytes leaked to ConPTY and broke strict VT parsers (the
        // wt91-allthemes F9 family). Strip them once here — the channel
        // boundary every editor-rendered surface (left, right-align tail,
        // multiline/PS2 indicator) is built from — instead of per render
        // site; see `strip_readline_ignore_markers`. PS0 is a DIFFERENT
        // channel and keeps its markers: GNU writes the decoded string
        // straight to stderr without a readline pass (eval.c:164-176
        // fprintf; byte-verified: PS0='\[\e[31mPRE\]' puts literal \x01
        // \x1b [31m PRE \x01 \x1b [0m \x02 on stderr).
        let left = strip_readline_ignore_markers(&left);
        let multiline = strip_readline_ignore_markers(&multiline);
        let columns = crate::terminal::terminal_columns();
        let split = crate::prompt_right_align::split_right_align(&left, columns);
        Self {
            left: split.left,
            right: split.right,
            right_on_last_line: split.right_on_last_line,
            // PS2 (the continuation indicator) passes through untouched:
            // real themes do not right-align it, and a dropped tail would
            // have no editor surface to render on.
            multiline,
            live: None,
            floor_decoration: None,
        }
    }

    /// Attach the live Vcs channel of the gitbash factory face
    /// (niubash#787): `baked_segment` is the segment value the
    /// strings just built already carry, and `rebuild` re-renders
    /// the full (pre-split) left prompt from a landed segment value.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn with_live_vcs(
        mut self,
        cell: Arc<LiveVcsCell>,
        baked_segment: Option<String>,
        rebuild: SegmentRebuild,
    ) -> Self {
        self.live = Some(LiveBashVcs {
            cell,
            baked_segment: Arc::new(Mutex::new(baked_segment)),
            rebuild,
            rebuilt: Arc::new(Mutex::new(None)),
        });
        self
    }

    /// The live Vcs cell this prompt renders through, if it carries
    /// the factory channel (niubash#787).
    pub(crate) fn live_vcs_cell(&self) -> Option<Arc<LiveVcsCell>> {
        self.live.as_ref().map(|live| live.cell.clone())
    }

    /// The prompt pieces rebuilt from the live cell's current
    /// segment value, when a landing has moved it past the baked
    /// strings; `None` when the bake is current (the common case —
    /// one lock and a string compare per render).
    fn refreshed(&self) -> Option<RebuiltPieces> {
        let live = self.live.as_ref()?;
        let current = live.cell.get();
        {
            let baked = live
                .baked_segment
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if *baked == current {
                return live
                    .rebuilt
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone();
            }
        }
        let fresh = BashPrompt::new((live.rebuild)(&current), self.multiline.clone());
        let pieces = (fresh.left, fresh.right, fresh.right_on_last_line);
        *live
            .baked_segment
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = current;
        *live
            .rebuilt
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(pieces.clone());
        Some(pieces)
    }
}

impl Prompt for BashPrompt {
    fn render_prompt_left(&self) -> Cow<'_, str> {
        let left = match self.refreshed() {
            Some((left, _, _)) => Cow::Owned(left),
            None => Cow::Borrowed(self.left.as_str()),
        };
        decorate_floor_left(self.floor_decoration.as_ref(), left)
    }

    fn render_prompt_right(&self) -> Cow<'_, str> {
        match self.refreshed() {
            Some((_, right, _)) => Cow::Owned(right.unwrap_or_default()),
            None => match &self.right {
                Some(right) => Cow::Borrowed(right),
                None => Cow::Borrowed(""),
            },
        }
    }

    fn right_prompt_on_last_line(&self) -> bool {
        match self.refreshed() {
            Some((_, _, on_last_line)) => on_last_line,
            None => self.right_on_last_line,
        }
    }

    fn render_prompt_indicator(&self, mode: PromptEditMode) -> Cow<'_, str> {
        // The Git Bash skeleton has no vi indicator (Git Bash does not
        // either), but `set -o vi` sessions must not lose niubash#184's
        // editing-mode surface when the factory default switches to this
        // prompt — render the same live strings the template floor uses.
        Cow::Owned(mode_indicator_for(mode, "i", "- "))
    }

    fn render_prompt_multiline_indicator(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.multiline)
    }

    fn render_prompt_history_search_indicator(&self, _search: PromptHistorySearch) -> Cow<'_, str> {
        Cow::Borrowed("(history search) ")
    }
}

/// Whether a PS1 value carries Git Bash (MSYS2) session machinery that has no
/// meaning inside this shell (unixwin/niubash#117).
///
/// Git for Windows exports its interactive-session PS1 into every child
/// process. That value references machinery which only exists inside the Git
/// Bash session that rendered it: the `__git_ps1` function from git-prompt.sh
/// (loaded only into interactive Git Bash), the `$MSYSTEM`/`$TITLEPREFIX`
/// session variables, and the OSC-title prefix bracket pair in Git Bash's
/// default skeleton. Adopting it here means expanding `__git_ps1` on every
/// prompt render (a "command not found" error line per prompt) and replacing
/// the niubash theme with the foreign session's shape.
///
/// This is a class check over that machinery, deliberately NOT applied to
/// later PS1 values: the caller gates it by provenance (only the value
/// inherited from the process environment is eligible for discarding), so a
/// PS1 the user sets in their own startup rc keeps full effect.
pub(crate) fn is_foreign_git_bash_ps1(value: &str) -> bool {
    const GIT_BASH_SESSION_MARKERS: &[&str] = &[
        // git-prompt.sh function, only defined inside interactive Git Bash
        "__git_ps1",
        // Git Bash default PS1 skeleton: bash-bracketed OSC title prefix
        r"\[\e]0;",
        r"\[\033]0;",
        // Git Bash session variables ($MSYSTEM renders "MINGW64"/"MSYS")
        "$MSYSTEM",
        "${MSYSTEM}",
        "$TITLEPREFIX",
        "${TITLEPREFIX}",
    ];
    GIT_BASH_SESSION_MARKERS
        .iter()
        .any(|marker| value.contains(marker))
}
