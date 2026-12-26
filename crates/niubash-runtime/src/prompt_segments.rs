//! p10k-style segment-based prompt engine
//!
//! Replaces the template-based `NiubashPrompt` with a powerlevel10k-inspired
//! segment system: ordered lists of prompt elements with foreground/background
//! colours, separated by powerline triangles (`\u{E0B0}` / `\u{E0B2}`).
//!
//! Five built-in presets (lean, classic, rainbow, pure, robbyrussell) provide
//! ready-to-use configurations. Users can also define custom element orders
//! via TOML.

use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use nu_ansi_term::{Color, Style};
use ruline::{Prompt, PromptEditMode, PromptHistorySearch, PromptHistorySearchStatus};

use crate::idle_repaint::LiveVcsCell;
use crate::prompt::{decorate_floor_left, FloorDecoration, PromptIndicators};

// ---- Segment identifiers ----

/// Identifies a single prompt segment.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SegmentId {
    Dir,
    Status,
    Time,
    PromptChar,
    OsIcon,
    Context,
    BackgroundJobs,
    CommandExecutionTime,
    Newline,
    /// Version-control segment (git). niubash#331: the oh-my-niu bundle's
    /// `[segments.git] id = "vcs"` declaration, powered by #292's renderer
    /// (`branch` / `branch*` / short SHA). The read is one bounded, isolated
    /// `git status` inside a repository and nothing at all outside one.
    Vcs,
    Custom(String),
}

impl SegmentId {
    /// Parse from a config string (case-insensitive, accepts `-` and `_`).
    pub fn from_name(s: &str) -> Option<Self> {
        let normalised: String = s
            .chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(|c| c.to_lowercase())
            .collect();
        match normalised.as_str() {
            "dir" => Some(Self::Dir),
            "status" => Some(Self::Status),
            "time" => Some(Self::Time),
            "promptchar" => Some(Self::PromptChar),
            "osicon" => Some(Self::OsIcon),
            "context" => Some(Self::Context),
            "backgroundjobs" => Some(Self::BackgroundJobs),
            "commandexecutiontime" | "cmdexectime" => Some(Self::CommandExecutionTime),
            "newline" => Some(Self::Newline),
            // The bundle segment is named `git`, the native id is `vcs`
            // (prompts/segments.toml: `[segments.git] id = "vcs"`) — accept
            // either spelling so the declaration and the presets resolve.
            "vcs" | "git" => Some(Self::Vcs),
            _ => None,
        }
    }
}

// ---- Rendered output types ----

/// A single rendered segment with colour metadata.
#[derive(Debug, Clone)]
pub struct RenderedSegment {
    pub content: String,
    pub fg: Option<Color>,
    pub bg: Option<Color>,
}

/// One logical line of the prompt (split by `Newline` segments).
#[derive(Debug, Clone)]
pub struct PromptLine {
    pub segments: Vec<RenderedSegment>,
}

// ---- Preset definition ----

/// Built-in segment prompt presets mirroring p10k themes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegmentPreset {
    Lean,
    Classic,
    Rainbow,
    Pure,
    Robbyrussell,
}

impl SegmentPreset {
    pub fn from_name(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "lean" => Some(Self::Lean),
            "classic" => Some(Self::Classic),
            "rainbow" => Some(Self::Rainbow),
            "pure" => Some(Self::Pure),
            "robbyrussell" => Some(Self::Robbyrussell),
            _ => None,
        }
    }

    pub fn names() -> &'static [&'static str] {
        &["lean", "classic", "rainbow", "pure", "robbyrussell"]
    }
}

// ---- Colour palette per preset ----

#[path = "prompt_segments_content.rs"]
mod prompt_segments_content;
#[cfg(test)]
use crate::path_utils::shell_home_dir;
#[cfg(test)]
use crate::prompt::format_local_time;
#[cfg(test)]
use prompt_segments_content::short_dir;
#[cfg(all(test, windows))]
use prompt_segments_content::vcs_segment_content;
use prompt_segments_content::{
    preset_colour, render_content, vcs_colour, DirMemoCell, SegmentColour,
};
#[cfg(test)]
use std::path::Path;

// ---- Prompt configuration ----

/// Configuration for the segment-based prompt engine.
#[derive(Debug, Clone)]
pub struct SegmentPromptConfig {
    pub left_elements: Vec<SegmentId>,
    pub right_elements: Vec<SegmentId>,
    pub separator: String,
    pub prompt_symbol: String,
    pub preset: Option<SegmentPreset>,
}

impl SegmentPromptConfig {
    /// Build from a preset with default element ordering and colour.
    pub fn from_preset(preset: SegmentPreset, prompt_symbol: &str) -> Self {
        let (left, right, separator) = match preset {
            SegmentPreset::Lean => (
                vec![SegmentId::Dir, SegmentId::Newline, SegmentId::PromptChar],
                vec![],
                " ".to_string(),
            ),
            SegmentPreset::Classic => (
                vec![SegmentId::Dir, SegmentId::Newline],
                vec![SegmentId::Status, SegmentId::Time],
                "\u{e0b0}".to_string(),
            ),
            SegmentPreset::Rainbow => (
                vec![SegmentId::Dir, SegmentId::Newline],
                vec![SegmentId::Status, SegmentId::Time],
                "\u{e0b0}".to_string(),
            ),
            SegmentPreset::Pure => (
                vec![
                    SegmentId::Context,
                    SegmentId::Dir,
                    SegmentId::CommandExecutionTime,
                    SegmentId::Newline,
                    SegmentId::PromptChar,
                ],
                vec![],
                " ".to_string(),
            ),
            SegmentPreset::Robbyrussell => (
                vec![
                    SegmentId::Context,
                    SegmentId::Dir,
                    SegmentId::Newline,
                    SegmentId::PromptChar,
                ],
                vec![],
                " ".to_string(),
            ),
        };
        Self {
            left_elements: left,
            right_elements: right,
            separator,
            prompt_symbol: prompt_symbol.to_string(),
            preset: Some(preset),
        }
    }
}

// ---- Prompt engine ----

/// The Vcs value one prompt pass stamped onto its prompt clone
/// (niubash#592, S2). `seq` is the pass's monotonic sequence number —
/// probe/debugging identity for "which pass stamped this value", never
/// a freshness input. `value` is the segment body exactly as
/// `git_prompt::branch_segment` returned it at stamp time; since
/// niubash#685 that call is a cross-pass cache read, so `None` can
/// mean a cold or stale entry whose background refresh has not landed
/// yet, as well as a computed "no segment" (outside a repository, git
/// unavailable, or the last read failed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VcsPassStamp {
    pub seq: u64,
    pub value: Option<String>,
}

/// The segment-based prompt engine.
#[derive(Debug, Clone)]
pub struct SegmentPrompt {
    config: SegmentPromptConfig,
    /// The per-pass Vcs stamp (niubash#592, S2), tri-state: `None` =
    /// unstamped (a prompt no pass has handed out — the shell's resident
    /// prompt, whose renders fall back to reading the segment cache at
    /// render time); `Some(stamp)` = stamped by
    /// `Shell::prompt_for_display` for one pass, and this clone's
    /// renders re-read `stamp.value` instead of touching the cache.
    /// The resident prompt in `Shell` is never stamped, so a stamp
    /// physically cannot outlive the pass that stamped it: the clone
    /// carrying it is dropped when the pass's read_line returns.
    vcs_stamp: Option<VcsPassStamp>,
    /// The stamp's live cell (niubash#787): created alongside the
    /// stamp when the pass's cwd is inside a worktree, and shared
    /// with the idle-repaint registry for exactly this pass. When a
    /// segment refresh lands mid-pass, the landing re-stamps the
    /// cell and the editor repaint that follows renders the landed
    /// value — renders still never touch the cache; the cell is a
    /// host-written stamp, not a render read. `None` whenever the
    /// prompt is unstamped or the pass has no worktree.
    vcs_live: Option<Arc<LiveVcsCell>>,
    /// The Dir segment's memo (audit item A2), the Vcs stamp's sibling
    /// for the one other file-system-touching segment: shared across
    /// clones and keyed by (cwd, HOME, USERPROFILE), so repaints in a
    /// pass reuse the shortened cwd instead of re-canonicalizing home
    /// per repaint.
    dir_memo: DirMemoCell,
    /// The per-pass background-job count (rubash#2859), tri-state
    /// like the Vcs stamp: `None` = unstamped (the shell's resident
    /// prompt; renders no BackgroundJobs segment); `Some(n)` =
    /// stamped by `Shell::prompt_for_display` from
    /// `Session::background_job_count()` for one pass, and this
    /// clone's renders read the stamp. The resident prompt in
    /// `Shell` is never stamped, so a stamp physically cannot
    /// outlive the pass that stamped it.
    jobs_stamp: Option<usize>,
}

impl SegmentPrompt {
    pub fn new(config: SegmentPromptConfig) -> Self {
        Self {
            config,
            vcs_stamp: None,
            vcs_live: None,
            dir_memo: Arc::new(Mutex::new(None)),
            jobs_stamp: None,
        }
    }

    /// Whether this prompt's configuration draws the Vcs segment on
    /// either side (niubash#592: the per-pass cache read only runs for
    /// prompts that can show it). The production caller is the
    /// Windows-gated stamp in `Shell::prompt_for_display`.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn config_has_vcs(&self) -> bool {
        self.config
            .left_elements
            .iter()
            .chain(self.config.right_elements.iter())
            .any(|element| *element == SegmentId::Vcs)
    }

    /// Whether this prompt's configuration draws the BackgroundJobs
    /// segment on either side (rubash#2859: the per-pass Session
    /// job-count read only runs for prompts that can show it). The
    /// production caller is the stamp in `Shell::prompt_for_display`.
    pub(crate) fn config_has_background_jobs(&self) -> bool {
        self.config
            .left_elements
            .iter()
            .chain(self.config.right_elements.iter())
            .any(|element| *element == SegmentId::BackgroundJobs)
    }

    /// Stamp this prompt (a per-pass clone) with the background-job
    /// count its pass read from the Session (rubash#2859). Called
    /// exactly once per pass by `Shell::prompt_for_display`, after
    /// the precmd hooks have run.
    pub(crate) fn stamp_jobs(&mut self, count: usize) {
        self.jobs_stamp = Some(count);
    }

    /// Stamp this prompt (a per-pass clone) with the Vcs value its pass
    /// read from the segment cache (niubash#592, S2; niubash#685).
    /// Called exactly once per pass by `Shell::prompt_for_display`,
    /// after the precmd hooks have run. `worktree` is the repository
    /// the value belongs to: when the pass runs inside one, the stamp
    /// also gets its live cell (niubash#787), so a refresh landing
    /// mid-pass can re-stamp this clone in place.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn stamp_vcs(&mut self, seq: u64, value: Option<String>, worktree: Option<PathBuf>) {
        self.vcs_live = worktree.map(|_| Arc::new(LiveVcsCell::new(value.clone())));
        self.vcs_stamp = Some(VcsPassStamp { seq, value });
    }

    /// The live Vcs cell this pass renders through, if it carries
    /// one (niubash#787): the REPL registers it with the
    /// idle-repaint registry for the pass's `read_line`.
    pub(crate) fn live_vcs_cell(&self) -> Option<Arc<LiveVcsCell>> {
        self.vcs_live.clone()
    }

    /// The stamp this prompt's renders read: the live cell's current
    /// value when the pass carries one (a mid-pass landing may have
    /// re-stamped it, niubash#787), else the value stamped at pass
    /// start. `None` stays `None` — an unstamped prompt keeps its
    /// render-time cache fallback.
    fn vcs_render_stamp(&self) -> Option<VcsPassStamp> {
        match (&self.vcs_live, &self.vcs_stamp) {
            (Some(cell), stamp) => Some(VcsPassStamp {
                seq: stamp.as_ref().map_or(0, |stamp| stamp.seq),
                value: cell.get(),
            }),
            (None, stamp) => stamp.clone(),
        }
    }

    /// The per-pass Vcs stamp, if this prompt was stamped (niubash#592).
    /// Test builds only: production renders read the stamp internally.
    #[cfg(test)]
    pub(crate) fn vcs_stamp(&self) -> Option<&VcsPassStamp> {
        self.vcs_stamp.as_ref()
    }

    /// Render the full left prompt as an ANSI-coloured string.
    pub fn render_left(&self) -> String {
        let lines = self.render_lines();
        if lines.is_empty() {
            return String::new();
        }
        if lines.len() == 1 {
            render_line(&lines[0], &self.config.separator)
        } else {
            let mut out = String::new();
            for (i, line) in lines.iter().enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                if i == 0 {
                    out.push_str(&render_multiline_first(line, &self.config.separator));
                } else if i == lines.len() - 1 {
                    out.push_str(&render_multiline_last(line, &self.config.separator));
                } else {
                    out.push_str(&render_multiline_mid(line, &self.config.separator));
                }
            }
            out
        }
    }

    /// Render the right prompt as an ANSI-coloured string.
    pub fn render_right(&self) -> String {
        if self.config.right_elements.is_empty() {
            return String::new();
        }
        let mut segments: Vec<RenderedSegment> = Vec::new();
        let stamp = self.vcs_render_stamp();
        for element in &self.config.right_elements {
            if *element == SegmentId::Newline {
                break;
            }
            if let Some(content) = render_content(
                element,
                &self.config,
                stamp.as_ref(),
                Some(&self.dir_memo),
                self.jobs_stamp,
            ) {
                let (fg, bg) = self.colour_for(element, &content);
                segments.push(RenderedSegment { content, fg, bg });
            }
        }
        if segments.is_empty() {
            return String::new();
        }
        segments
            .iter()
            .map(style_segment)
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn colour_for(&self, segment: &SegmentId, content: &str) -> SegmentColour {
        // Vcs carries its own colour contract (oh-my-niu themes'
        // `[git_clean]` cyan / `[git_dirty]` yellow), keyed off the dirty
        // star the renderer appends — see `vcs_colour`.
        if *segment == SegmentId::Vcs {
            return vcs_colour(content);
        }
        match self.config.preset {
            Some(preset) => preset_colour(preset, segment),
            // Custom element orders without a preset render unstyled; the
            // built-in theme lookup retired with niubash#145.
            None => (None, None),
        }
    }

    /// Split left_elements into `PromptLine`s, breaking at `Newline` segments.
    fn render_lines(&self) -> Vec<PromptLine> {
        let mut lines: Vec<PromptLine> = Vec::new();
        let mut current: Vec<RenderedSegment> = Vec::new();
        let stamp = self.vcs_render_stamp();

        for element in &self.config.left_elements {
            if *element == SegmentId::Newline {
                lines.push(PromptLine { segments: current });
                current = Vec::new();
                continue;
            }
            if let Some(content) = render_content(
                element,
                &self.config,
                stamp.as_ref(),
                Some(&self.dir_memo),
                self.jobs_stamp,
            ) {
                let (fg, bg) = self.colour_for(element, &content);
                current.push(RenderedSegment { content, fg, bg });
            }
        }
        if !current.is_empty() || lines.is_empty() {
            lines.push(PromptLine { segments: current });
        }
        lines
    }
}

// ---- Line rendering helpers ----

/// ANSI-style a single segment.
fn style_segment(seg: &RenderedSegment) -> String {
    let mut style = Style::new();
    if let Some(fg) = seg.fg {
        style = style.fg(fg);
    }
    if let Some(bg) = seg.bg {
        style = style.on(bg);
    }
    style.paint(&seg.content).to_string()
}

/// Render a line of segments without any multiline prefix.
fn render_line(line: &PromptLine, separator: &str) -> String {
    let mut out = String::new();
    let mut prev_bg: Option<Color> = None;
    for seg in &line.segments {
        if !out.is_empty() && prev_bg.is_some() {
            out.push_str(&render_separator(seg, prev_bg, separator));
        }
        out.push_str(&style_segment(seg));
        prev_bg = seg.bg;
    }
    out
}

/// Render the first line with `╭─` prefix.
fn render_multiline_first(line: &PromptLine, separator: &str) -> String {
    let mut out = "\u{256d}\u{2500} ".to_string();
    let mut prev_bg: Option<Color> = None;
    for seg in &line.segments {
        if prev_bg.is_some() {
            out.push_str(&render_separator(seg, prev_bg, separator));
        }
        out.push_str(&style_segment(seg));
        prev_bg = seg.bg;
    }
    out
}

/// Render a middle line with `├─` prefix.
fn render_multiline_mid(line: &PromptLine, separator: &str) -> String {
    let mut out = "\u{251c}\u{2500} ".to_string();
    let mut prev_bg: Option<Color> = None;
    for seg in &line.segments {
        if prev_bg.is_some() {
            out.push_str(&render_separator(seg, prev_bg, separator));
        }
        out.push_str(&style_segment(seg));
        prev_bg = seg.bg;
    }
    out
}

/// Render the last line with `╰─` prefix.
fn render_multiline_last(line: &PromptLine, separator: &str) -> String {
    let mut out = "\u{2570}\u{2500} ".to_string();
    let mut prev_bg: Option<Color> = None;
    for seg in &line.segments {
        if prev_bg.is_some() {
            out.push_str(&render_separator(seg, prev_bg, separator));
        }
        out.push_str(&style_segment(seg));
        prev_bg = seg.bg;
    }
    out
}

/// Render a powerline (or plain) separator between two adjacent segments.
fn render_separator(next: &RenderedSegment, prev_bg: Option<Color>, separator: &str) -> String {
    let sep_fg = next.bg.or(next.fg);
    if let (Some(pbg), Some(sfg)) = (prev_bg, sep_fg) {
        let style = Style::new().on(pbg).fg(sfg);
        style.paint(separator).to_string()
    } else {
        separator.to_string()
    }
}

// ---- reedline adapter ----

/// Wraps `SegmentPrompt` into the `ruline::Prompt` trait.
#[derive(Clone)]
pub struct SegmentPromptAdapter {
    pub inner: SegmentPrompt,
    pub indicators: PromptIndicators,
    /// The pass's PS1 wrapper text around this floor (niubash#1125).
    pub(crate) floor_decoration: Option<FloorDecoration>,
}

impl SegmentPromptAdapter {
    pub fn new(inner: SegmentPrompt) -> Self {
        Self {
            inner,
            indicators: PromptIndicators::default(),
            floor_decoration: None,
        }
    }
}

impl Prompt for SegmentPromptAdapter {
    fn render_prompt_left(&self) -> Cow<'_, str> {
        decorate_floor_left(
            self.floor_decoration.as_ref(),
            Cow::Owned(self.inner.render_left()),
        )
    }

    fn render_prompt_right(&self) -> Cow<'_, str> {
        Cow::Owned(self.inner.render_right())
    }

    fn render_prompt_indicator(&self, _mode: PromptEditMode) -> Cow<'_, str> {
        Cow::Borrowed("")
    }

    fn render_prompt_multiline_indicator(&self) -> Cow<'_, str> {
        Cow::Borrowed("\u{2570}\u{2500} ")
    }

    fn render_prompt_history_search_indicator(&self, search: PromptHistorySearch) -> Cow<'_, str> {
        let status = match search.status {
            PromptHistorySearchStatus::Passing => "passing",
            PromptHistorySearchStatus::Failing => "failing",
        };
        Cow::Owned(format!("(h-search: {} {}) ", search.term, status))
    }
}

#[cfg(test)]
#[path = "prompt_segments_tests.rs"]
mod tests;
