//! Bundled `niu-git` credential-helper discovery and fallback seeding (niubash#1067).

#[cfg(any(windows, test))]
use std::path::{Path, PathBuf};

#[cfg(any(windows, test))]
use super::{
    comparable_path_entry, path_list_separator, path_with_dirs_appended, path_with_dirs_prepended,
};
#[cfg(windows)]
use super::{find_file_in_path_dirs, injected_path_dirs, user_path_first};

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
pub(super) fn seed_niugit_credential_helper(root: &Path, exe: &Path, inherited_path: &str) {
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
pub(super) fn first_git_dir_is_bundled(entries: &[&str], bundled_dirs: &[PathBuf]) -> bool {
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
#[cfg(test)]
pub(super) fn credential_seed_allowed_on_effective_path(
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
pub(super) fn credential_seed_allowed_on_session_path(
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
pub(super) fn host_gcm_candidates_from_env(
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
