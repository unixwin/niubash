mod tests {
    use super::super::*;

    const FILES: &[SkillFile] = &[
        SkillFile {
            rel: "SKILL.md",
            content: "# bundle\n",
        },
        SkillFile {
            rel: "references/quickref.md",
            content: "quickref\n",
        },
    ];

    #[test]
    fn resolve_target_named_all_and_paths() {
        assert!(matches!(
            resolve_target("claude").unwrap(),
            TargetSpec::Named("claude")
        ));
        assert!(matches!(resolve_target("all").unwrap(), TargetSpec::All));
        assert!(matches!(
            resolve_target("C:/tmp/skills").unwrap(),
            TargetSpec::Dir(_)
        ));
        assert!(resolve_target("").is_err());
    }

    #[test]
    fn issue579_codex_is_a_named_target() {
        // Codex is the product's headline agent host; its skills root is
        // the vendor convention ~/.codex/skills.
        assert!(matches!(
            resolve_target("codex").unwrap(),
            TargetSpec::Named("codex")
        ));
        assert!(NAMED_TARGETS.contains(&("codex", ".codex/skills")));
    }

    #[test]
    fn issue579_unknown_bare_word_errors_and_lists_names() {
        // The regression shape: a typo'd name used to install silently
        // into ./<typo>/niubash under the current directory.
        for typo in ["cluade", "codexx", "skills", "agents"] {
            let err = match resolve_target(typo) {
                Ok(_) => panic!("{typo} must be rejected as an unknown bare word"),
                Err(e) => e.to_string(),
            };
            assert!(err.contains(typo), "{err}");
            assert!(err.contains("codex"), "{err}");
            assert!(err.contains("claude"), "{err}");
        }
    }

    #[test]
    fn issue579_path_shaped_and_explicit_dir_forms_stay_directories() {
        // "/abs/skills" is not in this list anymore: a leading-`/`
        // spelling is a shell dialect spelling since niubash#1084 and
        // resolves under the shell root — it is pinned, with the root
        // under the test's control, in
        // issue1084_root_spellings_resolve_under_the_shell_root.
        for spec in [
            "./skills",
            "../skills",
            "a/b",
            "a\\b",
            "C:\\skills",
            "~/skills",
            ".hidden/skills",
        ] {
            assert!(
                matches!(resolve_target(spec).unwrap(), TargetSpec::Dir(_)),
                "{spec}"
            );
        }
        // The explicit form also covers a bare directory name.
        match resolve_target("dir:skills").unwrap() {
            TargetSpec::Dir(dir) => assert_eq!(dir, PathBuf::from("skills")),
            _ => panic!("dir:skills must be a directory target"),
        }
        assert!(resolve_target("dir:").is_err());
    }

    #[test]
    fn install_then_check_is_up_to_date() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("skills").join(SKILL_DIR_NAME);
        assert_eq!(install_files(FILES, &dir).unwrap(), 2);
        let status = check_target(FILES, &dir);
        assert!(status.installed);
        assert!(status.up_to_date);
        assert!(status.missing.is_empty());
        assert!(status.differing.is_empty());
        // Parents were created, content written verbatim.
        assert_eq!(
            fs::read_to_string(dir.join("references/quickref.md")).unwrap(),
            "quickref\n"
        );
    }

    #[test]
    fn check_reports_missing_and_drift() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(SKILL_DIR_NAME);
        let absent = check_target(FILES, &dir);
        assert!(!absent.installed);
        assert_eq!(absent.missing.len(), 2);

        install_files(FILES, &dir).unwrap();
        fs::write(dir.join("SKILL.md"), "# edited\n").unwrap();
        let drifted = check_target(FILES, &dir);
        assert!(drifted.installed);
        assert!(!drifted.up_to_date);
        assert_eq!(drifted.differing, vec!["SKILL.md"]);
    }

    #[test]
    fn skill_digest_is_stable_hex() {
        let digest = skill_digest(FILES).unwrap();
        assert_eq!(digest.len(), 64);
        let again = skill_digest(FILES).unwrap();
        assert_eq!(digest, again);
    }

    #[test]
    fn bundle_version_reads_the_generated_stamp() {
        const STAMPED: &[SkillFile] = &[SkillFile {
            rel: "SKILL.md",
            content: "# bundle\n- **Bundle version**: niubash 1.5.1 (generated; see scripts/generate-skill.py).\n",
        }];
        assert_eq!(bundle_version(STAMPED).as_deref(), Some("1.5.1"));
        // No stamp line, and no SKILL.md at all, both read as unknown.
        assert_eq!(bundle_version(FILES), None);
        assert_eq!(bundle_version(&[]), None);
    }

    /// niubash#1084: native and relative spellings are not dialect
    /// spellings — they pass through byte-for-byte on every platform,
    /// exactly as before the classifier routing.
    #[test]
    fn issue1084_native_and_relative_spellings_are_untouched() {
        for (spec, want) in [
            ("dir:F:/ext-build/probe", "F:/ext-build/probe"),
            ("dir:F:\\ext-build\\probe", "F:\\ext-build\\probe"),
            ("dir:skills", "skills"),
            ("./skills", "./skills"),
        ] {
            match resolve_target(spec).unwrap() {
                TargetSpec::Dir(dir) => assert_eq!(dir, PathBuf::from(want), "{spec}"),
                _ => panic!("{spec} must be a directory target"),
            }
        }
    }

    #[cfg(windows)]
    fn unique_temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "niu-skill-{}-{}-{}",
            label,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(windows)]
    fn clear_root_env() {
        for name in ["NIU_ROOT", "RUBASH_ROOT", "__RUBASH_SHELL_ROOT"] {
            std::env::remove_var(name);
        }
    }

    /// niubash#1084: `/tmp/...` names the per-user temp namespace the
    /// shell resolves, anchored at TMPDIR — never the root of
    /// whichever drive the process cwd sits on. The resolved path is
    /// absolute, which is what makes install and status agree from
    /// any cwd on any drive.
    #[cfg(windows)]
    #[test]
    fn issue1084_tmp_spelling_resolves_to_the_temp_base() {
        let _env_lock = crate::test_support::PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _restore = crate::test_support::ProcessEnvRestore::new(&[
            "TMPDIR",
            "NIU_ROOT",
            "RUBASH_ROOT",
            "__RUBASH_SHELL_ROOT",
        ]);
        let tmp_base = unique_temp_dir("tmp-base");
        std::env::set_var("TMPDIR", &tmp_base);
        clear_root_env();

        for spec in ["dir:/tmp/issue1084-probe", "/tmp/issue1084-probe"] {
            match resolve_target(spec).unwrap() {
                TargetSpec::Dir(dir) => {
                    assert_eq!(dir, tmp_base.join("issue1084-probe"), "{spec}");
                    assert!(dir.is_absolute(), "{spec}");
                }
                _ => panic!("{spec} must be a directory target"),
            }
        }
        let _ = fs::remove_dir_all(tmp_base);
    }

    /// niubash#1084: the POSIX drive form names that drive from any
    /// cwd — `/f/...` issued on C: is `F:\...`, not `C:\f\...`.
    #[cfg(windows)]
    #[test]
    fn issue1084_drive_spelling_resolves_to_that_drive() {
        for (spec, want) in [
            ("dir:/f/ext-build/probe", "F:/ext-build/probe"),
            ("dir:/c", "C:/"),
        ] {
            match resolve_target(spec).unwrap() {
                TargetSpec::Dir(dir) => assert_eq!(dir, PathBuf::from(want), "{spec}"),
                _ => panic!("{spec} must be a directory target"),
            }
        }
    }

    /// niubash#1084: install-tree spellings resolve under the shell
    /// root the host published as NIU_ROOT (the snapshot mirrors it
    /// into the engine's lookup name), and `/home` names the users
    /// directory — the same answers `cd` gives.
    #[cfg(windows)]
    #[test]
    fn issue1084_root_spellings_resolve_under_the_shell_root() {
        let _env_lock = crate::test_support::PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _restore = crate::test_support::ProcessEnvRestore::new(&[
            "HOME",
            "NIU_ROOT",
            "RUBASH_ROOT",
            "__RUBASH_SHELL_ROOT",
        ]);
        let root = unique_temp_dir("shell-root");
        std::env::set_var("NIU_ROOT", &root);
        std::env::remove_var("RUBASH_ROOT");
        std::env::remove_var("__RUBASH_SHELL_ROOT");

        for (spec, want) in [
            ("dir:/etc/probe", root.join("etc").join("probe")),
            ("dir:/", root.clone()),
            ("/abs/skills", root.join("abs").join("skills")),
        ] {
            match resolve_target(spec).unwrap() {
                TargetSpec::Dir(dir) => assert_eq!(dir, want, "{spec}"),
                _ => panic!("{spec} must be a directory target"),
            }
        }

        let users = unique_temp_dir("users");
        let home = users.join("testuser");
        fs::create_dir_all(&home).unwrap();
        std::env::set_var("HOME", &home);
        match resolve_target("dir:/home/other").unwrap() {
            TargetSpec::Dir(dir) => assert_eq!(dir, users.join("other")),
            _ => panic!("dir:/home/other must be a directory target"),
        }
        let _ = fs::remove_dir_all(root);
        let _ = fs::remove_dir_all(users);
    }

    /// niubash#1084: a leading-`/` spelling the classifier has no
    /// ruling for is an error, never a silent landing on the current
    /// drive. `/dev/null` is the deterministic case: the classifier
    /// maps it to the NUL device in every environment, root or not,
    /// and a device is not a directory.
    #[cfg(windows)]
    #[test]
    fn issue1084_unclassifiable_spelling_is_rejected() {
        let _env_lock = crate::test_support::PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _restore = crate::test_support::ProcessEnvRestore::new(&[
            "NIU_ROOT",
            "RUBASH_ROOT",
            "__RUBASH_SHELL_ROOT",
        ]);
        clear_root_env();
        let err = match resolve_target("dir:/dev/null") {
            Ok(_) => panic!("dir:/dev/null must be rejected"),
            Err(e) => e.to_string(),
        };
        assert!(err.contains("/dev/null"), "{err}");
    }
}
