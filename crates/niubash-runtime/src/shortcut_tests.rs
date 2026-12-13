mod tests {
    use super::super::*;
    use crate::windows_terminal::{NIU_PROFILE_GUID, NIU_PROFILE_NAME};
    use serde_json::json;

    fn staging(alias_dir: &Path, path_dir: &Path) -> (PathBuf, Vec<PathBuf>) {
        let alias = alias_dir
            .join("Microsoft")
            .join("WindowsApps")
            .join("wt.exe");
        std::fs::create_dir_all(alias.parent().unwrap()).unwrap();
        std::fs::write(&alias, b"alias").unwrap();
        let path_dirs = vec![path_dir.to_path_buf()];
        (alias, path_dirs)
    }

    #[test]
    fn arguments_address_the_registered_profile_name() {
        // The WT-form arguments must address the profile the installer
        // registers (windows_terminal::NIU_PROFILE_NAME) — a rename drift
        // between the two modules would break every generated shortcut.
        assert_eq!(WT_SHORTCUT_ARGUMENTS, format!("-p {NIU_PROFILE_NAME}"));
    }

    #[test]
    fn resolve_prefers_windowsapps_alias_over_path_and_registry() {
        let temp = tempfile::tempdir().unwrap();
        let (alias, path_dirs) = staging(temp.path(), &temp.path().join("bin"));
        let registry_alias = temp.path().join("registry").join("wt.exe");
        std::fs::create_dir_all(registry_alias.parent().unwrap()).unwrap();
        std::fs::write(&registry_alias, b"registry").unwrap();

        assert_eq!(
            resolve_wt_exe_from(
                Some(&alias),
                &path_dirs,
                std::slice::from_ref(&registry_alias)
            ),
            Some(alias)
        );
    }

    #[test]
    fn resolve_falls_back_to_path_then_registry() {
        let temp = tempfile::tempdir().unwrap();
        let path_dir = temp.path().join("bin");
        std::fs::create_dir_all(&path_dir).unwrap();
        std::fs::write(path_dir.join("wt.exe"), b"path").unwrap();
        let registry = temp.path().join("registry").join("wt.exe");
        std::fs::create_dir_all(registry.parent().unwrap()).unwrap();
        std::fs::write(&registry, b"registry").unwrap();
        let absent_alias = temp.path().join("none").join("wt.exe");

        // Alias missing: PATH wins over the registry tier.
        assert_eq!(
            resolve_wt_exe_from(
                Some(&absent_alias),
                std::slice::from_ref(&path_dir),
                std::slice::from_ref(&registry)
            ),
            Some(path_dir.join("wt.exe"))
        );
        // PATH missing too: the registry candidate is used.
        let empty = temp.path().join("empty-bin");
        std::fs::create_dir_all(&empty).unwrap();
        assert_eq!(
            resolve_wt_exe_from(
                Some(&absent_alias),
                &[empty],
                std::slice::from_ref(&registry)
            ),
            Some(registry)
        );
    }

    #[test]
    fn resolve_returns_none_when_all_tiers_missing() {
        let temp = tempfile::tempdir().unwrap();
        let empty = temp.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert_eq!(
            resolve_wt_exe_from(
                Some(&temp.path().join("none").join("wt.exe")),
                &[empty],
                &[temp.path().join("none2").join("wt.exe")]
            ),
            None
        );
    }

    #[test]
    fn plan_uses_wt_form_when_wt_resolved() {
        let wt = Path::new("C:/Users/me/AppData/Local/Microsoft/WindowsApps/wt.exe");
        let niu = Path::new("C:/Users/me/AppData/Local/Programs/Niubash/niu.exe");
        let ico = Path::new("C:/Users/me/AppData/Local/Programs/Niubash/assets/niubash-icon.ico");
        let home = Path::new("C:/Users/me");

        let plan = ShortcutPlan::build(Some(wt), niu, Some(ico), home);

        assert_eq!(
            plan.form,
            ShortcutForm::WindowsTerminal {
                wt_exe: wt.to_path_buf()
            }
        );
        assert_eq!(plan.target, wt);
        assert_eq!(plan.arguments, WT_SHORTCUT_ARGUMENTS);
        assert_eq!(plan.working_directory, home);
        assert_eq!(plan.icon, Some(ico.to_path_buf()));
    }

    #[test]
    fn plan_keeps_conhost_form_without_wt() {
        let niu = Path::new("C:/Users/me/AppData/Local/Programs/Niubash/niu.exe");
        let home = Path::new("C:/Users/me");

        let plan = ShortcutPlan::build(None, niu, None, home);

        assert_eq!(plan.form, ShortcutForm::Conhost);
        assert_eq!(plan.target, niu);
        assert_eq!(plan.arguments, "");
        assert_eq!(plan.working_directory, home);
    }

    #[test]
    fn profile_registered_gate_matches_wt_form_eligibility() {
        // The full eligibility rule (wt_form_eligible): wt.exe resolved AND
        // the Niubash profile registered in one of the candidate
        // settings.json files. Stage a profileless machine and a registered
        // one; only the latter may take the WT form.
        let temp = tempfile::tempdir().unwrap();
        let settings = temp.path().join("settings.json");
        std::fs::write(
            &settings,
            serde_json::to_string_pretty(&json!({
                "profiles": {
                    "list": [
                        { "guid": "{61c54bbd-c2c6-5271-96e7-009a87ff44bf}",
                          "name": "Windows PowerShell" }
                    ]
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let wt = Path::new("C:/Users/me/AppData/Local/Microsoft/WindowsApps/wt.exe");

        // Profile absent -> not eligible even though wt.exe resolved.
        assert!(!crate::windows_terminal::niubash_profile_registered_in(
            std::slice::from_ref(&settings)
        ));
        assert!(!wt_form_eligible(Some(wt), false));

        // Profile present in the settings file -> eligible.
        std::fs::write(
            &settings,
            serde_json::to_string_pretty(&json!({
                "profiles": {
                    "list": [ { "guid": NIU_PROFILE_GUID, "name": NIU_PROFILE_NAME } ]
                }
            }))
            .unwrap(),
        )
        .unwrap();
        assert!(crate::windows_terminal::niubash_profile_registered_in(&[
            settings
        ]));
        assert!(wt_form_eligible(Some(wt), true));
        // And a WT-less machine is never eligible, registered or not.
        assert!(!wt_form_eligible(None, true));
    }
}
