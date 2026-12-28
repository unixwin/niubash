mod tests {
    use super::super::*;

    #[test]
    fn test_get_builtin_commands() {
        let commands = CommandCompleter::get_builtin_commands();
        assert!(commands.contains(&"cd".to_string()));
        // The inventory is delegated live from rubash, whose #759 item 4
        // dropped the zsh setopt/unsetopt aliases; option management is
        // served by the bash-aligned shopt builtin.
        assert!(commands.contains(&"shopt".to_string()));
        assert!(!commands.contains(&"setopt".to_string()));
        assert!(!commands.contains(&"unsetopt".to_string()));
        assert!(!commands.contains(&"ls".to_string()));
        assert!(!commands.contains(&"cp".to_string()));
        assert!(!commands.contains(&"self-update".to_string()));
        assert!(!commands.contains(&"update-niubash".to_string()));
    }

    #[test]
    fn issue833_poisoned_command_caches_still_serve() {
        // niubash#833: poison both command caches the way a panic in
        // a writer would. Before the fix every later lookup degraded
        // to a full rescan and `invalidate_command_caches` silently
        // stopped clearing, so a stale list could be served forever.
        fn poison<T: Send>(mutex: &'static Mutex<T>) {
            std::thread::scope(|scope| {
                let handle = scope.spawn(move || {
                    let _guard = mutex.lock().unwrap();
                    panic!("issue833: deliberate command-cache poison");
                });
                assert!(handle.join().is_err());
            });
            assert!(mutex.lock().is_err());
        }
        poison(&ALL_COMMANDS_CACHE);
        poison(&PATH_CMD_CACHE);

        let commands = CommandCompleter::get_all_commands();
        assert!(commands.contains(&"echo".to_string()));
        CommandCompleter::invalidate_command_caches();
        let commands = CommandCompleter::get_all_commands();
        assert!(commands.contains(&"echo".to_string()));
    }

    #[test]
    fn test_command_exists() {
        // Serialized with the C1 cache test below: it reassigns the
        // process PATH under this lock, and the sample-then-reprobe
        // shape here must not straddle that mutation (the sampled name
        // can belong to a PATH dir that exists only mid-mutation).
        let _process_lock = crate::test_support::PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        assert!(CommandCompleter::command_exists("cd"));
        assert!(!CommandCompleter::command_exists(
            "__niubash_missing_command_for_completion_test__"
        ));

        // Verify PATH command lookup without hardcoding platform-specific binaries.
        if let Some(any_path_cmd) = CommandCompleter::get_path_commands().first() {
            assert!(CommandCompleter::command_exists(any_path_cmd));
        }
    }

    struct PathEnvGuard {
        previous: Option<std::ffi::OsString>,
    }

    impl PathEnvGuard {
        /// Prepend `dir` to the process PATH (the real PATH stays
        /// reachable, so concurrent tests keep resolving real tools).
        fn prepend(dir: &std::path::Path) -> Self {
            let previous = std::env::var_os("PATH");
            let mut paths = vec![dir.to_path_buf()];
            if let Some(old) = &previous {
                paths.extend(std::env::split_paths(old));
            }
            std::env::set_var("PATH", std::env::join_paths(paths).unwrap());
            Self { previous }
        }
    }

    impl Drop for PathEnvGuard {
        fn drop(&mut self) {
            match &self.previous {
                Some(value) => std::env::set_var("PATH", value),
                None => std::env::remove_var("PATH"),
            }
        }
    }

    fn fake_executable(dir: &std::path::Path, base: &str) {
        // Unix admits the extensionless name; Windows admits the .exe
        // twin and strips the extension to the same completion name.
        for name in [base.to_string(), format!("{base}.exe")] {
            let path = dir.join(name);
            std::fs::write(&path, "#!/bin/sh\n").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
    }

    #[test]
    fn path_command_cache_retires_on_path_change_and_explicit_invalidation() {
        // Audit item C1: a PATH assignment mid-session must reach
        // command completion (the old cache scanned once and served
        // forever), and a filesystem change under an unchanged PATH
        // must land after the explicit invalidation the shell runs on
        // `hash` / `wpm` lines.
        let _process_lock = crate::test_support::PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        fake_executable(dir_a.path(), "niu-c1-probe-alpha");
        fake_executable(dir_b.path(), "niu-c1-probe-beta");

        let path_a = PathEnvGuard::prepend(dir_a.path());
        let commands = CommandCompleter::get_all_commands();
        assert!(commands.contains(&"niu-c1-probe-alpha".to_string()));
        assert!(!commands.contains(&"niu-c1-probe-beta".to_string()));
        drop(path_a);

        // Reassigning PATH moves the fingerprint: beta's universe
        // replaces alpha's without any explicit invalidation.
        let _path_b = PathEnvGuard::prepend(dir_b.path());
        let commands = CommandCompleter::get_all_commands();
        assert!(commands.contains(&"niu-c1-probe-beta".to_string()));
        assert!(!commands.contains(&"niu-c1-probe-alpha".to_string()));

        // A new file in an already-listed PATH dir does not move the
        // fingerprint, so the cache keeps serving the scanned universe
        // until the shell's explicit invalidation runs.
        fake_executable(dir_b.path(), "niu-c1-probe-gamma");
        let commands = CommandCompleter::get_all_commands();
        assert!(!commands.contains(&"niu-c1-probe-gamma".to_string()));
        CommandCompleter::invalidate_command_caches();
        let commands = CommandCompleter::get_all_commands();
        assert!(commands.contains(&"niu-c1-probe-gamma".to_string()));
    }

    #[test]
    fn command_completion_uses_substring_matching_when_configured() {
        let ctx = CompletionContext::with_behavior(
            std::path::PathBuf::from("."),
            "ep".to_string(),
            2,
            crate::completion::CompletionBehavior {
                match_mode: crate::completion::CompletionMatchMode::Substring,
                ..crate::completion::CompletionBehavior::default()
            },
        );
        let result = CommandCompleter::complete(&ctx).unwrap().unwrap();
        assert!(result.completions.contains(&"grep".to_string()));
    }

    #[test]
    fn command_completion_includes_common_commands_for_partial_input() {
        // pwsh is in the Windows common-command table; the Unix edition shows
        // cross-platform staples instead (see get_common_commands).
        #[cfg(windows)]
        let (prefix, expected) = ("pw", "pwsh");
        #[cfg(unix)]
        let (prefix, expected) = ("gr", "grep");
        let ctx = CompletionContext::new(
            std::path::PathBuf::from("."),
            prefix.to_string(),
            prefix.len(),
        );
        let result = CommandCompleter::complete(&ctx).unwrap().unwrap();
        assert!(result.completions.contains(&expected.to_string()));
        // The retired oh-my-niu command must not complete any more (#145);
        // with no other "oh-" candidate the completer yields nothing.
        let ctx = CompletionContext::new(std::path::PathBuf::from("."), "oh-".to_string(), 3);
        let retired = CommandCompleter::complete(&ctx).unwrap();
        assert!(!retired
            .map(|r| r.completions.contains(&"oh-my-niu".to_string()))
            .unwrap_or(false));
    }

    #[cfg(windows)]
    #[test]
    fn windows_path_scan_accepts_upper_case_executable_extensions() {
        // System32 ships ARP.EXE, HOSTNAME.EXE, ROUTE.EXE, PING.EXE, … with
        // upper-case extensions; Windows resolves `arp` to `ARP.EXE`
        // regardless of case, so completion must offer it too.
        let _process_lock = crate::test_support::PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "NIU-UPPER-PROBE.EXE",
            "niu-mixed-probe.Bat",
            "niu-lower-probe.cmd",
        ] {
            std::fs::write(dir.path().join(name), "@echo off\r\n").unwrap();
        }
        let _path = PathEnvGuard::prepend(dir.path());
        let commands = CommandCompleter::get_all_commands();
        assert!(
            commands.contains(&"NIU-UPPER-PROBE".to_string()),
            "upper-case .EXE must complete: {commands:?}"
        );
        assert!(
            commands.contains(&"niu-mixed-probe".to_string()),
            "mixed-case .Bat must complete: {commands:?}"
        );
        assert!(
            commands.contains(&"niu-lower-probe".to_string()),
            "lower-case .cmd must complete: {commands:?}"
        );
    }

    #[test]
    fn command_completion_respects_case_sensitivity_and_result_cap() {
        let ctx = CompletionContext::with_behavior(
            std::path::PathBuf::from("."),
            "GRE".to_string(),
            3,
            crate::completion::CompletionBehavior {
                case_sensitive: true,
                max_command_results: Some(1),
                ..crate::completion::CompletionBehavior::default()
            },
        );
        let completions = CommandCompleter::complete(&ctx)
            .unwrap()
            .map(|result| result.completions)
            .unwrap_or_default();
        assert!(!completions.contains(&"grep".to_string()));

        let limited = CompletionContext::with_behavior(
            std::path::PathBuf::from("."),
            "".to_string(),
            0,
            crate::completion::CompletionBehavior {
                max_command_results: Some(1),
                ..crate::completion::CompletionBehavior::default()
            },
        );
        let result = CommandCompleter::complete(&limited).unwrap().unwrap();
        assert_eq!(result.completions.len(), 1);
    }
}
