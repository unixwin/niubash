use super::*;

/// niubash#810: the violation row names the file, the shape, and the
/// repair command with the backup promise.
#[test]
fn bundled_shim_violation_row_names_the_repair() {
    let row = bundled_shim_violation_row(
        "awk.exe",
        "standalone binary where the bundled gawk component ships a winuxcmd shim",
    );
    assert!(row.contains("bundled shim awk.exe"), "{row}");
    assert!(row.contains("standalone binary"), "{row}");
    assert!(row.contains("gawk"), "{row}");
    assert!(row.contains("--relink-bundled-shims --force"), "{row}");
    assert!(row.contains("awk.exe.bak-"), "{row}");
}

/// niubash#230 follow-up: the bundled-tools row names exactly what the
/// release ships and labels it as bundled, never as a system install.
#[test]
fn bundled_tools_row_labels_the_release_source() {
    let row = bundled_tools_row(&["gawk", "niugit", "ripgrep", "fd"], Platform::Windows);
    assert!(row.contains("gawk niugit ripgrep fd"), "{row}");
    assert!(row.contains("shipped with the release"), "{row}");
    assert!(row.contains("not system installs"), "{row}");
}

#[test]
fn bundled_tools_row_is_honest_when_empty_on_windows() {
    let row = bundled_tools_row(&[], Platform::Windows);
    assert!(row.contains("none"), "{row}");
    assert!(!row.contains("shipped"), "{row}");
}

/// niubash#1144: each scope names itself, and only the all-users row
/// warns that updating the tree needs administrator approval.
#[test]
fn install_scope_rows_name_the_scope_and_its_update_rights() {
    use crate::install_scope::InstallScope;
    let all = install_scope_row(
        InstallScope::AllUsers,
        Path::new(r"C:\Program Files\Niubash"),
    );
    assert!(all.contains("all users"), "{all}");
    assert!(all.contains("C:/Program Files/Niubash"), "{all}");
    assert!(all.contains("administrator approval"), "{all}");
    assert!(all.contains("elevated shell"), "{all}");

    let user = install_scope_row(
        InstallScope::CurrentUser,
        Path::new(r"C:\Users\me\AppData\Local\Programs\Niubash"),
    );
    assert!(user.contains("current user"), "{user}");
    assert!(!user.contains("administrator"), "{user}");

    let loose = install_scope_row(InstallScope::Unregistered, Path::new(r"D:\tools\niubash"));
    assert!(loose.contains("not installer-registered"), "{loose}");
    assert!(loose.contains("D:/tools/niubash"), "{loose}");

    // Every row keeps the doctor's label column.
    for row in [&all, &user, &loose] {
        assert!(row.starts_with(" install scope       "), "{row}");
    }
}

// ── niubash#194: platform gating of the Windows command layer ──────────

/// The Windows command layer (winuxcmd core, command links, shims) must
/// be probed on Windows and skipped on unix — the skip decision is the
/// same code path `run_doctor` branches on, exercised here with an
/// injected platform so it holds regardless of the host OS.
#[test]
fn windows_command_layer_is_checked_only_on_windows() {
    assert!(Platform::Windows.checks_windows_command_layer());
    assert!(!Platform::Unix.checks_windows_command_layer());
    // The runtime default must agree with the compile-time target.
    assert_eq!(
        Platform::current().checks_windows_command_layer(),
        cfg!(windows)
    );
}

/// On unix the skipped rows must read as n/a (not as a broken install),
/// and the bundled-tools row must not imply an empty install. Asserts
/// the exact shared constant the report prints.
#[test]
fn unix_skipped_rows_read_as_na_not_failure() {
    assert!(WINDOWS_COMPONENT_NA.contains("n/a"));
    assert!(WINDOWS_COMPONENT_NA.contains("Windows component"));
    assert!(!WINDOWS_COMPONENT_NA.contains("reinstall"));
    assert!(!WINDOWS_COMPONENT_NA.contains("not found"));

    // And the bundled row on unix is explicitly n/a about the layout.
    let bundled = bundled_tools_row(&[], Platform::Unix);
    assert!(bundled.contains("n/a"), "{bundled}");
    assert!(bundled.contains("Windows release layout"), "{bundled}");
    assert!(!bundled.contains("reinstall"), "{bundled}");
}

/// The header names the platform so users can tell which checks apply.
#[test]
fn platform_labels_are_distinct() {
    assert_ne!(Platform::Windows.label(), Platform::Unix.label());
    assert_eq!(Platform::Windows.label(), "windows");
    assert_eq!(Platform::Unix.label(), "unix");
}

// ── niubash#429 (decision A): the elevation-channel advisory ──────────

/// Microsoft sudo counts only at or above the 24H2 build floor, and
/// only with `sudo.exe` actually on PATH; an unknown build never
/// counts as new enough.
#[test]
fn ms_sudo_needs_the_build_floor_and_the_binary() {
    assert_eq!(
        elevation_provider(Some(MS_SUDO_MIN_BUILD), true, false),
        ElevationProvider::MsSudo
    );
    assert_eq!(
        elevation_provider(Some(MS_SUDO_MIN_BUILD - 1), true, false),
        ElevationProvider::None
    );
    assert_eq!(
        elevation_provider(Some(MS_SUDO_MIN_BUILD), false, false),
        ElevationProvider::None
    );
    assert_eq!(
        elevation_provider(None, true, false),
        ElevationProvider::None
    );
}

/// gsudo is the fallback channel; Microsoft sudo (the in-box one)
/// wins when both are present.
#[test]
fn gsudo_is_the_fallback_channel() {
    assert_eq!(
        elevation_provider(Some(MS_SUDO_MIN_BUILD - 1), true, true),
        ElevationProvider::Gsudo
    );
    assert_eq!(
        elevation_provider(None, false, true),
        ElevationProvider::Gsudo
    );
    assert_eq!(
        elevation_provider(Some(MS_SUDO_MIN_BUILD), true, true),
        ElevationProvider::MsSudo
    );
    assert_eq!(
        elevation_provider(None, false, false),
        ElevationProvider::None
    );
}

/// On Windows the row names the detected provider, and the
/// no-provider row is a warning that names both install routes and
/// the opt-in builtin variable.
#[test]
fn elevation_row_reports_the_windows_channel() {
    let (tone, row) = elevation_channel_row(ElevationProvider::MsSudo, Platform::Windows);
    assert_eq!(tone, RowTone::Ok);
    assert!(row.contains("Microsoft sudo"), "{row}");

    let (tone, row) = elevation_channel_row(ElevationProvider::Gsudo, Platform::Windows);
    assert_eq!(tone, RowTone::Ok);
    assert!(row.contains("gsudo"), "{row}");

    let (tone, row) = elevation_channel_row(ElevationProvider::None, Platform::Windows);
    assert_eq!(tone, RowTone::Warn);
    assert!(row.contains("none found"), "{row}");
    assert!(row.contains("26045"), "{row}");
    assert!(row.contains("gsudo"), "{row}");
    assert!(row.contains("NIU_ENABLE_RUBASH_SUDO"), "{row}");
}

/// Non-Windows platforms never report a missing provider: the layer
/// is a Windows component and the row reads n/a whatever the probes
/// would have said.
#[test]
fn elevation_row_is_na_off_windows() {
    for provider in [
        ElevationProvider::MsSudo,
        ElevationProvider::Gsudo,
        ElevationProvider::None,
    ] {
        let (tone, row) = elevation_channel_row(provider, Platform::Unix);
        assert_eq!(tone, RowTone::Info);
        assert!(row.contains(WINDOWS_COMPONENT_NA), "{row}");
        assert!(!row.contains("none found"), "{row}");
    }
}

/// The build probe is compile-time honest: off Windows it reports
/// unknown rather than inventing a build.
#[test]
fn windows_build_number_is_unknown_off_windows() {
    if !cfg!(windows) {
        assert_eq!(windows_build_number(), None);
    }
}

// ── niubash#1031: the `claude code shell` row ─────────────────────────

/// Base facts for the classifier tests: a settings.json value, no
/// Git for Windows, a known niu bash path to suggest.
fn claude_facts() -> ClaudeShellFacts {
    ClaudeShellFacts {
        source: ClaudeShellValueSource::SettingsJson,
        value: None,
        names_file: false,
        accepted_name: false,
        names_niu: false,
        git_for_windows_present: false,
        path_git_bash_is_niu: false,
        niu_bash_path: Some(PathBuf::from(
            r"C:\Users\test\AppData\Local\Programs\Niubash\winuxcmd\bin\bash.exe",
        )),
        git_bash_path: Some(PathBuf::from(r"C:\Program Files\Git\bin\bash.exe")),
    }
}

/// The issue's own case: a settings.json value naming no file, with
/// an unrendered template token. ADVICE names the token, the fallback
/// the host will take, and the exact niu path to set.
#[test]
fn claude_shell_dangling_value_is_advice_with_token_note() {
    let mut facts = claude_facts();
    facts.value =
        Some(r"@@windows.home@@\AppData\Local\Programs\Niubash\winuxcmd\bin\bash.exe".to_string());
    facts.git_for_windows_present = true;
    let (tone, row) = claude_shell_row(&facts, Platform::Windows).unwrap();
    assert_eq!(tone, RowTone::Warn);
    assert!(row.contains("names no file"), "{row}");
    assert!(row.contains("unrendered template token"), "{row}");
    assert!(row.contains("Git Bash"), "{row}");
    assert!(row.contains("MSYS argv rules"), "{row}");
    assert!(row.contains("set env.CLAUDE_CODE_GIT_BASH_PATH"), "{row}");
    assert!(row.contains(r"winuxcmd\bin\bash.exe"), "{row}");
}

/// A value naming an existing file under a rejected name (`niu.exe`)
/// is ignored by the host just as silently as a dangling value.
#[test]
fn claude_shell_rejected_name_is_advice() {
    let mut facts = claude_facts();
    facts.value = Some(r"C:\Users\test\niu.exe".to_string());
    facts.names_file = true;
    facts.git_for_windows_present = true;
    let (tone, row) = claude_shell_row(&facts, Platform::Windows).unwrap();
    assert_eq!(tone, RowTone::Warn);
    assert!(
        row.contains("only accepts bash.exe/sh.exe/bash/sh"),
        "{row}"
    );
    assert!(row.contains("Git Bash"), "{row}");
}

/// A value naming niu is OK and says so in one line.
#[test]
fn claude_shell_niu_value_is_ok() {
    let mut facts = claude_facts();
    facts.value =
        Some(r"C:\Users\test\AppData\Local\Programs\Niubash\winuxcmd\bin\bash.exe".to_string());
    facts.names_file = true;
    facts.accepted_name = true;
    facts.names_niu = true;
    let (tone, row) = claude_shell_row(&facts, Platform::Windows).unwrap();
    assert_eq!(tone, RowTone::Ok);
    assert!(row.contains("niu ("), "{row}");
    assert!(row.contains("settings.json env"), "{row}");
}

/// A value naming another bash is INFO: the host runs it, not niu.
#[test]
fn claude_shell_other_bash_is_info() {
    let mut facts = claude_facts();
    facts.value = Some(r"C:\Program Files\Git\bin\bash.exe".to_string());
    facts.names_file = true;
    facts.accepted_name = true;
    let (tone, row) = claude_shell_row(&facts, Platform::Windows).unwrap();
    assert_eq!(tone, RowTone::Info);
    assert!(row.contains("not niu"), "{row}");
}

/// Unset with Git for Windows installed: probe (1) wins over the git
/// on PATH, so the row is ADVICE even though nothing is mis-set.
#[test]
fn claude_shell_unset_with_git_for_windows_is_advice() {
    let mut facts = claude_facts();
    facts.source = ClaudeShellValueSource::Unset;
    facts.git_for_windows_present = true;
    let (tone, row) = claude_shell_row(&facts, Platform::Windows).unwrap();
    assert_eq!(tone, RowTone::Warn);
    assert!(row.contains("unset"), "{row}");
    assert!(row.contains("Program Files probe wins"), "{row}");
    assert!(row.contains("Git Bash"), "{row}");
}

/// Unset and the PATH git's bash is niu: the probe lands on niu, OK.
#[test]
fn claude_shell_unset_with_path_git_niu_is_ok() {
    let mut facts = claude_facts();
    facts.source = ClaudeShellValueSource::Unset;
    facts.path_git_bash_is_niu = true;
    let (tone, row) = claude_shell_row(&facts, Platform::Windows).unwrap();
    assert_eq!(tone, RowTone::Ok);
    assert!(row.contains("git on PATH resolves to niu"), "{row}");
}

/// Unset with neither Git for Windows nor a niu git on PATH: INFO,
/// with the explicit-control fix.
#[test]
fn claude_shell_unset_without_git_is_info() {
    let mut facts = claude_facts();
    facts.source = ClaudeShellValueSource::Unset;
    let (tone, row) = claude_shell_row(&facts, Platform::Windows).unwrap();
    assert_eq!(tone, RowTone::Info);
    assert!(row.contains("no Git for Windows detected"), "{row}");
    assert!(row.contains("set env.CLAUDE_CODE_GIT_BASH_PATH"), "{row}");
}

/// The row is Windows-only: no facts print it on unix.
#[test]
fn claude_shell_row_hidden_off_windows() {
    let mut facts = claude_facts();
    facts.value = Some(r"C:\nope\bash.exe".to_string());
    assert!(claude_shell_row(&facts, Platform::Unix).is_none());
}

/// The token detector names each unrendered shape and stays quiet
/// on a plain path.
#[test]
fn claude_shell_token_detector_names_the_shapes() {
    assert!(claude_shell_unrendered_token(r"@@windows.home@@\bash.exe")
        .is_some_and(|t| t.contains("@@")));
    assert!(claude_shell_unrendered_token(r"{{home}}\bash.exe").is_some_and(|t| t.contains("{{")));
    assert!(claude_shell_unrendered_token(r"~\bash.exe").is_some_and(|t| t.contains("~")));
    assert!(claude_shell_unrendered_token(r"C:\$USER\bash.exe").is_some_and(|t| t.contains("$")));
    assert!(
        claude_shell_unrendered_token(r"%USERPROFILE%\bash.exe").is_some_and(|t| t.contains("%"))
    );
    assert_eq!(
        claude_shell_unrendered_token(r"C:\Users\test\bash.exe"),
        None
    );
}

/// The config dir resolves from `~/.claude` and honours the env
/// override; a missing dir hides the row.
#[test]
fn claude_shell_config_dir_resolves_from_home_and_override() {
    let base = std::env::temp_dir().join(format!("niu-doctor-1031-{}", std::process::id()));
    let home = base.join("home");
    let claude = home.join(".claude");
    std::fs::create_dir_all(&claude).unwrap();
    assert_eq!(
        claude_config_dir_with_override(&home, None),
        Some(claude.clone())
    );
    let other = base.join("other");
    std::fs::create_dir_all(&other).unwrap();
    assert_eq!(
        claude_config_dir_with_override(&home, Some(&other)),
        Some(other)
    );
    assert_eq!(
        claude_config_dir_with_override(&base.join("nohome"), None),
        None
    );
    std::fs::remove_dir_all(&base).ok();
}

/// The settings.json read takes `env.CLAUDE_CODE_GIT_BASH_PATH` and
/// stays silent on a missing file, bad JSON, or a missing key.
#[test]
fn claude_shell_value_reads_settings_json_env() {
    let dir = std::env::temp_dir().join(format!("niu-doctor-1031-settings-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let settings = dir.join("settings.json");
    std::fs::write(
        &settings,
        r#"{"env": {"CLAUDE_CODE_GIT_BASH_PATH": "C:\\x\\bash.exe"}}"#,
    )
    .unwrap();
    assert_eq!(
        claude_shell_value_from_settings(&dir).as_deref(),
        Some(r"C:\x\bash.exe")
    );
    std::fs::write(&settings, r#"{"env": {}}"#).unwrap();
    assert_eq!(claude_shell_value_from_settings(&dir), None);
    std::fs::write(&settings, r#"{"env": {"CLAUDE_CODE_GIT_BASH_PATH": 42}}"#).unwrap();
    assert_eq!(claude_shell_value_from_settings(&dir), None);
    std::fs::write(&settings, "not json").unwrap();
    assert_eq!(claude_shell_value_from_settings(&dir), None);
    std::fs::remove_dir_all(&dir).ok();
}

/// The byte compare accepts a copy of a known niu binary and rejects
/// a same-name file with different bytes; a size mismatch never
/// reads the files.
#[test]
fn claude_shell_names_niu_accepts_byte_identical_copy() {
    let dir = std::env::temp_dir().join(format!("niu-doctor-1031-bytes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let niu = dir.join("niu.exe");
    let copy = dir.join("bash.exe");
    let other = dir.join("other-bash.exe");
    std::fs::write(&niu, b"fake niu bytes").unwrap();
    std::fs::write(&copy, b"fake niu bytes").unwrap();
    std::fs::write(&other, b"different bash bytes!").unwrap();
    let nius = [niu];
    assert!(claude_shell_names_niu(&copy, &nius));
    assert!(!claude_shell_names_niu(&other, &nius));
    assert!(!claude_shell_names_niu(&dir.join("missing.exe"), &nius));
    std::fs::remove_dir_all(&dir).ok();
}

/// A byte copy of the staged shim payload counts as niu: the shim
/// re-execs niu, so the session it starts is niu.
#[test]
fn claude_shell_shim_face_counts_as_niu() {
    let dir = std::env::temp_dir().join(format!("niu-doctor-1031-shim-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let payload = dir.join("niu-shim.exe");
    let face = dir.join("bash.exe");
    let other = dir.join("other.exe");
    std::fs::write(&payload, b"fake shim bytes").unwrap();
    std::fs::write(&face, b"fake shim bytes").unwrap();
    std::fs::write(&other, b"something else").unwrap();
    assert!(claude_shell_is_shim_face(&face, Some(&payload)));
    assert!(!claude_shell_is_shim_face(&other, Some(&payload)));
    assert!(!claude_shell_is_shim_face(&face, None));
    std::fs::remove_dir_all(&dir).ok();
}

/// Startup output (e.g. from NIU_ENV) can include blank lines before
/// the shell reports its path. Exercise the actual child stdout reader.
#[cfg(any(unix, windows))]
#[test]
fn claude_shell_probe_skips_leading_blank_and_whitespace_lines() {
    let dir = tempfile::tempdir().unwrap();
    let probe = dir
        .path()
        .join(if cfg!(windows) { "probe.cmd" } else { "probe" });
    let niu = dir.path().join("niu.exe");
    std::fs::write(&niu, b"fixture").unwrap();
    #[cfg(windows)]
    std::fs::write(&probe, "@type \"%~dp0answer.txt\"\r\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = r#"#!/bin/sh
while IFS= read -r line; do printf '%s\n' "$line"; done < "${0%/*}/answer.txt"
"#;
        std::fs::write(&probe, script).unwrap();
        std::fs::set_permissions(&probe, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let answer = dir.path().join("answer.txt");
    let response = format!("__NIU_DOCTOR_SHELL__={}\r\n", niu.display());
    std::fs::write(&answer, format!("\n  \t\r\n{response}")).unwrap();
    assert!(probe_shell_reports_niu(&probe));
    std::fs::write(&answer, "\n  \t\r\n").unwrap();
    assert!(!probe_shell_reports_niu(&probe));

    // An NIU_ENV banner must not replace the actual answer. Startup
    // output alone must not count, even if it names a real executable.
    std::fs::write(&answer, format!("ready\n{response}")).unwrap();
    assert!(probe_shell_reports_niu(&probe));
    std::fs::write(&answer, format!("{}\n", niu.display())).unwrap();
    assert!(!probe_shell_reports_niu(&probe));

    // A stale setting can still have the right basename.
    std::fs::remove_file(&niu).unwrap();
    std::fs::write(&answer, response).unwrap();
    assert!(!probe_shell_reports_niu(&probe));
}

/// The behavior probe stays quiet on a missing file and on an
/// existing file that is not a shell (the positive face — a shim
/// reporting niu — is pinned by the integration stem, which owns a
/// real built shim).
#[test]
fn claude_shell_probe_is_quiet_off_shells() {
    assert!(!probe_shell_reports_niu(Path::new(
        "C:\\definitely\\not\\here\\bash.exe"
    )));
    let dir = std::env::temp_dir().join(format!("niu-doctor-1031-probe-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let text = dir.join("bash.exe");
    std::fs::write(&text, b"not a shell at all").unwrap();
    assert!(!probe_shell_reports_niu(&text));
    std::fs::remove_dir_all(&dir).ok();
}

// ── Scheme A: standalone niu-git credential.helper row ────────────────

#[test]
fn niugit_credential_row_hidden_off_windows_or_without_bundled_niugit() {
    let facts = NiugitCredentialFacts {
        bundled_niugit_present: true,
        standalone_git_path: Some(PathBuf::from(r"C:\Niubash\winuxcmd\bin\git.exe")),
        global_helper_configured: false,
        recommended_helper: Some(crate::winuxcmd::ResolvedNiugitCredentialHelper::BundledWincred),
    };
    assert!(niugit_credential_row(&facts, Platform::Unix).is_none());

    let absent = NiugitCredentialFacts {
        bundled_niugit_present: false,
        ..facts
    };
    assert!(niugit_credential_row(&absent, Platform::Windows).is_none());
}

#[test]
fn niugit_credential_row_is_ok_when_global_helper_configured() {
    let facts = NiugitCredentialFacts {
        bundled_niugit_present: true,
        standalone_git_path: Some(PathBuf::from(r"C:\Niubash\winuxcmd\bin\git.exe")),
        global_helper_configured: true,
        recommended_helper: None,
    };
    let (tone, row) = niugit_credential_row(&facts, Platform::Windows).unwrap();
    assert_eq!(tone, RowTone::Ok);
    assert!(row.contains("niu-git credentials"), "{row}");
    assert!(row.contains("configured"), "{row}");
    assert!(!row.contains("git config --global"), "{row}");
}

#[test]
fn niugit_credential_row_recommends_host_gcm_when_detected() {
    let gcm = PathBuf::from(r"C:\Program Files\Git\ucrt64\bin\git-credential-manager.exe");
    let value = crate::winuxcmd::format_git_credential_helper_command(&gcm);
    let facts = NiugitCredentialFacts {
        bundled_niugit_present: true,
        standalone_git_path: Some(PathBuf::from(r"C:\Niubash\winuxcmd\bin\git.exe")),
        global_helper_configured: false,
        recommended_helper: Some(crate::winuxcmd::ResolvedNiugitCredentialHelper::HostGcm {
            value,
        }),
    };
    let (tone, row) = niugit_credential_row(&facts, Platform::Windows).unwrap();
    assert_eq!(tone, RowTone::Warn);
    assert!(row.contains("#1069/#1112"), "{row}");
    assert!(row.contains(r"winuxcmd\bin\git.exe"), "{row}");
    assert!(row.contains("PowerShell/cmd/IDE"), "{row}");
    assert!(
        row.contains(
            "git config --global credential.helper \"!'C:/Program Files/Git/ucrt64/bin/git-credential-manager.exe'\""
        ),
        "{row}"
    );
}

#[test]
fn niugit_credential_row_recommends_wincred_when_no_host_gcm() {
    let facts = NiugitCredentialFacts {
        bundled_niugit_present: true,
        standalone_git_path: Some(PathBuf::from(r"C:\Niubash\winuxcmd\bin\git.exe")),
        global_helper_configured: false,
        recommended_helper: Some(crate::winuxcmd::ResolvedNiugitCredentialHelper::BundledWincred),
    };
    let (tone, row) = niugit_credential_row(&facts, Platform::Windows).unwrap();
    assert_eq!(tone, RowTone::Warn);
    assert!(row.contains("#1069/#1112"), "{row}");
    assert!(row.contains(r"winuxcmd\bin\git.exe"), "{row}");
    assert!(
        row.contains("git config --global credential.helper wincred"),
        "{row}"
    );
}

/// niubash#1144 §4.5/§8.5: dual-layer rows carry both roots, link
/// health, the invalid-priority warning, and the association hints.
#[test]
fn dual_layer_rows_cover_the_doctor_contract() {
    let rows = dual_layer_rows(
        Some(Path::new(r"C:\Users\a\AppData\Local\Niubash\root")),
        Path::new(r"C:\Program Files\Niubash\winuxcmd"),
        None,
        false,
        Some("sideways"),
        false,
        false,
    );
    let joined = rows.join("\n");
    assert!(joined.contains("machine-wide"), "{joined}");
    assert!(joined.contains("machine links       damaged"), "{joined}");
    assert!(joined.contains("invalid value"), "{joined}");
    assert!(
        joined.contains("hint: run 'niu associate' to add Niubash to your Open-with menu"),
        "{joined}"
    );
    // Machine empty but user registered: the admin-directed hint.
    let rows = dual_layer_rows(
        Some(Path::new(r"C:\U\root")),
        Path::new(r"C:\M\winuxcmd"),
        Some(r"C:\U\root"),
        true,
        None,
        true,
        false,
    );
    let joined = rows.join("\n");
    assert!(joined.contains("niu associate --scope machine"), "{joined}");
    assert!(!joined.contains("invalid value"), "{joined}");
}
