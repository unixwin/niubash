mod glob_completion_tests {
    use super::super::*;

    fn ctx(dir: &Path, input: &str) -> CompletionContext {
        CompletionContext::new(dir.to_path_buf(), input.to_string(), input.len())
    }

    fn complete_values(dir: &Path, input: &str) -> Vec<String> {
        let context = ctx(dir, input);
        PathCompleter::complete(&context)
            .unwrap()
            .map(|result| result.completions)
            .unwrap_or_default()
    }

    fn seed_dir() -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "niubash-glob-completion-{}-{}",
            std::process::id(),
            nanos
        ));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["alpha.txt", "alpha2.txt", "beta.txt", "gamma.log"] {
            std::fs::write(dir.join(name), "x").unwrap();
        }
        dir
    }

    #[test]
    fn star_word_completes_all_files() {
        let dir = seed_dir();
        let values = complete_values(&dir, "ls *");
        assert!(values.contains(&"alpha.txt".to_string()), "{values:?}");
        assert!(values.contains(&"beta.txt".to_string()), "{values:?}");
        assert!(values.contains(&"gamma.log".to_string()), "{values:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn extglob_word_completes_matching_files() {
        // niubash#530 + GAP-9 (niubash#863): the `@(a|b)` word is
        // one glob pattern only with `extglob` on — the engine
        // view splits it at `|` when the option is off (see
        // `test_extglob_pipe_is_not_a_command_separator`), so this
        // test builds its context from a live session with the
        // option enabled and restores the process-global gate
        // before asserting.
        let _env_lock = crate::test_support::PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = seed_dir();
        let mut shell = crate::shell::Shell::new().unwrap();
        shell.execute_script("shopt -s extglob").unwrap();
        let mut context = ctx(&dir, "ls @(a|b)");
        context.token_view = Some(shell.session().token_view("ls @(a|b)"));
        shell.execute_script("shopt -u extglob").unwrap();
        let values = PathCompleter::complete(&context)
            .unwrap()
            .map(|result| result.completions)
            .unwrap_or_default();
        assert!(values.contains(&"alpha.txt".to_string()), "{values:?}");
        assert!(values.contains(&"alpha2.txt".to_string()), "{values:?}");
        assert!(values.contains(&"beta.txt".to_string()), "{values:?}");
        assert!(!values.contains(&"gamma.log".to_string()), "{values:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn glob_suffix_and_class_forms() {
        let dir = seed_dir();
        let txt = complete_values(&dir, "ls *.txt");
        assert_eq!(txt.len(), 3, "{txt:?}");
        let class = complete_values(&dir, "ls [ab]*");
        assert!(class.contains(&"alpha.txt".to_string()), "{class:?}");
        assert!(class.contains(&"beta.txt".to_string()), "{class:?}");
        assert!(!class.contains(&"gamma.log".to_string()), "{class:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn glob_matcher_units() {
        let ci = CompletionBehavior::default();
        assert!(glob_completion_matches("*", "anything", ci));
        assert!(glob_completion_matches("a*", "alpha", ci));
        assert!(!glob_completion_matches("b*", "alpha", ci));
        assert!(glob_completion_matches("@(a|b)", "beta", ci));
        assert!(!glob_completion_matches("@(a|b)", "gamma", ci));
        assert!(glob_completion_matches("+(a|b)", "abba", ci));
        assert!(glob_completion_matches("!(a|b)", "gamma", ci));
        assert!(!glob_completion_matches("!(a|b)", "a", ci));
        assert!(glob_completion_matches("[a-c]?", "bx", ci));
        assert!(!glob_completion_matches("[!a-c]?", "bx", ci));
        assert!(glob_completion_matches("literal", "literal.txt", ci));
    }
}

/// Regression pin for niubash PR #911 (external contributor):
/// directories-only completion dropped symlinks that point at
/// directories. A dirent reports a symlink as a symlink, never as a
/// directory, so `cd` (and `pushd`) never offered a symlinked folder.
/// The fix stats the link when directories are wanted and marks a
/// link-to-directory candidate like a directory (trailing `/`).
///
/// Oracle: GNU bash `compgen -d` semantics — in a directory holding
/// realdir/, realfile, linkdir -> realdir, linkfile -> realfile and
/// brokenlink -> nonexistent, the directory set is exactly
/// {linkdir, realdir}; a link to a file and a broken link stay out.
#[cfg(unix)]
mod symlinked_directory_tests {
    use super::super::*;

    fn ctx(dir: &Path, input: &str) -> CompletionContext {
        CompletionContext::new(dir.to_path_buf(), input.to_string(), input.len())
    }

    fn complete_values(dir: &Path, input: &str) -> Vec<String> {
        let context = ctx(dir, input);
        PathCompleter::complete(&context)
            .unwrap()
            .map(|result| result.completions)
            .unwrap_or_default()
    }

    fn seed_dir() -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "niubash-symlink-dir-completion-{}-{}",
            std::process::id(),
            nanos
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(dir.join("realdir")).unwrap();
        std::fs::write(dir.join("realfile"), "x").unwrap();
        std::os::unix::fs::symlink("realdir", dir.join("linkdir")).unwrap();
        std::os::unix::fs::symlink("realfile", dir.join("linkfile")).unwrap();
        std::os::unix::fs::symlink("nonexistent", dir.join("brokenlink")).unwrap();
        dir
    }

    #[test]
    fn cd_offers_symlink_to_directory_with_trailing_slash() {
        let dir = seed_dir();
        let mut values = complete_values(&dir, "cd ");
        values.sort();
        assert_eq!(
            values,
            vec!["linkdir/".to_string(), "realdir/".to_string()],
            "cd must offer the symlink to a directory, marked like one: {values:?}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cd_prefix_filters_symlink_to_directory() {
        let dir = seed_dir();
        let values = complete_values(&dir, "cd li");
        assert_eq!(values, vec!["linkdir/".to_string()], "{values:?}");

        // A link to a file is not a directory: no match.
        let values = complete_values(&dir, "cd linkf");
        assert!(values.is_empty(), "{values:?}");

        // A broken link resolves to nothing: no match.
        let values = complete_values(&dir, "cd broken");
        assert!(values.is_empty(), "{values:?}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

mod simulated_namespace_tests {
    use super::super::*;
    use std::collections::BTreeSet;

    struct EnvGuard {
        name: &'static str,
        previous: Option<std::ffi::OsString>,
    }

    impl EnvGuard {
        fn set(name: &'static str, value: &Path) -> Self {
            let previous = std::env::var_os(name);
            std::env::set_var(name, value);
            Self { name, previous }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match &self.previous {
                Some(value) => std::env::set_var(self.name, value),
                None => std::env::remove_var(self.name),
            }
        }
    }

    fn query(word: &str) -> PathQuery {
        PathQuery::from_word(Path::new("/"), word, None, &std::env::temp_dir(), false)
    }

    fn ctx(fds: &[u32]) -> CompletionContext {
        let mut context = CompletionContext::new(PathBuf::from("/"), String::new(), 0);
        context.open_fds = fds.to_vec();
        context
    }

    fn values(mut candidates: Vec<PathCandidate>) -> Vec<String> {
        candidates.sort();
        candidates
            .into_iter()
            .map(|candidate| candidate.completion)
            .collect()
    }

    #[test]
    fn issue627_logical_dir_splitting() {
        assert_eq!(logical_dir_of("/dev/fd/3").as_deref(), Some("/dev/fd"));
        assert_eq!(logical_dir_of("/dev/").as_deref(), Some("/dev"));
        assert_eq!(logical_dir_of("/dev").as_deref(), Some("/"));
        assert_eq!(logical_dir_of("plain"), None);
        assert_eq!(logical_dir_of("C:\\dev\\").as_deref(), Some("C:/dev"));
    }

    /// niubash#627 G2: a `/tmp/` completion walks the directory the
    /// context's session tmp base names (the engine-resolved TMPDIR
    /// backing the shell synced in) — the walk steers by that base,
    /// not by the process temp dir.
    #[test]
    fn issue627_g2_completion_walks_the_session_tmp_base() {
        let _env_lock = crate::test_support::PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let scratch = std::env::temp_dir().join(format!(
            "niubash-g2-completion-{}-{}",
            std::process::id(),
            nanos
        ));
        let root = scratch.join("root");
        let session_base = scratch.join("session-temp");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&session_base).unwrap();
        std::fs::write(session_base.join("g2mark-session.txt"), "x").unwrap();
        std::fs::write(scratch.join("g2mark-decoy.txt"), "x").unwrap();
        let _root = EnvGuard::set("NIU_ROOT", &root);

        let mut context = CompletionContext::new(
            PathBuf::from("/"),
            "cat /tmp/g2mark".to_string(),
            "cat /tmp/g2mark".len(),
        );
        context.tmp_base = session_base.clone();
        let values = PathCompleter::complete(&context)
            .unwrap()
            .map(|result| result.completions)
            .unwrap_or_default();
        assert_eq!(values, vec!["/tmp/g2mark-session.txt".to_string()]);

        // Point the base at the scratch dir instead (the stateless
        // shape) and the same word finds the decoy there: the base
        // steers the walk, the spelling does not.
        let mut fallback = CompletionContext::new(
            PathBuf::from("/"),
            "cat /tmp/g2mark".to_string(),
            "cat /tmp/g2mark".len(),
        );
        fallback.tmp_base = scratch.clone();
        let values = PathCompleter::complete(&fallback)
            .unwrap()
            .map(|result| result.completions)
            .unwrap_or_default();
        assert_eq!(values, vec!["/tmp/g2mark-decoy.txt".to_string()]);

        let _ = std::fs::remove_dir_all(scratch);
    }

    #[test]
    fn issue627_dev_static_tier_lists_registry_names() {
        let q = query("/dev/");
        let candidates = dev_namespace_candidates("/dev", &q, &ctx(&[]), false)
            .expect("/dev is a simulated namespace");
        let got: BTreeSet<String> = values(candidates).into_iter().collect();
        // The expectation is rebuilt from the registry table itself:
        // this pin follows the registry, it does not restate it.
        let expected: BTreeSet<String> = rubash::special_paths::special_dev_entries()
            .iter()
            .map(|(name, is_dir)| {
                if *is_dir {
                    format!("/dev/{name}/")
                } else {
                    format!("/dev/{name}")
                }
            })
            .collect();
        assert_eq!(got, expected);
        // Every listed leaf is a spelling the registry classifies as
        // special — completion never promises what the opens refuse.
        for (name, is_dir) in rubash::special_paths::special_dev_entries() {
            if !is_dir {
                assert_ne!(
                    rubash::special_paths::classify_special_path(&format!("/dev/{name}")),
                    rubash::special_paths::SpecialPathClass::Filesystem,
                    "listed leaf {name} must classify as special"
                );
            }
        }
        // The device spellings the registry promoted to first-class
        // classes (rubash#1898: ZeroDevice/FullDevice, listed by
        // special_dev_entries in the same change) are listed too —
        // niubash#688 re-derived this pin from the registry after
        // the promotion landed via rubash#2015.
        assert!(got.contains("/dev/zero"));
        assert!(got.contains("/dev/full"));
        // The listing is re-derived from the registry itself
        // (niubash#688): rubash#4470 promoted /dev/tty into the served
        // family (its open faces answer every spelling - ENXIO without
        // a controlling terminal, the console device with one), so
        // hiding the name would hide a served family.
        assert!(got.contains("/dev/tty"));
    }

    #[test]
    fn issue627_dev_static_tier_prefix_and_directories_only() {
        let q = query("/dev/n");
        let candidates = dev_namespace_candidates("/dev", &q, &ctx(&[]), false).unwrap();
        assert_eq!(values(candidates), vec!["/dev/null".to_string()]);

        let q = query("/dev/");
        let dirs = dev_namespace_candidates("/dev", &q, &ctx(&[]), true).unwrap();
        assert_eq!(
            values(dirs),
            vec![
                "/dev/fd/".to_string(),
                "/dev/tcp/".to_string(),
                "/dev/udp/".to_string()
            ]
        );
    }

    #[test]
    fn issue627_dev_fd_dynamic_tier_tracks_the_fd_table() {
        let q = query("/dev/fd/");
        let all = dev_namespace_candidates("/dev/fd", &q, &ctx(&[0, 1, 2, 3, 10]), false).unwrap();
        assert_eq!(
            values(all),
            vec![
                "/dev/fd/0".to_string(),
                "/dev/fd/1".to_string(),
                "/dev/fd/10".to_string(),
                "/dev/fd/2".to_string(),
                "/dev/fd/3".to_string()
            ]
        );

        // The prefix narrows by the number's spelling.
        let q = query("/dev/fd/1");
        let narrowed =
            dev_namespace_candidates("/dev/fd", &q, &ctx(&[0, 1, 2, 3, 10]), false).unwrap();
        assert_eq!(
            values(narrowed),
            vec!["/dev/fd/1".to_string(), "/dev/fd/10".to_string()]
        );

        // Closing an fd removes it: the tier tracks the table.
        let q = query("/dev/fd/");
        let after_close = dev_namespace_candidates("/dev/fd", &q, &ctx(&[0, 1, 2]), false).unwrap();
        assert!(!values(after_close).iter().any(|value| value == "/dev/fd/3"));

        // The /proc/self/fd spelling serves the same table.
        let q = query("/proc/self/fd/");
        let alias =
            dev_namespace_candidates("/proc/self/fd", &q, &ctx(&[0, 1, 2, 3]), false).unwrap();
        assert!(values(alias).contains(&"/proc/self/fd/3".to_string()));

        // Fds are not directories.
        let q = query("/dev/fd/");
        assert!(
            dev_namespace_candidates("/dev/fd", &q, &ctx(&[0, 1, 2, 3]), true)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn issue627_net_dirs_complete_nothing() {
        for dir in ["/dev/tcp", "/dev/udp"] {
            let q = query(&format!("{dir}/"));
            let candidates = dev_namespace_candidates(dir, &q, &ctx(&[0, 1, 2]), false);
            assert_eq!(
                candidates.map(|candidates| candidates.len()),
                Some(0),
                "{dir} must answer authoritatively empty"
            );
        }
        // An ordinary directory is not this dispatch's business.
        let q = query("/etc/");
        assert!(dev_namespace_candidates("/etc", &q, &ctx(&[]), false).is_none());
    }

    #[test]
    fn issue627_proc_falls_through_where_no_simulation() {
        // Off Windows the registry's proc face answers None and the
        // real procfs is the ordinary walk's business.
        if !cfg!(windows) {
            let q = query("/proc/");
            let context = ctx(&[0, 1, 2]);
            assert!(simulated_namespace_candidates(&q, "/proc/", &context, false).is_none());
        }
    }

    #[cfg(windows)]
    #[test]
    fn issue627_proc_tier_lists_registry_entries() {
        let q = query("/proc/");
        let context = ctx(&[0, 1, 2]);
        let candidates = simulated_namespace_candidates(&q, "/proc/", &context, false)
            .expect("/proc is simulated on Windows");
        let values = values(candidates);
        assert!(values.contains(&"/proc/meminfo".to_string()), "{values:?}");
        assert!(values.contains(&"/proc/self/".to_string()), "{values:?}");
    }

    #[cfg(windows)]
    #[test]
    fn issue758_proc_pid_tier_lists_root_link() {
        // niubash#758: /proc/<pid>/root joined the registry's link
        // table (and with it the per-pid enumeration); the completion
        // tier reads that same enumeration face, so the entry is
        // offered beside its sibling links — a face that opens but
        // does not complete would be a half-face.
        let q = query("/proc/self/");
        let context = ctx(&[0, 1, 2]);
        let candidates = simulated_namespace_candidates(&q, "/proc/self/", &context, false)
            .expect("/proc/self is simulated on Windows");
        let values = values(candidates);
        assert!(
            values.contains(&"/proc/self/root".to_string()),
            "{values:?}"
        );
        assert!(values.contains(&"/proc/self/cwd".to_string()), "{values:?}");
        assert!(values.contains(&"/proc/self/exe".to_string()), "{values:?}");
    }
}

mod issue747_tests {
    use super::super::*;

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("{}-{}-{}", prefix, std::process::id(), nanos));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn set_exec(path: &Path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        #[cfg(not(unix))]
        {
            let _ = path;
        }
    }

    /// A context completing `input` in `dir`, carrying the given
    /// session-cache handle and (optionally) the default color table.
    fn ctx(
        dir: &Path,
        input: &str,
        handle: Option<DirCacheHandle>,
        colors: bool,
    ) -> CompletionContext {
        let mut context = CompletionContext::new(dir.to_path_buf(), input.to_string(), input.len());
        context.dir_cache = handle;
        if colors {
            context.file_colors = Some(FileColors::defaults());
        }
        context
    }

    fn handle_for(dir: &Path, stem: &str) -> DirCacheHandle {
        DirCacheHandle::new(SessionKey::new(dir.to_path_buf(), stem.to_string()))
    }

    /// (d) Session reuse: two queries in one session (same directory,
    /// same line stem, different typed prefixes) enumerate once; a
    /// different session key re-enumerates; a subdirectory drilled
    /// into within the session gets its own listing without retiring
    /// the first.
    #[test]
    fn issue747_session_requeries_enumerate_once() {
        let dir = unique_temp_dir("niubash-issue747-session");
        std::fs::write(dir.join("alpha.txt"), "x").unwrap();
        std::fs::write(dir.join("alpine.txt"), "x").unwrap();
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub").join("nested.txt"), "x").unwrap();

        let shared = Arc::new(Mutex::new(DirListingCache::default()));
        let key = SessionKey::new(dir.clone(), "ls ".to_string());
        let handle = DirCacheHandle::with_shared(shared.clone(), key);

        let first = PathCompleter::complete(&ctx(&dir, "ls a", Some(handle.clone()), false))
            .unwrap()
            .expect("candidates");
        assert!(first.completions.iter().any(|c| c == "alpha.txt"));
        let second = PathCompleter::complete(&ctx(&dir, "ls al", Some(handle.clone()), false))
            .unwrap()
            .expect("candidates");
        assert!(second.completions.iter().any(|c| c == "alpine.txt"));
        assert_eq!(
            handle.stats().0,
            1,
            "two queries in one session must enumerate the directory once"
        );

        // Drilling into a subdirectory enumerates THAT directory but
        // keeps the first listing for the rest of the session.
        let drilled = PathCompleter::complete(&ctx(&dir, "ls sub/", Some(handle.clone()), false))
            .unwrap()
            .expect("candidates");
        assert!(drilled.completions.iter().any(|c| c == "sub/nested.txt"));
        assert_eq!(handle.stats().0, 2);
        let _ = PathCompleter::complete(&ctx(&dir, "ls a", Some(handle.clone()), false)).unwrap();
        assert_eq!(
            handle.stats().0,
            2,
            "the first listing survives a drill-down within the session"
        );

        // A new session key retires the cache.
        let other =
            DirCacheHandle::with_shared(shared, SessionKey::new(dir.clone(), "cat ".to_string()));
        let _ = PathCompleter::complete(&ctx(&dir, "cat a", Some(other.clone()), false)).unwrap();
        assert_eq!(other.stats().0, 3, "a new session re-enumerates");

        let _ = std::fs::remove_dir_all(dir);
    }

    /// (b) Structural bound: refining exec styles over a 300-file
    /// directory costs at most EXEC_REFINE_LIMIT per-entry metadata
    /// calls — never one per entry — and the verdicts are memoized
    /// for the rest of the session.
    #[test]
    fn issue747_metadata_calls_bounded_by_refine_limit() {
        let dir = unique_temp_dir("niubash-issue747-bounded");
        for i in 0..300 {
            let path = dir.join(format!("f{i:03}"));
            std::fs::write(&path, "x").unwrap();
            if i % 2 == 0 {
                set_exec(&path);
            }
        }
        let handle = handle_for(&dir, "ls ");
        let result = PathCompleter::complete(&ctx(&dir, "ls ", Some(handle.clone()), true))
            .unwrap()
            .expect("candidates");
        assert_eq!(result.completions.len(), 300);
        let (_, metadata_calls) = handle.stats();
        assert!(
            metadata_calls <= EXEC_REFINE_LIMIT,
            "refinement must be capped at {EXEC_REFINE_LIMIT} stats, got {metadata_calls} for 300 entries"
        );
        #[cfg(unix)]
        assert!(
            metadata_calls > 0,
            "unix refinement must actually run inside the window"
        );

        // Same session, same query: verdicts are memoized, and the
        // re-query pays at most one more refinement window of stats
        // to revalidate their fingerprints (niubash#851 — a memoized
        // verdict that is never revalidated serves stale exec bits
        // after a mid-session `chmod`; the per-pass bound, not a
        // once-per-session bound, is the structural guarantee now).
        let _ = PathCompleter::complete(&ctx(&dir, "ls ", Some(handle.clone()), true)).unwrap();
        assert!(
            handle.stats().1 <= 2 * EXEC_REFINE_LIMIT,
            "revalidation must stay bounded by one window per pass, got {}",
            handle.stats().1
        );

        let _ = std::fs::remove_dir_all(dir);
    }

    /// niubash#851: a `chmod +x` mid-session must flip the memoized
    /// exec verdict on the next query. chmod changes the file's mode
    /// but neither the directory mtime nor the file's mtime/length,
    /// so the old never-revalidated memo served the stale verdict
    /// until a new word retired the session.
    #[cfg(unix)]
    #[test]
    fn issue851_exec_verdict_revalidates_against_file_metadata() {
        use std::os::unix::fs::PermissionsExt;
        let dir = unique_temp_dir("niubash-issue851-chmod");
        let path = dir.join("tool");
        std::fs::write(&path, "x").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let handle = handle_for(&dir, "ls ");

        assert!(
            !handle.exec_verdict(&dir, "tool"),
            "0o644 must not read as executable"
        );
        // Same content, same mtime class — only the mode moves.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            handle.exec_verdict(&dir, "tool"),
            "chmod +x must flip the memoized verdict without a new session"
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(
            !handle.exec_verdict(&dir, "tool"),
            "chmod -x must flip it back"
        );

        let _ = std::fs::remove_dir_all(dir);
    }

    /// #743 behavior preserved inside the refinement window: an
    /// executable regular file paints with the `ex` style, a plain
    /// file with its suffix style, a directory with `di` — and the
    /// documented niubash#747 delta: past the refinement window an
    /// executable keeps its `fi`/suffix style instead of `ex`.
    #[test]
    fn issue747_exec_style_refined_at_head_unrefined_past_limit() {
        let colors = FileColors::defaults();
        let di = colors.style_for(CandidateKind::Directory, "x");

        let dir = unique_temp_dir("niubash-issue747-style");
        std::fs::create_dir_all(dir.join("adir")).unwrap();
        // Sorts first among the regular files: inside the window.
        let runme = dir.join("aarun");
        std::fs::write(&runme, "x").unwrap();
        set_exec(&runme);
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        // 200 plain files push the last-named executable past the
        // refinement window (candidates sort dirs first, then names).
        for i in 0..200 {
            std::fs::write(dir.join(format!("m{i:03}")), "x").unwrap();
        }
        let late = dir.join("zzexec");
        std::fs::write(&late, "x").unwrap();
        set_exec(&late);

        let handle = handle_for(&dir, "ls ");
        let result = PathCompleter::complete(&ctx(&dir, "ls ", Some(handle), true))
            .unwrap()
            .expect("candidates");
        let style_of = |name: &str| {
            let idx = result
                .completions
                .iter()
                .position(|c| c == name)
                .unwrap_or_else(|| panic!("missing {name} in {:?}", result.completions));
            result.styles[idx]
        };
        assert_eq!(style_of("adir/"), di);
        #[cfg(unix)]
        {
            let ex = colors.style_for(CandidateKind::Executable, "x");
            assert_eq!(style_of("aarun"), ex, "head executable keeps the ex style");
            assert_ne!(
                style_of("zzexec"),
                ex,
                "past the refinement window the ex upgrade is not paid for"
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// (c) Virtual trees: spelling recognition, plus — on Unix, where
    /// /proc is a real tree the walk serves — candidates come back
    /// with dirent typing (dirs carry their slash), NO styles, and
    /// zero per-entry metadata calls.
    #[test]
    fn issue747_virtual_tree_spellings() {
        assert!(is_virtual_root_spelling("/proc"));
        assert!(is_virtual_root_spelling("/proc/1"));
        assert!(is_virtual_root_spelling("/sys"));
        assert!(is_virtual_root_spelling("/sys/kernel"));
        assert!(is_virtual_root_spelling("/dev"));
        assert!(is_virtual_root_spelling("/dev/fd"));
        assert!(!is_virtual_root_spelling("/"));
        assert!(!is_virtual_root_spelling("/procx"));
        assert!(!is_virtual_root_spelling("/home/proc"));
        assert!(is_virtual_tree("/proc/", Path::new("/elsewhere")));
        assert!(is_virtual_tree("/proc/1/ta", Path::new("/elsewhere")));
        assert!(!is_virtual_tree("/et", Path::new("/")));
    }

    #[cfg(unix)]
    #[test]
    fn issue747_virtual_proc_walk_is_stat_free_and_unstyled() {
        let proc_dir = Path::new("/proc");
        if !proc_dir.is_dir() {
            return;
        }
        // Word-anchored: completing /proc/ from elsewhere.
        let handle = handle_for(Path::new("/"), "ls ");
        let result = PathCompleter::complete(&ctx(
            Path::new("/"),
            "ls /proc/",
            Some(handle.clone()),
            true,
        ))
        .unwrap()
        .expect("/proc must complete");
        assert!(
            result.completions.len() > 10,
            "expected a real proc listing, got {:?}",
            result.completions
        );
        assert!(
            result.completions.iter().any(|c| c == "/proc/sys/"),
            "dirent typing survives: /proc/sys is a directory candidate"
        );
        assert!(
            result.completions.iter().any(|c| c == "/proc/self"),
            "dirent typing survives: /proc/self is a symlink candidate (no slash)"
        );
        assert!(
            result.styles.iter().all(|s| s.is_none()),
            "virtual trees resolve no per-entry styles"
        );
        assert_eq!(
            handle.stats().1,
            0,
            "virtual trees pay zero per-entry metadata calls"
        );

        // cwd-anchored: the shell is standing in /proc itself.
        let handle = handle_for(proc_dir, "ls ");
        let result = PathCompleter::complete(&ctx(proc_dir, "ls ", Some(handle.clone()), true))
            .unwrap()
            .expect("/proc must complete from inside");
        assert!(result.styles.iter().all(|s| s.is_none()));
        assert_eq!(handle.stats().1, 0);
    }

    /// Directory-mtime invalidation: a listing whose directory
    /// changed is re-enumerated even inside one session.
    #[test]
    fn issue747_listing_invalidated_when_directory_changes() {
        let dir = unique_temp_dir("niubash-issue747-invalidate");
        std::fs::write(dir.join("one.txt"), "x").unwrap();
        let handle = handle_for(&dir, "ls ");
        let _ = PathCompleter::complete(&ctx(&dir, "ls ", Some(handle.clone()), false)).unwrap();
        assert_eq!(handle.stats().0, 1);

        // Force a distinct directory mtime (some filesystems tick
        // coarsely) so the cached listing's validation token moves.
        force_new_dir_mtime(&dir);
        std::fs::write(dir.join("two.txt"), "x").unwrap();

        let result = PathCompleter::complete(&ctx(&dir, "ls ", Some(handle.clone()), false))
            .unwrap()
            .expect("candidates");
        assert_eq!(
            handle.stats().0,
            2,
            "a changed directory must be re-enumerated within the session"
        );
        assert!(result.completions.iter().any(|c| c == "two.txt"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Move a directory's mtime using only std: creating and
    /// removing an entry changes it on most filesystems, but coarse
    /// ticks may not move it — churn with short sleeps until the
    /// mtime actually differs (bounded).
    fn force_new_dir_mtime(dir: &Path) {
        let before = fs::metadata(dir).and_then(|md| md.modified()).ok();
        for i in 0..50 {
            let probe = dir.join(format!(".mtime-probe-{i}"));
            std::fs::write(&probe, "x").unwrap();
            let _ = std::fs::remove_file(&probe);
            std::thread::sleep(std::time::Duration::from_millis(20));
            let now = fs::metadata(dir).and_then(|md| md.modified()).ok();
            if now != before {
                return;
            }
        }
    }
}

/// Slash-drive completion: `/c/...` is a first-class spelling in the shell
/// (command operands are normalized through `shell_path_to_host_path`), so
/// completion must walk the directory the same spelling opens.
#[cfg(windows)]
mod slash_drive_completion_tests {
    use super::super::*;

    fn ctx(dir: &Path, input: &str) -> CompletionContext {
        CompletionContext::new(dir.to_path_buf(), input.to_string(), input.len())
    }

    fn complete_values(dir: &Path, input: &str) -> Vec<String> {
        let context = ctx(dir, input);
        PathCompleter::complete(&context)
            .unwrap()
            .map(|result| result.completions)
            .unwrap_or_default()
    }

    fn seed_dir() -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "niubash-slash-drive-completion-{}-{}",
            std::process::id(),
            nanos
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("alpha.txt"), "x").unwrap();
        std::fs::write(dir.join("beta.txt"), "x").unwrap();
        dir
    }

    /// The `/c/Users/...` spelling of a host path, on the drive it lives on.
    fn slash_drive(path: &Path) -> Option<String> {
        let text = path.to_string_lossy().replace('\\', "/");
        let bytes = text.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'/'
        {
            Some(format!(
                "/{}{}",
                (bytes[0] as char).to_ascii_lowercase(),
                &text[2..]
            ))
        } else {
            None
        }
    }

    #[test]
    fn slash_drive_directory_resolves_to_its_drive_path() {
        let query = PathQuery::from_word(
            Path::new("C:/"),
            "/c/Users/",
            None,
            &std::env::temp_dir(),
            false,
        );
        assert_eq!(query.base_dir, PathBuf::from("C:/Users"));
        assert_eq!(query.display_prefix, "/c/Users/");
        assert_eq!(query.prefix, "");

        let query = PathQuery::from_word(
            Path::new("C:/"),
            "/c/Users/me",
            None,
            &std::env::temp_dir(),
            false,
        );
        assert_eq!(query.base_dir, PathBuf::from("C:/Users"));
        assert_eq!(query.prefix, "me");
    }

    #[test]
    fn slash_drive_prefix_lists_entries_under_the_typed_spelling() {
        let dir = seed_dir();
        let Some(slash) = slash_drive(&dir) else {
            // Fail loudly instead of silently passing: without a drive
            // prefix these tests cannot exercise slash-drive completion
            // at all (CodeRabbit review on #1454).
            let _ = std::fs::remove_dir_all(&dir);
            panic!(
                "slash-drive completion tests need a drive-backed temp dir, got {}",
                dir.display()
            );
        };
        let values = complete_values(
            &dir,
            &format!("ls {}", shell_escape_path(&format!("{slash}/al"))),
        );
        let expected = shell_escape_path(&format!("{slash}/alpha.txt"));
        assert_eq!(values, vec![expected]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn slash_drive_directory_word_lists_children() {
        let dir = seed_dir();
        let Some(slash) = slash_drive(&dir) else {
            // Fail loudly instead of silently passing: without a drive
            // prefix these tests cannot exercise slash-drive completion
            // at all (CodeRabbit review on #1454).
            let _ = std::fs::remove_dir_all(&dir);
            panic!(
                "slash-drive completion tests need a drive-backed temp dir, got {}",
                dir.display()
            );
        };
        let mut values = complete_values(
            &dir,
            &format!("ls {}", shell_escape_path(&format!("{slash}/"))),
        );
        values.sort();
        let mut expected = vec![
            shell_escape_path(&format!("{slash}/alpha.txt")),
            shell_escape_path(&format!("{slash}/beta.txt")),
        ];
        expected.sort();
        assert_eq!(values, expected);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn bare_slash_drive_word_completes_to_the_drive_root() {
        let dir = seed_dir();
        let Some(slash) = slash_drive(&dir) else {
            // Fail loudly instead of silently passing: without a drive
            // prefix these tests cannot exercise slash-drive completion
            // at all (CodeRabbit review on #1454).
            let _ = std::fs::remove_dir_all(&dir);
            panic!(
                "slash-drive completion tests need a drive-backed temp dir, got {}",
                dir.display()
            );
        };
        let letter = slash.chars().nth(1).unwrap();
        let values = complete_values(&dir, &format!("ls /{letter}"));
        assert_eq!(values, vec![format!("/{letter}/")]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn bare_drive_spec_word_completes_to_the_drive_root() {
        let dir = seed_dir();
        let Some(slash) = slash_drive(&dir) else {
            // Fail loudly instead of silently passing: without a drive
            // prefix these tests cannot exercise slash-drive completion
            // at all (CodeRabbit review on #1454).
            let _ = std::fs::remove_dir_all(&dir);
            panic!(
                "slash-drive completion tests need a drive-backed temp dir, got {}",
                dir.display()
            );
        };
        let letter = slash.chars().nth(1).unwrap().to_ascii_uppercase();
        let values = complete_values(&dir, &format!("ls {letter}:"));
        assert_eq!(values, vec![format!("{letter}:/")]);
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Regression pin for niubash#1449: bare `~` and `~name` (no path separator)
/// complete to `~/` and matching `~user/` entries instead of returning empty.
mod bare_tilde_completion_tests {
    use super::super::*;

    fn complete_values(dir: &Path, input: &str) -> Vec<String> {
        let context = CompletionContext::new(dir.to_path_buf(), input.to_string(), input.len());
        PathCompleter::complete(&context)
            .unwrap()
            .map(|result| result.completions)
            .unwrap_or_default()
    }

    #[test]
    fn bare_tilde_completes_to_home_slash() {
        let dir = std::env::temp_dir();
        assert_eq!(complete_values(&dir, "ls ~"), vec!["~/".to_string()]);
        assert_eq!(complete_values(&dir, "cd ~"), vec!["~/".to_string()]);
    }

    #[test]
    fn escaped_tilde_completes_literal_files_without_expanding_on_accept() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        assert!(complete_values(cwd, r"ls \~").is_empty());
        std::fs::write(cwd.join("~literal.txt"), "").unwrap();
        assert_eq!(complete_values(cwd, r"ls \~"), [r"\~literal.txt"]);
        assert_eq!(complete_values(cwd, "ls ~"), ["~/"]);
        assert_eq!(complete_values(cwd, "ls '~'"), ["'~literal.txt'"]);
        std::fs::write(cwd.join("~root"), "").unwrap();
        assert_eq!(complete_values(cwd, r"ls \~roo"), [r"\~root"]);
        std::fs::write(cwd.join("~two words"), "").unwrap();
        assert_eq!(complete_values(cwd, r"ls \~tw"), [r"\~two\ words"]);
    }

    #[test]
    fn literal_tilde_directory_stays_literal_on_next_tab() {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["~", "~root"] {
            let dir = tmp.path().join(name);
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join("child"), "").unwrap();
            assert_eq!(
                complete_values(tmp.path(), &format!(r"ls \{name}/ch")),
                [format!(r"\{name}/child")]
            );
            assert_eq!(
                complete_values(tmp.path(), &format!("ls '{name}/ch'")),
                [format!("'{name}/child'")]
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn named_tilde_directory_uses_engine_home() {
        let env = std::collections::HashMap::new();
        if let Some(home) = rubash::expand::tilde::tilde::expand_word_prefix("~root", &env) {
            assert_eq!(
                expand_tilde_path("~root/sub"),
                Some(PathBuf::from(home).join("sub"))
            );
        }
    }

    #[test]
    fn quoted_tilde_does_not_expand() {
        let dir = std::env::temp_dir();
        let values = complete_values(&dir, "ls \"~\"");
        assert!(!values.contains(&"~/".to_string()), "{values:?}");
    }

    #[test]
    fn tilde_username_prefix_matches_known_user() {
        let Some(user) = crate::completion::sources::default_usernames()
            .into_iter()
            .next()
        else {
            return;
        };
        let dir = std::env::temp_dir();
        let prefix = user.chars().take(1).collect::<String>();
        let values = complete_values(&dir, &format!("ls ~{prefix}"));
        let expected = shell_escape_path(&format!("~{user}/"));
        assert!(values.contains(&expected), "{values:?}");
    }
}
