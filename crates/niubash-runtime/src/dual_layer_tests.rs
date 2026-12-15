mod tests {
    use super::super::*;
    use crate::install_scope::InstallScope;

    #[test]
    fn user_root_is_fixed_under_local_app_data() {
        // Expected paths are built with `join` like the code under
        // test: a literal with `\` separators only equals the joined
        // path on Windows, so these assertions must not depend on the
        // host platform's separator.
        let local = Path::new(r"C:\Users\a\AppData\Local");
        assert_eq!(user_root_from(local), local.join("Niubash").join("root"));
        let app = Path::new(r"C:\Program Files\Niubash");
        assert_eq!(machine_root(app), app.join("winuxcmd"));
    }

    #[test]
    fn session_blocks_are_user_first_and_swap_wholesale() {
        let user = Path::new(r"C:\U\root");
        let machine = Path::new(r"C:\Program Files\Niubash\winuxcmd");
        let app = Path::new(r"C:\Program Files\Niubash");
        let user_first = session_path_blocks(user, machine, app, ScopePriority::User);
        assert_eq!(
            user_first[0],
            user.join("usr").join("local").join("bin"),
            "user usr/local/bin heads the session PATH"
        );
        assert_eq!(user_first[3], machine.join("usr").join("local").join("bin"));
        assert_eq!(
            user_first[6],
            app.to_path_buf(),
            "install root ends the pair"
        );
        let machine_first = session_path_blocks(user, machine, app, ScopePriority::Machine);
        assert_eq!(machine_first[0], user_first[3]);
        assert_eq!(machine_first[4], user_first[0]);
        assert_eq!(machine_first.len(), user_first.len());
    }

    #[test]
    fn scope_priority_parsing_flags_invalid_values() {
        assert_eq!(ScopePriority::parse(None).unwrap(), ScopePriority::User);
        assert_eq!(
            ScopePriority::parse(Some("MACHINE")).unwrap(),
            ScopePriority::Machine
        );
        assert_eq!(
            ScopePriority::parse(Some("sideways")),
            Err(Some("sideways".to_string()))
        );
    }

    #[test]
    fn etc_resolution_prefers_user_then_falls_back_to_machine() {
        let temp = tempfile::tempdir().unwrap();
        let user = temp.path().join("user");
        let machine = temp.path().join("machine");
        std::fs::create_dir_all(machine.join("etc")).unwrap();
        std::fs::write(machine.join("etc").join("profile"), "machine").unwrap();
        // Machine-only seed: honoured (acceptance A6, first half).
        assert_eq!(
            resolve_etc_file(&user, &machine, "profile"),
            Some(machine.join("etc").join("profile"))
        );
        // User copy appears: it overrides, per file (A6, second half).
        std::fs::create_dir_all(user.join("etc")).unwrap();
        std::fs::write(user.join("etc").join("profile"), "user").unwrap();
        assert_eq!(
            resolve_etc_file(&user, &machine, "profile"),
            Some(user.join("etc").join("profile"))
        );
        assert_eq!(resolve_etc_file(&user, &machine, "missing"), None);
    }

    #[test]
    fn machine_activation_is_blocked_only_for_unelevated_all_users() {
        assert!(machine_activation_blocked(
            InstallScope::AllUsers,
            false,
            false
        ));
        assert!(!machine_activation_blocked(
            InstallScope::AllUsers,
            true,
            false
        ));
        assert!(!machine_activation_blocked(
            InstallScope::AllUsers,
            false,
            true
        ));
        assert!(!machine_activation_blocked(
            InstallScope::CurrentUser,
            false,
            false
        ));
        assert!(!machine_activation_blocked(
            InstallScope::Unregistered,
            false,
            false
        ));
    }

    #[test]
    fn user_path_editing_is_exact_entry_and_idempotent() {
        let bin = r"C:\Users\a\AppData\Local\Niubash\root\bin";
        let start = r"C:\Windows;C:\Users\a\AppData\Local\Niubash\root\bin2";
        let added = path_with_entry_appended(start, bin);
        assert!(path_entry_present(&added, bin));
        assert!(path_entry_present(&added, &format!("{bin}\\")));
        assert_eq!(path_with_entry_appended(&added, bin), added, "idempotent");
        let removed = path_without_entry(&added, bin);
        assert_eq!(removed, start, "the lookalike `bin2` entry survives");
    }

    #[test]
    fn ensure_user_root_creates_the_full_skeleton() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("root");
        ensure_user_root(&root).unwrap();
        for relative in USER_ROOT_SKELETON {
            assert!(root.join(relative).is_dir(), "{relative}");
        }
        ensure_user_root(&root).unwrap();
    }

    #[test]
    fn association_hint_needs_all_users_and_both_scopes_empty() {
        assert!(association_hint_needed(
            InstallScope::AllUsers,
            false,
            false,
            false
        ));
        assert!(!association_hint_needed(
            InstallScope::AllUsers,
            true,
            false,
            false
        ));
        assert!(!association_hint_needed(
            InstallScope::AllUsers,
            false,
            true,
            false
        ));
        assert!(!association_hint_needed(
            InstallScope::CurrentUser,
            false,
            false,
            false
        ));
        // An offer already shown (and declined) is not repeated.
        assert!(!association_hint_needed(
            InstallScope::AllUsers,
            false,
            false,
            true
        ));
    }
}
