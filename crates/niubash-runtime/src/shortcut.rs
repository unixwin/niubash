//! Desktop / Start-menu shortcut generation (niubash#211, revised by
//! niubash#1144 §7.1).
//!
//! Exactly one shortcut form ships: target `{app}\niu.exe`, no
//! arguments, start-in the literal `%USERPROFILE%`, the bundled `.ico`.
//! The Windows-Terminal rewrite form is deleted: WT is not universal,
//! the OS "default terminal application" delegation already opens a
//! direct `niu.exe` shortcut inside WT when the user configures it,
//! in-place rewriting breaks taskbar/start pins, and a rewritten link
//! cannot work for the other users of a per-machine install. The WT
//! *profile* is delivered separately, as a fragment
//! (`windows_terminal::install_niubash_fragment`).
//!
//! The `.lnk` files are written through the shell link COM object. The
//! windows-sys 0.59 surface carries COM free functions but no interface
//! definitions, so [`IShellLinkWVtbl`] / [`IPersistFileVtbl`] below declare
//! the two vtables this module drives, in exact SDK declaration order
//! (shobjidl_core.h / objidl.h). The round-trip integration test
//! (`tests/wt_shortcut_roundtrip.rs`) writes and reads links back through
//! these vtables, so an ordering mistake fails loudly instead of corrupting
//! launches.

#[cfg(windows)]
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// The link file name inside the desktop / Start-menu group directories.
/// Must match the installer's `[Icons]` entry (`Name: "...\Niubash"`), so a
/// post-install rewrite replaces the same file Inno logged for uninstall.
pub const LNK_FILE_NAME: &str = "Niubash.lnk";

/// Everything a `.lnk` needs, decided once and testable without COM.
/// The single form of design §7.1 — there is no variant to select.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutPlan {
    pub target: PathBuf,
    pub arguments: String,
    /// The literal `%USERPROFILE%` — the shell expands it per account at
    /// launch, so a shared per-machine link starts every user in their
    /// own profile. Never a profile path frozen at generation time.
    pub working_directory: PathBuf,
    pub icon: Option<PathBuf>,
}

impl ShortcutPlan {
    /// The one plan generator: direct `niu.exe`, empty arguments.
    pub fn build(niu_exe: &Path, icon: Option<&Path>, working_directory: &Path) -> ShortcutPlan {
        ShortcutPlan {
            target: niu_exe.to_path_buf(),
            arguments: String::new(),
            working_directory: working_directory.to_path_buf(),
            icon: icon.map(Path::to_path_buf),
        }
    }
}

/// Outcome of one shortcut install pass: which links were (re)written and
/// which were deliberately left alone.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ShortcutInstallSummary {
    pub written: Vec<PathBuf>,
    pub skipped: Vec<PathBuf>,
}

/// Write the desktop and Start-menu links per `plan`.
///
/// `update_only` exists for the installer handoff: it touches only links
/// that already exist (Inno created exactly the icons the user opted into),
/// so the rewrite never grows a desktop icon the desktopicon task declined.
/// A bare run (no installer baseline) passes `false` and creates both.
#[cfg(windows)]
pub fn install_shortcuts(
    plan: &ShortcutPlan,
    desktop_lnk: &Path,
    start_menu_lnk: &Path,
    update_only: bool,
) -> Result<ShortcutInstallSummary> {
    let mut summary = ShortcutInstallSummary::default();
    for lnk in [desktop_lnk, start_menu_lnk] {
        if update_only && !lnk.is_file() {
            summary.skipped.push(lnk.to_path_buf());
            continue;
        }
        if let Some(parent) = lnk.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create {}", parent.display()))?;
        }
        write_shortcut(plan, lnk).with_context(|| format!("write {}", lnk.display()))?;
        summary.written.push(lnk.to_path_buf());
    }
    Ok(summary)
}

/// The default link targets when niu runs outside the installer: the user's
/// desktop plus the `Niubash` Start-menu group (created if missing), both
/// named [`LNK_FILE_NAME`] to line up with the installer's own entries.
#[cfg(windows)]
pub fn default_shortcut_paths() -> Option<(PathBuf, PathBuf)> {
    let desktop = known_folder(&FOLDERID_DESKTOP)?.join(LNK_FILE_NAME);
    let group = known_folder(&FOLDERID_PROGRAMS)?.join("Niubash");
    std::fs::create_dir_all(&group).ok()?;
    Some((desktop, group.join(LNK_FILE_NAME)))
}

#[cfg(windows)]
pub fn plan_for_installation(niu_exe: &Path, icon: Option<&Path>) -> ShortcutPlan {
    ShortcutPlan::build(niu_exe, icon, Path::new("%USERPROFILE%"))
}

#[cfg(windows)]
use windows_sys::core::{GUID, HRESULT, PCWSTR, PWSTR};

#[cfg(windows)]
const FOLDERID_DESKTOP: GUID = GUID::from_u128(0xb4bfcc3a_db2c_424c_b029_7fe99a87c641); // FOLDERID_Desktop
#[cfg(windows)]
const FOLDERID_PROGRAMS: GUID = GUID::from_u128(0xa77f5d77_2e2b_44c3_a6a2_aba601054a51); // FOLDERID_Programs
#[cfg(windows)]
const IID_ISHELLLINKW: GUID = GUID::from_u128(0x000214f9_0000_0000_c000_000000000046);
#[cfg(windows)]
const IID_IPERSISTFILE: GUID = GUID::from_u128(0x0000010b_0000_0000_c000_000000000046);

// ── Raw COM plumbing ────────────────────────────────────────────────────────
//
// windows-sys 0.59 exposes the COM free functions (CoCreateInstance,
// CoInitializeEx, ...) but not interface definitions, so the two vtables the
// shell link path needs are declared here in exact SDK order. Method ORDER
// IS ABI: adding, removing, or reordering a field silently redirects every
// later call — the round-trip test pins the whole set.

#[cfg(windows)]
type IUnknownMethodSelf = *mut std::ffi::c_void;

#[cfg(windows)]
#[repr(C)]
#[allow(non_snake_case)] // COM method names are the ABI's own convention
struct IUnknownVtbl {
    QueryInterface: unsafe extern "system" fn(
        IUnknownMethodSelf,
        *const GUID,
        *mut *mut std::ffi::c_void,
    ) -> HRESULT,
    AddRef: unsafe extern "system" fn(IUnknownMethodSelf) -> u32,
    Release: unsafe extern "system" fn(IUnknownMethodSelf) -> u32,
}

/// `IShellLinkW` vtable, in exact SDK declaration order (shobjidl_core.h;
/// note `SetPath` is the interface's LAST method, after `Resolve` — the
/// common interop listings that show it second are wrong, and that slot
/// silently hits `GetIDList` instead):
/// GetPath, GetIDList, SetIDList, GetDescription, SetDescription,
/// GetWorkingDirectory, SetWorkingDirectory, GetArguments, SetArguments,
/// GetHotkey, SetHotkey, GetShowCmd, SetShowCmd, GetIconLocation,
/// SetIconLocation, SetRelativePath, Resolve, SetPath.
#[cfg(windows)]
#[repr(C)]
#[allow(non_snake_case)] // COM method names are the ABI's own convention
struct IShellLinkWVtbl {
    base: IUnknownVtbl,
    GetPath: unsafe extern "system" fn(
        IUnknownMethodSelf,
        PWSTR,
        i32,
        *mut std::ffi::c_void, // WIN32_FIND_DATAW*
        u32,
    ) -> HRESULT,
    GetIDList: unsafe extern "system" fn(IUnknownMethodSelf, *mut *mut std::ffi::c_void) -> HRESULT,
    SetIDList: unsafe extern "system" fn(IUnknownMethodSelf, *const std::ffi::c_void) -> HRESULT,
    GetDescription: unsafe extern "system" fn(IUnknownMethodSelf, PWSTR, i32) -> HRESULT,
    SetDescription: unsafe extern "system" fn(IUnknownMethodSelf, PCWSTR) -> HRESULT,
    GetWorkingDirectory: unsafe extern "system" fn(IUnknownMethodSelf, PWSTR, i32) -> HRESULT,
    SetWorkingDirectory: unsafe extern "system" fn(IUnknownMethodSelf, PCWSTR) -> HRESULT,
    GetArguments: unsafe extern "system" fn(IUnknownMethodSelf, PWSTR, i32) -> HRESULT,
    SetArguments: unsafe extern "system" fn(IUnknownMethodSelf, PCWSTR) -> HRESULT,
    GetHotkey: unsafe extern "system" fn(IUnknownMethodSelf, *mut u16) -> HRESULT,
    SetHotkey: unsafe extern "system" fn(IUnknownMethodSelf, u16) -> HRESULT,
    GetShowCmd: unsafe extern "system" fn(IUnknownMethodSelf, *mut i32) -> HRESULT,
    SetShowCmd: unsafe extern "system" fn(IUnknownMethodSelf, i32) -> HRESULT,
    GetIconLocation: unsafe extern "system" fn(IUnknownMethodSelf, PWSTR, i32, *mut i32) -> HRESULT,
    SetIconLocation: unsafe extern "system" fn(IUnknownMethodSelf, PCWSTR, i32) -> HRESULT,
    SetRelativePath: unsafe extern "system" fn(IUnknownMethodSelf, PCWSTR, u32) -> HRESULT,
    Resolve: unsafe extern "system" fn(
        IUnknownMethodSelf,
        windows_sys::Win32::Foundation::HWND,
        u32,
    ) -> HRESULT,
    SetPath: unsafe extern "system" fn(IUnknownMethodSelf, PCWSTR) -> HRESULT,
}

/// `IPersistFile` vtable, in objidl.h declaration order:
/// GetClassID (IPersist), IsDirty, Load, Save, SaveCompleted, GetCurFile.
#[cfg(windows)]
#[repr(C)]
#[allow(non_snake_case)] // COM method names are the ABI's own convention
struct IPersistFileVtbl {
    base: IUnknownVtbl,
    GetClassID: unsafe extern "system" fn(IUnknownMethodSelf, *mut GUID) -> HRESULT,
    IsDirty: unsafe extern "system" fn(IUnknownMethodSelf) -> HRESULT,
    Load: unsafe extern "system" fn(IUnknownMethodSelf, PCWSTR, u32) -> HRESULT,
    Save: unsafe extern "system" fn(IUnknownMethodSelf, PCWSTR, i32) -> HRESULT,
    SaveCompleted: unsafe extern "system" fn(IUnknownMethodSelf, PCWSTR) -> HRESULT,
    GetCurFile: unsafe extern "system" fn(IUnknownMethodSelf, *mut PWSTR) -> HRESULT,
}

/// RAII for CoInitializeEx: balances CoUninitialize only when this call
/// actually initialized the apartment (S_OK / S_FALSE). RPC_E_CHANGED_MODE
/// means COM is already up with a different concurrency model — usable as
///-is, and uninitializing it would break the host.
#[cfg(windows)]
struct ComApartment {
    uninitialize: bool,
}

#[cfg(windows)]
impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.uninitialize {
            unsafe {
                windows_sys::Win32::System::Com::CoUninitialize();
            }
        }
    }
}

#[cfg(windows)]
fn com_apartment() -> Result<ComApartment> {
    use windows_sys::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};

    const RPC_E_CHANGED_MODE: HRESULT = 0x8001_0106u32 as HRESULT;
    const S_FALSE: HRESULT = 1;

    let hr = unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) };
    if hr == RPC_E_CHANGED_MODE {
        return Ok(ComApartment {
            uninitialize: false,
        });
    }
    if hr == 0 || hr == S_FALSE {
        return Ok(ComApartment { uninitialize: true });
    }
    Err(anyhow::anyhow!("CoInitializeEx failed: 0x{hr:08X}"))
}

#[cfg(windows)]
fn to_wide(value: &str) -> Vec<u16> {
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

/// Write one `.lnk` file per `plan` through the shell link COM object.
/// The parent directory is created if missing (`IPersistFile::Save` does
/// not create it and answers ERROR_PATH_NOT_FOUND otherwise).
#[cfg(windows)]
pub fn write_shortcut(plan: &ShortcutPlan, lnk_path: &Path) -> Result<()> {
    use windows_sys::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows_sys::Win32::UI::Shell::ShellLink;

    if let Some(parent) = lnk_path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }

    let _apartment = com_apartment()?;
    let mut link: *mut std::ffi::c_void = std::ptr::null_mut();
    let hr = unsafe {
        CoCreateInstance(
            &ShellLink,
            std::ptr::null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_ISHELLLINKW,
            &mut link,
        )
    };
    anyhow::ensure!(hr == 0, "CoCreateInstance(ShellLink) failed: 0x{hr:08X}");

    let result = write_shortcut_into(link, plan, lnk_path);
    unsafe {
        release(link);
    }
    result.with_context(|| format!("write shortcut {}", lnk_path.display()))
}

/// The shell-link half of the write: `link` is an initialized
/// `IShellLinkW`, already Co-created. Split out so error paths can still
/// Release the object exactly once.
#[cfg(windows)]
fn write_shortcut_into(
    link: *mut std::ffi::c_void,
    plan: &ShortcutPlan,
    lnk_path: &Path,
) -> Result<()> {
    let vtbl: *const IShellLinkWVtbl = unsafe { *(link as *mut *const IShellLinkWVtbl) };

    let target = to_wide(&plan.target.to_string_lossy());
    let arguments = to_wide(&plan.arguments);
    let working_directory = to_wide(&plan.working_directory.to_string_lossy());

    unsafe {
        let set_path = ((*vtbl).SetPath)(link, target.as_ptr());
        anyhow::ensure!(
            set_path == 0,
            "IShellLinkW::SetPath failed: 0x{set_path:08X}"
        );
        ((*vtbl).SetArguments)(link, arguments.as_ptr());
        ((*vtbl).SetWorkingDirectory)(link, working_directory.as_ptr());
        if let Some(icon) = &plan.icon {
            let icon = to_wide(&icon.to_string_lossy());
            ((*vtbl).SetIconLocation)(link, icon.as_ptr(), 0);
        }
    }

    // Persist: QI for IPersistFile, then Save.
    let mut persist: *mut std::ffi::c_void = std::ptr::null_mut();
    let hr = unsafe { ((*vtbl).base.QueryInterface)(link, &IID_IPERSISTFILE, &mut persist) };
    anyhow::ensure!(
        hr == 0,
        "IShellLinkW does not expose IPersistFile: 0x{hr:08X}"
    );

    let save = unsafe {
        let path = to_wide(&lnk_path.to_string_lossy());
        let saved =
            ((*(*(persist as *mut *const IPersistFileVtbl))).Save)(persist, path.as_ptr(), 1);
        release(persist);
        saved
    };
    anyhow::ensure!(save == 0, "IPersistFile::Save failed: 0x{save:08X}");
    Ok(())
}

#[cfg(windows)]
unsafe fn release(unknown: *mut std::ffi::c_void) {
    let vtbl: *const IUnknownVtbl = *(unknown as *mut *const IUnknownVtbl);
    ((*vtbl).Release)(unknown);
}

/// Everything read back from a `.lnk`, used to pin the write path in tests
/// (and later by `niu doctor` for shortcut diagnostics).
#[cfg(windows)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutReadback {
    pub target: PathBuf,
    pub arguments: String,
    pub icon: Option<PathBuf>,
    pub working_directory: PathBuf,
}

/// Load a `.lnk` through the same shell link COM object and return the
/// fields [`write_shortcut`] set. Verification counterpart of the writer —
/// if either vtable drifted from the ABI, this round trip fails loudly.
#[cfg(windows)]
pub fn read_shortcut(lnk_path: &Path) -> Result<ShortcutReadback> {
    use windows_sys::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows_sys::Win32::UI::Shell::ShellLink;

    let _apartment = com_apartment()?;
    let mut link: *mut std::ffi::c_void = std::ptr::null_mut();
    let hr = unsafe {
        CoCreateInstance(
            &ShellLink,
            std::ptr::null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_ISHELLLINKW,
            &mut link,
        )
    };
    anyhow::ensure!(hr == 0, "CoCreateInstance(ShellLink) failed: 0x{hr:08X}");

    let result = read_shortcut_from(link, lnk_path);
    unsafe {
        release(link);
    }
    result.with_context(|| format!("read shortcut {}", lnk_path.display()))
}

#[cfg(windows)]
fn read_shortcut_from(link: *mut std::ffi::c_void, lnk_path: &Path) -> Result<ShortcutReadback> {
    const BUF_CHARS: usize = 1024;

    let vtbl: *const IShellLinkWVtbl = unsafe { *(link as *mut *const IShellLinkWVtbl) };

    let mut persist: *mut std::ffi::c_void = std::ptr::null_mut();
    let hr = unsafe { ((*vtbl).base.QueryInterface)(link, &IID_IPERSISTFILE, &mut persist) };
    anyhow::ensure!(
        hr == 0,
        "IShellLinkW does not expose IPersistFile: 0x{hr:08X}"
    );
    let load = unsafe {
        let path = to_wide(&lnk_path.to_string_lossy());
        let loaded =
            ((*(*(persist as *mut *const IPersistFileVtbl))).Load)(persist, path.as_ptr(), 0);
        release(persist);
        loaded
    };
    anyhow::ensure!(load == 0, "IPersistFile::Load failed: 0x{load:08X}");

    unsafe {
        let mut target_buffer = vec![0u16; BUF_CHARS];
        let get_path = ((*vtbl).GetPath)(
            link,
            target_buffer.as_mut_ptr(),
            BUF_CHARS as i32,
            std::ptr::null_mut(),
            0,
        );
        anyhow::ensure!(
            get_path == 0,
            "IShellLinkW::GetPath failed: 0x{get_path:08X}"
        );

        let mut arguments_buffer = vec![0u16; BUF_CHARS];
        ((*vtbl).GetArguments)(link, arguments_buffer.as_mut_ptr(), BUF_CHARS as i32);

        let mut icon_buffer = vec![0u16; BUF_CHARS];
        let mut icon_index: i32 = 0;
        ((*vtbl).GetIconLocation)(
            link,
            icon_buffer.as_mut_ptr(),
            BUF_CHARS as i32,
            &mut icon_index,
        );

        let mut working_buffer = vec![0u16; BUF_CHARS];
        ((*vtbl).GetWorkingDirectory)(link, working_buffer.as_mut_ptr(), BUF_CHARS as i32);

        let icon_path = wide_to_string(&icon_buffer);
        Ok(ShortcutReadback {
            target: PathBuf::from(wide_to_string(&target_buffer)),
            arguments: wide_to_string(&arguments_buffer),
            icon: if icon_path.is_empty() {
                None
            } else {
                let mut icon = PathBuf::from(icon_path);
                if icon_index != 0 {
                    icon.set_extension(format!("ico,{}", icon_index));
                }
                Some(icon)
            },
            working_directory: PathBuf::from(wide_to_string(&working_buffer)),
        })
    }
}

#[cfg(windows)]
fn known_folder(folder: &GUID) -> Option<PathBuf> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::SHGetKnownFolderPath;

    let mut path: PWSTR = std::ptr::null_mut();
    let hr = unsafe { SHGetKnownFolderPath(folder, 0, std::ptr::null_mut(), &mut path) };
    if hr != 0 || path.is_null() {
        if !path.is_null() {
            unsafe { CoTaskMemFree(path as *const std::ffi::c_void) };
        }
        return None;
    }
    unsafe {
        let mut len = 0usize;
        while *path.add(len) != 0 {
            len += 1;
        }
        let value = String::from_utf16_lossy(std::slice::from_raw_parts(path, len));
        CoTaskMemFree(path as *const std::ffi::c_void);
        Some(PathBuf::from(value))
    }
}

#[cfg(all(windows, test))]
mod tests {
    use super::*;

    #[test]
    fn plan_is_the_single_direct_form() {
        let niu = Path::new("C:/Program Files/Niubash/niu.exe");
        let ico = Path::new("C:/Program Files/Niubash/assets/niubash-icon.ico");
        let plan = ShortcutPlan::build(niu, Some(ico), Path::new("%USERPROFILE%"));
        assert_eq!(plan.target, niu);
        assert_eq!(plan.arguments, "");
        assert_eq!(plan.working_directory, Path::new("%USERPROFILE%"));
        assert_eq!(plan.icon, Some(ico.to_path_buf()));
    }

    #[test]
    fn plan_for_installation_starts_in_the_literal_user_profile() {
        let niu = Path::new("C:/Program Files/Niubash/niu.exe");
        let plan = plan_for_installation(niu, None);
        assert_eq!(plan.target, niu);
        assert_eq!(plan.working_directory, PathBuf::from("%USERPROFILE%"));
    }
}
