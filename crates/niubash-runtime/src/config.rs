//! Runtime configuration defaults and their single sources of truth.
//!
//! Since 1.5.0 niubash has no `config.toml`. Every setting resolves from
//! exactly one place:
//!
//! * GNU-shaped knobs live in readline/rc: `bind`/`set`/`shopt` lines in
//!   `~/.niubashrc`, or `$INPUTRC` / `~/.inputrc`.
//! * niu-proprietary knobs live in `NIU_*` environment variables, normally
//!   exported from the rc.
//!
//! [`migrate_legacy_config`] is the one-time bridge for a pre-1.5.0
//! `~/.niubash/config.toml`; nothing on the runtime path reads that file.

use std::collections::HashMap;
use std::path::PathBuf;

use crate::completion::CompletionBehavior;
use crate::path_utils::shell_home_dir;

use crate::prompt::PromptIndicators;

/// Shell configuration defaults used by the runtime.
#[derive(Debug, Clone, Default)]
pub struct ShellConfig {
    /// Prompt indicator symbol (e.g. "%", "\$", "\u276f", "\u3bb")
    pub prompt_symbol: String,
    /// Prompt template (e.g. "{user}@{host} {cwd} {symbol}")
    pub prompt_format: Option<String>,
    /// Optional right-side prompt template.
    pub right_prompt_format: Option<String>,
    /// Optional mode-specific prompt indicators.
    pub prompt_indicators: PromptIndicators,
    /// Prompt backend: "template" (legacy) or "segments" (p10k-style).
    pub prompt_style: Option<String>,
    /// Segment preset: "lean" | "classic" | "rainbow" | "pure" | "robbyrussell".
    pub segment_preset: Option<String>,
    /// Custom left-prompt segment order (overrides preset).
    pub left_prompt_elements: Option<Vec<String>>,
    /// Custom right-prompt segment order (overrides preset).
    pub right_prompt_elements: Option<Vec<String>>,
}

/// Hook script lists, shared by reference (niubash#596): the prompt loop
/// used to deep-clone a whole hook vector on every prompt only to satisfy
/// the borrow checker (`run_hook_scripts` needs `&mut self`), even though
/// hook lists are fixed at construction time and never mutated afterwards.
/// `Rc<[String]>` keeps the snapshot semantics (a hook script cannot change
/// the list mid-run) while making the per-prompt take O(1).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HookConfig {
    pub precmd: std::rc::Rc<[String]>,
    pub preexec: std::rc::Rc<[String]>,
    pub chpwd: std::rc::Rc<[String]>,
    pub postcmd: std::rc::Rc<[String]>,
    pub zshaddhistory: std::rc::Rc<[String]>,
    pub zshexit: std::rc::Rc<[String]>,
    pub greeting: std::rc::Rc<[String]>,
    pub title: std::rc::Rc<[String]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EditorMode {
    #[default]
    Emacs,
    Vi,
}

impl EditorMode {
    /// Parse readline's `editing-mode` value (the engine normalizes it to
    /// lowercase before storing it).
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "emacs" => Some(Self::Emacs),
            "vi" => Some(Self::Vi),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Emacs => "emacs",
            Self::Vi => "vi",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct EditorConfig {
    pub edit_mode: EditorMode,
}

/// History configuration. There is deliberately no per-session sharing
/// mode anymore (niubash#572): the retired `NIU_HISTORY_MODE`
/// shared/session/private switch was a GNU-less invention whose documented
/// behaviors did not match the implementation. History has exactly one
/// semantics, GNU's (niubash#773): a session reads its history file once
/// at startup and works from its own in-memory list; other sessions'
/// lines reach it only through the explicit `history -n`/`-r` verbs,
/// and its own lines reach the file at `history -a`/`-w` or at exit
/// (bashhist.c: load_history, maybe_append_history,
/// maybe_save_shell_history).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryConfig {
    pub path: Option<PathBuf>,
    pub max_size: usize,
    pub ignore_space_prefixed: bool,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            path: None,
            max_size: 10000,
            ignore_space_prefixed: false,
        }
    }
}

/// Completion menu display style.
///
/// The default is [`CompletionStyle::Column`] (owner ruling 2026-10-14,
/// superseding the 2026-10-12 Gnu flip after the owner used it live): TAB
/// shows the candidates immediately as a multi-per-row grid — the look of
/// GNU's printed listing without the two-TAB dance (a first TAB that
/// completes nothing and stays silent read as "dead" at the prompt).
/// [`CompletionStyle::Gnu`] remains available as the literal GNU readline
/// behavior (`NIU_COMPLETION_STYLE=gnu`), and the Ide popup as `ide`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CompletionStyle {
    /// GNU readline literal: first TAB completes the common prefix (a lone
    /// candidate completes outright); an ambiguous second TAB lists the
    /// candidates columnar and repaints the prompt.
    Gnu,
    /// Multi-column popup with descriptions (VS Code style).
    Ide,
    /// Multi-column grid (like zsh `compinit`). The default: every TAB
    /// shows the candidates at once, several per row — the GNU listing
    /// look without the silent first TAB.
    #[default]
    Column,
    /// Vertical list with descriptions (like fish).
    List,
    /// Insert first match directly, Tab cycles (like bash `menu-complete`).
    Inline,
}

impl CompletionStyle {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "gnu" | "readline" => Some(Self::Gnu),
            "ide" | "smart" | "popup" => Some(Self::Ide),
            "column" | "col" | "grid" => Some(Self::Column),
            "list" | "vertical" => Some(Self::List),
            "inline" | "cycle" | "menu" => Some(Self::Inline),
            _ => None,
        }
    }

    /// The canonical spelling used by env values and every display surface
    /// (`niu doctor`, `niu config`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gnu => "gnu",
            Self::Ide => "ide",
            Self::Column => "column",
            Self::List => "list",
            Self::Inline => "inline",
        }
    }
}

/// How TAB completion interacts with the line while candidates are on
/// display (niubash#631): the *interaction* axis, orthogonal to
/// [`CompletionStyle`], which is the *presentation* axis.
///
/// The default is [`CompletionInteraction::Select`] (owner ruling
/// niubash#742, superseding the 2026-10-28 cycle pick): TAB #1 puts
/// the first candidate into the line and opens the candidate grid
/// with it highlighted (niubash#778); later TABs / Shift-TABs and
/// Down / Up cycle the highlight; Enter accepts the highlighted
/// candidate and closes the menu without running (niubash#821 — a
/// second Enter submits); Esc rolls the line back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CompletionInteraction {
    /// zsh menu-completion form: TAB cycles candidates into the line.
    Cycle,
    /// TAB completes the common prefix / opens the presentation menu,
    /// Enter confirms the pick, and Esc keeps what was inserted.
    Insert,
    /// zsh menu-select form (niubash#742): TAB #1 splices the first
    /// candidate and highlights it in the grid, later TABs / Shift-TABs
    /// and Down / Up cycle down the set; Esc rolls the line back.
    #[default]
    Select,
}

impl CompletionInteraction {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "cycle" => Some(Self::Cycle),
            "insert" => Some(Self::Insert),
            "select" => Some(Self::Select),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cycle => "cycle",
            Self::Insert => "insert",
            Self::Select => "select",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuConfig {
    pub completion_page_size: usize,
    pub history_page_size: usize,
    pub max_entry_lines: u16,
    pub completion_style: CompletionStyle,
    pub completion_interaction: CompletionInteraction,
}

impl Default for MenuConfig {
    fn default() -> Self {
        Self {
            completion_page_size: 10,
            history_page_size: 10,
            max_entry_lines: 5,
            completion_style: CompletionStyle::default(),
            completion_interaction: CompletionInteraction::default(),
        }
    }
}

impl MenuConfig {
    pub fn with_env_overrides(mut self) -> Self {
        self.completion_style = resolve_completion_style().0;
        self.completion_interaction = resolve_completion_interaction().0;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeWidgetConfig {
    pub enabled: bool,
    pub presets: Vec<String>,
    pub import_bindkeys: bool,
}

impl Default for NativeWidgetConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            presets: Vec::new(),
            import_bindkeys: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeWidgetBinding {
    pub widget: String,
    pub function: Option<String>,
    pub key: Option<String>,
    pub keymap: Option<String>,
    pub source_file: Option<PathBuf>,
    pub line: Option<usize>,
    pub origin: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutosuggestConfig {
    pub enabled: bool,
    pub strategies: Vec<String>,
    pub highlight_style: String,
    pub buffer_max_size: Option<usize>,
}

impl Default for AutosuggestConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            strategies: vec!["history".to_string()],
            highlight_style: "fg=8".to_string(),
            buffer_max_size: None,
        }
    }
}

impl AutosuggestConfig {
    pub fn with_env_overrides(mut self) -> Self {
        if let Ok(value) = std::env::var("NIU_AUTOSUGGEST_STRATEGY") {
            let strategies = parse_autosuggest_strategy_value(&value);
            if !strategies.is_empty() {
                self.strategies = strategies;
            }
        }
        if let Ok(value) = std::env::var("NIU_AUTOSUGGEST_HIGHLIGHT_STYLE") {
            if !value.trim().is_empty() {
                self.highlight_style = value;
            }
        }
        if let Ok(value) = std::env::var("NIU_AUTOSUGGEST_BUFFER_MAX_SIZE") {
            match value.trim().parse::<usize>() {
                Ok(max_size) => self.buffer_max_size = Some(max_size),
                Err(err) => log::warn!(
                    "Invalid NIU_AUTOSUGGEST_BUFFER_MAX_SIZE '{}': {}",
                    value,
                    err
                ),
            }
        }
        self
    }

    pub fn history_strategy_enabled(&self) -> bool {
        self.enabled
            && self
                .strategies
                .iter()
                .any(|strategy| strategy.eq_ignore_ascii_case("history"))
    }
}

fn parse_autosuggest_strategy_value(value: &str) -> Vec<String> {
    value
        .trim()
        .trim_start_matches('(')
        .trim_end_matches(')')
        .split(|ch: char| ch.is_whitespace() || ch == ',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| {
            part.trim_matches('"')
                .trim_matches('\'')
                .to_ascii_lowercase()
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxHighlightConfig {
    pub enabled: bool,
    pub highlighters: Vec<String>,
    pub max_length: Option<usize>,
    pub styles: HashMap<String, String>,
}

impl Default for SyntaxHighlightConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            highlighters: vec!["main".to_string()],
            max_length: None,
            styles: HashMap::new(),
        }
    }
}

impl SyntaxHighlightConfig {
    pub fn with_env_overrides(mut self) -> Self {
        if let Ok(value) = std::env::var("NIU_HIGHLIGHT_HIGHLIGHTERS") {
            let highlighters = parse_arrayish_value(&value);
            if !highlighters.is_empty() {
                self.highlighters = highlighters;
            }
        }
        if let Ok(value) = std::env::var("NIU_HIGHLIGHT_MAXLENGTH") {
            match value.trim().parse::<usize>() {
                Ok(max_length) => self.max_length = Some(max_length),
                Err(err) => log::warn!("Invalid NIU_HIGHLIGHT_MAXLENGTH '{}': {}", value, err),
            }
        }
        if let Ok(value) = std::env::var("NIU_HIGHLIGHT_STYLES") {
            for (key, value) in parse_style_map_value(&value) {
                self.styles.insert(key, value);
            }
        }
        self
    }

    pub fn main_highlighter_enabled(&self) -> bool {
        self.enabled
            && self
                .highlighters
                .iter()
                .any(|highlighter| highlighter.eq_ignore_ascii_case("main"))
    }
}

fn parse_arrayish_value(value: &str) -> Vec<String> {
    value
        .trim()
        .trim_start_matches('(')
        .trim_end_matches(')')
        .split(|ch: char| ch.is_whitespace() || ch == ',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| {
            part.trim_matches('"')
                .trim_matches('\'')
                .to_ascii_lowercase()
        })
        .collect()
}

fn parse_style_map_value(value: &str) -> Vec<(String, String)> {
    value
        .split(';')
        .filter_map(|entry| {
            let (key, value) = entry.split_once('=')?;
            let key = key.trim();
            let value = value.trim();
            if key.is_empty() || value.is_empty() {
                return None;
            }
            Some((key.to_ascii_lowercase(), value.to_string()))
        })
        .collect()
}

/// Policy for the command-not-found package-search hint (niubash#249): a
/// typo must never trigger an unsolicited package-manager advertisement,
/// so the hint is off by default. The only opt-in channel names niu's own
/// bundled manager (wpm); third-party managers are never recommended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CommandNotFoundHint {
    /// No package hint at all (the default).
    #[default]
    Off,
    /// Suggest one `wpm search --name '<word>'` line for high-confidence
    /// near-misses (Windows builds only — wpm does not exist elsewhere).
    Wpm,
}

impl CommandNotFoundHint {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "off" | "none" => Some(Self::Off),
            "wpm" => Some(Self::Wpm),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Wpm => "wpm",
        }
    }
}

/// Where an effective setting came from. `rc` lines are not a separate
/// source at read time: an rc `export NIU_*` is observed as [`Env`] after
/// the shell mirrors it into the process environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingSource {
    /// No override in effect.
    Default,
    /// A `NIU_*` environment variable.
    Env,
    /// A `$INPUTRC` / `~/.inputrc` readline variable.
    Inputrc,
}

impl SettingSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Env => "env",
            Self::Inputrc => "inputrc",
        }
    }
}

/// User-facing config keys. The dotted spellings are retained from the
/// config.toml era so existing muscle memory keeps working; `niu config set`
/// no longer exists.
pub const COMMAND_NOT_FOUND_HINT_KEY: &str = "command-not-found-hint";
pub const COMPLETION_STYLE_KEY: &str = "completion.style";
pub const COMPLETION_INTERACTION_KEY: &str = "completion.interaction";
pub const RC_POLICY_KEY: &str = "startup.rc-policy";
pub const EDITOR_MODE_KEY: &str = "editing-mode";
pub const KEYSEQ_TIMEOUT_KEY: &str = "keyseq-timeout";

/// The environment variables behind the niu-proprietary knobs.
pub const COMMAND_NOT_FOUND_HINT_ENV: &str = "NIU_COMMAND_NOT_FOUND_HINT";
pub const COMPLETION_STYLE_ENV: &str = "NIU_COMPLETION_STYLE";
pub const COMPLETION_INTERACTION_ENV: &str = "NIU_COMPLETION_INTERACTION";
pub const RC_POLICY_ENV: &str = "NIU_RC_POLICY";

/// readline's `keyseq-timeout` default, in milliseconds.
pub const DEFAULT_KEYSEQ_TIMEOUT_MS: u64 = 500;

/// Which file may fill the default interactive personal-rc slot
/// (niubash#359). Persisted as the `NIU_RC_POLICY` environment variable;
/// every read problem — unknown value or absence — fails closed to
/// `primary-only`, and startup never repairs or rewrites that state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RcPolicy {
    /// `~/.niubashrc` is the only personal rc; `~/.bashrc` is never
    /// considered (the default).
    #[default]
    PrimaryOnly,
    /// Explicit setup opt-in: when the primary is genuinely absent,
    /// `~/.bashrc` becomes eligible for the slot. An existing primary —
    /// even empty, unreadable, a directory, or a broken symlink — owns it
    /// exclusively.
    BashrcFallback,
}

impl RcPolicy {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "primary-only" => Some(Self::PrimaryOnly),
            "bashrc-fallback" => Some(Self::BashrcFallback),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::PrimaryOnly => "primary-only",
            Self::BashrcFallback => "bashrc-fallback",
        }
    }
}

fn env_value(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
}

/// Resolve the effective command-not-found hint: `NIU_COMMAND_NOT_FOUND_HINT`
/// env > built-in default (off). An invalid value warns once and falls back
/// to the default — a config issue must never break the command-not-found
/// path.
pub fn resolve_command_not_found_hint_with_source() -> (CommandNotFoundHint, SettingSource) {
    if let Some(value) = env_value(COMMAND_NOT_FOUND_HINT_ENV) {
        match CommandNotFoundHint::parse(&value) {
            Some(hint) => return (hint, SettingSource::Env),
            None => eprintln!("niubash: {COMMAND_NOT_FOUND_HINT_ENV} must be one of: off, wpm"),
        }
    }
    (CommandNotFoundHint::default(), SettingSource::Default)
}

pub fn resolve_command_not_found_hint() -> CommandNotFoundHint {
    resolve_command_not_found_hint_with_source().0
}

/// Resolve the effective TAB completion style:
/// `NIU_COMPLETION_STYLE` env > built-in default (column).
pub fn resolve_completion_style() -> (CompletionStyle, SettingSource) {
    if let Some(value) = env_value(COMPLETION_STYLE_ENV) {
        match CompletionStyle::parse(&value) {
            Some(style) => return (style, SettingSource::Env),
            None => eprintln!(
                "niubash: {COMPLETION_STYLE_ENV} must be one of: gnu, ide, column, list, inline"
            ),
        }
    }
    (CompletionStyle::default(), SettingSource::Default)
}

/// Resolve the effective TAB completion interaction:
/// `NIU_COMPLETION_INTERACTION` env > built-in default (select).
pub fn resolve_completion_interaction() -> (CompletionInteraction, SettingSource) {
    if let Some(value) = env_value(COMPLETION_INTERACTION_ENV) {
        match CompletionInteraction::parse(&value) {
            Some(interaction) => return (interaction, SettingSource::Env),
            None => {
                eprintln!(
                    "niubash: {COMPLETION_INTERACTION_ENV} must be one of: insert, cycle, select"
                )
            }
        }
    }
    (CompletionInteraction::default(), SettingSource::Default)
}

/// Resolve the effective personal-rc policy from `NIU_RC_POLICY` only.
/// Anything unparseable fails closed to `primary-only`.
pub fn resolve_rc_policy_with_source() -> (RcPolicy, SettingSource) {
    if let Some(value) = env_value(RC_POLICY_ENV) {
        match RcPolicy::parse(&value) {
            Some(policy) => return (policy, SettingSource::Env),
            None => {
                eprintln!("niubash: {RC_POLICY_ENV} must be one of: primary-only, bashrc-fallback")
            }
        }
    }
    (RcPolicy::default(), SettingSource::Default)
}

pub fn resolve_rc_policy() -> RcPolicy {
    resolve_rc_policy_with_source().0
}

/// The environment variables that select the native floor prompt backend
/// (niubash#947). Like every niu-proprietary knob they are exported from
/// `~/.niubashrc` (or the terminal environment); the host mirrors them from
/// the session after the rc and after every interactive line
/// (`Shell::sync_niu_environment_from_engine`), so the selection takes
/// effect in the session that assigned it. The selected backend is the
/// *floor*: a non-empty PS1 claim (user rc, oh-my-bash theme, starship)
/// still owns the prompt slot (design §14.5).
pub const PROMPT_STYLE_ENV: &str = "NIU_PROMPT_STYLE";
pub const PROMPT_SEGMENT_PRESET_ENV: &str = "NIU_PROMPT_SEGMENT_PRESET";
pub const PROMPT_LEFT_ELEMENTS_ENV: &str = "NIU_PROMPT_LEFT_ELEMENTS";
pub const PROMPT_RIGHT_ELEMENTS_ENV: &str = "NIU_PROMPT_RIGHT_ELEMENTS";

/// Every prompt-selection variable, in one list for the session mirror.
pub const PROMPT_SELECTION_ENVS: &[&str] = &[
    PROMPT_STYLE_ENV,
    PROMPT_SEGMENT_PRESET_ENV,
    PROMPT_LEFT_ELEMENTS_ENV,
    PROMPT_RIGHT_ELEMENTS_ENV,
];

/// The recognized `NIU_PROMPT_STYLE` values. `gitbash` is the Windows
/// factory default (off-Windows it falls back to the template floor);
/// `template` is the legacy template prompt; `segments` is the p10k-style
/// segment engine.
pub const PROMPT_STYLES: &[&str] = &["template", "segments", "gitbash"];

/// The raw prompt-selection knobs, read from the process environment.
/// Kept raw so a session can cheaply tell whether the selection changed
/// since the floor prompt was last built (the comparison runs after every
/// interactive line; the diagnostics for invalid values print only when
/// the raw text changes, never once per line).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PromptSelection {
    pub style: Option<String>,
    pub segment_preset: Option<String>,
    pub left_elements: Option<String>,
    pub right_elements: Option<String>,
}

impl PromptSelection {
    pub fn from_env() -> Self {
        Self {
            style: env_value(PROMPT_STYLE_ENV),
            segment_preset: env_value(PROMPT_SEGMENT_PRESET_ENV),
            left_elements: env_value(PROMPT_LEFT_ELEMENTS_ENV),
            right_elements: env_value(PROMPT_RIGHT_ELEMENTS_ENV),
        }
    }

    /// Fold the selection into a [`ShellConfig`]. An invalid value prints
    /// one diagnostic and leaves the built-in default in place (the same
    /// fail-soft rule as every other niu knob: a config issue never breaks
    /// the prompt). Unknown segment names are reported and dropped.
    pub fn apply_to(&self, shell: &mut ShellConfig) {
        if let Some(value) = &self.style {
            let normalized = value.trim().to_ascii_lowercase();
            if PROMPT_STYLES.contains(&normalized.as_str()) {
                shell.prompt_style = Some(normalized);
            } else {
                eprintln!(
                    "niubash: {PROMPT_STYLE_ENV} must be one of: {}",
                    PROMPT_STYLES.join(", ")
                );
            }
        }
        if let Some(value) = &self.segment_preset {
            match crate::prompt_segments::SegmentPreset::from_name(value) {
                Some(_) => shell.segment_preset = Some(value.trim().to_ascii_lowercase()),
                None => eprintln!(
                    "niubash: {PROMPT_SEGMENT_PRESET_ENV} must be one of: {}",
                    crate::prompt_segments::SegmentPreset::names().join(", ")
                ),
            }
        }
        if let Some(value) = &self.left_elements {
            shell.left_prompt_elements =
                Some(parse_segment_elements(PROMPT_LEFT_ELEMENTS_ENV, value));
        }
        if let Some(value) = &self.right_elements {
            shell.right_prompt_elements =
                Some(parse_segment_elements(PROMPT_RIGHT_ELEMENTS_ENV, value));
        }
    }
}

/// Split a `NIU_PROMPT_{LEFT,RIGHT}_ELEMENTS` value (whitespace- or
/// comma-separated, optionally wrapped in `( )` like the other array-ish
/// knobs) into the known segment names, reporting unknown ones.
fn parse_segment_elements(env_name: &str, value: &str) -> Vec<String> {
    let mut known = Vec::new();
    for name in parse_arrayish_value(value) {
        if crate::prompt_segments::SegmentId::from_name(&name).is_some() {
            known.push(name);
        } else {
            eprintln!("niubash: {env_name}: unknown prompt segment '{name}'");
        }
    }
    known
}

/// The readline inputrc path: `$INPUTRC` when set and non-empty, else
/// `~/.inputrc`. Mirrors the engine's `initialize_readline` resolution.
pub fn inputrc_path() -> Option<PathBuf> {
    if let Some(value) = std::env::var_os("INPUTRC") {
        if !value.is_empty() {
            return Some(PathBuf::from(value));
        }
    }
    shell_home_dir().map(|home| home.join(".inputrc"))
}

/// The validated `set NAME VALUE` variables an inputrc file contributes,
/// in file order. Missing/unreadable files are silent, exactly like
/// readline's own startup read.
pub fn inputrc_variables() -> Vec<(String, String)> {
    let Some(path) = inputrc_path() else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let term = std::env::var("TERM").ok();
    // The engine's offline inputrc reader, through the contract's
    // bind module (rubash::api::bind, the rubash#4249 Phase-1
    // re-export the niubash#1121 seam row retired behind).
    let env = rubash::api::bind::InputrcEnv {
        term: term.as_deref(),
        editing_mode: None,
    };
    rubash::api::bind::parse_inputrc_with_env(
        &text,
        &path.display().to_string(),
        &env,
        &mut |name| std::fs::read_to_string(name).ok(),
    )
    .variables
}

fn inputrc_variable(name: &str) -> Option<String> {
    inputrc_variables()
        .into_iter()
        .rev()
        .find(|(variable, _)| variable == name)
        .map(|(_, value)| value)
}

/// The effective editing mode as a standalone `niu config` process sees it:
/// `$INPUTRC` / `~/.inputrc` `set editing-mode`, else the default (emacs).
/// A running shell uses the engine's own `bind_editing_mode()` after
/// `initialize_readline` instead, which also sees rc `bind 'set ...'` lines.
pub fn resolve_editor_mode_from_inputrc() -> (EditorMode, SettingSource) {
    if let Some(mode) = inputrc_variable(EDITOR_MODE_KEY) {
        if let Some(parsed) = EditorMode::parse(&mode) {
            return (parsed, SettingSource::Inputrc);
        }
    }
    (EditorMode::default(), SettingSource::Default)
}

/// The effective `keyseq-timeout` as a standalone `niu config` process sees
/// it: `$INPUTRC` / `~/.inputrc`, else readline's 500 ms default.
pub fn resolve_keyseq_timeout_from_inputrc() -> (u64, SettingSource) {
    if let Some(value) = inputrc_variable(KEYSEQ_TIMEOUT_KEY) {
        if let Ok(parsed) = value.trim().parse::<u64>() {
            return (parsed, SettingSource::Inputrc);
        }
    }
    (DEFAULT_KEYSEQ_TIMEOUT_MS, SettingSource::Default)
}

/// One row of `niu config` / `niu config get` output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingRow {
    pub key: &'static str,
    pub value: String,
    pub source: SettingSource,
}

impl SettingRow {
    /// Stable one-line format: `key = value (source)`.
    pub fn render(&self) -> String {
        format!("{} = {} ({})", self.key, self.value, self.source.as_str())
    }
}

fn row(key: &'static str, value: impl Into<String>, source: SettingSource) -> SettingRow {
    SettingRow {
        key,
        value: value.into(),
        source,
    }
}

/// Every effective setting and its source, in stable order.
pub fn setting_rows() -> Vec<SettingRow> {
    let (hint, hint_source) = resolve_command_not_found_hint_with_source();
    let (style, style_source) = resolve_completion_style();
    let (interaction, interaction_source) = resolve_completion_interaction();
    let (policy, policy_source) = resolve_rc_policy_with_source();
    let (editor_mode, editor_source) = resolve_editor_mode_from_inputrc();
    let (timeout, timeout_source) = resolve_keyseq_timeout_from_inputrc();
    vec![
        row(COMMAND_NOT_FOUND_HINT_KEY, hint.as_str(), hint_source),
        row(COMPLETION_STYLE_KEY, style.as_str(), style_source),
        row(
            COMPLETION_INTERACTION_KEY,
            interaction.as_str(),
            interaction_source,
        ),
        row(RC_POLICY_KEY, policy.as_str(), policy_source),
        row(EDITOR_MODE_KEY, editor_mode.as_str(), editor_source),
        row(KEYSEQ_TIMEOUT_KEY, timeout.to_string(), timeout_source),
    ]
}

/// Look up one setting by its display key or its environment variable name.
pub fn setting_row(key: &str) -> Option<SettingRow> {
    let canonical = match key {
        COMMAND_NOT_FOUND_HINT_KEY | COMMAND_NOT_FOUND_HINT_ENV => COMMAND_NOT_FOUND_HINT_KEY,
        COMPLETION_STYLE_KEY | COMPLETION_STYLE_ENV => COMPLETION_STYLE_KEY,
        COMPLETION_INTERACTION_KEY | COMPLETION_INTERACTION_ENV => COMPLETION_INTERACTION_KEY,
        RC_POLICY_KEY | RC_POLICY_ENV => RC_POLICY_KEY,
        EDITOR_MODE_KEY => EDITOR_MODE_KEY,
        KEYSEQ_TIMEOUT_KEY => KEYSEQ_TIMEOUT_KEY,
        _ => return None,
    };
    setting_rows().into_iter().find(|row| row.key == canonical)
}

#[path = "config_migration.rs"]
mod config_migration;
pub use config_migration::{
    advise_rc_policy, export_line, legacy_config_exists, legacy_config_notice, legacy_config_path,
    migrate_legacy_config, primary_rc_path, rc_policy_export_line, remove_primary_rc_block,
    upsert_primary_rc_block, MigrationReport, RcPolicyAdvice,
};
#[cfg(test)]
use config_migration::{civil_from_days, utc_timestamp};
#[cfg(test)]
use std::path::Path;

#[derive(Debug, Clone)]
pub struct FullConfig {
    pub shell: ShellConfig,
    pub editor: EditorConfig,
    pub history: HistoryConfig,
    pub menus: MenuConfig,
    pub aliases: HashMap<String, String>,
    pub completion_dirs: Vec<PathBuf>,
    pub completion_behavior: CompletionBehavior,
    pub winuxcmd_enabled: bool,
    pub hooks: HookConfig,
    pub autosuggest: AutosuggestConfig,
    pub syntax_highlighting: SyntaxHighlightConfig,
    pub native_widgets: NativeWidgetConfig,
}

impl Default for FullConfig {
    fn default() -> Self {
        Self {
            shell: ShellConfig {
                prompt_symbol: "%".to_string(),
                ..ShellConfig::default()
            },
            editor: EditorConfig::default(),
            history: HistoryConfig::default(),
            menus: MenuConfig::default(),
            aliases: HashMap::new(),
            completion_dirs: Vec::new(),
            completion_behavior: CompletionBehavior::default(),
            winuxcmd_enabled: true,
            hooks: HookConfig::default(),
            autosuggest: AutosuggestConfig::default(),
            syntax_highlighting: SyntaxHighlightConfig::default(),
            native_widgets: NativeWidgetConfig::default(),
        }
    }
}

/// Return built-in defaults. User startup configuration belongs in `~/.niubashrc`.
pub fn load() -> FullConfig {
    FullConfig::default()
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
