//! Windows `.sh` and `.bash` file-association management (`niubash#1113`).
//!
//! Registers the per-user `Niubash.Script` ProgID and `OpenWithProgids`
//! entries under `HKCU\Software\Classes` without touching the hash-protected
//! Explorer `UserChoice` key:
//!
//! - `.sh`: added to `OpenWithProgids\Niubash.Script`; its `(Default)` value
//!   is set to `Niubash.Script` only when `--set-default` is requested AND
//!   no existing default ProgID is set.
//! - `.bash`: added to `OpenWithProgids\Niubash.Script` only (never set as
//!   default, since `.bash` files are predominantly sourced libraries).
//! - `.bats`: never associated (must be executed by the `bats` runner).
//! - `Niubash.Script\InstallRoot`: records the owning installation directory
//!   so `--remove` (and installer uninstall hooks) only clean up entries
//!   owned by this installation.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub const NIUBASH_PROG_ID: &str = "Niubash.Script";
pub const NIUBASH_PROG_ID_DESCRIPTION: &str = "Niubash script";
pub const INSTALL_ROOT_VALUE: &str = "InstallRoot";
pub const SH_EXTENSION: &str = ".sh";
pub const BASH_EXTENSION: &str = ".bash";

/// Which registry hive an association operation lands in (niubash#1144
/// §8.3). The subkey layout under `Software\Classes` is identical in both
/// scopes; only the hive — and therefore who can see and write it —
/// differs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssociationScope {
    /// `HKCU\Software\Classes` of the invoking user (default).
    User,
    /// `HKLM\Software\Classes`: one write, visible to every user.
    Machine,
}

impl AssociationScope {
    pub fn label(self) -> &'static str {
        match self {
            AssociationScope::User => "user",
            AssociationScope::Machine => "machine",
        }
    }
}

/// The §8.3 scope guards, checked before any write: machine scope is
/// valid only under a per-machine install, and never self-elevates.
/// Error strings are contractual.
pub fn validate_scope_use(
    scope: AssociationScope,
    install_scope: crate::install_scope::InstallScope,
    process_elevated: bool,
) -> anyhow::Result<()> {
    // NOTE: messages carry no `niu:` prefix of their own — the niu
    // binary's error funnel adds it, rendering exactly the §8.3 lines.
    if scope == AssociationScope::Machine {
        if install_scope != crate::install_scope::InstallScope::AllUsers {
            anyhow::bail!("associate --scope machine requires a per-machine installation");
        }
        if !process_elevated {
            anyhow::bail!("this scope requires an elevated shell");
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssociationRegisterSummary {
    pub install_root: String,
    pub exe_path: String,
    pub sh_default_set: bool,
    pub sh_existing_default: Option<String>,
    pub sh_user_choice: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssociationRemoveOutcome {
    Removed { install_root: String },
    NotRegistered,
    OwnedByOther { owner_root: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssociationStatus {
    pub sh_candidates: Vec<String>,
    pub bash_candidates: Vec<String>,
    pub sh_user_choice: Option<String>,
    pub sh_class_default: Option<String>,
    pub registered_install_root: Option<String>,
    pub open_command: Option<String>,
    pub this_install_root: String,
    pub this_install_registered: bool,
}

impl AssociationStatus {
    pub fn render(&self) -> String {
        let mut lines = Vec::new();
        let sh_list = if self.sh_candidates.is_empty() {
            "(none)".to_string()
        } else {
            self.sh_candidates
                .iter()
                .map(|c| {
                    if c == NIUBASH_PROG_ID && self.this_install_registered {
                        format!("{c} (this install)")
                    } else {
                        c.clone()
                    }
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        let bash_list = if self.bash_candidates.is_empty() {
            "(none)".to_string()
        } else {
            self.bash_candidates.join(", ")
        };
        let default_display = match (&self.sh_user_choice, &self.sh_class_default) {
            (Some(uc), _) if !uc.is_empty() => format!("{uc} (UserChoice, read-only)"),
            (_, Some(def)) if !def.is_empty() => format!("{def} (Classes\\.sh default)"),
            _ => "(none)".to_string(),
        };
        let reg_display = if self.this_install_registered {
            format!("yes (InstallRoot = {})", self.this_install_root)
        } else if let Some(other) = &self.registered_install_root {
            format!("no (registered to other install: {other})")
        } else {
            format!("no (InstallRoot = {})", self.this_install_root)
        };
        lines.push(format!(".sh   handler candidates : {sh_list}"));
        lines.push(format!(".bash handler candidates : {bash_list}"));
        // Scope-neutral label: the same render() prints under both the user
        // and the machine scope header, and only the user scope has a
        // per-user UserChoice value (the value itself names the source).
        lines.push(format!(".sh   default            : {default_display}"));
        lines.push(format!("this install registered  : {reg_display}"));
        lines.join("\n")
    }
}

/// Abstract registry surface rooted at `HKCU\Software\Classes`.
pub trait AssociationStore {
    fn read_default(&self, subkey: &str) -> Option<String>;
    fn write_default(&mut self, subkey: &str, value: &str) -> anyhow::Result<()>;
    fn delete_default(&mut self, subkey: &str) -> anyhow::Result<()>;
    fn read_string(&self, subkey: &str, name: &str) -> Option<String>;
    fn write_string(&mut self, subkey: &str, name: &str, value: &str) -> anyhow::Result<()>;
    fn write_none_value(&mut self, subkey: &str, name: &str) -> anyhow::Result<()>;
    fn delete_value(&mut self, subkey: &str, name: &str) -> anyhow::Result<()>;
    fn list_value_names(&self, subkey: &str) -> Vec<String>;
    fn delete_key_tree(&mut self, subkey: &str) -> anyhow::Result<()>;
    fn read_user_choice_prog_id(&self, ext: &str) -> Option<String>;
}

/// In-memory [`AssociationStore`] for unit tests and non-Windows verification.
#[derive(Debug, Default, Clone)]
pub struct InMemoryAssociationStore {
    defaults: BTreeMap<String, String>,
    strings: BTreeMap<(String, String), String>,
    none_values: BTreeSet<(String, String)>,
    user_choices: BTreeMap<String, String>,
}

impl InMemoryAssociationStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_user_choice(&mut self, ext: &str, prog_id: &str) {
        self.user_choices
            .insert(ext.to_string(), prog_id.to_string());
    }
}

impl AssociationStore for InMemoryAssociationStore {
    fn read_default(&self, subkey: &str) -> Option<String> {
        self.defaults.get(subkey).cloned()
    }

    fn write_default(&mut self, subkey: &str, value: &str) -> anyhow::Result<()> {
        self.defaults.insert(subkey.to_string(), value.to_string());
        Ok(())
    }

    fn delete_default(&mut self, subkey: &str) -> anyhow::Result<()> {
        self.defaults.remove(subkey);
        Ok(())
    }

    fn read_string(&self, subkey: &str, name: &str) -> Option<String> {
        self.strings
            .get(&(subkey.to_string(), name.to_string()))
            .cloned()
    }

    fn write_string(&mut self, subkey: &str, name: &str, value: &str) -> anyhow::Result<()> {
        self.strings
            .insert((subkey.to_string(), name.to_string()), value.to_string());
        Ok(())
    }

    fn write_none_value(&mut self, subkey: &str, name: &str) -> anyhow::Result<()> {
        self.none_values
            .insert((subkey.to_string(), name.to_string()));
        Ok(())
    }

    fn delete_value(&mut self, subkey: &str, name: &str) -> anyhow::Result<()> {
        let key = (subkey.to_string(), name.to_string());
        self.strings.remove(&key);
        self.none_values.remove(&key);
        Ok(())
    }

    fn list_value_names(&self, subkey: &str) -> Vec<String> {
        let mut names = BTreeSet::new();
        for (k, name) in self.strings.keys() {
            if k == subkey && !name.is_empty() {
                names.insert(name.clone());
            }
        }
        for (k, name) in &self.none_values {
            if k == subkey && !name.is_empty() {
                names.insert(name.clone());
            }
        }
        names.into_iter().collect()
    }

    fn delete_key_tree(&mut self, subkey: &str) -> anyhow::Result<()> {
        let prefix = format!("{subkey}\\");
        self.defaults
            .retain(|k, _| k != subkey && !k.starts_with(&prefix));
        self.strings
            .retain(|(k, _), _| k != subkey && !k.starts_with(&prefix));
        self.none_values
            .retain(|(k, _)| k != subkey && !k.starts_with(&prefix));
        Ok(())
    }

    fn read_user_choice_prog_id(&self, ext: &str) -> Option<String> {
        self.user_choices.get(ext).cloned()
    }
}

pub fn normalize_install_root(path: &str) -> String {
    let trimmed = path.trim().trim_end_matches(['\\', '/']);
    trimmed.replace('/', "\\")
}

/// Whether two install-root spellings name the same installation: equal
/// after normalization, or — when both exist on disk — the same physical
/// directory. The second arm is Scoop's shape: `niu associate` run through
/// the shim records `apps\niubash\current` (a junction), while the
/// manifest's `pre_uninstall` hook runs `niu.exe` from the version
/// directory the junction points at.
pub fn same_install_root(left: &str, right: &str) -> bool {
    let l = normalize_install_root(left);
    let r = normalize_install_root(right);
    if l.is_empty() || r.is_empty() {
        return false;
    }
    if l.eq_ignore_ascii_case(&r) {
        return true;
    }
    match (std::fs::canonicalize(&l), std::fs::canonicalize(&r)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

pub fn install_root_for_exe(exe_path: &Path) -> PathBuf {
    exe_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| exe_path.to_path_buf())
}

pub fn register_in_store(
    store: &mut impl AssociationStore,
    exe_path: &Path,
    set_default: bool,
) -> anyhow::Result<AssociationRegisterSummary> {
    let install_root = install_root_for_exe(exe_path);
    let install_root_str = install_root.to_string_lossy().into_owned();
    let exe_str = exe_path.to_string_lossy().into_owned();
    let open_command = format!("\"{exe_str}\" \"%1\"");
    let default_icon = format!("{exe_str},0");
    let app_exe_name = exe_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("niu.exe");

    // Write the ProgID body and Applications entry before updating OpenWithProgids
    // or `.sh` (Default) so a mid-register failure never leaves a dangling default.
    store.write_default(NIUBASH_PROG_ID, NIUBASH_PROG_ID_DESCRIPTION)?;
    store.write_string(NIUBASH_PROG_ID, INSTALL_ROOT_VALUE, &install_root_str)?;
    store.write_default(&format!("{NIUBASH_PROG_ID}\\DefaultIcon"), &default_icon)?;
    store.write_default(
        &format!("{NIUBASH_PROG_ID}\\shell\\open\\command"),
        &open_command,
    )?;
    store.write_default(
        &format!("Applications\\{app_exe_name}\\shell\\open\\command"),
        &open_command,
    )?;

    store.write_none_value(".sh\\OpenWithProgids", NIUBASH_PROG_ID)?;
    store.write_none_value(".bash\\OpenWithProgids", NIUBASH_PROG_ID)?;

    let existing_default = store.read_default(".sh").filter(|s| !s.trim().is_empty());
    let sh_user_choice = store
        .read_user_choice_prog_id(".sh")
        .filter(|s| !s.trim().is_empty());
    let mut sh_default_set = false;
    if set_default {
        match &existing_default {
            None => {
                store.write_default(".sh", NIUBASH_PROG_ID)?;
                sh_default_set = true;
            }
            Some(cur) if cur == NIUBASH_PROG_ID => {
                sh_default_set = true;
            }
            Some(_) => {}
        }
    }

    Ok(AssociationRegisterSummary {
        install_root: install_root_str,
        exe_path: exe_str,
        sh_default_set,
        sh_existing_default: existing_default,
        sh_user_choice,
    })
}

pub fn remove_in_store(
    store: &mut impl AssociationStore,
    exe_path: &Path,
) -> anyhow::Result<AssociationRemoveOutcome> {
    let install_root = install_root_for_exe(exe_path);
    let install_root_str = install_root.to_string_lossy().into_owned();
    let registered_root = store
        .read_string(NIUBASH_PROG_ID, INSTALL_ROOT_VALUE)
        .filter(|s| !s.trim().is_empty());
    let open_command = store.read_default(&format!("{NIUBASH_PROG_ID}\\shell\\open\\command"));

    let app_exe_name = exe_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("niu.exe");
    match &registered_root {
        Some(owner) => {
            if !same_install_root(owner, &install_root_str) {
                return Ok(AssociationRemoveOutcome::OwnedByOther {
                    owner_root: owner.clone(),
                });
            }
        }
        None => {
            if open_command.is_none() {
                // Recovery for a partially completed earlier removal:
                // the ProgID tree is gone but the Applications entry
                // survived (its delete failed after the ProgID delete
                // succeeded). Judging only the ProgID would report
                // NotRegistered forever and orphan the entry; when the
                // Applications open command is exactly this exe's,
                // finish the removal instead.
                let app_command_key = format!("Applications\\{app_exe_name}\\shell\\open\\command");
                let exe_str = exe_path.to_string_lossy().into_owned();
                if store.read_default(&app_command_key).as_deref()
                    == Some(format!("\"{exe_str}\" \"%1\"").as_str())
                {
                    store.delete_key_tree(&format!("Applications\\{app_exe_name}"))?;
                    return Ok(AssociationRemoveOutcome::Removed {
                        install_root: install_root_str,
                    });
                }
                return Ok(AssociationRemoveOutcome::NotRegistered);
            }
        }
    }

    let _ = store.delete_value(".sh\\OpenWithProgids", NIUBASH_PROG_ID);
    let _ = store.delete_value(".bash\\OpenWithProgids", NIUBASH_PROG_ID);
    if store.read_default(".sh").as_deref() == Some(NIUBASH_PROG_ID) {
        let _ = store.delete_default(".sh");
    }
    store.delete_key_tree(NIUBASH_PROG_ID)?;
    store.delete_key_tree(&format!("Applications\\{app_exe_name}"))?;

    Ok(AssociationRemoveOutcome::Removed {
        install_root: install_root_str,
    })
}

pub fn status_in_store(store: &impl AssociationStore, exe_path: &Path) -> AssociationStatus {
    let install_root = install_root_for_exe(exe_path);
    let this_install_root = install_root.to_string_lossy().into_owned();

    let sh_class_default = store.read_default(".sh").filter(|s| !s.trim().is_empty());
    let mut sh_candidates = Vec::new();
    if let Some(def) = &sh_class_default {
        sh_candidates.push(def.clone());
    }
    for name in store.list_value_names(".sh\\OpenWithProgids") {
        if !sh_candidates.contains(&name) {
            sh_candidates.push(name);
        }
    }

    let mut bash_candidates = Vec::new();
    if let Some(def) = store.read_default(".bash").filter(|s| !s.trim().is_empty()) {
        bash_candidates.push(def);
    }
    for name in store.list_value_names(".bash\\OpenWithProgids") {
        if !bash_candidates.contains(&name) {
            bash_candidates.push(name);
        }
    }

    let sh_user_choice = store
        .read_user_choice_prog_id(".sh")
        .filter(|s| !s.trim().is_empty());
    let registered_install_root = store
        .read_string(NIUBASH_PROG_ID, INSTALL_ROOT_VALUE)
        .filter(|s| !s.trim().is_empty());
    let open_command = store
        .read_default(&format!("{NIUBASH_PROG_ID}\\shell\\open\\command"))
        .filter(|s| !s.trim().is_empty());

    let this_install_registered = registered_install_root
        .as_deref()
        .is_some_and(|root| same_install_root(root, &this_install_root))
        && open_command.is_some();

    AssociationStatus {
        sh_candidates,
        bash_candidates,
        sh_user_choice,
        sh_class_default,
        registered_install_root,
        open_command,
        this_install_root,
        this_install_registered,
    }
}

include!("associate_registry.rs");

#[cfg(windows)]
pub fn register_current_exe(set_default: bool) -> anyhow::Result<AssociationRegisterSummary> {
    register_current_exe_scoped(AssociationScope::User, set_default)
}

/// Register in the given scope (niubash#1144 §8.3). Machine scope is
/// guarded by [`validate_scope_use`] before the first write, so a refused
/// call leaves no partial state.
#[cfg(windows)]
pub fn register_current_exe_scoped(
    scope: AssociationScope,
    set_default: bool,
) -> anyhow::Result<AssociationRegisterSummary> {
    let exe = std::env::current_exe()?;
    if scope == AssociationScope::Machine {
        let install_root = install_root_for_exe(&exe);
        validate_scope_use(
            scope,
            crate::install_scope::InstallScope::of(&install_root),
            crate::install_scope::process_is_elevated(),
        )?;
    }
    let mut store = HkcuAssociationStore::for_scope(scope);
    let summary = register_in_store(&mut store, &exe, set_default)?;
    notify_association_change();
    Ok(summary)
}

#[cfg(not(windows))]
pub fn register_current_exe(_set_default: bool) -> anyhow::Result<AssociationRegisterSummary> {
    anyhow::bail!("`niu associate` is only supported on Windows")
}

#[cfg(not(windows))]
pub fn register_current_exe_scoped(
    _scope: AssociationScope,
    _set_default: bool,
) -> anyhow::Result<AssociationRegisterSummary> {
    anyhow::bail!("`niu associate` is only supported on Windows")
}

#[cfg(windows)]
pub fn remove_current_exe() -> anyhow::Result<AssociationRemoveOutcome> {
    remove_current_exe_scoped(AssociationScope::User)
}

#[cfg(windows)]
pub fn remove_current_exe_scoped(
    scope: AssociationScope,
) -> anyhow::Result<AssociationRemoveOutcome> {
    let exe = std::env::current_exe()?;
    if scope == AssociationScope::Machine {
        let install_root = install_root_for_exe(&exe);
        validate_scope_use(
            scope,
            crate::install_scope::InstallScope::of(&install_root),
            crate::install_scope::process_is_elevated(),
        )?;
    }
    let mut store = HkcuAssociationStore::for_scope(scope);
    let outcome = remove_in_store(&mut store, &exe)?;
    if matches!(outcome, AssociationRemoveOutcome::Removed { .. }) {
        notify_association_change();
    }
    Ok(outcome)
}

#[cfg(not(windows))]
pub fn remove_current_exe() -> anyhow::Result<AssociationRemoveOutcome> {
    anyhow::bail!("`niu associate` is only supported on Windows")
}

#[cfg(not(windows))]
pub fn remove_current_exe_scoped(
    _scope: AssociationScope,
) -> anyhow::Result<AssociationRemoveOutcome> {
    anyhow::bail!("`niu associate` is only supported on Windows")
}

#[cfg(windows)]
pub fn status_current_exe() -> anyhow::Result<AssociationStatus> {
    status_current_exe_scoped(AssociationScope::User)
}

/// Status for one scope; read-only, so machine scope needs no elevation.
#[cfg(windows)]
pub fn status_current_exe_scoped(scope: AssociationScope) -> anyhow::Result<AssociationStatus> {
    let exe = std::env::current_exe()?;
    let store = HkcuAssociationStore::for_scope(scope);
    Ok(status_in_store(&store, &exe))
}

#[cfg(not(windows))]
pub fn status_current_exe() -> anyhow::Result<AssociationStatus> {
    anyhow::bail!("`niu associate` is only supported on Windows")
}

#[cfg(not(windows))]
pub fn status_current_exe_scoped(_scope: AssociationScope) -> anyhow::Result<AssociationStatus> {
    anyhow::bail!("`niu associate` is only supported on Windows")
}

#[cfg(test)]
#[path = "associate_tests.rs"]
mod associate_tests;
