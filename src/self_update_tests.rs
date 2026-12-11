use super::*;

/// niubash#495: a Store-managed install must no-op before any release
/// resolution, download, or option parsing — every flag form included,
/// even an unknown one.
#[test]
fn store_managed_install_noops_before_any_network() {
    for manager in [
        ExternalManager::Store,
        ExternalManager::Scoop { global: false },
        ExternalManager::Scoop { global: true },
    ] {
        for args in [
            vec![],
            vec!["--check".to_string()],
            vec!["--dry-run".to_string()],
            vec!["--force".to_string()],
            vec!["--bogus-option".to_string()],
        ] {
            run_with_manager(&args, Some(manager)).unwrap();
        }
    }
}

/// The no-op message is the contract users see: it names the manager's
/// update channel and the self-update verb that does not apply.
#[test]
fn store_managed_notice_points_at_the_store() {
    let notice = managed_notice(ExternalManager::Store);
    assert!(notice.contains("Store"), "{notice}");
    assert!(notice.contains("self-update"), "{notice}");
}

#[test]
fn scoop_managed_notice_points_at_scoop_update() {
    let notice = managed_notice(ExternalManager::Scoop { global: false });
    assert!(notice.contains("scoop update niubash`"), "{notice}");
    assert!(!notice.contains("--global"), "{notice}");
    assert!(notice.contains("self-update"), "{notice}");
}

/// niubash#1144: a `scoop install --global` app updates only through
/// `--global` from an elevated shell, so its notice names exactly that.
#[test]
fn global_scoop_notice_points_at_the_elevated_global_update() {
    let notice = managed_notice(ExternalManager::Scoop { global: true });
    assert!(notice.contains("scoop update niubash --global"), "{notice}");
    assert!(notice.contains("elevated shell"), "{notice}");
    assert!(notice.contains("self-update"), "{notice}");
}

/// A Scoop app under one of Scoop's machine-wide roots is global; a
/// per-user Scoop root, or a sibling directory sharing the prefix, is not.
#[test]
fn scoop_global_roots_are_recognized_by_location() {
    let globals = vec![
        PathBuf::from(r"C:\ProgramData\scoop"),
        PathBuf::from(r"D:\scoop-global"),
    ];
    assert!(is_scoop_global_root(
        Path::new(r"C:\ProgramData\scoop\apps\niubash\current"),
        &globals
    ));
    assert!(is_scoop_global_root(
        Path::new(r"d:\SCOOP-GLOBAL\apps\niubash\1.5.3"),
        &globals
    ));
    assert!(!is_scoop_global_root(
        Path::new(r"C:\Users\me\scoop\apps\niubash\current"),
        &globals
    ));
    assert!(!is_scoop_global_root(
        Path::new(r"C:\ProgramData\scoop-old\apps\niubash\current"),
        &globals
    ));
    assert!(!is_scoop_global_root(
        Path::new(r"C:\ProgramData\scoop\apps\niubash\current"),
        &[]
    ));
}

/// niubash#1144: every installer run names its install mode explicitly
/// (the scope that owns the tree), on top of the silent forced-close
/// contract, and stays on the launching tree through `/DIR`.
#[test]
fn installer_parameters_pin_the_scope_and_the_tree() {
    let machine = installer_parameters(
        Some(Path::new(r"C:\Program Files\Niubash")),
        InstallScope::AllUsers,
    );
    assert!(machine.contains(" /ALLUSERS "), "{machine}");
    assert!(!machine.contains("/CURRENTUSER"), "{machine}");
    assert!(
        machine.ends_with(r#"/DIR="C:\Program Files\Niubash""#),
        "{machine}"
    );

    let user = installer_parameters(
        Some(Path::new(r"C:\Users\me\AppData\Local\Programs\Niubash")),
        InstallScope::CurrentUser,
    );
    assert!(user.contains(" /CURRENTUSER "), "{user}");
    assert!(!user.contains("/ALLUSERS"), "{user}");

    // An unregistered tree keeps the per-user mode it always got, and a
    // run with no detectable tree carries no /DIR at all.
    let portable = installer_parameters(None, InstallScope::Unregistered);
    assert!(portable.ends_with(" /CURRENTUSER"), "{portable}");
    assert!(!portable.contains("/DIR="), "{portable}");

    for parameters in [&machine, &user, &portable] {
        for arg in INSTALLER_ARGS {
            assert!(parameters.contains(arg), "{arg} missing: {parameters}");
        }
    }
}

/// Only an all-users tree asks for administrator rights, and never from
/// a shell that already holds them.
#[test]
fn launch_elevation_requests_administrator_only_for_all_users_trees() {
    assert_eq!(
        launch_elevation(InstallScope::AllUsers, false),
        LaunchElevation::RequestAdministrator
    );
    assert_eq!(
        launch_elevation(InstallScope::AllUsers, true),
        LaunchElevation::Inherit
    );
    for scope in [InstallScope::CurrentUser, InstallScope::Unregistered] {
        for elevated in [false, true] {
            assert_eq!(
                launch_elevation(scope, elevated),
                LaunchElevation::Inherit,
                "{scope:?} elevated={elevated}"
            );
        }
    }
}

/// A declined elevation prompt is a clean, explained failure: it names
/// the untouched tree and both ways forward; any other launch failure
/// keeps the installer path and the OS error.
#[test]
fn declined_elevation_reports_the_untouched_tree_and_the_way_forward() {
    let installer = Path::new(r"C:\Temp\niubash-win-x64-setup.exe");
    let tree = Path::new(r"C:\Program Files\Niubash");
    let cancelled =
        std::io::Error::from_raw_os_error(niubash_runtime::install_scope::ERROR_CANCELLED);

    let declined =
        launch_error(installer, Some(tree), InstallScope::AllUsers, &cancelled).to_string();
    assert!(
        declined.contains("administrator approval was not granted"),
        "{declined}"
    );
    assert!(declined.contains(r"C:\Program Files\Niubash"), "{declined}");
    assert!(declined.contains("was not updated"), "{declined}");
    assert!(declined.contains("niu --self-update"), "{declined}");
    assert!(declined.contains("elevated shell"), "{declined}");

    let cancelled_user =
        launch_error(installer, None, InstallScope::CurrentUser, &cancelled).to_string();
    assert!(
        cancelled_user.contains("this installation was not updated"),
        "{cancelled_user}"
    );
    assert!(
        !cancelled_user.contains("administrator"),
        "{cancelled_user}"
    );

    let other = std::io::Error::from_raw_os_error(2);
    let failed = launch_error(installer, Some(tree), InstallScope::AllUsers, &other).to_string();
    assert!(failed.starts_with("start installer"), "{failed}");
    assert!(failed.contains("niubash-win-x64-setup.exe"), "{failed}");
}

#[test]
fn update_target_line_names_the_registered_scope() {
    let tree = Path::new(r"C:\Program Files\Niubash");
    assert_eq!(
        update_target_line(tree, InstallScope::AllUsers),
        r"Update target: C:\Program Files\Niubash (installed for all users)"
    );
    assert_eq!(
        update_target_line(tree, InstallScope::CurrentUser),
        r"Update target: C:\Program Files\Niubash (installed for current user)"
    );
    assert_eq!(
        update_target_line(tree, InstallScope::Unregistered),
        r"Update target: C:\Program Files\Niubash"
    );
}

/// The daily reminder warns an all-users install that the update asks
/// for administrator approval; every other scope reads as before.
#[test]
fn update_hint_flags_the_all_users_approval() {
    let shared = update_hint("v9.9.9", InstallScope::AllUsers);
    assert!(shared.contains("update available: v9.9.9"), "{shared}");
    assert!(shared.contains("administrator approval"), "{shared}");
    for scope in [InstallScope::CurrentUser, InstallScope::Unregistered] {
        let hint = update_hint("v9.9.9", scope);
        assert_eq!(
            hint,
            "niubash: update available: v9.9.9 (run 'self-update' in the REPL, or \
             'niu --self-update' outside it)"
        );
    }
}

/// niubash#997: Scoop's install receipt (either spelling) next to
/// `niu.exe` marks the install as Scoop-owned; the shipped zip layout
/// alone (niu.exe + winuxcmd/) does not.
#[test]
fn scoop_receipt_marks_the_install_root() {
    let root = std::env::temp_dir().join(format!(
        "niubash-self-update-scoop-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("winuxcmd")).unwrap();
    std::fs::write(root.join("niu.exe"), b"MZ").unwrap();
    assert!(!is_scoop_install_root(&root));
    for receipt in ["scoop-install.json", "install.json"] {
        std::fs::write(root.join(receipt), b"{\"architecture\": \"64bit\"}").unwrap();
        assert!(is_scoop_install_root(&root), "{receipt}");
        std::fs::remove_file(root.join(receipt)).unwrap();
    }
    assert!(!is_scoop_install_root(&root));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn builds_versioned_installer_asset() {
    let asset = versioned_installer_asset("unixwin/niubash", "v0.8.2", "x64");

    assert_eq!(asset.name, "niubash-v0.8.2-win-x64-setup.exe");
    assert_eq!(
        asset.browser_download_url,
        "https://github.com/unixwin/niubash/releases/download/v0.8.2/niubash-v0.8.2-win-x64-setup.exe"
    );
}

#[test]
fn builds_stable_installer_asset_before_versioned_fallback() {
    let assets = installer_assets("unixwin/niubash", "v0.8.2", "x64");

    assert_eq!(assets[0].name, "niubash-win-x64-setup.exe");
    assert_eq!(
        assets[0].browser_download_url,
        "https://github.com/unixwin/niubash/releases/latest/download/niubash-win-x64-setup.exe"
    );
    assert_eq!(assets[1].name, "niubash-v0.8.2-win-x64-setup.exe");
}

#[test]
fn builds_generic_github_release_asset_url() {
    assert_eq!(
        github_release_asset_url("unixwin/oh-my-niu", "v1.0.0", "oh-my-niu-1.0.0.zip"),
        "https://github.com/unixwin/oh-my-niu/releases/download/v1.0.0/oh-my-niu-1.0.0.zip"
    );
}

#[test]
fn sanitizes_download_file_names() {
    assert_eq!(safe_asset_name("../bad setup.exe"), ".._bad_setup.exe");
}

#[test]
fn digest_sidecar_shares_the_installer_asset_name_and_url() {
    let stable = installer_assets("unixwin/niubash", "v0.8.2", "x64");
    let stable_digest = digest_asset_for(&stable[0]);
    assert_eq!(stable_digest.name, "niubash-win-x64-setup.exe.sha256");
    assert_eq!(
        stable_digest.browser_download_url,
        "https://github.com/unixwin/niubash/releases/latest/download/niubash-win-x64-setup.exe.sha256"
    );

    let versioned_digest = digest_asset_for(&stable[1]);
    assert_eq!(
        versioned_digest.name,
        "niubash-v0.8.2-win-x64-setup.exe.sha256"
    );
    assert_eq!(
        versioned_digest.browser_download_url,
        "https://github.com/unixwin/niubash/releases/download/v0.8.2/niubash-v0.8.2-win-x64-setup.exe.sha256"
    );
}

#[test]
fn parses_bare_hex_digest_sidecar() {
    let hex = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    assert_eq!(parse_sha256_digest(hex).unwrap(), hex);
    assert_eq!(parse_sha256_digest(&format!("{hex}\n")).unwrap(), hex);
}

#[test]
fn parses_coreutils_and_get_file_hash_sidecar_shapes() {
    let hex = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    // coreutils sha256sum text mode
    assert_eq!(
        parse_sha256_digest(&format!("{hex}  niubash-win-x64-setup.exe")).unwrap(),
        hex
    );
    // coreutils binary mode marker
    assert_eq!(
        parse_sha256_digest(&format!("{hex}*niubash-win-x64-setup.exe")).unwrap(),
        hex
    );
    // PowerShell Get-FileHash, uppercase with CRLF
    assert_eq!(
        parse_sha256_digest(&format!(
            "SHA256 (niubash-win-x64-setup.exe) = {} \r\n",
            hex.to_ascii_uppercase()
        ))
        .unwrap(),
        hex
    );
}

#[test]
fn rejects_digest_sidecar_without_hex() {
    assert!(parse_sha256_digest("404: Not Found").is_err());
    assert!(parse_sha256_digest("").is_err());
    // Not-a-digest length or non-hex content must not parse.
    assert!(parse_sha256_digest("deadbeef").is_err());
}

#[test]
fn digest_comparison_is_exact_and_length_safe() {
    let hex = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    assert!(digests_match(hex, hex));
    // Case folding happens in parse_sha256_digest, not in the comparison:
    // the compare is raw byte equality.
    assert!(!digests_match(hex, &hex.to_ascii_uppercase()));
    let mut tampered = hex.to_string();
    tampered.replace_range(0..1, "0");
    assert!(!digests_match(hex, &tampered));
    assert!(!digests_match(hex, "shorter"));
}

#[test]
fn hashes_known_sha256_vector() {
    let path = temp_installer_path("sha-vector");
    std::fs::write(&path, b"abc").unwrap();

    let hex = sha256_hex_file(&path).unwrap();

    assert_eq!(
        hex,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let _ = std::fs::remove_file(path);
}

#[test]
fn accepts_installer_matching_published_digest() {
    let path = temp_installer_path("digest-ok");
    std::fs::write(&path, b"MZinstaller-payload").unwrap();
    let expected = sha256_hex_file(&path).unwrap();

    verify_installer_digest(&path, &expected).unwrap();

    let _ = std::fs::remove_file(path);
}

#[test]
fn aborts_installer_on_digest_mismatch() {
    let path = temp_installer_path("digest-bad");
    std::fs::write(&path, b"MZtampered-payload").unwrap();
    let expected = "0000000000000000000000000000000000000000000000000000000000000000";

    let err = verify_installer_digest(&path, expected)
        .unwrap_err()
        .to_string();

    assert!(err.contains("SHA-256 mismatch"), "{err}");
    assert!(err.contains("will NOT be run"), "{err}");
    let _ = std::fs::remove_file(path);
}

#[test]
fn aborts_installer_on_unreadable_digest_file() {
    let path = temp_installer_path("digest-missing-input");
    std::fs::write(&path, b"MZinstaller-payload").unwrap();
    let expected = sha256_hex_file(&path).unwrap();
    let missing = temp_installer_path("digest-missing-sidecar");

    let err = verify_installer_digest(&missing, &expected)
        .unwrap_err()
        .to_string();

    assert!(err.contains("read"), "{err}");
    let _ = std::fs::remove_file(path);
}

#[cfg(windows)]
#[test]
fn installer_args_keep_silent_forced_close_contract() {
    assert!(INSTALLER_ARGS.contains(&"/VERYSILENT"));
    assert!(INSTALLER_ARGS.contains(&"/CLOSEAPPLICATIONS"));
    assert!(INSTALLER_ARGS.contains(&"/FORCECLOSEAPPLICATIONS"));
}

#[test]
fn accepts_windows_executable_installer_payload() {
    let path = temp_installer_path("valid");
    std::fs::write(&path, b"MZfake").unwrap();

    validate_installer_payload(&path).unwrap();

    let _ = std::fs::remove_file(path);
}

#[test]
fn rejects_non_executable_installer_payload() {
    let path = temp_installer_path("invalid");
    std::fs::write(&path, b"<!doctype html>").unwrap();

    let err = validate_installer_payload(&path).unwrap_err().to_string();

    assert!(err.contains("not a Windows executable"), "{err}");
    let _ = std::fs::remove_file(path);
}

#[cfg(windows)]
#[test]
fn request_headers_include_generic_download_defaults() {
    let headers = request_headers_for_token(None);

    assert!(headers.contains("User-Agent: niubash/"));
    assert!(headers.contains("Accept: application/octet-stream"));
    assert!(!headers.contains("Authorization:"));
}

#[cfg(windows)]
#[test]
fn request_headers_can_include_clean_github_token() {
    let headers = request_headers_for_token(Some("  ghp_test  "));

    assert!(headers.contains("Authorization: Bearer ghp_test\r\n"));
}

#[cfg(windows)]
#[test]
fn request_headers_skip_header_injection_tokens() {
    let headers = request_headers_for_token(Some("good\r\nX-Bad: yes"));

    assert!(!headers.contains("Authorization:"));
}

#[cfg(windows)]
#[test]
fn response_error_detail_trims_and_limits_output() {
    let detail = response_error_detail(b"\n first line \nsecond line\nthird line\nfourth line");

    assert_eq!(detail, "first line second line third line");
}

#[test]
fn extracts_latest_release_tag_from_redirect_url() {
    assert_eq!(
        latest_tag_from_url("https://github.com/unixwin/niubash/releases/tag/v0.8.2"),
        Some("v0.8.2".to_string())
    );
    assert_eq!(
        latest_tag_from_url(
            "https://github.com/unixwin/niubash/releases/tag/v0.8.2?expanded=true"
        ),
        Some("v0.8.2".to_string())
    );
    assert_eq!(
        latest_tag_from_url("https://github.com/unixwin/niubash/releases/latest"),
        None
    );
}

#[cfg(windows)]
#[test]
fn finds_install_root_from_winuxcmd_shim_path() {
    let root = std::env::temp_dir().join(format!(
        "niubash-self-update-root-test-{}",
        std::process::id()
    ));
    let shim = root.join("winuxcmd").join("bin").join("sh.exe");
    std::fs::create_dir_all(shim.parent().unwrap()).unwrap();
    std::fs::create_dir_all(root.join("winuxcmd")).unwrap();
    std::fs::write(root.join("niu.exe"), b"MZ").unwrap();
    std::fs::write(&shim, b"MZ").unwrap();

    assert_eq!(install_root_for_executable(&shim), Some(root.clone()));
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(windows)]
#[test]
fn parses_https_url_for_winhttp() {
    let parsed =
        ParsedUrl::parse("https://api.github.com/repos/unixwin/niubash/releases/latest?x=1")
            .unwrap();

    assert!(parsed.secure);
    assert_eq!(parsed.host, "api.github.com");
    assert_eq!(parsed.port, 443);
    assert_eq!(parsed.path, "/repos/unixwin/niubash/releases/latest?x=1");
}

#[cfg(windows)]
#[test]
fn strips_url_fragment_before_winhttp_request() {
    let parsed = ParsedUrl::parse("https://example.com/downloads/app.exe?x=1#asset").unwrap();

    assert_eq!(parsed.host, "example.com");
    assert_eq!(parsed.path, "/downloads/app.exe?x=1");
}

#[cfg(windows)]
#[test]
fn rejects_invalid_url_port() {
    assert!(ParsedUrl::parse("https://example.com:not-a-port/file").is_err());
}

#[test]
fn compares_release_tags_without_downgrading() {
    assert!(release_is_newer("v0.8.2", "v0.8.1"));
    assert!(!release_is_newer("v0.8.1", "v0.8.1"));
    assert!(!release_is_newer("v0.8.0", "v0.8.1"));
}

#[test]
fn handoff_exit_status_only_signals_when_installer_launched_under_handoff() {
    assert_eq!(
        handoff_exit_status(SelfUpdateOutcome::InstallerLaunched, true),
        Some(niubash_runtime::repl::SELF_UPDATE_HANDOFF_EXIT_CODE)
    );
    assert_eq!(
        handoff_exit_status(SelfUpdateOutcome::InstallerLaunched, false),
        None
    );
    assert_eq!(
        handoff_exit_status(SelfUpdateOutcome::NoInstall, true),
        None
    );
    assert_eq!(
        handoff_exit_status(SelfUpdateOutcome::NoInstall, false),
        None
    );
}

#[test]
fn help_and_managed_installs_return_no_install() {
    assert_eq!(
        run_with_manager(&["--help".to_string()], None).unwrap(),
        SelfUpdateOutcome::NoInstall
    );
    assert_eq!(
        run_with_manager(&[], Some(ExternalManager::Scoop { global: false })).unwrap(),
        SelfUpdateOutcome::NoInstall
    );
    assert_eq!(
        run_with_manager(&[], Some(ExternalManager::Scoop { global: true })).unwrap(),
        SelfUpdateOutcome::NoInstall
    );
    assert_eq!(
        run_with_manager(&[], Some(ExternalManager::Store)).unwrap(),
        SelfUpdateOutcome::NoInstall
    );
}

#[test]
fn already_current_newer_local_and_check_return_no_install() {
    let base_options = SelfUpdateOptions {
        repo: DEFAULT_REPO.to_string(),
        check: false,
        dry_run: false,
        force: false,
    };
    let current = GitHubRelease {
        tag_name: format!("v{}", env!("CARGO_PKG_VERSION")),
        html_url: "https://example.com/current".to_string(),
    };
    assert_eq!(
        run_resolved_update(&base_options, current).unwrap(),
        SelfUpdateOutcome::NoInstall
    );

    let older = GitHubRelease {
        tag_name: "v0.0.1".to_string(),
        html_url: "https://example.com/older".to_string(),
    };
    assert_eq!(
        run_resolved_update(&base_options, older).unwrap(),
        SelfUpdateOutcome::NoInstall
    );

    let check_options = SelfUpdateOptions {
        check: true,
        ..base_options
    };
    let newer = GitHubRelease {
        tag_name: "v999.0.0".to_string(),
        html_url: "https://example.com/newer".to_string(),
    };
    assert_eq!(
        run_resolved_update(&check_options, newer).unwrap(),
        SelfUpdateOutcome::NoInstall
    );
}

#[test]
fn star_line_skips_fresh_install_and_fires_once_ever_on_upgrade() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "niubash-star-line-test-{}-{nanos}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);

    // Fresh install: no prior stamp -> silent, but records current version.
    assert_eq!(evaluate_post_update_star_line(&dir, "1.5.3"), None);
    assert_eq!(
        std::fs::read_to_string(dir.join("last-run-version.stamp"))
            .unwrap()
            .trim(),
        "1.5.3"
    );
    assert!(!dir.join("star-shown.stamp").exists());

    // Same version -> silent.
    assert_eq!(evaluate_post_update_star_line(&dir, "1.5.3"), None);

    // Downgrade -> silent, updates last-run stamp.
    assert_eq!(evaluate_post_update_star_line(&dir, "1.5.2"), None);

    // Upgrade -> prints the exact star line once and writes the permanent marker.
    let shown = evaluate_post_update_star_line(&dir, "1.5.4")
        .expect("upgrade from prior stamp should emit star line");
    assert_eq!(
        shown,
        "  ★ Thanks for updating to niu v1.5.4!\n    If niu makes your terminal a happier place, a star would mean a lot:\n    https://github.com/unixwin/niubash"
    );
    assert!(dir.join("star-shown.stamp").exists());

    // Subsequent launch on same version and any later upgrade -> never shown again.
    assert_eq!(evaluate_post_update_star_line(&dir, "1.5.4"), None);
    assert_eq!(evaluate_post_update_star_line(&dir, "1.6.0"), None);

    let _ = std::fs::remove_dir_all(&dir);
}

fn temp_installer_path(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "niubash-{name}-installer-{}-{nanos}.exe",
        std::process::id()
    ))
}
