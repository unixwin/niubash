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
