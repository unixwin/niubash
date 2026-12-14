mod tests {
    use super::super::*;

    struct EnvGuard {
        previous: Option<std::ffi::OsString>,
    }

    impl EnvGuard {
        fn set(value: &PathBuf) -> Self {
            let previous = std::env::var_os("NIU_PLUGIN_SPEC");
            std::env::set_var("NIU_PLUGIN_SPEC", value);
            Self { previous }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match &self.previous {
                Some(value) => std::env::set_var("NIU_PLUGIN_SPEC", value),
                None => std::env::remove_var("NIU_PLUGIN_SPEC"),
            }
        }
    }

    fn temp_spec(label: &str) -> (PathBuf, EnvGuard) {
        let dir = std::env::temp_dir().join(format!(
            "niu-spec-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("plugins.json");
        let guard = EnvGuard::set(&path);
        (path, guard)
    }

    #[test]
    fn spec_round_trips_through_json() {
        let _env_lock = crate::test_support::PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (path, _guard) = temp_spec("round-trip");
        let spec = PluginSpec {
            schema: Some(PLUGIN_SPEC_SCHEMA.to_string()),
            sources: vec![
                SpecSource {
                    target: "oh-my-bash".to_string(),
                    id: None,
                    kind: None,
                    ref_name: None,
                    theme: Some("agnoster".to_string()),
                    enable: vec!["git".to_string(), "npm".to_string()],
                },
                SpecSource {
                    target: "rcaloras/bash-preexec".to_string(),
                    id: Some("bash-preexec".to_string()),
                    kind: None,
                    ref_name: None,
                    theme: None,
                    enable: vec!["bash-preexec.sh".to_string()],
                },
            ],
        };
        save_spec(&spec).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"sources\""), "{text}");
        assert!(text.contains("\"target\": \"oh-my-bash\""), "{text}");
        assert!(text.contains("\"theme\": \"agnoster\""), "{text}");
        assert!(text.contains("\"enable\""), "{text}");
        assert!(text.contains("\"git\""), "{text}");
        assert!(
            text.contains("\"target\": \"rcaloras/bash-preexec\""),
            "{text}"
        );
        // Reload parses back to the same spec.
        let loaded = load_spec().unwrap().expect("spec present");
        assert_eq!(loaded, spec);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a4_04_unparseable_spec_error_names_the_file() {
        let _env_lock = crate::test_support::PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (path, _guard) = temp_spec("a4-bad-json");
        fs::write(&path, "{not json").unwrap();
        let err = load_spec().expect_err("malformed spec must fail");
        let message = format!("{err:#}");
        assert!(
            message.contains(&path.display().to_string()),
            "the error must name the spec file: {message}"
        );
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn missing_spec_reads_as_none_and_empty_spec_writes_a_starter() {
        let _env_lock = crate::test_support::PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (path, _guard) = temp_spec("missing");
        assert!(load_spec().unwrap().is_none());
        save_spec(&PluginSpec::default()).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.trim(), "{}", "{text}");
        // An empty spec still parses as present-but-empty.
        assert_eq!(load_spec().unwrap().unwrap().sources, Vec::new());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn blank_spec_file_reads_as_present_but_empty() {
        let _env_lock = crate::test_support::PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (path, _guard) = temp_spec("blank");
        // Zero-byte: the shape the TOML reader always accepted as an
        // empty spec (the prune-hint sync in tests/plugin_spec_sync.rs
        // writes exactly this file, then syncs against it).
        fs::write(&path, "").unwrap();
        assert_eq!(load_spec().unwrap(), Some(PluginSpec::default()));
        // Whitespace-only is the same blank document.
        fs::write(&path, "  \n").unwrap();
        assert_eq!(load_spec().unwrap(), Some(PluginSpec::default()));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn entry_ids_resolve_without_fetching() {
        let spec = PluginSpec {
            schema: None,
            sources: vec![
                SpecSource {
                    target: "oh-my-bash".to_string(),
                    id: None,
                    kind: None,
                    ref_name: None,
                    theme: None,
                    enable: vec![],
                },
                SpecSource {
                    target: "https://github.com/rcaloras/bash-preexec.git".to_string(),
                    id: Some("preexec".to_string()),
                    kind: None,
                    ref_name: None,
                    theme: None,
                    enable: vec![],
                },
            ],
        };
        assert_eq!(
            spec.entry_for_id("oh-my-bash").unwrap().target,
            "oh-my-bash"
        );
        assert_eq!(
            spec.entry_for_id("preexec").unwrap().target,
            "https://github.com/rcaloras/bash-preexec.git"
        );
        assert!(spec.entry_for_id("unknown").is_none());
        // A bare non-catalog word resolves to nothing here (derived at
        // sync time from the origin).
        let wild = SpecSource {
            target: "owner/repo".to_string(),
            id: None,
            kind: None,
            ref_name: None,
            theme: None,
            enable: vec![],
        };
        assert_eq!(resolve_entry_id(&wild), None);
    }

    const LEGACY_SPEC_TOML: &str = "schema = \"niubash:plugin-spec@0.1.0\"\n\
        \n\
        [[sources]]\n\
        target = \"oh-my-bash\"\n\
        enable = [\"git\", \"npm\"]\n\
        theme = \"agnoster\"\n\
        \n\
        [[sources]]\n\
        target = \"rcaloras/bash-preexec\"\n\
        enable = [\"bash-preexec.sh\"]\n";

    #[test]
    fn migrate_converts_the_legacy_toml_spec() {
        let _env_lock = crate::test_support::PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (path, _guard) = temp_spec("migrate");
        let dir = path.parent().unwrap().to_path_buf();
        let legacy_path = dir.join("plugins.toml");
        fs::write(&legacy_path, LEGACY_SPEC_TOML).unwrap();

        // The runtime is blind to the TOML form until migrate runs.
        assert!(load_spec().unwrap().is_none());

        let report = migrate_legacy_spec()
            .unwrap()
            .expect("legacy spec migrates");
        assert_eq!(
            report.sources,
            ["oh-my-bash", "rcaloras/bash-preexec"],
            "{report:?}"
        );
        let backup = report.backup.expect("legacy renamed aside");
        assert!(
            backup
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("plugins.toml.migrated-"),
            "{backup:?}"
        );
        assert!(!legacy_path.exists(), "legacy renamed, not copied");
        assert_eq!(
            fs::read_to_string(&backup).unwrap(),
            LEGACY_SPEC_TOML,
            "the backup keeps the original bytes"
        );

        let loaded = load_spec().unwrap().expect("spec present after migrate");
        assert_eq!(loaded.sources.len(), 2);
        assert_eq!(loaded.sources[0].theme.as_deref(), Some("agnoster"));
        assert_eq!(loaded.sources[0].enable, ["git", "npm"]);
        assert_eq!(loaded.sources[1].target, "rcaloras/bash-preexec");

        // Second run: nothing left to migrate.
        assert!(migrate_legacy_spec().unwrap().is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrate_merges_into_an_existing_json_spec_by_target() {
        let _env_lock = crate::test_support::PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (path, _guard) = temp_spec("migrate-merge");
        let dir = path.parent().unwrap().to_path_buf();
        // The JSON spec already declares oh-my-bash (its theme wins);
        // the legacy spec re-declares it and adds one more source.
        save_spec(&PluginSpec {
            schema: None,
            sources: vec![SpecSource {
                target: "oh-my-bash".to_string(),
                id: None,
                kind: None,
                ref_name: None,
                theme: Some("demox".to_string()),
                enable: vec!["git".to_string()],
            }],
        })
        .unwrap();
        fs::write(dir.join("plugins.toml"), LEGACY_SPEC_TOML).unwrap();

        let report = migrate_legacy_spec()
            .unwrap()
            .expect("legacy spec migrates");
        assert_eq!(report.sources, ["rcaloras/bash-preexec"], "{report:?}");
        let loaded = load_spec().unwrap().expect("spec present");
        assert_eq!(loaded.sources.len(), 2);
        assert_eq!(
            loaded.sources[0].theme.as_deref(),
            Some("demox"),
            "the JSON entry wins by target"
        );
        assert_eq!(loaded.sources[1].target, "rcaloras/bash-preexec");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrate_skips_an_unconvertible_spec_and_leaves_it() {
        let _env_lock = crate::test_support::PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (path, _guard) = temp_spec("migrate-bad");
        let dir = path.parent().unwrap().to_path_buf();
        let legacy_path = dir.join("plugins.toml");
        fs::write(&legacy_path, "[invalid TOML\n").unwrap();

        let report = migrate_legacy_spec()
            .unwrap()
            .expect("a bad spec is reported, not an error");
        assert!(report.backup.is_none(), "{report:?}");
        assert_eq!(report.skipped.len(), 1, "{report:?}");
        assert!(
            report.skipped[0].contains("plugins.toml"),
            "{}",
            report.skipped[0]
        );
        assert!(legacy_path.is_file(), "the bad spec is left in place");
        assert!(!path.exists(), "no JSON spec was written");
        let _ = fs::remove_dir_all(&dir);
    }
}
