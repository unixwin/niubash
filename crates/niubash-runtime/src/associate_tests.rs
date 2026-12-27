mod tests {
    use super::super::*;

    #[test]
    fn register_adds_sh_and_bash_open_with_without_clobbering_default_or_bats() {
        let mut store = InMemoryAssociationStore::new();
        let exe = Path::new(r"C:\Users\alice\AppData\Local\Programs\Niubash\niu.exe");
        let summary = register_in_store(&mut store, exe, false).unwrap();

        assert!(!summary.sh_default_set);
        assert_eq!(store.read_default(".sh"), None);
        assert_eq!(store.read_default(".bash"), None);
        assert_eq!(store.read_default(".bats"), None);
        assert!(store.list_value_names(".bats\\OpenWithProgids").is_empty());

        assert_eq!(
            store.list_value_names(".sh\\OpenWithProgids"),
            vec![NIUBASH_PROG_ID.to_string()]
        );
        assert_eq!(
            store.list_value_names(".bash\\OpenWithProgids"),
            vec![NIUBASH_PROG_ID.to_string()]
        );
        assert_eq!(
            store.read_string(NIUBASH_PROG_ID, INSTALL_ROOT_VALUE),
            Some(r"C:\Users\alice\AppData\Local\Programs\Niubash".to_string())
        );
        assert_eq!(
            store.read_default(&format!("{NIUBASH_PROG_ID}\\shell\\open\\command")),
            Some(r#""C:\Users\alice\AppData\Local\Programs\Niubash\niu.exe" "%1""#.to_string())
        );
    }

    #[test]
    fn set_default_sets_sh_default_only_when_empty_and_never_touches_bash_default() {
        let mut store = InMemoryAssociationStore::new();
        let exe = Path::new(r"C:\Users\alice\AppData\Local\Programs\Niubash\niu.exe");

        let summary = register_in_store(&mut store, exe, true).unwrap();
        assert!(summary.sh_default_set);
        assert_eq!(store.read_default(".sh"), Some(NIUBASH_PROG_ID.to_string()));
        assert_eq!(store.read_default(".bash"), None);

        // When another handler already owns the .sh default, --set-default
        // preserves it instead of overwriting.
        let mut store2 = InMemoryAssociationStore::new();
        store2.write_default(".sh", "VSCode.sh").unwrap();
        let summary2 = register_in_store(&mut store2, exe, true).unwrap();
        assert!(!summary2.sh_default_set);
        assert_eq!(summary2.sh_existing_default, Some("VSCode.sh".to_string()));
        assert_eq!(store2.read_default(".sh"), Some("VSCode.sh".to_string()));
    }

    #[test]
    fn remove_verifies_install_root_ownership_before_cleaning_up() {
        let mut store = InMemoryAssociationStore::new();
        let install_a = Path::new(r"C:\Users\alice\AppData\Local\Programs\Niubash\niu.exe");
        let install_b = Path::new(r"C:\Tools\Niubash\niu.exe");

        register_in_store(&mut store, install_a, true).unwrap();
        // Install B registers later and takes ownership of Niubash.Script.
        register_in_store(&mut store, install_b, false).unwrap();

        // Uninstalling A must NOT delete B's active registration.
        let outcome_a = remove_in_store(&mut store, install_a).unwrap();
        assert_eq!(
            outcome_a,
            AssociationRemoveOutcome::OwnedByOther {
                owner_root: r"C:\Tools\Niubash".to_string()
            }
        );
        assert!(status_in_store(&store, install_b).this_install_registered);

        // Uninstalling B removes its own registration and clears the ProgID.
        let outcome_b = remove_in_store(&mut store, install_b).unwrap();
        assert_eq!(
            outcome_b,
            AssociationRemoveOutcome::Removed {
                install_root: r"C:\Tools\Niubash".to_string()
            }
        );
        assert!(!status_in_store(&store, install_b).this_install_registered);
        assert_eq!(store.read_default(".sh"), None);
        assert!(store.list_value_names(".sh\\OpenWithProgids").is_empty());
    }

    #[test]
    fn status_reports_candidates_user_choice_and_ownership() {
        let mut store = InMemoryAssociationStore::new();
        let exe = Path::new(r"C:\Users\alice\AppData\Local\Programs\Niubash\niu.exe");
        store
            .write_none_value(".sh\\OpenWithProgids", "VSCode.sh")
            .unwrap();
        store.set_user_choice(".sh", "VSCode.sh");
        register_in_store(&mut store, exe, false).unwrap();

        let status = status_in_store(&store, exe);
        assert!(status.this_install_registered);
        let rendered = status.render();
        assert!(rendered.contains("Niubash.Script (this install)"));
        assert!(rendered.contains("VSCode.sh (UserChoice, read-only)"));
        assert!(rendered.contains("this install registered  : yes"));
        // The row label is scope-neutral: the same render() sits under the
        // machine scope header too, where no per-user UserChoice exists.
        assert!(
            rendered.contains(".sh   default            : "),
            "{rendered}"
        );
        assert!(!rendered.contains("user default"), "{rendered}");
    }

    /// The Scoop shape: the shim registers the `current` junction while the
    /// uninstall hook runs from the version directory behind it. Two
    /// spellings of one existing directory are the same install; distinct
    /// directories (or paths that do not exist) are not.
    #[cfg(windows)]
    #[test]
    fn same_install_root_matches_spellings_of_one_directory() {
        let base = tempfile::tempdir().unwrap();
        let version_dir = base.path().join("1.5.3");
        std::fs::create_dir_all(version_dir.join("sub")).unwrap();
        let other_dir = base.path().join("other");
        std::fs::create_dir_all(&other_dir).unwrap();
        let version = version_dir.to_string_lossy().into_owned();
        let detour = version_dir.join("sub").join("..");
        let detour = detour.to_string_lossy().into_owned();

        assert!(same_install_root(&version, &format!("{version}\\")));
        assert!(same_install_root(&version, &version.to_uppercase()));
        assert!(same_install_root(&version, &detour));
        assert!(!same_install_root(&version, &other_dir.to_string_lossy()));
        assert!(!same_install_root(
            &version,
            r"C:\definitely\missing\niubash"
        ));
        assert!(!same_install_root(&version, ""));
        assert!(!same_install_root("", ""));
    }

    #[cfg(windows)]
    #[test]
    fn hkcu_store_roundtrips_under_isolated_test_prefix() {
        // Rooted under HKCU\Software, not Software\Classes: a run that
        // panics before the cleanup below must not leave a bogus class
        // registration in the developer's merged HKCR view.
        let prefix = format!(
            "Software\\NiubashAssocTest_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let mut store = HkcuAssociationStore::with_prefix(&prefix);
        let exe = Path::new(r"C:\Users\alice\AppData\Local\Programs\Niubash\niu.exe");

        register_in_store(&mut store, exe, true).unwrap();
        let status = status_in_store(&store, exe);
        assert!(status.this_install_registered);
        assert_eq!(status.sh_class_default, Some(NIUBASH_PROG_ID.to_string()));

        let removed = remove_in_store(&mut store, exe).unwrap();
        assert!(matches!(removed, AssociationRemoveOutcome::Removed { .. }));
        let _ = store.delete_key_tree(".sh\\OpenWithProgids");
        let _ = store.delete_key_tree(".sh");
        let _ = store.delete_key_tree(".bash\\OpenWithProgids");
        let _ = store.delete_key_tree(".bash");
        let _ = store.delete_key_tree("Applications");
        let _ = store.delete_key_tree("");
    }

    #[test]
    fn register_carries_existing_user_choice_for_set_default_disclosure() {
        let mut store = InMemoryAssociationStore::new();
        let exe = Path::new(r"C:\Users\alice\AppData\Local\Programs\Niubash\niu.exe");
        store.set_user_choice(".sh", "VSCode.sh");

        let summary = register_in_store(&mut store, exe, true).unwrap();
        assert!(summary.sh_default_set);
        assert_eq!(summary.sh_user_choice.as_deref(), Some("VSCode.sh"));
    }

    #[test]
    fn register_failure_in_progid_body_leaves_sh_default_untouched() {
        struct FailOnOpenCommand {
            inner: InMemoryAssociationStore,
        }
        impl AssociationStore for FailOnOpenCommand {
            fn read_default(&self, subkey: &str) -> Option<String> {
                self.inner.read_default(subkey)
            }
            fn write_default(&mut self, subkey: &str, value: &str) -> anyhow::Result<()> {
                if subkey.ends_with("\\shell\\open\\command") {
                    anyhow::bail!("simulated write failure");
                }
                self.inner.write_default(subkey, value)
            }
            fn delete_default(&mut self, subkey: &str) -> anyhow::Result<()> {
                self.inner.delete_default(subkey)
            }
            fn read_string(&self, subkey: &str, name: &str) -> Option<String> {
                self.inner.read_string(subkey, name)
            }
            fn write_string(
                &mut self,
                subkey: &str,
                name: &str,
                value: &str,
            ) -> anyhow::Result<()> {
                self.inner.write_string(subkey, name, value)
            }
            fn write_none_value(&mut self, subkey: &str, name: &str) -> anyhow::Result<()> {
                self.inner.write_none_value(subkey, name)
            }
            fn delete_value(&mut self, subkey: &str, name: &str) -> anyhow::Result<()> {
                self.inner.delete_value(subkey, name)
            }
            fn list_value_names(&self, subkey: &str) -> Vec<String> {
                self.inner.list_value_names(subkey)
            }
            fn delete_key_tree(&mut self, subkey: &str) -> anyhow::Result<()> {
                self.inner.delete_key_tree(subkey)
            }
            fn read_user_choice_prog_id(&self, ext: &str) -> Option<String> {
                self.inner.read_user_choice_prog_id(ext)
            }
        }

        let mut store = FailOnOpenCommand {
            inner: InMemoryAssociationStore::new(),
        };
        let exe = Path::new(r"C:\Users\alice\AppData\Local\Programs\Niubash\niu.exe");
        assert!(register_in_store(&mut store, exe, true).is_err());
        assert_eq!(store.read_default(".sh"), None);
    }

    #[test]
    fn remove_recovers_an_orphaned_applications_entry() {
        // State left by a removal that deleted the ProgID tree and then
        // failed deleting the Applications entry: only the entry
        // remains. A retry must finish the removal instead of reporting
        // NotRegistered and orphaning the entry forever.
        // (Forward-slash exe paths: `Path::parent`/`file_name` must
        // decompose the path on any host running this test, not only on
        // Windows.)
        let mut store = InMemoryAssociationStore::new();
        let exe = Path::new("C:/Users/alice/AppData/Local/Programs/Niubash/niu.exe");
        store
            .write_default(
                r"Applications\niu.exe\shell\open\command",
                r#""C:/Users/alice/AppData/Local/Programs/Niubash/niu.exe" "%1""#,
            )
            .unwrap();
        let outcome = remove_in_store(&mut store, exe).unwrap();
        assert_eq!(
            outcome,
            AssociationRemoveOutcome::Removed {
                install_root: "C:/Users/alice/AppData/Local/Programs/Niubash".to_string()
            }
        );
        assert_eq!(
            store.read_default(r"Applications\niu.exe\shell\open\command"),
            None
        );

        // An Applications entry pointing at a DIFFERENT exe is not this
        // install's leftover: it stays untouched and unregistered.
        let mut store2 = InMemoryAssociationStore::new();
        store2
            .write_default(
                r"Applications\niu.exe\shell\open\command",
                r#""C:/Tools/Other/niu.exe" "%1""#,
            )
            .unwrap();
        let outcome2 = remove_in_store(&mut store2, exe).unwrap();
        assert_eq!(outcome2, AssociationRemoveOutcome::NotRegistered);
        assert!(store2
            .read_default(r"Applications\niu.exe\shell\open\command")
            .is_some());
    }

    /// messages; user scope is never guarded.
    #[test]
    fn machine_scope_guards_match_the_contract() {
        use crate::install_scope::InstallScope;
        let err = validate_scope_use(AssociationScope::Machine, InstallScope::CurrentUser, true)
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "associate --scope machine requires a per-machine installation"
        );
        let err = validate_scope_use(AssociationScope::Machine, InstallScope::Unregistered, true)
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "associate --scope machine requires a per-machine installation"
        );
        let err = validate_scope_use(AssociationScope::Machine, InstallScope::AllUsers, false)
            .unwrap_err();
        assert_eq!(err.to_string(), "this scope requires an elevated shell");
        assert!(
            validate_scope_use(AssociationScope::Machine, InstallScope::AllUsers, true).is_ok()
        );
        assert!(
            validate_scope_use(AssociationScope::User, InstallScope::Unregistered, false).is_ok()
        );
    }

    /// The two scopes are independent stores: a machine registration does
    /// not make the user scope "registered", and removing one scope
    /// leaves the other intact (§8.3 per-scope ownership).
    #[test]
    fn scopes_register_and_remove_independently() {
        let exe = Path::new("C:/Program Files/Niubash/niu.exe");
        let user_store = InMemoryAssociationStore::new();
        let mut machine_store = InMemoryAssociationStore::new();
        register_in_store(&mut machine_store, exe, false).unwrap();
        assert!(status_in_store(&machine_store, exe).this_install_registered);
        assert!(!status_in_store(&user_store, exe).this_install_registered);
        let outcome = remove_in_store(&mut machine_store, exe).unwrap();
        assert!(matches!(outcome, AssociationRemoveOutcome::Removed { .. }));
        assert!(!status_in_store(&machine_store, exe).this_install_registered);
    }
}
