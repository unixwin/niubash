/// The user's answer to the niu-git question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NiuGitChoice {
    Skip,
    #[cfg(windows)]
    Install,
    NeverShow,
}

// --- niu-git ask: Windows-only at compile time (niu-git is Windows-native
// git; on other platforms native git already exists). niu installs nothing
// itself (download retraction 2026-10-04): the Install pick prints the
// package-manager recommendation — wpm first on Windows (owner correction
// 2026-10-03: wpm is the first-class command-layer tool installer; niu-git
// ships in its index), plus the upstream releases page. Red lines
// unchanged: offered at most once per lasting answer, never
// auto-installed, cfg(windows) only.
#[cfg(windows)]
fn ask_niu_git(
    io: &mut WizardIo,
    t: &Lang,
    home: &std::path::Path,
    probe: &EnvProbe,
) -> Option<NiuGitChoice> {
    let mut niu_git = NiuGitChoice::Skip;
    if read_niu_git_answer(home).is_none() {
        // niubash#230 follow-up: the release bundle may already carry
        // niu-git (opt\niugit). Never re-offer installing what is already
        // there — record the fact so the question stays silent on re-runs.
        if probe.bundled.contains(&"niugit") {
            write_niu_git_answer(home, "installed");
            return Some(NiuGitChoice::Skip);
        }
        let options = [
            format!(
                "{}  {}",
                pad_display(t.tr("Skip"), 14),
                t.tr("default — nothing is installed")
            ),
            format!(
                "{}  {}",
                pad_display(t.tr("Install"), 14),
                NIUGIT_WPM_COMMAND
            ),
            format!(
                "{}  {}",
                pad_display(t.tr("Don't ask again"), 14),
                t.tr("remember this and stop offering")
            ),
        ];
        let option_refs: Vec<&str> = options.iter().map(String::as_str).collect();
        let note = if probe.on_path("git") {
            t.tr("  │  a separate GPLv2 project; your current git keeps working either way")
        } else {
            t.tr("  │  a separate GPLv2 project — native Windows git without MSYS")
        };
        let idx = io.choice(
            t.tr("  🧩  niu-git — Windows-native git experience?"),
            0,
            &option_refs,
            note,
        )?;
        niu_git = match idx {
            1 => NiuGitChoice::Install,
            2 => NiuGitChoice::NeverShow,
            _ => NiuGitChoice::Skip,
        };
    }
    Some(niu_git)
}

#[cfg(not(windows))]
fn ask_niu_git(
    _io: &mut WizardIo,
    _t: &Lang,
    _home: &std::path::Path,
    _probe: &EnvProbe,
) -> Option<NiuGitChoice> {
    Some(NiuGitChoice::Skip)
}

/// The user's opt-in answer for standalone `niu-git` global `credential.helper`
/// (Scheme A). Never overwrites an existing unscoped global `credential.helper`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum NiugitCredentialChoice {
    NotApplicable,
    #[cfg_attr(not(windows), allow(dead_code))]
    AlreadyConfigured,
    #[cfg_attr(not(windows), allow(dead_code))]
    Skip,
    #[cfg_attr(not(windows), allow(dead_code))]
    Configure(crate::winuxcmd::ResolvedNiugitCredentialHelper),
}

#[cfg(any(windows, test))]
fn ask_niugit_credential_helper_with(
    io: &mut WizardIo,
    t: &Lang,
    bundled_niugit: bool,
    already_configured: bool,
    global_disabled: bool,
    resolved: Option<crate::winuxcmd::ResolvedNiugitCredentialHelper>,
) -> Option<NiugitCredentialChoice> {
    if !bundled_niugit {
        return Some(NiugitCredentialChoice::NotApplicable);
    }
    if already_configured {
        return Some(NiugitCredentialChoice::AlreadyConfigured);
    }
    if global_disabled {
        return Some(NiugitCredentialChoice::NotApplicable);
    }
    let Some(resolved) = resolved else {
        return Some(NiugitCredentialChoice::NotApplicable);
    };
    let options = [
        format!(
            "{}  {}",
            pad_display(t.tr("Skip"), 14),
            t.tr("default — leave ~/.gitconfig untouched")
        ),
        format!(
            "{}  git config --global credential.helper {}",
            pad_display(t.tr("Configure"), 14),
            resolved.config_value()
        ),
    ];
    let option_refs: Vec<&str> = options.iter().map(String::as_str).collect();
    let idx = io.choice(
        t.tr("  \u{1f510}  Configure global git credential.helper for standalone niu-git?"),
        0,
        &option_refs,
        t.tr("  \u{2502}  in-session niu auto-seeds credentials; standalone winuxcmd\\bin\\git.exe calls from PowerShell/cmd/IDE need a global helper"),
    )?;
    if idx == 1 {
        Some(NiugitCredentialChoice::Configure(resolved))
    } else {
        Some(NiugitCredentialChoice::Skip)
    }
}

#[cfg(windows)]
fn ask_niugit_credential_helper(io: &mut WizardIo, t: &Lang) -> Option<NiugitCredentialChoice> {
    let Some(root) = crate::winuxcmd::find_winuxcmd_root() else {
        return Some(NiugitCredentialChoice::NotApplicable);
    };
    let bundled = crate::winuxcmd::has_bundled_niugit(&root);
    let already_configured = crate::winuxcmd::user_gitconfig_has_credential_helper();
    let global_disabled = crate::winuxcmd::git_config_global_disabled();
    let resolved = if bundled && !already_configured && !global_disabled {
        crate::winuxcmd::resolve_niugit_credential_helper_detail(&root)
    } else {
        None
    };
    ask_niugit_credential_helper_with(
        io,
        t,
        bundled,
        already_configured,
        global_disabled,
        resolved,
    )
}

#[cfg(not(windows))]
fn ask_niugit_credential_helper(_io: &mut WizardIo, _t: &Lang) -> Option<NiugitCredentialChoice> {
    Some(NiugitCredentialChoice::NotApplicable)
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, PartialEq, Eq)]
enum GitCredentialWriteOutcome {
    Configured(String),
    SkippedExisting,
    // Only the Windows writer (`write_global_git_credential_helper`) can
    // answer this; the platform-neutral gitconfig unit tests never do, so
    // an unconditional variant is dead code in every non-Windows test
    // build — which `-D warnings` turned into a compile failure that kept
    // the whole unix lib suite from running in CI (niubash#955).
    #[cfg(windows)]
    SkippedDisabledGlobalConfig,
}

#[cfg(windows)]
fn primary_user_gitconfig_path() -> PathBuf {
    if let Ok(global) = std::env::var("GIT_CONFIG_GLOBAL") {
        let trimmed = global.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    setup_home_dir().join(".gitconfig")
}

#[cfg(any(windows, test))]
fn append_credential_helper_to_gitconfig_path(
    path: &std::path::Path,
    helper: &str,
) -> anyhow::Result<GitCredentialWriteOutcome> {
    let existing = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(err.into()),
    };
    if crate::winuxcmd::gitconfig_has_unscoped_credential_helper(&existing) {
        return Ok(GitCredentialWriteOutcome::SkippedExisting);
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut updated = existing;
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    updated.push_str(&format!("[credential]\n\thelper = {helper}\n"));
    std::fs::write(path, updated)?;
    Ok(GitCredentialWriteOutcome::Configured(helper.to_string()))
}

#[cfg(windows)]
fn run_git_config_global_credential_helper(
    git_exe: &std::path::Path,
    helper: &str,
) -> std::io::Result<std::process::Output> {
    crate::console_guard::suppressed_command(git_exe)
        .args(["config", "--global", "credential.helper", helper])
        .env_remove("GIT_CONFIG_COUNT")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .output()
}

#[cfg(windows)]
fn write_global_git_credential_helper(
    root: &std::path::Path,
    helper: &str,
) -> anyhow::Result<GitCredentialWriteOutcome> {
    if crate::winuxcmd::user_gitconfig_has_credential_helper() {
        return Ok(GitCredentialWriteOutcome::SkippedExisting);
    }
    if crate::winuxcmd::git_config_global_disabled() {
        return Ok(GitCredentialWriteOutcome::SkippedDisabledGlobalConfig);
    }

    let mut candidates = Vec::new();
    if let Some(bundled) = crate::winuxcmd::bundled_niugit_exe(root) {
        candidates.push(bundled);
    }
    if let Some(on_path) = crate::winuxcmd::find_file_in_path_dirs("git.exe") {
        if !candidates.contains(&on_path) {
            candidates.push(on_path);
        }
    }

    for git_exe in candidates {
        match run_git_config_global_credential_helper(&git_exe, helper) {
            Ok(output) if output.status.success() => {
                return Ok(GitCredentialWriteOutcome::Configured(helper.to_string()));
            }
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let msg = stderr.trim();
                anyhow::bail!(
                    "git config --global credential.helper failed (status {}){}",
                    output.status,
                    if msg.is_empty() {
                        String::new()
                    } else {
                        format!(": {msg}")
                    }
                );
            }
            Err(_) => {
                // Non-executable stub or unlaunchable candidate; try next candidate or fallback.
                continue;
            }
        }
    }

    let target = primary_user_gitconfig_path();
    append_credential_helper_to_gitconfig_path(&target, helper)
}

#[cfg(windows)]
fn apply_resolved_niugit_credential_helper(
    resolved: &crate::winuxcmd::ResolvedNiugitCredentialHelper,
    lang: Lang,
) -> anyhow::Result<Option<String>> {
    let Some(root) = crate::winuxcmd::find_winuxcmd_root() else {
        println!(
            "  \u{2139}\u{fe0f}  {}",
            lang.tr("Skipped global git credential.helper — bundled niu-git was not found.")
        );
        return Ok(None);
    };
    match write_global_git_credential_helper(&root, resolved.config_value())? {
        GitCredentialWriteOutcome::Configured(value) => {
            println!(
                "  \u{2705}  {}",
                fill(
                    lang.tr("Configured global git credential.helper = {}"),
                    &[&value]
                )
            );
            Ok(Some(value))
        }
        GitCredentialWriteOutcome::SkippedExisting => {
            println!(
                "  \u{2705}  {}",
                lang.tr(
                    "Skipped global git credential.helper — already configured (kept untouched)."
                )
            );
            Ok(None)
        }
        GitCredentialWriteOutcome::SkippedDisabledGlobalConfig => {
            println!(
                "  \u{2139}\u{fe0f}  {}",
                lang.tr("Skipped global git credential.helper — GIT_CONFIG_GLOBAL disables global gitconfig.")
            );
            Ok(None)
        }
    }
}

/// Opt-in non-interactive global `credential.helper` wiring for standalone
/// `niu-git` (`niu setup --git-credential-helper`, Scheme A).
/// Never overwrites an existing unscoped global `credential.helper`.
pub fn apply_git_credential_helper() -> anyhow::Result<()> {
    let lang = Lang::detect();
    #[cfg(windows)]
    {
        let Some(root) = crate::winuxcmd::find_winuxcmd_root()
            .filter(|root| crate::winuxcmd::has_bundled_niugit(root))
        else {
            println!(
                "  \u{2139}\u{fe0f}  {}",
                lang.tr("Skipped global git credential.helper — bundled niu-git was not found.")
            );
            return Ok(());
        };
        if crate::winuxcmd::user_gitconfig_has_credential_helper() {
            println!(
                "  \u{2705}  {}",
                lang.tr(
                    "Skipped global git credential.helper — already configured (kept untouched)."
                )
            );
            return Ok(());
        }
        if crate::winuxcmd::git_config_global_disabled() {
            println!(
                "  \u{2139}\u{fe0f}  {}",
                lang.tr("Skipped global git credential.helper — GIT_CONFIG_GLOBAL disables global gitconfig.")
            );
            return Ok(());
        }
        let Some(resolved) = crate::winuxcmd::resolve_niugit_credential_helper_detail(&root) else {
            println!(
                "  \u{26a0}\u{fe0f}  {}",
                lang.tr("Skipped global git credential.helper — neither host Git Credential Manager nor bundled wincred was found.")
            );
            return Ok(());
        };
        let _ = apply_resolved_niugit_credential_helper(&resolved, lang)?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        println!(
            "  \u{2139}\u{fe0f}  {}",
            lang.tr("Skipped global git credential.helper — Windows-only niu-git setting.")
        );
        Ok(())
    }
}
