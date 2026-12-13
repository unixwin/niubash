mod tests {
    use super::super::*;
    use std::path::PathBuf;

    fn registrations(all_users: Option<&str>, current_user: Option<&str>) -> InnoRegistrations {
        InnoRegistrations {
            all_users: all_users.map(PathBuf::from),
            current_user: current_user.map(PathBuf::from),
        }
    }

    /// The registration names the scope; a tree neither registration names
    /// is unregistered, wherever it lives.
    #[test]
    fn classify_follows_the_registration_that_names_the_tree() {
        let both = registrations(
            Some(r"C:\Program Files\Niubash"),
            Some(r"C:\Users\me\AppData\Local\Programs\Niubash"),
        );
        assert_eq!(
            classify(Path::new(r"C:\Program Files\Niubash"), &both),
            InstallScope::AllUsers
        );
        assert_eq!(
            classify(
                Path::new(r"C:\Users\me\AppData\Local\Programs\Niubash"),
                &both
            ),
            InstallScope::CurrentUser
        );
        // A portable copy under the machine program folder is not an
        // all-users install: no registration names it.
        assert_eq!(
            classify(Path::new(r"C:\Program Files\niubash-portable"), &both),
            InstallScope::Unregistered
        );
        assert_eq!(
            classify(
                Path::new(r"C:\Program Files\Niubash"),
                &InnoRegistrations::default()
            ),
            InstallScope::Unregistered
        );
        // A custom /DIR is whatever its registration says.
        let custom = registrations(Some(r"D:\Tools\Niubash"), None);
        assert_eq!(
            classify(Path::new(r"D:\Tools\Niubash"), &custom),
            InstallScope::AllUsers
        );
    }

    /// Both registrations naming one directory resolve to the stricter,
    /// all-users scope: that tree is administrator-owned.
    #[test]
    fn classify_prefers_all_users_when_both_registrations_name_the_tree() {
        let both = registrations(Some(r"D:\Shared\Niubash"), Some(r"D:\Shared\Niubash"));
        assert_eq!(
            classify(Path::new(r"D:\Shared\Niubash"), &both),
            InstallScope::AllUsers
        );
    }

    /// Spelling differences the registry and a launch path can carry never
    /// change the verdict: case, separator style, trailing separators, and
    /// the verbatim prefix `canonicalize` adds.
    #[test]
    fn install_dirs_compare_with_windows_path_semantics() {
        let registered = Path::new(r"C:\Program Files\Niubash");
        for spelling in [
            r"C:\Program Files\Niubash",
            r"c:\program files\niubash",
            r"C:\Program Files\Niubash\",
            "C:/Program Files/Niubash",
            r"\\?\C:\Program Files\Niubash",
        ] {
            assert!(
                same_install_dir(registered, Path::new(spelling)),
                "{spelling}"
            );
        }
        assert!(same_install_dir(
            Path::new(r"\\?\UNC\server\share\Niubash"),
            Path::new(r"\\server\share\Niubash")
        ));
        assert!(!same_install_dir(
            registered,
            Path::new(r"C:\Program Files\Niubash2")
        ));
        assert!(!same_install_dir(
            registered,
            Path::new(r"C:\Program Files\Niubash\winuxcmd")
        ));
    }

    #[test]
    fn path_is_within_matches_whole_components_only() {
        let dir = Path::new(r"C:\ProgramData\scoop");
        assert!(path_is_within(
            Path::new(r"C:\ProgramData\scoop\apps\niubash\current"),
            dir
        ));
        assert!(path_is_within(Path::new(r"c:/programdata/scoop/"), dir));
        assert!(!path_is_within(
            Path::new(r"C:\ProgramData\scoop-old\apps\niubash\current"),
            dir
        ));
        assert!(!path_is_within(
            Path::new(r"C:\Users\me\scoop\apps\niubash\current"),
            dir
        ));
        assert!(!path_is_within(dir, Path::new("")));
    }

    /// The installer switch pins the mode explicitly in every scope, and
    /// only the all-users scope needs administrator rights.
    #[test]
    fn scopes_map_to_explicit_installer_modes() {
        assert_eq!(InstallScope::AllUsers.installer_switch(), "/ALLUSERS");
        assert_eq!(InstallScope::CurrentUser.installer_switch(), "/CURRENTUSER");
        assert_eq!(
            InstallScope::Unregistered.installer_switch(),
            "/CURRENTUSER"
        );
        assert!(InstallScope::AllUsers.requires_elevation());
        assert!(!InstallScope::CurrentUser.requires_elevation());
        assert!(!InstallScope::Unregistered.requires_elevation());
    }

    #[test]
    fn uninstall_subkey_names_the_inno_registration() {
        assert_eq!(
            inno_uninstall_subkey(),
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{7D8B7341-8F4D-4C56-91F0-4AD220D41DB1}_is1"
        );
    }

    /// The live probes must answer without panicking on any host; their
    /// values depend on the machine, so only the contract is pinned. On a
    /// machine with a registered install, that install's own directory must
    /// classify as its registration says — the real registry read end to end.
    #[test]
    fn live_probes_are_total() {
        let _ = process_is_elevated();
        let live = InnoRegistrations::read();
        if cfg!(not(windows)) {
            assert_eq!(live, InnoRegistrations::default());
        }
        if let Some(dir) = &live.all_users {
            assert_eq!(InstallScope::of(dir), InstallScope::AllUsers, "{dir:?}");
        }
        if let Some(dir) = &live.current_user {
            let shared = live
                .all_users
                .as_deref()
                .is_some_and(|machine| same_install_dir(machine, dir));
            let expected = if shared {
                InstallScope::AllUsers
            } else {
                InstallScope::CurrentUser
            };
            assert_eq!(InstallScope::of(dir), expected, "{dir:?}");
        }
        // A directory no registration can name stays unregistered.
        let scratch = std::env::temp_dir().join(format!(
            "niubash-install-scope-probe-{}",
            std::process::id()
        ));
        assert_eq!(InstallScope::of(&scratch), InstallScope::Unregistered);
    }

    #[cfg(not(windows))]
    #[test]
    fn detached_launch_is_unsupported_off_windows() {
        let error =
            launch_detached(Path::new("setup.exe"), "", LaunchElevation::Inherit).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::Unsupported);
    }
}
