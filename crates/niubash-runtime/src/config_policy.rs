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
