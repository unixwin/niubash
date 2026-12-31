// Live environment/inputrc setting resolution, prompt selection, and
// `niu config list/get` row builders extracted from `config.rs` (Refs #894).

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
/// `~/.inputrc`, then the XDG readline configuration.
pub fn inputrc_path() -> Option<PathBuf> {
    if let Some(value) = std::env::var_os("INPUTRC") {
        if !value.is_empty() {
            return Some(PathBuf::from(value));
        }
    }
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    shell_home_dir().map(|home| default_inputrc(&home, config.as_deref()))
}

pub(crate) fn default_inputrc(home: &std::path::Path, config: Option<&std::path::Path>) -> PathBuf {
    let dotfile = home.join(".inputrc");
    if matches!(dotfile.try_exists(), Ok(false)) {
        if let Some(path) = readline::xdg_inputrc(Some(home), config).filter(|path| path.exists()) {
            return path;
        }
    }
    dotfile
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
