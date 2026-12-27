mod tests {
    use super::super::*;

    fn mirror(name: &str, git_instead_of_base: Option<&str>) -> ResolvedMirror {
        ResolvedMirror {
            name: name.to_string(),
            git_instead_of_base: git_instead_of_base.map(str::to_string),
        }
    }

    #[test]
    fn none_mirror_rewrites_nothing() {
        let none = ResolvedMirror::none();
        assert!(none.is_none());
        assert!(git_clone_args_with(&none, "https://github.com/o/r.git").is_empty());
    }

    #[test]
    fn git_instead_of_args_only_for_github_origins() {
        let custom = mirror("custom", Some("https://gitclone.example.com/github.com"));
        assert_eq!(
            git_clone_args_with(&custom, "https://github.com/ohmybash/oh-my-bash.git"),
            vec![
                "-c".to_string(),
                "url.https://gitclone.example.com/github.com.insteadOf=https://github.com/"
                    .to_string(),
            ]
        );
        // Non-GitHub origins get no insteadOf config.
        assert!(git_clone_args_with(&custom, "https://gitlab.com/o/r.git").is_empty());
        assert!(git_clone_args_with(&custom, "D:/local/repo").is_empty());
        assert!(git_clone_args_with(&custom, "git@github.com:o/r.git").is_empty());
    }

    #[test]
    fn base_normalization_for_pasted_urls() {
        assert_eq!(
            normalize_git_base("https://git.example.com/github.com").unwrap(),
            "https://git.example.com/github.com/"
        );
        assert_eq!(
            normalize_git_base("https://git.example.com/github.com/").unwrap(),
            "https://git.example.com/github.com/"
        );
        assert_eq!(
            normalize_git_base("  https://git.example.com/github.com/// ").unwrap(),
            "https://git.example.com/github.com/"
        );
        assert!(normalize_git_base("git.example.com").is_err());
        assert!(normalize_git_base("ftp://git.example.com").is_err());
        assert!(normalize_git_base("https://").is_err());
        assert!(normalize_git_base("").is_err());
        // The bare scheme names no host and says so; the old check ran
        // after the trailing slashes were stripped, so it never fired and
        // the error echoed the mangled `'https:'`.
        for bare in ["https://", "http://", "https:///mirror"] {
            let message = normalize_git_base(bare).unwrap_err().to_string();
            assert!(message.contains("no host"), "{bare}: {message}");
        }
        // Scheme case is URL-insignificant and normalizes to lower case.
        assert_eq!(
            normalize_git_base("HTTPS://git.example.com/github.com").unwrap(),
            "https://git.example.com/github.com/"
        );
    }

    // ── config-file behavior (env-scoped temp file) ────────────────────────

    /// `NIU_MIRRORS` is process-global; serialize against every other
    /// env-mutating test in the crate (sources.rs uses the same lock for
    /// `NIU_PLUGIN_SOURCES_ROOT`).
    fn with_temp_mirrors(test: impl FnOnce(&std::path::Path)) {
        let _guard = crate::test_support::PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mirrors.json");
        std::env::set_var("NIU_MIRRORS", &path);
        test(&path);
        std::env::remove_var("NIU_MIRRORS");
    }

    #[test]
    fn missing_config_means_direct() {
        with_temp_mirrors(|path| {
            assert!(!path.exists());
            assert!(resolve_active_mirror().is_none());
            assert!(git_clone_args("https://github.com/o/r.git").is_empty());
        });
    }

    #[test]
    fn malformed_config_degrades_to_direct() {
        with_temp_mirrors(|path| {
            fs::write(path, "this is { not json").unwrap();
            assert!(resolve_active_mirror().is_none());
            assert!(load_mirror_config().is_err());
        });
    }

    /// A blank mirrors.json (zero-byte or whitespace-only — the shape of
    /// a never-written or truncated file) reads as the default config:
    /// the TOML reader took an empty mirrors.toml as all-default, so the
    /// JSON reader must not turn the same file into a hard error for
    /// `mirror list` / doctor / the `mirror set` writers.
    #[test]
    fn blank_config_reads_as_default_direct() {
        with_temp_mirrors(|path| {
            fs::write(path, "").unwrap();
            let config = load_mirror_config()
                .unwrap()
                .expect("a blank file is present-but-empty, not missing");
            assert_eq!(config, MirrorConfig::default());
            assert!(resolve_active_mirror().is_none());
            assert!(git_clone_args("https://github.com/o/r.git").is_empty());
            // The write consumers proceed over it instead of erroring.
            set_direct().unwrap();
            assert_eq!(
                load_mirror_config().unwrap().unwrap().active.as_deref(),
                Some("none")
            );
            // Whitespace-only is the same shape.
            fs::write(path, " \n").unwrap();
            assert_eq!(
                load_mirror_config().unwrap().unwrap(),
                MirrorConfig::default()
            );
            assert!(resolve_active_mirror().is_none());
        });
    }

    /// The migrate bridge validates an existing mirrors.json before
    /// keeping it: a blank one is empty (kept, conversion proceeds),
    /// not a config niu "cannot read".
    #[test]
    fn migrate_keeps_a_blank_existing_json_config() {
        with_temp_mirrors(|path| {
            let legacy = path.with_file_name("mirrors.toml");
            fs::write(&legacy, "active = \"none\"\n").unwrap();
            fs::write(path, "").unwrap();
            let report = migrate_legacy_mirrors().unwrap().unwrap();
            assert!(report.kept_existing);
            assert!(report.skipped.is_empty());
            assert!(report.backup.is_some());
            assert!(!legacy.exists(), "legacy renamed aside");
        });
    }

    #[test]
    fn set_custom_git_mirror_roundtrips_and_rewrites() {
        with_temp_mirrors(|path| {
            let stored = set_custom_git_mirror("https://git.example.com/github.com").unwrap();
            assert_eq!(stored, "https://git.example.com/github.com/");
            let text = fs::read_to_string(path).unwrap();
            assert!(text.contains(MIRRORS_SCHEMA));
            assert!(text.contains("\"active\": \"custom\""));
            let config = load_mirror_config().unwrap().unwrap();
            assert_eq!(config.active.as_deref(), Some("custom"));
            assert_eq!(
                config.github.unwrap().git_instead_of.as_deref(),
                Some("https://git.example.com/github.com/")
            );
            assert_eq!(
                git_clone_args("https://github.com/o/r.git"),
                vec![
                    "-c".to_string(),
                    "url.https://git.example.com/github.com/.insteadOf=https://github.com/"
                        .to_string()
                ]
            );
        });
    }

    #[test]
    fn set_direct_roundtrips_and_preserves_the_custom_section() {
        with_temp_mirrors(|_path| {
            set_custom_git_mirror("https://git.example.com/github.com/").unwrap();
            set_direct().unwrap();
            let config = load_mirror_config().unwrap().unwrap();
            assert_eq!(config.active.as_deref(), Some("none"));
            assert!(config.github.is_some(), "custom section preserved");
            assert!(resolve_active_mirror().is_none());
            assert!(git_clone_args("https://github.com/o/r.git").is_empty());
        });
    }

    /// A hand-edited TOML file from the download era (prefix / releases
    /// channels) converts through the one-shot bridge: the legacy keys
    /// are dropped, the git channel still resolves. The runtime itself
    /// never reads the TOML form.
    #[test]
    fn legacy_toml_with_download_channels_migrates_and_drops_them() {
        with_temp_mirrors(|path| {
            let legacy = path.with_file_name("mirrors.toml");
            fs::write(
                &legacy,
                concat!(
                    "schema = \"niubash:mirrors@0.1.0\"\n",
                    "active = \"custom\"\n",
                    "\n[github]\n",
                    "prefix = \"https://mirror.corp.cn/\"\n",
                    "git_instead_of = \"https://git.corp.cn/github.com/\"\n",
                    "\n[github.releases]\n",
                    "prefix = \"https://release.corp.cn/\"\n",
                ),
            )
            .unwrap();
            // Invisible to the runtime until the bridge runs.
            assert!(load_mirror_config().unwrap().is_none());
            let report = migrate_legacy_mirrors().unwrap().unwrap();
            assert!(!report.kept_existing);
            assert!(report.skipped.is_empty());
            let backup = report.backup.expect("legacy file renamed aside");
            assert!(backup.exists());
            assert!(!legacy.exists());
            let mirror = resolve_active_mirror();
            assert_eq!(
                mirror.git_instead_of_base.as_deref(),
                Some("https://git.corp.cn/github.com/")
            );
            assert_eq!(
                git_clone_args("https://github.com/o/r.git"),
                vec![
                    "-c".to_string(),
                    "url.https://git.corp.cn/github.com/.insteadOf=https://github.com/".to_string()
                ]
            );
            // A second run is a no-op.
            assert!(migrate_legacy_mirrors().unwrap().is_none());
        });
    }

    #[test]
    fn unknown_active_name_degrades_to_direct() {
        with_temp_mirrors(|path| {
            fs::write(path, "{ \"active\": \"dead-mirror\" }").unwrap();
            assert!(resolve_active_mirror().is_none());
        });
    }

    /// A legacy config that does not parse is named and left in place;
    /// no JSON is written (the spec face's named-skip discipline).
    #[test]
    fn migrate_skips_an_unparseable_legacy_config() {
        with_temp_mirrors(|path| {
            let legacy = path.with_file_name("mirrors.toml");
            fs::write(&legacy, "this is [ not toml").unwrap();
            let report = migrate_legacy_mirrors().unwrap().unwrap();
            assert!(report.backup.is_none());
            assert_eq!(report.skipped.len(), 1);
            assert!(legacy.exists(), "skipped file stays put");
            assert!(!path.exists(), "no JSON written for a skipped config");
        });
    }

    /// An existing JSON config wins wholesale: the legacy file is only
    /// renamed aside, the JSON content is untouched.
    #[test]
    fn migrate_keeps_an_existing_json_config() {
        with_temp_mirrors(|path| {
            set_custom_git_mirror("https://json.example.com/github.com").unwrap();
            let before = fs::read_to_string(path).unwrap();
            let legacy = path.with_file_name("mirrors.toml");
            fs::write(
                &legacy,
                "active = \"custom\"\n\n[github]\ngit_instead_of = \"https://toml.example.com/github.com/\"\n",
            )
            .unwrap();
            let report = migrate_legacy_mirrors().unwrap().unwrap();
            assert!(report.kept_existing);
            assert!(report.backup.is_some());
            assert!(!legacy.exists());
            assert_eq!(fs::read_to_string(path).unwrap(), before);
            assert_eq!(
                resolve_active_mirror().git_instead_of_base.as_deref(),
                Some("https://json.example.com/github.com/")
            );
        });
    }

    #[test]
    fn set_custom_git_mirror_rejects_non_urls() {
        with_temp_mirrors(|_path| {
            assert!(set_custom_git_mirror("not a url").is_err());
            assert!(set_custom_git_mirror("").is_err());
        });
    }

    /// niubash#303: the shipped template's community examples must never
    /// recommend a mirror that has been dead for years — hub.fastgit.xyz
    /// 404s since ~2021 and still sat in every freshly-rendered
    /// mirrors.toml. The JSON render carries no examples at all (JSON has
    /// no comments; the examples moved to the plugin guide), so the
    /// rendered file can never embed a dead — or any — mirror URL.
    #[test]
    fn rendered_config_embeds_no_mirror_examples() {
        with_temp_mirrors(|path| {
            set_direct().unwrap();
            let text = fs::read_to_string(path).unwrap();
            assert!(
                !text.contains("fastgit"),
                "render still recommends the dead hub.fastgit.xyz:\n{text}"
            );
            assert!(
                !text.contains("git_instead_of"),
                "render embeds a mirror example:\n{text}"
            );
            assert!(text.contains(MIRRORS_SCHEMA));
            assert!(load_mirror_config().unwrap().is_some());
        });
    }
}
