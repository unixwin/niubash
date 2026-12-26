// External completion plugin for WinSH
//
// This module provides two completion plugins:
//
//  1. CommandCompletionPlugin  – replaces the old hard-wired CommandCompleter,
//     completing built-in and PATH command names at the command position.
//
//  2. ExternalCompletionPlugin – loads per-command completion definitions from
//     TOML files in a user-configured directory and provides flag / argument
//     completion for those commands.
//
// # Cache strategy (lazy-init + mtime invalidation)
//
//   When a flag's values come from a sub-process (`values_from_command`), the
//   result is written to a cache file under the cache directory.  On the next
//   Tab press the disk cache is read first.  Whenever the tool binary's mtime
//   changes (e.g. after an upgrade) the cache is automatically regenerated.
//
// # When to use `values_from_command` vs `values`
//
//   Use `values` (static) for flags whose value domain is fixed and small:
//
//     [[flags]]
//     long = "--type"
//     short = "-t"
//     takes_value = true
//     values = ["f", "d", "l", "e", "x", "b", "c", "s", "p"]
//
//   Use `values_from_command` only when the tool itself can emit candidates,
//   e.g. tools built with clap that support a `--generate-completions` or a
//   dedicated listing sub-command:
//
//     [[flags]]
//     long = "--profile"
//     takes_value = true
//     [flags.values_from_command]
//     cmd = "mytool"
//     args = ["list-profiles", "--quiet"]
//     cache_ttl_secs = 300    # optional TTL; omit to rely solely on mtime

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};

use crate::completion::command::CommandCompleter;
use crate::completion::{CompletionContext, CompletionPlugin, CompletionResult};

// ─────────────────────────────────────────────────────────────────────────────
// CommandCompletionPlugin
// ─────────────────────────────────────────────────────────────────────────────

/// Completion plugin that completes built-in and PATH command names.
/// Replaces the old hard-wired `CommandCompleter` call in `completer.rs`.
pub struct CommandCompletionPlugin;

impl CompletionPlugin for CommandCompletionPlugin {
    fn name(&self) -> &str {
        "command-completion"
    }

    fn complete(&self, context: &CompletionContext) -> Option<CompletionResult> {
        CommandCompleter::complete(context).ok().flatten()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// TOML definition structures
// ─────────────────────────────────────────────────────────────────────────────

/// How the candidate values for a flag are obtained.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ValuesSource {
    /// Static list baked into the definition file.
    Static { values: Vec<String> },
    /// Run a sub-process; each stdout line becomes a candidate.
    Dynamic { values_from_command: DynamicCommand },
    /// Delegate to the built-in path completer.
    Path { values_from: PathLiteral },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DynamicCommand {
    pub cmd: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// How many seconds the cached result stays valid (default: use mtime check)
    #[serde(default)]
    pub cache_ttl_secs: Option<u64>,
}

/// Marker type that only deserialises from the string `"path"`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PathLiteral;

impl From<PathLiteral> for String {
    fn from(_: PathLiteral) -> String {
        "path".to_string()
    }
}

impl TryFrom<String> for PathLiteral {
    type Error = String;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        if s == "path" {
            Ok(PathLiteral)
        } else {
            Err(format!("expected \"path\", got {:?}", s))
        }
    }
}

/// A single flag / option definition.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlagDef {
    #[serde(default)]
    pub short: Option<String>,
    #[serde(default)]
    pub long: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// Does this flag consume the next token as its value?
    #[serde(default)]
    pub takes_value: bool,
    /// Source for the flag's values (if `takes_value = true`)
    #[serde(flatten)]
    pub values_source: Option<ValuesSource>,
}

/// A sub-command definition (e.g. `git commit`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubcommandDef {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub flags: Vec<FlagDef>,
}

/// Top-level definition for one external command.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandDef {
    pub command: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub flags: Vec<FlagDef>,
    #[serde(default)]
    pub subcommands: Vec<SubcommandDef>,
}

// ─────────────────────────────────────────────────────────────────────────────
// Disk cache file format
// ─────────────────────────────────────────────────────────────────────────────

#[path = "external_cache.rs"]
mod external_cache;

pub(crate) use external_cache::resolve_cache_dir;
use external_cache::{
    legacy_cache_dir, parsed_cache_file, parsed_cache_fresh, parsed_cache_mtime_header,
    parsed_cache_stored_mtime, CacheKey, DiskCache, MemEntry,
};

// ─────────────────────────────────────────────────────────────────────────────
// ExternalCompletionPlugin
// ─────────────────────────────────────────────────────────────────────────────

/// Completion plugin that reads per-command completion definitions from a
/// directory of TOML files and provides flag/argument completion for them.
pub struct ExternalCompletionPlugin {
    /// command name → definition
    definitions: HashMap<String, CommandDef>,
    /// In-memory warm cache (cache_key → MemEntry)
    mem_cache: Mutex<HashMap<String, MemEntry>>,
    /// Directory where disk cache files are stored.
    /// Resolved once at construction time.
    cache_dir: Option<PathBuf>,
    /// Pre-rename cache directory (niubash#841): read-only fallback,
    /// resolved once at construction time. Never written to.
    legacy_cache_dir: Option<PathBuf>,
}

/// The embedded WinuxCmd completion definitions, built once per
/// process. build.rs parses the TOML tables at compile time, so this is
/// a copy out of static data, not a parse; [`warm_embedded_definitions`]
/// (niubash#755) still moves that copy off the interactive startup path.
static EMBEDDED_DEFS: LazyLock<Vec<CommandDef>> =
    LazyLock::new(|| crate::completion::winuxcmd_assets::definitions().collect());

/// Start the one-time embedded-definition parse on a background
/// thread so it overlaps the rest of startup instead of landing
/// inside the first completion-state seeding (niubash#755). The
/// LazyLock remains the single source: a consumer that arrives
/// before the warm-up finishes waits only for the remainder of the
/// same parse. Identical data, identical order, identical merge
/// behavior — only the wall-clock placement changes. A spawn failure
/// is not an error; the lazy path still parses on first use.
pub fn warm_embedded_definitions() {
    let _ = std::thread::Builder::new()
        .name("niu-embedded-defs-warmup".to_string())
        .spawn(|| {
            LazyLock::force(&EMBEDDED_DEFS);
        });
}

impl ExternalCompletionPlugin {
    /// Number of loaded definitions (for diagnostics)
    pub fn definition_count(&self) -> usize {
        self.definitions.len()
    }

    /// Whether a definition exists for `name`: an exact key hit, or —
    /// with `ignore_ascii_case` — any key equal ignoring ASCII case.
    pub fn has_definition(&self, name: &str, ignore_ascii_case: bool) -> bool {
        self.definitions.contains_key(name)
            || (ignore_ascii_case
                && self
                    .definitions
                    .keys()
                    .any(|key| key.eq_ignore_ascii_case(name)))
    }

    /// Names of all loaded command definitions (for diagnostics)
    pub fn definition_names(&self) -> Vec<&str> {
        self.definitions.keys().map(|s| s.as_str()).collect()
    }

    /// Add already-translated command definitions.
    ///
    /// This is used by injected completion definitions. Callers
    /// control priority by choosing when to invoke it relative to `load_dir()`.
    pub fn load_definitions<I>(&mut self, definitions: I)
    where
        I: IntoIterator<Item = CommandDef>,
    {
        for def in definitions {
            if let Some(existing) = self.definitions.get_mut(&def.command) {
                merge_command_def(existing, def);
            } else {
                self.definitions.insert(def.command.clone(), def);
            }
        }
    }

    /// Replace command definitions wholesale.
    ///
    /// This is used for official bundle assets: a newer bundle definition should
    /// be able to update or remove data from the compiled fallback definition.
    pub fn replace_definitions<I>(&mut self, definitions: I)
    where
        I: IntoIterator<Item = CommandDef>,
    {
        for def in definitions {
            self.definitions.insert(def.command.clone(), def);
        }
    }

    /// Create a plugin seeded with the embedded WinuxCmd applet definitions.
    ///
    /// These defaults are the compiled fallback layer (layer 0): they are
    /// loaded at construction time, before bundle definitions
    /// (`replace_definitions` overwrites per command), translated definitions
    /// (`load_definitions` merges) and user completion dirs (`load_dir`
    /// overwrites per command) — so a user TOML always wins, matching the
    /// documented load order. The WinuxCmd definitions are generated from
    /// `winuxcmd --help` by `scripts/generate-winuxcmd-completions.py` and
    /// embedded from `assets/completions/winuxcmd/` via
    /// [`crate::completion::winuxcmd_assets`]. Non-applet commands (git,
    /// docker, kubectl, npm, …) are served by the bundle layer — the
    /// official oh-my-niu distribution ships their tables — or by user
    /// completion dirs; the hand-curated embedded tables they used to ride
    /// on were removed with the product-TOML deletion (1.5.0).
    pub fn new() -> Self {
        let mut plugin = Self {
            definitions: HashMap::new(),
            mem_cache: Mutex::new(HashMap::new()),
            cache_dir: resolve_cache_dir(),
            legacy_cache_dir: legacy_cache_dir(),
        };
        plugin.load_definitions(EMBEDDED_DEFS.iter().cloned());
        plugin
    }

    /// Load all `*.toml` and `*.bash` definition files from `dir`.
    ///
    /// Load order / priority:
    ///   0. Built-in winuxcmd defaults are loaded at construction time.
    ///   1. User `*.toml` files are loaded first and take **highest priority**.
    ///      A user-written `fd.toml` will suppress auto-import of `fd.bash`.
    ///   2. `*.bash` files whose stem has no matching `.toml` are auto-imported.
    ///      The parsed result is written to the cache dir as
    ///      `<cmd>.parsed.toml` and reused on subsequent starts while the
    ///      source `.bash` file's mtime is unchanged.
    ///
    /// Files that fail to parse are skipped with a warning.
    pub fn load_from_dir(dir: &Path) -> Self {
        let mut plugin = Self::new();
        plugin.load_dir(dir);
        plugin
    }

    /// Load definitions from a single directory into this plugin.
    /// Can be called multiple times for different directories.
    pub fn load_dir(&mut self, dir: &Path) {
        if !dir.is_dir() {
            return;
        }
        let entries = match std::fs::read_dir(dir) {
            Ok(e) => e,
            Err(e) => {
                log::warn!("ExternalCompletionPlugin: cannot read dir {:?}: {}", dir, e);
                return;
            }
        };

        // Collect all entries first so we can check both extensions
        let mut toml_stems: HashSet<String> = HashSet::new();
        let mut bash_paths: Vec<PathBuf> = Vec::new();

        for entry in entries.flatten() {
            let path = entry.path();
            match path.extension().and_then(|e| e.to_str()) {
                Some("toml") => {
                    match self.load_file(&path) {
                        Ok(def) => {
                            log::debug!("ExternalCompletionPlugin: loaded toml {:?}", path);
                            // Track the stem (file name without extension) so we
                            // can suppress bash auto-import for the same command.
                            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                                toml_stems.insert(stem.to_string());
                            }
                            self.definitions.insert(def.command.clone(), def);
                        }
                        Err(e) => {
                            log::warn!(
                                "ExternalCompletionPlugin: failed to load {:?}: {}",
                                path,
                                e
                            );
                        }
                    }
                }
                Some("bash") => {
                    bash_paths.push(path);
                }
                _ => {}
            }
        }

        // Auto-import bash files that have no matching .toml override
        for bash_path in &bash_paths {
            let stem = match bash_path.file_stem().and_then(|s| s.to_str()) {
                Some(s) => s.trim_start_matches('_').to_string(),
                None => continue,
            };
            // Skip if a .toml with the same stem (or command name) already loaded
            if toml_stems.contains(&stem) || self.definitions.contains_key(&stem) {
                log::debug!(
                    "ExternalCompletionPlugin: skipping {:?} (overridden by .toml)",
                    bash_path
                );
                continue;
            }
            match self.load_bash_with_cache(bash_path) {
                Ok(def) => {
                    log::debug!(
                        "ExternalCompletionPlugin: auto-imported bash {:?} as {:?}",
                        bash_path,
                        def.command
                    );
                    self.definitions.insert(def.command.clone(), def);
                }
                Err(e) => {
                    log::warn!(
                        "ExternalCompletionPlugin: failed to import bash {:?}: {}",
                        bash_path,
                        e
                    );
                }
            }
        }
    }

    /// Parse a bash completion script, using a cached `.parsed.toml` if the
    /// source file has not changed (mtime check).
    fn load_bash_with_cache(&self, bash_path: &Path) -> Result<CommandDef, String> {
        // Obtain source file mtime
        let bash_mtime = std::fs::metadata(bash_path)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map(|d| d.as_secs());

        // Try the on-disk parsed cache: keyed on the full source
        // path, fresh only when the source mtime recorded inside the
        // cache EQUALS the source's current mtime (niubash#845).
        if let Some(ref cache_dir) = self.cache_dir {
            let cache_file = parsed_cache_file(cache_dir, bash_path);
            if cache_file.exists() {
                if let Ok(contents) = std::fs::read_to_string(&cache_file) {
                    if parsed_cache_fresh(parsed_cache_stored_mtime(&contents), bash_mtime) {
                        if let Ok(def) = toml::from_str::<CommandDef>(&contents) {
                            log::debug!(
                                "ExternalCompletionPlugin: bash cache hit {:?}",
                                cache_file
                            );
                            return Ok(def);
                        }
                    } else {
                        log::debug!(
                            "ExternalCompletionPlugin: bash cache stale {:?}",
                            cache_file
                        );
                    }
                }
            }
        }

        // Parse the bash script
        let def = crate::completion::bash_import::parse_bash_completion(bash_path)?;

        // Write to cache, recording the source mtime it answers for.
        if let Some(ref cache_dir) = self.cache_dir {
            let cache_file = parsed_cache_file(cache_dir, bash_path);
            match toml::to_string_pretty(&def) {
                Ok(serialised) => {
                    let body = match bash_mtime {
                        Some(secs) => {
                            format!("{}\n{}", parsed_cache_mtime_header(secs), serialised)
                        }
                        None => serialised,
                    };
                    if let Err(e) = std::fs::write(&cache_file, body) {
                        log::warn!(
                            "ExternalCompletionPlugin: failed to write bash cache {:?}: {}",
                            cache_file,
                            e
                        );
                    } else {
                        log::debug!(
                            "ExternalCompletionPlugin: wrote bash cache {:?}",
                            cache_file
                        );
                    }
                }
                Err(e) => {
                    log::warn!("ExternalCompletionPlugin: serialise error: {}", e);
                }
            }
        }

        Ok(def)
    }

    fn load_file(&self, path: &Path) -> Result<CommandDef, String> {
        let content = std::fs::read_to_string(path).map_err(|e| format!("read error: {}", e))?;
        toml::from_str(&content).map_err(|e| format!("parse error: {}", e))
    }

    // ── Completion logic ──────────────────────────────────────────────────────

    fn complete_for_command(
        &self,
        def: &CommandDef,
        context: &CompletionContext,
    ) -> Option<CompletionResult> {
        let word = context.get_current_word().unwrap_or_default();
        let prev = context.get_prev_token();

        // Check if prev token is a known takes_value flag → complete the value
        if let Some(prev_token) = &prev {
            let flags = Self::effective_flags(def, context);
            if let Some(flag) = flags.iter().find(|f| {
                f.takes_value
                    && (f.short.as_deref() == Some(prev_token.as_str())
                        || f.long.as_deref() == Some(prev_token.as_str()))
            }) {
                return self.complete_flag_value(flag, def, context);
            }
        }

        // Otherwise complete flag names when word starts with '-'
        if word.starts_with('-') || context.is_command_position() {
            // Only offer flag completion when we are NOT at command position
            if !context.is_command_position() {
                return self.complete_flag_names(def, context, &word);
            }
        }

        if Self::is_subcommand_position(def, context, prev.as_deref(), &word) {
            return Self::complete_subcommands(def, context, &word);
        }

        None
    }

    fn is_subcommand_position(
        def: &CommandDef,
        context: &CompletionContext,
        prev: Option<&str>,
        word: &str,
    ) -> bool {
        if def.subcommands.is_empty() || context.is_command_position() || word.starts_with('-') {
            return false;
        }
        prev == Some(def.command.as_str())
    }

    fn complete_subcommands(
        def: &CommandDef,
        context: &CompletionContext,
        word: &str,
    ) -> Option<CompletionResult> {
        let mut completions = Vec::new();
        let mut descriptions = Vec::new();
        for subcommand in &def.subcommands {
            if context.behavior.matches(&subcommand.name, word) {
                completions.push(subcommand.name.clone());
                descriptions.push(subcommand.description.clone());
            }
        }
        if completions.is_empty() {
            None
        } else {
            Some(CompletionResult::with_descriptions(
                completions,
                descriptions,
            ))
        }
    }

    /// Return the flags applicable to the current sub-command (if any),
    /// falling back to top-level flags.
    fn effective_flags<'a>(def: &'a CommandDef, context: &CompletionContext) -> Vec<&'a FlagDef> {
        // niubash#851: the sub-command is the second word of the
        // CURRENT segment, resolved by the segment/quote-aware word
        // machinery — the old `split_whitespace` over the whole line
        // served the top-level command's flags for
        // `true; git checkout -<TAB>` (tokens[1] was `git`) and for
        // quoted command words.
        let words = context.current_segment_words();
        if let Some(sub_name) = words.get(1) {
            if let Some(sub) = def.subcommands.iter().find(|s| &s.name == sub_name) {
                return sub.flags.iter().collect();
            }
        }
        def.flags.iter().collect()
    }

    fn complete_flag_names(
        &self,
        def: &CommandDef,
        context: &CompletionContext,
        word: &str,
    ) -> Option<CompletionResult> {
        let flags = Self::effective_flags(def, context);
        let mut completions: Vec<String> = Vec::new();
        let mut descriptions: Vec<Option<String>> = Vec::new();

        for flag in flags {
            if let Some(short) = &flag.short {
                if context.behavior.matches(short, word) {
                    completions.push(short.clone());
                    descriptions.push(flag.description.clone());
                }
            }
            if let Some(long) = &flag.long {
                if context.behavior.matches(long, word) {
                    completions.push(long.clone());
                    descriptions.push(flag.description.clone());
                }
            }
        }

        if completions.is_empty() {
            None
        } else {
            Some(CompletionResult::with_descriptions(
                completions,
                descriptions,
            ))
        }
    }

    fn complete_flag_value(
        &self,
        flag: &FlagDef,
        def: &CommandDef,
        context: &CompletionContext,
    ) -> Option<CompletionResult> {
        match &flag.values_source {
            Some(ValuesSource::Static { values }) => {
                let word = context.get_current_word().unwrap_or_default();
                let matches: Vec<String> = values
                    .iter()
                    .filter(|v| context.behavior.matches(v, &word))
                    .cloned()
                    .collect();
                if matches.is_empty() {
                    None
                } else {
                    Some(CompletionResult::new(matches))
                }
            }
            Some(ValuesSource::Dynamic {
                values_from_command,
            }) => self.resolve_dynamic(&def.command, values_from_command, context),
            Some(ValuesSource::Path { .. }) => {
                // Delegate to PathCompleter by returning None here; the built-in
                // path completer further up the chain will handle it because
                // is_path_completion() will return true for a bare prefix.
                None
            }
            None => None,
        }
    }
}

impl Default for ExternalCompletionPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl CompletionPlugin for ExternalCompletionPlugin {
    fn name(&self) -> &str {
        "external-completion"
    }

    fn complete(&self, context: &CompletionContext) -> Option<CompletionResult> {
        // Identify the command being typed
        let cmd_name = context.get_command_name()?;
        let def = self.definitions.get(&cmd_name)?;
        self.complete_for_command(def, context)
    }

    fn on_directory_changed(&self, _new_dir: &Path) {
        // Path-based caches could be invalidated here in the future
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Utilities
// ─────────────────────────────────────────────────────────────────────────────

/// niubash#839: hard bound for one dynamic completion tool run. The
/// TAB path is interactive: a tool that hangs must not freeze it, so
/// past this bound the child is killed and the completion degrades to
/// no candidates (with the once-per-session warning below).
const DYNAMIC_COMMAND_TIMEOUT: Duration = Duration::from_secs(2);

include!("external_dynamic.rs");

#[cfg(test)]
#[path = "external_tests.rs"]
mod tests;
