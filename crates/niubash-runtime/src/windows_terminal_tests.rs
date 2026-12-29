mod tests {
    use super::super::*;

    #[test]
    fn resolves_only_the_selected_fragment_directory() {
        let root = tempfile::tempdir().unwrap();
        let available = || Some(root.path().to_owned());
        let unused = || panic!("queried the other scope");
        let expected = root
            .path()
            .join("Microsoft/Windows Terminal/Fragments/Niubash/niubash.json");
        assert_eq!(
            resolve_fragment_path(FragmentScope::Machine, unused, available).unwrap(),
            expected
        );
        assert_eq!(
            resolve_fragment_path(FragmentScope::User, available, unused).unwrap(),
            expected
        );
        assert!(resolve_fragment_path(FragmentScope::User, || None, unused).is_err());
        for invalid in [None, Some(PathBuf::new()), Some(PathBuf::from("relative"))] {
            assert!(resolve_fragment_path(FragmentScope::Machine, unused, || invalid).is_err());
        }
    }

    #[test]
    fn creates_settings_with_niubash_profile() {
        let temp = tempfile::tempdir().unwrap();
        let settings = temp.path().join("settings.json");

        let summary = install_niubash_profile_in_settings(
            Path::new("C:/Users/me/AppData/Local/Programs/Niubash/niu.exe"),
            Some(Path::new(
                "C:/Users/me/AppData/Local/Programs/Niubash/assets/niubash-icon-256.png",
            )),
            false,
            None,
            [settings.clone()],
        )
        .unwrap();

        assert_eq!(summary.updated, vec![settings.clone()]);
        let root: Value = serde_json::from_str(&fs::read_to_string(settings).unwrap()).unwrap();
        let profile = &root["profiles"]["list"][0];
        assert_eq!(profile["name"], "Niubash");
        assert_eq!(profile["guid"], NIU_PROFILE_GUID);
        assert_eq!(profile["startingDirectory"], "%USERPROFILE%");
        assert!(root.get("defaultProfile").is_none());
    }

    #[test]
    fn updates_existing_profile_and_can_set_default() {
        let temp = tempfile::tempdir().unwrap();
        let settings = temp.path().join("settings.json");
        fs::write(
            &settings,
            serde_json::to_string_pretty(&json!({
                "profiles": {
                    "list": [
                        {
                            "guid": NIU_PROFILE_GUID,
                            "name": "Old Niubash",
                            "colorScheme": "Campbell"
                        }
                    ]
                }
            }))
            .unwrap(),
        )
        .unwrap();

        install_niubash_profile_in_settings(
            Path::new("D:/Apps/Niubash/niu.exe"),
            None,
            true,
            None,
            [settings.clone()],
        )
        .unwrap();

        let root: Value = serde_json::from_str(&fs::read_to_string(settings).unwrap()).unwrap();
        let list = root["profiles"]["list"].as_array().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["name"], "Niubash");
        assert_eq!(list[0]["colorScheme"], "Campbell");
        assert_eq!(root["defaultProfile"], NIU_PROFILE_GUID);
    }

    #[test]
    fn repairs_invalid_default_profile_when_upserting() {
        let temp = tempfile::tempdir().unwrap();
        let settings = temp.path().join("settings.json");
        fs::write(
            &settings,
            serde_json::to_string_pretty(&json!({
                "defaultProfile": "{missing-profile}",
                "profiles": {
                    "list": [
                        {
                            "guid": "{61c54bbd-c2c6-5271-96e7-009a87ff44bf}",
                            "name": "Windows PowerShell"
                        }
                    ]
                }
            }))
            .unwrap(),
        )
        .unwrap();

        install_niubash_profile_in_settings(
            Path::new("D:/Apps/Niubash/niu.exe"),
            None,
            false,
            None,
            [settings.clone()],
        )
        .unwrap();

        let root: Value = serde_json::from_str(&fs::read_to_string(settings).unwrap()).unwrap();
        assert_eq!(root["defaultProfile"], NIU_PROFILE_GUID);
    }

    #[test]
    fn profile_registration_detected_in_any_candidate() {
        let temp = tempfile::tempdir().unwrap();
        let stable = temp.path().join("stable").join("settings.json");
        let preview = temp.path().join("preview").join("settings.json");
        fs::create_dir_all(stable.parent().unwrap()).unwrap();
        fs::create_dir_all(preview.parent().unwrap()).unwrap();
        fs::write(&stable, json!({ "profiles": { "list": [] } }).to_string()).unwrap();
        fs::write(
            &preview,
            serde_json::to_string_pretty(&json!({
                "profiles": {
                    "list": [ { "guid": NIU_PROFILE_GUID, "name": PROFILE_NAME } ]
                }
            }))
            .unwrap(),
        )
        .unwrap();

        // Multi-channel machine (stable + Preview both installed): the
        // profile registered under Preview alone counts as registered.
        assert!(niubash_profile_registered_in(&[
            stable.clone(),
            preview.clone()
        ]));

        // And the same check over stable alone stays false — the probe is
        // per settings file, not per machine-wide assumption.
        assert!(!niubash_profile_registered_in(&[stable]));
    }

    #[test]
    fn fragment_paths_split_by_scope() {
        let local = Path::new(r"C:\Users\a\AppData\Local");
        let data = Path::new(r"C:\ProgramData");
        assert_eq!(
            fragment_path(FragmentScope::User, local, data),
            local
                .join("Microsoft")
                .join("Windows Terminal")
                .join("Fragments")
                .join("Niubash")
                .join("niubash.json")
        );
        assert_eq!(
            fragment_path(FragmentScope::Machine, local, data),
            data.join("Microsoft")
                .join("Windows Terminal")
                .join("Fragments")
                .join("Niubash")
                .join("niubash.json")
        );
    }

    #[test]
    fn bash_exe_commandline_targets_winuxcmd_bin_bash_exe() {
        let exe = Path::new(if cfg!(windows) {
            "C:/Users/me/AppData/Local/Programs/Niubash/niu.exe"
        } else {
            "/C:/Users/me/AppData/Local/Programs/Niubash/niu.exe"
        });
        let commandline = bash_exe_commandline(exe);

        assert!(exe.is_absolute());
        assert!(commandline.is_absolute());
        assert_eq!(
            commandline,
            exe.parent()
                .unwrap()
                .join("winuxcmd")
                .join("bin")
                .join("bash.exe")
        );

        // Already invoked via winuxcmd/bin/bash.exe stays idempotent.
        assert_eq!(bash_exe_commandline(&commandline), commandline);
    }

    #[test]
    fn resolve_launch_commandline_prefers_packaged_bash_exe_and_falls_back_in_dev_layout() {
        let packaged = tempfile::tempdir().unwrap();
        let pkg_niu = packaged.path().join("niu.exe");
        let pkg_bash = packaged
            .path()
            .join("winuxcmd")
            .join("bin")
            .join("bash.exe");
        fs::create_dir_all(pkg_bash.parent().unwrap()).unwrap();
        fs::write(&pkg_niu, b"").unwrap();
        fs::write(&pkg_bash, b"").unwrap();

        let resolved = resolve_launch_commandline(&pkg_niu);
        assert_eq!(resolved, pkg_bash);
        assert!(resolved.is_file());

        // Local dev build without a bundled `winuxcmd/bin/bash.exe` tree falls
        // back to the existing `niu.exe` instead of pointing WT at a missing file.
        let dev = tempfile::tempdir().unwrap();
        let dev_niu = dev.path().join("niu.exe");
        fs::write(&dev_niu, b"").unwrap();
        assert_eq!(resolve_launch_commandline(&dev_niu), dev_niu);
    }

    #[test]
    fn fragment_json_uses_forward_slashes_quoted_commandline_and_ico() {
        let exe = Path::new("C:/Program Files/Niubash/niu.exe");
        let doc = fragment_json(
            &bash_exe_commandline(exe),
            Some(Path::new(
                r"C:\Program Files\Niubash\assets\niubash-icon.ico",
            )),
        );
        let profile = &doc["profiles"][0];
        assert_eq!(profile["guid"], NIU_PROFILE_GUID);
        assert_eq!(profile["name"], "Niubash");
        assert_eq!(
            profile["commandline"],
            "\"C:/Program Files/Niubash/winuxcmd/bin/bash.exe\""
        );
        assert_eq!(
            profile["icon"],
            "C:/Program Files/Niubash/assets/niubash-icon.ico"
        );
        assert_eq!(profile["startingDirectory"], "%USERPROFILE%");
    }

    #[test]
    fn fragment_write_is_bom_free_and_round_trips() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp
            .path()
            .join("Fragments")
            .join("Niubash")
            .join("niubash.json");
        install_niubash_fragment_at(Path::new(r"C:\Program Files\Niubash\niu.exe"), None, &file)
            .unwrap();
        let bytes = fs::read(&file).unwrap();
        assert_ne!(&bytes[..3], b"\xef\xbb\xbf", "no UTF-8 BOM");
        let parsed: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed["profiles"][0]["name"], "Niubash");
    }

    #[test]
    fn legacy_cleanup_removes_only_the_uncustomised_generated_profile() {
        let temp = tempfile::tempdir().unwrap();
        let settings = temp.path().join("settings.json");
        let exe = Path::new("C:/Program Files/Niubash/niu.exe");
        // Stage a settings file whose inline profile is exactly the old
        // generated entry, plus a second settings file with a customised
        // one (extra field).
        install_niubash_profile_in_settings(exe, None, false, None, [settings.clone()]).unwrap();
        let custom = temp.path().join("custom.json");
        let mut root = json!({
            "profiles": { "list": [ {
                "guid": NIU_PROFILE_GUID, "name": "Niubash",
                "commandline": "C:/Program Files/Niubash/niu.exe",
                "startingDirectory": "%USERPROFILE%", "hidden": false,
                "colorScheme": "Tango Dark"
            } ] }
        });
        fs::write(&custom, serde_json::to_string_pretty(&root).unwrap()).unwrap();
        root["profiles"]["list"][0]
            .as_object_mut()
            .unwrap()
            .remove("colorScheme");
        let changed =
            remove_legacy_inline_profiles(exe, None, vec![settings.clone(), custom.clone()])
                .unwrap();
        assert_eq!(changed, vec![settings.clone()]);
        let kept: Value = serde_json::from_str(&fs::read_to_string(custom).unwrap()).unwrap();
        assert_eq!(kept["profiles"]["list"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn profile_registration_false_for_missing_or_profileless_settings() {
        let temp = tempfile::tempdir().unwrap();
        let missing = temp.path().join("missing").join("settings.json");
        let profileless = temp.path().join("profileless").join("settings.json");
        fs::create_dir_all(profileless.parent().unwrap()).unwrap();
        fs::write(
            &profileless,
            json!({ "profiles": { "list": [] } }).to_string(),
        )
        .unwrap();

        assert!(!niubash_profile_registered_in(&[missing]));
        assert!(!niubash_profile_registered_in(&[profileless]));
    }
}
