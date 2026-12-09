//! winuxcmd integration via PATH injection.
//!
//! rubash's `Executor` looks up external commands via `find_user_command()`,
//! which walks `PATH`. PATH integration is the default, the fallback, and the
//! equivalence reference: we prepend the directory containing `winuxcmd.exe`
//! to the process `PATH` so rubash finds it first.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};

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

/// Seed a fallback `credential.helper` via `GIT_CONFIG_COUNT` when bundled
/// `niu-git` is the active `git` and the user has not configured one
/// (`niubash#1067`).
///
/// Precedence & safety:
/// - Skips when the first `git` on the session's effective PATH is a
///   foreign one (see `credential_seed_allowed`): the git the session
///   will actually run already carries its own `etc/gitconfig` and
///   helper. The verdict is read off the effective PATH — the
///   inherited PATH with niu's own injection applied to it, rebuilt
///   the same way `prepend_root_dirs_to_path` builds it
///   (niubash#1110). #1100 judged the inherited PATH alone, which
///   under the `#1050` bundled-first default vetoes the seed on every
///   machine with an external git installed even though the bundled
///   git is the session's git; the veto now fires only where the
///   user's git really does lead the session — under
///   `NIU_USER_PATH_FIRST=1` with a foreign git ahead of the appended
///   bundled dirs.
/// - Skips when `GIT_ASKPASS`, `GIT_CONFIG_NOSYSTEM`, or
///   `GIT_CONFIG_GLOBAL=NUL|/dev/null` is set, or when `GIT_CONFIG_PARAMETERS`
///   or `GIT_CONFIG_COUNT` already sets `credential.helper`.
/// - Skips when the user's global gitconfig (`GIT_CONFIG_GLOBAL`,
///   `~/.gitconfig`, or `$XDG_CONFIG_HOME/git/config`) already defines an
///   un-scoped `[credential] helper = ...` (including an empty `helper =`
///   reset). Scoped helpers such as `[credential "https://github.com"]` do not
///   suppress the fallback for other hosts.
/// - Prefers host `git-credential-manager.exe` (or legacy
///   `git-credential-manager-core.exe`) on `PATH` or in standard Windows
///   install paths, falling back to bundled `wincred` when present.
#[cfg(windows)]
fn seed_niugit_credential_helper(root: &Path, exe: &Path, inherited_path: &str) {
    if !has_bundled_niugit(root) || !credential_seed_allowed_for_session(root, exe, inherited_path)
    {
        return;
    }
    if env_blocks_credential_helper_seeding() {
        return;
    }
    if user_gitconfig_has_credential_helper() {
        return;
    }
    let Some(helper) = resolve_niugit_credential_helper(root) else {
        return;
    };
    let existing_count = match std::env::var("GIT_CONFIG_COUNT") {
        Ok(raw) if !raw.trim().is_empty() => match raw.trim().parse::<usize>() {
            Ok(n) => n,
            Err(_) => return,
        },
        _ => 0,
    };
    std::env::set_var("GIT_CONFIG_COUNT", (existing_count + 1).to_string());
    std::env::set_var(
        format!("GIT_CONFIG_KEY_{existing_count}"),
        "credential.helper",
    );
    std::env::set_var(format!("GIT_CONFIG_VALUE_{existing_count}"), &helper);
    log::debug!("seeded niu-git fallback credential.helper={helper} (niubash#1067)");
}

/// Which git an ordered PATH scan meets first, if any.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FirstGitVerdict {
    /// The first git-bearing entry lies within the bundled tree.
    Bundled,
    /// The first git-bearing entry is a foreign directory — a user git,
    /// or another installation's tree.
    Foreign,
    /// No entry holds a git at all.
    Absent,
}

/// First-hit scan over the PATH entries, walked in order; the first
/// entry holding a git decides the verdict.
#[cfg(any(windows, test))]
fn first_git_verdict(entries: &[&str], bundled_dirs: &[PathBuf]) -> FirstGitVerdict {
    let git_name = if cfg!(windows) { "git.exe" } else { "git" };
    for entry in entries {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let dir = PathBuf::from(entry.trim_matches('"'));
        if dir.join(git_name).is_file() {
            let in_bundled = bundled_dirs.iter().any(|bundled| {
                let entry_cmp = comparable_path_entry(entry);
                let ancestor_cmp = comparable_path_entry(&bundled.to_string_lossy());
                !ancestor_cmp.is_empty()
                    && (entry_cmp == ancestor_cmp
                        || entry_cmp.starts_with(&format!("{ancestor_cmp}/")))
            });
            return if in_bundled {
                FirstGitVerdict::Bundled
            } else {
                FirstGitVerdict::Foreign
            };
        }
    }
    FirstGitVerdict::Absent
}

/// `true` when the first git on the scanned entries is the bundled one;
/// `false` when it is a foreign directory — or when no entry holds a
/// git at all (no git resolves, so there is no bundled git to name).
/// Production judges through `first_git_verdict` directly (niubash#1100);
/// this boolean projection survives only as the surface the #1067 lib
/// pins assert against, so it is test-only — widening its cfg back to
/// `any(windows, test)` makes it dead code in the production build.
#[cfg(test)]
fn first_git_dir_is_bundled(entries: &[&str], bundled_dirs: &[PathBuf]) -> bool {
    first_git_verdict(entries, bundled_dirs) == FirstGitVerdict::Bundled
}

/// Whether the `#1067` credential seed may be planted, judged on the
/// given PATH entries. Only a foreign first git vetoes the seed: it
/// is the user's git, with its own `etc/gitconfig` and helper. A
/// bundled first git and no git at all (the bundled git niu injects
/// is about to be the only one) both allow it.
#[cfg(any(windows, test))]
fn credential_seed_allowed(entries: &[&str], bundled_dirs: &[PathBuf]) -> bool {
    first_git_verdict(entries, bundled_dirs) != FirstGitVerdict::Foreign
}

/// The `#1067` seed gate judged on the session's effective PATH
/// (niubash#1110): rebuild the PATH the session will actually run
/// with — the inherited PATH with the injected dirs applied the same
/// way `prepend_root_dirs_to_path` applies them (prepended by
/// default, appended under `NIU_USER_PATH_FIRST=1`) — and judge the
/// first git on that. #1100 judged the inherited PATH alone, so
/// under the bundled-first default any external git on the inherited
/// PATH vetoed the seed even though the bundled git leads the
/// session; the veto now fires only when a foreign git leads the
/// effective PATH.
#[cfg(any(windows, test))]
fn credential_seed_allowed_on_effective_path(
    inherited_path: &str,
    injected_dirs: &[PathBuf],
    user_first: bool,
) -> bool {
    credential_seed_allowed_on_session_path(
        inherited_path,
        injected_dirs,
        injected_dirs,
        user_first,
    )
}

/// The seed gate judged on an effective PATH whose injected dirs and
/// bundled-identity dirs differ (niubash#1144 §4.3): in a dual-layer
/// install the session PATH carries the session blocks — user block
/// first by default — while the *bundled* git is the machine tree's.
/// A user-layer git therefore leads the session without being the
/// bundled git, and must veto the seed exactly like any foreign git;
/// judging it against the machine dirs alone (the pre-#1144 gate)
/// never sees it and plants the seed for the user's own git.
#[cfg(any(windows, test))]
fn credential_seed_allowed_on_session_path(
    inherited_path: &str,
    session_dirs: &[PathBuf],
    bundled_dirs: &[PathBuf],
    user_first: bool,
) -> bool {
    let effective = if user_first {
        path_with_dirs_appended(inherited_path, session_dirs)
    } else {
        path_with_dirs_prepended(inherited_path, session_dirs)
    };
    let entries: Vec<&str> = effective.split(path_list_separator()).collect();
    credential_seed_allowed(&entries, bundled_dirs)
}

/// The dirs `prepend_root_dirs_to_path` injects for a dual-layer
/// (per-machine) install: the §4.3 session blocks for the invoking
/// user's layer and this machine tree. `None` for any other layout,
/// where the plain injected dirs are the session dirs.
#[cfg(windows)]
fn dual_layer_session_dirs(root: &Path) -> Option<Vec<PathBuf>> {
    let app_root = root.parent()?;
    if crate::install_scope::InstallScope::of(app_root)
        != crate::install_scope::InstallScope::AllUsers
    {
        return None;
    }
    let user_root = crate::dual_layer::user_root()?;
    let priority = crate::dual_layer::ScopePriority::parse(
        std::env::var("WPM_SCOPE_PRIORITY").ok().as_deref(),
    )
    .unwrap_or(crate::dual_layer::ScopePriority::User);
    Some(crate::dual_layer::session_path_blocks(
        &user_root, root, app_root, priority,
    ))
}

/// The seed gate for one session: the bundled identity set is the
/// selected installation's injected dirs (plus the MSIX session link
/// dirs, which the session prepends ahead of them); the session dirs
/// are what the session actually injects — the §4.3 dual-layer blocks
/// for a per-machine install, the injected dirs otherwise.
#[cfg(windows)]
fn credential_seed_allowed_for_session(root: &Path, exe: &Path, inherited_path: &str) -> bool {
    let mut bundled_dirs = injected_path_dirs(root, exe);
    if let Some(links_root) = crate::msix::session_writable_root() {
        let mut with_links = injected_path_dirs(&links_root, exe);
        with_links.extend(bundled_dirs);
        bundled_dirs = with_links;
    }
    let session_dirs = dual_layer_session_dirs(root).unwrap_or_else(|| bundled_dirs.clone());
    credential_seed_allowed_on_session_path(
        inherited_path,
        &session_dirs,
        &bundled_dirs,
        user_path_first(),
    )
}

#[cfg(windows)]
pub(crate) fn bundled_niugit_exe(root: &Path) -> Option<PathBuf> {
    [
        root.join("bin").join("git.exe"),
        root.join("usr").join("bin").join("git.exe"),
        root.join("opt")
            .join("niugit")
            .join("mingw64")
            .join("bin")
            .join("git.exe"),
    ]
    .into_iter()
    .find(|path| path.is_file())
}

#[cfg(windows)]
pub(crate) fn has_bundled_niugit(root: &Path) -> bool {
    bundled_niugit_exe(root).is_some()
}

#[cfg(windows)]
pub(crate) fn git_config_global_disabled() -> bool {
    if let Ok(global) = std::env::var("GIT_CONFIG_GLOBAL") {
        let trimmed = global.trim();
        if trimmed.eq_ignore_ascii_case("nul") || trimmed == "/dev/null" {
            return true;
        }
    }
    false
}

#[cfg(windows)]
fn env_blocks_credential_helper_seeding() -> bool {
    if std::env::var_os("GIT_ASKPASS").is_some_and(|v| !v.is_empty()) {
        return true;
    }
    if let Ok(nosys) = std::env::var("GIT_CONFIG_NOSYSTEM") {
        let trimmed = nosys.trim();
        if !trimmed.is_empty() && trimmed != "0" && !trimmed.eq_ignore_ascii_case("false") {
            return true;
        }
    }
    if git_config_global_disabled() {
        return true;
    }
    if let Ok(params) = std::env::var("GIT_CONFIG_PARAMETERS") {
        if params.to_ascii_lowercase().contains("credential.helper") {
            return true;
        }
    }
    if let Ok(raw_count) = std::env::var("GIT_CONFIG_COUNT") {
        let trimmed = raw_count.trim();
        if !trimmed.is_empty() {
            let Ok(count) = trimmed.parse::<usize>() else {
                return true;
            };
            for i in 0..count {
                if let Ok(key) = std::env::var(format!("GIT_CONFIG_KEY_{i}")) {
                    if key.trim().eq_ignore_ascii_case("credential.helper") {
                        return true;
                    }
                }
            }
        }
    }
    false
}

#[cfg(windows)]
pub(crate) fn user_gitconfig_has_credential_helper() -> bool {
    for path in user_gitconfig_paths() {
        if let Ok(contents) = std::fs::read_to_string(&path) {
            if gitconfig_has_unscoped_credential_helper(&contents) {
                return true;
            }
        }
    }
    false
}

#[cfg(windows)]
pub(crate) fn user_gitconfig_paths() -> Vec<PathBuf> {
    if let Ok(global) = std::env::var("GIT_CONFIG_GLOBAL") {
        let trimmed = global.trim();
        if !trimmed.is_empty() {
            return vec![PathBuf::from(trimmed)];
        }
    }
    let mut paths = Vec::new();
    let userprofile = std::env::var_os("USERPROFILE").map(PathBuf::from);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if let Some(ref up) = userprofile {
        paths.push(up.join(".gitconfig"));
    }
    if let Some(ref h) = home {
        let h_cfg = h.join(".gitconfig");
        if !paths.contains(&h_cfg) {
            paths.push(h_cfg);
        }
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        paths.push(PathBuf::from(xdg).join("git").join("config"));
    } else if let Some(base) = home.as_ref().or(userprofile.as_ref()) {
        paths.push(base.join(".config").join("git").join("config"));
    }
    paths
}

/// Returns `true` if the INI-style gitconfig text contains an un-scoped
/// `[credential]` section with a `helper` key (including an empty `helper =`
/// reset). Subsection headers like `[credential "https://github.com"]` do
/// not match.
#[cfg(any(windows, test))]
pub(crate) fn gitconfig_has_unscoped_credential_helper(contents: &str) -> bool {
    let mut in_credential_section = false;
    for raw_line in contents.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') {
            in_credential_section = line
                .strip_prefix('[')
                .and_then(|rest| rest.strip_suffix(']'))
                .is_some_and(|inner| inner.trim().eq_ignore_ascii_case("credential"));
            continue;
        }
        if in_credential_section {
            if let Some((key, _)) = line.split_once('=') {
                if key.trim().eq_ignore_ascii_case("helper") {
                    return true;
                }
            }
        }
    }
    false
}

#[cfg(any(windows, test))]
pub(crate) fn format_git_credential_helper_command(exe_path: &Path) -> String {
    let forward = exe_path.to_string_lossy().replace('\\', "/");
    let escaped = forward.replace('\'', "'\\''");
    format!("!'{escaped}'")
}

/// Resolved credential helper for bundled `niu-git`: either a host
/// Git Credential Manager executable or bundled `git-credential-wincred.exe`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ResolvedNiugitCredentialHelper {
    #[cfg_attr(not(windows), allow(dead_code))]
    HostGcm { value: String },
    #[cfg_attr(not(windows), allow(dead_code))]
    BundledWincred,
}

impl ResolvedNiugitCredentialHelper {
    pub(crate) fn config_value(&self) -> &str {
        match self {
            Self::HostGcm { value } => value.as_str(),
            Self::BundledWincred => "wincred",
        }
    }
}

#[cfg(windows)]
pub(crate) fn resolve_niugit_credential_helper_detail(
    root: &Path,
) -> Option<ResolvedNiugitCredentialHelper> {
    if let Some(gcm) = find_host_gcm_executable() {
        let value = format_git_credential_helper_command(&gcm);
        return Some(ResolvedNiugitCredentialHelper::HostGcm { value });
    }
    let bundled_wincred = root
        .join("opt")
        .join("niugit")
        .join("mingw64")
        .join("libexec")
        .join("git-core")
        .join("git-credential-wincred.exe");
    if bundled_wincred.is_file() {
        return Some(ResolvedNiugitCredentialHelper::BundledWincred);
    }
    None
}

#[cfg(windows)]
fn resolve_niugit_credential_helper(root: &Path) -> Option<String> {
    resolve_niugit_credential_helper_detail(root).map(|helper| helper.config_value().to_string())
}

#[cfg(windows)]
fn find_host_gcm_executable() -> Option<PathBuf> {
    if let Some(on_path) = find_file_in_path_dirs("git-credential-manager.exe") {
        return Some(on_path);
    }
    let candidates = host_gcm_candidates_from_env(
        std::env::var_os("ProgramFiles").as_deref(),
        std::env::var_os("ProgramFiles(x86)").as_deref(),
        std::env::var_os("LOCALAPPDATA").as_deref(),
        std::env::var_os("USERPROFILE").as_deref(),
    );
    candidates.into_iter().find(|path| path.is_file())
}

#[cfg(any(windows, test))]
fn host_gcm_candidates_from_env(
    program_files: Option<&std::ffi::OsStr>,
    program_files_x86: Option<&std::ffi::OsStr>,
    local_app_data: Option<&std::ffi::OsStr>,
    user_profile: Option<&std::ffi::OsStr>,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    // Git for Windows 2.56 moved its runtime prefix from mingw64 to
    // ucrt64 and GCM moved with it (niubash#1109); pre-2.56 installs
    // keep the mingw64 layout, so both prefixes are probed, current
    // (ucrt64) first.
    let git_rel_paths = [
        "Git/ucrt64/bin/git-credential-manager.exe",
        "Git/ucrt64/libexec/git-core/git-credential-manager.exe",
        "Git/mingw64/bin/git-credential-manager.exe",
        "Git/mingw64/libexec/git-core/git-credential-manager.exe",
        "Git/usr/bin/git-credential-manager.exe",
    ];
    let standalone_gcm_rel = "Git Credential Manager/git-credential-manager.exe";

    for base in [program_files, program_files_x86].into_iter().flatten() {
        let base_path = Path::new(base);
        for rel in git_rel_paths {
            candidates.push(base_path.join(rel));
        }
        candidates.push(base_path.join(standalone_gcm_rel));
    }
    if let Some(local) = local_app_data {
        let programs = Path::new(local).join("Programs");
        for rel in git_rel_paths {
            candidates.push(programs.join(rel));
        }
        candidates.push(programs.join(standalone_gcm_rel));
    }
    if let Some(up) = user_profile {
        let scoop = Path::new(up).join("scoop").join("apps");
        candidates.push(scoop.join("git/current/ucrt64/bin/git-credential-manager.exe"));
        candidates.push(scoop.join("git/current/mingw64/bin/git-credential-manager.exe"));
        candidates.push(scoop.join("git-credential-manager/current/git-credential-manager.exe"));
    }

    // Legacy Git Credential Manager Core fallback.
    let legacy_rel_paths = [
        "Git/ucrt64/libexec/git-core/git-credential-manager-core.exe",
        "Git/ucrt64/bin/git-credential-manager-core.exe",
        "Git/mingw64/libexec/git-core/git-credential-manager-core.exe",
        "Git/mingw64/bin/git-credential-manager-core.exe",
    ];
    for base in [program_files, program_files_x86].into_iter().flatten() {
        let base_path = Path::new(base);
        for rel in legacy_rel_paths {
            candidates.push(base_path.join(rel));
        }
    }
    if let Some(local) = local_app_data {
        let programs = Path::new(local).join("Programs");
        for rel in legacy_rel_paths {
            candidates.push(programs.join(rel));
        }
    }
    candidates
}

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

fn auto_activate_bundled_winuxcmd(exe: &Path) {
    if std::env::var_os("NIU_SKIP_WINUXCMD_ACTIVATION").is_some() {
        return;
    }

    // niubash#1144 §4.1.2: in an all-users install the machine links are
    // built by the installer. A non-elevated process must never attempt
    // `wpm links rebuild` or the activation script against the
    // administrator-owned machine root — it can only burn startup time
    // on a doomed write. Broken machine links are a diagnostic, not a
    // startup failure.
    #[cfg(windows)]
    {
        let winuxcmd_root = installation_root(exe);
        if let Some(app_root) = winuxcmd_root.parent() {
            let blocked = crate::dual_layer::machine_activation_blocked(
                crate::install_scope::InstallScope::of(app_root),
                crate::install_scope::process_is_elevated(),
                crate::msix::is_packaged(),
            );
            if blocked {
                if !has_required_command_links(&session_link_bin(exe), exe) {
                    log::debug!(
                        "machine layer links are damaged; an administrator must repair \
                         or reinstall (niubash#1144)"
                    );
                }
                return;
            }
        }
    }

    let link_bin = session_link_bin(exe);
    if link_bin.as_os_str().is_empty() {
        return;
    }

    if has_required_command_links(&link_bin, exe) {
        return;
    }

    // Preferred path: run the exact command the Inno Setup installer uses
    // during [Run] (`wpm links rebuild --root <root> --force`). This keeps
    // portable and installed layouts on one activation path and no longer
    // depends on the bundled activation script sitting next to the
    // executable. Output is captured so non-interactive `-c`/`-C` runs stay
    // quiet and deterministic. Windows-only at compile time: `wpm` is a
    // Windows-only channel (the string must not surface in non-Windows
    // builds, and winuxcmd.exe is a Windows binary anyway).
    #[cfg(windows)]
    {
        let install_root = installation_root(exe);
        // niubash#495: under MSIX the install tree is read-only; the link
        // family lands in the per-package writable root instead.
        let links_root = session_links_root(exe);
        if links_root != install_root {
            prepare_packaged_links_root(&links_root, &install_root, exe);
        }
        match crate::console_guard::suppressed_command(exe)
            .args(["wpm", "links", "rebuild", "--root"])
            .arg(&links_root)
            .arg("--force")
            .output()
        {
            Ok(output) if output.status.success() => {
                log::debug!(
                    "winuxcmd activation completed via wpm links rebuild (root {})",
                    links_root.display()
                );
            }
            Ok(output) => {
                log::debug!(
                    "wpm links rebuild failed with status {}; falling back to activation script",
                    output.status
                );
            }
            Err(err) => {
                log::debug!(
                    "failed to launch wpm links rebuild: {err}; falling back to activation script"
                );
            }
        }
        // niubash#468: the bundled package shims (`usr\bin\awk.exe`,
        // `gawk.exe`) sit outside wpm's reconcile set on a state-free
        // install, so a successful `links rebuild` can still leave them on
        // the previous winuxcmd.exe image. Heal them in-process before
        // reporting the set complete.
        let shims = reconcile_bundled_shims(&links_root, true);
        if !shims.failed.is_empty() {
            log::debug!(
                "bundled shim reconcile left {} name(s) unresolved",
                shims.failed.len()
            );
        }
        let env_faces = reconcile_env_faces(&links_root, true);
        if !env_faces.failed.is_empty() {
            log::debug!(
                "env face reconcile left {} name(s) unresolved",
                env_faces.failed.len()
            );
        }
        if has_required_command_links(&link_bin, exe) {
            return;
        }
        log::debug!(
            "expected links are still missing in {}; falling back to activation script",
            link_bin.display()
        );
    }

    // niubash#497: a packaged install keeps the bundled script beside the
    // read-only package executable, and it writes the package root — under
    // MSIX it can only burn seconds and exit 1. The `wpm links rebuild`
    // plus the in-process reconcile above are the whole activation there.
    if crate::msix::is_packaged() {
        return;
    }

    // Fallback for older WinuxCmd builds without the `wpm` subcommand: run
    // the bundled activation script through this shell.
    let Some(script) = bundled_activation_script(exe) else {
        return;
    };

    let current_exe = match std::env::current_exe() {
        Ok(path) => path,
        Err(err) => {
            log::warn!("failed to locate niubash for winuxcmd activation: {}", err);
            return;
        }
    };

    let script_name = script
        .file_name()
        .unwrap_or_else(|| std::ffi::OsStr::new("activate-winuxcmd.sh"));

    let Some(script_dir) = script.parent() else {
        return;
    };
    match crate::console_guard::suppressed_command(current_exe)
        .arg(script_name)
        .current_dir(script_dir)
        .env("NIU_SKIP_WINUXCMD_ACTIVATION", "1")
        .output()
    {
        Ok(output) if output.status.success() => {
            log::debug!("winuxcmd activation completed: {}", script.display());
        }
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            log::warn!(
                "winuxcmd activation failed with status {}: {}",
                output.status,
                stderr.trim()
            );
        }
        Err(err) => {
            log::warn!("failed to run winuxcmd activation script: {}", err);
        }
    }
}

fn bundled_activation_script(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?;
    let script = dir.join("activate-winuxcmd.sh");
    script.is_file().then_some(script)
}

fn has_required_command_links(bin_dir: &Path, engine: &Path) -> bool {
    // Presence is not enough: a command link left on the *previous*
    // winuxcmd.exe by an update runs an older build forever, and nothing else
    // notices (unixwin/WinuxCmd#1206 - observed as a stale `yes.exe` hours
    // after the update). Comparing identity makes activation - which runs
    // `wpm links rebuild --force` when this returns false - repair the set on
    // the next shell start instead of waiting for someone to look.
    //
    // The image the links bind to is the engine materialized *beside* them
    // when one exists (niubash#497): under MSIX the package's winuxcmd.exe
    // cannot be hardlinked into the writable root, so activation leaves a
    // copy there and `wpm links rebuild` links against that copy — a
    // different file identity carrying the same bytes. Comparing the links
    // against the resolved package `engine` instead would fail on every
    // session start and re-run an activation that can never converge. The
    // materialized copy must still BE the resolved image, though: a
    // package upgrade leaves a stale copy whose own link family would
    // otherwise pass.
    //
    // niubash#352: this gate runs on every shell start, and each identity
    // read is a file open (CreateFileW + GetFileInformationByHandle on
    // Windows). Every identity is therefore read exactly once — the engine
    // image is no longer reopened for each comparison, and a file whose
    // identity reads back needs no separate `is_file` probe — which takes
    // a standard install from ~37 filesystem round trips to ~12.
    let materialized = bin_dir.join("winuxcmd.exe");
    let (engine, engine_id) = match file_identity(&materialized) {
        Some(materialized_id) => {
            // Unpackaged layouts keep their links beside the selected
            // engine, so `materialized` IS `engine`: nothing to compare.
            if materialized != engine
                && file_identity(engine) != Some(materialized_id)
                && !same_file_bytes(&materialized, engine)
            {
                return false;
            }
            (materialized, materialized_id)
        }
        None => match file_identity(engine) {
            Some(engine_id) => (engine.to_path_buf(), engine_id),
            // No engine image at all: no link can be current.
            None => return false,
        },
    };
    let builtins_ready = ["ls.exe", "cat.exe", "grep.exe", "ln.exe", "env.exe"]
        .iter()
        .all(|name| file_identity(&bin_dir.join(name)) == Some(engine_id));
    let entry_env_ready = match bin_dir
        .parent()
        .filter(|usr| usr.file_name().is_some_and(|name| name == "usr"))
        .and_then(|usr| usr.parent())
        .map(|root| root.join("bin"))
    {
        Some(entry_bin) => {
            let entry_env = entry_bin.join("env.exe");
            match file_identity(&entry_env) {
                Some(entry_env_id) => {
                    entry_env_id == engine_id || same_file_bytes(&engine, &entry_env)
                }
                // The entry `bin` only owes an env.exe when it exists.
                None => !entry_bin.is_dir(),
            }
        }
        None => true,
    };
    builtins_ready
        && entry_env_ready
        && bundled_shim_links_current(
            bin_dir,
            &ShimImages::with_engine_id(&engine, engine_id, bin_dir),
        )
}

/// The two images a bundled shim name may legitimately carry — the engine
/// (`winuxcmd.exe`) and the `winuxcmd-shim.exe` forwarder in the links
/// directory — with their identities read at most once per gate pass
/// (niubash#352: the gate runs on every shell start, so it must not reopen
/// the same images for every name it checks).
struct ShimImages<'a> {
    engine: &'a Path,
    engine_id: Option<FileIdentity>,
    forwarder: PathBuf,
    /// Read on first use: an install whose shim names are all engine links
    /// never opens the forwarder at all.
    forwarder_id: std::cell::OnceCell<Option<FileIdentity>>,
}

impl<'a> ShimImages<'a> {
    /// The images for the links in `bin_dir`, reading the engine identity
    /// now.
    fn new(engine: &'a Path, bin_dir: &Path) -> Self {
        Self::from_parts(engine, file_identity(engine), bin_dir)
    }

    /// Same, for a caller that already holds the engine identity.
    fn with_engine_id(engine: &'a Path, engine_id: FileIdentity, bin_dir: &Path) -> Self {
        Self::from_parts(engine, Some(engine_id), bin_dir)
    }

    fn from_parts(engine: &'a Path, engine_id: Option<FileIdentity>, bin_dir: &Path) -> Self {
        Self {
            engine,
            engine_id,
            forwarder: bin_dir.join("winuxcmd-shim.exe"),
            forwarder_id: std::cell::OnceCell::new(),
        }
    }

    fn forwarder_id(&self) -> Option<FileIdentity> {
        *self
            .forwarder_id
            .get_or_init(|| file_identity(&self.forwarder))
    }

    /// Whether `target` already carries the image it should: a real link to
    /// `winuxcmd.exe` (or to the `winuxcmd-shim.exe` forwarder — the shape
    /// wpm materializes on state-managed installs), or a byte-identical copy
    /// of either, which is the documented fallback on file systems without
    /// links.
    fn carried_by(&self, target: &Path) -> bool {
        let Some(target_id) = file_identity(target) else {
            return false;
        };
        if self.engine_id == Some(target_id) || self.forwarder_id() == Some(target_id) {
            return true;
        }
        (self.engine_id.is_some() && same_file_bytes(self.engine, target))
            || (self.forwarder_id().is_some() && same_file_bytes(&self.forwarder, target))
    }
}

/// The bundled-shim half of `has_required_command_links` (niubash#468,
/// #810): a declared package-shim name that is missing or no longer the
/// winuxcmd image counts as "activation needed", so a stale or standalone
/// `awk.exe`/`gawk.exe` heals on the next shell start the way the builtins
/// heal. A `.wpm` receipt no longer exempts a name: a flat receipt's
/// standalone binary at a bundled-shim name is exactly the #810 shape —
/// wpm never links it, so this gate is the only thing that notices.
///
/// `bin_dir` is the directory holding the session's `winuxcmd` links; the
/// bundled contract only exists for the `<root>\usr\bin` layout — a flat
/// portable layout or the `bin` PATH-entry directory declares nothing and
/// is always "current".
fn bundled_shim_links_current(bin_dir: &Path, images: &ShimImages<'_>) -> bool {
    let Some(usr) = bin_dir.parent() else {
        return true;
    };
    if usr.file_name().is_none_or(|name| name != "usr") {
        return true;
    }
    let Some(root) = usr.parent() else {
        return true;
    };
    for component in crate::setup_wizard::bundled_link_shim_components() {
        let opt = root.join("opt").join(component.opt_dir);
        for shim in component.shims {
            // A leg or machine without the payload declares nothing.
            if !opt.join(shim).is_file() {
                continue;
            }
            if !images.carried_by(&bin_dir.join(shim)) {
                return false;
            }
        }
    }
    true
}

/// Create `target` as a hardlink of `source`, copying the bytes where the
/// file system cannot link — the documented fallback shape for these shims
/// (`preinstall.json`: "copies on file systems without hardlink support").
fn materialize_link(source: &Path, target: &Path) -> Result<()> {
    match std::fs::hard_link(source, target) {
        Ok(()) => Ok(()),
        Err(link_error) => std::fs::copy(source, target).map(|_| ()).with_context(|| {
            format!(
                "could not link or copy {} to {} ({link_error})",
                source.display(),
                target.display()
            )
        }),
    }
}

/// Materialize the pieces of the writable link root that
/// `wpm links rebuild --root <writable>` does not cover (niubash#495):
///
/// - `usr\bin\winuxcmd.exe` so the canonical engine the links bind to is
///   the package's image — and so a `winuxcmd`/`wpm` resolved through the
///   injected PATH derives its default root from its own module path,
///   which keeps `.wpm` receipts beside the links they manage;
/// - an `opt` view over the install's payload tree, so shim-layout
///   forwarding (`forwardToOptPayload` resolves `<root>\opt` from the
///   invoked link's own path) reaches the package payloads.
#[cfg(windows)]
fn prepare_packaged_links_root(links_root: &Path, install_root: &Path, exe: &Path) {
    let links_bin = links_root.join("usr").join("bin");
    if let Err(error) = std::fs::create_dir_all(&links_bin) {
        log::debug!(
            "msix links bin {} is not writable: {}",
            links_bin.display(),
            error
        );
        return;
    }
    let engine_link = links_bin.join("winuxcmd.exe");
    // niubash#497: a hardlink into the writable root cannot bind the
    // package image (WindowsApps refuses the link), so activation falls
    // back to a copy — and a byte-equal copy IS the current image, not a
    // reason to re-materialize (and re-verify every link) each session.
    if !super::shell_links::same_file(&engine_link, exe)
        && !super::shell_links::same_file_bytes(&engine_link, exe)
    {
        if let Err(error) = materialize_link(exe, &engine_link) {
            log::debug!(
                "msix engine link {} -> {} failed: {}",
                engine_link.display(),
                exe.display(),
                error
            );
        }
    }
    prepare_packaged_opt_view(links_root, install_root);
}

/// Whether `path` is a reparse point (junction, symlink) — checked with
/// `symlink_metadata` so the link itself is examined, not its target.
#[cfg(windows)]
fn is_reparse_point(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    // FILE_ATTRIBUTE_REPARSE_POINT (0x400).
    std::fs::symlink_metadata(path)
        .map(|meta| meta.file_attributes() & 0x400 != 0)
        .unwrap_or(false)
}

/// Copy `source` into `target` recursively (plain files and directories;
/// payload trees ship no links worth preserving). Used for the payload
/// directories the writable root must own outright.
#[cfg(windows)]
fn copy_tree(source: &Path, target: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(target)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let destination = target.join(entry.file_name());
        if file_type.is_dir() {
            copy_tree(&entry.path(), &destination)?;
        } else if file_type.is_file() {
            std::fs::copy(entry.path(), &destination)?;
        }
    }
    Ok(())
}

/// The writable root's `opt` view over the read-only package payloads
/// (niubash#497). It is a real directory of per-package entries so both
/// shapes can coexist:
///
/// - forwarded (`layout: shim`) payloads land as real copies — the app
///   container denies a `CreateProcess` whose target reaches into the
///   package through a junction;
/// - every other package gets a per-package junction — the writable view
///   over read-only payloads the earlier single `opt` junction provided
///   (that shape is converted on the next activation).
///
/// Both forms self-heal: a junction left dangling by a package upgrade —
/// the install root is versioned, so an old target disappears — is
/// recreated, and a copied payload whose exes drifted from the package
/// bytes is recopied.
#[cfg(windows)]
fn prepare_packaged_opt_view(links_root: &Path, install_root: &Path) {
    let package_opt = install_root.join("opt");
    if !package_opt.is_dir() {
        return;
    }
    let opt = links_root.join("opt");
    // Convert the single-junction shape the first packaged builds wrote:
    // a reparse point at `opt` itself must go before the real directory
    // can hold per-package entries.
    if is_reparse_point(&opt) && std::fs::remove_dir(&opt).is_err() {
        log::debug!(
            "msix opt junction {} could not be replaced by the opt view",
            opt.display()
        );
        return;
    }
    if let Err(error) = std::fs::create_dir_all(&opt) {
        log::debug!("msix opt dir {} is not writable: {}", opt.display(), error);
        return;
    }
    let Ok(entries) = std::fs::read_dir(&package_opt) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_type().map(|ty| !ty.is_dir()).unwrap_or(true) {
            continue;
        }
        let name = entry.file_name();
        let source = entry.path();
        let target = opt.join(&name);
        // A `layout: shim` payload's commands launch by `CreateProcess`
        // from the forwarder — inside a real app-container that launch is
        // denied when the payload path traverses a junction into
        // `C:\Program Files\WindowsApps` (error 5), while the same payload
        // copied under `LocalCache` runs — the same mechanism that lets
        // flat payload copies (curl, 7z) work (niubash#497). Only the
        // bundled shim set (gawk today) pays the copy; everything else
        // junctions.
        let component = crate::setup_wizard::bundled_link_shim_components()
            .find(|component| name == std::ffi::OsStr::new(component.opt_dir));
        match component {
            Some(component) => ensure_opt_payload_copy(component, &source, &target),
            None => ensure_opt_junction(&source, &target),
        }
    }
}

/// Keep `target` a live junction to `source`: absent names get created,
/// dangling junctions (the package moved under a new versioned install
/// root on upgrade) get recreated, and live junctions or real
/// directories — e.g. a `wpm install` payload landed in the writable
/// root itself — stay untouched.
#[cfg(windows)]
fn ensure_opt_junction(source: &Path, target: &Path) {
    if std::fs::symlink_metadata(target).is_ok() {
        // `is_dir` follows the junction: a live one resolves to its
        // package directory, a real directory answers for itself.
        if target.is_dir() {
            return;
        }
        if is_reparse_point(target) {
            let _ = std::fs::remove_dir(target);
        }
    }
    if let Err(error) = crate::msix::create_junction(target, source) {
        log::debug!(
            "msix opt junction {} -> {} failed: {}",
            target.display(),
            source.display(),
            error
        );
    }
}

/// Keep `target` a real copy of the `source` payload directory. The copy
/// counts as current while every executable the component declares is
/// byte-present; anything else (absent, a junction, stale bytes from the
/// previous package build) is replaced wholesale.
#[cfg(windows)]
fn ensure_opt_payload_copy(
    component: &crate::setup_wizard::BundledComponent,
    source: &Path,
    target: &Path,
) {
    let current = target.is_dir()
        && !is_reparse_point(target)
        && component
            .exes
            .iter()
            .all(|exe| super::shell_links::same_file_bytes(&source.join(exe), &target.join(exe)));
    if current {
        return;
    }
    if is_reparse_point(target) {
        let _ = std::fs::remove_dir(target);
    } else if target.is_dir() {
        let _ = std::fs::remove_dir_all(target);
    } else if target.exists() {
        let _ = std::fs::remove_file(target);
    }
    if let Err(error) = copy_tree(source, target) {
        log::debug!(
            "msix opt payload copy {} -> {} failed: {}",
            source.display(),
            target.display(),
            error
        );
    }
}

/// Rebuild the bundled `layout: shim` command links under `<root>\usr\bin`
/// (niubash#468, #810).
///
/// `wpm links rebuild` only reconciles names it can enumerate — the builtin
/// applet set plus package shims recorded in `.wpm` — and a bundled install
/// ships no `.wpm` state, so `usr\bin\gawk.exe` / `awk.exe` fall outside
/// every wpm reconcile. An upgrade that replaces `winuxcmd.exe` under its
/// own name leaves those links on the previous image's inode: same name,
/// old bytes, invisible to `wpm links verify` — exactly the 1.4.1 stale
/// `awk.exe`/`gawk.exe` residue. This is the matching reconcile for the
/// bundled set, driven by the same `BUNDLED_COMPONENTS` table `niu doctor`
/// reports from:
///
/// - a missing declared name is materialized as a `winuxcmd.exe` link
///   (payload-present names only — a leg without `opt\<pkg>` declares
///   none). The engine, not the `winuxcmd-shim.exe` forwarder, is the
///   image: `forwardToOptPayload` dispatches by the invoked name into
///   `opt\<pkg>\<name>.exe` with no `.wpm` state, which is the fresh-
///   install contract the release preinstall lays down — while the
///   forwarder resolves *only* through `.wpm\shims.map` and errors for a
///   name the map does not list (`awk` on a machine whose gawk receipt
///   registered only `gawk`);
/// - a name already on the current image — real link or byte-identical
///   copy, `winuxcmd.exe` or the `winuxcmd-shim.exe` forwarder (the shape
///   `wpm` itself materializes for map-registered names) — is left;
/// - a byte-equal copy is upgraded to a real hardlink so the on-disk shape
///   matches what `wpm install` produces;
/// - anything else is a standalone binary at a name the bundled index
///   expects to be a shim — the 1.1.7-era direct `awk.exe` payload, or a
///   flat `wpm install` receipt claiming the same path (niubash#810): the
///   name then bypasses the forwarder's argv adapters (`awk`/`gawk` never
///   get `-v BINMODE=3`, so `awk` keeps emitting CRLF) and *nothing* heals
///   it — `wpm links rebuild` never links flat payloads. Replaced under
///   `--force` with the old bytes kept under `<name>.bak-<yyyymmdd>`;
///   reported and left otherwise. A `.wpm` receipt no longer exempts the
///   name: on a leg that carries the bundled payload the bundle owns the
///   shim shape (a genuinely wpm-managed shim is a current image and stays
///   `already_current`).
pub fn reconcile_bundled_shims(root: &Path, force: bool) -> crate::shell_links::ShellLinkReport {
    let mut report = crate::shell_links::ShellLinkReport::default();
    let bin = root.join("usr").join("bin");
    let engine = bin.join("winuxcmd.exe");
    let forwarder = bin.join("winuxcmd-shim.exe");

    for component in crate::setup_wizard::bundled_link_shim_components() {
        let opt = root.join("opt").join(component.opt_dir);
        for shim in component.shims {
            let target = bin.join(shim);
            let payload = opt.join(shim);
            if !payload.is_file() {
                if target.is_file() {
                    // Not ours: with no bundled payload this name belongs to
                    // something else (a user package, a manual file).
                    continue;
                }
                report.skipped.push((
                    target,
                    format!("payload {} is not installed on this leg", payload.display()),
                ));
                continue;
            }
            if !engine.is_file() {
                report.failed.push((
                    target,
                    format!("{} is missing; nothing to link", engine.display()),
                ));
                continue;
            }
            if target.is_dir() {
                report
                    .failed
                    .push((target, "is a directory; refusing to replace".to_string()));
                continue;
            }
            if !target.exists() {
                match materialize_link(&engine, &target) {
                    Ok(()) => report.created.push(target),
                    Err(error) => report.failed.push((target, error.to_string())),
                }
                continue;
            }
            if super::shell_links::same_file(&engine, &target)
                || (forwarder.is_file() && super::shell_links::same_file(&forwarder, &target))
            {
                report.already_current.push(target);
                continue;
            }
            // A byte-identical copy is the right image in the fallback
            // shape; prefer the real hardlink where linking works so the
            // on-disk state matches `wpm install` and staleness stays
            // visible to identity checks.
            let identical = [&engine, &forwarder].into_iter().find(|image| {
                image.is_file() && super::shell_links::same_file_bytes(image, &target)
            });
            if let Some(image) = identical {
                match crate::shell_links::replace_with_link(image, &target) {
                    Ok(()) => report.created.push(target),
                    Err(_) => report.already_current.push(target),
                }
                continue;
            }
            if !force {
                report.skipped.push((
                    target,
                    "exists and is not the bundled winuxcmd image; pass --force to replace it \
                     (the old bytes are kept as <name>.bak-<date>)"
                        .to_string(),
                ));
                continue;
            }
            match replace_with_link_keeping_backup(&engine, &target) {
                Ok(backup) => {
                    report.created.push(target);
                    report.backed_up.extend(backup);
                }
                Err(error) => report.failed.push((target, error.to_string())),
            }
        }
    }
    report
}

/// Ensure `env.exe` is materialized as a hardlink (or byte copy on
/// link-restricted volumes) to `usr\bin\winuxcmd.exe` in both `usr\bin` and,
/// when present, the `bin` PATH-entry directory (niubash#1002).
///
/// Without `env.exe` in `usr\bin` / `bin`, `#!/usr/bin/env bash` git hooks
/// and scripts fail with `no 'env' found on PATH` in packaged distributions
/// that ship `bash.exe` before `wpm links rebuild` has run.
pub fn reconcile_env_faces(root: &Path, force: bool) -> crate::shell_links::ShellLinkReport {
    let mut report = crate::shell_links::ShellLinkReport::default();
    let usr_bin = root.join("usr").join("bin");
    let engine = usr_bin.join("winuxcmd.exe");
    if !engine.is_file() {
        return report;
    }

    let mut targets = vec![usr_bin.join("env.exe")];
    let entry_bin = root.join("bin");
    if entry_bin.is_dir() {
        targets.push(entry_bin.join("env.exe"));
    }

    for target in targets {
        if target.is_dir() {
            report
                .failed
                .push((target, "is a directory; refusing to replace".to_string()));
            continue;
        }
        if !target.exists() {
            match materialize_link(&engine, &target) {
                Ok(()) => report.created.push(target),
                Err(error) => report.failed.push((target, error.to_string())),
            }
            continue;
        }
        if super::shell_links::same_file(&engine, &target) {
            report.already_current.push(target);
            continue;
        }
        if super::shell_links::same_file_bytes(&engine, &target) {
            match crate::shell_links::replace_with_link(&engine, &target) {
                Ok(()) => report.created.push(target),
                Err(_) => report.already_current.push(target),
            }
            continue;
        }
        if !force {
            report.skipped.push((
                target,
                "exists and is not the bundled winuxcmd image; pass --force to replace it \
                 (the old bytes are kept as <name>.bak-<date>)"
                    .to_string(),
            ));
            continue;
        }
        match replace_with_link_keeping_backup(&engine, &target) {
            Ok(backup) => {
                report.created.push(target);
                report.backed_up.extend(backup);
            }
            Err(error) => report.failed.push((target, error.to_string())),
        }
    }
    report
}

/// Replace `target` with a link/copy of `image`, keeping the displaced
/// bytes under a durable `<name>.bak-<yyyymmdd>` sibling instead of the
/// transient `.niu-old-<pid>` park (niubash#810: a standalone binary at a
/// bundled-shim name — an old bundle's direct payload, a flat wpm receipt —
/// is user-visible state; the swap must stay reversible). Returns the
/// backup path, or `None` when there was nothing to displace. On link
/// failure the original file is restored under its own name.
fn replace_with_link_keeping_backup(image: &Path, target: &Path) -> Result<Option<PathBuf>> {
    if !target.exists() {
        materialize_link(image, target)?;
        return Ok(None);
    }
    let backup = next_backup_path(target);
    match std::fs::rename(target, &backup) {
        Ok(()) => match materialize_link(image, target) {
            Ok(()) => Ok(Some(backup)),
            Err(error) => {
                // Put the original back rather than leaving the name missing.
                let _ = std::fs::rename(&backup, target);
                Err(error)
            }
        },
        Err(error) => Err(anyhow!(error)).with_context(|| {
            format!(
                "could not move '{}' aside for backup; close programs running from it and retry",
                target.display()
            )
        }),
    }
}

/// The durable backup sibling for `target` (`awk.exe.bak-20261101`), with a
/// numeric suffix when several swaps land on the same date.
fn next_backup_path(target: &Path) -> PathBuf {
    let date = compact_utc_date();
    let base = target
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    let candidate = |suffix: &str| {
        let mut name = base.clone();
        name.push(suffix);
        target.with_file_name(name)
    };
    let mut path = candidate(&format!(".bak-{date}"));
    let mut n = 1u32;
    while path.exists() {
        n += 1;
        path = candidate(&format!(".bak-{date}-{n}"));
    }
    path
}

/// Today's UTC date as `yyyymmdd`, for the durable backup suffix. No
/// chrono dependency: days-since-epoch to civil date (Howard Hinnant's
/// algorithm) — a day boundary at most shifts the label by one day.
fn compact_utc_date() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default();
    let (year, month, day) = civil_from_days((secs / 86_400) as i64);
    format!("{year:04}{month:02}{day:02}")
}

/// Convert days since 1970-01-01 to a (year, month, day) civil date.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (year + i64::from(month <= 2), month as u32, day as u32)
}

/// niubash#810 doctor probe: bundled Shim-layout names whose `usr\bin`
/// entry is a standalone binary instead of the winuxcmd image — the shape
/// that starves the name of the forwarder's argv adapters (`awk` never
/// gets `-v BINMODE=3`, so it keeps emitting CRLF). One `(path,
/// description)` per violated name; empty when every bundled shim entry
/// carries the engine or forwarder image.
pub fn bundled_shim_shape_violations(root: &Path) -> Vec<(PathBuf, String)> {
    let bin = root.join("usr").join("bin");
    let engine = bin.join("winuxcmd.exe");
    let images = ShimImages::new(&engine, &bin);
    let mut violations = Vec::new();
    for component in crate::setup_wizard::bundled_link_shim_components() {
        let opt = root.join("opt").join(component.opt_dir);
        for shim in component.shims {
            // A leg without the payload declares nothing (arm64 ships no
            // gawk): the name belongs to whatever put a file there.
            if !opt.join(shim).is_file() {
                continue;
            }
            let target = bin.join(shim);
            if target.is_file() && !images.carried_by(&target) {
                violations.push((
                    target.clone(),
                    format!(
                        "standalone binary where the bundled {} component ships a winuxcmd shim",
                        component.package
                    ),
                ));
            }
        }
    }
    violations
}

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
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn override_can_point_to_exe_file() {
        let dir = unique_temp_dir("winuxcmd-file-override");
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("winuxcmd.exe");
        std::fs::write(&exe, b"").unwrap();

        assert_eq!(resolve_winuxcmd_override(&exe), Some(exe.clone()));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn override_can_point_to_containing_dir() {
        let dir = unique_temp_dir("winuxcmd-dir-override");
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("winuxcmd.exe");
        std::fs::write(&exe, b"").unwrap();

        assert_eq!(resolve_winuxcmd_override(&dir), Some(exe));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn invalid_override_is_ignored_by_resolver() {
        let dir = unique_temp_dir("winuxcmd-invalid-override");
        std::fs::create_dir_all(&dir).unwrap();
        let other = dir.join("other.exe");
        std::fs::write(&other, b"").unwrap();

        assert_eq!(resolve_winuxcmd_override(&other), None);
        assert_eq!(resolve_winuxcmd_override(&dir), None);

        let _ = std::fs::remove_dir_all(dir);
    }

    /// RAII guard restoring the process-global PATH when the test ends.
    struct SavedPath(Option<std::ffi::OsString>);
    impl SavedPath {
        fn set(dirs: &[PathBuf]) -> Self {
            let saved = std::env::var_os("PATH");
            let joined = std::env::join_paths(dirs).unwrap();
            // `set_var` is process-global; the repo pins libtest to one
            // thread (`RUST_TEST_THREADS=1`), so no test races this.
            std::env::set_var("PATH", &joined);
            SavedPath(saved)
        }
    }
    impl Drop for SavedPath {
        fn drop(&mut self) {
            if let Some(ref value) = self.0 {
                std::env::set_var("PATH", value);
            } else {
                std::env::remove_var("PATH");
            }
        }
    }

    #[test]
    fn path_walk_finds_first_path_entry_in_order() {
        // In-process replacement for `where.exe <name>`: no child process,
        // so a console-less startup never claims a hidden session console
        // (niubash#451/#462 gate). Unique probe names keep the process
        // working directory out of the equation.
        let probe = "niu-path-walk-probe-a.exe";
        let empty_dir = unique_temp_dir("winuxcmd-walk-empty");
        let full_dir = unique_temp_dir("winuxcmd-walk-full");
        std::fs::create_dir_all(&empty_dir).unwrap();
        std::fs::create_dir_all(&full_dir).unwrap();
        std::fs::write(full_dir.join(probe), b"").unwrap();

        let missing = unique_temp_dir("winuxcmd-walk-missing");
        let _saved = SavedPath::set(&[missing.clone(), empty_dir.clone(), full_dir.clone()]);
        assert_eq!(
            find_file_in_path_dirs(probe),
            Some(full_dir.join(probe)),
            "first PATH entry holding the file must win"
        );

        let _ = std::fs::remove_dir_all(empty_dir);
        let _ = std::fs::remove_dir_all(full_dir);
    }

    #[test]
    fn path_walk_returns_none_when_absent() {
        let missing = unique_temp_dir("winuxcmd-walk-absent");
        let _saved = SavedPath::set(&[missing]);
        assert_eq!(
            find_file_in_path_dirs("niu-path-walk-probe-absent-xyz.exe"),
            None
        );
    }

    #[test]
    fn bundled_candidates_check_sibling_exe_first() {
        let exe_dir = PathBuf::from("bundle");
        let candidates = bundled_winuxcmd_candidates(&exe_dir);

        assert_eq!(candidates[0].path, exe_dir.join("usr/bin/winuxcmd.exe"));
        assert_eq!(candidates[1].path, exe_dir.join("winuxcmd.exe"));
        assert_eq!(candidates[2].path, exe_dir.join("bin/winuxcmd.exe"));
        assert_eq!(
            candidates[3].path,
            exe_dir.join("winuxcmd/usr/bin/winuxcmd.exe")
        );
        assert_eq!(candidates[0].root, exe_dir);
        assert_eq!(candidates[3].root, exe_dir.join("winuxcmd"));
    }

    #[test]
    fn bundled_candidates_climb_to_ancestor_installations() {
        // A shell hardlinked into the PATH entry directory finds the tree one
        // level up, and the shared root is what gets injected - not `bin`.
        let from_entry_bin = bundled_winuxcmd_candidates(Path::new(r"C:\tools\winuxcmd\bin"));
        let found = from_entry_bin
            .iter()
            .find(|candidate| candidate.path == *r"C:\tools\winuxcmd\usr\bin\winuxcmd.exe")
            .expect("the installation one level up must be a candidate");
        assert_eq!(found.root, PathBuf::from(r"C:\tools\winuxcmd"));

        // A package payload deep in the tree still reaches the bundled tree.
        let from_payload =
            bundled_winuxcmd_candidates(Path::new(r"C:\tools\winuxcmd\opt\niugit\bin"));
        assert!(from_payload
            .iter()
            .any(|candidate| candidate.path == *r"C:\tools\winuxcmd\usr\bin\winuxcmd.exe"));

        // The niubash layout: `<x>\bin\bash.exe` finds `<x>\winuxcmd\...`.
        let from_niubash_bin = bundled_winuxcmd_candidates(Path::new(r"C:\apps\Niubash\bin"));
        let bundled = from_niubash_bin
            .iter()
            .find(|candidate| candidate.path == *r"C:\apps\Niubash\winuxcmd\usr\bin\winuxcmd.exe")
            .expect("the bundled tree must be a candidate");
        assert_eq!(bundled.root, PathBuf::from(r"C:\apps\Niubash\winuxcmd"));
    }

    #[test]
    fn injected_path_dirs_cover_the_installation_root() {
        let root = Path::new(r"C:\tools\winuxcmd");
        let expected = vec![
            PathBuf::from(r"C:\tools\winuxcmd\usr/local/bin"),
            PathBuf::from(r"C:\tools\winuxcmd\usr/bin"),
            PathBuf::from(r"C:\tools\winuxcmd\bin"),
            PathBuf::from(r"C:\tools\winuxcmd"),
        ];
        // The canonical location, the PATH entry link (whose parent is `bin`),
        // and a copy that a package placed elsewhere in the tree all inject the
        // same four directories.
        for exe in [
            r"C:\tools\winuxcmd\usr\bin\winuxcmd.exe",
            r"C:\tools\winuxcmd\bin\winuxcmd.exe",
            r"C:\tools\winuxcmd\opt\pkg\bin\winuxcmd.exe",
        ] {
            assert_eq!(injected_path_dirs(root, Path::new(exe)), expected, "{exe}");
        }
        // A portable layout keeps the executable beside its tools: only that
        // directory is injected.
        assert_eq!(
            injected_path_dirs(
                Path::new(r"C:\portable"),
                Path::new(r"C:\portable\winuxcmd.exe")
            ),
            vec![PathBuf::from(r"C:\portable")]
        );
    }

    #[test]
    fn override_error_reports_concrete_checked_path() {
        let dir = unique_temp_dir("winuxcmd-empty-override");
        std::fs::create_dir_all(&dir).unwrap();

        let error = ensure_on_path_with_override(Some(&dir)).unwrap_err();
        let text = error.to_string();

        assert!(text.contains("checked:"), "{text}");
        assert!(
            text.contains(&dir.join("winuxcmd.exe").display().to_string()),
            "{text}"
        );

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn search_order_prefers_winuxcmd_path_override() {
        let override_dir = unique_temp_dir("winuxcmd-search-override");
        let bundle_dir = unique_temp_dir("winuxcmd-search-override-bundle");
        std::fs::create_dir_all(&override_dir).unwrap();
        std::fs::create_dir_all(&bundle_dir).unwrap();
        let override_exe = override_dir.join("winuxcmd.exe");
        let bundle_exe = bundle_dir.join("winuxcmd.exe");
        std::fs::write(&override_exe, b"").unwrap();
        std::fs::write(&bundle_exe, b"").unwrap();

        let report = find_winuxcmd_with_report_from_sources(
            Some(&override_dir),
            Some(&bundle_dir),
            |_checked| None,
        );

        assert_eq!(report.found, Some(override_exe));
        let _ = std::fs::remove_dir_all(override_dir);
        let _ = std::fs::remove_dir_all(bundle_dir);
    }

    #[test]
    fn search_order_finds_direct_sibling_bundle() {
        let exe_dir = unique_temp_dir("winuxcmd-search-sibling");
        std::fs::create_dir_all(&exe_dir).unwrap();
        let sibling = exe_dir.join("winuxcmd.exe");
        std::fs::write(&sibling, b"").unwrap();

        let report = find_winuxcmd_with_report_from_sources(None, Some(&exe_dir), |_checked| None);

        assert_eq!(report.found, Some(sibling));
        let _ = std::fs::remove_dir_all(exe_dir);
    }

    #[test]
    fn search_order_finds_nested_bundle_when_sibling_missing() {
        let exe_dir = unique_temp_dir("winuxcmd-search-nested");
        let nested_dir = exe_dir.join("winuxcmd");
        std::fs::create_dir_all(&nested_dir).unwrap();
        let nested = nested_dir.join("winuxcmd.exe");
        std::fs::write(&nested, b"").unwrap();

        let report = find_winuxcmd_with_report_from_sources(None, Some(&exe_dir), |_checked| None);

        assert_eq!(report.found, Some(nested));
        let _ = std::fs::remove_dir_all(exe_dir);
    }

    #[test]
    fn search_order_uses_path_fallback_after_bundle_locations() {
        let exe_dir = unique_temp_dir("winuxcmd-search-path");
        let path_dir = unique_temp_dir("winuxcmd-search-path-fallback");
        std::fs::create_dir_all(&exe_dir).unwrap();
        std::fs::create_dir_all(&path_dir).unwrap();
        let path_exe = path_dir.join("winuxcmd.exe");
        std::fs::write(&path_exe, b"").unwrap();

        let report = find_winuxcmd_with_report_from_sources(None, Some(&exe_dir), |checked| {
            checked.push(path_exe.display().to_string());
            Some(path_exe.clone())
        });

        assert_eq!(report.found, Some(path_exe));
        assert!(
            report
                .checked
                .iter()
                .any(|path| path.contains("utils") && path.ends_with("winuxcmd.exe")),
            "{:?}",
            report.checked
        );
        let _ = std::fs::remove_dir_all(exe_dir);
        let _ = std::fs::remove_dir_all(path_dir);
    }

    #[test]
    fn path_front_check_compares_complete_entries() {
        let sep = path_list_separator();
        let current = format!("C:/Tools/WinuxCmdExtra{sep}C:/Other");

        assert!(!path_starts_with_dir(&current, "C:/Tools/WinuxCmd"));
    }

    #[test]
    fn path_front_check_does_not_skip_leading_empty_entry() {
        let sep = path_list_separator();
        let current = format!("{sep}C:/Tools/WinuxCmd{sep}C:/Other");

        assert!(!path_starts_with_dir(&current, "C:/Tools/WinuxCmd"));
        assert_eq!(
            path_with_dir_prepended(&current, "C:/Tools/WinuxCmd"),
            format!("C:/Tools/WinuxCmd{sep}C:/Other")
        );
    }

    #[test]
    fn path_prepend_removes_duplicate_entries() {
        let sep = path_list_separator();
        let current = format!("C:/Other{sep}C:/Tools/WinuxCmd{sep}D:/Bin");
        let expected = format!("C:/Tools/WinuxCmd{sep}C:/Other{sep}D:/Bin");

        assert_eq!(
            path_with_dir_prepended(&current, "C:/Tools/WinuxCmd"),
            expected
        );
    }

    #[cfg(windows)]
    #[test]
    fn path_prepend_deduplicates_windows_equivalent_entries() {
        let current = "C:/Other;c:\\tools\\winuxcmd\\;D:/Bin";

        assert_eq!(
            path_with_dir_prepended(current, "C:/Tools/WinuxCmd"),
            "C:/Tools/WinuxCmd;C:/Other;D:/Bin"
        );
        assert!(path_starts_with_dir(
            "c:\\tools\\winuxcmd\\;C:/Other",
            "C:/Tools/WinuxCmd"
        ));
    }

    #[test]
    fn path_prepend_handles_empty_path() {
        assert_eq!(
            path_with_dir_prepended("", "C:/Tools/WinuxCmd"),
            "C:/Tools/WinuxCmd"
        );
    }

    #[test]
    fn bundled_activation_script_is_detected_next_to_winuxcmd() {
        let dir = unique_temp_dir("winuxcmd-activation-script");
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("winuxcmd.exe");
        let script = dir.join("activate-winuxcmd.sh");
        std::fs::write(&exe, b"").unwrap();
        std::fs::write(&script, b"").unwrap();

        assert_eq!(bundled_activation_script(&exe), Some(script));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn command_links_are_required_before_skipping_activation() {
        let dir = unique_temp_dir("winuxcmd-required-links");
        std::fs::create_dir_all(&dir).unwrap();
        let engine = dir.join("winuxcmd.exe");

        assert!(!has_required_command_links(&dir, &engine));

        // Names that are not links to this winuxcmd.exe do not count: an
        // update that left them on the previous image must trigger the rebuild.
        for name in ["ls.exe", "cat.exe", "grep.exe", "ln.exe", "env.exe"] {
            std::fs::write(dir.join(name), b"a different image").unwrap();
        }
        assert!(!has_required_command_links(&dir, &engine));

        std::fs::write(dir.join("winuxcmd.exe"), b"the installed engine").unwrap();
        for name in ["ls.exe", "cat.exe", "grep.exe", "ln.exe", "env.exe"] {
            let _ = std::fs::remove_file(dir.join(name));
            std::fs::hard_link(dir.join("winuxcmd.exe"), dir.join(name)).unwrap();
        }
        assert!(has_required_command_links(&dir, &engine));

        // One stale name is enough to ask for a rebuild.
        let stale = dir.join("cat.exe");
        let _ = std::fs::remove_file(&stale);
        std::fs::write(&stale, b"previous image").unwrap();
        assert!(!has_required_command_links(&dir, &engine));

        // Missing env.exe in usr/bin also triggers activation.
        let _ = std::fs::remove_file(&stale);
        std::fs::hard_link(dir.join("winuxcmd.exe"), &stale).unwrap();
        assert!(has_required_command_links(&dir, &engine));
        std::fs::remove_file(dir.join("env.exe")).unwrap();
        assert!(!has_required_command_links(&dir, &engine));

        let _ = std::fs::remove_dir_all(dir);
    }

    /// A `<root>\usr\bin` layout with a fake engine image and, on request,
    /// the gawk payload the bundled shim set forwards to (niubash#468).
    fn fake_winuxcmd_root(tag: &str, with_gawk_payload: bool) -> PathBuf {
        let root = unique_temp_dir(tag);
        let bin = root.join("usr").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("winuxcmd.exe"), b"the installed engine").unwrap();
        for name in ["ls.exe", "cat.exe", "grep.exe", "ln.exe", "env.exe"] {
            std::fs::hard_link(bin.join("winuxcmd.exe"), bin.join(name)).unwrap();
        }
        if with_gawk_payload {
            let opt = root.join("opt").join("gawk");
            std::fs::create_dir_all(&opt).unwrap();
            std::fs::write(opt.join("gawk.exe"), b"gnu awk payload").unwrap();
            std::fs::write(opt.join("awk.exe"), b"gnu awk payload").unwrap();
        }
        root
    }

    #[test]
    fn reconcile_materializes_missing_bundled_shims() {
        let root = fake_winuxcmd_root("winuxcmd-shim-create", true);
        let bin = root.join("usr").join("bin");

        let report = reconcile_bundled_shims(&root, true);
        assert_eq!(report.created.len(), 2, "{report:?}");
        assert!(report.failed.is_empty(), "{report:?}");
        for name in ["gawk.exe", "awk.exe"] {
            assert!(
                crate::shell_links::same_file(&bin.join("winuxcmd.exe"), &bin.join(name)),
                "{} is not the engine image",
                bin.join(name).display()
            );
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reconcile_relinks_stale_copies_only_with_force() {
        let root = fake_winuxcmd_root("winuxcmd-shim-stale", true);
        let bin = root.join("usr").join("bin");
        // The 1.4.1 shape: a detached copy of the PREVIOUS winuxcmd.exe.
        let stale = bin.join("awk.exe");
        std::fs::write(&stale, b"the previous engine image").unwrap();
        let gawk = bin.join("gawk.exe");
        std::fs::write(&gawk, b"the previous engine image").unwrap();

        let kept = reconcile_bundled_shims(&root, false);
        assert_eq!(kept.skipped.len(), 2, "{kept:?}");
        assert!(kept.created.is_empty(), "{kept:?}");
        assert_eq!(std::fs::read(&stale).unwrap(), b"the previous engine image");

        let healed = reconcile_bundled_shims(&root, true);
        assert_eq!(healed.created.len(), 2, "{healed:?}");
        assert!(healed.failed.is_empty(), "{healed:?}");
        assert!(crate::shell_links::same_file(
            &bin.join("winuxcmd.exe"),
            &stale
        ));
        // The parking step must not leave `.niu-old-*` shapes behind.
        let leftovers: Vec<_> = std::fs::read_dir(&bin)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".niu-old-"))
            .collect();
        assert!(leftovers.is_empty(), "parked names left: {leftovers:?}");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reconcile_upgrades_byte_equal_copies_to_links() {
        let root = fake_winuxcmd_root("winuxcmd-shim-copy", true);
        let bin = root.join("usr").join("bin");
        // The Inno/zip extraction shape: correct bytes, independent inode.
        std::fs::copy(bin.join("winuxcmd.exe"), bin.join("gawk.exe")).unwrap();
        std::fs::copy(bin.join("winuxcmd.exe"), bin.join("awk.exe")).unwrap();

        let report = reconcile_bundled_shims(&root, true);
        assert!(report.failed.is_empty(), "{report:?}");
        assert_eq!(
            report.created.len() + report.already_current.len(),
            2,
            "{report:?}"
        );
        for name in ["gawk.exe", "awk.exe"] {
            let target = bin.join(name);
            assert!(
                crate::shell_links::same_file(&bin.join("winuxcmd.exe"), &target)
                    || std::fs::read(&target).unwrap() == b"the installed engine",
                "{} carries neither the link nor the bytes",
                target.display()
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reconcile_replaces_wpm_flat_standalone_with_backup() {
        // niubash#810: the observed real-machine shape — a flat `wpm install
        // awk` receipt owning `usr\bin\awk.exe` (Jul 9 bytes) — was a dead
        // zone under #468: niu skipped every `.wpm`-declared name and wpm
        // never links flat payloads, so the standalone binary sat at the
        // shim name forever, bypassing the forwarder's `-v BINMODE=3` argv
        // adapter. On a leg that carries the bundled payload the reconcile
        // now owns the name: replace with the shim image, keep the bytes.
        let root = fake_winuxcmd_root("winuxcmd-shim-wpm-flat", true);
        let bin = root.join("usr").join("bin");
        let installed = root.join(".wpm").join("installed");
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::write(
            installed.join("awk.json"),
            format!(
                "{{\"destinations\":[\"{}\"],\"layout\":\"flat\",\"name\":\"awk\"}}",
                bin.join("awk.exe")
                    .display()
                    .to_string()
                    .replace('\\', "\\\\")
            ),
        )
        .unwrap();
        // gawk stays wpm shim-managed: forwarder-linked + shims.map entry.
        std::fs::write(bin.join("winuxcmd-shim.exe"), b"the forwarder").unwrap();
        std::fs::hard_link(bin.join("winuxcmd-shim.exe"), bin.join("gawk.exe")).unwrap();
        std::fs::write(
            root.join(".wpm").join("shims.map"),
            "gawk=opt\\gawk\\gawk.exe\n",
        )
        .unwrap();
        let real_awk = bin.join("awk.exe");
        std::fs::write(&real_awk, b"the real gnu awk binary").unwrap();
        let engine = bin.join("winuxcmd.exe");

        // The activation gate must see the standalone as "needs healing"
        // even though a .wpm receipt claims the name (#810: the skip made
        // this shape invisible to every heal path).
        assert!(
            !has_required_command_links(&bin, &engine),
            "a standalone at a bundled-shim name must trigger activation"
        );

        // Without --force the standalone is reported, not replaced.
        let kept = reconcile_bundled_shims(&root, false);
        assert!(kept.created.is_empty(), "{kept:?}");
        assert_eq!(kept.skipped.len(), 1, "{kept:?}");
        assert!(kept.skipped[0].1.contains("--force"), "{kept:?}");
        assert_eq!(
            std::fs::read(&real_awk).unwrap(),
            b"the real gnu awk binary"
        );

        // With --force it becomes an ENGINE link — the fresh-install
        // contract: the engine dispatches by the invoked name into
        // opt\gawk\awk.exe with no .wpm state, while a forwarder link
        // would error for a name shims.map does not list. The old bytes
        // survive under a durable .bak sibling, and the shim-managed
        // gawk stays untouched.
        let healed = reconcile_bundled_shims(&root, true);
        assert_eq!(healed.created.len(), 1, "{healed:?}");
        assert!(healed.failed.is_empty(), "{healed:?}");
        assert_eq!(healed.already_current.len(), 1, "{healed:?}");
        assert!(crate::shell_links::same_file(&engine, &real_awk));
        assert!(!crate::shell_links::same_file(
            &bin.join("winuxcmd-shim.exe"),
            &real_awk
        ));
        assert!(healed.backed_up.len() == 1, "{healed:?}");
        let backup = &healed.backed_up[0];
        assert!(
            backup
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("awk.exe.bak-"),
            "{backup:?}"
        );
        assert_eq!(std::fs::read(backup).unwrap(), b"the real gnu awk binary");

        // Idempotent: a second forced run replaces and backs up nothing.
        let again = reconcile_bundled_shims(&root, true);
        assert!(again.created.is_empty(), "{again:?}");
        assert!(again.backed_up.is_empty(), "{again:?}");
        assert_eq!(again.already_current.len(), 2, "{again:?}");
        assert!(has_required_command_links(&bin, &engine));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn bundled_shim_shape_violations_name_standalone_entries() {
        // The doctor probe (#810): a standalone at a bundled-shim name is a
        // violation; a current link, a missing name on a payload-less leg,
        // and byte-identical copies are not.
        let root = fake_winuxcmd_root("winuxcmd-shim-shape", true);
        let bin = root.join("usr").join("bin");
        std::fs::write(bin.join("winuxcmd-shim.exe"), b"the forwarder").unwrap();
        std::fs::hard_link(bin.join("winuxcmd-shim.exe"), bin.join("gawk.exe")).unwrap();
        std::fs::write(bin.join("awk.exe"), b"standalone gnu awk").unwrap();

        let violations = bundled_shim_shape_violations(&root);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert_eq!(violations[0].0, bin.join("awk.exe"));
        assert!(violations[0].1.contains("standalone"), "{violations:?}");
        assert!(violations[0].1.contains("gawk"), "{violations:?}");

        // Healed, nothing to report.
        let _ = std::fs::remove_file(bin.join("awk.exe"));
        std::fs::hard_link(bin.join("winuxcmd-shim.exe"), bin.join("awk.exe")).unwrap();
        assert!(bundled_shim_shape_violations(&root).is_empty());

        // A payload-less leg (arm64 ships no gawk) declares nothing.
        let bare = fake_winuxcmd_root("winuxcmd-shim-shape-bare", false);
        assert!(bundled_shim_shape_violations(&bare).is_empty());

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&bare);
    }

    #[test]
    fn backup_paths_are_dated_and_never_clobber() {
        // niubash#810: `<name>.bak-<yyyymmdd>` with a numeric suffix when
        // several swaps land on one date.
        let dir = unique_temp_dir("winuxcmd-backup-name");
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("awk.exe");

        let first = next_backup_path(&target);
        let first_name = first.file_name().unwrap().to_string_lossy().into_owned();
        assert!(first_name.starts_with("awk.exe.bak-"), "{first:?}");
        assert!(
            first_name["awk.exe.bak-".len()..]
                .chars()
                .all(|c| c.is_ascii_digit()),
            "{first:?}"
        ); // date digits, nothing else

        std::fs::write(&first, b"first").unwrap();
        let second = next_backup_path(&target);
        assert_eq!(
            second
                .file_name()
                .unwrap()
                .to_string_lossy()
                .split('-')
                .next_back()
                .unwrap(),
            "2",
            "{second:?}"
        );
        assert_ne!(first, second);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn civil_from_days_matches_known_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        // 2026-11-01 (day 20758 since epoch, checked against Python).
        assert_eq!(civil_from_days(20_758), (2026, 11, 1));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
    }

    #[test]
    fn reconcile_declares_nothing_without_the_payload() {
        // A leg without opt\gawk (arm64 ships no gawk): no shim is created,
        // and a foreign file at the name is left alone.
        let root = fake_winuxcmd_root("winuxcmd-shim-noleg", false);
        let bin = root.join("usr").join("bin");
        let foreign = bin.join("awk.exe");
        std::fs::write(&foreign, b"someone else's awk").unwrap();

        let report = reconcile_bundled_shims(&root, true);
        assert!(report.created.is_empty(), "{report:?}");
        assert!(report.failed.is_empty(), "{report:?}");
        assert_eq!(std::fs::read(&foreign).unwrap(), b"someone else's awk");

        let _ = std::fs::remove_dir_all(&root);
    }

    /// niubash#497: under MSIX the link family binds to the engine copy
    /// materialized beside the links — a different file identity carrying
    /// the package's bytes — not to the resolved package exe itself.
    /// Comparing links against the package path would reopen activation
    /// on every session.
    #[test]
    fn materialized_engine_copy_is_the_link_identity() {
        let base = unique_temp_dir("winuxcmd-msix-engine-copy");
        let pkg_bin = base.join("pkg").join("usr").join("bin");
        let links_bin = base.join("links").join("usr").join("bin");
        std::fs::create_dir_all(&pkg_bin).unwrap();
        std::fs::create_dir_all(&links_bin).unwrap();
        let package_engine = pkg_bin.join("winuxcmd.exe");
        std::fs::write(&package_engine, b"the packaged engine").unwrap();
        // Activation's copy fallback: same bytes, different file identity.
        let copy = links_bin.join("winuxcmd.exe");
        std::fs::copy(&package_engine, &copy).unwrap();
        for name in ["ls.exe", "cat.exe", "grep.exe", "ln.exe", "env.exe"] {
            std::fs::hard_link(&copy, links_bin.join(name)).unwrap();
        }

        assert!(has_required_command_links(&links_bin, &package_engine));

        // A package upgrade that changes the engine's bytes reopens
        // activation: the stale copy's own link family must not pass on
        // itself.
        std::fs::write(&package_engine, b"the upgraded engine").unwrap();
        assert!(!has_required_command_links(&links_bin, &package_engine));

        let _ = std::fs::remove_dir_all(&base);
    }

    /// niubash#497: the writable `opt` view carries forwarded
    /// (`layout: shim`) payloads as real copies — a CreateProcess through
    /// a junction into the package is denied inside a real app-container —
    /// and every other package as a per-package junction.
    #[cfg(windows)]
    #[test]
    fn packaged_opt_view_copies_shim_payloads_and_junctions_the_rest() {
        let base = unique_temp_dir("winuxcmd-msix-opt-view");
        let install = base.join("install");
        let install_opt = install.join("opt");
        let links_root = base.join("links");
        std::fs::create_dir_all(install_opt.join("gawk")).unwrap();
        std::fs::create_dir_all(install_opt.join("other")).unwrap();
        std::fs::write(install_opt.join("gawk").join("gawk.exe"), b"gnu awk").unwrap();
        std::fs::write(install_opt.join("gawk").join("awk.exe"), b"gnu awk").unwrap();
        std::fs::write(install_opt.join("other").join("tool.exe"), b"tool").unwrap();

        prepare_packaged_opt_view(&links_root, &install);

        let opt = links_root.join("opt");
        assert!(opt.is_dir());
        assert!(!is_reparse_point(&opt), "opt itself must be a real dir");

        let gawk = opt.join("gawk");
        assert!(gawk.is_dir());
        assert!(
            !is_reparse_point(&gawk),
            "forwarded payloads are real copies"
        );
        assert_eq!(std::fs::read(gawk.join("gawk.exe")).unwrap(), b"gnu awk");

        let other = opt.join("other");
        assert!(is_reparse_point(&other), "other packages stay junctions");
        assert!(other.join("tool.exe").is_file(), "junction resolves");

        // A second pass is a no-op, not a recopy; drifted bytes recopy.
        prepare_packaged_opt_view(&links_root, &install);
        std::fs::write(install_opt.join("gawk").join("gawk.exe"), b"new awk").unwrap();
        prepare_packaged_opt_view(&links_root, &install);
        assert_eq!(std::fs::read(gawk.join("gawk.exe")).unwrap(), b"new awk");

        // A junction left dangling by a moved install root recreates.
        let gone = base.join("gone");
        std::fs::create_dir_all(&gone).unwrap();
        std::fs::remove_dir(&other).unwrap();
        crate::msix::create_junction(&other, &gone).unwrap();
        std::fs::remove_dir_all(&gone).unwrap();
        prepare_packaged_opt_view(&links_root, &install);
        assert!(other.join("tool.exe").is_file());

        // A forwarded payload that somehow stayed a *live* junction — even
        // one whose bytes match — converts to a real copy: the junction is
        // the shape the app container denies at CreateProcess time.
        std::fs::remove_dir_all(&gawk).unwrap();
        crate::msix::create_junction(&gawk, &install_opt.join("gawk")).unwrap();
        prepare_packaged_opt_view(&links_root, &install);
        assert!(!is_reparse_point(&gawk));
        assert_eq!(std::fs::read(gawk.join("gawk.exe")).unwrap(), b"new awk");

        let _ = std::fs::remove_dir_all(&base);
    }

    /// The first packaged builds wrote `links_root\opt` as a single
    /// junction to the package tree; the per-package view replaces it.
    #[cfg(windows)]
    #[test]
    fn packaged_opt_view_replaces_the_legacy_single_junction() {
        let base = unique_temp_dir("winuxcmd-msix-opt-migrate");
        let install = base.join("install");
        let install_opt = install.join("opt");
        let links_root = base.join("links");
        std::fs::create_dir_all(install_opt.join("gawk")).unwrap();
        std::fs::write(install_opt.join("gawk").join("gawk.exe"), b"awk").unwrap();
        std::fs::write(install_opt.join("gawk").join("awk.exe"), b"awk").unwrap();
        crate::msix::create_junction(&links_root.join("opt"), &install_opt).unwrap();
        assert!(is_reparse_point(&links_root.join("opt")));

        prepare_packaged_opt_view(&links_root, &install);

        let opt = links_root.join("opt");
        assert!(opt.is_dir());
        assert!(!is_reparse_point(&opt));
        assert_eq!(
            std::fs::read(opt.join("gawk").join("gawk.exe")).unwrap(),
            b"awk"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn stale_bundled_shim_counts_as_activation_needed() {
        let root = fake_winuxcmd_root("winuxcmd-shim-gate", true);
        let bin = root.join("usr").join("bin");
        let engine = bin.join("winuxcmd.exe");
        std::fs::hard_link(&engine, bin.join("gawk.exe")).unwrap();
        std::fs::hard_link(&engine, bin.join("awk.exe")).unwrap();
        assert!(has_required_command_links(&bin, &engine));

        // A shim left on the previous image reopens activation.
        let stale = bin.join("awk.exe");
        std::fs::remove_file(&stale).unwrap();
        std::fs::write(&stale, b"the previous engine image").unwrap();
        assert!(!has_required_command_links(&bin, &engine));

        // ... and a missing name does too.
        std::fs::remove_file(&stale).unwrap();
        assert!(!has_required_command_links(&bin, &engine));

        let _ = std::fs::remove_dir_all(&root);
    }

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("{}-{}-{}", prefix, std::process::id(), nanos))
    }
}

// Platform-neutral PATH-order tests: this module is NOT Windows-gated
// (unlike the `tests` module above, which stages .exe payloads and
// drive-letter paths), so the niubash#1050 nail runs on Linux CI and on
// the Linux verification legs as well as on Windows.
#[cfg(test)]
mod path_order_tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("{}-{}-{}", prefix, std::process::id(), nanos))
    }

    /// RAII guard restoring the process-global PATH when the test ends
    /// (mirrors the Windows-only `tests::SavedPath`: libtest is pinned
    /// to one thread repo-wide, so no test races this).
    struct SavedPath(Option<std::ffi::OsString>);
    impl SavedPath {
        fn set(dirs: &[PathBuf]) -> Self {
            let saved = std::env::var_os("PATH");
            let joined = std::env::join_paths(dirs).unwrap();
            std::env::set_var("PATH", &joined);
            SavedPath(saved)
        }
    }
    impl Drop for SavedPath {
        fn drop(&mut self) {
            if let Some(ref value) = self.0 {
                std::env::set_var("PATH", value);
            } else {
                std::env::remove_var("PATH");
            }
        }
    }

    fn git_file_name() -> &'static str {
        if cfg!(windows) {
            "git.exe"
        } else {
            "git"
        }
    }

    /// RAII guard for one environment variable (the switch under test,
    /// and the activation skip the injection entry requires).
    struct SavedEnv {
        name: &'static str,
        saved: Option<std::ffi::OsString>,
    }

    impl SavedEnv {
        fn set(name: &'static str, value: Option<&str>) -> Self {
            let saved = std::env::var_os(name);
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
            SavedEnv { name, saved }
        }
    }

    impl Drop for SavedEnv {
        fn drop(&mut self) {
            match &self.saved {
                Some(value) => std::env::set_var(self.name, value),
                None => std::env::remove_var(self.name),
            }
        }
    }

    /// A name only the bundled tree carries, so its first hit proves
    /// the bundled dirs stay reachable in every switch state.
    const BUNDLED_ONLY_NAME: &str = "niu-bundled-only-probe";

    /// Stage for the #1050 PATH-priority pins: a fake bundled root
    /// whose `usr/bin` carries git + bash + sh + one bundled-only name,
    /// and a user directory holding the user's own git AND bash — the
    /// whq12520 shape (one shared shim directory), where promoting the
    /// directory for git's sake used to drag its bash/sh ahead of the
    /// bundled ones too.
    struct PriorityStage {
        root: PathBuf,
        bundled_bin: PathBuf,
        user_dir: PathBuf,
        other_dir: PathBuf,
    }

    fn priority_stage(tag: &str, user_has_git: bool) -> PriorityStage {
        let root = unique_temp_dir(tag);
        let bundled_bin = root.join("usr").join("bin");
        std::fs::create_dir_all(&bundled_bin).unwrap();
        std::fs::write(bundled_bin.join("winuxcmd.exe"), b"").unwrap();
        for name in [git_file_name(), "bash", "sh", BUNDLED_ONLY_NAME] {
            std::fs::write(bundled_bin.join(name), b"bundled").unwrap();
        }
        let user_dir = unique_temp_dir(&format!("{tag}-user"));
        std::fs::create_dir_all(&user_dir).unwrap();
        if user_has_git {
            std::fs::write(user_dir.join(git_file_name()), b"user").unwrap();
        }
        std::fs::write(user_dir.join("bash"), b"user").unwrap();
        let other_dir = unique_temp_dir(&format!("{tag}-other"));
        std::fs::create_dir_all(&other_dir).unwrap();
        PriorityStage {
            root,
            bundled_bin,
            user_dir,
            other_dir,
        }
    }

    impl Drop for PriorityStage {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
            let _ = std::fs::remove_dir_all(&self.user_dir);
            let _ = std::fs::remove_dir_all(&self.other_dir);
        }
    }

    /// Run the real injection entry with the stage's user dirs as the
    /// inherited PATH and the given `NIU_USER_PATH_FIRST` state
    /// (`None` = unset); returns the resulting PATH string.
    fn injected_path(stage: &PriorityStage, switch: Option<&str>) -> String {
        let _saved_path = SavedPath::set(&[stage.user_dir.clone(), stage.other_dir.clone()]);
        let _saved_skip = SavedEnv::set("NIU_SKIP_WINUXCMD_ACTIVATION", Some("1"));
        let _saved_switch = SavedEnv::set("NIU_USER_PATH_FIRST", switch);
        ensure_on_path_with_override(Some(&stage.root)).unwrap();
        std::env::var("PATH").unwrap()
    }

    fn first_hit(path: &str, name: &str) -> Option<PathBuf> {
        std::env::split_paths(path).find(|dir| dir.join(name).is_file())
    }

    /// niubash#1050, captain ruling 2026-11-24: the bundled dirs are
    /// first BY DEFAULT (the #1054 directory promotion is gone), so a
    /// user directory that happens to hold both git and bash — scoop
    /// shims — shadows nothing: git, bash and sh all first-hit the
    /// bundled tree.
    #[test]
    fn issue1050_default_bundled_dirs_win_first_hit() {
        let stage = priority_stage("winuxcmd-1050-default", true);
        let path = injected_path(&stage, None);
        for name in [git_file_name(), "bash", "sh", BUNDLED_ONLY_NAME] {
            assert_eq!(
                first_hit(&path, name),
                Some(stage.bundled_bin.clone()),
                "{name} must first-hit the bundled dir by default; PATH={path}"
            );
        }
        // The bundled dirs stay ahead of the rest of the user's PATH.
        let parts: Vec<PathBuf> = std::env::split_paths(&path).collect();
        let bundled_pos = parts
            .iter()
            .position(|dir| *dir == stage.bundled_bin)
            .expect("bundled usr/bin injected");
        let other_pos = parts
            .iter()
            .position(|dir| *dir == stage.other_dir)
            .expect("other user dir kept");
        assert!(
            bundled_pos < other_pos,
            "bundled dirs stay ahead of user PATH; PATH={path}"
        );
    }

    /// Shared staging for the PATH first-hit pins: a fake bundled root
    /// (with a git in `usr/bin`, as niugit ships) and two plain
    /// directories, one holding a user git.
    struct PromotionStage {
        root: PathBuf,
        bundled_bin: PathBuf,
        user_git_dir: PathBuf,
        other_dir: PathBuf,
    }

    fn promotion_stage(tag: &str) -> PromotionStage {
        let root = unique_temp_dir(tag);
        let bundled_bin = root.join("usr").join("bin");
        std::fs::create_dir_all(&bundled_bin).unwrap();
        std::fs::write(bundled_bin.join("winuxcmd.exe"), b"").unwrap();
        std::fs::write(bundled_bin.join(git_file_name()), b"bundled").unwrap();
        let user_git_dir = unique_temp_dir(&format!("{tag}-user-git"));
        std::fs::create_dir_all(&user_git_dir).unwrap();
        std::fs::write(user_git_dir.join(git_file_name()), b"user").unwrap();
        let other_dir = unique_temp_dir(&format!("{tag}-other"));
        std::fs::create_dir_all(&other_dir).unwrap();
        PromotionStage {
            root,
            bundled_bin,
            user_git_dir,
            other_dir,
        }
    }

    impl Drop for PromotionStage {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
            let _ = std::fs::remove_dir_all(&self.user_git_dir);
            let _ = std::fs::remove_dir_all(&self.other_dir);
        }
    }

    fn injected_dirs(stage: &PromotionStage) -> Vec<PathBuf> {
        injected_path_dirs(&stage.root, &stage.bundled_bin.join("winuxcmd.exe"))
    }

    /// niubash#1067 × #1050 adjudication: the credential seed's gate is
    /// the first-git-on-PATH verdict, not the promotion mechanism — the
    /// same staging must answer `true` for the bundled-first order and
    /// `false` for the user-first order (today produced by the #1050
    /// promotion; after the adjudication deletes it, by
    /// `NIU_USER_PATH_FIRST`), and `false` when no git resolves at all.
    #[test]
    fn issue1067_first_git_verdict_follows_first_hit() {
        let stage = promotion_stage("winuxcmd-1067-first-hit");
        let bundled = injected_dirs(&stage);
        let sep = path_list_separator();
        let bundled_first = format!(
            "{}{}{}{}{}",
            stage.bundled_bin.display(),
            sep,
            stage.other_dir.display(),
            sep,
            stage.user_git_dir.display()
        );
        let entries: Vec<&str> = bundled_first.split(sep).collect();
        assert!(
            first_git_dir_is_bundled(&entries, &bundled),
            "bundled git leads PATH={bundled_first}"
        );
        let user_first = format!(
            "{}{}{}{}{}",
            stage.user_git_dir.display(),
            sep,
            stage.bundled_bin.display(),
            sep,
            stage.other_dir.display()
        );
        let entries: Vec<&str> = user_first.split(sep).collect();
        assert!(
            !first_git_dir_is_bundled(&entries, &bundled),
            "user git leads PATH={user_first}"
        );
        let _ = std::fs::remove_file(stage.bundled_bin.join(git_file_name()));
        let _ = std::fs::remove_file(stage.user_git_dir.join(git_file_name()));
        let entries: Vec<&str> = bundled_first.split(sep).collect();
        assert!(
            !first_git_dir_is_bundled(&entries, &bundled),
            "no git on PATH={bundled_first}"
        );
    }

    /// niubash#1110 (captain ruling re-scoping the #1100 pin): the
    /// credential seed's gate judges the session's *effective* PATH —
    /// the inherited PATH with the injection applied — not the
    /// inherited PATH alone. The #1100 host-failing shape (an
    /// inherited PATH whose only git is the user's) must now ALLOW
    /// the seed in the default mode, because the bundled dirs prepend
    /// and the bundled git leads the session; the veto survives only
    /// where the user's git really does lead the session, i.e.
    /// `NIU_USER_PATH_FIRST=1` with the foreign git ahead of the
    /// appended bundled dirs.
    #[test]
    fn issue1110_seed_gate_judges_the_effective_path() {
        let stage = promotion_stage("winuxcmd-1110-seed-gate");
        let bundled = injected_dirs(&stage);
        let user_only = stage.user_git_dir.display().to_string();
        assert!(
            credential_seed_allowed_on_effective_path(&user_only, &bundled, false),
            "default mode: the bundled git leads the effective PATH built from \
             inherited PATH={user_only}, so the seed must be planted (niubash#1110)"
        );
        assert!(
            !credential_seed_allowed_on_effective_path(&user_only, &bundled, true),
            "user-first mode: the user git leads the effective PATH built from \
             inherited PATH={user_only}, so the seed must be vetoed (niubash#1100)"
        );
        let sep = path_list_separator();
        let bundled_first = format!(
            "{}{}{}",
            stage.bundled_bin.display(),
            sep,
            stage.user_git_dir.display()
        );
        assert!(
            credential_seed_allowed_on_effective_path(&bundled_first, &bundled, false),
            "bundled git first on inherited PATH={bundled_first} must allow the seed"
        );
        assert!(
            !credential_seed_allowed_on_effective_path(&bundled_first, &bundled, true),
            "user-first mode re-appends the bundled dirs behind the inherited \
             order, so the user git leads PATH={bundled_first} and must veto the seed"
        );
        let no_git = stage.other_dir.display().to_string();
        assert!(
            credential_seed_allowed_on_effective_path(&no_git, &bundled, false),
            "no git on inherited PATH={no_git} must allow the seed (default mode)"
        );
        assert!(
            credential_seed_allowed_on_effective_path(&no_git, &bundled, true),
            "no git on inherited PATH={no_git} must allow the seed (user-first mode)"
        );
    }

    /// niubash#1144 §4.3: in a dual-layer install the session PATH is
    /// led by the *user* layer's block, so a git living in the user
    /// layer is the session's first git even though it is not the
    /// bundled (machine) git. The gate must judge the session blocks
    /// against the machine bundled set: the user-layer git vetoes the
    /// seed; with no user-layer git, the bundled git leads and the
    /// seed is allowed.
    #[test]
    fn issue1144_seed_gate_judges_the_dual_layer_session_path() {
        use crate::dual_layer::{session_path_blocks, ScopePriority};
        let stage = promotion_stage("winuxcmd-1144-seed-gate");
        let bundled = injected_dirs(&stage);
        // A user layer whose usr/local/bin holds the user's own git.
        let user_root = unique_temp_dir("winuxcmd-1144-user-layer");
        let user_bin = user_root.join("usr").join("local").join("bin");
        std::fs::create_dir_all(&user_bin).unwrap();
        std::fs::write(user_bin.join(git_file_name()), b"user").unwrap();
        let app_root = stage.root.parent().unwrap().to_path_buf();
        let session_dirs =
            session_path_blocks(&user_root, &stage.root, &app_root, ScopePriority::User);
        let inherited = stage.other_dir.display().to_string();
        assert!(
            !credential_seed_allowed_on_session_path(&inherited, &session_dirs, &bundled, false),
            "the user-layer git leads the dual-layer session PATH and must veto the seed"
        );
        // Control: no git in the user layer — the bundled git is the
        // session's first git and the seed is allowed.
        std::fs::remove_file(user_bin.join(git_file_name())).unwrap();
        assert!(
            credential_seed_allowed_on_session_path(&inherited, &session_dirs, &bundled, false),
            "with no user-layer git, the bundled git leads the session and allows the seed"
        );
        let _ = std::fs::remove_dir_all(&user_root);
    }

    /// `NIU_USER_PATH_FIRST=0` is the default spelled out: bundled wins.
    #[test]
    fn issue1050_switch_zero_behaves_like_default() {
        let stage = priority_stage("winuxcmd-1050-switch0", true);
        let path = injected_path(&stage, Some("0"));
        for name in [git_file_name(), "bash"] {
            assert_eq!(
                first_hit(&path, name),
                Some(stage.bundled_bin.clone()),
                "{name} must first-hit the bundled dir with switch=0; PATH={path}"
            );
        }
    }

    /// `NIU_USER_PATH_FIRST=1`: the user's inherited PATH order wins
    /// wholesale — the user's git and bash first-hit the user dir —
    /// while the bundled dirs append behind it, so a bundled-only
    /// command still resolves as a fallback.
    #[test]
    fn issue1050_switch_one_user_path_wins_bundled_stays_reachable() {
        let stage = priority_stage("winuxcmd-1050-switch1", true);
        let path = injected_path(&stage, Some("1"));
        for name in [git_file_name(), "bash"] {
            assert_eq!(
                first_hit(&path, name),
                Some(stage.user_dir.clone()),
                "{name} must first-hit the user dir with switch=1; PATH={path}"
            );
        }
        assert_eq!(
            first_hit(&path, BUNDLED_ONLY_NAME),
            Some(stage.bundled_bin.clone()),
            "bundled-only command must stay reachable with switch=1; PATH={path}"
        );
        // User order is preserved whole, bundled dirs behind all of it.
        let parts: Vec<PathBuf> = std::env::split_paths(&path).collect();
        let user_pos = parts
            .iter()
            .position(|dir| *dir == stage.user_dir)
            .expect("user dir kept");
        let other_pos = parts
            .iter()
            .position(|dir| *dir == stage.other_dir)
            .expect("other user dir kept");
        let bundled_pos = parts
            .iter()
            .position(|dir| *dir == stage.bundled_bin)
            .expect("bundled usr/bin injected");
        assert!(
            user_pos < other_pos && other_pos < bundled_pos,
            "user PATH order first, bundled appended; PATH={path}"
        );
    }

    /// With no user git anywhere, injection changes PATH by exactly
    /// the bundled prepend and nothing else (the deleted promotion had
    /// no observable effect in this shape either — invariance guard).
    #[test]
    fn issue1050_without_user_git_injection_is_pure_prepend() {
        let stage = priority_stage("winuxcmd-1050-no-user-git", false);
        let original = std::env::join_paths([stage.user_dir.clone(), stage.other_dir.clone()])
            .unwrap()
            .to_string_lossy()
            .to_string();
        let exe = stage.bundled_bin.join("winuxcmd.exe");
        let expected = path_with_dirs_prepended(&original, &injected_path_dirs(&stage.root, &exe));
        let path = injected_path(&stage, None);
        assert_eq!(
            std::env::split_paths(&path).collect::<Vec<_>>(),
            std::env::split_paths(&expected).collect::<Vec<_>>(),
            "PATH={path}"
        );
    }

    #[test]
    fn issue1002_reconcile_env_faces_provisions_and_heals_env_exe() {
        let root = unique_temp_dir("winuxcmd-1002-env-faces");
        let usr_bin = root.join("usr").join("bin");
        let entry_bin = root.join("bin");
        std::fs::create_dir_all(&usr_bin).unwrap();
        std::fs::create_dir_all(&entry_bin).unwrap();
        let engine = usr_bin.join("winuxcmd.exe");
        std::fs::write(&engine, b"the installed engine").unwrap();

        // Creates missing env.exe in both usr/bin and bin.
        let created = reconcile_env_faces(&root, false);
        assert_eq!(created.created.len(), 2, "{created:?}");
        assert!(created.failed.is_empty(), "{created:?}");
        assert!(crate::shell_links::same_file(
            &engine,
            &usr_bin.join("env.exe")
        ));
        assert!(crate::shell_links::same_file(
            &engine,
            &entry_bin.join("env.exe")
        ));

        // Stale env.exe is skipped without --force and healed+backed up with --force.
        let stale = entry_bin.join("env.exe");
        std::fs::remove_file(&stale).unwrap();
        std::fs::write(&stale, b"stale env binary").unwrap();
        let skipped = reconcile_env_faces(&root, false);
        assert_eq!(skipped.already_current.len(), 1, "{skipped:?}");
        assert_eq!(skipped.skipped.len(), 1, "{skipped:?}");

        let healed = reconcile_env_faces(&root, true);
        assert_eq!(healed.created.len(), 1, "{healed:?}");
        assert_eq!(healed.backed_up.len(), 1, "{healed:?}");
        assert!(crate::shell_links::same_file(&engine, &stale));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn issue1067_gitconfig_detects_unscoped_credential_helper_only() {
        assert!(gitconfig_has_unscoped_credential_helper(
            "[credential]\n\thelper = manager\n"
        ));
        assert!(gitconfig_has_unscoped_credential_helper(
            "[credential]\n\thelper =\n"
        ));
        assert!(gitconfig_has_unscoped_credential_helper(
            "[Credential]\n  HELPER = store\n[user]\n  name = Alice\n"
        ));
        assert!(!gitconfig_has_unscoped_credential_helper(
            "[credential \"https://github.com\"]\n\thelper = !gh auth git-credential\n"
        ));
        assert!(!gitconfig_has_unscoped_credential_helper(
            "[user]\n\tname = Alice\n# [credential]\n# helper = store\n"
        ));
    }

    #[test]
    fn issue1067_format_credential_helper_command_handles_spaces_and_quotes() {
        assert_eq!(
            format_git_credential_helper_command(Path::new(
                r"C:\Program Files\Git\mingw64\bin\git-credential-manager.exe"
            )),
            "!'C:/Program Files/Git/mingw64/bin/git-credential-manager.exe'"
        );
        assert_eq!(
            format_git_credential_helper_command(Path::new(
                r"C:\Users\O'Brien\gcm\git-credential-manager.exe"
            )),
            "!'C:/Users/O'\\''Brien/gcm/git-credential-manager.exe'"
        );
    }

    #[test]
    fn issue1067_host_gcm_candidates_include_standard_locations() {
        use std::ffi::OsStr;
        let candidates = host_gcm_candidates_from_env(
            Some(OsStr::new(r"C:\Program Files")),
            Some(OsStr::new(r"C:\Program Files (x86)")),
            Some(OsStr::new(r"C:\Users\alice\AppData\Local")),
            Some(OsStr::new(r"C:\Users\alice")),
        );
        assert!(candidates.contains(&PathBuf::from(
            r"C:\Program Files\Git\mingw64\bin\git-credential-manager.exe"
        )));
        assert!(candidates.contains(&PathBuf::from(
            r"C:\Program Files\Git Credential Manager\git-credential-manager.exe"
        )));
        assert!(candidates.contains(&PathBuf::from(
            r"C:\Users\alice\AppData\Local\Programs\Git\mingw64\bin\git-credential-manager.exe"
        )));
        assert!(candidates.contains(&PathBuf::from(
            r"C:\Users\alice\scoop\apps\git\current\mingw64\bin\git-credential-manager.exe"
        )));
        assert!(candidates.contains(&PathBuf::from(
            r"C:\Program Files\Git\mingw64\libexec\git-core\git-credential-manager-core.exe"
        )));
    }

    #[test]
    fn issue1109_host_gcm_candidates_include_ucrt64_locations() {
        use std::ffi::OsStr;
        let candidates = host_gcm_candidates_from_env(
            Some(OsStr::new(r"C:\Program Files")),
            Some(OsStr::new(r"C:\Program Files (x86)")),
            Some(OsStr::new(r"C:\Users\alice\AppData\Local")),
            Some(OsStr::new(r"C:\Users\alice")),
        );
        // Git for Windows 2.56+ installs GCM under the ucrt64 prefix
        // (niubash#1109); the mingw64 locations stay probed for
        // pre-2.56 installs (see the #1067 pin above).
        assert!(candidates.contains(&PathBuf::from(
            r"C:\Program Files\Git\ucrt64\bin\git-credential-manager.exe"
        )));
        assert!(candidates.contains(&PathBuf::from(
            r"C:\Program Files\Git\ucrt64\libexec\git-core\git-credential-manager.exe"
        )));
        assert!(candidates.contains(&PathBuf::from(
            r"C:\Users\alice\AppData\Local\Programs\Git\ucrt64\bin\git-credential-manager.exe"
        )));
        assert!(candidates.contains(&PathBuf::from(
            r"C:\Users\alice\scoop\apps\git\current\ucrt64\bin\git-credential-manager.exe"
        )));
        assert!(candidates.contains(&PathBuf::from(
            r"C:\Program Files\Git\ucrt64\libexec\git-core\git-credential-manager-core.exe"
        )));
        assert!(candidates.contains(&PathBuf::from(
            r"C:\Program Files\Git\ucrt64\bin\git-credential-manager-core.exe"
        )));
    }
}
