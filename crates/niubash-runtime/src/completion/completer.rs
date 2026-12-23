// Custom completer for WinSH
// Integrates command, path, and variable completion

use crate::completion::command::CommandCompleter;
use crate::completion::external::{CommandCompletionPlugin, CommandDef, ExternalCompletionPlugin};
use crate::completion::path::{
    entry_is_executable, uncached_listing, DirCacheHandle, DirListingCache, ListedKind,
    PathCompleter, SessionKey,
};
use crate::completion::variables::VariableCompleter;
use crate::completion::{
    CompletionBehavior, CompletionContext, CompletionPlugin, CompletionResult,
};
use ruline::{Completer, CompletionResult as ReedlineCompletionResult, Span, Suggestion};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// Live-PATH probe memo shared with the syntax highlighter (niubash#574).
///
/// Command names absent from the highlighter's startup snapshot are probed
/// against the session's current PATH and remembered here. Entries are keyed
/// by an environment fingerprint (PATH + PATHEXT + the serialized `hash`
/// table); a fingerprint change — a PATH assignment or any `hash` mutation —
/// retires the memo instead of serving stale answers. The shell also clears
/// the memo explicitly after `hash` / `wpm` command lines, since a package
/// install changes the filesystem without touching any fingerprinted env.
///
/// Beneath the per-name memo sits a scanned image of the whole PATH
/// (niubash#1208): the first probe under a new index key enumerates every
/// PATH directory once and remembers the resolvable file names, so any
/// later name — hit or miss — is answered from the image instead of
/// re-walking the directories. Typing a command paints once per keystroke
/// and each growing prefix is a distinct name, so the walked probe cost
/// scaled with PATH length on every keystroke; the image makes it flat.
#[derive(Debug, Default)]
pub struct CommandProbe {
    fingerprint: Option<String>,
    results: HashMap<String, bool>,
    probes: usize,
    index: Option<PathIndex>,
}

/// A scanned image of one PATH: the file name of every regular file in
/// every PATH directory, in [`path_index_name`] storage form. Paired with
/// the key of the inputs it was scanned from (PATH + PATHEXT + the
/// serialized `hash` table); a key mismatch means the image is stale and
/// the next probe rebuilds it. Presence in the image is the positive
/// cache and absence the negative cache, so both answers are O(1) once
/// the image exists (niubash#1208).
#[derive(Debug)]
struct PathIndex {
    key: String,
    names: HashSet<String>,
}

/// Storage form of a file name in the PATH image. Windows resolution is
/// case-insensitive, so names fold to lowercase there; everywhere else
/// the on-disk spelling is authoritative.
pub(crate) fn path_index_name(name: &str) -> String {
    if cfg!(windows) {
        name.to_lowercase()
    } else {
        name.to_string()
    }
}

impl CommandProbe {
    /// The memoized answer for `command`, or `None` when the name was never
    /// probed under the current fingerprint. A fingerprint mismatch retires
    /// every remembered answer.
    pub fn lookup(&mut self, fingerprint: &str, command: &str) -> Option<bool> {
        self.retire_stale(fingerprint);
        self.results.get(command).copied()
    }

    /// Record a probe outcome. The probe ran under this fingerprint, so a
    /// fingerprint that moved between `lookup` and `store` drops the result
    /// rather than memoizing an answer the current env never produced.
    pub fn store(&mut self, fingerprint: &str, command: &str, known: bool) {
        if self.fingerprint.as_deref() == Some(fingerprint) {
            self.results.insert(command.to_string(), known);
        }
    }

    /// Forget every remembered answer (explicit invalidation hook).
    /// The PATH image goes too: the lines this hook answers to install
    /// or remove commands under an unchanged PATH, which is exactly
    /// the image's blind spot.
    pub fn clear(&mut self) {
        self.results.clear();
        self.index = None;
    }

    /// The indexed answer for `command` under `key`, or `None` when no
    /// image exists for that key yet. The candidate names are the same
    /// ones the walked probe stats (`command` plus each extension), so
    /// the indexed answer equals the walked answer for every name.
    pub fn lookup_index(&self, key: &str, command: &str, extensions: &[String]) -> Option<bool> {
        let index = self.index.as_ref()?;
        if index.key != key {
            return None;
        }
        Some(extensions.iter().any(|ext| {
            index
                .names
                .contains(&path_index_name(&format!("{command}{ext}")))
        }))
    }

    /// Install a freshly scanned PATH image under `key`, replacing any
    /// older image. `names` must already be in [`path_index_name`]
    /// storage form.
    pub fn store_index(&mut self, key: &str, names: HashSet<String>) {
        self.index = Some(PathIndex {
            key: key.to_string(),
            names,
        });
    }

    /// Number of live probes performed — memoization evidence for tests.
    pub fn probe_count(&self) -> usize {
        self.probes
    }

    /// Count one live probe (one filesystem walk for one command name).
    pub fn note_probe(&mut self) {
        self.probes += 1;
    }

    fn retire_stale(&mut self, fingerprint: &str) {
        if self.fingerprint.as_deref() == Some(fingerprint) {
            return;
        }
        self.fingerprint = Some(fingerprint.to_string());
        self.results.clear();
    }
}

/// State shared with completer: the host-owned faces only. The
/// engine-owned inputs (variable table, function names, open
/// fds) are NOT mirrored here — since GAP-4 (niubash#863) the
/// completer captures them live from `Session::completion_view`.
/// What remains is host-owned: the fallback directory and `/tmp`
/// base, the resolved behavior, the plugin table, the probe
/// memo, and the alias names (host alias map is their source).
pub struct CompletionState {
    pub current_dir: PathBuf,
    pub aliases: HashSet<String>,
    /// The backing directory for the session's `/tmp`, resolved by
    /// the engine from the session env (session TMPDIR wins) and
    /// refreshed by `Shell::update_completion_state`; the path
    /// completer and the highlighter root `/tmp` spellings here
    /// (niubash#627 G2). Starts at the process temp dir, the
    /// pre-sync fallback. The resolver face is GAP-5's object.
    pub tmp_base: PathBuf,
    pub behavior: CompletionBehavior,
    /// Registered completion plugins (e.g. command completion, external tool completion)
    pub plugins: Vec<Arc<dyn CompletionPlugin>>,
    /// Live-probe memo consulted by the syntax highlighter (niubash#574).
    pub command_probe: CommandProbe,
    /// User completion directories already loaded into the external plugin,
    /// kept so the external plugin can be rebuilt when bundle definitions
    /// change without losing user overrides.
    completion_dirs: Vec<PathBuf>,
    /// niubash#747: session-scoped directory-listing cache shared by
    /// every query this state serves. Each query borrows it through a
    /// `DirCacheHandle` stamped with the query's session key, so the
    /// path completer and the cwd command-slot overlay enumerate a
    /// directory at most once per completion session instead of
    /// re-walking (and re-statting) it per keystroke.
    pub dir_cache: Arc<Mutex<DirListingCache>>,
}

impl CompletionState {
    pub fn new(current_dir: PathBuf) -> Self {
        Self {
            current_dir,
            aliases: HashSet::new(),
            tmp_base: std::env::temp_dir(),
            behavior: CompletionBehavior::default(),
            plugins: Vec::new(),
            command_probe: CommandProbe::default(),
            completion_dirs: Vec::new(),
            dir_cache: Arc::new(Mutex::new(DirListingCache::default())),
        }
    }

    /// Register a completion plugin
    pub fn add_plugin(&mut self, plugin: Arc<dyn CompletionPlugin>) {
        plugin.on_init();
        self.plugins.push(plugin);
    }

    /// Load completion definitions from a list of directories.
    /// Each directory is scanned for `<cmd>.toml` and `<cmd>.bash` files.
    /// Also registers the `CommandCompletionPlugin` if not already present.
    pub fn load_completion_dirs(&mut self, dirs: &[PathBuf]) {
        self.load_completion_dirs_with_definitions(dirs, Vec::new());
    }

    /// Load translated definitions before user directories, so native TOML
    /// files remain the highest-priority override surface.
    pub fn load_completion_dirs_with_definitions(
        &mut self,
        dirs: &[PathBuf],
        definitions: Vec<CommandDef>,
    ) {
        self.load_completion_dirs_with_bundle_and_definitions(dirs, Vec::new(), definitions);
    }

    /// Load official bundle definitions over compiled fallback, then translated
    /// compatibility definitions, then user directories as the final override.
    pub fn load_completion_dirs_with_bundle_and_definitions(
        &mut self,
        dirs: &[PathBuf],
        bundle_definitions: Vec<CommandDef>,
        definitions: Vec<CommandDef>,
    ) {
        let has_command_plugin = self
            .plugins
            .iter()
            .any(|p| p.name() == "command-completion");
        if !has_command_plugin {
            self.add_plugin(Arc::new(CommandCompletionPlugin));
        }
        let mut external = ExternalCompletionPlugin::new();
        external.replace_definitions(bundle_definitions);
        external.load_definitions(definitions);
        for dir in dirs {
            external.load_dir(dir);
        }
        self.completion_dirs = dirs.to_vec();
        // Replace an existing external plugin in place so a second load (the
        // rc-declared NIU_COMPDEFS directories after Shell::new seeded the
        // config layer, issue #306) rebuilds the same slot instead of
        // stacking a duplicate plugin that would emit every candidate twice.
        if let Some(slot) = self.plugins.iter_mut().rev().find(|p| {
            p.as_any()
                .downcast_ref::<ExternalCompletionPlugin>()
                .is_some()
        }) {
            *slot = Arc::new(external);
        } else {
            self.add_plugin(Arc::new(external));
        }
    }

    /// Collect command names known to loaded completion plugins.
    ///
    /// External TOML definitions (from oh-my-niu, user overrides, etc.)
    /// register command names that the syntax highlighter should treat as
    /// valid even when the binary is extensionless and not in the
    /// compiled-in command set.
    /// Whether a loaded completion plugin defines `name` — the
    /// allocation-free form of `plugin_command_names().contains(..)`
    /// the highlighter asks on every paint. `ignore_ascii_case`
    /// follows the host's command-name folding (Windows only).
    pub fn has_plugin_command(&self, name: &str, ignore_ascii_case: bool) -> bool {
        self.plugins.iter().any(|plugin| {
            plugin
                .as_any()
                .downcast_ref::<ExternalCompletionPlugin>()
                .is_some_and(|ext| ext.has_definition(name, ignore_ascii_case))
        })
    }

    pub fn plugin_command_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        for plugin in &self.plugins {
            // ExternalCompletionPlugin exposes definition_names()
            // via downcast. CommandCompletionPlugin has no extra names.
            if let Some(ext) = plugin.as_any().downcast_ref::<ExternalCompletionPlugin>() {
                names.extend(ext.definition_names().into_iter().map(str::to_string));
            }
        }
        names
    }
}

/// One of GNU bash's context-specific completion entry points
/// (bashline.c `bash_complete_command` / `bash_complete_variable` /
/// `bash_complete_filename`, installed by `rl_add_defun` at
/// bashline.c:504-514). Each uses the same completion engine as TAB
/// but pins the candidate source instead of letting the cursor's
/// position choose it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpecificCompletion {
    /// `complete-command` — command names (builtins, PATH, aliases,
    /// functions), `command_word_completion_function` (bashline.c:2005).
    Command,
    /// `complete-variable` — variable names, `variable_completion_function`
    /// (bashline.c:2568).
    Variable,
    /// `complete-filename` — filenames, `rl_filename_completion_function`
    /// (complete.c), with the filename word-break set bash installs for
    /// this entry point (bashline.c:3914).
    Filename,
    /// `complete-username` — user names, `rl_username_completion_function`
    /// (complete.c:2377, `getpwent`; see [`crate::completion::sources`]).
    Username,
    /// `complete-hostname` — host names, `hostname_completion_function`
    /// (bashline.c:2626, `/etc/hosts`).
    Hostname,
    /// `complete-into-braces` — filename matches compressed into one
    /// csh-style brace expression (bashline.c:3795 `bash_brace_completion`,
    /// bracecomp.c).
    Brace,
    /// `glob-complete-word` — bashline.c:4068 `bash_glob_complete_word`
    /// globs the word (with `*` appended, as `rl_explicit_arg` does in
    /// emacs mode) through `shell_glob_filename`, then completes against
    /// those matches through the ordinary completion machinery.
    Glob,
}

/// The host-spelled faces of one completion call, captured by
/// `Shell::completion_host_faces` before the attempt opens
/// (GAP-7, niubash#863): the current directory in host form, the
/// `/tmp` base, the resolved behavior, the alias names, and the
/// compdef registry. The engine-owned faces are NOT here — the
/// pipeline reads them live through the open attempt's
/// `session()` for the attempt's duration (the GAP-4 capture's
/// `view` component is exactly that read).
pub(crate) struct CompletionHostFaces {
    pub current_dir: PathBuf,
    pub tmp_base: PathBuf,
    pub behavior: CompletionBehavior,
    pub aliases: HashSet<String>,
    pub compdefs: Vec<(String, String)>,
}

/// One open completion attempt plus the host faces captured for
/// it — the pipeline's engine source while the attempt lives.
/// Drivers (GAP-7, niubash#863) open the guard through
/// `Session::begin_completion_attempt` and hand it down; every
/// engine read and execution of the call routes through it.
pub(crate) struct AttemptRun<'a, 's> {
    pub attempt: &'a mut rubash::api::CompletionAttempt<'s>,
    pub faces: &'a CompletionHostFaces,
}

/// The inputs of one completion call. Without an attempt the
/// engine-owned inputs are empty — what the attempt-dependent
/// faces already observed in that shape, now extended to the
/// variable / function / fd faces the retired snapshot used to
/// keep serving there (GAP-4, niubash#863).
struct CompletionInputs {
    current_dir: PathBuf,
    env_vars: HashMap<String, String>,
    aliases: HashSet<String>,
    functions: HashSet<String>,
    open_fds: Vec<u32>,
    tmp_base: PathBuf,
    behavior: CompletionBehavior,
    plugins: Vec<Arc<dyn CompletionPlugin>>,
    dir_cache: Arc<Mutex<DirListingCache>>,
}

/// Custom completer for WinSH
pub struct NiubashCompleter {
    state: Arc<Mutex<CompletionState>>,
    /// GAP-7 (niubash#863): the editor flavor's handle on the
    /// REPL's shell. A completer carrying it opens one
    /// `Session::begin_completion_attempt` guard per `complete` /
    /// `complete_specific` call (through `Shell::drive_completion`)
    /// and routes every engine read and execution of the call
    /// through that guard. `None` for standalone completers (unit
    /// probes, one-shot diagnostics): their engine-owned inputs
    /// stay empty — exactly what the retired thread-local bridge's
    /// absence produced on those surfaces.
    shell: Option<crate::shell::EditorShellHandle>,
}

impl NiubashCompleter {
    /// Create a new completer with shared state
    pub fn new(state: Arc<Mutex<CompletionState>>) -> Self {
        Self { state, shell: None }
    }

    /// Create a completer that drives completion attempts on the
    /// REPL's shell (GAP-7, niubash#863): the line editor's
    /// instances and the REPL's specific-completion driver. The
    /// handle's safety contract is documented on
    /// `EditorShellHandle`.
    pub fn with_shell(
        state: Arc<Mutex<CompletionState>>,
        shell: std::rc::Rc<std::cell::RefCell<crate::shell::Shell>>,
    ) -> Self {
        Self {
            state,
            shell: Some(crate::shell::EditorShellHandle::new(shell)),
        }
    }

    /// Assemble the inputs of one completion call: host-owned
    /// faces from the shared state (niubash#833 poison recovery);
    /// with an attempt open, the engine-owned faces from the
    /// attempt's live `Session::completion_view` and the host
    /// faces captured for the attempt (GAP-7, niubash#863 — the
    /// GAP-4 bridge capture's two halves, taken from their owners).
    fn capture_inputs(
        &self,
        engine: Option<(&rubash::api::CompletionAttempt<'_>, &CompletionHostFaces)>,
    ) -> CompletionInputs {
        let mut inputs = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            CompletionInputs {
                current_dir: state.current_dir.clone(),
                env_vars: HashMap::new(),
                aliases: state.aliases.clone(),
                functions: HashSet::new(),
                open_fds: Vec::new(),
                tmp_base: state.tmp_base.clone(),
                behavior: state.behavior,
                plugins: state.plugins.clone(),
                dir_cache: state.dir_cache.clone(),
            }
        };
        if let Some((attempt, faces)) = engine {
            let view = attempt.session().completion_view();
            inputs.current_dir = faces.current_dir.clone();
            inputs.env_vars = view.env.into_iter().collect();
            inputs.aliases = faces.aliases.clone();
            inputs.functions = view.functions.into_iter().collect();
            inputs.open_fds = view.open_fds;
            inputs.tmp_base = faces.tmp_base.clone();
            inputs.behavior = faces.behavior;
        }
        inputs
    }

    /// Return plain suggestions for internal probes and tests.
    ///
    /// A completer carrying the editor shell handle drives the
    /// call through one completion attempt on that shell; a
    /// standalone completer runs the same pipeline with no engine
    /// source.
    pub fn complete(&mut self, input: &str, cursor_pos: usize) -> Vec<Suggestion> {
        if let Some(handle) = self.shell.clone() {
            return handle.with_shell_mut(|shell| shell.drive_completion(self, input, cursor_pos));
        }
        self.complete_input(None, input, cursor_pos)
    }

    /// Complete through a caller-opened attempt (GAP-7,
    /// niubash#863): the driver owns the guard — the probe surface
    /// and nested-completion drivers — and every engine read and
    /// execution of this call routes through it.
    pub(crate) fn complete_with_attempt(
        &mut self,
        attempt: &mut rubash::api::CompletionAttempt<'_>,
        faces: &CompletionHostFaces,
        input: &str,
        cursor_pos: usize,
    ) -> Vec<Suggestion> {
        self.complete_input(Some(AttemptRun { attempt, faces }), input, cursor_pos)
    }

    /// Look up `name` in a session env snapshot, case-insensitively:
    /// Windows session envs carry `Path`/`PATHEXT` under varying
    /// casings, and the snapshot preserves the stored spelling.
    fn session_env_value(
        env_vars: &std::collections::HashMap<String, String>,
        name: &str,
    ) -> Option<String> {
        env_vars
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone())
    }

    /// Complete INPUT at CURSOR_POS with one pinned GNU completion
    /// source (see [`SpecificCompletion`]). This bypasses
    /// `complete_input`'s position-driven source choice only; every
    /// candidate comes from the same real completer/plugin table the
    /// TAB path uses, and the returned suggestions carry the same
    /// word span and whitespace policy.
    pub fn complete_specific(
        &mut self,
        mode: SpecificCompletion,
        input: &str,
        cursor_pos: usize,
    ) -> Vec<Suggestion> {
        if let Some(handle) = self.shell.clone() {
            return handle.with_shell_mut(|shell| {
                shell.drive_completion_specific(self, mode, input, cursor_pos)
            });
        }
        self.complete_specific_with_engine(None, mode, input, cursor_pos)
    }

    /// [`Self::complete_specific`] through a caller-opened attempt
    /// (GAP-7, niubash#863); see [`Self::complete_with_attempt`].
    pub(crate) fn complete_specific_with_attempt(
        &mut self,
        attempt: &mut rubash::api::CompletionAttempt<'_>,
        faces: &CompletionHostFaces,
        mode: SpecificCompletion,
        input: &str,
        cursor_pos: usize,
    ) -> Vec<Suggestion> {
        self.complete_specific_with_engine(
            Some(AttemptRun { attempt, faces }),
            mode,
            input,
            cursor_pos,
        )
    }

    fn complete_specific_with_engine(
        &mut self,
        mut engine: Option<AttemptRun<'_, '_>>,
        mode: SpecificCompletion,
        input: &str,
        cursor_pos: usize,
    ) -> Vec<Suggestion> {
        // GAP-7 (niubash#863): the engine-owned inputs are captured
        // live through the open attempt, not read from a per-line
        // snapshot; the host-owned faces come from the shared state
        // (with niubash#833 poison recovery, as before).
        let CompletionInputs {
            current_dir,
            env_vars,
            aliases,
            functions,
            open_fds,
            tmp_base,
            behavior,
            dir_cache,
            ..
        } = self.capture_inputs(engine.as_ref().map(|run| (&*run.attempt, run.faces)));

        let cursor_pos = cursor_pos.min(input.len());
        let mut context = CompletionContext::with_behavior(
            current_dir.clone(),
            input.to_string(),
            cursor_pos,
            behavior,
        );
        // GAP-9 (niubash#863): the context's lexical methods read
        // the token view of the attempt's session (derived in its
        // posix mode); a session-less call leaves the field unset
        // and the methods derive the view from the completion
        // module's stateless oracle instead.
        if let Some(run) = engine.as_ref() {
            context.token_view = Some(run.attempt.session().token_view(input));
        }
        context.open_fds = open_fds;
        context.tmp_base = tmp_base;
        context.file_colors = Some(crate::completion::FileColors::from_env_vars(&env_vars));
        // niubash#839/#845: producers resolving tools must see the
        // session's PATH/PATHEXT (the snapshot this context was built
        // from), not the process env.
        context.session_path = Self::session_env_value(&env_vars, "PATH");
        context.session_pathext = Self::session_env_value(&env_vars, "PATHEXT");
        context.dir_cache = Some(DirCacheHandle::with_shared(
            dir_cache,
            SessionKey::new(current_dir, String::new()),
        ));

        let result =
            match mode {
                SpecificCompletion::Command => {
                    let word = context.get_current_word().unwrap_or_default();
                    let mut matches = CommandCompleter::get_all_commands();
                    matches.extend(aliases);
                    matches.extend(functions);
                    matches.sort();
                    matches.dedup();
                    matches.retain(|command| context.behavior.matches(command, &word));
                    (!matches.is_empty()).then(|| CompletionResult::new(matches))
                }
                SpecificCompletion::Variable => {
                    let word = context.get_current_word().unwrap_or_default();
                    VariableCompleter::complete_names(&word, &env_vars)
                }
                SpecificCompletion::Filename => PathCompleter::complete(&context).ok().flatten(),
                SpecificCompletion::Username => {
                    let word = context.get_current_word().unwrap_or_default();
                    crate::completion::sources::complete_username(&word)
                }
                SpecificCompletion::Hostname => {
                    let word = context.get_current_word().unwrap_or_default();
                    crate::completion::sources::complete_hostname(&word)
                }
                // bracecomp.c `bash_brace_completion`: complete filenames
                // first, then collapse the raw match list into one brace
                // expression. GNU turns off filename quoting here and quotes
                // each inserted substring itself, so undo the path
                // completer's shell quoting before compressing.
                SpecificCompletion::Brace => PathCompleter::complete(&context)
                    .ok()
                    .flatten()
                    .and_then(|result| {
                        let mut names: Vec<String> = result
                            .completions
                            .iter()
                            .map(|value| crate::completion::path::unescape_shell_path(value))
                            .collect();
                        names.sort();
                        names.dedup();
                        crate::completion::brace::compress_braces(&names)
                            .map(|compressed| CompletionResult::new(vec![compressed]))
                    }),
                // bashline.c:4068 `bash_glob_complete_word`: in emacs mode
                // `rl_explicit_arg = 1` makes `glob_complete_word` append a
                // `*` to the word before `shell_glob_filename`, then the
                // ordinary `rl_complete_internal` machinery completes
                // against the resulting file names. The engine's pathname
                // expansion is the glob source; no second glob engine.
                SpecificCompletion::Glob => {
                    let word = context.get_current_word().unwrap_or_default();
                    let pattern = format!("{word}*");
                    let matches = engine
                        .as_mut()
                        .map(|run| run.attempt.session().glob_filename(&pattern))
                        .unwrap_or_default();
                    (!matches.is_empty()).then(|| CompletionResult::new(matches))
                }
            };

        match result {
            Some(result) => self.format_completions_for(result, &context),
            None => Vec::new(),
        }
    }

    /// Complete input
    fn complete_input(
        &mut self,
        mut engine: Option<AttemptRun<'_, '_>>,
        input: &str,
        cursor_pos: usize,
    ) -> Vec<Suggestion> {
        // GAP-7 (niubash#863): live capture through the open
        // attempt, as in `complete_specific` (niubash#833 poison
        // recovery for the host-owned faces lives in
        // `capture_inputs`).
        let CompletionInputs {
            current_dir,
            env_vars,
            aliases,
            functions,
            open_fds,
            tmp_base,
            behavior,
            plugins,
            dir_cache,
        } = self.capture_inputs(engine.as_ref().map(|run| (&*run.attempt, run.faces)));

        let mut context = CompletionContext::with_behavior(
            current_dir.clone(),
            input.to_string(),
            cursor_pos,
            behavior,
        );
        // GAP-9 (niubash#863): the context's lexical methods read
        // the token view of the attempt's session (derived in its
        // posix mode); a session-less call leaves the field unset
        // and the methods derive the view from the completion
        // module's stateless oracle instead.
        if let Some(run) = engine.as_ref() {
            context.token_view = Some(run.attempt.session().token_view(input));
        }
        context.open_fds = open_fds;
        context.tmp_base = tmp_base;
        // niubash#747: lend the query the session's listing cache.
        // The session key is this query's current directory plus the
        // line up to the word being completed — stable while the user
        // types/filters inside the word, retired when a new word or
        // command line starts.
        let word_start = context
            .current_word_span()
            .map(|(start, _)| start)
            .unwrap_or_else(|| {
                crate::completion::floor_char_boundary(input, cursor_pos.min(input.len()))
            });
        let line_stem = input[..word_start].to_string();
        context.dir_cache = Some(DirCacheHandle::with_shared(
            dir_cache,
            SessionKey::new(current_dir, line_stem),
        ));
        // niubash#743: the session's LS_COLORS table, resolved per
        // completion call so a fresh `export LS_COLORS=…` takes effect
        // on the next TAB without an editor rebuild.
        context.file_colors = Some(crate::completion::FileColors::from_env_vars(&env_vars));
        // niubash#839/#845: producers resolving tools must see the
        // session's PATH/PATHEXT (the snapshot this context was built
        // from), not the process env.
        context.session_path = Self::session_env_value(&env_vars, "PATH");
        context.session_pathext = Self::session_env_value(&env_vars, "PATHEXT");
        let mut all_suggestions = Vec::new();

        // GNU programmable completion owns a command's arguments whenever a
        // compspec is registered (`complete`, bash-completion, an inputrc
        // rule). Decide that once, up front: the static definition tables
        // and the path fallback are overlays for commands WITHOUT a
        // compspec, and must not be merged into its candidates.
        // B5-11 (niubash#863): the gate asks the engine about the
        // POSITION — `Session::has_compspec_at(input, cursor_pos)` —
        // not the command name. The `-E` empty line has no command
        // and the `-I` initial word IS the command being completed,
        // so the name form (`has_compspec`) cannot answer either;
        // it also cannot tell `"   "`@0 (empty-line arm, `-E`) from
        // `"   "`@3 (empty command word, `-I`). The position form
        // answers with the same split the generation path uses, so
        // the gate and the candidates cannot disagree (niubash#830's
        // segment awareness — probe the command word of the cursor's
        // segment, not the first token of the whole line — lives in
        // the engine's split now).
        let has_compspec = engine
            .as_ref()
            .is_some_and(|run| run.attempt.session().has_compspec_at(input, cursor_pos));

        // Shell-function completions (`NIU_COMPDEFS`): only available
        // while a completion attempt is open on the shell. Skipped
        // when a compspec owns the command (niubash#836): GNU precedence
        // gives the compspec the command's arguments outright, and
        // merging the compdef's candidates into its set produced
        // silently wrong candidate lists.
        if !has_compspec {
            if let Some(result) = compdef_suggestions(&context, engine.as_mut()) {
                all_suggestions.extend(self.format_completions_for(result, &context));
            }
        }

        // At command position, also surface matching entries from the current
        // working directory ahead of PATH command matches. This mirrors the
        // Windows-shell expectation that `win` in a folder containing
        // `./niubash/` should offer `./niubash/` first, instead of only showing
        // PATH executables like `winver` or `winrm`. Only entries that could
        // actually run from the command slot qualify — directories and
        // executable files (niubash#671); plain data files are not commands
        // and readline/GNU never offer them here.
        //
        // B5-11 (niubash#863, ruling Q-C (i)): when a compspec governs
        // the position, its answer REPLACES default completion (GNU
        // `rl_attempted_completion_over=1`), so the three command-
        // position overlays — cwd, alias, function — stay out of the
        // candidate set, exactly like the compdef/plugin/path
        // suppressions above. The `-o default` / `-o bashdefault`
        // pass-through is NOT the host's job to re-add: the engine's
        // `complete_detailed` outcome already carries it (rubash
        // complete.rs: the empty-result fallback runs
        // `bash_default_candidates` / the filename set inside the
        // attempt, and `CompletionPolicy.filenames_intent` records
        // when `-o default` sourced filename candidates), so the host
        // takes the outcome as the complete answer.
        let cwd_path_suggestions = if has_compspec {
            Vec::new()
        } else {
            self.cwd_path_suggestions_at_command_position(&context)
        };
        let alias_suggestions = if has_compspec {
            Vec::new()
        } else {
            self.alias_suggestions_at_command_position(&context, &aliases)
        };
        let function_suggestions = if has_compspec {
            Vec::new()
        } else {
            self.function_suggestions_at_command_position(&context, &functions)
        };

        // Try each plugin in order; only the first non-None result is used.
        // Skipped when a compspec owns the command (GNU precedence).
        for plugin in plugins.iter().filter(|_| !has_compspec) {
            if let Some(result) = plugin.complete(&context) {
                // Found a result, format it
                let formatted = self.format_completions_for(result, &context);
                all_suggestions.extend(formatted);
            }
        }

        // Current-directory paths take priority over PATH commands so users can
        // complete local files and directories without typing `./` first.
        if !cwd_path_suggestions.is_empty() {
            let mut combined = cwd_path_suggestions;
            combined.extend(alias_suggestions.clone());
            combined.extend(function_suggestions.clone());
            combined.extend(all_suggestions);
            all_suggestions = combined;
        } else if !alias_suggestions.is_empty() {
            let mut combined = alias_suggestions;
            combined.extend(function_suggestions.clone());
            combined.extend(all_suggestions);
            all_suggestions = combined;
        } else if !function_suggestions.is_empty() {
            let mut combined = function_suggestions;
            combined.extend(all_suggestions);
            all_suggestions = combined;
        }

        // Fallback to built-in path/variable/command completers
        if all_suggestions.is_empty() {
            if context.is_variable_completion() {
                if let Ok(Some(result)) = VariableCompleter::complete(&context, &env_vars) {
                    return self.format_completions_for(result, &context);
                }
            }
            if context.is_path_completion() && !has_compspec {
                if let Ok(Some(result)) = PathCompleter::complete(&context) {
                    all_suggestions.extend(self.format_completions_for(result, &context));
                }
            }
        }

        // GNU programmable completion (rubash engine): when the command has a
        // compspec registered via the `complete` builtin, argument candidates
        // come from the attempt's `complete_detailed` (GAP-7, niubash#863:
        // the guard form of `Session::complete_detailed`). The
        // completion *engine* lives in rubash while niubash keeps its
        // cwd-priority, common-command, and file overlays for everything else.
        // The `has_compspec` gate keeps this free for commands without a
        // compspec (the hook's fallback would rescan PATH uncached and emit
        // raw-unquoted file names that duplicate the path completer above).
        {
            if has_compspec {
                if let Some(run) = engine.as_mut() {
                    let outcome = run.attempt.complete_detailed(input, cursor_pos);
                    if !outcome.candidates.is_empty() {
                        // niubash#837: carry the engine's per-candidate
                        // descriptions and the attempt's insert policy
                        // through instead of dropping them at the
                        // bridge — Candidate.description used to be
                        // discarded here (`.map(|c| c.text)`), and the
                        // policy (rubash#2573's CompletionPolicy) never
                        // reached the renderer's append-whitespace
                        // decision at all.
                        //
                        // GAP-11 (niubash#863): the kind rides the
                        // same channel. Engine candidates are painted
                        // through the session's LS_COLORS table by
                        // kind, exactly like host-produced filename
                        // candidates — and a directory the engine
                        // classified gets its trailing `/` from the
                        // KIND, not from a text-shape guess: the
                        // engine never appends one, so the old guess
                        // (`should_append_completion_whitespace`,
                        // which only withholds the space for text
                        // ending in `/`) appended a space to every
                        // engine-produced directory. With the slash
                        // in the text the shared append rule fires
                        // correctly; unmarked candidates (`None`)
                        // keep the old behavior — the GNU-faithful
                        // display-side fallback, never a fabricated
                        // class.
                        let mut texts = Vec::new();
                        let mut descriptions = Vec::new();
                        let mut styles = Vec::new();
                        for candidate in outcome.candidates {
                            let mut text = candidate.text;
                            if candidate.kind == Some(crate::completion::CandidateKind::Directory)
                                && !text.ends_with('/')
                                && !text.ends_with('\\')
                            {
                                text.push('/');
                            }
                            styles.push(candidate.kind.and_then(|kind| {
                                context
                                    .file_colors
                                    .as_ref()
                                    .and_then(|colors| colors.style_for(kind, &text))
                            }));
                            texts.push(text);
                            descriptions.push(candidate.description);
                        }
                        let mut result = CompletionResult::with_descriptions(texts, descriptions);
                        result.styles = styles;
                        result.suppress_append = outcome.policy.suppress_append;
                        let mut suggestions = self.format_completions_for(result, &context);
                        // A compspec can return just the part after a word break
                        // (e.g. ssh.bash returns /path for scp user@host:/pa).
                        // The editor's shell-word span also includes the host.
                        let typed = input.get(word_start..cursor_pos).unwrap_or_default();
                        if let Some(prefix) = colon_completion_prefix(typed, &env_vars) {
                            // Either side may quote the host. Compare dequoted
                            // words, but edit at the raw prefix's byte offset.
                            let dequote = |text: &str| {
                                if !text.contains(['\'', '"', '\\']) {
                                    return None;
                                }
                                let view = run.attempt.session().token_view(text);
                                view.word_at(text.len())
                                    .filter(|word| word.start == 0)
                                    .map(|word| word.value.clone())
                            };
                            let plain = dequote(prefix);
                            let host = plain.as_deref().unwrap_or(prefix);
                            for suggestion in &mut suggestions {
                                let reply = &suggestion.value;
                                let full = reply.starts_with(prefix)
                                    || reply.starts_with(host)
                                    || (reply.contains(':')
                                        && dequote(reply).is_some_and(|s| s.starts_with(host)));
                                if !full {
                                    suggestion.span.start = word_start + prefix.len();
                                }
                            }
                        }
                        all_suggestions.extend(suggestions);
                    }
                }
            }
        }

        // Deduplicate by value, keeping the first occurrence so the
        // cwd-priority and compdef ordering above stays meaningful.
        let mut seen = HashSet::new();
        all_suggestions.retain(|s| seen.insert(s.value.clone()));

        all_suggestions
    }

    /// Build current-directory path suggestions when the cursor is at command
    /// position. Returns suggestions with the same `span` shape as the rest of
    /// the pipeline.
    fn cwd_path_suggestions_at_command_position(
        &self,
        context: &CompletionContext,
    ) -> Vec<Suggestion> {
        if !context.is_command_position() {
            return Vec::new();
        }
        let word = context.get_current_word().unwrap_or_default();
        // Skip flag-like input and explicit path indicators; those are handled
        // by the path completer with its own prefix preservation rules.
        if word.starts_with('-')
            || word.contains('/')
            || word.contains('\\')
            || word.starts_with('.')
        {
            return Vec::new();
        }

        // niubash#747: enumerate through the session's stat-free
        // listing cache — this overlay used to walk the cwd (and
        // stat every non-directory in it) on every query.
        let listing = match &context.dir_cache {
            Some(handle) => handle.listing(&context.current_dir),
            None => uncached_listing(&context.current_dir),
        };
        let Some(listing) = listing else {
            return Vec::new();
        };

        let mut candidates: Vec<CwdPathCandidate> = Vec::new();
        for entry in listing.entries() {
            let file_name = &entry.name;
            if !context.behavior.matches(file_name, &word) {
                continue;
            }
            let mut is_dir = entry.kind == ListedKind::Directory;
            // niubash#671: a non-directory qualifies for the command
            // slot only when it is executable — offering plain files
            // (`notes.txt`) as `./notes.txt` manufactures commands the
            // shell would never resolve at this position. The verdict
            // is the one per-entry check that needs metadata; the
            // session cache memoizes it (niubash#747).
            if !is_dir {
                let is_exec = match &context.dir_cache {
                    Some(handle) => handle.exec_verdict(&context.current_dir, file_name),
                    None => entry_is_executable(&context.current_dir, file_name),
                };
                if !is_exec {
                    continue;
                }
            }
            // GAP-11 (niubash#863): the FILTER above is unchanged —
            // a symlink still has to pass the exec verdict to be
            // offered at all — but its KIND follows the link: a
            // symlink-to-directory completes like a directory
            // (`./name/`, directory paint, no trailing space), the
            // same classification the engine's `-d` generation and
            // GNU's display stat (`path_isdir`, which follows
            // links) give it. One link-following stat, only for
            // symlink entries that already passed the gate — the
            // same shape path.rs's directories-only arm uses.
            if !is_dir && entry.kind == ListedKind::Symlink {
                is_dir = std::fs::metadata(context.current_dir.join(file_name))
                    .is_ok_and(|md| md.is_dir());
            }
            if file_name.starts_with('.') && !word.starts_with('.') {
                continue;
            }
            let escaped = shell_escape_path_segment(file_name);
            let value = if is_dir {
                format!("./{escaped}/")
            } else {
                format!("./{escaped}")
            };
            // niubash#743: these are real filesystem entries — paint
            // them through the session's LS_COLORS table too.
            let style = context.file_colors.as_ref().and_then(|colors| {
                colors.style_for(
                    if is_dir {
                        crate::completion::CandidateKind::Directory
                    } else {
                        crate::completion::CandidateKind::Executable
                    },
                    file_name,
                )
            });
            candidates.push(CwdPathCandidate {
                is_dir,
                value,
                style,
            });
        }

        if candidates.is_empty() {
            return Vec::new();
        }

        candidates.sort();
        candidates.dedup();

        let (span_start, span_end) = context
            .current_word_span()
            .unwrap_or((context.cursor_pos, context.cursor_pos));

        candidates
            .into_iter()
            .map(|candidate| Suggestion {
                append_whitespace: !candidate.is_dir,
                value: candidate.value,
                display_override: None,
                description: None,
                style: candidate.style,
                extra: None,
                span: Span {
                    start: span_start,
                    end: span_end,
                },
                match_indices: None,
            })
            .collect()
    }

    fn alias_suggestions_at_command_position(
        &self,
        context: &CompletionContext,
        aliases: &HashSet<String>,
    ) -> Vec<Suggestion> {
        if !context.is_command_position() {
            return Vec::new();
        }
        let Some(word) = context.get_current_word() else {
            return Vec::new();
        };
        if word.contains('/') || word.contains('\\') || word.starts_with('.') {
            return Vec::new();
        }

        let (span_start, span_end) = context
            .current_word_span()
            .unwrap_or((context.cursor_pos, context.cursor_pos));
        let mut candidates: Vec<_> = aliases
            .iter()
            .filter(|alias| context.behavior.matches(alias, &word))
            .cloned()
            .collect();
        candidates.sort();

        candidates
            .into_iter()
            .map(|candidate| Suggestion {
                value: candidate,
                display_override: None,
                description: Some("alias".to_string()),
                style: None,
                extra: None,
                span: Span {
                    start: span_start,
                    end: span_end,
                },
                append_whitespace: true,
                match_indices: None,
            })
            .collect()
    }

    fn function_suggestions_at_command_position(
        &self,
        context: &CompletionContext,
        functions: &HashSet<String>,
    ) -> Vec<Suggestion> {
        if !context.is_command_position() {
            return Vec::new();
        }
        let Some(word) = context.get_current_word() else {
            return Vec::new();
        };
        if word.contains('/') || word.contains('\\') || word.starts_with('.') {
            return Vec::new();
        }

        let (span_start, span_end) = context
            .current_word_span()
            .unwrap_or((context.cursor_pos, context.cursor_pos));
        let mut candidates: Vec<_> = functions
            .iter()
            .filter(|function| context.behavior.matches(function, &word))
            .cloned()
            .collect();
        candidates.sort();

        candidates
            .into_iter()
            .map(|candidate| Suggestion {
                value: candidate,
                display_override: None,
                description: Some("function".to_string()),
                style: None,
                extra: None,
                span: Span {
                    start: span_start,
                    end: span_end,
                },
                append_whitespace: true,
                match_indices: None,
            })
            .collect()
    }
    /// The only shaping entry (GAP-9, niubash#863): the span is a
    /// token-view derivation read from the pipeline's own context,
    /// which carries the attempt session's view — a fresh context
    /// here would re-derive it from the stateless oracle and could
    /// disagree with the context that produced the candidates
    /// (posix mode).
    fn format_completions_for(
        &self,
        result: CompletionResult,
        context: &CompletionContext,
    ) -> Vec<Suggestion> {
        let mut suggestions = Vec::new();
        let (span_start, span_end) = context
            .current_word_span()
            .unwrap_or((context.cursor_pos, context.cursor_pos));

        for (i, completion) in result.completions.iter().enumerate() {
            let description = result.descriptions.get(i).and_then(|d| d.as_deref());
            let style = result.styles.get(i).copied().flatten();

            suggestions.push(Suggestion {
                value: completion.clone(),
                display_override: result.displays.get(i).cloned().flatten(),
                description: description.map(|s| s.to_string()),
                style,
                extra: None,
                span: Span {
                    start: span_start,
                    end: span_end,
                },
                // A producer carrying an engine insert policy
                // (niubash#837: -o nospace via rubash's
                // CompletionPolicy) overrides the text-shape rule;
                // every other producer keeps it.
                append_whitespace: !result.suppress_append
                    && should_append_completion_whitespace(completion),
                match_indices: None,
            });
        }

        suggestions
    }
}

/// Keep the raw prefix through the last unquoted colon. Drive words
/// have `:` scoped out of COMP_WORDBREAKS by Shell::drive_completion.
fn colon_completion_prefix<'a>(typed: &'a str, env: &HashMap<String, String>) -> Option<&'a str> {
    if !typed.contains(':')
        || env
            .get("COMP_WORDBREAKS")
            .is_some_and(|breaks| !breaks.is_empty() && !breaks.contains(':'))
    {
        return None;
    }
    let mut prefix = None;
    let mut quote = None;
    let mut chars = typed.char_indices();
    while let Some((i, ch)) = chars.next() {
        match ch {
            '\\' if quote != Some('\'') => {
                chars.next();
            }
            _ if quote == Some(ch) => quote = None,
            '\'' | '"' if quote.is_none() => quote = Some(ch),
            ':' if quote.is_none() => prefix = Some(&typed[..=i]),
            _ => {}
        }
    }
    prefix
}

fn should_append_completion_whitespace(completion: &str) -> bool {
    let value = completion
        .trim_end_matches('"')
        .trim_end_matches('\'')
        .trim_end();
    !(value.ends_with('/') || value.ends_with('\\'))
}

/// Run a registered shell-function completion through the open
/// completion attempt and shape its candidates. The function is
/// resolved by the command word against the compdef registry the
/// driver captured into the attempt's host faces; its candidates
/// are filtered by the current word prefix. Without an attempt
/// there is no compdef source (the retired bridge's absence
/// produced the same `None`).
fn compdef_suggestions(
    context: &CompletionContext,
    engine: Option<&mut AttemptRun<'_, '_>>,
) -> Option<CompletionResult> {
    if context.is_command_position() {
        return None;
    }
    let engine = engine?;
    let command_word = command_words_before_cursor(context)?.first()?.clone();
    let cword = comp_cword(context);
    let function = engine
        .faces
        .compdefs
        .iter()
        .find(|(cmd, _)| cmd == &command_word)
        .map(|(_, function)| function.clone())?;

    // COMP_WORDS includes the word being completed, matching bash.
    // `command_words_before_cursor` splits the segment up to the cursor,
    // so its last element already IS the in-progress word when the cursor
    // sits inside one — pushing `current_word` again handed compdef
    // functions a duplicated final word (B5: `mycmd c` produced
    // NIU_COMP_WORDS "mycmd c c"). When the cursor follows whitespace,
    // the word being completed is the empty word after the last complete
    // word; it still occupies the COMP_CWORD slot, so append it as an
    // empty element (bash COMP_WORDS=(mycmd "") with COMP_CWORD=1).
    let mut words = command_words_before_cursor(context)?;
    let current_word = context.get_current_word().unwrap_or_default();
    let appending = context
        .input
        .get(..context.cursor_pos.min(context.input.len()))
        .and_then(|input| input.chars().last())
        .is_some_and(char::is_whitespace);
    if appending {
        words.push(String::new());
    }

    let entries = run_compdef_through_attempt(engine.attempt, &function, &words, cword);
    if entries.is_empty() {
        return None;
    }

    let mut completions = Vec::new();
    let mut descriptions = Vec::new();
    for (value, description) in entries {
        // niubash#851: honor the configured matcher (case sensitivity
        // and Prefix/Substring mode) like every other candidate
        // source — the hardcoded case-sensitive `starts_with` here
        // silently under-delivered compdef candidates under an
        // insensitive/substring configuration.
        if !current_word.is_empty()
            && !appending
            && !context.behavior.matches(&value, current_word.as_str())
        {
            continue;
        }
        completions.push(value);
        descriptions.push(description);
    }
    if completions.is_empty() {
        return None;
    }
    Some(CompletionResult::with_descriptions(
        completions,
        descriptions,
    ))
}

/// Run one compdef function through the open attempt's function
/// face (GAP-7, niubash#863) — the guard form of the retired
/// `Shell::run_compdef_function`, with the same contract:
///
/// The function sees the command line through `NIU_COMP_WORDS` (space
/// joined) and `NIU_COMP_CWORD` (bash COMP_CWORD semantics), passed
/// as the call's temporary env — the guard restores both when the
/// call returns. It writes back `NIU_COMP_RESULT` with one candidate
/// per line, shaped `value` or `value<TAB>description`. Compdef
/// functions must not print to stdout: completion runs while the
/// line editor owns the terminal. `NIU_COMP_RESULT` is deliberately
/// NOT unset here — the guard exposes no post-call mutation face —
/// the driver unsets it once the attempt drops
/// (`Shell::drive_completion`), before any later command can
/// observe it.
pub(crate) fn run_compdef_through_attempt(
    attempt: &mut rubash::api::CompletionAttempt<'_>,
    function: &str,
    words: &[String],
    cword: usize,
) -> Vec<(String, Option<String>)> {
    let joined = words.join(" ");
    if let Err(err) = attempt.call_function_with_env(
        function,
        std::iter::empty::<String>(),
        [
            ("NIU_COMP_WORDS", joined.as_str()),
            ("NIU_COMP_CWORD", cword.to_string().as_str()),
        ],
    ) {
        log::warn!("completion function '{}' failed: {}", function, err);
    }

    // The stored read (GAP-6's `variable_value`): the result
    // channel is a plain assignment by contract, where the stored
    // read and the retired method's expansion read agree; the
    // guard exposes no `&mut` variables view for the expansion
    // form.
    let result = attempt.session().variable_value("NIU_COMP_RESULT");

    result
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| match line.split_once('\t') {
            Some((value, description)) => (
                value.trim().to_string(),
                Some(description.trim().to_string()),
            ),
            None => (line.to_string(), None),
        })
        .collect()
}

/// Words of the current command segment before the cursor (the compdef
/// call's COMP_WORDS/COMP_CWORD inputs). Moved here from the retired
/// completion::runtime module — this file is their only consumer.
fn command_words_before_cursor(context: &CompletionContext) -> Option<Vec<String>> {
    // GAP-9 (niubash#863): the words are the token view's segment
    // derivation — the segment after the last top-level separator,
    // each word's dequoted value, from the one grammar. This
    // retires both the completer's private splitter and its
    // separator rescan: niubash#836's quoted-separator shapes
    // (`mycmd "a|b" <TAB>`) are the lexer's own verdicts now.
    let words: Vec<String> = context
        .view()
        .segment_words_before(context.cursor())
        .into_iter()
        .map(|span| span.value.clone())
        .collect();
    (!words.is_empty()).then_some(words)
}

fn comp_cword(context: &CompletionContext) -> usize {
    let Some(words) = command_words_before_cursor(context) else {
        return 0;
    };
    if context
        .input
        .get(..context.cursor_pos.min(context.input.len()))
        .and_then(|input| input.chars().last())
        .is_some_and(char::is_whitespace)
    {
        words.len()
    } else {
        words.len().saturating_sub(1)
    }
}

#[derive(Debug, Eq, PartialEq)]
struct CwdPathCandidate {
    is_dir: bool,
    value: String,
    /// The LS_COLORS style (niubash#743); not part of ordering.
    style: Option<nu_ansi_term::Style>,
}

impl Ord for CwdPathCandidate {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        match (self.is_dir, other.is_dir) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            _ => self
                .value
                .to_ascii_lowercase()
                .cmp(&other.value.to_ascii_lowercase())
                .then_with(|| self.value.cmp(&other.value)),
        }
    }
}

impl PartialOrd for CwdPathCandidate {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Completer for NiubashCompleter {
    fn complete(&mut self, line: &str, pos: usize) -> ReedlineCompletionResult {
        // Through the inherent `complete` so an editor-flavor
        // completer drives the call through a completion attempt
        // (GAP-7, niubash#863) — the trait surface is how reedline's
        // menus invoke this completer at a live Tab.
        ReedlineCompletionResult::fresh(self.complete(line, pos))
    }
}

/// Escape a single path segment so it is safe to insert into a shell line.
/// Mirrors the escaping rules used by `path::shell_escape_path` but does not
/// include quoting, because command-position suggestions are full tokens and
/// the trailing `/` should remain visible to the user.
fn shell_escape_path_segment(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        if matches!(
            ch,
            ' ' | '\t'
                | '\\'
                | '\''
                | '"'
                | '$'
                | '`'
                | '!'
                | '&'
                | ';'
                | '('
                | ')'
                | '<'
                | '>'
                | '|'
                | '*'
                | '?'
                | '['
                | ']'
                | '{'
                | '}'
        ) {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

#[cfg(test)]
#[path = "completer_tests.rs"]
mod tests;
