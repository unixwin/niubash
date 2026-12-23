//! Native Niubash line highlighter.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime};

use nu_ansi_term::{Color, Style};
use rubash::api::Session;
use ruline::{Highlighter, StyledText};

use crate::autosuggest::parse_style;
use crate::completion::completer::path_index_name;
use crate::completion::{command::CommandCompleter, CommandProbe, CompletionState};
use crate::config::SyntaxHighlightConfig;
use crate::path_utils::{
    resolve_logical_shell_path, shell_home_dir, shell_path_to_host_path, split_shell_path_list,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum SyntaxKind {
    Default,
    UnknownToken,
    ReservedWord,
    Builtin,
    Command,
    CommandSeparator,
    Path,
    PathPrefix,
    SingleQuotedArgument,
    DoubleQuotedArgument,
    Variable,
    CommandSubstitution,
    SingleHyphenOption,
    DoubleHyphenOption,
    Assign,
    Redirection,
    Comment,
}

impl SyntaxKind {
    fn style_key(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::UnknownToken => "unknown-token",
            Self::ReservedWord => "reserved-word",
            Self::Builtin => "builtin",
            Self::Command => "command",
            Self::CommandSeparator => "commandseparator",
            Self::Path => "path",
            Self::PathPrefix => "path_prefix",
            Self::SingleQuotedArgument => "single-quoted-argument",
            Self::DoubleQuotedArgument => "double-quoted-argument",
            Self::Variable => "dollar-double-quoted-argument",
            Self::CommandSubstitution => "command-substitution",
            Self::SingleHyphenOption => "single-hyphen-option",
            Self::DoubleHyphenOption => "double-hyphen-option",
            Self::Assign => "assign",
            Self::Redirection => "redirection",
            Self::Comment => "comment",
        }
    }
}

/// Reedline highlighter for common shell tokens.
pub struct NiubashSyntaxHighlighter {
    styles: HashMap<SyntaxKind, Style>,
    commands: HashSet<String>,
    completion_state: Option<Arc<Mutex<CompletionState>>>,
    /// GAP-7 (niubash#863): the editor flavor's handle on the
    /// REPL's shell — the known-command probe reads the live
    /// completion view through one short completion attempt opened
    /// on it. `None` for highlighters built without a shell (their
    /// probe falls back to the process environment, as before).
    shell: Option<crate::shell::EditorShellHandle>,
    /// Live-probe memo for highlighters built without engine state; the
    /// state-carrying path shares [`CompletionState::command_probe`] instead.
    local_probe: Mutex<CommandProbe>,
    max_length: Option<usize>,
}

impl NiubashSyntaxHighlighter {
    pub fn new(config: &SyntaxHighlightConfig) -> Self {
        Self::new_with_commands(config, std::iter::empty::<String>())
    }

    pub fn new_with_commands<I, S>(config: &SyntaxHighlightConfig, commands: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self::new_with_commands_internal(config, commands, None)
    }

    pub fn new_with_commands_and_state<I, S>(
        config: &SyntaxHighlightConfig,
        commands: I,
        completion_state: Arc<Mutex<CompletionState>>,
    ) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self::new_with_commands_internal(config, commands, Some(completion_state))
    }

    fn new_with_commands_internal<I, S>(
        config: &SyntaxHighlightConfig,
        commands: I,
        completion_state: Option<Arc<Mutex<CompletionState>>>,
    ) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut styles = default_styles();
        for (key, value) in &config.styles {
            if let Some(kind) = kind_from_style_key(key) {
                let default = styles.get(&kind).copied().unwrap_or_default();
                styles.insert(kind, parse_style(value, default));
            }
        }

        // The static seed is I/O-free: the engine's builtin names and
        // the curated common list. PATH names are answered by the lazily
        // built PATH image (`probe_indexed`) instead of a full PATH scan
        // at editor build — that scan stat()ed every PATH entry before
        // the first prompt (and again on every editor rebuild), and its
        // snapshot never retired when PATH changed afterwards.
        let mut command_set: HashSet<String> = CommandCompleter::get_builtin_commands()
            .into_iter()
            .chain(CommandCompleter::get_common_commands())
            .map(|command| fold_command_name(&command))
            .collect();
        command_set.extend(
            commands
                .into_iter()
                .map(|command| fold_command_name(command.as_ref())),
        );

        Self {
            styles,
            commands: command_set,
            completion_state,
            shell: None,
            local_probe: Mutex::new(CommandProbe::default()),
            max_length: config.max_length,
        }
    }

    /// GAP-7 (niubash#863): attach the editor shell handle (the
    /// REPL's editor instance). The handle's safety contract is
    /// documented on `EditorShellHandle`.
    pub fn with_shell(
        mut self,
        shell: std::rc::Rc<std::cell::RefCell<crate::shell::Shell>>,
    ) -> Self {
        self.shell = Some(crate::shell::EditorShellHandle::new(shell));
        self
    }

    fn style(&self, kind: SyntaxKind) -> Style {
        self.styles.get(&kind).copied().unwrap_or_default()
    }

    /// The backing directory for the session's `/tmp`: the value the
    /// shell syncs into the shared completion state (engine-resolved
    /// from the session env, so a session TMPDIR assignment moves it
    /// immediately — niubash#627 G2). Highlighters built without
    /// engine state fall back to the process temp dir.
    /// The backing directory for the session's `/tmp`: the value the
    /// shell syncs into the shared completion state (engine-resolved
    /// from the session env, so a session TMPDIR assignment moves it
    /// immediately — niubash#627 G2). Highlighters built without
    /// engine state fall back to the process temp dir.
    fn session_tmp_base(&self) -> PathBuf {
        self.completion_state
            .as_ref()
            .and_then(|state| state.lock().ok())
            .map(|state| state.tmp_base.clone())
            .unwrap_or_else(std::env::temp_dir)
    }

    /// The engine token view of `line` (GAP-9, niubash#863): the
    /// live session's view when this highlighter carries the
    /// editor shell — a plain `&self` read through the handle
    /// (the Q-H shape: never a completion attempt) — the
    /// stateless oracle's view otherwise. `Session` is
    /// deliberately `!Send` (rubash pins it with
    /// `PhantomData<Rc<()>>`), so a shell-less highlighter
    /// cannot own a fallback session and stay `Send` for
    /// ruline's `Highlighter`; the oracle is the fallback, the
    /// same one the completion contexts use.
    fn token_view(&self, line: &str) -> rubash::api::TokenView {
        if let Some(handle) = &self.shell {
            handle.with_shell_mut(|shell| shell.session().token_view(line))
        } else {
            crate::completion::stateless_token_view(line)
        }
    }
}

impl Highlighter for NiubashSyntaxHighlighter {
    fn highlight(&self, line: &str, _cursor: usize) -> StyledText {
        if self
            .max_length
            .map(|max| line.chars().count() > max)
            .unwrap_or(false)
        {
            return plain_text(line);
        }

        let view = self.token_view(line);
        if view.tokens.is_empty() {
            return plain_text(line);
        }

        let mut styled = StyledText::new();
        let mut pos = 0;
        // One `/tmp` base per paint, not one lock + PathBuf clone per word.
        let tmp_base = self.session_tmp_base();

        for span in &view.tokens {
            if pos < span.start {
                styled.push((
                    self.style(SyntaxKind::Default),
                    line[pos..span.start].to_string(),
                ));
            }

            let kind = self.classify_span(span, &tmp_base);
            styled.push((self.style(kind), span.text.clone()));
            pos = span.end;
        }

        if pos < line.len() {
            styled.push((self.style(SyntaxKind::Default), line[pos..].to_string()));
        }

        styled
    }
}

fn plain_text(line: &str) -> StyledText {
    let mut styled = StyledText::new();
    styled.push((Style::new(), line.to_string()));
    styled
}

impl NiubashSyntaxHighlighter {
    /// The style of one engine token span (GAP-9, niubash#863).
    /// Separators, redirections, comments and here-doc bodies
    /// map straight off the span kind; word-shaped spans map off
    /// the engine-folded role — Reserved / Assignment / Builtin
    /// are the engine's verdicts, not the retired host tables.
    fn classify_span(&self, span: &rubash::api::TokenSpan, tmp_base: &Path) -> SyntaxKind {
        use rubash::api::{TokenKindView, TokenRole};
        match span.kind {
            TokenKindView::Comment => SyntaxKind::Comment,
            TokenKindView::HereDocBody => SyntaxKind::Default,
            TokenKindView::RedirectOut
            | TokenKindView::RedirectIn
            | TokenKindView::Append
            | TokenKindView::RedirectErr
            | TokenKindView::RedirectErrAppend
            | TokenKindView::HereDoc
            | TokenKindView::HereString => SyntaxKind::Redirection,
            kind if kind.is_separator() => SyntaxKind::CommandSeparator,
            _ => match span.role {
                TokenRole::Reserved => SyntaxKind::ReservedWord,
                TokenRole::Assignment => SyntaxKind::Assign,
                TokenRole::Builtin => SyntaxKind::Builtin,
                TokenRole::RedirectTarget => {
                    path_kind(&unquote_word(&span.text), tmp_base).unwrap_or(SyntaxKind::Default)
                }
                TokenRole::Plain => self.classify_plain_word(span, tmp_base),
            },
        }
    }

    /// A word-shaped span the engine roles `Plain`: the
    /// command-position chain when the span stands where a
    /// command word may stand, the argument chain otherwise.
    /// The span's `command_position` replaces the retired
    /// scanner's `expect_command` state; the `role` already
    /// settled the reserved-word / builtin / prefix-assignment
    /// questions, so this chain only keeps the host-owned
    /// decisions — REPL-only commands, the known-command probe,
    /// and the path fallback.
    fn classify_plain_word(&self, span: &rubash::api::TokenSpan, tmp_base: &Path) -> SyntaxKind {
        if span.command_position {
            let unquoted = unquote_word(&span.text);
            // REPL-only commands (`self-update`, `update-niubash`,
            // `logout`) never resolve on PATH, but the interactive
            // shell accepts them, so color them like builtins
            // instead of unknown tokens (niu#260).
            if crate::repl::is_repl_reserved_command(&unquoted) {
                return SyntaxKind::Builtin;
            }
            if self.is_known_command(&unquoted) {
                return SyntaxKind::Command;
            }
            if let Some(path_kind) = path_kind(&unquoted, tmp_base) {
                return path_kind;
            }
            return SyntaxKind::UnknownToken;
        }
        classify_argument_word(&span.text, tmp_base)
    }
}

/// The argument-position chain, unchanged from the retired
/// scanner's: quotes, command substitution, variables, options,
/// then a trailing assignment, then the path fallback.
fn classify_argument_word(word: &str, tmp_base: &Path) -> SyntaxKind {
    if word.starts_with('\'') {
        return SyntaxKind::SingleQuotedArgument;
    }
    if word.starts_with('"') {
        return SyntaxKind::DoubleQuotedArgument;
    }
    if word.contains("$(") || word.contains('`') {
        return SyntaxKind::CommandSubstitution;
    }
    if contains_variable(word) {
        return SyntaxKind::Variable;
    }
    if word.starts_with("--") {
        return SyntaxKind::DoubleHyphenOption;
    }
    if word.starts_with('-') && word.len() > 1 {
        return SyntaxKind::SingleHyphenOption;
    }
    if is_assignment(&unquote_word(word)) {
        return SyntaxKind::Assign;
    }
    path_kind(&unquote_word(word), tmp_base).unwrap_or(SyntaxKind::Default)
}

fn is_assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    match chars.next() {
        Some(ch) if ch == '_' || ch.is_ascii_alphabetic() => {}
        _ => return false,
    }
    chars.all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
}

impl NiubashSyntaxHighlighter {
    fn is_known_command(&self, command: &str) -> bool {
        if self.is_known_command_name(command) {
            return true;
        }
        let lower = command.to_ascii_lowercase();
        if lower.ends_with(".exe") || lower.ends_with(".cmd") || lower.ends_with(".bat") {
            let stem = Path::new(command)
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or(command);
            return self.is_known_command_name(stem);
        }
        false
    }

    /// `command` arrives in its typed spelling. Name matching folds case
    /// only where command resolution does (Windows); on POSIX hosts GNU
    /// bash resolves names byte-exactly (`LS` is not `ls`), so the old
    /// unconditional lowercase both painted `LS` as known and missed a
    /// mixed-case PATH executable such as `MyTool`.
    fn is_known_command_name(&self, command: &str) -> bool {
        if self.commands.contains(&fold_command_name(command)) {
            return true;
        }

        let Some(state) = &self.completion_state else {
            return self.probe_process_env(command);
        };

        // Host-owned dynamic names first — aliases and plugin
        // names live on the shared state and never needed the
        // engine (a state-carrying highlighter away from a live
        // shell still resolves them). Allocation-free: the plugin
        // check no longer materializes every definition name per
        // paint.
        match state.lock() {
            Ok(state) => {
                if state
                    .aliases
                    .iter()
                    .any(|name| command_names_match(name, command))
                    || state.has_plugin_command(command, cfg!(windows))
                {
                    return true;
                }
            }
            Err(_) => return false,
        }

        // Without a shell handle the session faces have no source:
        // process-env probe.
        let Some(handle) = &self.shell else {
            return self.probe_process_env(command);
        };
        // GAP-7 (niubash#863) reads, narrowed: the paint needs four
        // facts from the live session — is `command` a function, and the
        // PATH / PATHEXT / hash-table inputs of the PATH image key. The
        // previous shape captured a whole `CompletionView` here (the full
        // variable table cloned and sorted, FNV-hashed, plus the function
        // and fd lists) on every keystroke for every command-position
        // word outside the static seed.
        let (is_function, path, pathext, hash_table) = handle.with_shell_mut(|shell| {
            let session = shell.session();
            (
                session.has_function(command),
                session.variable_value("PATH"),
                session.variable_value("PATHEXT"),
                session.variable_value("__RUBASH_HASH_TABLE"),
            )
        });
        if is_function {
            return true;
        }
        let index_key =
            path_index_key_from(path.as_deref(), pathext.as_deref(), hash_table.as_deref());
        self.probe_indexed(command, state, &index_key, pathext.as_deref(), || {
            if cfg!(windows) {
                // The engine's translator needs the whole table to map
                // root-relative PATH entries; only an image (re)build
                // pays for it.
                let env: HashMap<String, String> = handle
                    .with_shell_mut(|shell| shell.session().environment_full())
                    .into_iter()
                    .collect();
                env_path_dirs(&env)
            } else {
                path.as_deref()
                    .map(|path| {
                        split_shell_path_list(path)
                            .into_iter()
                            .map(PathBuf::from)
                            .collect()
                    })
                    .unwrap_or_default()
            }
        })
    }

    /// The view-consuming half of the known-command probe: resolve
    /// `command` against a live completion view (function names,
    /// then the PATH image keyed by the view's PATH inputs). Kept for
    /// a driver that already holds an open attempt and its view (the
    /// nested-completion shape GAP-7 makes live). The paint path itself
    /// reads the session directly (`is_known_command_name`).
    #[cfg(test)]
    pub(crate) fn known_command_name_with_view(
        &self,
        command: &str,
        view: &rubash::api::CompletionView,
        state: &Arc<Mutex<CompletionState>>,
    ) -> bool {
        if view
            .functions
            .iter()
            .any(|name| command_names_match(name, command))
        {
            return true;
        }
        let env_vars: HashMap<String, String> = view.env.iter().cloned().collect();
        let index_key = path_index_key(&env_vars);
        let pathext = env_vars.get("PATHEXT").cloned();
        self.probe_indexed(command, state, &index_key, pathext.as_deref(), || {
            env_path_dirs(&env_vars)
        })
    }

    /// Answer `command` from the memo, else from the PATH image under
    /// `index_key`, else (re)build the image from `dirs()` once. The
    /// filesystem walk never runs under the completion lock
    /// (niubash#574); the image answers every later name in O(1)
    /// (niubash#1208).
    fn probe_indexed(
        &self,
        command: &str,
        state: &Arc<Mutex<CompletionState>>,
        index_key: &str,
        pathext: Option<&str>,
        dirs: impl FnOnce() -> Vec<PathBuf>,
    ) -> bool {
        if !probe_eligible(command) {
            return false;
        }
        let extensions = probe_extensions(pathext);
        {
            let Ok(mut state) = state.lock() else {
                return false;
            };
            if let Some(known) = state.command_probe.lookup(index_key, command) {
                return known;
            }
            if let Some(known) = state
                .command_probe
                .lookup_index(index_key, command, &extensions)
            {
                state.command_probe.store(index_key, command, known);
                return known;
            }
        }

        // One scan of every PATH directory builds the image; the name
        // itself is then answered from that same image, so the answer
        // and the cached image can never disagree.
        let names = build_path_index(&dirs());
        let known = extensions
            .iter()
            .any(|ext| names.contains(&path_index_name(&format!("{command}{ext}"))));
        if let Ok(mut state) = state.lock() {
            state.command_probe.note_probe();
            state.command_probe.store_index(index_key, names);
            state.command_probe.store(index_key, command, known);
        }
        known
    }

    /// Highlighters built without engine state probe the process
    /// environment instead; their memo sits on the highlighter itself.
    fn probe_process_env(&self, command: &str) -> bool {
        if !probe_eligible(command) {
            return false;
        }
        // The process fingerprint covers exactly PATH + PATHEXT, so it
        // doubles as the PATH-image key (niubash#1208).
        let fingerprint = process_env_fingerprint();
        let extensions = probe_extensions(std::env::var("PATHEXT").ok().as_deref());
        {
            let Ok(mut probe) = self.local_probe.lock() else {
                return false;
            };
            if let Some(known) = probe.lookup(&fingerprint, command) {
                return known;
            }
            if let Some(known) = probe.lookup_index(&fingerprint, command, &extensions) {
                return known;
            }
        }
        let dirs: Vec<PathBuf> = std::env::var_os("PATH")
            .map(|path| std::env::split_paths(&path).collect())
            .unwrap_or_default();
        let names = build_path_index(&dirs);
        let known = extensions
            .iter()
            .any(|ext| names.contains(&path_index_name(&format!("{command}{ext}"))));
        if let Ok(mut probe) = self.local_probe.lock() {
            probe.note_probe();
            probe.store_index(&fingerprint, names);
            probe.store(&fingerprint, command, known);
        }
        known
    }
}

/// A name that could resolve through PATH: bare words only — anything with
/// a path separator or drive colon is a path the `path_kind` arm handles.
/// A name the PATH probes may look up: never one with a `/` (that is a
/// path, not a command name). `\\` and `:` are path syntax only on
/// Windows; on POSIX hosts they are ordinary filename bytes, and a PATH
/// executable such as `acme:task` must stay a known command now that the
/// editor build no longer seeds every PATH name.
fn probe_eligible(command: &str) -> bool {
    !command.is_empty()
        && !command
            .chars()
            .any(|ch| ch == '/' || (cfg!(windows) && matches!(ch, '\\' | ':')))
}

fn process_env_fingerprint() -> String {
    let mut fingerprint = String::new();
    for key in ["PATH", "PATHEXT"] {
        if let Ok(value) = std::env::var(key) {
            fingerprint.push_str(&value);
        }
        fingerprint.push('\u{1e}');
    }
    fingerprint
}

/// Native directories a shell PATH resolves to. On Windows each entry goes
/// through the engine's translator so root-mapped logical directories
/// (`/usr/bin` under the shell root) reach their real backing directory.
fn env_path_dirs(env_vars: &HashMap<String, String>) -> Vec<PathBuf> {
    let Some(path) = env_vars.get("PATH") else {
        return Vec::new();
    };
    split_shell_path_list(path)
        .iter()
        .flat_map(|entry| {
            if cfg!(windows) {
                Session::resolve_shell_path_process_entries_from_env(entry, env_vars)
            } else {
                vec![PathBuf::from(entry)]
            }
        })
        .collect()
}

/// Candidate suffixes appended to a bare command name: every PATHEXT entry
/// plus the extensionless name itself. Unix resolves only the bare name.
fn probe_extensions(pathext: Option<&str>) -> Vec<String> {
    if !cfg!(windows) {
        return vec![String::new()];
    }
    let mut extensions: Vec<String> = pathext
        .unwrap_or(".COM;.EXE;.BAT;.CMD")
        .split(';')
        .filter(|ext| !ext.is_empty())
        .map(str::to_string)
        .collect();
    extensions.push(String::new());
    extensions
}

/// The PATH-image key: exactly the inputs the probe's resolution
/// depends on — PATH, PATHEXT, and the engine's serialized `hash`
/// table (its mutation is the signal that resolution moved while PATH
/// stood still, niubash#574). Any of them moving rebuilds the image;
/// unrelated environment churn does not (niubash#1208).
#[cfg(test)]
fn path_index_key(env_vars: &HashMap<String, String>) -> String {
    path_index_key_from(
        env_vars.get("PATH").map(String::as_str),
        env_vars.get("PATHEXT").map(String::as_str),
        env_vars.get("__RUBASH_HASH_TABLE").map(String::as_str),
    )
}

/// [`path_index_key`] from its three inputs. The hash table enters only
/// through [`hash_table_locations`]: the remembered name -> location
/// pairs, which are what a `hash -p` / `-d` / `-r` moves.
fn path_index_key_from(
    path: Option<&str>,
    pathext: Option<&str>,
    hash_table: Option<&str>,
) -> String {
    let mut key = String::new();
    for value in [path, pathext] {
        if let Some(value) = value {
            key.push_str(value);
        }
        key.push('\u{1e}');
    }
    if let Some(table) = hash_table {
        key.push_str(&hash_table_locations(table));
    }
    key.push('\u{1e}');
    key
}

/// The engine's serialized `hash` table reduced to its sorted
/// `name=location` pairs. Each entry also carries a hit count, an
/// insertion sequence and a check-dot flag, and every execution of a
/// hashed command bumps its hit count (GNU hashlib.c hash_search:
/// `times_found++`); the entries are also emitted in a `HashMap`'s
/// per-instance iteration order. Keyed on the raw value, the PATH image
/// was therefore rebuilt — one read_dir per PATH directory — on the first
/// command-position keystroke after nearly every command line, although
/// a hit count can never change which file a name resolves to. An entry
/// without the field separator (an unknown future encoding) is kept
/// whole, so the key degrades to the old rebuild-happy behavior instead
/// of going stale.
fn hash_table_locations(table: &str) -> String {
    // rubash executor/markers.rs: DATA_DOLLAR joins entries,
    // HASH_ENV_FIELD_SEP (SUBSCRIPT_CARRIER) splits an entry's fields.
    const ENTRY_SEP: char = '\u{1f}';
    const FIELD_SEP: char = '\u{1e}';
    let mut entries: Vec<&str> = table
        .split(ENTRY_SEP)
        .filter(|entry| !entry.is_empty())
        .map(|entry| entry.split(FIELD_SEP).next().unwrap_or(entry))
        .collect();
    entries.sort_unstable();
    entries.join("\u{1f}")
}

/// Name-matching form for the static command seed. Windows resolves
/// command names case-insensitively; POSIX hosts, like GNU bash's
/// `find_user_command` over a case-sensitive file system, do not.
fn fold_command_name(name: &str) -> String {
    if cfg!(windows) {
        name.to_ascii_lowercase()
    } else {
        name.to_string()
    }
}

/// [`fold_command_name`] equality without allocating.
fn command_names_match(left: &str, right: &str) -> bool {
    if cfg!(windows) {
        left.eq_ignore_ascii_case(right)
    } else {
        left == right
    }
}

/// Scan `dirs` once and collect the name of every regular file — the
/// image [`CommandProbe::lookup_index`] answers from. The file test
/// mirrors the walked probe it replaces (a regular file, symlinks
/// followed), so the indexed answer equals the walked answer for
/// every name; only the cost changes, from one directory walk per
/// unmemoized name to one scan per PATH (niubash#1208).
fn build_path_index(dirs: &[PathBuf]) -> HashSet<String> {
    let mut names = HashSet::new();
    let mut seen: HashSet<&PathBuf> = HashSet::new();
    for dir in dirs {
        if !seen.insert(dir) {
            continue;
        }
        // An empty PATH entry means the current directory, as in the
        // walked probe (an empty dir joins to the bare name).
        let dir = if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            dir.as_path()
        };
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let is_file = match entry.file_type() {
                Ok(kind) if kind.is_file() => true,
                // `DirEntry::metadata` does not follow symlinks (it is
                // `symlink_metadata`); resolve the target through
                // `fs::metadata` instead. A dangling link errors and
                // stays out of the index (niubash#1331).
                Ok(kind) if kind.is_symlink() => std::fs::metadata(entry.path())
                    .map(|meta| meta.is_file())
                    .unwrap_or(false),
                _ => false,
            };
            if is_file {
                if let Some(name) = entry.file_name().to_str() {
                    names.insert(path_index_name(name));
                }
            }
        }
    }
    names
}

fn contains_variable(word: &str) -> bool {
    let mut chars = word.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '$' {
            match chars.peek() {
                Some('{') | Some('_') => return true,
                Some(next) if next.is_ascii_alphabetic() => return true,
                _ => {}
            }
        }
    }
    false
}

fn path_kind(word: &str, tmp_base: &Path) -> Option<SyntaxKind> {
    // niubash#628: ask the engine's special-path registry before the
    // existence check. Simulated paths have no filesystem presence
    // (the enclave's physical /dev is an empty dir, /proc has no
    // physical counterpart at all), so the existence check can only
    // ever miss them — at command position they fell through to
    // UnknownToken and rendered red. A registry hit settles the word
    // as a path directly; a miss falls through to the existence
    // check unchanged, so genuinely nonexistent ordinary paths are
    // still marked (the registry only prevents false reds, it does
    // not disarm the check).
    if is_simulated_path(word) {
        return Some(SyntaxKind::Path);
    }
    let path = resolve_path(word, tmp_base);
    if path.exists() {
        return Some(SyntaxKind::Path);
    }
    if path_prefix_exists(&path) {
        return Some(SyntaxKind::PathPrefix);
    }
    None
}

/// Whether `word` spells a path the engine serves from simulation
/// rather than the filesystem, per the special-path registry
/// (rubash::special_paths) — the same classification the open points
/// use. Covers the classified spellings themselves (`/dev/null`,
/// `/dev/fd/3`, `/dev/tcp/host/port`, `/proc/self/status`, ...) plus
/// the simulated namespaces' directory spellings (`/proc`,
/// `/proc/self`, `/dev/fd`, ...), which the registry's enumeration
/// faces answer for.
fn is_simulated_path(word: &str) -> bool {
    let word = shell_unescape_word(word.trim_matches(|ch| matches!(ch, '\'' | '"' | ')' | '(')));
    let normalized = word.replace('\\', "/");
    if rubash::special_paths::classify_special_path(&normalized)
        != rubash::special_paths::SpecialPathClass::Filesystem
    {
        return true;
    }
    let trimmed = normalized.trim_end_matches('/');
    if rubash::special_paths::synthetic_proc_dir_entries(trimmed).is_some() {
        return true;
    }
    if trimmed == "/dev" {
        return true;
    }
    if let Some(name) = trimmed.strip_prefix("/dev/") {
        return rubash::special_paths::special_dev_entries()
            .iter()
            .any(|(entry, is_dir)| *is_dir && *entry == name);
    }
    false
}

fn resolve_path(word: &str, tmp_base: &Path) -> PathBuf {
    let word = shell_unescape_word(word.trim_matches(|ch| matches!(ch, '\'' | '"' | ')' | '(')));
    let expanded = if word == "~" {
        shell_home_dir()
    } else if let Some(rest) = word.strip_prefix("~/").or_else(|| word.strip_prefix("~\\")) {
        shell_home_dir().map(|home| home.join(shell_path_to_host_path(rest)))
    } else {
        None
    };

    let path = expanded
        .or_else(|| resolve_logical_shell_path(&word, tmp_base))
        .unwrap_or_else(|| PathBuf::from(word));
    if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    }
}

fn path_prefix_exists(path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if file_name.is_empty() {
        return false;
    }

    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let Some(names) = dir_entry_names(parent) else {
        return false;
    };
    // `names` is sorted bytewise, so every name with this prefix sits at
    // or after the first name not less than it: one binary search
    // instead of a walk over the whole directory.
    let first = names.partition_point(|candidate| candidate.as_str() < file_name);
    names
        .get(first)
        .is_some_and(|candidate| candidate.starts_with(file_name))
}

/// Cached directory listings behind [`path_prefix_exists`]. Every paint
/// re-classifies every argument word, and a word that is not an existing
/// path (`commit` in `git commit`) used to cost one full `read_dir` of its
/// parent per word per keystroke — tens of thousands of entries per key in
/// a large checkout. A listing is reused while the directory's mtime is
/// unchanged (entry creation, removal and rename all move it on ext4,
/// APFS, NTFS, ...).
struct DirListing {
    modified: SystemTime,
    names: Arc<Vec<String>>,
}

static DIR_LISTINGS: LazyLock<Mutex<HashMap<PathBuf, DirListing>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Real directory scans [`dir_entry_names`] performed, per directory —
/// caching evidence for the tests. Per directory, so a test that counts
/// its own fixture is not disturbed by tests scanning in parallel.
#[cfg(all(test, unix))]
static DIR_LISTING_SCANS: LazyLock<Mutex<HashMap<PathBuf, usize>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Listings kept at most; past it the cache starts over.
const DIR_LISTING_CAP: usize = 64;

/// A directory modified this recently may be modified again inside the
/// same timestamp tick on a coarse-mtime file system (FAT: 2 s, HFS+ and
/// some network mounts: 1 s), which a cached listing could not notice;
/// such a listing serves its own paint and is not kept (git's
/// "racy clean" rule).
const DIR_LISTING_RACY_WINDOW: Duration = Duration::from_secs(2);

#[cfg(all(test, unix))]
pub(crate) fn dir_listing_scan_count(dir: &Path) -> usize {
    DIR_LISTING_SCANS
        .lock()
        .map(|scans| scans.get(dir).copied().unwrap_or(0))
        .unwrap_or(0)
}

fn dir_entry_names(dir: &Path) -> Option<Arc<Vec<String>>> {
    let modified = std::fs::metadata(dir).and_then(|meta| meta.modified()).ok();
    if let Some(modified) = modified {
        if let Ok(cache) = DIR_LISTINGS.lock() {
            if let Some(listing) = cache.get(dir) {
                if listing.modified == modified {
                    return Some(Arc::clone(&listing.names));
                }
            }
        }
    }
    let entries = std::fs::read_dir(dir).ok()?;
    #[cfg(all(test, unix))]
    if let Ok(mut scans) = DIR_LISTING_SCANS.lock() {
        *scans.entry(dir.to_path_buf()).or_insert(0) += 1;
    }
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
        .collect();
    names.sort_unstable();
    let names = Arc::new(names);
    if let Some(modified) = modified {
        let settled = SystemTime::now()
            .duration_since(modified)
            .map(|age| age >= DIR_LISTING_RACY_WINDOW)
            .unwrap_or(false);
        if settled {
            if let Ok(mut cache) = DIR_LISTINGS.lock() {
                if cache.len() >= DIR_LISTING_CAP && !cache.contains_key(dir) {
                    cache.clear();
                }
                cache.insert(
                    dir.to_path_buf(),
                    DirListing {
                        modified,
                        names: Arc::clone(&names),
                    },
                );
            }
        }
    }
    Some(names)
}

fn unquote_word(word: &str) -> String {
    if word.len() >= 2 {
        let bytes = word.as_bytes();
        if (bytes[0] == b'\'' && bytes[word.len() - 1] == b'\'')
            || (bytes[0] == b'"' && bytes[word.len() - 1] == b'"')
        {
            return shell_unescape_word(&word[1..word.len() - 1]);
        }
    }
    shell_unescape_word(word)
}

fn shell_unescape_word(word: &str) -> String {
    let mut value = String::new();
    let mut escaped = false;
    let mut chars = word.chars().peekable();
    while let Some(ch) = chars.next() {
        if escaped {
            value.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' {
            if cfg!(windows) {
                match chars.peek().copied() {
                    Some(next) if !is_shell_escape_target(next) => {
                        value.push(ch);
                        continue;
                    }
                    Some(_) => {}
                    None => {
                        value.push(ch);
                        continue;
                    }
                }
            }
            escaped = true;
            continue;
        }
        value.push(ch);
    }
    if escaped {
        value.push('\\');
    }
    value
}

fn is_shell_escape_target(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '\\' | '\''
                | '"'
                | '$'
                | '`'
                | '!'
                | '&'
                | '|'
                | ';'
                | '<'
                | '>'
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '*'
                | '?'
                | '#'
        )
}

fn kind_from_style_key(key: &str) -> Option<SyntaxKind> {
    let key = key.to_ascii_lowercase();
    [
        SyntaxKind::Default,
        SyntaxKind::UnknownToken,
        SyntaxKind::ReservedWord,
        SyntaxKind::Builtin,
        SyntaxKind::Command,
        SyntaxKind::CommandSeparator,
        SyntaxKind::Path,
        SyntaxKind::PathPrefix,
        SyntaxKind::SingleQuotedArgument,
        SyntaxKind::DoubleQuotedArgument,
        SyntaxKind::Variable,
        SyntaxKind::CommandSubstitution,
        SyntaxKind::SingleHyphenOption,
        SyntaxKind::DoubleHyphenOption,
        SyntaxKind::Assign,
        SyntaxKind::Redirection,
        SyntaxKind::Comment,
    ]
    .into_iter()
    .find(|kind| kind.style_key() == key)
}

fn default_styles() -> HashMap<SyntaxKind, Style> {
    HashMap::from([
        (SyntaxKind::Default, Style::new()),
        (SyntaxKind::UnknownToken, Style::new().fg(Color::Red)),
        (
            SyntaxKind::ReservedWord,
            Style::new().bold().fg(Color::Purple),
        ),
        (SyntaxKind::Builtin, Style::new().fg(Color::Cyan)),
        (SyntaxKind::Command, Style::new().fg(Color::Green)),
        (SyntaxKind::CommandSeparator, Style::new().bold()),
        (SyntaxKind::Path, Style::new().underline().fg(Color::Cyan)),
        (SyntaxKind::PathPrefix, Style::new().fg(Color::Cyan)),
        (
            SyntaxKind::SingleQuotedArgument,
            Style::new().fg(Color::Yellow),
        ),
        (
            SyntaxKind::DoubleQuotedArgument,
            Style::new().fg(Color::Yellow),
        ),
        (SyntaxKind::Variable, Style::new().fg(Color::LightPurple)),
        (
            SyntaxKind::CommandSubstitution,
            Style::new().fg(Color::LightPurple),
        ),
        (SyntaxKind::SingleHyphenOption, Style::new().fg(Color::Blue)),
        (SyntaxKind::DoubleHyphenOption, Style::new().fg(Color::Blue)),
        (SyntaxKind::Assign, Style::new().fg(Color::LightCyan)),
        (SyntaxKind::Redirection, Style::new().fg(Color::Yellow)),
        (SyntaxKind::Comment, Style::new().fg(Color::DarkGray)),
    ])
}

#[cfg(test)]
#[path = "syntax_highlighting_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "syntax_highlighting_perf_tests.rs"]
mod perf_tests;

#[cfg(test)]
#[path = "syntax_highlighting_bench.rs"]
mod bench;
