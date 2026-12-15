mod tests {
    use super::super::*;
    use crate::test_support::PROCESS_STATE_LOCK;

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

    fn unique_temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "niu-pathutils-{}-{}-{}",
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

    /// niubash#302: `HOME` alone must sandbox the whole product. With
    /// `HOME` pointing at an isolated dir and `USERPROFILE` deliberately
    /// left at a DIFFERENT dir, the shared resolver has to pick `HOME` —
    /// the explicit override never loses to the system profile on any
    /// platform (the default Windows session, `HOME` unset, still falls
    /// through to `USERPROFILE` exactly as before).
    #[test]
    fn home_env_overrides_userprofile_for_isolation() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = unique_temp_dir("home-first");
        let isolated = temp.join("isolated-home");
        let profile = temp.join("real-profile");
        fs::create_dir_all(&isolated).unwrap();
        fs::create_dir_all(&profile).unwrap();
        let _home = EnvGuard::set("HOME", &isolated);
        let _userprofile = EnvGuard::set("USERPROFILE", &profile);
        assert_eq!(
            shell_home_dir().unwrap(),
            normalize_existing_host_path(isolated)
        );
    }

    /// The `HOME`-unset fallback keeps the Windows `USERPROFILE` convention
    /// (default home semantics unchanged — niubash#302 only re-ranks an
    /// explicit override).
    #[test]
    fn userprofile_is_the_fallback_when_home_is_unset() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = unique_temp_dir("userprofile-fallback");
        let profile = temp.join("profile");
        fs::create_dir_all(&profile).unwrap();
        let _home = EnvGuard {
            name: "HOME",
            previous: std::env::var_os("HOME"),
        };
        std::env::remove_var("HOME");
        let _userprofile = EnvGuard::set("USERPROFILE", &profile);
        assert_eq!(
            shell_home_dir().unwrap(),
            normalize_existing_host_path(profile)
        );
    }

    /// niubash#627 G2: the unified resolver roots `/tmp` in the
    /// caller-supplied session base (the engine-resolved TMPDIR
    /// backing), NOT in the process temp dir — a session
    /// `TMPDIR=/x` assignment is exactly what changes the supplied
    /// base. `/var/tmp` deliberately stays on the process source,
    /// matching the engine, and the enclave arms are untouched.
    #[test]
    fn issue627_g2_tmp_arm_roots_in_the_session_base() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = unique_temp_dir("g2-session-base");
        let root = temp.join("root");
        let session_base = temp.join("session-temp");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&session_base).unwrap();
        let _root = EnvGuard::set("NIU_ROOT", &root);

        assert_eq!(
            resolve_logical_shell_path("/tmp", &session_base).as_deref(),
            Some(session_base.as_path())
        );
        assert_eq!(
            resolve_logical_shell_path("/tmp/deep/file.txt", &session_base).as_deref(),
            Some(session_base.join("deep").join("file.txt").as_path())
        );
        // Even when the supplied base IS the process temp the arm
        // answers through it (one code path, no special case).
        let process = std::env::temp_dir();
        assert_eq!(
            resolve_logical_shell_path("/tmp", &process).as_deref(),
            Some(process.as_path())
        );
        // /var/tmp never follows the session base (engine parity).
        assert_eq!(
            resolve_logical_shell_path("/var/tmp", &session_base).as_deref(),
            Some(process.join("var").join("tmp").as_path())
        );
        // The untouched arms keep their shapes.
        assert_eq!(
            resolve_logical_shell_path("/", &session_base).as_deref(),
            Some(root.as_path())
        );
        assert_eq!(
            resolve_logical_shell_path("/bin/ls", &session_base).as_deref(),
            Some(root.join("bin").join("ls").as_path())
        );
        let _ = fs::remove_dir_all(temp);
    }

    /// niubash#627 G2: with no shell root configured the resolver
    /// stays out entirely (the pre-existing gate), so stateless
    /// readers on an unenclaved host see plain paths, exactly as
    /// before the unification.
    #[test]
    fn issue627_g2_resolver_stays_out_without_a_root() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _root = EnvGuard {
            name: "NIU_ROOT",
            previous: std::env::var_os("NIU_ROOT"),
        };
        std::env::remove_var("NIU_ROOT");
        let session_base = unique_temp_dir("g2-no-root");
        assert_eq!(resolve_logical_shell_path("/tmp", &session_base), None);
        let _ = fs::remove_dir_all(session_base);
    }

    /// niubash#304: the atomic writer replaces existing content in one
    /// rename (Windows: MoveFileExW REPLACE_EXISTING) and leaves no temp
    /// sibling behind, so a path that already exists is swapped, not
    /// truncated.
    #[test]
    fn write_file_atomic_replaces_existing_content() {
        let temp = unique_temp_dir("atomic-replace");
        let path = temp.join("target.toml");
        fs::write(&path, "the-old-full-content\n").unwrap();
        write_file_atomic(&path, b"the-new-full-content\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "the-new-full-content\n");
        let leftovers: Vec<_> = fs::read_dir(&temp)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "temp siblings leaked: {leftovers:?}");
        let _ = fs::remove_dir_all(temp);
    }

    /// A write into a not-yet-existing directory tree creates it (the rc
    /// writers rely on this for a first-run home).
    #[test]
    fn write_file_atomic_creates_missing_parent_dirs() {
        let temp = unique_temp_dir("atomic-mkdir");
        let path = temp.join(".niubash").join("config.toml");
        write_file_atomic(&path, b"schema = \"x\"\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "schema = \"x\"\n");
        let _ = fs::remove_dir_all(temp);
    }
}
