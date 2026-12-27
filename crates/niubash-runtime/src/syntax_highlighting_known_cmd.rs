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
