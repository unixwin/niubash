//! Install scope: which installer registration owns a Niubash tree
//! (niubash#1144).
//!
//! The Inno Setup installer installs for the current user by default
//! (non-administrative install mode: `%LOCALAPPDATA%\Programs\Niubash`, the
//! uninstall entry and the PATH entries under `HKCU`). An all-users install is
//! an explicit opt-in — the installer's install-mode dialog or `/ALLUSERS` —
//! and runs in administrative install mode: the machine-wide program folder
//! (`C:\Program Files\Niubash` by default), the uninstall entry and the system
//! PATH entries under `HKLM`.
//!
//! Inno records each mode's install directory in that mode's uninstall key
//! (`Inno Setup: App Path` under
//! `Software\Microsoft\Windows\CurrentVersion\Uninstall\<AppId>_is1`), so the
//! registration decides the scope — never a path heuristic. A custom `/DIR`
//! is classified correctly, and a portable archive unpacked somewhere under
//! the machine program folder is not mistaken for an all-users install.
//!
//! Consumers:
//! - self-update re-runs the installer in the scope that owns the running
//!   tree (`/ALLUSERS` or `/CURRENTUSER`, never left to the installer's own
//!   guess) and asks Windows for administrator rights itself for an
//!   all-users tree, so a declined elevation prompt is reported while the
//!   session is still alive instead of after it handed off and exited;
//! - `niu doctor` names the scope and what it means for updating the tree.

use std::path::Path;
#[cfg(windows)]
use std::path::PathBuf;

/// The installer's Inno Setup `AppId`, braces included. Must equal the
/// `AppId` define in `installer/niubash.iss` (which spells the opening brace
/// doubled, Inno's escape); `tests/installer_surface.rs` pins the pair.
pub const INNO_APP_ID: &str = "{7D8B7341-8F4D-4C56-91F0-4AD220D41DB1}";

/// The uninstall-key value in which Inno Setup records the install
/// directory of the registration.
pub const INNO_APP_PATH_VALUE: &str = "Inno Setup: App Path";

/// The uninstall key Inno Setup writes for [`INNO_APP_ID`], relative to the
/// registration root (`HKLM` for an all-users install, `HKCU` for a
/// per-user one).
pub fn inno_uninstall_subkey() -> String {
    format!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{INNO_APP_ID}_is1")
}

/// `ERROR_CANCELLED`: what [`launch_detached`] reports when the user
/// declines the elevation prompt (or no prompt could be shown).
pub const ERROR_CANCELLED: i32 = 1223;

/// Which installer registration owns an installation tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallScope {
    /// Installed for all users (administrative install mode; `HKLM`
    /// registration). The tree is administrator-owned, so replacing it —
    /// self-update included — needs administrator rights.
    AllUsers,
    /// Installed for the current user (non-administrative install mode;
    /// `HKCU` registration) — the default.
    CurrentUser,
    /// Not the directory either registration names: a portable archive, a
    /// package-manager layout (Scoop, MSIX), or a development build.
    Unregistered,
}

impl InstallScope {
    /// The scope of the installation tree at `root`, read from this
    /// machine's installer registrations.
    pub fn of(root: &Path) -> Self {
        classify(root, &InnoRegistrations::read())
    }

    /// The Inno Setup command-line switch that runs the installer in this
    /// scope's install mode. An unregistered tree updates the way it always
    /// did (non-administrative mode, the `PrivilegesRequired=lowest`
    /// default); naming the switch explicitly keeps the installer from
    /// adopting an unrelated all-users registration
    /// (`UsePreviousPrivileges`) or asking with its install-mode dialog.
    pub fn installer_switch(self) -> &'static str {
        match self {
            InstallScope::AllUsers => "/ALLUSERS",
            InstallScope::CurrentUser | InstallScope::Unregistered => "/CURRENTUSER",
        }
    }

    /// Whether running the installer for this scope needs administrator
    /// rights.
    pub fn requires_elevation(self) -> bool {
        matches!(self, InstallScope::AllUsers)
    }

    /// Human-readable scope name for messages and the doctor.
    pub fn label(self) -> &'static str {
        match self {
            InstallScope::AllUsers => "all users",
            InstallScope::CurrentUser => "current user",
            InstallScope::Unregistered => "unregistered",
        }
    }
}

/// The install directories the two installer registrations name, when
/// present.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InnoRegistrations {
    /// `HKLM` registration (administrative install mode).
    pub all_users: Option<std::path::PathBuf>,
    /// `HKCU` registration (non-administrative install mode).
    pub current_user: Option<std::path::PathBuf>,
}

impl InnoRegistrations {
    /// Read both registrations from the registry. Off Windows there is no
    /// installer, so both are absent.
    pub fn read() -> Self {
        #[cfg(windows)]
        {
            InnoRegistrations {
                all_users: read_inno_app_path(RegistrationRoot::Machine),
                current_user: read_inno_app_path(RegistrationRoot::User),
            }
        }
        #[cfg(not(windows))]
        {
            InnoRegistrations::default()
        }
    }
}

/// Classify the tree at `root` against `registrations`. The all-users
/// registration is checked first: should both ever name the same directory,
/// that tree is administrator-owned and only an elevated, all-users run can
/// replace it.
pub fn classify(root: &Path, registrations: &InnoRegistrations) -> InstallScope {
    if registrations
        .all_users
        .as_deref()
        .is_some_and(|dir| same_install_dir(dir, root))
    {
        return InstallScope::AllUsers;
    }
    if registrations
        .current_user
        .as_deref()
        .is_some_and(|dir| same_install_dir(dir, root))
    {
        return InstallScope::CurrentUser;
    }
    InstallScope::Unregistered
}

/// Whether two spellings name the same install directory, with Windows path
/// semantics: case-insensitive, either separator, trailing separators and
/// the `\\?\` verbatim prefix ignored. When the spellings differ, both are
/// canonicalized (8.3 short names, junctions, `..`) and compared again, so a
/// shell launched through a short or linked path still matches the long
/// path the installer recorded.
pub fn same_install_dir(a: &Path, b: &Path) -> bool {
    if comparable_dir(a) == comparable_dir(b) {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => comparable_dir(&a) == comparable_dir(&b),
        _ => false,
    }
}

/// Whether `path` is `dir` itself or lies below it, with the same Windows
/// path semantics as [`same_install_dir`] (spelling only, no filesystem
/// access).
pub fn path_is_within(path: &Path, dir: &Path) -> bool {
    let path = comparable_dir(path);
    let dir = comparable_dir(dir);
    !dir.is_empty() && (path == dir || path.starts_with(&format!("{dir}\\")))
}

fn comparable_dir(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('/', "\\");
    let raw = if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        raw
    };
    raw.trim_end_matches('\\').to_lowercase()
}

/// Whether this process runs with an elevated (administrator) token.
/// `false` off Windows and whenever the token cannot be queried.
pub fn process_is_elevated() -> bool {
    #[cfg(windows)]
    {
        process_is_elevated_win32()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
fn process_is_elevated_win32() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: GetCurrentProcess returns a pseudo-handle that needs no
    // close; `token` is a live out-parameter.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return false;
    }
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut returned = 0_u32;
    // SAFETY: `token` was opened with TOKEN_QUERY above; the buffer is a
    // live TOKEN_ELEVATION of exactly the size passed.
    let queried = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
    };
    // SAFETY: `token` is an open handle owned by this function.
    unsafe { CloseHandle(token) };
    queried != 0 && elevation.TokenIsElevated != 0
}

/// How [`launch_detached`] starts a program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchElevation {
    /// Run with this process's own token (the shell `open` verb).
    Inherit,
    /// Ask Windows for administrator rights (the `runas` verb): a consent
    /// prompt for an administrator, a credentials prompt for a standard
    /// user. A declined prompt fails with [`ERROR_CANCELLED`].
    RequestAdministrator,
}

/// Start `program` with `parameters` and return without waiting for it.
///
/// Errors carry the Win32 code: a declined elevation prompt is
/// `raw_os_error() == Some(ERROR_CANCELLED)`. The call itself returns only
/// after the launch settled (`SEE_MASK_NOASYNC`), which is what a caller
/// about to exit needs; error dialogs are suppressed so failures come back
/// as values (`SEE_MASK_FLAG_NO_UI`).
#[cfg(windows)]
pub fn launch_detached(
    program: &Path,
    parameters: &str,
    elevation: LaunchElevation,
) -> std::io::Result<()> {
    use windows_sys::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let verb = to_wide(match elevation {
        LaunchElevation::Inherit => "open",
        LaunchElevation::RequestAdministrator => "runas",
    });
    let file = to_wide(&program.to_string_lossy());
    let parameters = to_wide(parameters);
    // SAFETY: SHELLEXECUTEINFOW is a plain C struct for which all-zero is
    // the documented "unused" state of every optional field.
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = parameters.as_ptr();
    info.nShow = SW_SHOWNORMAL;
    // SAFETY: every string the struct points at is NUL-terminated and
    // outlives the call; `info.cbSize` matches the struct handed over.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Off Windows there is no shell-execute channel to launch through.
#[cfg(not(windows))]
pub fn launch_detached(
    _program: &Path,
    _parameters: &str,
    _elevation: LaunchElevation,
) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "detached shell-execute launches are only available on Windows",
    ))
}

#[cfg(windows)]
#[derive(Debug, Clone, Copy)]
enum RegistrationRoot {
    Machine,
    User,
}

/// The install directory one registration names, or `None` when that
/// registration does not exist (or carries no usable string).
#[cfg(windows)]
fn read_inno_app_path(root: RegistrationRoot) -> Option<PathBuf> {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
        KEY_QUERY_VALUE, KEY_WOW64_64KEY, REG_EXPAND_SZ, REG_SZ,
    };

    let hive = match root {
        RegistrationRoot::Machine => HKEY_LOCAL_MACHINE,
        RegistrationRoot::User => HKEY_CURRENT_USER,
    };
    let subkey = to_wide(&inno_uninstall_subkey());
    let value_name = to_wide(INNO_APP_PATH_VALUE);
    let mut key: HKEY = std::ptr::null_mut();
    // KEY_WOW64_64KEY: the installer runs in 64-bit install mode, so its
    // all-users registration lives in the 64-bit registry view whatever this
    // process's own bitness (the flag is ignored for the shared HKCU tree).
    // SAFETY: `subkey` is NUL-terminated and outlives the call; `key` is a
    // live out-parameter.
    let opened = unsafe {
        RegOpenKeyExW(
            hive,
            subkey.as_ptr(),
            0,
            KEY_QUERY_VALUE | KEY_WOW64_64KEY,
            &mut key,
        )
    };
    if opened != ERROR_SUCCESS {
        return None;
    }

    let mut kind = 0_u32;
    let mut size = 0_u32;
    // SAFETY: sizing call — a null data pointer with a live size
    // out-parameter is the documented probe.
    let probed = unsafe {
        RegQueryValueExW(
            key,
            value_name.as_ptr(),
            std::ptr::null(),
            &mut kind,
            std::ptr::null_mut(),
            &mut size,
        )
    };
    let value = if probed == ERROR_SUCCESS && (kind == REG_SZ || kind == REG_EXPAND_SZ) {
        // One spare unit so a value stored without its terminating NUL
        // still decodes cleanly.
        let mut buffer = vec![0_u16; size as usize / 2 + 1];
        let mut len = (buffer.len() * 2) as u32;
        // SAFETY: `buffer` holds `len` bytes of writable memory.
        let read = unsafe {
            RegQueryValueExW(
                key,
                value_name.as_ptr(),
                std::ptr::null(),
                &mut kind,
                buffer.as_mut_ptr().cast(),
                &mut len,
            )
        };
        if read == ERROR_SUCCESS {
            buffer.truncate(len as usize / 2);
            Some(wide_to_string(&buffer))
        } else {
            None
        }
    } else {
        None
    };
    // SAFETY: `key` was opened above and is closed exactly once.
    unsafe { RegCloseKey(key) };

    value
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
        .map(PathBuf::from)
}

#[cfg(windows)]
pub(crate) fn to_wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn wide_to_string(buffer: &[u16]) -> String {
    let end = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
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
