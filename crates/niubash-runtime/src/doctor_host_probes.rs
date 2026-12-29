#[cfg(windows)]
fn gather_niugit_credential_facts(platform: Platform) -> Option<NiugitCredentialFacts> {
    if !platform.checks_windows_command_layer() {
        return None;
    }
    let root = crate::winuxcmd::find_winuxcmd_root()?;
    if !crate::winuxcmd::has_bundled_niugit(&root) {
        return None;
    }
    let bin_git = root.join("bin").join("git.exe");
    let standalone_git_path = if bin_git.is_file() {
        Some(bin_git)
    } else {
        crate::winuxcmd::bundled_niugit_exe(&root)
    };
    let global_helper_configured = crate::winuxcmd::user_gitconfig_has_credential_helper();
    let recommended_helper = if global_helper_configured {
        None
    } else {
        crate::winuxcmd::resolve_niugit_credential_helper_detail(&root)
    };
    Some(NiugitCredentialFacts {
        bundled_niugit_present: true,
        standalone_git_path,
        global_helper_configured,
        recommended_helper,
    })
}

#[cfg(not(windows))]
fn gather_niugit_credential_facts(_platform: Platform) -> Option<NiugitCredentialFacts> {
    None
}

fn niugit_credential_row(
    facts: &NiugitCredentialFacts,
    platform: Platform,
) -> Option<(RowTone, String)> {
    if !platform.checks_windows_command_layer() || !facts.bundled_niugit_present {
        return None;
    }
    let label = " niu-git credentials ";
    if facts.global_helper_configured {
        return Some((
            RowTone::Ok,
            format!(
                "{label}global credential.helper is configured (works in niu and standalone calls)"
            ),
        ));
    }
    let standalone = facts
        .standalone_git_path
        .as_deref()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| r"winuxcmd\bin\git.exe".to_string());
    let advice = match &facts.recommended_helper {
        Some(crate::winuxcmd::ResolvedNiugitCredentialHelper::HostGcm { value }) => format!(
            "in-session `niu` auto-seeds credentials (#1069/#1112), while standalone `{standalone}` calls from PowerShell/cmd/IDE have no global credential.helper — run `git config --global credential.helper \"{value}\"` or `niu setup --git-credential-helper`"
        ),
        Some(crate::winuxcmd::ResolvedNiugitCredentialHelper::BundledWincred) => format!(
            "in-session `niu` auto-seeds credentials (#1069/#1112), while standalone `{standalone}` calls from PowerShell/cmd/IDE have no global credential.helper — run `git config --global credential.helper wincred` or `niu setup --git-credential-helper`"
        ),
        None => format!(
            "in-session `niu` auto-seeds credentials when a helper exists, while standalone `{standalone}` calls from PowerShell/cmd/IDE have no global credential.helper — install Git Credential Manager or configure `git config --global credential.helper <helper>`"
        ),
    };
    Some((RowTone::Warn, format!("{label}{advice}")))
}

/// Windows OS build number, read from the registry
/// (`HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\CurrentBuildNumber`).
/// `None` when unreadable — callers treat an unknown build as below any
/// floor rather than guessing.
#[cfg(windows)]
fn windows_build_number() -> Option<u32> {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ,
    };

    fn to_wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    const KEY: &str = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion";
    let mut key: HKEY = std::ptr::null_mut();
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            to_wide(KEY).as_ptr(),
            0,
            KEY_READ,
            &mut key,
        )
    };
    if opened != ERROR_SUCCESS {
        return None;
    }
    let mut buf = vec![0u16; 64];
    let mut len = (buf.len() * std::mem::size_of::<u16>()) as u32;
    let mut ty = 0u32;
    let status = unsafe {
        RegQueryValueExW(
            key,
            to_wide("CurrentBuildNumber").as_ptr(),
            std::ptr::null(),
            &mut ty,
            buf.as_mut_ptr() as *mut u8,
            &mut len,
        )
    };
    unsafe {
        RegCloseKey(key);
    }
    if status != ERROR_SUCCESS || ty != REG_SZ {
        return None;
    }
    let chars = (len as usize / 2).min(buf.len());
    let text = String::from_utf16_lossy(&buf[..chars]);
    text.trim_end_matches('\0').trim().parse().ok()
}

#[cfg(not(windows))]
fn windows_build_number() -> Option<u32> {
    None
}

/// What `command -v niu` resolves to on this machine. `None` = nothing
/// on PATH answers to `niu`.
fn find_niu_on_path() -> Option<PathBuf> {
    find_exe_on_path("niu")
}

/// The first PATH entry that carries an executable `name` (`.exe`/
/// `.bat`/`.cmd`/`.com`, plus the extension-less form some POSIX-side
/// PATHs expose). `None` = nothing on PATH answers to `name`.
fn find_exe_on_path(name: &str) -> Option<PathBuf> {
    const EXTS: &[&str] = &[".exe", ".bat", ".cmd", ".com", ""];
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .find_map(|dir| {
            EXTS.iter()
                .map(|ext| dir.join(format!("{name}{ext}")))
                .find(|candidate| candidate.is_file())
        })
}

/// Loose same-file test for the doctor row: canonicalize when possible
/// (resolves case, `\\?\` prefixes and symlinks), else fall back to a
/// case-insensitive textual compare (Windows paths are case-insensitive).
fn same_executable(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let (a, b) = (canon(a), canon(b));
    a.to_string_lossy()
        .eq_ignore_ascii_case(&b.to_string_lossy())
}

/// niubash#495: under MSIX the PATH copy is the AppExecutionAlias stub —
/// `%LOCALAPPDATA%\Microsoft\WindowsApps\niu.exe`, a reparse point that
/// never canonicalizes to the package's real `niu.exe` under
/// `C:\Program Files\WindowsApps`. Both names start this exact package, so
/// the shadow warning must not fire on them.
fn same_packaged_origin(path_niu: &Path) -> bool {
    crate::msix::is_packaged() && crate::msix::is_app_execution_alias_path(path_niu)
}
