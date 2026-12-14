//! Dual-layer runtime layout for per-machine (all-users) installs
//! (niubash#1144, captain-final design §2.2/§4).
//!
//! A per-machine install has two layers: the machine layer
//! (`<install_root>\winuxcmd`, administrator-owned, read-only for ordinary
//! sessions) and a per-user layer (`%LOCALAPPDATA%\Niubash\root`, owned by
//! the invoking user). Per-user installs, Portable, Scoop and MSIX keep a
//! single root and never enter these paths — every consumer gates on
//! [`crate::install_scope::InstallScope::AllUsers`].

use std::path::{Path, PathBuf};

/// Directories created under a fresh user root, relative to it: the shell
/// skeleton plus the wpm layer layout of design §2.2 (`bin\`, `usr\bin\`,
/// `usr\local\bin\`, `opt\`, `.wpm\…`, `etc\`, `var\`, `dev\shm\`).
pub const USER_ROOT_SKELETON: [&str; 11] = [
    "bin",
    "usr/bin",
    "usr/local/bin",
    "opt",
    ".wpm/receipts",
    ".wpm/indexes",
    "etc",
    "var",
    "dev",
    "dev/shm",
    ".wpm",
];

/// The fixed per-user layer root: `%LOCALAPPDATA%\Niubash\root`. It never
/// follows an installer's `/DIR` (design §2.2).
pub fn user_root_from(local_app_data: &Path) -> PathBuf {
    local_app_data.join("Niubash").join("root")
}

/// The current user's layer root, when a local-app-data directory exists.
pub fn user_root() -> Option<PathBuf> {
    dirs::data_local_dir().map(|dir| user_root_from(&dir))
}

/// The machine layer root for an install root (`{app}`).
pub fn machine_root(install_root: &Path) -> PathBuf {
    install_root.join("winuxcmd")
}

/// Create the user root with its full skeleton, lazily, on first need
/// (design §4.1.3). Idempotent; an already-provisioned root is untouched.
pub fn ensure_user_root(root: &Path) -> std::io::Result<()> {
    for relative in USER_ROOT_SKELETON {
        let dir = root.join(relative);
        if !dir.is_dir() {
            std::fs::create_dir_all(&dir)?;
        }
    }
    Ok(())
}

/// `WPM_SCOPE_PRIORITY` (design §4.3): which layer wins command resolution
/// inside a `niu` session. It changes resolution order only — never disk
/// contents or `wpm installed` output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopePriority {
    User,
    Machine,
}

impl ScopePriority {
    /// Parse the environment value. `None` value means the default (user
    /// first). An unrecognised value yields `Err(text)` so callers can
    /// flag it (doctor) while falling back to the default.
    pub fn parse(value: Option<&str>) -> Result<Self, Option<String>> {
        match value {
            None => Ok(Self::User),
            Some(raw) if raw.eq_ignore_ascii_case("user") => Ok(Self::User),
            Some(raw) if raw.eq_ignore_ascii_case("machine") => Ok(Self::Machine),
            Some(raw) => Err(Some(raw.to_string())),
        }
    }
}

/// The two PATH blocks a dual-layer session injects, in design §4.3
/// order: the user block first, then the machine block (which ends with
/// the install root itself). `ScopePriority::Machine` swaps the blocks.
pub fn session_path_blocks(
    user_root: &Path,
    machine_root: &Path,
    install_root: &Path,
    priority: ScopePriority,
) -> Vec<PathBuf> {
    let user_block = vec![
        user_root.join("usr").join("local").join("bin"),
        user_root.join("usr").join("bin"),
        user_root.join("bin"),
    ];
    let machine_block = vec![
        machine_root.join("usr").join("local").join("bin"),
        machine_root.join("usr").join("bin"),
        machine_root.join("bin"),
        install_root.to_path_buf(),
    ];
    match priority {
        ScopePriority::User => [user_block, machine_block].concat(),
        ScopePriority::Machine => [machine_block, user_block].concat(),
    }
}

/// One shared `/etc` read resolution (design §4.4, ruling D7): the user
/// layer's `etc\<file>` wins; the machine layer's is the per-file
/// fallback. No merging. Returns `None` when neither layer has the file.
pub fn resolve_etc_file(user_root: &Path, machine_root: &Path, file_name: &str) -> Option<PathBuf> {
    let user_candidate = user_root.join("etc").join(file_name);
    if user_candidate.exists() {
        return Some(user_candidate);
    }
    let machine_candidate = machine_root.join("etc").join(file_name);
    if machine_candidate.exists() {
        return Some(machine_candidate);
    }
    None
}

/// Whether a non-elevated process in an all-users install may attempt
/// bundled-winuxcmd activation against the machine root (design §4.1.2):
/// never. The installer built the machine links; a non-elevated rebuild
/// can only fail against the administrator-owned tree. Packaged (MSIX)
/// installs are exempt — their link family lives in the writable
/// per-package root, not the machine tree.
pub fn machine_activation_blocked(
    scope: crate::install_scope::InstallScope,
    process_elevated: bool,
    packaged: bool,
) -> bool {
    scope == crate::install_scope::InstallScope::AllUsers && !process_elevated && !packaged
}

/// Exact-entry PATH editing for `niu path --add-user-bin` /
/// `--remove-user-bin` (design §4.3): same semantics as the installer's
/// verified helpers — case-insensitive, separator- and quote-tolerant,
/// every other entry preserved byte for byte.
pub fn path_entry_present(path_value: &str, dir: &str) -> bool {
    path_value
        .split(';')
        .any(|entry| same_path_entry(entry, dir))
}

pub fn path_with_entry_appended(path_value: &str, dir: &str) -> String {
    if path_entry_present(path_value, dir) {
        return path_value.to_string();
    }
    if path_value.is_empty() {
        return dir.to_string();
    }
    if path_value.ends_with(';') {
        format!("{path_value}{dir}")
    } else {
        format!("{path_value};{dir}")
    }
}

pub fn path_without_entry(path_value: &str, dir: &str) -> String {
    path_value
        .split(';')
        .filter(|entry| !same_path_entry(entry, dir))
        .collect::<Vec<_>>()
        .join(";")
}

fn same_path_entry(entry: &str, dir: &str) -> bool {
    comparable_entry(entry) == comparable_entry(dir)
}

fn comparable_entry(value: &str) -> String {
    value
        .trim()
        .trim_matches('"')
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

#[cfg(windows)]
mod win_user_path {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
        HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_EXPAND_SZ, REG_OPTION_NON_VOLATILE,
        REG_SZ,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
    };

    const ENVIRONMENT_KEY: &str = "Environment";
    const PATH_VALUE: &str = "Path";

    fn to_wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Tri-state read of the user PATH: `Ok(Some(_))` when a value was
    /// read, `Ok(None)` when the key or value is genuinely absent, and
    /// `Err(_)` when the read failed. Callers must not write on `Err`:
    /// treating a failed read as an empty PATH would replace every
    /// existing entry on the subsequent write.
    pub(super) fn read_user_path() -> anyhow::Result<Option<String>> {
        let subkey = to_wide(ENVIRONMENT_KEY);
        let name = to_wide(PATH_VALUE);
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: both strings are NUL-terminated and outlive the call.
        let opened = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_QUERY_VALUE,
                &mut key,
            )
        };
        if opened == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if opened != ERROR_SUCCESS {
            anyhow::bail!("opening HKCU\\Environment failed with code {opened}");
        }
        let value = read_path_value(key, &name);
        // SAFETY: `key` was opened above and is closed exactly once.
        unsafe { RegCloseKey(key) };
        value
    }

    fn read_path_value(key: HKEY, name: &[u16]) -> anyhow::Result<Option<String>> {
        // The value can grow between the sizing probe and the read when
        // another editor writes concurrently; the read then reports
        // ERROR_MORE_DATA. Re-probe and retry instead of failing, and
        // never let a failed read masquerade as an absent value.
        for _ in 0..4 {
            let mut kind = 0_u32;
            let mut size = 0_u32;
            // SAFETY: sizing probe with a null data pointer, per the API.
            let probed = unsafe {
                RegQueryValueExW(
                    key,
                    name.as_ptr(),
                    std::ptr::null(),
                    &mut kind,
                    std::ptr::null_mut(),
                    &mut size,
                )
            };
            if probed == ERROR_FILE_NOT_FOUND {
                return Ok(None);
            }
            if probed != ERROR_SUCCESS {
                anyhow::bail!("probing HKCU\\Environment\\Path failed with code {probed}");
            }
            if kind != REG_SZ && kind != REG_EXPAND_SZ {
                anyhow::bail!("HKCU\\Environment\\Path has unexpected type {kind}");
            }
            let mut buffer = vec![0_u16; size as usize / 2 + 1];
            let mut len = (buffer.len() * 2) as u32;
            // SAFETY: `buffer` holds `len` writable bytes.
            let read = unsafe {
                RegQueryValueExW(
                    key,
                    name.as_ptr(),
                    std::ptr::null(),
                    &mut kind,
                    buffer.as_mut_ptr().cast(),
                    &mut len,
                )
            };
            if read == ERROR_SUCCESS {
                buffer.truncate(len as usize / 2);
                let end = buffer.iter().position(|&u| u == 0).unwrap_or(buffer.len());
                return Ok(Some(String::from_utf16_lossy(&buffer[..end])));
            }
            if read != ERROR_MORE_DATA {
                anyhow::bail!("reading HKCU\\Environment\\Path failed with code {read}");
            }
        }
        anyhow::bail!("HKCU\\Environment\\Path kept growing while being read")
    }

    /// Broadcast `WM_SETTINGCHANGE` for `Environment` so Explorer and
    /// shells launched afterwards pick up the PATH just written — the
    /// same broadcast the installer performs after its PATH writes.
    /// Already-running shells are unaffected, as with any PATH change.
    pub(super) fn notify_environment_changed() {
        let environment = to_wide("Environment");
        // SAFETY: `environment` is NUL-terminated and outlives the call;
        // the timeout keeps a hung listener from blocking the command.
        unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                environment.as_ptr() as windows_sys::Win32::Foundation::LPARAM,
                SMTO_ABORTIFHUNG,
                5000,
                std::ptr::null_mut(),
            );
        }
    }

    pub(super) fn write_user_path(value: &str) -> anyhow::Result<()> {
        let subkey = to_wide(ENVIRONMENT_KEY);
        let name = to_wide(PATH_VALUE);
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: both strings are NUL-terminated and outlive the call.
        let created = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                std::ptr::null(),
                &mut key,
                std::ptr::null_mut(),
            )
        };
        if created != ERROR_SUCCESS {
            anyhow::bail!("opening HKCU\\Environment failed with code {created}");
        }
        let data = to_wide(value);
        // REG_EXPAND_SZ matches the value type the installer writes, so
        // any `%VAR%` entries other tools placed there keep expanding.
        // SAFETY: `data` holds exactly the byte count passed.
        let status = unsafe {
            RegSetValueExW(
                key,
                name.as_ptr(),
                0,
                REG_EXPAND_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        };
        // SAFETY: `key` was created above and is closed exactly once.
        unsafe { RegCloseKey(key) };
        if status != ERROR_SUCCESS {
            anyhow::bail!("writing HKCU\\Environment\\Path failed with code {status}");
        }
        Ok(())
    }
}

/// `niu path --add-user-bin` (design §4.3): append this user's
/// `<user_root>\bin` to their own `HKCU\Environment\Path`, exact-entry
/// idempotent. Returns the directory that was (or already is) registered.
#[cfg(windows)]
pub fn add_user_bin_to_user_path() -> anyhow::Result<PathBuf> {
    let bin = user_root()
        .ok_or_else(|| anyhow::anyhow!("no local application-data directory"))?
        .join("bin");
    // A failed read aborts before any write: the `?` here is what
    // keeps a transient registry error from replacing the whole user
    // PATH with just this install's bin dir.
    let current = win_user_path::read_user_path()?.unwrap_or_default();
    let updated = path_with_entry_appended(&current, &bin.to_string_lossy());
    if updated != current {
        win_user_path::write_user_path(&updated)?;
        win_user_path::notify_environment_changed();
    }
    Ok(bin)
}

#[cfg(not(windows))]
pub fn add_user_bin_to_user_path() -> anyhow::Result<PathBuf> {
    anyhow::bail!("`niu path` is only supported on Windows")
}

/// `niu path --remove-user-bin`: the exact inverse of the opt-in above.
#[cfg(windows)]
pub fn remove_user_bin_from_user_path() -> anyhow::Result<PathBuf> {
    let bin = user_root()
        .ok_or_else(|| anyhow::anyhow!("no local application-data directory"))?
        .join("bin");
    let current = win_user_path::read_user_path()?.unwrap_or_default();
    let updated = path_without_entry(&current, &bin.to_string_lossy());
    if updated != current {
        win_user_path::write_user_path(&updated)?;
        win_user_path::notify_environment_changed();
    }
    Ok(bin)
}

#[cfg(not(windows))]
pub fn remove_user_bin_from_user_path() -> anyhow::Result<PathBuf> {
    anyhow::bail!("`niu path` is only supported on Windows")
}

/// §8.5 first-run offer: on an interactive first start of a per-machine
/// install where neither scope has an association, offer (default No)
/// to run plain user-scope `niu associate`. No silent registry writes,
/// and callers gate this to interactive first runs only.
#[cfg(windows)]
pub fn maybe_offer_user_association() {
    use std::io::Write;
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let install_root = crate::associate::install_root_for_exe(&exe);
    if !association_hint_needed(
        crate::install_scope::InstallScope::of(&install_root),
        crate::associate::status_current_exe_scoped(crate::associate::AssociationScope::Machine)
            .map(|s| s.this_install_registered)
            .unwrap_or(false),
        crate::associate::status_current_exe_scoped(crate::associate::AssociationScope::User)
            .map(|s| s.this_install_registered)
            .unwrap_or(false),
        association_offer_shown(),
    ) {
        return;
    }
    eprint!("Add Niubash to your Open-with menu for .sh and .bash files? [y/N] ");
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    if std::io::stdin().read_line(&mut answer).is_ok() {
        // The offer has been seen: record it so a declined offer is not
        // repeated on every launch. An accepted offer also retires the
        // hint on its own (the user scope becomes registered).
        record_association_offer_shown();
        if matches!(answer.trim(), "y" | "Y" | "yes" | "YES") {
            match crate::associate::register_current_exe(false) {
                Ok(_) => println!("Registered Niubash for .sh and .bash (user scope)."),
                Err(err) => eprintln!("niu: associate failed: {err}"),
            }
        }
    }
}

/// Per-user marker recording that the §8.5 association offer has been
/// shown. Deliberately separate from the setup wizard's state: writing
/// it neither marks setup complete nor creates an rc file.
#[cfg(windows)]
fn association_offer_marker_path() -> Option<PathBuf> {
    dirs::home_dir().map(|home| home.join(".niubash").join("association-offer-shown"))
}

#[cfg(windows)]
fn association_offer_shown() -> bool {
    association_offer_marker_path().is_some_and(|path| path.is_file())
}

#[cfg(windows)]
fn record_association_offer_shown() {
    if let Some(marker) = association_offer_marker_path() {
        if let Some(parent) = marker.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(marker, "");
    }
}

#[cfg(not(windows))]
pub fn maybe_offer_user_association() {}

/// The §8.5 defensive-net condition, pure form: a per-machine install
/// whose machine scope has no association for this install and whose
/// invoking user has no user-scope association either — and the offer
/// has not already been shown to this user.
pub fn association_hint_needed(
    scope: crate::install_scope::InstallScope,
    machine_registered: bool,
    user_registered: bool,
    offer_already_shown: bool,
) -> bool {
    scope == crate::install_scope::InstallScope::AllUsers
        && !machine_registered
        && !user_registered
        && !offer_already_shown
}

#[cfg(test)]
mod tests {
    use super::*;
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
