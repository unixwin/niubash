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
        latest_tag_from_url("https://github.com/unixwin/niubash/releases/tag/v0.8.2?expanded=true"),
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
    // A failed installer leaves the handing-off session alive on purpose:
    // nothing was replaced, so there is nothing to hand off.
    assert_eq!(
        handoff_exit_status(SelfUpdateOutcome::InstallerFailed, true),
        None
    );
    assert_eq!(
        handoff_exit_status(SelfUpdateOutcome::InstallerFailed, false),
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
        no_elevate: false,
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

/// The verdict lines are the whole honesty contract of the fix: a waited
/// failure names the installer's exit code, says the installation is
/// unchanged, and gives the exact recovery — never the old promise that
/// the update "will finish after open Niubash sessions close".
#[test]
fn installer_failed_message_names_the_code_the_state_and_the_recovery() {
    let message = installer_failed_message(5);
    assert!(message.contains("exited with code 5"), "{message}");
    assert!(message.contains("unchanged"), "{message}");
    assert!(
        message.contains("Close other Niubash sessions"),
        "{message}"
    );
    assert!(message.contains("niu --self-update"), "{message}");
    assert!(!message.contains("will finish updating"), "{message}");
}

/// A waited exit of 0 means the install has already landed, so the success
/// line reports completion and what open sessions will see — the old line
/// would promise a future event that never happens.
#[test]
fn update_finished_message_reports_completion_and_session_behavior() {
    let message = update_finished_message("v9.9.9");
    assert!(message.contains("v9.9.9"), "{message}");
    assert!(message.contains("installed"), "{message}");
    assert!(message.contains("previous version"), "{message}");
    assert!(!message.contains("will finish updating"), "{message}");
}

/// The busy refusal is printed before any installer runs, so it must not
/// claim an installer exit code — only the unchanged tree and the way out.
#[test]
fn busy_sessions_message_names_the_tree_without_installer_blame() {
    let message = busy_sessions_message(2, Path::new(r"C:\Program Files\Niubash"));
    assert!(message.contains("2 other Niubash session(s)"), "{message}");
    assert!(message.contains(r"C:\Program Files\Niubash"), "{message}");
    assert!(message.contains("unchanged"), "{message}");
    assert!(message.contains("niu --self-update"), "{message}");
    assert!(!message.contains("installer exited"), "{message}");
}

/// Process ids out of the hand-off parent-pid environment variable: plain
/// decimals only.
#[test]
fn parse_pid_accepts_decimal_ids_only() {
    assert_eq!(parse_pid(Some("4242")), Some(4242));
    assert_eq!(parse_pid(Some(" 4242 ")), Some(4242));
    assert_eq!(parse_pid(Some("")), None);
    assert_eq!(parse_pid(Some("   ")), None);
    assert_eq!(parse_pid(Some("not-a-pid")), None);
    assert_eq!(parse_pid(Some("-1")), None);
    assert_eq!(parse_pid(Some("4294967296")), None);
    assert_eq!(parse_pid(None), None);
}

/// The park set is exactly the payload-replaced executable names: the shell
/// plus the four staged face names, with the running face deduped in.
#[test]
#[cfg(windows)]
fn park_targets_cover_the_payload_names_and_dedupe() {
    let root = Path::new(r"C:\Program Files\Niubash");
    let from_shell = park_targets(root, &root.join("niu.exe"));
    assert_eq!(from_shell.len(), 5, "{from_shell:?}");
    assert!(from_shell.contains(&root.join("niu.exe")));
    assert!(from_shell.contains(&root.join(r"winuxcmd\bin\bash.exe")));
    assert!(from_shell.contains(&root.join(r"winuxcmd\bin\sh.exe")));
    assert!(from_shell.contains(&root.join(r"winuxcmd\usr\bin\bash.exe")));
    assert!(from_shell.contains(&root.join(r"winuxcmd\usr\bin\sh.exe")));

    // Running under a face resolves to the same set: the face is already
    // one of the payload names, so the running name dedupes away.
    let from_face = park_targets(root, &root.join(r"winuxcmd\bin\bash.exe"));
    assert_eq!(from_face, from_shell);

    // A face outside the payload layout still joins the set: its name must
    // be freed just as much.
    let from_unstaged_face = park_targets(root, &root.join(r"bin\bash.exe"));
    assert_eq!(from_unstaged_face.len(), 6, "{from_unstaged_face:?}");
}

/// Parking frees every original name (as fresh copies the installer can
/// replace) while keeping the previous image alive under the `.old-<pid>`
/// names the installer's sweeps already clean. Names that do not exist are
/// skipped, and a failure restores the tree exactly.
#[test]
#[cfg(windows)]
fn park_install_executables_round_trips_the_tree() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!(
        "niubash-self-update-park-{}-{nanos}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    for directory in ["winuxcmd\\bin", "winuxcmd\\usr\\bin"] {
        std::fs::create_dir_all(root.join(directory)).unwrap();
    }
    let payloads: [(&str, &[u8]); 4] = [
        ("niu.exe", b"MZ-niu-image"),
        (r"winuxcmd\bin\bash.exe", b"MZ-bash-bin"),
        (r"winuxcmd\bin\sh.exe", b"MZ-sh-bin"),
        (r"winuxcmd\usr\bin\bash.exe", b"MZ-bash-usr"),
    ];
    for (name, bytes) in payloads {
        std::fs::write(root.join(name), bytes).unwrap();
    }
    // A name outside the park set must not be touched at all.
    std::fs::write(root.join(r"winuxcmd\usr\bin\winuxcmd.exe"), b"MZ-winuxcmd").unwrap();

    park_install_executables(&root, &root.join("niu.exe")).unwrap();

    let parked_suffix = format!(".old-{}", std::process::id());
    for (name, bytes) in payloads {
        let original = root.join(name);
        // The name is back with the exact previous bytes.
        assert_eq!(std::fs::read(&original).unwrap(), bytes, "{name}");
        // And the previous image lives on under the parked name.
        let parked = original.with_file_name(format!(
            "{}{parked_suffix}",
            original.file_name().unwrap().to_string_lossy()
        ));
        assert_eq!(
            std::fs::read(&parked).unwrap(),
            bytes,
            "{}",
            parked.display()
        );
    }
    // The absent name was never created, parked or copied.
    assert!(!root.join(r"winuxcmd\usr\bin\sh.exe").exists());
    // The bystander kept its exact bytes and grew no parked twin.
    assert_eq!(
        std::fs::read(root.join(r"winuxcmd\usr\bin\winuxcmd.exe")).unwrap(),
        b"MZ-winuxcmd"
    );
    assert!(!root
        .join(format!(
            r"winuxcmd\usr\bin\winuxcmd.exe.old-{}",
            std::process::id()
        ))
        .exists());

    let _ = std::fs::remove_dir_all(root);
}

/// A fresh installation tree that no process runs from reports zero
/// holders — the pre-flight is a plain count, not a vibe.
#[test]
#[cfg(windows)]
fn sessions_holding_install_images_counts_zero_on_an_unused_tree() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!(
        "niubash-self-update-holders-{}-{nanos}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join(r"winuxcmd\bin")).unwrap();
    std::fs::write(root.join("niu.exe"), b"MZ").unwrap();

    assert_eq!(
        sessions_holding_install_images(&root, &[std::process::id()]),
        Some(0)
    );

    let _ = std::fs::remove_dir_all(root);
}

/// The wait path is the exit-code contract under test: spawn a real
/// process, block on it, and get its exact exit code back — including the
/// non-zero verdicts that used to vanish behind fire-and-forget.
#[test]
#[cfg(windows)]
fn run_installer_and_wait_captures_exit_codes() {
    let cmd =
        std::env::var("COMSPEC").unwrap_or_else(|_| r"C:\Windows\System32\cmd.exe".to_string());
    assert!(Path::new(&cmd).is_file(), "{cmd} should exist for the test");

    assert_eq!(
        run_installer_and_wait(Path::new(&cmd), "/c exit 0").unwrap(),
        0
    );
    assert_eq!(
        run_installer_and_wait(Path::new(&cmd), "/c exit 5").unwrap(),
        5
    );
    assert_eq!(
        run_installer_and_wait(Path::new(&cmd), "/c exit 200").unwrap(),
        200
    );

    let missing = temp_installer_path("wait-missing");
    let _ = std::fs::remove_file(&missing);
    let error = run_installer_and_wait(&missing, "/x")
        .unwrap_err()
        .to_string();
    assert!(error.contains("start installer"), "{error}");
}

/// non-elevated all-users update; an interactive desktop session,
/// an already-elevated shell, and non-machine scopes never block.
#[test]
fn elevation_blocked_matches_the_no_prompt_matrix() {
    let machine = InstallScope::AllUsers;
    // Interactive desktop baseline: UAC path stays available.
    assert!(!elevation_blocked(machine, false, false, None, false, true));
    // Each condition alone blocks (acceptance A3's four rows).
    assert!(elevation_blocked(machine, false, true, None, false, true));
    assert!(elevation_blocked(
        machine,
        false,
        false,
        Some("true"),
        false,
        true
    ));
    assert!(elevation_blocked(
        machine,
        false,
        false,
        Some("YES"),
        false,
        true
    ));
    assert!(elevation_blocked(machine, false, false, None, true, true));
    assert!(elevation_blocked(machine, false, false, None, false, false));
    // CI=0 / false is not truthy.
    assert!(!elevation_blocked(
        machine,
        false,
        false,
        Some("0"),
        false,
        true
    ));
    assert!(!elevation_blocked(
        machine,
        false,
        false,
        Some("false"),
        false,
        true
    ));
    // Elevated shells and other scopes are never blocked.
    assert!(!elevation_blocked(
        machine,
        true,
        true,
        Some("1"),
        true,
        false
    ));
    assert!(!elevation_blocked(
        InstallScope::CurrentUser,
        false,
        true,
        Some("1"),
        true,
        false
    ));
}

#[test]
fn busy_check_exempts_waiting_forwarding_shim_parent_only() {
    let root = temp_installer_path("busy-shim");
    let install_dir = root.as_path();
    let payload = niubash_runtime::shell_links::shim_payload_path(install_dir);
    let niu_img = install_dir.join("niu.exe");
    let bash_shim = install_dir.join("winuxcmd").join("bin").join("bash.exe");
    let sh_shim = install_dir
        .join("winuxcmd")
        .join("usr")
        .join("bin")
        .join("sh.exe");

    std::fs::create_dir_all(bash_shim.parent().unwrap()).unwrap();
    std::fs::create_dir_all(payload.parent().unwrap()).unwrap();
    std::fs::write(&niu_img, b"shell").unwrap();
    std::fs::write(&payload, b"forwarder").unwrap();
    std::fs::copy(&payload, &bash_shim).unwrap();
    std::fs::copy(&payload, &sh_shim).unwrap();

    // Interactive REPL launched through winuxcmd\bin\bash.exe -> niu.exe -> niu --self-update:
    // the waiting bash.exe shim exits as soon as niu.exe exits and must not trigger busy refusal.
    let repl_chain = vec![
        ProcessImageEntry {
            pid: 100,
            parent_pid: 50,
            created_at: Some(10),
            image: Some(bash_shim.clone()),
        },
        ProcessImageEntry {
            pid: 200,
            parent_pid: 100,
            created_at: Some(20),
            image: Some(niu_img.clone()),
        },
        ProcessImageEntry {
            pid: 300,
            parent_pid: 200,
            created_at: Some(30),
            image: Some(niu_img.clone()),
        },
    ];
    assert_eq!(
        count_holding_install_images(install_dir, &repl_chain, &[300, 200]),
        0
    );

    // Direct `sh.exe --self-update` without a REPL hand-off parent: the waiting sh.exe shim
    // is the direct parent of the self-update process and must also be exempted.
    let direct_chain = vec![
        ProcessImageEntry {
            pid: 100,
            parent_pid: 50,
            created_at: Some(10),
            image: Some(sh_shim.clone()),
        },
        ProcessImageEntry {
            pid: 300,
            parent_pid: 100,
            created_at: Some(30),
            image: Some(niu_img.clone()),
        },
    ];
    assert_eq!(
        count_holding_install_images(install_dir, &direct_chain, &[300]),
        0
    );

    // An unrelated forwarding shim (another terminal tab) must still be counted as a holder.
    let mut with_other_tab = repl_chain.clone();
    with_other_tab.push(ProcessImageEntry {
        pid: 400,
        parent_pid: 50,
        created_at: Some(40),
        image: Some(bash_shim.clone()),
    });
    assert_eq!(
        count_holding_install_images(install_dir, &with_other_tab, &[300, 200]),
        1
    );

    // A nested shell (`niu.exe` -> `niu.exe` -> `niu --self-update`) must NOT exempt the
    // outer `niu.exe` parent because only a forwarding shim exits alongside its child.
    let nested_niu = vec![
        ProcessImageEntry {
            pid: 100,
            parent_pid: 50,
            created_at: Some(10),
            image: Some(niu_img.clone()),
        },
        ProcessImageEntry {
            pid: 200,
            parent_pid: 100,
            created_at: Some(20),
            image: Some(niu_img.clone()),
        },
        ProcessImageEntry {
            pid: 300,
            parent_pid: 200,
            created_at: Some(30),
            image: Some(niu_img.clone()),
        },
    ];
    assert_eq!(
        count_holding_install_images(install_dir, &nested_niu, &[300, 200]),
        1
    );

    // A nested shim chain (`bash 100 -> niu 200 -> bash 250 -> niu 300 -> self-update 400`)
    // exempts only the immediate waiting shim (250), leaving outer niu (200) and bash (100)
    // counted as busy holders.
    let nested_shim = vec![
        ProcessImageEntry {
            pid: 100,
            parent_pid: 50,
            created_at: Some(10),
            image: Some(bash_shim.clone()),
        },
        ProcessImageEntry {
            pid: 200,
            parent_pid: 100,
            created_at: Some(20),
            image: Some(niu_img.clone()),
        },
        ProcessImageEntry {
            pid: 250,
            parent_pid: 200,
            created_at: Some(25),
            image: Some(bash_shim),
        },
        ProcessImageEntry {
            pid: 300,
            parent_pid: 250,
            created_at: Some(30),
            image: Some(niu_img.clone()),
        },
        ProcessImageEntry {
            pid: 400,
            parent_pid: 300,
            created_at: Some(40),
            image: Some(niu_img),
        },
    ];
    assert_eq!(
        count_holding_install_images(install_dir, &nested_shim, &[400, 300]),
        2
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn busy_check_keeps_real_shell_and_uncertain_parent() {
    let root = temp_installer_path("busy-holder");
    let shell = root.join("niu.exe");
    let payload = niubash_runtime::shell_links::shim_payload_path(&root);
    let face = root.join("winuxcmd").join("bin").join("bash.exe");
    std::fs::create_dir_all(face.parent().unwrap()).unwrap();
    std::fs::create_dir_all(payload.parent().unwrap()).unwrap();
    std::fs::write(&shell, b"shell").unwrap();
    std::fs::write(&payload, b"proxy").unwrap();
    // As in the snapshot, the excluded processes have no queried image.
    let entries = [
        ProcessImageEntry {
            pid: 100,
            parent_pid: 50,
            created_at: Some(10),
            image: Some(face.clone()),
        },
        ProcessImageEntry {
            pid: 200,
            parent_pid: 100,
            created_at: Some(20),
            image: None,
        },
        ProcessImageEntry {
            pid: 300,
            parent_pid: 200,
            created_at: Some(30),
            image: None,
        },
    ];
    let holders = || count_holding_install_images(&root, &entries, &[300, 200]);
    std::fs::hard_link(&shell, &face).unwrap();
    assert_eq!(holders(), 1, "hardlinked outer shell");
    std::fs::remove_file(&face).unwrap();
    std::fs::copy(&shell, &face).unwrap();
    assert_eq!(holders(), 1, "copied outer shell");
    std::fs::write(&face, b"other").unwrap();
    assert_eq!(holders(), 1, "unknown image of the same size");
    std::fs::copy(&payload, &face).unwrap();
    assert_eq!(holders(), 0, "confirmed forwarding shim");
    std::fs::remove_file(&payload).unwrap();
    assert_eq!(holders(), 1, "missing payload");
    std::fs::copy(&shell, &payload).unwrap();
    std::fs::copy(&shell, &face).unwrap();
    assert_eq!(holders(), 1, "ambiguous payload");
    std::fs::remove_dir_all(root).unwrap();
}

/// Refs #1354. The snapshot deliberately omits images for both hand-off PIDs.
/// Parent identity must still work in arbitrary enumeration order.
/// Run with cargo test --bin niu busy_snapshot_with_unqueried_handoff_images
#[test]
fn busy_snapshot_with_unqueried_handoff_images() {
    let install = temp_installer_path("busy-snapshot");
    let root = install.as_path();
    let payload = niubash_runtime::shell_links::shim_payload_path(root);
    std::fs::create_dir_all(payload.parent().unwrap()).unwrap();
    std::fs::write(root.join("niu.exe"), b"shell").unwrap();
    std::fs::write(&payload, b"forwarder").unwrap();
    for dir in ["winuxcmd/bin", "winuxcmd/usr/bin"] {
        for face in ["bash.exe", "sh.exe"] {
            let shim = root.join(dir).join(face);
            std::fs::create_dir_all(shim.parent().unwrap()).unwrap();
            std::fs::copy(&payload, &shim).unwrap();
            let mut entries = vec![
                ProcessImageEntry {
                    pid: 30,
                    parent_pid: 20,
                    created_at: Some(3),
                    image: None,
                },
                ProcessImageEntry {
                    pid: 10,
                    parent_pid: 1,
                    created_at: Some(1),
                    image: Some(shim.clone()),
                },
                ProcessImageEntry {
                    pid: 20,
                    parent_pid: 10,
                    created_at: Some(2),
                    image: None,
                },
            ];
            let count =
                |rows: &[ProcessImageEntry]| count_holding_install_images(root, rows, &[30, 20]);
            assert_eq!(count(&entries), 0, "{shim:?}");
            // A later occupant of the same PID is not the parent.
            entries[1].created_at = Some(4);
            assert_eq!(count(&entries), 1);
            entries[1].created_at = None;
            assert_eq!(count(&entries), 1);
            entries[1].created_at = Some(1);
            entries[2].created_at = None;
            assert_eq!(count(&entries), 1);
            entries[2].created_at = Some(2);
            entries.push(ProcessImageEntry {
                pid: 40,
                parent_pid: 1,
                created_at: Some(4),
                image: Some(shim),
            });
            entries.reverse();
            assert_eq!(count(&entries), 1);
        }
    }
    std::fs::remove_dir_all(install).unwrap();
}

#[cfg(windows)]
#[test]
fn busy_snapshot_reads_creation_time_without_querying_excluded_images() {
    let pid = std::process::id();
    let (image, started) = process_image_and_start(pid, true);
    assert!(image.is_some() && started.is_some());
    assert_eq!(process_image_and_start(pid, false), (None, started));
}

#[test]
fn waiting_shim_is_exempt_only_for_its_own_update_chain() {
    let root = temp_installer_path("shim-parent");
    let face = install_executable_paths(&root)[1].clone();
    let payload = niubash_runtime::shell_links::shim_payload_path(&root);
    std::fs::create_dir_all(payload.parent().unwrap()).unwrap();
    std::fs::create_dir_all(face.parent().unwrap()).unwrap();
    std::fs::write(&payload, b"shim").unwrap();
    std::fs::write(&face, b"shim").unwrap();
    let engine = root.join("niu.exe");
    std::fs::write(&engine, b"engine").unwrap();
    let entry = |pid, parent_pid, image: &Path| ProcessImageEntry {
        pid,
        parent_pid,
        created_at: Some(u64::from(pid)),
        image: Some(image.to_owned()),
    };
    // Snapshot order is arbitrary. The second shim is another session.
    let mut snapshot = [
        entry(12, 11, &engine),
        entry(20, 1, &face),
        entry(11, 10, &engine),
        entry(10, 1, &face),
    ];
    assert_eq!(count_holding_install_images(&root, &snapshot, &[12, 11]), 1);
    assert_eq!(count_holding_install_images(&root, &snapshot, &[11]), 2);
    // An inconsistent hand-off must not exempt both shims.
    snapshot[0].parent_pid = 20;
    snapshot[1].created_at = Some(9);
    assert_eq!(count_holding_install_images(&root, &snapshot, &[12, 11]), 1);
    snapshot[0].parent_pid = 11;
    // A real shell launched via a hardlink can stay alive after the child exits.
    std::fs::remove_file(&face).unwrap();
    std::fs::hard_link(&engine, &face).unwrap();
    assert_eq!(count_holding_install_images(&root, &snapshot, &[12, 11]), 2);
    std::fs::remove_dir_all(root).unwrap();
}
