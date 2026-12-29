use anyhow::{Context, Result};
use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

pub const NIU_PROFILE_GUID: &str = "{7d8b7341-8f4d-4c56-91f0-4ad220d41db1}";
/// The WT profile name the upsert registers. Public because the shortcut
/// form (niubash#211) addresses the profile by this name in
/// `wt.exe -p <name>` arguments.
pub const NIU_PROFILE_NAME: &str = "Niubash";
const PROFILE_NAME: &str = NIU_PROFILE_NAME;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ProfileInstallSummary {
    pub updated: Vec<PathBuf>,
    pub skipped: Vec<PathBuf>,
}

pub fn install_niubash_profile(
    commandline: &Path,
    icon: Option<&Path>,
    set_default: bool,
    font_face: Option<&str>,
) -> Result<ProfileInstallSummary> {
    install_niubash_profile_in_settings(
        commandline,
        icon,
        set_default,
        font_face,
        candidate_settings_paths(),
    )
}

/// Which fragment directory an install writes (niubash#1144 §7.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FragmentScope {
    /// `%LOCALAPPDATA%\Microsoft\Windows Terminal\Fragments\Niubash\`
    User,
    /// `%ProgramData%\Microsoft\Windows Terminal\Fragments\Niubash\`
    Machine,
}

/// The fragment file path for a scope, from the two base directories.
pub fn fragment_path(scope: FragmentScope, local_app_data: &Path, program_data: &Path) -> PathBuf {
    let base = match scope {
        FragmentScope::User => local_app_data,
        FragmentScope::Machine => program_data,
    };
    fragment_path_under(base)
}

// Machine installs can run without a loaded user profile.
fn resolve_fragment_path(
    scope: FragmentScope,
    local: impl FnOnce() -> Option<PathBuf>,
    machine: impl FnOnce() -> Option<PathBuf>,
) -> Result<PathBuf> {
    let base = match scope {
        FragmentScope::User => local().context("no local application-data directory")?,
        FragmentScope::Machine => machine().context("no ProgramData directory")?,
    };
    anyhow::ensure!(base.is_absolute(), "fragment directory must be absolute");
    Ok(fragment_path_under(&base))
}

fn fragment_path_under(base: &Path) -> PathBuf {
    base.join("Microsoft")
        .join("Windows Terminal")
        .join("Fragments")
        .join("Niubash")
        .join("niubash.json")
}

fn forward_slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Resolve the installation's `winuxcmd/bin/bash.exe` entry point for the
/// Windows Terminal fragment (niubash#1333, `scripts/package-release.ps1`,
/// `shell_links::PATH_DIRECTORIES`).
pub fn bash_exe_commandline(current_exe: &Path) -> PathBuf {
    if current_exe
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("bash.exe"))
    {
        return current_exe.to_path_buf();
    }
    let root = crate::shell_links::find_installation_root(current_exe);
    root.join("winuxcmd").join("bin").join("bash.exe")
}

/// The fragment document (design §7.2): paths in forward-slash form, the
/// commandline quoted, the `.ico` icon, `%USERPROFILE%` start directory.
pub fn fragment_json(commandline: &Path, icon: Option<&Path>) -> Value {
    let mut profile = json!({
        "guid": NIU_PROFILE_GUID,
        "name": PROFILE_NAME,
        "commandline": format!("\"{}\"", forward_slashes(commandline)),
        "startingDirectory": "%USERPROFILE%"
    });
    if let Some(icon) = icon {
        profile
            .as_object_mut()
            .expect("profile is an object")
            .insert("icon".to_string(), json!(forward_slashes(icon)));
    }
    json!({ "profiles": [profile] })
}

/// Write the WT fragment for the given scope (idempotent overwrite,
/// UTF-8 without BOM — plain `fs::write`). Also performs the §7.2
/// upgrade hygiene on the *user* scope: a legacy inline profile in the
/// current user's `settings.json` that is exactly the entry the old
/// installer generated (no user customisation) is removed; a customised
/// one is left untouched. Returns the fragment path.
pub fn install_niubash_fragment(
    commandline: &Path,
    icon: Option<&Path>,
    scope: FragmentScope,
) -> Result<PathBuf> {
    install_niubash_fragment_with_legacy(commandline, icon, scope, commandline)
}

/// Resolve the launch target for a real installation, preferring the
/// packaged `winuxcmd/bin/bash.exe` when present on disk and falling back to
/// `current_exe` for local development builds without a bundled `winuxcmd`
/// tree.
pub fn resolve_launch_commandline(current_exe: &Path) -> PathBuf {
    let candidate = bash_exe_commandline(current_exe);
    if candidate.is_file() {
        return candidate;
    }
    if current_exe.is_file() {
        return current_exe.to_path_buf();
    }
    candidate
}

pub fn install_niubash_fragment_for_exe(
    current_exe: &Path,
    icon: Option<&Path>,
    scope: FragmentScope,
) -> Result<PathBuf> {
    let commandline = resolve_launch_commandline(current_exe);
    install_niubash_fragment_with_legacy(&commandline, icon, scope, current_exe)
}

fn install_niubash_fragment_with_legacy(
    commandline: &Path,
    icon: Option<&Path>,
    scope: FragmentScope,
    legacy_commandline: &Path,
) -> Result<PathBuf> {
    let path = resolve_fragment_path(scope, dirs::data_local_dir, || {
        std::env::var_os("ProgramData").map(PathBuf::from)
    })?;
    install_niubash_fragment_at(commandline, icon, &path)?;
    if scope == FragmentScope::User {
        // The legacy inline profile was generated with the PNG icon
        // selection, not the fragment's `.ico`: reconstruct the
        // comparison profile with that selection, or the exact match
        // in `remove_legacy_inline_profiles` never fires.
        let legacy_icon = legacy_icon_path(legacy_commandline);
        let _ = remove_legacy_inline_profiles(
            legacy_commandline,
            legacy_icon.as_deref(),
            candidate_settings_paths(),
        );
    }
    Ok(path)
}

/// The icon the pre-fragment installer embedded in the inline WT
/// profile: the PNG candidate selection (first existing file wins),
/// mirroring the base installer's `windows_terminal_icon_path`.
fn legacy_icon_path(commandline: &Path) -> Option<PathBuf> {
    let app_dir = commandline.parent()?;
    [
        app_dir.join("assets").join("niubash-icon-256.png"),
        app_dir.join("assets").join("niubash-icon.png"),
        app_dir.join("niubash-icon-256.png"),
        app_dir.join("niubash-icon.png"),
    ]
    .into_iter()
    .find(|path| path.is_file())
}

/// Testable fragment write at an explicit path.
pub fn install_niubash_fragment_at(
    commandline: &Path,
    icon: Option<&Path>,
    fragment_file: &Path,
) -> Result<()> {
    if let Some(parent) = fragment_file.parent() {
        fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    let formatted = serde_json::to_string_pretty(&fragment_json(commandline, icon))?;
    fs::write(fragment_file, format!("{formatted}\n"))
        .with_context(|| format!("write {}", fragment_file.display()))?;
    Ok(())
}

/// Remove legacy inline Niubash profiles that are byte-equivalent (as
/// JSON values) to the old generated entry. Returns the settings files
/// changed. Customised profiles (any differing field) are preserved.
pub fn remove_legacy_inline_profiles(
    commandline: &Path,
    icon: Option<&Path>,
    settings_paths: Vec<PathBuf>,
) -> Result<Vec<PathBuf>> {
    let legacy = niubash_profile(commandline, icon, None);
    let mut changed = Vec::new();
    for settings_path in settings_paths {
        if !settings_path.is_file() {
            continue;
        }
        let mut root = read_settings_or_default(&settings_path)?;
        let before = profiles_list(&root).map(|list| list.len()).unwrap_or(0);
        {
            let list = profiles_list_mut(&mut root);
            list.retain(|candidate| candidate != &legacy);
        }
        let after = profiles_list(&root).map(|list| list.len()).unwrap_or(0);
        if after != before {
            let formatted = serde_json::to_string_pretty(&root)?;
            fs::write(&settings_path, format!("{formatted}\n"))
                .with_context(|| format!("write {}", settings_path.display()))?;
            changed.push(settings_path);
        }
    }
    Ok(changed)
}

/// `--set-default` (design §7.2): the only remaining `settings.json`
/// write — set the *current user's* `defaultProfile` to the Niubash
/// GUID in each existing candidate settings file.
pub fn set_default_niubash_profile() -> Result<Vec<PathBuf>> {
    let mut updated = Vec::new();
    for settings_path in candidate_settings_paths() {
        if !settings_path.is_file() {
            continue;
        }
        let mut root = read_settings_or_default(&settings_path)?;
        root.as_object_mut()
            .expect("settings root is an object")
            .insert("defaultProfile".to_string(), json!(NIU_PROFILE_GUID));
        let formatted = serde_json::to_string_pretty(&root)?;
        fs::write(&settings_path, format!("{formatted}\n"))
            .with_context(|| format!("write {}", settings_path.display()))?;
        updated.push(settings_path);
    }
    Ok(updated)
}

/// Set `font.face` on an existing Niubash profile without creating one.
/// Settings files without the profile are left untouched.
pub fn set_niubash_profile_font(face: &str) -> Result<ProfileInstallSummary> {
    let mut summary = ProfileInstallSummary::default();
    for settings_path in candidate_settings_paths() {
        if !settings_path.is_file() {
            summary.skipped.push(settings_path);
            continue;
        }
        let mut root = read_settings_or_default(&settings_path)?;
        if !niubash_profile_exists(&root) {
            summary.skipped.push(settings_path);
            continue;
        }
        set_profile_font(&mut root, face);
        let formatted = serde_json::to_string_pretty(&root)?;
        fs::write(&settings_path, format!("{formatted}\n"))
            .with_context(|| format!("write {}", settings_path.display()))?;
        summary.updated.push(settings_path);
    }
    Ok(summary)
}

pub fn install_niubash_profile_in_settings<I>(
    commandline: &Path,
    icon: Option<&Path>,
    set_default: bool,
    font_face: Option<&str>,
    settings_paths: I,
) -> Result<ProfileInstallSummary>
where
    I: IntoIterator<Item = PathBuf>,
{
    let mut summary = ProfileInstallSummary::default();

    for settings_path in settings_paths {
        let should_write =
            settings_path.is_file() || settings_path.parent().is_some_and(|parent| parent.is_dir());
        if !should_write {
            summary.skipped.push(settings_path);
            continue;
        }

        let mut root = read_settings_or_default(&settings_path)?;
        upsert_profile(&mut root, commandline, icon, set_default, font_face);
        let formatted = serde_json::to_string_pretty(&root)?;
        if let Some(parent) = settings_path.parent() {
            fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
        }
        fs::write(&settings_path, format!("{formatted}\n"))
            .with_context(|| format!("write {}", settings_path.display()))?;
        summary.updated.push(settings_path);
    }

    Ok(summary)
}

/// True when a Niubash profile exists in at least one candidate WT
/// settings.json on this machine. The shortcut form (niubash#211) gates its
/// `wt.exe -p` branch on this: `wt -p` against an unregistered profile name
/// errors out, so a machine whose profile install was skipped (or whose
/// settings directories never appeared) must keep the conhost baseline.
pub fn niubash_profile_registered() -> bool {
    niubash_profile_registered_in(&candidate_settings_paths())
}

/// Testable form of [`niubash_profile_registered`]: checks explicit
/// settings paths, so tests can stage stable + Preview layouts.
pub fn niubash_profile_registered_in(settings_paths: &[PathBuf]) -> bool {
    settings_paths
        .iter()
        .filter(|path| path.is_file())
        .any(|path| {
            read_settings_or_default(path)
                .map(|root| niubash_profile_exists(&root))
                .unwrap_or(false)
        })
}

fn candidate_settings_paths() -> Vec<PathBuf> {
    let Some(local_app_data) = dirs::data_local_dir() else {
        return Vec::new();
    };

    vec![
        local_app_data
            .join("Packages")
            .join("Microsoft.WindowsTerminal_8wekyb3d8bbwe")
            .join("LocalState")
            .join("settings.json"),
        local_app_data
            .join("Packages")
            .join("Microsoft.WindowsTerminalPreview_8wekyb3d8bbwe")
            .join("LocalState")
            .join("settings.json"),
        local_app_data
            .join("Microsoft")
            .join("Windows Terminal")
            .join("settings.json"),
    ]
}

fn read_settings_or_default(settings_path: &Path) -> Result<Value> {
    if !settings_path.is_file() {
        return Ok(default_settings());
    }

    let raw = fs::read_to_string(settings_path)
        .with_context(|| format!("read {}", settings_path.display()))?;
    if raw.trim().is_empty() {
        return Ok(default_settings());
    }

    let parsed: Value =
        serde_json::from_str(&raw).with_context(|| format!("parse {}", settings_path.display()))?;
    if parsed.is_object() {
        Ok(parsed)
    } else {
        Ok(default_settings())
    }
}

fn default_settings() -> Value {
    json!({
        "$schema": "https://aka.ms/terminal-profiles-schema",
        "profiles": {
            "list": []
        }
    })
}

fn upsert_profile(
    root: &mut Value,
    commandline: &Path,
    icon: Option<&Path>,
    set_default: bool,
    font_face: Option<&str>,
) {
    let profile = niubash_profile(commandline, icon, font_face);

    {
        let list = profiles_list_mut(root);
        if let Some(existing) = list.iter_mut().find(|candidate| {
            candidate
                .get("guid")
                .and_then(Value::as_str)
                .is_some_and(|guid| guid.eq_ignore_ascii_case(NIU_PROFILE_GUID))
                || candidate
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|name| name.eq_ignore_ascii_case(PROFILE_NAME))
        }) {
            merge_profile(existing, profile);
        } else {
            list.push(profile);
        }
    }

    if set_default || has_invalid_default_profile(root) {
        root.as_object_mut()
            .expect("settings root is an object")
            .insert("defaultProfile".to_string(), json!(NIU_PROFILE_GUID));
    }
}

fn niubash_profile(commandline: &Path, icon: Option<&Path>, font_face: Option<&str>) -> Value {
    let mut profile = json!({
        "guid": NIU_PROFILE_GUID,
        "name": PROFILE_NAME,
        "commandline": commandline.to_string_lossy(),
        "startingDirectory": "%USERPROFILE%",
        "hidden": false
    });

    if let Some(icon) = icon {
        profile
            .as_object_mut()
            .expect("profile is an object")
            .insert("icon".to_string(), json!(icon.to_string_lossy()));
    }
    if let Some(face) = font_face {
        profile
            .as_object_mut()
            .expect("profile is an object")
            .insert("font".to_string(), json!({ "face": face }));
    }

    profile
}

fn niubash_profile_exists(root: &Value) -> bool {
    profiles_list(root).into_iter().flatten().any(|profile| {
        profile
            .get("guid")
            .and_then(Value::as_str)
            .is_some_and(|guid| guid.eq_ignore_ascii_case(NIU_PROFILE_GUID))
            || profile
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| name.eq_ignore_ascii_case(PROFILE_NAME))
    })
}

fn set_profile_font(root: &mut Value, face: &str) {
    let list = profiles_list_mut(root);
    if let Some(existing) = list.iter_mut().find(|candidate| {
        candidate
            .get("guid")
            .and_then(Value::as_str)
            .is_some_and(|guid| guid.eq_ignore_ascii_case(NIU_PROFILE_GUID))
            || candidate
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| name.eq_ignore_ascii_case(PROFILE_NAME))
    }) {
        let profile = ensure_object(existing);
        profile.insert("font".to_string(), json!({ "face": face }));
    }
}

fn merge_profile(existing: &mut Value, updates: Value) {
    let existing = ensure_object(existing);
    let updates = updates
        .as_object()
        .expect("profile updates should be an object");
    for (key, value) in updates {
        existing.insert(key.clone(), value.clone());
    }
}

fn profiles_list_mut(root: &mut Value) -> &mut Vec<Value> {
    let root_object = ensure_object(root);
    let profiles = root_object
        .entry("profiles".to_string())
        .or_insert_with(|| json!({ "list": [] }));

    if profiles.is_array() {
        return profiles.as_array_mut().expect("profiles is array");
    }

    let profiles_object = ensure_object(profiles);
    profiles_object
        .entry("list".to_string())
        .or_insert_with(|| json!([]));
    profiles_object
        .get_mut("list")
        .expect("profiles list exists")
        .as_array_mut()
        .expect("profiles list is array")
}

fn has_invalid_default_profile(root: &Value) -> bool {
    let Some(default_profile) = root.get("defaultProfile").and_then(Value::as_str) else {
        return false;
    };
    let default_profile = default_profile.trim();
    !default_profile.is_empty() && !profile_guid_exists(root, default_profile)
}

fn profile_guid_exists(root: &Value, guid: &str) -> bool {
    profiles_list(root).into_iter().flatten().any(|profile| {
        profile
            .get("guid")
            .and_then(Value::as_str)
            .is_some_and(|candidate| candidate.eq_ignore_ascii_case(guid))
    })
}

fn profiles_list(root: &Value) -> Option<&Vec<Value>> {
    let profiles = root.get("profiles")?;
    if let Some(list) = profiles.as_array() {
        return Some(list);
    }
    profiles.get("list")?.as_array()
}

fn ensure_object(value: &mut Value) -> &mut Map<String, Value> {
    if !value.is_object() {
        *value = Value::Object(Map::new());
    }
    value.as_object_mut().expect("value is object")
}

#[cfg(test)]
#[path = "windows_terminal_tests.rs"]
mod windows_terminal_tests;
