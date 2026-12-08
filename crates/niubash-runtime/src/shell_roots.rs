//! Dual-layer shell roots for all-users installs (niubash#1144).
//!
//! An all-users (machine-wide) install has two shell roots (§2 of the
//! final #1144 spec, `design-1144-final.md`):
//!
//! - the **machine layer**, `<install_root>\winuxcmd`, owned by the
//!   installer and writable only from an elevated shell;
//! - the **user layer**, `%LOCALAPPDATA%\Niubash\root`, owned by the
//!   current user, where every default write of an unelevated session
//!   lands.
//!
//! Per-user, portable and MSIX layouts stay single-root and behave
//! exactly as before this split existed: [`ShellRoots::user_root`] is
//! `None` there and every helper in this module degrades to the machine
//! root (which is then simply the one shell root).
//!
//! The discovery here mirrors [`crate::install_scope`]: the installer's
//! registration — never a path heuristic — decides whether the machine
//! layer exists at all.

use std::path::{Path, PathBuf};

use crate::install_scope::InstallScope;

/// The layer that wins name resolution when both layers are present
/// (spec §2.3). Read from `WPM_SCOPE_PRIORITY`; anything but `machine`
/// (case-insensitive) resolves to the default, `user`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopePriority {
    User,
    Machine,
}

/// The effective `WPM_SCOPE_PRIORITY`: the priority plus whether the raw
/// value was present but invalid (the doctor warns about that, §2.3).
pub fn scope_priority() -> (ScopePriority, bool) {
    scope_priority_from(std::env::var("WPM_SCOPE_PRIORITY").ok().as_deref())
}

fn scope_priority_from(raw: Option<&str>) -> (ScopePriority, bool) {
    match raw {
        None => (ScopePriority::User, false),
        Some(value) => {
            let value = value.trim();
            if value.is_empty() || value.eq_ignore_ascii_case("user") {
                (ScopePriority::User, false)
            } else if value.eq_ignore_ascii_case("machine") {
                (ScopePriority::Machine, false)
            } else {
                (ScopePriority::User, true)
            }
        }
    }
}

/// The per-user shell root under a `%LOCALAPPDATA%` directory. Fixed by
/// the spec (§2.2): it does not follow a custom `/DIR` install root.
pub fn user_root_for(local_app_data: &Path) -> PathBuf {
    local_app_data.join("Niubash").join("root")
}

/// This process's `%LOCALAPPDATA%`, when the host provides one.
pub fn local_app_data_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// The two shell roots of one installation, plus the scope that decides
/// whether the user layer exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellRoots {
    scope: InstallScope,
    install_root: PathBuf,
    machine_root: PathBuf,
    user_root: Option<PathBuf>,
}

impl ShellRoots {
    /// Assemble the roots from their parts. The user layer exists only
    /// for an all-users install with a per-user data directory to hold
    /// it; every other layout is single-root.
    pub fn from_parts(
        scope: InstallScope,
        install_root: PathBuf,
        machine_root: PathBuf,
        local_app_data: Option<&Path>,
    ) -> Self {
        let user_root = match (scope, local_app_data) {
            (InstallScope::AllUsers, Some(local_app_data)) => Some(user_root_for(local_app_data)),
            _ => None,
        };
        ShellRoots {
            scope,
            install_root,
            machine_root,
            user_root,
        }
    }

    /// The roots of the installation registered at `install_root`: the
    /// machine layer is its `winuxcmd` tree, the scope is the one the
    /// installer's registration reports for that directory.
    pub fn discover(install_root: &Path) -> Self {
        Self::from_parts(
            InstallScope::of(install_root),
            install_root.to_path_buf(),
            install_root.join("winuxcmd"),
            local_app_data_dir().as_deref(),
        )
    }

    /// The roots around an already-located machine layer (the winuxcmd
    /// tree root): the install root is the directory above a tree named
    /// `winuxcmd`, or the tree itself for flat/portable layouts.
    pub fn around_machine_root(machine_root: &Path) -> Self {
        let install_root = install_root_of_machine_root(machine_root);
        let mut roots = Self::discover(&install_root);
        roots.machine_root = machine_root.to_path_buf();
        roots
    }

    pub fn scope(&self) -> InstallScope {
        self.scope
    }

    pub fn install_root(&self) -> &Path {
        &self.install_root
    }

    /// The machine layer: `<install_root>\winuxcmd`, the tree the
    /// installer owns. In a single-root layout this is simply the shell
    /// root, as it always was.
    pub fn machine_root(&self) -> &Path {
        &self.machine_root
    }

    /// The user layer, present only in a dual-layer (all-users) layout.
    pub fn user_root(&self) -> Option<&Path> {
        self.user_root.as_deref()
    }

    /// Whether this layout has both layers.
    pub fn is_dual(&self) -> bool {
        self.user_root.is_some()
    }

    /// The root the session resolves shell paths against: the writable
    /// user layer when there is one (spec §4.1), the machine layer
    /// otherwise.
    pub fn effective_root(&self) -> &Path {
        self.user_root.as_deref().unwrap_or(&self.machine_root)
    }

    /// The PATH directories the layers contribute, in injection order
    /// (spec §4.3): each layer contributes `usr\local\bin`, `usr\bin`,
    /// `bin`, and the machine layer's block ends with the install root
    /// itself. The default priority puts the user layer first;
    /// `WPM_SCOPE_PRIORITY=machine` swaps the two blocks. A single-root
    /// layout yields exactly the machine block, matching the historical
    /// injection.
    pub fn layer_path_dirs(&self, priority: ScopePriority) -> Vec<PathBuf> {
        let machine_block = vec![
            self.machine_root.join("usr").join("local").join("bin"),
            self.machine_root.join("usr").join("bin"),
            self.machine_root.join("bin"),
            self.install_root.clone(),
        ];
        let Some(user_root) = &self.user_root else {
            return machine_block;
        };
        let user_block = vec![
            user_root.join("usr").join("local").join("bin"),
            user_root.join("usr").join("bin"),
            user_root.join("bin"),
        ];
        match priority {
            ScopePriority::User => [user_block, machine_block].concat(),
            ScopePriority::Machine => [machine_block, user_block].concat(),
        }
    }

    /// The host path a read of `/etc/<name>` should use (spec §4.4):
    /// per-file fallback — the user layer's file when it exists, the
    /// machine layer's otherwise. No content merging. In a single-root
    /// layout this is the machine layer's file, as before.
    pub fn etc_candidate(&self, name: &str) -> PathBuf {
        if let Some(user_root) = &self.user_root {
            let user_candidate = user_root.join("etc").join(name);
            if user_candidate.exists() {
                return user_candidate;
            }
        }
        self.machine_root.join("etc").join(name)
    }
}

/// The install root that owns a machine layer: the parent of a tree
/// named `winuxcmd`, or the tree itself for flat layouts.
fn install_root_of_machine_root(machine_root: &Path) -> PathBuf {
    let named_winuxcmd = machine_root
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("winuxcmd"));
    if named_winuxcmd {
        if let Some(parent) = machine_root
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            return parent.to_path_buf();
        }
    }
    machine_root.to_path_buf()
}

/// Arrange the process PATH for a dual-layer layout (spec §4.3): the
/// two layers form one ordered block — user layer first by default,
/// swapped under `WPM_SCOPE_PRIORITY=machine` — placed ahead of the
/// inherited PATH, or behind it as one block under
/// `NIU_USER_PATH_FIRST=1`. A single-root layout is left to the
/// historical injection and this is a no-op.
pub fn arrange_dual_layer_path(roots: &ShellRoots) {
    if !roots.is_dual() {
        return;
    }
    let (priority, _) = scope_priority();
    let dirs = roots.layer_path_dirs(priority);
    let current_path = std::env::var("PATH").unwrap_or_default();
    let new_path = if crate::winuxcmd::user_path_first() {
        crate::winuxcmd::path_with_dirs_appended(&current_path, &dirs)
    } else {
        crate::winuxcmd::path_with_dirs_prepended_impl(&current_path, &dirs, false)
    };
    if new_path != current_path {
        std::env::set_var("PATH", &new_path);
        log::debug!(
            "dual-layer PATH arranged (user layer {}, machine layer {})",
            roots
                .user_root()
                .map(|root| root.display().to_string())
                .unwrap_or_default(),
            roots.machine_root.display()
        );
    }
}

/// Whether this process is forbidden from writing the machine layer
/// that owns `machine_root` (spec §4.2): the tree is an all-users
/// install and the process is not elevated. Single-root layouts and
/// elevated sessions may write as they always could.
pub fn machine_layer_write_forbidden(machine_root: &Path) -> bool {
    ShellRoots::around_machine_root(machine_root).scope() == InstallScope::AllUsers
        && !crate::install_scope::process_is_elevated()
}

/// Whether the `Niubash.Script` association (spec §9) exists under the
/// per-user and the machine-wide `Software\Classes` hives, as
/// `(user, machine)`. Off Windows both are absent. The doctor uses this
/// for the §9.4 note: an all-users machine whose associations live only
/// in the installing administrator's HKCU is showing the pre-1.5.5
/// defect.
pub fn association_layers() -> (bool, bool) {
    #[cfg(windows)]
    {
        (
            classes_prog_id_exists(RegistryHive::User),
            classes_prog_id_exists(RegistryHive::Machine),
        )
    }
    #[cfg(not(windows))]
    {
        (false, false)
    }
}

#[cfg(windows)]
#[derive(Debug, Clone, Copy)]
enum RegistryHive {
    Machine,
    User,
}

#[cfg(windows)]
fn classes_prog_id_exists(hive: RegistryHive) -> bool {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE,
        KEY_WOW64_64KEY,
    };

    let hive_key: HKEY = match hive {
        RegistryHive::Machine => HKEY_LOCAL_MACHINE,
        RegistryHive::User => HKEY_CURRENT_USER,
    };
    let subkey = crate::install_scope::to_wide(&format!(
        "Software\\Classes\\{}",
        crate::associate::NIUBASH_PROG_ID
    ));
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: `subkey` is NUL-terminated and outlives the call; `key` is
    // a live out-parameter.
    let opened = unsafe {
        RegOpenKeyExW(
            hive_key,
            subkey.as_ptr(),
            0,
            KEY_QUERY_VALUE | KEY_WOW64_64KEY,
            &mut key,
        )
    };
    if opened != ERROR_SUCCESS {
        return false;
    }
    // SAFETY: `key` was opened above and is closed exactly once.
    unsafe { RegCloseKey(key) };
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dual_roots() -> ShellRoots {
        ShellRoots::from_parts(
            InstallScope::AllUsers,
            PathBuf::from(r"C:\Program Files\Niubash"),
            PathBuf::from(r"C:\Program Files\Niubash\winuxcmd"),
            Some(Path::new(r"C:\Users\me\AppData\Local")),
        )
    }

    fn single_roots(scope: InstallScope) -> ShellRoots {
        ShellRoots::from_parts(
            scope,
            PathBuf::from(r"C:\Users\me\AppData\Local\Programs\Niubash"),
            PathBuf::from(r"C:\Users\me\AppData\Local\Programs\Niubash\winuxcmd"),
            Some(Path::new(r"C:\Users\me\AppData\Local")),
        )
    }

    #[test]
    fn user_root_lives_under_local_app_data() {
        let lad = Path::new(r"C:\Users\me\AppData\Local");
        assert_eq!(user_root_for(lad), lad.join("Niubash").join("root"));
    }

    /// Only an all-users install grows a user layer; per-user, portable
    /// and unregistered layouts stay single-root even when a per-user
    /// data directory exists.
    #[test]
    fn user_layer_exists_only_for_all_users() {
        let dual = dual_roots();
        assert!(dual.is_dual());
        assert_eq!(
            dual.user_root(),
            Some(user_root_for(Path::new(r"C:\Users\me\AppData\Local")).as_path())
        );
        assert_eq!(dual.effective_root(), dual.user_root().unwrap());

        for scope in [InstallScope::CurrentUser, InstallScope::Unregistered] {
            let single = single_roots(scope);
            assert!(!single.is_dual(), "{scope:?}");
            assert_eq!(single.user_root(), None);
            assert_eq!(single.effective_root(), single.machine_root());
        }

        // An all-users install without a per-user data directory cannot
        // hold a user layer either.
        let no_lad = ShellRoots::from_parts(
            InstallScope::AllUsers,
            PathBuf::from(r"C:\Program Files\Niubash"),
            PathBuf::from(r"C:\Program Files\Niubash\winuxcmd"),
            None,
        );
        assert!(!no_lad.is_dual());
    }

    /// Discovery around a located machine layer: the install root is
    /// the parent of a tree named `winuxcmd` (either separator, any
    /// case), and the tree itself for flat layouts.
    #[test]
    fn install_root_of_machine_root_strips_the_winuxcmd_tree() {
        // Forward slashes so the host path parser splits the components
        // on every platform (Windows accepts both separators).
        assert_eq!(
            install_root_of_machine_root(Path::new("C:/Program Files/Niubash/winuxcmd")),
            PathBuf::from("C:/Program Files/Niubash")
        );
        assert_eq!(
            install_root_of_machine_root(Path::new("C:/Program Files/Niubash/WinuxCmd")),
            PathBuf::from("C:/Program Files/Niubash")
        );
        assert_eq!(
            install_root_of_machine_root(Path::new("D:/portable/root")),
            PathBuf::from("D:/portable/root")
        );
    }

    /// The default layer order is user block, then machine block ending
    /// in the install root; `machine` priority swaps the two blocks.
    #[test]
    fn layer_path_dirs_follow_scope_priority() {
        let roots = dual_roots();
        let user = user_root_for(Path::new(r"C:\Users\me\AppData\Local"));
        let machine = Path::new(r"C:\Program Files\Niubash\winuxcmd");
        let install = Path::new(r"C:\Program Files\Niubash");
        let user_block = vec![
            user.join("usr").join("local").join("bin"),
            user.join("usr").join("bin"),
            user.join("bin"),
        ];
        let machine_block = vec![
            machine.join("usr").join("local").join("bin"),
            machine.join("usr").join("bin"),
            machine.join("bin"),
            install.to_path_buf(),
        ];
        assert_eq!(
            roots.layer_path_dirs(ScopePriority::User),
            [user_block.clone(), machine_block.clone()].concat()
        );
        assert_eq!(
            roots.layer_path_dirs(ScopePriority::Machine),
            [machine_block, user_block].concat()
        );

        // A single-root layout contributes exactly the machine block.
        let single = single_roots(InstallScope::CurrentUser);
        let dirs = single.layer_path_dirs(ScopePriority::User);
        assert_eq!(dirs.len(), 4);
        assert_eq!(
            dirs.last().map(PathBuf::as_path),
            Some(single.install_root())
        );
    }

    #[test]
    fn scope_priority_parses_leniently() {
        assert_eq!(scope_priority_from(None), (ScopePriority::User, false));
        assert_eq!(scope_priority_from(Some("")), (ScopePriority::User, false));
        assert_eq!(
            scope_priority_from(Some("user")),
            (ScopePriority::User, false)
        );
        assert_eq!(
            scope_priority_from(Some(" machine ")),
            (ScopePriority::Machine, false)
        );
        assert_eq!(
            scope_priority_from(Some("MACHINE")),
            (ScopePriority::Machine, false)
        );
        // An invalid value falls back to the default and is flagged for
        // the doctor's warning.
        assert_eq!(
            scope_priority_from(Some("both")),
            (ScopePriority::User, true)
        );
    }

    /// /etc fallback is per file: the user layer's file wins when it
    /// exists, the machine layer answers otherwise; nothing is merged.
    #[test]
    fn etc_candidate_falls_back_per_file() {
        let scratch =
            std::env::temp_dir().join(format!("niubash-shell-roots-etc-{}", std::process::id()));
        let install = scratch.join("install");
        let machine = install.join("winuxcmd");
        let lad = scratch.join("LocalAppData");
        let roots = ShellRoots::from_parts(
            InstallScope::AllUsers,
            install.clone(),
            machine.clone(),
            Some(&lad),
        );
        let user_root = roots.user_root().unwrap().to_path_buf();
        std::fs::create_dir_all(machine.join("etc")).unwrap();
        std::fs::create_dir_all(user_root.join("etc")).unwrap();
        std::fs::write(machine.join("etc").join("profile"), b"machine").unwrap();
        std::fs::write(machine.join("etc").join("fstab"), b"machine").unwrap();
        std::fs::write(user_root.join("etc").join("profile"), b"user").unwrap();

        assert_eq!(
            roots.etc_candidate("profile"),
            user_root.join("etc").join("profile")
        );
        assert_eq!(
            roots.etc_candidate("fstab"),
            machine.join("etc").join("fstab")
        );
        // A file in neither layer still names the machine layer's path,
        // so existence checks behave as they did single-rooted.
        assert_eq!(
            roots.etc_candidate("missing"),
            machine.join("etc").join("missing")
        );

        let single = ShellRoots::from_parts(
            InstallScope::CurrentUser,
            install.clone(),
            machine.clone(),
            Some(&lad),
        );
        assert_eq!(
            single.etc_candidate("profile"),
            machine.join("etc").join("profile")
        );

        let _ = std::fs::remove_dir_all(&scratch);
    }

    /// The live discovery probes must answer without panicking on any
    /// host; off Windows there is no registry, so the layout collapses
    /// to single-root.
    #[test]
    fn live_discovery_is_total() {
        let roots = ShellRoots::discover(Path::new(r"C:\Program Files\Niubash"));
        if cfg!(not(windows)) {
            assert!(!roots.is_dual());
            assert_eq!(roots.scope(), InstallScope::Unregistered);
        }
        let (priority, invalid) = scope_priority();
        assert!(matches!(
            priority,
            ScopePriority::User | ScopePriority::Machine
        ));
        let _ = invalid;
        if cfg!(not(windows)) {
            assert_eq!(association_layers(), (false, false));
        }
    }
}
