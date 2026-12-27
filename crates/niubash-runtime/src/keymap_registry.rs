//! The unified keymap registry (niubash#630): the single source of
//! truth for the *effective* key bindings on this host.
//!
//! Four sources feed one table — reedline defaults, the host baseline
//! (menus, clipboard, native-widget presets), bundle widget bindings,
//! engine `bind` registrations (scripts), and user bindings — built in
//! that order by `crate::repl` every time the line editor is built.
//! The registry is what the editor actually runs with, so every
//! consumer reads from here instead of keeping a private copy of the
//! key table: the startup reminder pass (this module), the
//! `niu help keys` topic, and the doctor key-binding face.
//!
//! Bindings the bridge cannot mirror are recorded as
//! [`DroppedBind`]s, classified by *shape* (niubash#612's rule: the
//! mechanism class is the criterion, never the emitting tool). Each
//! dropped record carries an actionable fix rendered from the reason
//! class (DESIGN §8.1); structural classes (chained sequences,
//! editing-mode toggles) are recorded and listed but never warned
//! about per-item — an unactionable per-startup warning only trains
//! blindness.
//!
//! The registry is published in-process at every editor build and
//! persisted to `~/.niubash/state.json` (machine state, not user
//! configuration: the program writes it, a corrupt file is simply
//! rebuilt). The CLI faces (`niu help keys`, doctor) read the
//! persisted snapshot and say which build it came from. The snapshot
//! is JSON since the 1.5.0 product-TOML deletion; the pre-1.5.0
//! `state.toml` is not converted — under this module's own contract a
//! state file that does not load is rebuilt at the next editor build,
//! so a format switch costs one re-reminder of already-dropped binds,
//! never data.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;

// reedline 0.52 speaks crossterm 0.29 (the crate's `crossterm29`
// alias); the key types below are the ones reedline's combinations
// actually carry, not the crate's direct 0.27 dependency.
use crossterm29::event::{KeyCode, KeyModifiers};
use ruline::{EditCommand, ReedlineEvent};
use serde::{Deserialize, Serialize};

/// The one help topic this layer registers (DESIGN §8.4). The topic
/// name is defined exactly once, here; the reminder templates, the
/// `niu --help` topics section and the help listing all build their
/// command strings from this constant so the three faces can never
/// drift apart.
pub const KEYMAP_HELP_TOPIC: &str = "keys";

/// The full command that opens the keymap help topic.
pub fn keymap_help_command() -> String {
    format!("niu help {KEYMAP_HELP_TOPIC}")
}

/// The `niu --help` "Help topics" section plus the `niu help` topic
/// listing. One definition, referenced by both faces.
pub fn help_topics_section() -> String {
    format!(
        "Help topics:\n  {KEYMAP_HELP_TOPIC}    Key bindings — the effective table, \
         dropped bindings and their fixes (`{}`)",
        keymap_help_command()
    )
}

/// Which of the host's three editor keymaps a registry row belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeymapMode {
    Emacs,
    ViInsert,
    ViNormal,
}

impl KeymapMode {
    pub fn label(self) -> &'static str {
        match self {
            KeymapMode::Emacs => "Emacs mode",
            KeymapMode::ViInsert => "Vi insert",
            KeymapMode::ViNormal => "Vi normal",
        }
    }
}

/// Where a user-layer binding came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserBindingVia {
    /// The `NIU_BINDKEYS` rc variable.
    NiuBindkeys,
}

/// The layer that last wrote a key slot (DESIGN §5.3 build order:
/// defaults < host baseline < bundle < script < user).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeymapSource {
    Default,
    HostBaseline,
    Bundle {
        file: Option<String>,
        line: Option<usize>,
    },
    Script,
    User {
        via: UserBindingVia,
    },
}

impl KeymapSource {
    /// The bracket label used in listings: `[script]`, `[user: NIU_BINDKEYS]`, …
    pub fn label(&self) -> String {
        match self {
            KeymapSource::Default => "default".to_string(),
            KeymapSource::HostBaseline => "host default".to_string(),
            KeymapSource::Bundle { .. } => "bundle".to_string(),
            KeymapSource::Script => "script".to_string(),
            KeymapSource::User {
                via: UserBindingVia::NiuBindkeys,
            } => "user: NIU_BINDKEYS".to_string(),
        }
    }
}

/// One effective binding: a (mode, key) slot, what it does, and which
/// layer won it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeymapEntry {
    pub mode: KeymapMode,
    /// Display form of the key, e.g. `"\C-t"`, `"<Tab>"`.
    pub key_display: String,
    /// Human-readable action: `host command: …`, `widget: …`, …
    pub action: String,
    pub source: KeymapSource,
    /// The highest lower layer that had bound this key to something
    /// else, when the winner shadowed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadowed: Option<KeymapSource>,
}

/// The `bind` payload class of a dropped entry (mirrors the engine's
/// `BindKind` discriminant).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DroppedKind {
    Execute,
    Function,
    Macro,
    /// A keymap-valued binding is a key position (`rl_generic_bind`'s
    /// ISKMAP slot, lib/readline/bind.c:1845-1855) rather than a
    /// function; rubash#3013's `BindKindView::Keymap` reports it.
    Keymap,
}

/// Why a bind could not be mirrored (DESIGN §4/§6.1). The classes are
/// shape classes: any tool's bind lands in a class by its mechanism,
/// never by its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DroppedReason {
    /// Multi-key / chained sequence: reedline bindings are single-key.
    ChainedSequence,
    /// A readline editing-mode toggle: a session setting, not a key.
    ModeToggleFunction,
    /// A key-script macro (control escapes / substitution constructs):
    /// the host has no key-script executor.
    ScriptMacro,
    /// A key sequence shape the parser does not recognize.
    UnparseableKeyseq,
    /// A readline function name outside the host's deliverable set.
    UnknownFunction,
    /// A terminal response sequence (e.g. the DSR answer `\e[0n`):
    /// the input layer does not deliver it as a key event.
    ResponseSequence,
    /// A `bind -m <name>` whose keymap name the host does not know
    /// at all (niubash#834): the entry was filtered out before any
    /// mirror path could see it, most likely a typo.
    KeymapMismatch,
    /// A bind addressed to a real keymap that is not the session's
    /// active editing mode (niubash#834): e.g. a no-`-m` bind under
    /// `set -o vi` lands in the emacs map, which this session never
    /// builds, so the key can never fire.
    NotActiveKeymap,
}

impl DroppedReason {
    /// Structural classes are design limitations, dropped silently
    /// whoever emitted them (niubash#612); they appear in listings and
    /// the startup summary count, never as per-item reminders.
    pub fn is_structural(self) -> bool {
        matches!(
            self,
            DroppedReason::ChainedSequence | DroppedReason::ModeToggleFunction
        )
    }

    /// The one-line "why" used by reminders and listings (DESIGN §8.1).
    pub fn why(self) -> &'static str {
        match self {
            DroppedReason::ChainedSequence => {
                "chained key sequence — reedline bindings are single-key"
            }
            DroppedReason::ModeToggleFunction => "mode switches are session settings, not keys",
            DroppedReason::ScriptMacro => {
                "key-script macro — the host has no key-script executor; \
                 the macro text is inserted literally today"
            }
            DroppedReason::UnparseableKeyseq => {
                "key sequence shape the input layer does not deliver"
            }
            DroppedReason::UnknownFunction => "function is not in the host's deliverable set",
            DroppedReason::KeymapMismatch => {
                "keymap name the host does not know — the bind was \
                 discarded before it could be mirrored"
            }
            DroppedReason::NotActiveKeymap => {
                "bind targets a keymap that is not this session's \
                 active editing mode — the key can never fire"
            }
            DroppedReason::ResponseSequence => {
                "terminal response sequence — the input layer does not \
                 deliver it as a key"
            }
        }
    }
}

/// A bind entry the editor could not mirror faithfully, with
/// everything a fix needs: the original keyseq, its payload class and
/// target, and the shape classification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DroppedBind {
    /// The keyseq exactly as the script/user wrote it.
    pub keyseq: String,
    pub kind: DroppedKind,
    /// Function name / command / macro text, by kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_name: Option<String>,
    pub reason: DroppedReason,
    /// Whether this exact problem has already been surfaced by a
    /// startup reminder (the §8.2 dedup state; persisted).
    #[serde(default)]
    pub reminded: bool,
}

impl DroppedBind {
    /// The dedup identity (DESIGN §8.2): the same problem reminded
    /// once; the same keyseq reappearing with a different target is a
    /// new problem.
    pub fn triple(&self) -> (String, DroppedReason, Option<String>) {
        (self.keyseq.clone(), self.reason, self.target_name.clone())
    }

    /// The session-form fix for this record (DESIGN §8.1 templates).
    pub fn session_fix(&self) -> String {
        match self.reason {
            DroppedReason::ModeToggleFunction => match self.target_name.as_deref() {
                Some("vi-editing-mode") => "set -o vi".to_string(),
                Some("emacs-editing-mode") => "set -o emacs".to_string(),
                _ => "set -o vi / set -o emacs".to_string(),
            },
            DroppedReason::ScriptMacro => format!(
                "bind -x '\"{}\": \"eval \\\"$({})\\\"\"'",
                self.keyseq, "<command>"
            ),
            DroppedReason::UnknownFunction => {
                format!("bind -x '\"{}\": <your command>'", self.keyseq)
            }
            DroppedReason::KeymapMismatch => format!(
                "bind -m emacs '\"{}\": {}'",
                self.keyseq,
                self.target_name.as_deref().unwrap_or("<function>")
            ),
            DroppedReason::NotActiveKeymap => {
                "set -o vi / set -o emacs, or re-bind with -m <the active keymap>".to_string()
            }
            DroppedReason::ChainedSequence
            | DroppedReason::UnparseableKeyseq
            | DroppedReason::ResponseSequence => match self.kind {
                DroppedKind::Function => format!(
                    "bind '\"<single-key>\": {}'",
                    self.target_name.as_deref().unwrap_or("<function>")
                ),
                DroppedKind::Execute => format!(
                    "bind -x '\"<single-key>\": {}'",
                    self.target_name.as_deref().unwrap_or("<command>")
                ),
                DroppedKind::Macro => format!(
                    "bind '\"<single-key>\": \"{}\"'",
                    self.target_name.as_deref().unwrap_or("")
                ),
                DroppedKind::Keymap => format!(
                    "bind 'Control-v: {}'",
                    self.target_name.as_deref().unwrap_or("<keymap>")
                ),
            },
        }
    }

    /// The persistent-form fix for this record (DESIGN §8.1/§5.2):
    /// GNU-shaped rules belong in the rc (`bind`) or `~/.inputrc`.
    pub fn persist_fix(&self) -> String {
        format!(
            "add `{}` to ~/.niubashrc (or ~/.inputrc)",
            self.session_fix()
        )
    }
}

/// The registry as materialized by one editor build.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeymapRegistry {
    /// The engine bind-registry generation this snapshot was built
    /// from (the freshness signal the viewing faces annotate).
    pub generation: u64,
    /// The editor mode the snapshot was built for: `emacs` or `vi`.
    pub editor_mode: String,
    pub entries: Vec<KeymapEntry>,
    pub dropped: Vec<DroppedBind>,
}

/// The persisted state file: the last build's registry (with the
/// reminded flags as written by the reminder pass).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeymapState {
    pub registry_generation: u64,
    #[serde(default)]
    pub editor_mode: String,
    #[serde(default)]
    pub entries: Vec<KeymapEntry>,
    #[serde(default)]
    pub dropped: Vec<DroppedBind>,
}

impl From<&KeymapRegistry> for KeymapState {
    fn from(registry: &KeymapRegistry) -> Self {
        Self {
            registry_generation: registry.generation,
            editor_mode: registry.editor_mode.clone(),
            entries: registry.entries.clone(),
            dropped: registry.dropped.clone(),
        }
    }
}

/// Whether a keyseq is a terminal *response* sequence: a single CSI
/// unit whose final byte answers a query (`n` = device status report,
/// `R` = cursor position report), e.g. zoxide's `\e[0n`. Shape only:
/// parameterized key CSI (final byte a letter like `A`) is not a
/// response.
pub fn is_response_sequence(keyseq: &str) -> bool {
    let chars: Vec<char> = keyseq.chars().collect();
    // CSI introducer, in either spelling: `\e[` or the caret form `^[[`.
    let is_csi = chars.starts_with(&['\\', 'e', '[']) || chars.starts_with(&['^', '[', '[']);
    if !is_csi {
        return false;
    }
    let rest: &[char] = &chars[3..];
    !rest.is_empty()
        && rest[..rest.len() - 1]
            .iter()
            .all(|c| c.is_ascii_digit() || *c == ';' || *c == '?')
        && matches!(rest[rest.len() - 1], 'n' | 'R')
}

/// Whether a macro's text is a *key script* rather than literal text
/// (DESIGN §4, classes T3 vs R1): its meaning is a sequence of key
/// actions and evaluation, not text to insert. Evidence, by shape:
/// substitution constructs (backquotes, `$(`); control-function
/// escapes in source notation (`\C-`, `\M-`, `\e`); or — the form the
/// engine actually stores, escapes already translated — raw control
/// characters other than tab/newline (a stored Ctrl-B byte is a key
/// action, never text). Plain backslash escapes (`\\`, `\"`) and
/// tab/newline stay literal.
pub fn is_script_macro_text(text: &str) -> bool {
    if text.contains('`') || text.contains("$(") {
        return true;
    }
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
    {
        return true;
    }
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            match chars[i + 1] {
                'C' | 'M' if chars.get(i + 2) == Some(&'-') => return true,
                'e' => return true,
                _ => {}
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    false
}

/// Map the bridge's coarse classification onto the registry reason
/// (DESIGN §6.1): `structural` carries the two #612 classes; the
/// `Other` bucket refines by payload shape.
pub fn dropped_reason(
    structural: Option<DroppedReason>,
    keyseq: &str,
    kind: &rubash::api::BindKindView,
) -> DroppedReason {
    if let Some(reason) = structural {
        return reason;
    }
    // The keyseq shape is the root cause when it is a response
    // sequence (the entry never reached its payload); otherwise the
    // payload class decides.
    if is_response_sequence(keyseq) {
        return DroppedReason::ResponseSequence;
    }
    match kind {
        rubash::api::BindKindView::Function { .. } => DroppedReason::UnknownFunction,
        _ => DroppedReason::UnparseableKeyseq,
    }
}

/// The view kind host delivery dispatches on. A keymap-valued binding
/// (`rl_generic_bind`'s ISKMAP slot, lib/readline/bind.c:1845) has no
/// host slot of its own; the engine's dump face renders that slot as the
/// `prefix-meta` function (rl_function_dumper, rubash `src/api/bind.rs`),
/// so the host delivers the same event it builds for that name
/// (rubash#3013).
pub fn delivery_kind(
    kind: &rubash::api::BindKindView,
) -> std::borrow::Cow<'_, rubash::api::BindKindView> {
    match kind {
        rubash::api::BindKindView::Keymap { .. } => {
            std::borrow::Cow::Owned(rubash::api::BindKindView::Function {
                name: "prefix-meta".to_string(),
            })
        }
        other => std::borrow::Cow::Borrowed(other),
    }
}

/// Build a dropped record from an engine bind entry and its reason.
pub fn dropped_bind_for(entry: &rubash::api::BindEntryView, reason: DroppedReason) -> DroppedBind {
    let (kind, target_name) = match &entry.kind {
        rubash::api::BindKindView::Execute { command } => {
            (DroppedKind::Execute, Some(command.clone()))
        }
        rubash::api::BindKindView::Function { name } => (DroppedKind::Function, Some(name.clone())),
        rubash::api::BindKindView::Macro { text } => (DroppedKind::Macro, Some(text.clone())),
        // A keymap-valued binding names the target map the key enters
        // (rubash#3013); the fix hint re-binds the key into it.
        rubash::api::BindKindView::Keymap { name } => (DroppedKind::Keymap, Some(name.clone())),
    };
    DroppedBind {
        keyseq: entry.keyseq.clone(),
        kind,
        target_name,
        reason,
        reminded: false,
    }
}

/// Turn one keymap's provenance stacks into registry entries: the
/// winner of each slot is the last layer that wrote it; `shadowed`
/// names the highest lower layer that had it bound differently.
pub fn entries_from_stacks(
    mode: KeymapMode,
    stacks: KeymapStacks,
    engine_bindings: &[rubash::api::BindEntryView],
) -> Vec<KeymapEntry> {
    let mut entries: Vec<KeymapEntry> = stacks
        .into_iter()
        .filter_map(|((modifiers, code), stack)| {
            let (source, event) = stack.last()?.clone();
            let shadowed = stack[..stack.len() - 1]
                .iter()
                .rev()
                .find(|(_, lower)| *lower != event)
                .map(|(lower_source, _)| lower_source.clone());
            Some(KeymapEntry {
                mode,
                key_display: key_display(modifiers, code),
                action: action_summary(&event, engine_bindings),
                source,
                shadowed,
            })
        })
        .collect();
    entries.sort_by(|a, b| a.key_display.cmp(&b.key_display));
    entries
}

/// Where the runtime state file lives: `~/.niubash/state.json`.
///
/// `None` when no home directory resolves at all (niubash#843):
/// the old fallback fabricated `./.niubash/state.json` under the
/// process cwd, leaking runtime state into whatever directory the
/// user happened to launch from. Callers skip persistence in that
/// case — the registry still lives in-process.
pub fn state_path() -> Option<PathBuf> {
    state_path_for(crate::path_utils::shell_home_dir())
}

/// [`state_path`] against an explicit home resolution (the test seam).
fn state_path_for(home: Option<PathBuf>) -> Option<PathBuf> {
    home.map(|home| home.join(".niubash").join("state.json"))
}

/// Load the persisted state; a missing or corrupt file is simply
/// "no state" (it is rebuilt at the next editor build).
pub fn load_state_from(path: &std::path::Path) -> Option<KeymapState> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// Persist the state (best effort: state is a cache, never a reason
/// to fail a build).
pub fn save_state_to(path: &std::path::Path, state: &KeymapState) {
    let Ok(text) = serde_json::to_string_pretty(state) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

static CURRENT: Mutex<Option<KeymapRegistry>> = Mutex::new(None);

/// The registry of the most recent editor build in this process.
pub fn current_registry() -> Option<KeymapRegistry> {
    CURRENT.lock().ok().and_then(|slot| slot.clone())
}

/// Publish a freshly built registry: keep it in-process, fold the
/// persisted reminded set in, persist the new snapshot (with every
/// current record marked reminded — its problem has now been
/// surfaced), and return the reminder lines for the problems that are
/// new in this build. Records that vanish from the build vanish from
/// the state with them; if the same triple reappears later it is new
/// again and reminds again.
pub fn publish(registry: KeymapRegistry) -> Vec<String> {
    match state_path() {
        Some(path) => publish_at(&path, registry),
        None => {
            // niubash#843: no home directory — keep the registry
            // in-process only and skip persistence entirely (never
            // ./state.json in the process cwd). Every dropped record
            // is new in this build, so the notices are the full set.
            if let Ok(mut slot) = CURRENT.lock() {
                *slot = Some(registry.clone());
            }
            static WARNED: std::sync::atomic::AtomicBool =
                std::sync::atomic::AtomicBool::new(false);
            if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                eprintln!(
                    "niubash: no home directory resolved; keymap state will not be persisted"
                );
            }
            startup_notices(&registry.dropped)
        }
    }
}

/// [`publish`] against an explicit state path (the test seam).
pub fn publish_at(path: &std::path::Path, registry: KeymapRegistry) -> Vec<String> {
    if let Ok(mut slot) = CURRENT.lock() {
        *slot = Some(registry.clone());
    }
    let previous = load_state_from(path);
    let reminded: HashSet<(String, DroppedReason, Option<String>)> = previous
        .as_ref()
        .map(|state| {
            state
                .dropped
                .iter()
                .filter(|bind| bind.reminded)
                .map(|bind| bind.triple())
                .collect()
        })
        .unwrap_or_default();
    let mut dropped = registry.dropped.clone();
    for bind in &mut dropped {
        bind.reminded = reminded.contains(&bind.triple());
    }
    let new_dropped: Vec<DroppedBind> = dropped
        .iter()
        .filter(|bind| !bind.reminded)
        .cloned()
        .collect();
    let notices = startup_notices(&new_dropped);
    for bind in &mut dropped {
        bind.reminded = true;
    }
    let mut state = KeymapState::from(&registry);
    state.dropped = dropped;
    save_state_to(path, &state);
    notices
}

include!("keymap_registry_render.rs");

#[cfg(test)]
#[path = "keymap_registry_tests.rs"]
mod keymap_registry_tests;
