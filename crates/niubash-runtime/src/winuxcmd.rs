//! winuxcmd integration via PATH injection.
//!
//! rubash's `Executor` looks up external commands via `find_user_command()`,
//! which walks `PATH`. PATH integration is the default, the fallback, and the
//! equivalence reference: we prepend the directory containing `winuxcmd.exe`
//! to the process `PATH` so rubash finds it first.

use std::path::{Path, PathBuf};

#[cfg(windows)]
use anyhow::Context;
use anyhow::{anyhow, Result};

use crate::shell_links::{file_identity, same_file_bytes, FileIdentity};

/// Locate `winuxcmd.exe` by checking, in order:
///   1. `$WINUXCMD_PATH` env var (file or directory)
///   2. `<exe_dir>/usr/bin/winuxcmd.exe`
///   3. `<exe_dir>/winuxcmd/usr/bin/winuxcmd.exe`
///   4. `<exe_dir>/utils/winuxcmd/usr/bin/winuxcmd.exe`
///   5. legacy flat locations and `winuxcmd.exe` on `PATH`
pub fn find_winuxcmd() -> Option<PathBuf> {
    find_winuxcmd_with_report().found
}

/// Locate the installation root implied by [`find_winuxcmd`], handling
/// `<root>\bin\winuxcmd.exe` PATH entries alongside `<root>\usr\bin\winuxcmd.exe`.
#[cfg(windows)]
pub(crate) fn find_winuxcmd_root() -> Option<PathBuf> {
    let report = find_winuxcmd_with_report();
    let exe = report.found.as_deref()?;
    if let Some(root) = report.root {
        return Some(root);
    }
    Some(winuxcmd_root_from_exe(exe))
}

#[cfg(windows)]
fn winuxcmd_root_from_exe(exe: &Path) -> PathBuf {
    let root = installation_root(exe);
    if exe
        .parent()
        .is_some_and(|dir| dir.file_name().is_some_and(|name| name == "bin"))
    {
        if let Some(parent) = exe.parent().and_then(Path::parent) {
            if parent.join("usr/bin/winuxcmd.exe").is_file()
                || parent.join("opt/niugit").is_dir()
                || parent.join("bin/git.exe").is_file()
            {
                return parent.to_path_buf();
            }
        }
    }
    root
}

#[derive(Debug)]
struct WinuxCmdSearchReport {
    found: Option<PathBuf>,
    /// Installation root implied by the candidate that matched. A candidate
    /// knows the layout it describes, so nothing has to probe the filesystem:
    /// `<root>\usr\bin\winuxcmd.exe`, `<root>\winuxcmd.exe` and
    /// `<root>\bin\winuxcmd.exe` (the PATH entry link) all imply their own
    /// root, while `<x>\winuxcmd\usr\bin\winuxcmd.exe` implies
    /// `<x>\winuxcmd`.
    root: Option<PathBuf>,
    checked: Vec<String>,
}

fn find_winuxcmd_with_report() -> WinuxCmdSearchReport {
    let override_path = std::env::var("WINUXCMD_PATH").ok().map(PathBuf::from);
    // niubash#352: every bundled layout puts `winuxcmd.exe` beside a
    // Windows `niu.exe`, so off Windows no candidate can ever match — yet
    // the ancestor walk cost every shell start up to 7 names x 7 levels of
    // stat calls (49 on a Termux prefix), with nothing to find. An explicit
    // `WINUXCMD_PATH` override is still honored on every target.
    let exe_dir = if cfg!(windows) {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
    } else {
        None
    };

    find_winuxcmd_with_report_from_sources(
        override_path.as_deref(),
        exe_dir.as_deref(),
        find_winuxcmd_on_path,
    )
}

fn find_winuxcmd_with_report_from_sources<F>(
    override_path: Option<&Path>,
    exe_dir: Option<&Path>,
    path_lookup: F,
) -> WinuxCmdSearchReport
where
    F: FnOnce(&mut Vec<String>) -> Option<PathBuf>,
{
    let mut checked = Vec::new();

    // 1. WINUXCMD_PATH override
    if let Some(path) = override_path {
        checked.extend(override_search_descriptions(path));
        if let Some(exe) = resolve_winuxcmd_override(path) {
            return WinuxCmdSearchReport {
                found: Some(exe),
                root: None,
                checked,
            };
        }
    }

    // 2/3/4. Relative to current executable
    if let Some(exe_dir) = exe_dir {
        for candidate in bundled_winuxcmd_candidates(exe_dir) {
            checked.push(candidate.path.display().to_string());
            if candidate.path.is_file() {
                return WinuxCmdSearchReport {
                    found: Some(candidate.path),
                    root: Some(candidate.root),
                    checked,
                };
            }
        }
    }

    // 5. PATH lookup with an in-process walk on Windows (no child: a
    // `where.exe` spawn here would claim a hidden session console on
    // console-less hosts — see find_winuxcmd_on_path)
    if let Some(exe) = path_lookup(&mut checked) {
        return WinuxCmdSearchReport {
            found: Some(exe),
            root: None,
            checked,
        };
    }

    WinuxCmdSearchReport {
        found: None,
        root: None,
        checked,
    }
}

fn find_winuxcmd_on_path(checked: &mut Vec<String>) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        // niubash#451/#462: this probe runs on EVERY shell startup
        // (`Shell::new*` -> `prepare_winuxcmd_with_override`), including
        // console-less `niu -c` sessions that never execute an external
        // command. Spawning `where.exe` here used to claim the session's
        // hidden console (via `suppress_orphan_console`'s
        // `try_alloc_hidden_console`) — or burn its own transient conhost —
        // so a pure-builtin session allocated 1 conhost.exe and tripped the
        // `detached_builtin_only_session_allocates_zero_conhosts` gate.
        // `where.exe winuxcmd.exe` is just an ordered file-existence walk,
        // so do it in-process: same result, no child, no console, no
        // ~30 ms spawn tax.
        checked.push("PATH lookup for winuxcmd.exe (in-process walk)".to_string());
        let exe = find_file_in_path_dirs("winuxcmd.exe");
        if let Some(path) = exe.as_ref() {
            checked.push(path.display().to_string());
        }
        exe
    }

    #[cfg(not(windows))]
    {
        checked.push("PATH lookup for winuxcmd.exe is only available on Windows".to_string());
        None
    }
}

/// `where.exe <name>` without the child: current directory first, then PATH
/// in order (an empty entry names the current directory — `cmd.exe`
/// semantics, same as `where.exe`), first exact-name file wins. Pure
/// filesystem checks, so it is safe on a console-less host where a spawn
/// would claim a hidden session console (niubash#451/#462).
#[cfg(windows)]
pub(crate) fn find_file_in_path_dirs(file_name: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        dirs.push(cwd);
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if dir.as_os_str().is_empty() {
                if let Ok(cwd) = std::env::current_dir() {
                    dirs.push(cwd);
                }
            } else {
                dirs.push(dir);
            }
        }
    }
    dirs.into_iter()
        .map(|dir| dir.join(file_name))
        .find(|candidate| candidate.is_file())
}

/// Prepend the directory containing `winuxcmd.exe` to `PATH` so rubash's
/// command lookup finds winuxcmd-provided coreutils first. Returns the
/// directory that was injected, or an error if winuxcmd couldn't be found.
pub fn ensure_on_path() -> Result<PathBuf> {
    ensure_on_path_with_override(None)
}

/// Resolve the single WinuxCmd executable selected for this shell session.
///
/// Selection belongs to Niubash. Rubash receives the returned absolute path
/// and must not independently discover another dispatcher from PATH.
pub fn resolve_winuxcmd_with_override(override_path: Option<&Path>) -> Result<PathBuf> {
    Ok(find_winuxcmd_report_with_override(override_path)?
        .found
        .expect("checked above"))
}

/// The search report for an explicit override or the default discovery, with
/// the implied installation root when a bundled candidate matched.
fn find_winuxcmd_report_with_override(
    override_path: Option<&Path>,
) -> Result<WinuxCmdSearchReport> {
    match override_path {
        Some(path) => resolve_winuxcmd_override(path)
            .map(|exe| WinuxCmdSearchReport {
                found: Some(exe),
                // An override names a file or a directory, not a layout: the
                // root has to be derived from the path itself.
                root: None,
                checked: override_search_descriptions(path),
            })
            .ok_or_else(|| {
                anyhow!(
                    "configured winuxcmd path '{}' does not point to winuxcmd.exe or a containing directory; checked: {}",
                    path.display(),
                    format_checked_paths(&override_search_descriptions(path))
                )
            }),
        None => {
            let report = find_winuxcmd_with_report();
            if report.found.is_some() {
                return Ok(report);
            }
            Err(anyhow!(
                "winuxcmd.exe not found; checked: {}",
                format_checked_paths(&report.checked)
            ))
        }
    }
}

/// Resolve the selected executable, activate its command links if needed, and
/// prepend exactly its containing directory to the process PATH.
pub fn prepare_winuxcmd_with_override(override_path: Option<&Path>) -> Result<PathBuf> {
    let report = find_winuxcmd_report_with_override(override_path)?;
    let exe = report.found.clone().expect("checked above");
    let root = report
        .root
        .clone()
        .unwrap_or_else(|| installation_root(&exe));
    // niubash#352: this is the costliest startup stage on Windows (it is
    // all filesystem probes), so NIU_TRACE_STARTUP splits it by step; the
    // caller's `winuxcmd selected` tick closes the credential-seed step.
    crate::startup_trace::tick("winuxcmd: located");
    // niubash#1110: capture the PATH this session inherited before the
    // injection below rewrites it — the #1067 credential seed's gate
    // rebuilds the effective (post-injection) PATH from it.
    #[cfg(windows)]
    let inherited_path = std::env::var("PATH").unwrap_or_default();
    auto_activate_bundled_winuxcmd(&exe);
    crate::startup_trace::tick("winuxcmd: links verified");
    prepend_root_dirs_to_path(&root, &exe)?;
    prepend_session_link_dirs(&exe);
    crate::startup_trace::tick("winuxcmd: PATH injected");
    #[cfg(windows)]
    seed_niugit_credential_helper(&root, &exe, &inherited_path);
    Ok(exe)
}

/// The installation root for the selected executable, preferring the root
/// implied by the layout that matched over re-deriving it from the path.
fn installation_root_for_report(report: &WinuxCmdSearchReport, exe: &Path) -> PathBuf {
    report
        .root
        .clone()
        .unwrap_or_else(|| installation_root(exe))
}

/// Same as `ensure_on_path`, but an explicit config override takes precedence.
/// The override may point either to `winuxcmd.exe` or to its containing dir.
pub fn ensure_on_path_with_override(override_path: Option<&Path>) -> Result<PathBuf> {
    let report = find_winuxcmd_report_with_override(override_path)?;
    let exe = report.found.clone().expect("checked above");
    let root = installation_root_for_report(&report, &exe);
    auto_activate_bundled_winuxcmd(&exe);
    prepend_root_dirs_to_path(&root, &exe)?;
    prepend_session_link_dirs(&exe);
    Ok(root.join("usr").join("bin"))
}

/// The root that owns this session's link family. A packaged (MSIX)
/// install keeps its own tree read-only, so command links materialize in
/// the per-package writable root — the same root `prepare_shell_root`
/// prepares (`NIU_ROOT`). Everywhere else links live in the installation
/// root beside `winuxcmd.exe` (niubash#495). Windows-only at compile
/// time: its only consumer is the activation path's `wpm links rebuild`
/// block, which is itself Windows-only.
#[cfg(windows)]
fn session_links_root(exe: &Path) -> PathBuf {
    crate::msix::session_writable_root().unwrap_or_else(|| installation_root(exe))
}

/// The directory carrying the session's command links: `<root>\usr\bin`
/// under MSIX, the executable's own directory otherwise (exactly the
/// location the unpackaged contract always used).
fn session_link_bin(exe: &Path) -> PathBuf {
    if let Some(root) = crate::msix::session_writable_root() {
        return root.join("usr").join("bin");
    }
    exe.parent().map(Path::to_path_buf).unwrap_or_default()
}

/// Return the real installation root for a selected WinuxCmd executable.
pub fn installation_root(exe: &Path) -> PathBuf {
    let Some(bin_dir) = exe.parent() else {
        return PathBuf::new();
    };
    if bin_dir.file_name().is_some_and(|name| name == "bin") {
        let parent = bin_dir.parent().unwrap_or(bin_dir);
        if parent.file_name().is_some_and(|name| name == "usr") {
            return parent.parent().unwrap_or(parent).to_path_buf();
        }
        if parent.file_name().is_some_and(|name| name == "local")
            && parent
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|name| name == "usr")
        {
            return parent
                .parent()
                .and_then(Path::parent)
                .unwrap_or(parent)
                .to_path_buf();
        }
    }
    bin_dir.to_path_buf()
}

/// How far above the running executable the bundled tree may live. `niu.exe` is
/// hardlinked into `<root>\bin` (the PATH entry directory), into the winuxcmd
/// root's own `bin`, and - for the agent/editor entry points - one or two levels
/// beside the installation, so a handful of levels covers every supported
/// layout while keeping discovery deterministic and bounded.
const MAX_BUNDLED_ANCESTOR_LEVELS: usize = 6;

/// A WinuxCmd executable a bundled layout may contain, with the installation
/// root that layout implies.
#[derive(Debug, Clone, PartialEq, Eq)]
struct BundledCandidate {
    path: PathBuf,
    root: PathBuf,
}

fn bundled_winuxcmd_candidates(exe_dir: &Path) -> Vec<BundledCandidate> {
    // (relative path, installation root relative to the same base)
    const RELATIVE: [(&str, &str); 7] = [
        ("usr/bin/winuxcmd.exe", ""),
        ("winuxcmd.exe", ""),
        // The PATH entry link wpm creates: <root>\bin\winuxcmd.exe. Without
        // this shape a shell hardlinked beside it would resolve winuxcmd.exe
        // and then treat `bin` as the installation root, losing usr\bin.
        ("bin/winuxcmd.exe", ""),
        ("winuxcmd/usr/bin/winuxcmd.exe", "winuxcmd"),
        ("winuxcmd/winuxcmd.exe", "winuxcmd"),
        ("utils/winuxcmd/usr/bin/winuxcmd.exe", "utils/winuxcmd"),
        ("utils/winuxcmd/winuxcmd.exe", "utils/winuxcmd"),
    ];

    let mut candidates = Vec::new();
    let mut base = Some(exe_dir);
    let mut level = 0;
    while let Some(current) = base {
        for (rel, root_rel) in RELATIVE {
            candidates.push(BundledCandidate {
                path: current.join(rel),
                root: if root_rel.is_empty() {
                    current.to_path_buf()
                } else {
                    current.join(root_rel)
                },
            });
        }
        if level >= MAX_BUNDLED_ANCESTOR_LEVELS {
            break;
        }
        // `parent()` of a volume root is None, and of a relative dir like
        // "bundle" is Some(""): both end the walk.
        base = current
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty() && *parent != current);
        level += 1;
    }
    candidates
}

fn override_search_descriptions(path: &Path) -> Vec<String> {
    if path.is_dir() {
        vec![
            path.join("usr/bin/winuxcmd.exe").display().to_string(),
            path.join("winuxcmd.exe").display().to_string(),
        ]
    } else {
        vec![path.display().to_string()]
    }
}

fn format_checked_paths(paths: &[String]) -> String {
    if paths.is_empty() {
        "(none)".to_string()
    } else {
        paths.join(", ")
    }
}

fn resolve_winuxcmd_override(path: &Path) -> Option<PathBuf> {
    if path.is_file()
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .map(|name| name.eq_ignore_ascii_case("winuxcmd.exe"))
            .unwrap_or(false)
    {
        return Some(path.to_path_buf());
    }

    if path.is_dir() {
        for relative in ["usr/bin/winuxcmd.exe", "winuxcmd.exe"] {
            let candidate = path.join(relative);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}

/// Directories one installation contributes to PATH, in POSIX order. A tree
/// whose executable sits below the root injects all four; a portable layout
/// that keeps `winuxcmd.exe` next to its tools injects only that directory.
fn injected_path_dirs(root: &Path, exe: &Path) -> Vec<PathBuf> {
    let exe_dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    if root.as_os_str().is_empty() || root == exe_dir {
        return vec![exe_dir];
    }
    vec![
        root.join("usr/local/bin"),
        root.join("usr/bin"),
        root.join("bin"),
        root.to_path_buf(),
    ]
}

fn prepend_root_dirs_to_path(root: &Path, exe: &Path) -> Result<PathBuf> {
    let exe_dir = exe
        .parent()
        .ok_or_else(|| anyhow!("winuxcmd.exe has no parent directory"))?
        .to_path_buf();

    // niubash#1144 §4.3: a per-machine install injects BOTH layers, user
    // block first (machine block first under
    // `WPM_SCOPE_PRIORITY=machine`); the pair sits before the inherited
    // PATH, or after it under `NIU_USER_PATH_FIRST=1`, with its internal
    // order preserved either way. Invalid priority values are ignored
    // here and flagged by `niu doctor`.
    #[cfg(windows)]
    if let Some(app_root) = root.parent() {
        if crate::install_scope::InstallScope::of(app_root)
            == crate::install_scope::InstallScope::AllUsers
        {
            if let Some(user_root) = crate::dual_layer::user_root() {
                let priority = crate::dual_layer::ScopePriority::parse(
                    std::env::var("WPM_SCOPE_PRIORITY").ok().as_deref(),
                )
                .unwrap_or(crate::dual_layer::ScopePriority::User);
                let blocks =
                    crate::dual_layer::session_path_blocks(&user_root, root, app_root, priority);
                let current_path = std::env::var("PATH").unwrap_or_default();
                let new_path = if user_path_first() {
                    path_with_dirs_appended(&current_path, &blocks)
                } else {
                    path_with_dirs_prepended(&current_path, &blocks)
                };
                if new_path != current_path {
                    std::env::set_var("PATH", &new_path);
                }
                log::debug!(
                    "dual-layer PATH injected (user root {}, machine root {})",
                    user_root.display(),
                    root.display()
                );
                return Ok(exe_dir);
            }
        }
    }

    let dirs = injected_path_dirs(root, exe);

    let current_path = std::env::var("PATH").unwrap_or_default();
    // Default: the bundled dirs prepend, so bundled commands win every
    // name (niubash#1050 ruling, 2026-11-24 — the #1054 directory
    // promotion is deleted). `NIU_USER_PATH_FIRST=1` is the single
    // escape hatch: the bundled dirs append behind the inherited PATH
    // instead, so the user's own PATH order wins wholesale while the
    // bundled commands stay reachable as a fallback.
    let new_path = if user_path_first() {
        path_with_dirs_appended(&current_path, &dirs)
    } else {
        path_with_dirs_prepended(&current_path, &dirs)
    };
    if new_path == current_path {
        return Ok(exe_dir);
    }
    // On Windows, `std::env::set_var` normalizes "PATH" to "Path".
    // Rubash internally uses `env_vars.get("PATH")` (all caps), which
    // is case-sensitive in the HashMap. Force the all-caps entry so rubash
    // can find it.
    #[cfg(windows)]
    std::env::set_var("PATH", &new_path);
    #[cfg(not(windows))]
    std::env::set_var("PATH", &new_path);
    log::debug!("winuxcmd PATH injected from: {}", root.display());
    Ok(exe_dir)
}

/// Under MSIX the link family sits in the writable per-package root, not
/// the read-only install tree. Its PATH dirs go ahead of the package's —
/// session-resolved applets and wpm-managed shims win — without stripping
/// the package dirs the flat payloads (git.exe, rg.exe, …) still ride in
/// (niubash#495). Non-packaged installs are a no-op here.
fn prepend_session_link_dirs(exe: &Path) {
    let Some(links_root) = crate::msix::session_writable_root() else {
        return;
    };
    let dirs = injected_path_dirs(&links_root, exe);
    let current_path = std::env::var("PATH").unwrap_or_default();
    let new_path = path_with_dirs_prepended_impl(&current_path, &dirs, false);
    if new_path == current_path {
        return;
    }
    std::env::set_var("PATH", &new_path);
    log::debug!("msix session PATH injected from: {}", links_root.display());
}

/// The `NIU_USER_PATH_FIRST` escape hatch (niubash#1050): only the
/// exact value `1` flips PATH priority; unset, `0`, or anything else
/// keeps the bundled-first default.
fn user_path_first() -> bool {
    std::env::var("NIU_USER_PATH_FIRST")
        .map(|value| value.trim() == "1")
        .unwrap_or(false)
}

#[path = "winuxcmd_niugit.rs"]
mod niugit;

#[cfg(test)]
pub(crate) use niugit::format_git_credential_helper_command;
#[cfg(any(windows, test))]
pub(crate) use niugit::gitconfig_has_unscoped_credential_helper;
#[cfg(windows)]
use niugit::seed_niugit_credential_helper;
pub(crate) use niugit::ResolvedNiugitCredentialHelper;
#[cfg(windows)]
pub(crate) use niugit::{
    bundled_niugit_exe, git_config_global_disabled, has_bundled_niugit,
    resolve_niugit_credential_helper_detail, user_gitconfig_has_credential_helper,
};
#[cfg(test)]
use niugit::{
    credential_seed_allowed_on_effective_path, credential_seed_allowed_on_session_path,
    first_git_dir_is_bundled, host_gcm_candidates_from_env,
};

/// `current_path` with `dirs` appended behind it, in order. Existing
/// occurrences of the appended dirs are dropped first, so re-injection
/// never duplicates them; every other entry keeps its place — in
/// user-first mode the inherited order is the user's decision, taken
/// whole.
fn path_with_dirs_appended(current_path: &str, dirs: &[PathBuf]) -> String {
    let desired = dirs
        .iter()
        .map(|dir| comparable_path_entry(&dir.to_string_lossy()))
        .collect::<Vec<_>>();
    let mut parts: Vec<String> = current_path
        .split(path_list_separator())
        .filter_map(|entry| {
            let entry = entry.trim();
            let comparable = comparable_path_entry(entry);
            (!entry.is_empty() && !desired.iter().any(|dir| dir == &comparable))
                .then(|| entry.to_string())
        })
        .collect();
    for dir in dirs {
        parts.push(dir.to_string_lossy().to_string());
    }
    parts.join(&path_list_separator().to_string())
}

fn path_with_dirs_prepended(current_path: &str, dirs: &[PathBuf]) -> String {
    path_with_dirs_prepended_impl(current_path, dirs, true)
}

fn path_with_dirs_prepended_impl(
    current_path: &str,
    dirs: &[PathBuf],
    strip_winuxcmd_entries: bool,
) -> String {
    let desired = dirs
        .iter()
        .map(|dir| comparable_path_entry(&dir.to_string_lossy()))
        .collect::<Vec<_>>();
    let mut parts: Vec<String> = current_path
        .split(path_list_separator())
        .filter_map(|entry| {
            let entry = entry.trim();
            let comparable = comparable_path_entry(entry);
            (!entry.is_empty()
                && !desired.iter().any(|dir| dir == &comparable)
                && !(strip_winuxcmd_entries && is_winuxcmd_installation_entry(entry)))
            .then(|| entry.to_string())
        })
        .collect();
    for dir in dirs.iter().rev() {
        parts.insert(0, dir.to_string_lossy().to_string());
    }
    parts.join(&path_list_separator().to_string())
}

#[cfg(all(test, windows))]
fn path_with_dir_prepended(current_path: &str, dir: &str) -> String {
    let mut parts: Vec<String> = current_path
        .split(path_list_separator())
        .filter_map(|entry| {
            let entry = entry.trim();
            (!entry.is_empty()
                && !path_entries_equal(entry, dir)
                && !is_winuxcmd_installation_entry(entry))
            .then(|| entry.to_string())
        })
        .collect();
    parts.insert(0, dir.to_string());
    parts.join(&path_list_separator().to_string())
}

fn is_winuxcmd_installation_entry(entry: &str) -> bool {
    #[cfg(windows)]
    {
        let path = PathBuf::from(entry.trim_matches('"'));
        path.join("winuxcmd.exe").is_file() || path.join("usr/bin/winuxcmd.exe").is_file()
    }

    #[cfg(not(windows))]
    {
        let _ = entry;
        false
    }
}

#[cfg(all(test, windows))]
fn path_starts_with_dir(current_path: &str, dir: &str) -> bool {
    current_path
        .split(path_list_separator())
        .next()
        .map(|entry| path_entries_equal(entry.trim(), dir))
        .unwrap_or(false)
}

#[cfg(all(test, windows))]
fn path_entries_equal(left: &str, right: &str) -> bool {
    comparable_path_entry(left) == comparable_path_entry(right)
}

fn comparable_path_entry(value: &str) -> String {
    let mut normalized = value.trim_matches('"').replace('\\', "/");
    while normalized.len() > 3 && normalized.ends_with('/') {
        normalized.pop();
    }
    if cfg!(windows) {
        normalized.to_ascii_lowercase()
    } else {
        normalized
    }
}

fn path_list_separator() -> char {
    if cfg!(windows) {
        ';'
    } else {
        ':'
    }
}

include!("winuxcmd_bundled.rs");

#[path = "winuxcmd_shims.rs"]
mod winuxcmd_shims;
pub use winuxcmd_shims::{
    bundled_shim_shape_violations, reconcile_bundled_shims, reconcile_env_faces,
};
#[cfg(all(test, windows))]
use winuxcmd_shims::{civil_from_days, move_to_backup};

/// True when the resolved winuxcmd install already has its command links
/// (`ls.exe`, `cat.exe`, …) in place. Used by the setup wizard's preflight
/// check; activation itself runs automatically at shell startup.
pub fn command_links_ready() -> bool {
    find_winuxcmd()
        .map(|exe| has_required_command_links(&session_link_bin(&exe), &exe))
        .unwrap_or(false)
}

/// Run `winuxcmd.exe --version` and return the first line of stdout.
pub fn version() -> Option<String> {
    let exe = find_winuxcmd()?;
    let out = crate::console_guard::suppressed_command(&exe)
        .arg("--version")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines().next().map(|s| s.to_string())
}

/// List all commands provided by winuxcmd by scanning its directory for
/// sibling `*.exe` shims, or by invoking `winuxcmd.exe --list` if supported.
pub fn list_commands() -> Vec<String> {
    // Try `--list` first (forward-compat with future winuxcmd versions).
    if let Some(exe) = find_winuxcmd() {
        if let Ok(out) = crate::console_guard::suppressed_command(&exe)
            .arg("--list")
            .output()
        {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                let cmds: Vec<String> = text
                    .lines()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                if !cmds.is_empty() {
                    return cmds;
                }
            }
        }
    }

    // Fallback: scan the link directory for *.exe shims (under MSIX the
    // family lives in the writable root, not beside the package's
    // winuxcmd.exe — niubash#495).
    if let Some(exe) = find_winuxcmd() {
        let dir = session_link_bin(&exe);
        {
            if let Ok(entries) = std::fs::read_dir(&dir) {
                let mut cmds: Vec<String> = Vec::new();
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|s| s.eq_ignore_ascii_case("exe"))
                        .unwrap_or(false)
                    {
                        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                            if stem != "winuxcmd" {
                                cmds.push(stem.to_string());
                            }
                        }
                    }
                }
                cmds.sort();
                return cmds;
            }
        }
    }

    Vec::new()
}

// The winuxcmd installation/shim matrix is a Windows-only surface: the
// tests stage .exe payloads, drive-letter paths and hardlink semantics
// that do not exist off Windows.
#[cfg(all(test, windows))]
#[path = "winuxcmd_tests.rs"]
mod tests;

// Platform-neutral PATH-order tests: this module is NOT Windows-gated
// (unlike the `tests` module above, which stages .exe payloads and
// drive-letter paths), so the niubash#1050 nail runs on Linux CI and on
// the Linux verification legs as well as on Windows.
#[cfg(test)]
#[path = "winuxcmd_path_order_tests.rs"]
mod path_order_tests;
