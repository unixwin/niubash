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

include!("config_policy.rs");

include!("config_resolve.rs");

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
