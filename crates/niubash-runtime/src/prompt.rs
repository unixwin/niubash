//! Prompt rendering for niubash
//!
//! Implements the `ruline::Prompt` trait using a template string
//! with substitutions: {user}, {host}, {cwd}, {symbol}.

use std::borrow::Cow;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::idle_repaint::LiveVcsCell;
use crate::prompt_segments::SegmentPromptAdapter;
use nu_ansi_term::{Color, Style};
use ruline::{
    Prompt, PromptEditMode, PromptHistorySearch, PromptHistorySearchStatus, PromptViMode,
};

/// Prompt indicators rendered by reedline after the left prompt.
///
/// Defaults preserve the historical niubash behavior: the main prompt template
/// carries the visible symbol, while multiline and history search keep their
/// original built-in text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptIndicators {
    pub default: String,
    pub emacs: String,
    pub vi_insert: String,
    pub vi_normal: String,
    pub multiline: String,
    pub history_search: String,
    pub history_search_fail: String,
}

impl Default for PromptIndicators {
    fn default() -> Self {
        Self {
            default: String::new(),
            emacs: String::new(),
            // niubash#184: a minimal, theme-neutral vi-mode indicator pair
            // (insert / normal, ASCII so the editor's width math is exact
            // on every terminal). GNU bash itself renders no vi-mode
            // indicator (readline has no mode display); the pair follows
            // the `i` / `-` convention of bash vi-mode plugins, and stays
            // quiet in emacs mode like bash. Configurable through
            // PromptIndicators (config.shell.prompt_indicators).
            vi_insert: "i ".to_string(),
            vi_normal: "- ".to_string(),
            multiline: "> ".to_string(),
            history_search: "(history search) ".to_string(),
            history_search_fail: "(history search) ".to_string(),
        }
    }
}

/// The mode indicator for a live reedline edit mode, given the vi pair.
///
/// Emacs/default render nothing (bash has no emacs-mode indicator); vi
/// visual reuses the normal indicator, like reedline's own DefaultPrompt
/// (prompt/default.rs:64 reuses DEFAULT_VI_NORMAL_PROMPT_INDICATOR for
/// Visual). Used by the continuation prompt; the template prompt keeps its
/// configurable `{mode}`-template mapping.
pub(crate) fn mode_indicator_for(mode: PromptEditMode, vi_insert: &str, vi_normal: &str) -> String {
    match mode {
        PromptEditMode::Vi(PromptViMode::Insert) => vi_insert.to_string(),
        PromptEditMode::Vi(_) => vi_normal.to_string(),
        _ => String::new(),
    }
}

/// Fixed prompt colour schema. The built-in theme stack (NIU_THEME lookup,
/// user TOML themes, bundle themes) is retired with niubash#145; external
/// themes style themselves through the bash PS1/PROMPT_COMMAND channel.
#[derive(Clone)]
struct PromptStyles {
    user: Style,
    host: Style,
    dir: Style,
    symbol: Style,
}

impl Default for PromptStyles {
    fn default() -> Self {
        Self {
            user: Style::new().bold().fg(Color::Default),
            host: Style::new().bold().fg(Color::Default),
            dir: Style::new().bold().fg(Color::Default),
            symbol: Style::new().fg(Color::Default),
        }
    }
}

/// Every input the cwd-derived template values depend on (audit item
/// A1). The prompt's cwd memo is keyed by all of them, so a memo hit
/// can never serve a value computed under different inputs.
#[derive(Clone, PartialEq, Eq)]
struct CwdMemoKey {
    cwd: Option<PathBuf>,
    /// Raw `NIU_PROMPT_CWD_STYLE` (read by `display_cwd` itself).
    style: Option<String>,
    /// Raw `HOME` / `USERPROFILE` (what `shell_home_dir` resolves
    /// from; its `dirs::home_dir()` fallback when both are unset is
    /// process-stable and needs no key component).
    home: Option<OsString>,
    userprofile: Option<OsString>,
}

struct CwdMemo {
    key: CwdMemoKey,
    /// Unpainted `display_cwd` result; painting stays per-render.
    display: String,
    /// Unpainted `display_cwd_base` result, with the caller's
    /// fall-back-to-display rule already applied.
    display_base: String,
}

/// Drop the readline prompt-ignore markers `\x01`/`\x02` from an expanded
/// prompt string. GNU readline display.c:437-463 (expand_prompt): the
/// markers (RL_PROMPT_START/END_IGNORE, emitted by decode_prompt_string
/// parse.y:6609-6622 for `\[`/`\]` when line editing is active) are
/// width-accounting delimiters only — the DISPLAYED prompt is assembled
/// without them, so the terminal never receives those bytes
/// (byte-verified WSL GNU bash 5.3.0 piped-`-i`). The editor has no
/// marker concept: it prints render_prompt_* output verbatim, so every
/// expanded string headed for an editor surface goes through here
/// (niubash#431, the wt91-allthemes F9 family). Width accounting is
/// unchanged: the markers are zero-width (unicode-width control chars)
/// and the SGR/OSC content they wrap is escape-excluded by the editor's
/// own strip_ansi math.
pub(crate) fn strip_readline_ignore_markers(value: &str) -> String {
    value
        .chars()
        .filter(|ch| *ch != '\x01' && *ch != '\x02')
        .collect()
}

/// The text an additive `PS1` wrapper put around the host-seeded GNU
/// default (niubash#1125): a Python venv `activate`
/// (`PS1="(env) ${PS1:-}"`), conda's equivalent, or VS Code shell
/// integration (`\[<OSC 633;A>\]$PS1\[<OSC 633;B>\]`). Such a wrapper
/// keeps the seeded skeleton intact, so it is not a prompt claim
/// (design §14.5): the product floor keeps rendering, between the two
/// halves, and the wrapper keeps its effect without displacing the
/// floor. Both halves are prompt-expanded once per pre-prompt pass by
/// `Shell::sync_bash_prompt_from_env` and arrive here with the readline
/// ignore markers already stripped.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FloorDecoration {
    pub(crate) prefix: String,
    pub(crate) suffix: String,
}

impl FloorDecoration {
    fn is_empty(&self) -> bool {
        self.prefix.is_empty() && self.suffix.is_empty()
    }
}

/// `left` wrapped in the floor decoration, when the face carries one.
pub(crate) fn decorate_floor_left<'a>(
    decoration: Option<&FloorDecoration>,
    left: Cow<'a, str>,
) -> Cow<'a, str> {
    match decoration {
        Some(decoration) => Cow::Owned(format!("{}{left}{}", decoration.prefix, decoration.suffix)),
        None => left,
    }
}

/// A prompt that renders the configured template with ANSI colours.
#[derive(Clone)]
pub struct NiubashPrompt {
    template: String,
    right_template: Option<String>,
    indicators: PromptIndicators,
    prompt_symbol: String,
    styles: PromptStyles,
    /// Per-pass memo for the cwd-derived template values (audit item
    /// A1), shared across the per-pass clones `Shell::prompt_for_display`
    /// hands out: reedline repaints many times within a pass, and the
    /// cwd chain costs several `canonicalize` calls that cannot change
    /// mid-pass (cwd moves only when a command runs, ending the pass).
    cwd_memo: Arc<Mutex<Option<CwdMemo>>>,
    /// The pass's PS1 wrapper text around this floor (niubash#1125).
    floor_decoration: Option<FloorDecoration>,
}

impl NiubashPrompt {
    pub fn new(template: Option<String>, right_template: Option<String>) -> Self {
        Self::new_with_symbol(
            template,
            right_template,
            PromptIndicators::default(),
            "%".to_string(),
        )
    }

    pub fn new_with_indicators(
        template: Option<String>,
        right_template: Option<String>,
        indicators: PromptIndicators,
    ) -> Self {
        Self::new_with_symbol(template, right_template, indicators, "%".to_string())
    }

    pub fn new_with_symbol(
        template: Option<String>,
        right_template: Option<String>,
        indicators: PromptIndicators,
        prompt_symbol: String,
    ) -> Self {
        let t = template.unwrap_or_else(|| "{user}@{host} {cwd} %# ".to_string());
        Self {
            template: t,
            right_template,
            indicators,
            prompt_symbol,
            styles: PromptStyles::default(),
            cwd_memo: Arc::new(Mutex::new(None)),
            floor_decoration: None,
        }
    }

    fn render_template(&self, template: &str, status_token: Option<&str>) -> String {
        let user = std::env::var("USER")
            .or_else(|_| std::env::var("USERNAME"))
            .unwrap_or_else(|_| "?".to_string());
        let host = std::env::var("HOSTNAME")
            .or_else(|_| std::env::var("COMPUTERNAME"))
            .unwrap_or_else(|_| "winhost".to_string());

        let user_s = self.styles.user.paint(&user).to_string();
        let host_s = self.styles.host.paint(&host).to_string();
        // Painted once and reused for {symbol}, {prompt_char} and %#:
        // the paint is a pure function of the symbol and its style.
        let sym_s = self.styles.symbol.paint(&self.prompt_symbol).to_string();
        let user_host_s = format!("{user_s}@{host_s}");

        let time_str = format_local_time();
        let time_str_24 = time_str.clone();
        // niubash#846: both spellings are published per prompt pass
        // by `Shell::run_precmd_hooks` from the host's measured
        // duration of the last executed line — real producers, at
        // last; before #846 neither name had a writer and this token
        // always expanded to nothing.
        let command_execution_time = std::env::var("NIU_LAST_COMMAND_DURATION")
            .or_else(|_| std::env::var("NIU_CMD_EXEC_TIME_MS"))
            .unwrap_or_default();

        // The substitution chain keeps its historical order; the one
        // change is that the cwd-derived values — the chain's only
        // file-system-backed ingredient (≈5 `canonicalize` calls
        // through display_cwd / display_cwd_base) — are computed
        // lazily, at the first step whose token is actually present in
        // the string being built, and at most once per render (audit
        // item A1). Gating on presence is output-identical: replace()
        // with an absent token is the identity, and each gate is
        // evaluated at the same chain position as the replace it
        // guards, so token text introduced by an earlier substitution
        // (a USER value containing "{cwd}", say) still expands exactly
        // as it did when the values were computed unconditionally.
        let mut rendered = template
            .replace("{time}", &time_str)
            .replace("{time_24}", &time_str_24)
            .replace("{user}", &user_s)
            .replace("{host}", &host_s)
            .replace("{user_host}", &user_host_s);
        let mut cwd_pair: Option<(String, String)> = None;
        if rendered.contains("{cwd}") || rendered.contains("{cwd_base}") {
            let (cwd, cwd_base) = self.cwd_displays(&mut cwd_pair);
            let dir_s = self.styles.dir.paint(&cwd).to_string();
            let dir_base_s = self.styles.dir.paint(&cwd_base).to_string();
            rendered = rendered
                .replace("{cwd}", &dir_s)
                .replace("{cwd_base}", &dir_base_s);
        }
        rendered = rendered
            .replace("{symbol}", &sym_s)
            .replace("{prompt_char}", &sym_s)
            .replace("{newline}", "\n")
            .replace("{command_execution_time}", &command_execution_time)
            .replace("%#", &sym_s)
            .replace("%n", &user)
            .replace("%m", &host);
        if rendered.contains("%~") {
            let (cwd, _) = self.cwd_displays(&mut cwd_pair);
            rendered = rendered.replace("%~", &cwd);
        }
        if let Some(status_token) = status_token {
            rendered = rendered.replace("{status}", status_token);
        }
        rendered
    }

    /// The (display cwd, display cwd base) pair for one render: the
    /// per-pass memo when its key still matches, computed and memoized
    /// otherwise. `local` memoizes within a single render so the {cwd}
    /// and %~ steps share one computation.
    fn cwd_displays(&self, local: &mut Option<(String, String)>) -> (String, String) {
        if let Some(pair) = local {
            return pair.clone();
        }
        let cwd_path = std::env::current_dir().ok();
        let key = CwdMemoKey {
            cwd: cwd_path.clone(),
            style: std::env::var("NIU_PROMPT_CWD_STYLE").ok(),
            home: std::env::var_os("HOME"),
            userprofile: std::env::var_os("USERPROFILE"),
        };
        if let Ok(guard) = self.cwd_memo.lock() {
            if let Some(memo) = guard.as_ref() {
                if memo.key == key {
                    let pair = (memo.display.clone(), memo.display_base.clone());
                    *local = Some(pair.clone());
                    return pair;
                }
            }
        }
        let display = cwd_path
            .as_deref()
            .map(display_cwd)
            .unwrap_or_else(|| "?".to_string());
        let display_base = cwd_path
            .as_deref()
            .and_then(display_cwd_base)
            .unwrap_or_else(|| display.clone());
        if let Ok(mut guard) = self.cwd_memo.lock() {
            *guard = Some(CwdMemo {
                key,
                display: display.clone(),
                display_base: display_base.clone(),
            });
        }
        let pair = (display, display_base);
        *local = Some(pair.clone());
        pair
    }

    fn render_prompt_template(&self, template: &str) -> String {
        // niubash#846: `NIU_LAST_STATUS` was an orphan read — no
        // writer existed anywhere, and the value always came from
        // the fallback. The one real channel is `NIU_LAST_EXIT_CODE`,
        // published per prompt pass by `Shell::run_precmd_hooks`
        // from the engine's actual last status; read exactly that.
        let last_status = std::env::var("NIU_LAST_EXIT_CODE").unwrap_or_default();
        let status_token = if last_status.is_empty() || last_status == "0" {
            String::new()
        } else {
            format!("status:{last_status} ")
        };
        self.render_template(template, Some(&status_token))
    }

    fn render_indicator_template(&self, template: &str, mode: &str) -> String {
        self.render_template(template, None).replace("{mode}", mode)
    }

    fn render_history_search_template(&self, template: &str, status: &str, term: &str) -> String {
        self.render_template(template, None)
            .replace("{status}", status)
            .replace("{term}", term)
    }
}

pub(crate) fn format_local_time() -> String {
    let (hours, mins) = local_hour_minute();
    format!("{:02}:{:02}", hours, mins)
}

#[cfg(windows)]
fn local_hour_minute() -> (u32, u32) {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;

    let mut local_time = std::mem::MaybeUninit::<SYSTEMTIME>::zeroed();
    unsafe {
        GetLocalTime(local_time.as_mut_ptr());
        let local_time = local_time.assume_init();
        (local_time.wHour as u32, local_time.wMinute as u32)
    }
}

#[cfg(not(windows))]
fn local_hour_minute() -> (u32, u32) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let secs = now % 86400;
    ((secs / 3600) as u32, ((secs % 3600) / 60) as u32)
}

fn display_cwd(path: &Path) -> String {
    let path = crate::path_utils::normalize_existing_host_path(path.to_path_buf());
    match std::env::var("NIU_PROMPT_CWD_STYLE")
        .unwrap_or_else(|_| "home".to_string())
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "full" | "absolute" => normalize_display_path(&path),
        "basename" | "short" => {
            display_cwd_base(&path).unwrap_or_else(|| normalize_display_path(&path))
        }
        _ => home_relative_display_path(&path),
    }
}

fn display_cwd_base(path: &Path) -> Option<String> {
    let path = crate::path_utils::normalize_existing_host_path(path.to_path_buf());
    if paths_equal(&path, &home_dir_for_prompt()?) {
        return Some("~".to_string());
    }
    path.file_name().and_then(|name| {
        let value = name.to_string_lossy();
        (!value.is_empty()).then(|| value.to_string())
    })
}

fn home_relative_display_path(path: &Path) -> String {
    let path = crate::path_utils::normalize_existing_host_path(path.to_path_buf());
    let Some(home) = home_dir_for_prompt() else {
        return normalize_display_path(&path);
    };
    if paths_equal(&path, &home) {
        return "~".to_string();
    }
    if let Ok(relative) = path.strip_prefix(&home) {
        let relative = normalize_display_path(relative);
        if relative.is_empty() {
            "~".to_string()
        } else {
            format!("~/{}", relative.trim_start_matches('/'))
        }
    } else {
        normalize_display_path(&path)
    }
}

fn home_dir_for_prompt() -> Option<std::path::PathBuf> {
    crate::path_utils::shell_home_dir()
}

fn normalize_display_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn paths_equal(left: &Path, right: &Path) -> bool {
    normalize_display_path(left).eq_ignore_ascii_case(&normalize_display_path(right))
}

impl Prompt for NiubashPrompt {
    fn render_prompt_left(&self) -> Cow<'_, str> {
        decorate_floor_left(
            self.floor_decoration.as_ref(),
            Cow::Owned(self.render_prompt_template(&self.template)),
        )
    }

    fn render_prompt_right(&self) -> Cow<'_, str> {
        match &self.right_template {
            Some(template) => Cow::Owned(self.render_prompt_template(template)),
            None => Cow::Borrowed(""),
        }
    }

    fn render_prompt_indicator(&self, mode: PromptEditMode) -> Cow<'_, str> {
        let (template, mode_name): (&String, Cow<'_, str>) = match mode {
            PromptEditMode::Default => (&self.indicators.default, Cow::Borrowed("default")),
            PromptEditMode::Emacs => (&self.indicators.emacs, Cow::Borrowed("emacs")),
            PromptEditMode::Vi(PromptViMode::Insert) => {
                (&self.indicators.vi_insert, Cow::Borrowed("vi_insert"))
            }
            PromptEditMode::Vi(PromptViMode::Normal) => {
                (&self.indicators.vi_normal, Cow::Borrowed("vi_normal"))
            }
            PromptEditMode::Vi(_) => (&self.indicators.vi_normal, Cow::Borrowed("vi_visual")),
            PromptEditMode::Helix(_) => (&self.indicators.default, Cow::Borrowed("helix")),
            PromptEditMode::Custom(mode) => (&self.indicators.default, Cow::Owned(mode)),
        };
        Cow::Owned(self.render_indicator_template(template, &mode_name))
    }

    fn render_prompt_multiline_indicator(&self) -> Cow<'_, str> {
        Cow::Owned(self.render_template(&self.indicators.multiline, None))
    }

    fn render_prompt_history_search_indicator(&self, search: PromptHistorySearch) -> Cow<'_, str> {
        let (template, status) = match search.status {
            PromptHistorySearchStatus::Passing => (&self.indicators.history_search, "passing"),
            PromptHistorySearchStatus::Failing => (&self.indicators.history_search_fail, "failing"),
        };
        Cow::Owned(self.render_history_search_template(template, status, &search.term))
    }

    fn get_indicator_color(&self) -> Color {
        // Theme-neutral vi-mode indicator: reedline's default paints the
        // indicator cyan; niubash's floor prompt stays uncolored (the
        // built-in theme stack is retired, niubash#145), so the "i "/"- "
        // pair renders in the terminal's default color.
        Color::Default
    }
}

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

#[cfg(test)]
#[path = "prompt_tests.rs"]
mod tests;
