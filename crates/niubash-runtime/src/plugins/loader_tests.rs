mod tests {
    use super::super::*;
    use std::fs;

    /// niubash#852: the loader read must distinguish missing from
    /// unreadable — a corrupt (non-UTF-8) loader is not "no plugins".
    #[test]
    fn issue852_loader_read_distinguishes_unreadable_from_missing() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "niubash-issue852-loader-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("plugins.niu");

        assert_eq!(
            read_loader_text_diagnosed_at(&path),
            LoaderTextRead::Missing
        );

        fs::write(&path, b"\xff\xfe not utf-8").unwrap();
        match read_loader_text_diagnosed_at(&path) {
            LoaderTextRead::Unreadable(err) => {
                assert!(!err.is_empty(), "the error must be surfaced, got empty")
            }
            other => panic!("a non-UTF-8 loader must read as Unreadable, got {other:?}"),
        }

        fs::write(&path, "# loader\n").unwrap();
        assert_eq!(
            read_loader_text_diagnosed_at(&path),
            LoaderTextRead::Loaded("# loader\n".to_string())
        );

        let _ = fs::remove_dir_all(dir);
    }

    struct EnvGuard {
        name: &'static str,
        previous: Option<std::ffi::OsString>,
    }

    impl EnvGuard {
        fn set(name: &'static str, value: &PathBuf) -> Self {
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

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "niu-loader-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Sandbox the generated root through the loader path override.
    ///
    /// niubash#798: the override is a PROCESS-GLOBAL environment variable,
    /// and every reader in the product (`loader_path`, `generated_root`,
    /// the sync pass, the wizard's theme pick) resolves it lazily at read
    /// time. These tests therefore hold [`PROCESS_STATE_LOCK`] for their
    /// whole body — without it a loader test can strand its
    /// `NIU_PLUGIN_LOADER_PATH` (two concurrent guards save/restore past
    /// each other) and redirect a locked test's loader reads/writes into
    /// this sandbox (observed live: `sync_installs...idempotently` saw a
    /// foreign `prelib` section; `current_theme_pick...` read this
    /// module's `agnoster` fixture through `generated_root`).
    fn sandbox(label: &str) -> (PathBuf, SandboxGuards) {
        let _state_lock = crate::test_support::PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let temp = temp_dir(label);
        let path = temp.join("generated/plugins.niu");
        let env = vec![EnvGuard::set("NIU_PLUGIN_LOADER_PATH", &path)];
        (
            temp,
            SandboxGuards {
                _state_lock,
                _env: env,
            },
        )
    }

    /// The lock + env guards [`sandbox`] hands out; dropping releases both
    /// (env first, then the lock, matching acquire order).
    struct SandboxGuards {
        _state_lock: std::sync::MutexGuard<'static, ()>,
        _env: Vec<EnvGuard>,
    }

    fn sample_sections() -> Vec<LoaderSection> {
        vec![LoaderSection {
            id: "oh-my-bash".to_string(),
            body: "OSH_THEME='agnoster'\n. \"$OSH/oh-my-bash.sh\"".to_string(),
        }]
    }

    #[test]
    fn render_is_deterministic_and_byte_stable() {
        let (_temp, _guards) = sandbox("deterministic");
        let mut superseded = BTreeSet::new();
        superseded.insert("# >>> niu source oh-my-bash >>>".to_string());
        let a = render_document(&sample_sections(), &superseded);
        let b = render_document(&sample_sections(), &superseded);
        assert_eq!(a, b, "identical inputs must render byte-identical output");
        assert!(a.starts_with(LOADER_BANNER));
        assert!(a.contains("#   superseded-marker: # >>> niu source oh-my-bash >>>"));
        assert!(a.contains("# --- niu plugin source: oh-my-bash ---"));
        assert!(a.contains("# --- end niu plugin source: oh-my-bash ---"));
    }

    #[test]
    fn sections_round_trip_through_parse() {
        let (_temp, _guards) = sandbox("round-trip");
        let mut superseded = BTreeSet::new();
        superseded.insert("# >>> niu source oh-my-bash >>>".to_string());
        let doc = render_document(&sample_sections(), &superseded);
        let sections = parse_sections(&doc);
        assert_eq!(sections, sample_sections());
        validate(&doc).expect("round-tripped document validates");
    }

    #[test]
    fn validate_refuses_foreign_or_mangled_documents() {
        let (_temp, _guards) = sandbox("validate");
        assert!(validate("some random shell file\n").is_err());
        let mut superseded = BTreeSet::new();
        superseded.insert("# >>> niu source oh-my-bash >>>".to_string());
        let mut doc = render_document(&sample_sections(), &superseded);
        // Drop the section end line: wrapper pairing is broken.
        doc = doc
            .lines()
            .filter(|line| !line.contains("# --- end niu plugin source:"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(validate(&doc).is_err(), "unpaired section must be refused");
        // Duplicate section ids are refused.
        let dup_doc = {
            let mut s = String::new();
            s.push_str(LOADER_BANNER);
            s.push_str("\n# schema: test\n\n");
            for _ in 0..2 {
                s.push_str(&format!(
                    "{}\nbody\n{}\n",
                    section_begin("x"),
                    section_end("x")
                ));
            }
            s
        };
        assert!(validate(&dup_doc).is_err(), "duplicate ids must be refused");
    }

    /// Gate case 359.7: validate-then-atomic-publish. A failed validation
    /// keeps the previous good generation byte-identical; a successful
    /// publish swaps the whole file (no missing/truncated window, no temp
    /// leftovers).
    #[test]
    fn publish_refuses_invalid_content_and_keeps_last_good_generation() {
        let (temp, _guards) = sandbox("publish-guard");
        let path = loader_path();
        let good = render_document(&sample_sections(), &BTreeSet::new());
        assert!(publish(&good).unwrap());
        let first_bytes = fs::read(&path).unwrap();
        assert_eq!(first_bytes, good.as_bytes());

        // An invalid generation is refused; the good one survives byte
        // for byte.
        assert!(publish("# not a loader\n").is_err());
        assert_eq!(fs::read(&path).unwrap(), first_bytes);

        // A changed generation publishes, and the swap leaves no temp
        // siblings behind.
        let updated = render_document(
            &[
                sample_sections()[0].clone(),
                LoaderSection {
                    id: "bash-it".to_string(),
                    body: "export BASH_IT='${HOME}/.niubash/sources/bash-it'\n".to_string(),
                },
            ],
            &BTreeSet::new(),
        );
        assert!(publish(&updated).unwrap());
        assert_eq!(fs::read(&path).unwrap(), updated.as_bytes());
        let leftovers: Vec<_> = fs::read_dir(temp.join("generated"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "temp siblings leaked: {leftovers:?}");

        // Republishing the same bytes is a no-op (idempotent).
        assert!(
            !publish(&updated).unwrap(),
            "byte-identical republish must not rewrite"
        );
    }

    #[test]
    fn startup_decision_matrix() {
        let (_temp, _guards) = sandbox("decision");
        let rc_clean = "export EDITOR=vim\n";
        let rc_legacy = "# >>> niu source oh-my-bash >>>\nOSH_THEME='robbyrussell'\n# <<< niu source oh-my-bash <<<\n";
        let loader = render_document(&sample_sections(), &BTreeSet::new());

        // No loader: missing, whatever the rc says.
        assert_eq!(
            startup_decision(Some(rc_clean), None),
            StartupDecision::Missing
        );
        // Loader + clean rc → load.
        assert_eq!(
            startup_decision(Some(rc_clean), Some(&loader)),
            StartupDecision::Load
        );
        // Loader + no rc → load (nothing to double with).
        assert_eq!(startup_decision(None, Some(&loader)), StartupDecision::Load);
        // niubash#586: a foreign file (no banner, no schema) is refused,
        // never Load — startup may not source what publish would refuse
        // to write. A truncated generation (banner lost) is refused the
        // same way.
        assert!(matches!(
            startup_decision(Some(rc_clean), Some("export PWNED=1\n")),
            StartupDecision::Invalid(_)
        ));
        assert!(matches!(
            startup_decision(
                None,
                Some("# schema: niubash:plugin-loader@1\nexport X=1\n")
            ),
            StartupDecision::Invalid(_)
        ));
        // Loader + legacy block in the rc → skip (double-execution guard).
        assert_eq!(
            startup_decision(Some(rc_legacy), Some(&loader)),
            StartupDecision::SupersededBlockPresent
        );
        // The rollback switch wins over everything.
        let previous = std::env::var_os("NIU_PLUGIN_LOADER");
        std::env::set_var("NIU_PLUGIN_LOADER", "off");
        assert_eq!(
            startup_decision(Some(rc_clean), Some(&loader)),
            StartupDecision::OptedOut
        );
        match previous {
            Some(value) => std::env::set_var("NIU_PLUGIN_LOADER", value),
            None => std::env::remove_var("NIU_PLUGIN_LOADER"),
        }
    }

    /// The double-execution scan recognizes every marker shape the product
    /// ever wrote: exact, near (hand-edited decoration), either direction,
    /// any id — plus the exact markers the loader records as superseded.
    #[test]
    fn marker_scan_covers_exact_near_and_recorded_shapes() {
        let (temp, _guards) = sandbox("scan");
        let _ = &temp;
        // The guard trips on a marker PAIR with executable content between
        // the markers — exact, near, any id, any wording.
        let pairs: [(&str, &str, &str); 5] = [
            (
                "# >>> niu source oh-my-bash >>>",
                "OSH_THEME='robbyrussell'",
                "# <<< niu source oh-my-bash <<<",
            ),
            (
                "# >>> niu source bash-it >>>",
                "BASH_IT_THEME='demox'",
                "# <<< niu source bash-it <<<",
            ),
            (
                "  # >>> niu source some-wild-tree >>>",
                ". \"$HOME/x.sh\"",
                "#<<< niu source squeezed <<<",
            ),
            (
                "# >> niu source hand-edited (older wording)",
                "plugins=('git')",
                "# <<< niu source hand-edited",
            ),
            (
                "# >>> niu source a >>>",
                "  \"\n# just a comment above\n",
                "# <<< niu source a <<<",
            ),
        ];
        for (begin, body, end) in pairs {
            let rc = format!("before\n{begin}\n{body}\n{end}\nafter\n");
            assert!(
                rc_carries_superseded_markers(&rc),
                "must flag the executing pair: {begin}"
            );
        }
        // A comment-only pair is inert: the markers are comments, nothing
        // between them executes, the loader must keep loading.
        let inert_pairs: [(&str, &str, &str); 2] = [
            (
                "# >>> niu source oh-my-bash >>>",
                "# the block was removed; these notes stay",
                "# <<< niu source oh-my-bash <<<",
            ),
            ("# >>> niu source x >>>", "", "# <<< niu source x <<<"),
        ];
        for (begin, body, end) in inert_pairs {
            let rc = format!("before\n{begin}\n{body}\n{end}\nafter\n");
            assert!(
                !rc_carries_superseded_markers(&rc),
                "a comment-only pair must NOT hold the loader off: {begin}"
            );
        }
        // CR F2 regression: a marker-shaped remark on ONE line is pure
        // commentary (it cannot wrap content) — never a trip, while the
        // id-anchored scan verdict agrees (both surfaces share the
        // predicate via migrate-rc/doctor).
        let cr_example =
            "# >>> niu source blocks were removed by hand; review the moved-out notes <<<";
        assert!(
            !rc_carries_superseded_markers(&format!("x\n{cr_example}\n")),
            "the single-line remark must not hold the loader off"
        );
        assert!(guard_trip_lines(&format!("x\n{cr_example}\n")).is_empty());
        // Lone markers and ordinary user lines never trip it.
        assert!(!rc_carries_superseded_markers(
            "# a comment\ngrep '>>>' file\nalias ll='ls -la'\n# <<< niu source stray <<<\n"
        ));
        // CR F2-prime: an unpaired begin with executable content below is
        // the `end_missing` state — the body executes unconditionally, so
        // the guard holds the loader off (fail-safe).
        assert!(rc_carries_superseded_markers(
            "# >>> niu source oh-my-bash >>>\nexport LEFTOVER=1\n"
        ));
        // ...but a lone begin followed only by comments and blanks is
        // inert — nothing below it executes.
        assert!(!rc_carries_superseded_markers(
            "# >>> niu source oh-my-bash >>>\n# the block was removed\n\n"
        ));
        // A recorded superseded marker with an arbitrary spelling is
        // honored — same pair-with-content rule.
        let marker = "# >>> niu source future-wording >>>";
        let mut superseded = BTreeSet::new();
        superseded.insert(marker.to_string());
        let doc = render_document(&sample_sections(), &superseded);
        let _ = fs::create_dir_all(loader_path().parent().unwrap());
        fs::write(loader_path(), &doc).unwrap();
        assert!(
            rc_carries_superseded_markers(&format!(
                "x\n{marker}\nexport OLD=1\n# <<< niu source future-wording <<<\n"
            )),
            "a recorded executing pair must trip"
        );
        assert!(
            !rc_carries_superseded_markers(&format!(
                "x\n{marker}\n# a note\n# <<< niu source future-wording <<<\n"
            )),
            "a recorded comment-only pair must not trip"
        );
        assert!(!rc_carries_superseded_markers("clean\n"));
    }

    #[test]
    fn rollback_switch_parses_strictly() {
        // niubash#798: NIU_PLUGIN_LOADER is process-global — hold the state
        // lock for the body like every other env-mutating test.
        let _state_lock = crate::test_support::PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _previous = std::env::var_os("NIU_PLUGIN_LOADER");
        for value in ["off", "OFF", "false", "0", "no", " off "] {
            std::env::set_var("NIU_PLUGIN_LOADER", value);
            assert!(!loader_enabled_by_switch(), "{value} must disable");
        }
        for value in ["on", "true", "1", "yes", "", "of", "2"] {
            std::env::set_var("NIU_PLUGIN_LOADER", value);
            assert!(loader_enabled_by_switch(), "{value} must keep default");
        }
        std::env::remove_var("NIU_PLUGIN_LOADER");
        assert!(loader_enabled_by_switch());
    }

    #[test]
    fn malformed_empty_wrapper_lines_fail_validation_without_panicking() {
        let malformed = "# --- niu plugin source: ---\n\
                         export BAD=1\n\
                         # --- end niu plugin source: ---\n";
        assert!(parse_sections(malformed).is_empty());
        assert!(validate(malformed).is_err());
    }
}
