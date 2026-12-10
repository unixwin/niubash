use anyhow::{Context, Result};
use niubash_runtime::install_scope::{InstallScope, LaunchElevation};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(windows)]
use std::ffi::c_void;
#[cfg(windows)]
use std::mem::size_of;
#[cfg(windows)]
use std::ptr;
#[cfg(windows)]
use windows_sys::Win32::Foundation::{GetLastError, ERROR_INSUFFICIENT_BUFFER};
#[cfg(windows)]
use windows_sys::Win32::Networking::WinHttp::{
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpQueryOption, WinHttpReadData,
    WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE,
    WINHTTP_FLAG_SECURE, WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS,
    WINHTTP_OPTION_URL, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

// Same closed-pipe contract as the crate-root shadowing in main.rs
// (#125/#140): self-update progress output must not abort when the reader
// closed stdout.
macro_rules! println {
    () => {
        crate::write_stdout_lossy("\n")
    };
    ($($arg:tt)*) => {
        crate::write_stdout_lossy(&format!("{}\n", format_args!($($arg)*)))
    };
}

const DEFAULT_REPO: &str = "unixwin/niubash";
#[cfg(windows)]
const USER_AGENT: &str = concat!("niubash/", env!("CARGO_PKG_VERSION"));
const HTTP_TIMEOUT_MS: i32 = 30_000;
const UPDATE_CHECK_TIMEOUT_MS: i32 = 2_500;
const UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const INSTALLER_ARGS: [&str; 5] = [
    "/VERYSILENT",
    "/SUPPRESSMSGBOXES",
    "/NORESTART",
    "/CLOSEAPPLICATIONS",
    "/FORCECLOSEAPPLICATIONS",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfUpdateOptions {
    pub check: bool,
    pub dry_run: bool,
    pub force: bool,
    pub no_elevate: bool,
    pub repo: String,
}

impl Default for SelfUpdateOptions {
    fn default() -> Self {
        Self {
            check: false,
            dry_run: false,
            force: false,
            no_elevate: false,
            repo: DEFAULT_REPO.to_string(),
        }
    }
}

/// Whether `CI` counts as truthy (design §9.1): `1`/`true`/`yes`,
/// case-insensitive.
#[cfg_attr(not(windows), allow(dead_code))]
fn ci_truthy(value: Option<&str>) -> bool {
    value.is_some_and(|raw| {
        let raw = raw.trim();
        raw == "1" || raw.eq_ignore_ascii_case("true") || raw.eq_ignore_ascii_case("yes")
    })
}

/// The §9.1 fail-fast decision, pure form: a non-elevated per-machine
/// self-update must not prompt — and must stop before any download —
/// when any non-interactive condition holds.
#[cfg_attr(not(windows), allow(dead_code))]
fn elevation_blocked(
    scope: InstallScope,
    process_elevated: bool,
    no_elevate: bool,
    ci: Option<&str>,
    ssh_session: bool,
    has_console: bool,
) -> bool {
    if scope != InstallScope::AllUsers || process_elevated {
        return false;
    }
    no_elevate || ci_truthy(ci) || ssh_session || !has_console
}

/// The live §9.1 guard. `Some(message)` means: print it, exit non-zero,
/// download nothing, show no UAC prompt. `--check` and `--dry-run`
/// never launch the installer (check does not even download), so the
/// guard does not apply to them: non-elevated automation keeps its
/// patch visibility on a per-machine install.
fn non_interactive_update_block(options: &SelfUpdateOptions) -> Option<String> {
    if options.check || options.dry_run {
        return None;
    }
    #[cfg(windows)]
    {
        let ssh_session = std::env::var_os("SSH_CONNECTION").is_some()
            || std::env::var_os("SSH_CLIENT").is_some();
        // SAFETY: GetConsoleWindow takes no arguments; NULL means this
        // process has no attached console.
        let has_console = unsafe {
            windows_sys::Win32::System::Console::GetConsoleWindow() != std::ptr::null_mut()
        };
        if elevation_blocked(
            active_install_scope(),
            niubash_runtime::install_scope::process_is_elevated(),
            options.no_elevate,
            std::env::var("CI").ok().as_deref(),
            ssh_session,
            has_console,
        ) {
            // No `niu:` prefix in the message itself: the binary's
            // error funnel adds it, rendering exactly the §9.1 line.
            return Some(
                "this is a machine-wide installation; re-run 'niu --self-update' \
                 from an elevated shell"
                    .to_string(),
            );
        }
        None
    }
    #[cfg(not(windows))]
    {
        let _ = options;
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GitHubRelease {
    tag_name: String,
    html_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
}

/// A package manager that owns this install's files and therefore its
/// updates. Self-update replaces the install by running the Inno Setup
/// installer with `/DIR=<this install>`; on a managed install that would
/// write an Inno-registered tree (uninstaller, PATH entry, Windows Terminal
/// profile) into a directory the manager tracks by version, so self-update
/// steps aside and names the manager's own update verb instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExternalManager {
    /// MSIX / Microsoft Store (niubash#495): the package root is read-only.
    Store,
    /// Scoop (niubash#997): the app directory carries Scoop's install receipt.
    /// `global` marks a `scoop install --global` app (niubash#1144): it lives
    /// under Scoop's machine-wide root and only `scoop update --global`, run
    /// from an elevated shell, updates it.
    Scoop { global: bool },
}

fn external_manager() -> Option<ExternalManager> {
    if niubash_runtime::msix::is_packaged() {
        Some(ExternalManager::Store)
    } else {
        scoop_install_root().map(|root| ExternalManager::Scoop {
            global: is_scoop_global_root(&root, &scoop_global_dirs()),
        })
    }
}

/// Scoop writes its install receipt into every app version directory it
/// installs, and reads it back to enumerate and update installed apps:
/// `scoop-install.json` (current Scoop, `lib/manifest.ps1` save_install_info)
/// or `install.json` (older releases; both names are read by
/// `libexec/scoop-list.ps1` and `lib/versions.ps1`). The niubash zip ships
/// neither name, so the receipt next to `niu.exe` is Scoop's ownership mark.
#[cfg_attr(not(windows), allow(dead_code))]
fn is_scoop_install_root(root: &Path) -> bool {
    ["scoop-install.json", "install.json"]
        .iter()
        .any(|receipt| root.join(receipt).is_file())
}

/// The running install's root when Scoop owns it.
#[cfg(windows)]
fn scoop_install_root() -> Option<PathBuf> {
    active_install_dir().filter(|root| is_scoop_install_root(root))
}

#[cfg(not(windows))]
fn scoop_install_root() -> Option<PathBuf> {
    None
}

/// Scoop's machine-wide roots, where `scoop install --global` puts apps:
/// `SCOOP_GLOBAL` when set, then the default `%ProgramData%\scoop` (Scoop
/// `lib/core.ps1` `$globaldir`). The `global_path` config key, Scoop's third
/// spelling, is not read: an app under a root moved there reads as per-user,
/// and its notice omits `--global`.
fn scoop_global_dirs() -> Vec<PathBuf> {
    ["SCOOP_GLOBAL", "ProgramData"]
        .iter()
        .filter_map(|name| {
            let value = std::env::var_os(name).filter(|value| !value.is_empty())?;
            let dir = PathBuf::from(value);
            Some(if *name == "ProgramData" {
                dir.join("scoop")
            } else {
                dir
            })
        })
        .collect()
}

/// Whether the Scoop app at `root` is a global (`--global`) install: it
/// lies under one of Scoop's machine-wide roots.
fn is_scoop_global_root(root: &Path, global_dirs: &[PathBuf]) -> bool {
    global_dirs
        .iter()
        .any(|dir| niubash_runtime::install_scope::path_is_within(root, dir))
}

/// What a `--self-update` run actually did. A REPL-spawned child
/// ([`niubash_runtime::repl::spawn_self_update`] sets
/// [`niubash_runtime::repl::SELF_UPDATE_HANDOFF_ENV`]) reports
/// [`SelfUpdateOutcome::InstallerLaunched`] through
/// [`niubash_runtime::repl::SELF_UPDATE_HANDOFF_EXIT_CODE`] so the parent
/// session ends ONLY when niu.exe is actually being replaced — every
/// other outcome leaves the interactive shell alive (niubash#1013: an
/// already-current check used to kill the session unconditionally).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelfUpdateOutcome {
    /// The installer was launched; running niu processes will be closed
    /// and niu.exe replaced.
    InstallerLaunched,
    /// Nothing was installed: already current (or a newer local build),
    /// `--help`, `--check`/`--dry-run`, or a Store/Scoop-managed install.
    NoInstall,
}

pub fn run(args: &[String]) -> Result<()> {
    let outcome = run_with_manager(args, external_manager())?;
    if let Some(code) = handoff_exit_status(
        outcome,
        std::env::var_os(niubash_runtime::repl::SELF_UPDATE_HANDOFF_ENV).is_some(),
    ) {
        crate::piped_stdout::finish_and_exit(code);
    }
    Ok(())
}

/// The exit status a `--self-update` child reports under the REPL hand-off
/// marker: the dedicated verdict code only when the installer actually
/// launched. `None` keeps the ordinary exit contract — status 0 for a
/// completed no-op, 1 for a failure — for direct `niu --self-update` runs.
fn handoff_exit_status(outcome: SelfUpdateOutcome, handoff: bool) -> Option<i32> {
    (outcome == SelfUpdateOutcome::InstallerLaunched && handoff)
        .then_some(niubash_runtime::repl::SELF_UPDATE_HANDOFF_EXIT_CODE)
}

fn run_with_manager(
    args: &[String],
    manager: Option<ExternalManager>,
) -> Result<SelfUpdateOutcome> {
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "-h" | "--help"))
    {
        print_self_update_usage();
        return Ok(SelfUpdateOutcome::NoInstall);
    }

    // niubash#495: an MSIX install is serviced by the Microsoft Store —
    // overwriting the packaged exe would fail against the read-only
    // package root, so self-update is a no-op that points at the Store.
    // niubash#997: a Scoop install is serviced by `scoop update` the same way.
    if let Some(manager) = manager {
        println!("{}", managed_notice(manager));
        return Ok(SelfUpdateOutcome::NoInstall);
    }

    let options = parse_options(args)?;
    if !self_update_supported() {
        anyhow::bail!("self-update is not supported on this platform yet");
    }
    // niubash#1144 §9.1: fail fast before any download when elevation
    // would be needed but prompting is not allowed here.
    if let Some(message) = non_interactive_update_block(&options) {
        anyhow::bail!("{message}");
    }
    let release = resolve_latest_release(&options.repo, HTTP_TIMEOUT_MS)?;
    run_resolved_update(&options, release)
}

/// The update decision and execution once the latest release is known.
/// Split from [`run_with_manager`] so the already-current / newer-local /
/// `--check` exits are unit-testable without a network round-trip
/// (niubash#1013).
fn run_resolved_update(
    options: &SelfUpdateOptions,
    release: GitHubRelease,
) -> Result<SelfUpdateOutcome> {
    let current_tag = format!("v{}", env!("CARGO_PKG_VERSION"));

    if !options.force && !release_is_newer(&release.tag_name, &current_tag) {
        if release.tag_name == current_tag {
            println!("Niubash is already up to date ({current_tag})");
        } else {
            println!(
                "Current Niubash {current_tag} is newer than latest published release {}",
                release.tag_name
            );
        }
        return Ok(SelfUpdateOutcome::NoInstall);
    }

    let arch = release_arch();
    println!(
        "Latest Niubash release: {} ({})",
        release.tag_name, release.html_url
    );

    let assets = installer_assets(&options.repo, &release.tag_name, arch);
    let asset = assets
        .first()
        .expect("installer_assets always returns at least one asset");

    println!("Installer: {}", asset.name);

    if options.check {
        return Ok(SelfUpdateOutcome::NoInstall);
    }

    let installer_path = download_verified_installer(&options.repo, &release.tag_name, &assets)?;
    println!("Downloaded: {}", installer_path.display());

    if options.dry_run {
        return Ok(SelfUpdateOutcome::NoInstall);
    }

    validate_installer_payload(&installer_path)?;
    launch_installer(&installer_path)?;

    println!("Installer started. Niubash will finish updating after open Niubash sessions close.");
    Ok(SelfUpdateOutcome::InstallerLaunched)
}

/// Self-update ships as a Windows Inno Setup installer over WinHTTP; there
/// is no Unix install channel yet (cross-platform ledger N5).
#[cfg(not(windows))]
fn self_update_supported() -> bool {
    false
}

#[cfg(windows)]
fn self_update_supported() -> bool {
    true
}

/// The no-op message a managed install prints instead of updating: a Store
/// package is serviced by the Store, never by an in-place exe overwrite
/// against the read-only package root (niubash#495); a Scoop app by
/// `scoop update` (niubash#997).
fn managed_notice(manager: ExternalManager) -> String {
    let version = env!("CARGO_PKG_VERSION");
    match manager {
        ExternalManager::Store => format!(
            "Niubash {version} is managed by the Microsoft Store — update it from the Store; \
             self-update does not apply to this install."
        ),
        ExternalManager::Scoop { global: false } => format!(
            "Niubash {version} is managed by Scoop — update it with `scoop update niubash`; \
             self-update does not apply to this install."
        ),
        ExternalManager::Scoop { global: true } => format!(
            "Niubash {version} is a global Scoop install — update it with \
             `scoop update niubash --global` from an elevated shell; self-update does not \
             apply to this install."
        ),
    }
}

/// niubash#1175: print a one-time, print-only star line on the first
/// interactive launch of a newly updated version. Never reads input, never
/// touches credentials, never triggers on fresh installs, and mirrors the
/// update hint's gating (interactive only, non-managed, self-update supported,
/// update checks enabled).
pub fn maybe_print_star_line() {
    if !self_update_supported() || update_check_disabled() || external_manager().is_some() {
        return;
    }
    if let Some(message) =
        evaluate_post_update_star_line(&update_state_dir(), env!("CARGO_PKG_VERSION"))
    {
        println!("{message}");
    }
}

fn format_star_line(version: &str) -> String {
    let version = version.trim_start_matches('v');
    format!(
        "  ★ Thanks for updating to niu v{version}!\n    If niu makes your terminal a happier place, a star would mean a lot:\n    https://github.com/{DEFAULT_REPO}"
    )
}

fn evaluate_post_update_star_line(state_dir: &Path, current_version: &str) -> Option<String> {
    let version_path = state_dir.join("last-run-version.stamp");
    let shown_path = state_dir.join("star-shown.stamp");
    let prior = std::fs::read_to_string(&version_path)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());

    if std::fs::create_dir_all(state_dir).is_ok() {
        let _ = std::fs::write(&version_path, format!("{current_version}\n"));
    }

    if shown_path.exists() {
        return None;
    }

    let prior = prior?;
    let current_tag = format!("v{}", current_version.trim_start_matches('v'));
    let prior_tag = format!("v{}", prior.trim_start_matches('v'));
    if !release_is_newer(&current_tag, &prior_tag) {
        return None;
    }

    if std::fs::write(&shown_path, format!("{current_tag}\n")).is_err() {
        return None;
    }

    Some(format_star_line(current_version))
}

pub fn maybe_print_update_hint() {
    // No self-update channel exists off Windows yet (ledger N5): skip the
    // background check instead of spawning a thread that can only fail.
    // Managed installs are also skipped: the Store (niubash#495) or Scoop
    // (niubash#997) ships their updates, so a "run self-update" hint is
    // wrong there.
    if !self_update_supported()
        || update_check_disabled()
        || !update_check_due()
        || external_manager().is_some()
    {
        return;
    }

    // Never on the startup critical path: a pathological network (DNS black
    // hole, WPAD proxy probes) can hold a WinHTTP request far past its
    // nominal timeout, and every new window used to pay that before the
    // first prompt appeared. Check on a background thread; the hint lands in
    // the REPL's pending-notice queue and prints above a later prompt.
    std::thread::Builder::new()
        .name("niu-update-check".to_string())
        .spawn(|| {
            let result = resolve_latest_release(DEFAULT_REPO, UPDATE_CHECK_TIMEOUT_MS);
            match result {
                Ok(release) => {
                    let _ = write_update_check_stamp();
                    let current_tag = format!("v{}", env!("CARGO_PKG_VERSION"));
                    if release_is_newer(&release.tag_name, &current_tag) {
                        niubash_runtime::repl::set_pending_notice(update_hint(
                            &release.tag_name,
                            active_install_scope(),
                        ));
                    }
                }
                Err(err) => {
                    log::debug!("niubash update check failed: {err}");
                    let _ = write_update_check_stamp();
                }
            }
        })
        .ok();
}

/// The pending notice for an available update. An all-users install says up
/// front that the update will ask for administrator approval (niubash#1144),
/// so the prompt `self-update` raises is expected.
fn update_hint(tag: &str, scope: InstallScope) -> String {
    let approval = if scope.requires_elevation() {
        "; this all-users install asks for administrator approval"
    } else {
        ""
    };
    format!(
        "niubash: update available: {tag} (run 'self-update' in the REPL, or 'niu --self-update' \
         outside it{approval})"
    )
}

/// The installer scope that owns the running install.
#[cfg(windows)]
fn active_install_scope() -> InstallScope {
    active_install_dir()
        .map(|root| InstallScope::of(&root))
        .unwrap_or(InstallScope::Unregistered)
}

#[cfg(not(windows))]
fn active_install_scope() -> InstallScope {
    InstallScope::Unregistered
}

fn parse_options(args: &[String]) -> Result<SelfUpdateOptions> {
    let mut options = SelfUpdateOptions::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--check" => options.check = true,
            "--dry-run" => options.dry_run = true,
            "--force" => options.force = true,
            "--no-elevate" => options.no_elevate = true,
            "--repo" => {
                i += 1;
                let Some(repo) = args.get(i) else {
                    anyhow::bail!("--repo requires owner/name");
                };
                options.repo = repo.clone();
            }
            unknown => anyhow::bail!("unknown --self-update option '{}'", unknown),
        }
        i += 1;
    }
    Ok(options)
}

fn print_self_update_usage() {
    println!("Usage: niu update [--check|--dry-run] [--force] [--no-elevate] [--repo owner/name]");
    println!(
        "       niu --self-update [--check|--dry-run] [--force] [--no-elevate] [--repo owner/name]"
    );
    println!("       self-update [--check|--dry-run] [--force] [--no-elevate] [--repo owner/name]");
    println!();
    println!("Inside the Niubash REPL, run `self-update` or `update-niubash`; the current shell exits after handing off the update.");
}

fn validate_installer_payload(path: &Path) -> Result<()> {
    let header =
        std::fs::read(path).with_context(|| format!("read installer {}", path.display()))?;
    if header.len() < 2 || &header[..2] != b"MZ" {
        anyhow::bail!(
            "downloaded installer {} is not a Windows executable",
            path.display()
        );
    }
    Ok(())
}

#[cfg(windows)]
fn active_install_dir() -> Option<PathBuf> {
    install_root_for_executable(&std::env::current_exe().ok()?)
}

#[cfg(windows)]
fn install_root_for_executable(executable: &Path) -> Option<PathBuf> {
    let mut candidate = executable.parent()?.to_path_buf();
    for _ in 0..5 {
        if candidate.join("niu.exe").is_file() && candidate.join("winuxcmd").is_dir() {
            return Some(candidate);
        }
        candidate = candidate.parent()?.to_path_buf();
    }
    None
}

/// Run the verified installer on the installation that launched it, in the
/// scope that owns it (niubash#1144).
///
/// An all-users tree is administrator-owned, so its installer must run
/// elevated. niu asks for that elevation itself (`runas`) instead of leaving
/// it to the installer: the launch call returns only once the prompt was
/// answered, so a declined prompt surfaces here — while the REPL session that
/// handed off is still alive — as a plain error, and nothing was started,
/// changed, or closed. An already-elevated shell launches directly.
#[cfg(windows)]
fn launch_installer(installer_path: &Path) -> Result<()> {
    let install_dir = active_install_dir();
    let scope = install_dir
        .as_deref()
        .map(InstallScope::of)
        .unwrap_or(InstallScope::Unregistered);
    if let Some(install_dir) = &install_dir {
        println!("{}", update_target_line(install_dir, scope));
    }
    let elevation = launch_elevation(scope, niubash_runtime::install_scope::process_is_elevated());
    if elevation == LaunchElevation::RequestAdministrator {
        println!(
            "This installation is shared by all users: approve the Windows administrator \
             prompt to update it."
        );
    }
    let parameters = installer_parameters(install_dir.as_deref(), scope);
    niubash_runtime::install_scope::launch_detached(installer_path, &parameters, elevation)
        .map_err(|error| launch_error(installer_path, install_dir.as_deref(), scope, &error))
}

/// The installer command line: the silent forced-close contract, the
/// install mode of the scope that owns the tree — always explicit, so the
/// installer neither guesses from another registration nor asks with its
/// install-mode dialog (niubash#1144) — and the tree itself as `/DIR`.
#[cfg_attr(not(windows), allow(dead_code))]
fn installer_parameters(install_dir: Option<&Path>, scope: InstallScope) -> String {
    let mut parameters = INSTALLER_ARGS.join(" ");
    parameters.push(' ');
    parameters.push_str(scope.installer_switch());
    if let Some(install_dir) = install_dir {
        // Keep self-update on the installation that launched it. Without an
        // explicit /DIR, Inno Setup may install a second copy under the
        // scope's default directory and leave this copy unchanged.
        parameters.push_str(" /DIR=\"");
        parameters.push_str(&install_dir.to_string_lossy());
        parameters.push('"');
    }
    parameters
}

/// Elevate exactly when the scope needs administrator rights this process
/// does not already hold.
#[cfg_attr(not(windows), allow(dead_code))]
fn launch_elevation(scope: InstallScope, process_elevated: bool) -> LaunchElevation {
    if scope.requires_elevation() && !process_elevated {
        LaunchElevation::RequestAdministrator
    } else {
        LaunchElevation::Inherit
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn update_target_line(install_dir: &Path, scope: InstallScope) -> String {
    match scope {
        InstallScope::AllUsers | InstallScope::CurrentUser => format!(
            "Update target: {} (installed for {})",
            install_dir.display(),
            scope.label()
        ),
        InstallScope::Unregistered => format!("Update target: {}", install_dir.display()),
    }
}

/// The error a failed launch reports. A declined (or impossible) elevation
/// prompt is `ERROR_CANCELLED`: name what did not happen and the two ways
/// forward, never a bare Win32 code.
#[cfg_attr(not(windows), allow(dead_code))]
fn launch_error(
    installer_path: &Path,
    install_dir: Option<&Path>,
    scope: InstallScope,
    error: &std::io::Error,
) -> anyhow::Error {
    if error.raw_os_error() == Some(niubash_runtime::install_scope::ERROR_CANCELLED) {
        let target = install_dir
            .map(|dir| dir.display().to_string())
            .unwrap_or_else(|| "this installation".to_string());
        return if scope.requires_elevation() {
            anyhow::anyhow!(
                "administrator approval was not granted, so the all-users installation at \
                 {target} was not updated; run `niu --self-update` again and approve the \
                 Windows prompt, or ask an administrator to run it from an elevated shell"
            )
        } else {
            anyhow::anyhow!(
                "the installer launch was cancelled, so {target} was not updated; run \
                 `niu --self-update` again to retry"
            )
        };
    }
    anyhow::anyhow!(
        "start installer {} failed: {error}",
        installer_path.display()
    )
}

#[cfg(not(windows))]
fn launch_installer(_installer_path: &Path) -> Result<()> {
    anyhow::bail!("self-update installer execution is only supported on Windows")
}

fn resolve_latest_release(repo: &str, timeout_ms: i32) -> Result<GitHubRelease> {
    let url = format!("https://github.com/{repo}/releases/latest");
    let response = http_get(&url, timeout_ms)?;
    let tag_name = latest_tag_from_url(&response.final_url).with_context(|| {
        format!(
            "GitHub latest release redirect did not point at a tag: {}",
            response.final_url
        )
    })?;

    Ok(GitHubRelease {
        tag_name,
        html_url: response.final_url,
    })
}

pub fn github_release_asset_url(repo: &str, tag: &str, asset_name: &str) -> String {
    format!("https://github.com/{repo}/releases/download/{tag}/{asset_name}")
}

fn download_asset(repo: &str, tag: &str, asset: &GitHubAsset) -> Result<PathBuf> {
    let dir = std::env::temp_dir()
        .join("niubash-self-update")
        .join(tag.trim_start_matches('v'));
    std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    let path = dir.join(safe_asset_name(&asset.name));

    // Direct fetch from the canonical GitHub URL. The §14.8 mirror prefix
    // rewrite channel retired with the download retraction (2026-10-04:
    // mirrors are git-insteadOf only); self-update goes direct.
    let bytes = http_get_bytes(&asset.browser_download_url).with_context(|| {
        format!(
            "download {}/{} from {} ({})",
            repo,
            asset.name,
            tag.trim_start_matches('v'),
            asset.browser_download_url,
        )
    })?;
    std::fs::write(&path, bytes)
        .with_context(|| format!("write downloaded installer {}", path.display()))?;
    Ok(path)
}

/// Download the first installer asset that fetches, then prove it is the
/// published artifact before it may run (niubash#311). The installer keeps
/// the existing stable-name-first, versioned-fallback contract; integrity is
/// mandatory and FAIL-CLOSED: the `.sha256` sidecar published beside the
/// same asset must download and match, otherwise the update aborts — a
/// missing digest is an abort, never a skip, and a mismatched digest never
/// reaches `launch_installer`.
fn download_verified_installer(repo: &str, tag: &str, assets: &[GitHubAsset]) -> Result<PathBuf> {
    let mut download_errors = Vec::new();
    for asset in assets {
        let installer_path = match download_asset(repo, tag, asset) {
            Ok(path) => path,
            Err(err) => {
                let chain: Vec<String> = err.chain().map(|e| e.to_string()).collect();
                let detail = if chain.len() > 1 {
                    chain.join(": ")
                } else {
                    chain.first().cloned().unwrap_or_default()
                };
                download_errors.push(format!("{}: {detail}", asset.name));
                continue;
            }
        };

        // The installer landed, so integrity is now required: verify against
        // the digest published beside THIS asset's name — never another
        // asset's digest (stable and versioned assets are uploaded in the
        // same release, but only the paired sidecar proves these bytes).
        let digest_asset = digest_asset_for(asset);
        let digest_path = download_asset(repo, tag, &digest_asset).with_context(|| {
            format!(
                "SHA-256 digest asset '{}' could not be downloaded; refusing to run an \
                 unverifiable installer (fail-closed, niubash#311). Download the \
                 installer manually from https://github.com/{repo}/releases/tag/{tag} \
                 and check it against the release's SHA256SUMS before installing",
                digest_asset.name
            )
        })?;
        let expected = parse_sha256_digest(
            &std::fs::read_to_string(&digest_path)
                .with_context(|| format!("read digest {}", digest_path.display()))?,
        )
        .with_context(|| format!("digest asset {} is malformed", digest_asset.name))?;
        verify_installer_digest(&installer_path, &expected)?;
        println!("SHA-256 verified: {expected}");
        return Ok(installer_path);
    }

    anyhow::bail!(
        "failed to download installer for {tag}; tried {}",
        download_errors.join("; ")
    )
}

/// The digest sidecar always travels under the SAME name and URL as its
/// installer asset, plus a `.sha256` suffix (`releases/latest/download/
/// niubash-win-<arch>-setup.exe.sha256` for the stable alias).
fn digest_asset_for(installer: &GitHubAsset) -> GitHubAsset {
    GitHubAsset {
        name: format!("{}.sha256", installer.name),
        browser_download_url: format!("{}.sha256", installer.browser_download_url),
    }
}

fn verify_installer_digest(path: &Path, expected_hex: &str) -> Result<()> {
    let actual = sha256_hex_file(path)?;
    if !digests_match(&actual, expected_hex) {
        anyhow::bail!(
            "SHA-256 mismatch for {}: expected {expected_hex}, got {actual}. The \
             downloaded installer is not the published artifact and will NOT be run \
             (niubash#311); re-download from the GitHub release page",
            path.display()
        );
    }
    Ok(())
}

fn sha256_hex_file(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    Ok(hex_lower(&Sha256::digest(&bytes)))
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Equality that walks every byte pair, so comparison time does not leak how
/// much of the digest matched.
fn digests_match(actual: &str, expected: &str) -> bool {
    let actual = actual.as_bytes();
    let expected = expected.as_bytes();
    if actual.len() != expected.len() {
        return false;
    }
    let mut diff = 0_u8;
    for (a, e) in actual.iter().zip(expected.iter()) {
        diff |= a ^ e;
    }
    diff == 0
}

/// Pull a 64-digit SHA-256 hex digest out of a `.sha256` sidecar. Accepts
/// every shape the release pipeline and common tools emit: bare hex, the
/// coreutils `"<hex>  <file>"` / `"<hex> *<file>"` forms, and PowerShell's
/// `Get-FileHash` `"SHA256 (<file>) = <HEX>"` (any case, CRLF or LF).
fn parse_sha256_digest(raw: &str) -> Result<String> {
    let normalized = raw.replace(['*', '(', ')', ',', '='], " ");
    for token in normalized.split_whitespace() {
        if token.len() == 64 && token.chars().all(|ch| ch.is_ascii_hexdigit()) {
            return Ok(token.to_ascii_lowercase());
        }
    }
    anyhow::bail!("no 64-hex-digit SHA-256 digest found")
}

struct HttpResponse {
    body: Vec<u8>,
    final_url: String,
}

fn http_get_bytes(url: &str) -> Result<Vec<u8>> {
    Ok(http_get(url, HTTP_TIMEOUT_MS)?.body)
}

#[cfg(windows)]
fn http_get(url: &str, timeout_ms: i32) -> Result<HttpResponse> {
    let parsed = ParsedUrl::parse(url)?;
    let user_agent = wide_null(USER_AGENT);
    let host = wide_null(&parsed.host);
    let path = wide_null(&parsed.path);
    let get = wide_null("GET");

    let session = WinHttpHandle::new(
        unsafe {
            WinHttpOpen(
                user_agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                ptr::null(),
                ptr::null(),
                0,
            )
        },
        "WinHttpOpen",
    )?;

    if unsafe {
        WinHttpSetTimeouts(
            session.raw(),
            timeout_ms,
            timeout_ms,
            timeout_ms,
            timeout_ms,
        )
    } == 0
    {
        return Err(winhttp_error("WinHttpSetTimeouts"));
    }

    let connect = WinHttpHandle::new(
        unsafe { WinHttpConnect(session.raw(), host.as_ptr(), parsed.port, 0) },
        "WinHttpConnect",
    )?;

    let flags = if parsed.secure {
        WINHTTP_FLAG_SECURE
    } else {
        0
    };
    let request = WinHttpHandle::new(
        unsafe {
            WinHttpOpenRequest(
                connect.raw(),
                get.as_ptr(),
                path.as_ptr(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                flags,
            )
        },
        "WinHttpOpenRequest",
    )?;

    let redirect_policy = WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS;
    if unsafe {
        WinHttpSetOption(
            request.raw(),
            WINHTTP_OPTION_REDIRECT_POLICY,
            &redirect_policy as *const u32 as *const c_void,
            size_of::<u32>() as u32,
        )
    } == 0
    {
        return Err(winhttp_error("WinHttpSetOption redirect policy"));
    }

    let headers = wide_null(&request_headers());
    if unsafe {
        WinHttpAddRequestHeaders(
            request.raw(),
            headers.as_ptr(),
            (headers.len() - 1) as u32,
            WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
        )
    } == 0
    {
        return Err(winhttp_error("WinHttpAddRequestHeaders"));
    }

    if unsafe { WinHttpSendRequest(request.raw(), ptr::null(), 0, ptr::null(), 0, 0, 0) } == 0 {
        return Err(winhttp_error("WinHttpSendRequest"));
    }

    if unsafe { WinHttpReceiveResponse(request.raw(), ptr::null_mut()) } == 0 {
        return Err(winhttp_error("WinHttpReceiveResponse"));
    }

    let status = query_status_code(request.raw())?;
    if !(200..300).contains(&status) {
        let detail = read_response_body(request.raw())
            .map(|body| response_error_detail(&body))
            .unwrap_or_default();
        if detail.is_empty() {
            anyhow::bail!("HTTP status {status} for {url}");
        }
        anyhow::bail!("HTTP status {status} for {url}: {detail}");
    }

    let final_url = query_final_url(request.raw()).unwrap_or_else(|_| url.to_string());
    let body = read_response_body(request.raw())?;
    Ok(HttpResponse { body, final_url })
}

#[cfg(not(windows))]
fn http_get(_url: &str, _timeout_ms: i32) -> Result<HttpResponse> {
    anyhow::bail!("self-update downloads require Windows WinHTTP")
}

#[cfg(windows)]
fn query_status_code(request: *mut c_void) -> Result<u32> {
    let mut status = 0_u32;
    let mut status_size = size_of::<u32>() as u32;
    let mut index = 0_u32;
    if unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            ptr::null(),
            &mut status as *mut u32 as *mut c_void,
            &mut status_size,
            &mut index,
        )
    } == 0
    {
        return Err(winhttp_error("WinHttpQueryHeaders status"));
    }
    Ok(status)
}

#[cfg(windows)]
fn read_response_body(request: *mut c_void) -> Result<Vec<u8>> {
    let mut data = Vec::new();

    loop {
        let mut available = 0_u32;
        if unsafe { WinHttpQueryDataAvailable(request, &mut available) } == 0 {
            return Err(winhttp_error("WinHttpQueryDataAvailable"));
        }
        if available == 0 {
            break;
        }

        let old_len = data.len();
        data.resize(old_len + available as usize, 0);

        let mut consumed = 0_u32;
        while consumed < available {
            let mut read = 0_u32;
            if unsafe {
                WinHttpReadData(
                    request,
                    data[old_len + consumed as usize..].as_mut_ptr() as *mut c_void,
                    available - consumed,
                    &mut read,
                )
            } == 0
            {
                return Err(winhttp_error("WinHttpReadData"));
            }
            if read == 0 {
                break;
            }
            consumed += read;
        }

        data.truncate(old_len + consumed as usize);
        if consumed == 0 {
            break;
        }
    }

    Ok(data)
}

#[cfg(windows)]
fn query_final_url(request: *mut c_void) -> Result<String> {
    let mut size = 0_u32;
    if unsafe { WinHttpQueryOption(request, WINHTTP_OPTION_URL, ptr::null_mut(), &mut size) } != 0 {
        return Ok(String::new());
    }
    let error = unsafe { GetLastError() };
    if error != ERROR_INSUFFICIENT_BUFFER || size == 0 {
        return Err(winhttp_error("WinHttpQueryOption URL"));
    }

    let mut buffer = vec![0_u16; (size as usize + 1) / 2];
    if unsafe {
        WinHttpQueryOption(
            request,
            WINHTTP_OPTION_URL,
            buffer.as_mut_ptr() as *mut c_void,
            &mut size,
        )
    } == 0
    {
        return Err(winhttp_error("WinHttpQueryOption URL"));
    }

    let len = (size as usize) / 2;
    buffer.truncate(len);
    while buffer.last() == Some(&0) {
        buffer.pop();
    }
    Ok(String::from_utf16_lossy(&buffer))
}

#[cfg(windows)]
#[derive(Debug)]
struct ParsedUrl {
    secure: bool,
    host: String,
    port: u16,
    path: String,
}

#[cfg(windows)]
impl ParsedUrl {
    fn parse(url: &str) -> Result<Self> {
        let (secure, rest) = if let Some(rest) = url.strip_prefix("https://") {
            (true, rest)
        } else if let Some(rest) = url.strip_prefix("http://") {
            (false, rest)
        } else {
            anyhow::bail!("unsupported URL scheme in {url}");
        };

        let split_at = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = &rest[..split_at];
        let path_tail = &rest[split_at..];
        let path_tail = path_tail
            .split_once('#')
            .map(|(path, _fragment)| path)
            .unwrap_or(path_tail);
        if authority.is_empty() || authority.contains('@') {
            anyhow::bail!("unsupported URL authority in {url}");
        }

        let (host, port) = split_host_port(authority, secure)?;
        let path = if path_tail.is_empty() {
            "/".to_string()
        } else if path_tail.starts_with('/') {
            path_tail.to_string()
        } else {
            format!("/{path_tail}")
        };

        Ok(Self {
            secure,
            host,
            port,
            path,
        })
    }
}

#[cfg(windows)]
fn split_host_port(authority: &str, secure: bool) -> Result<(String, u16)> {
    let default_port = if secure { 443 } else { 80 };

    if authority.starts_with('[') {
        let Some(end) = authority.find(']') else {
            anyhow::bail!("invalid IPv6 URL host");
        };
        let host = authority[..=end].to_string();
        let rest = &authority[end + 1..];
        let port = if let Some(raw) = rest.strip_prefix(':') {
            parse_port(raw)?
        } else if rest.is_empty() {
            default_port
        } else {
            anyhow::bail!("invalid URL authority");
        };
        return Ok((host, port));
    }

    if let Some((host, raw_port)) = authority.rsplit_once(':') {
        if raw_port.is_empty() || !raw_port.chars().all(|ch| ch.is_ascii_digit()) {
            anyhow::bail!("invalid URL port '{raw_port}'");
        }
        if host.is_empty() {
            anyhow::bail!("invalid URL host");
        }
        return Ok((host.to_string(), parse_port(raw_port)?));
    }

    Ok((authority.to_string(), default_port))
}

#[cfg(windows)]
fn parse_port(raw: &str) -> Result<u16> {
    raw.parse::<u16>()
        .with_context(|| format!("invalid URL port '{raw}'"))
}

#[cfg(windows)]
fn wide_null(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn request_headers() -> String {
    request_headers_for_token(github_token().as_deref())
}

#[cfg(windows)]
fn request_headers_for_token(token: Option<&str>) -> String {
    let mut headers = format!(
        "User-Agent: {USER_AGENT}\r\nAccept: application/octet-stream, text/html;q=0.9, */*;q=0.8\r\n"
    );
    if let Some(token) = token.and_then(clean_header_value) {
        headers.push_str("Authorization: Bearer ");
        headers.push_str(token);
        headers.push_str("\r\n");
    }
    headers
}

fn latest_tag_from_url(url: &str) -> Option<String> {
    let without_fragment = url.split('#').next().unwrap_or(url);
    let without_query = without_fragment
        .split('?')
        .next()
        .unwrap_or(without_fragment);
    let marker = "/releases/tag/";
    let tag = without_query.split(marker).nth(1)?;
    let tag = tag.split('/').next().unwrap_or(tag);
    if parse_version_tag(tag).is_some() {
        Some(tag.to_string())
    } else {
        None
    }
}

fn installer_assets(repo: &str, tag: &str, arch: &str) -> Vec<GitHubAsset> {
    let stable_name = format!("niubash-win-{arch}-setup.exe");
    vec![
        GitHubAsset {
            name: stable_name.clone(),
            browser_download_url: format!(
                "https://github.com/{repo}/releases/latest/download/{stable_name}"
            ),
        },
        versioned_installer_asset(repo, tag, arch),
    ]
}

fn versioned_installer_asset(repo: &str, tag: &str, arch: &str) -> GitHubAsset {
    let version = tag.trim_start_matches('v');
    let name = format!("niubash-v{version}-win-{arch}-setup.exe");
    GitHubAsset {
        name: name.clone(),
        browser_download_url: github_release_asset_url(repo, tag, &name),
    }
}

fn update_check_disabled() -> bool {
    env_flag_is_disabled("NIU_UPDATE_CHECK")
        || env_flag_is_enabled("NIU_NO_UPDATE_CHECK")
        || std::env::var_os("CI").is_some()
}

fn env_flag_is_disabled(name: &str) -> bool {
    std::env::var(name)
        .ok()
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "no" | "off"
            )
        })
        .unwrap_or(false)
}

fn env_flag_is_enabled(name: &str) -> bool {
    std::env::var(name)
        .ok()
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

fn update_check_due() -> bool {
    let Ok(metadata) = std::fs::metadata(update_check_stamp_path()) else {
        return true;
    };
    let Ok(modified) = metadata.modified() else {
        return true;
    };
    modified
        .elapsed()
        .map(|elapsed| elapsed >= UPDATE_CHECK_INTERVAL)
        .unwrap_or(true)
}

fn write_update_check_stamp() -> Result<()> {
    let path = update_check_stamp_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    std::fs::write(&path, format!("{now}\n")).with_context(|| format!("write {}", path.display()))
}

fn update_state_dir() -> PathBuf {
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local_app_data).join("Niubash");
    }
    std::env::temp_dir().join("niubash")
}

fn update_check_stamp_path() -> PathBuf {
    update_state_dir().join("update-check.stamp")
}

#[cfg(windows)]
fn github_token() -> Option<String> {
    ["GH_TOKEN", "GITHUB_TOKEN"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| clean_header_value(value).is_some())
}

#[cfg(windows)]
fn clean_header_value(value: &str) -> Option<&str> {
    let value = value.trim();
    if value.is_empty() || value.contains(['\r', '\n']) {
        None
    } else {
        Some(value)
    }
}

#[cfg(windows)]
fn response_error_detail(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(3)
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(300)
        .collect()
}

#[cfg(windows)]
fn winhttp_error(action: &str) -> anyhow::Error {
    let code = unsafe { GetLastError() };
    let message = format_winhttp_message(code);
    anyhow::anyhow!("{action} failed with Windows error {code}: {message}")
}

#[cfg(windows)]
fn format_winhttp_message(code: u32) -> String {
    match code {
        12002 => "the request has timed out".to_string(),
        12005 => "the request was invalid".to_string(),
        12007 => "the server name could not be resolved (DNS/proxy failure)".to_string(),
        12017 => "the request was canceled".to_string(),
        12029 => "the connection to the server failed".to_string(),
        12030 => "the connection was prematurely closed".to_string(),
        12031 => "the connection was reset".to_string(),
        12044 => "client certificate is required (proxy or server)".to_string(),
        12157 => "the secure channel transaction failed (TLS/proxy MITM)".to_string(),
        // ERROR_WINHTTP_SECURE_FAILURE: the observed offline/inspection case
        // (wt82-L01 V5) — the old message table left the reason empty.
        12175 => "the secure connection failed (TLS/certificate error — check your \
                  proxy, antivirus HTTPS scanning, or offline network)"
            .to_string(),
        12169 => "the server certificate is invalid (proxy MITM or cert error)".to_string(),
        12172 => "the server certificate was revoked".to_string(),
        12038 => "the URL scheme is not supported".to_string(),
        12019 => "the handle is not in the correct state".to_string(),
        87 => "the parameter is incorrect".to_string(),
        _ => String::new(),
    }
}

#[cfg(windows)]
struct WinHttpHandle(*mut c_void);

#[cfg(windows)]
impl WinHttpHandle {
    fn new(raw: *mut c_void, action: &str) -> Result<Self> {
        if raw.is_null() {
            Err(winhttp_error(action))
        } else {
            Ok(Self(raw))
        }
    }

    fn raw(&self) -> *mut c_void {
        self.0
    }
}

#[cfg(windows)]
impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}

fn safe_asset_name(name: &str) -> String {
    name.chars()
        .map(|ch| match ch {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '.' | '-' | '_' => ch,
            _ => '_',
        })
        .collect()
}

fn release_arch() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "arm64",
        _ => "x64",
    }
}

fn release_is_newer(release_tag: &str, current_tag: &str) -> bool {
    let Some(release) = parse_version_tag(release_tag) else {
        return release_tag != current_tag;
    };
    let Some(current) = parse_version_tag(current_tag) else {
        return true;
    };
    release > current
}

fn parse_version_tag(tag: &str) -> Option<(u64, u64, u64)> {
    let tag = tag.strip_prefix('v').unwrap_or(tag);
    let mut parts = tag.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// niubash#495: a Store-managed install must no-op before any release
    /// resolution, download, or option parsing — every flag form included,
    /// even an unknown one.
    #[test]
    fn store_managed_install_noops_before_any_network() {
        for manager in [
            ExternalManager::Store,
            ExternalManager::Scoop { global: false },
            ExternalManager::Scoop { global: true },
        ] {
            for args in [
                vec![],
                vec!["--check".to_string()],
                vec!["--dry-run".to_string()],
                vec!["--force".to_string()],
                vec!["--bogus-option".to_string()],
            ] {
                run_with_manager(&args, Some(manager)).unwrap();
            }
        }
    }

    /// The no-op message is the contract users see: it names the manager's
    /// update channel and the self-update verb that does not apply.
    #[test]
    fn store_managed_notice_points_at_the_store() {
        let notice = managed_notice(ExternalManager::Store);
        assert!(notice.contains("Store"), "{notice}");
        assert!(notice.contains("self-update"), "{notice}");
    }

    #[test]
    fn scoop_managed_notice_points_at_scoop_update() {
        let notice = managed_notice(ExternalManager::Scoop { global: false });
        assert!(notice.contains("scoop update niubash`"), "{notice}");
        assert!(!notice.contains("--global"), "{notice}");
        assert!(notice.contains("self-update"), "{notice}");
    }

    /// niubash#1144: a `scoop install --global` app updates only through
    /// `--global` from an elevated shell, so its notice names exactly that.
    #[test]
    fn global_scoop_notice_points_at_the_elevated_global_update() {
        let notice = managed_notice(ExternalManager::Scoop { global: true });
        assert!(notice.contains("scoop update niubash --global"), "{notice}");
        assert!(notice.contains("elevated shell"), "{notice}");
        assert!(notice.contains("self-update"), "{notice}");
    }

    /// A Scoop app under one of Scoop's machine-wide roots is global; a
    /// per-user Scoop root, or a sibling directory sharing the prefix, is not.
    #[test]
    fn scoop_global_roots_are_recognized_by_location() {
        let globals = vec![
            PathBuf::from(r"C:\ProgramData\scoop"),
            PathBuf::from(r"D:\scoop-global"),
        ];
        assert!(is_scoop_global_root(
            Path::new(r"C:\ProgramData\scoop\apps\niubash\current"),
            &globals
        ));
        assert!(is_scoop_global_root(
            Path::new(r"d:\SCOOP-GLOBAL\apps\niubash\1.5.3"),
            &globals
        ));
        assert!(!is_scoop_global_root(
            Path::new(r"C:\Users\me\scoop\apps\niubash\current"),
            &globals
        ));
        assert!(!is_scoop_global_root(
            Path::new(r"C:\ProgramData\scoop-old\apps\niubash\current"),
            &globals
        ));
        assert!(!is_scoop_global_root(
            Path::new(r"C:\ProgramData\scoop\apps\niubash\current"),
            &[]
        ));
    }

    /// niubash#1144: every installer run names its install mode explicitly
    /// (the scope that owns the tree), on top of the silent forced-close
    /// contract, and stays on the launching tree through `/DIR`.
    #[test]
    fn installer_parameters_pin_the_scope_and_the_tree() {
        let machine = installer_parameters(
            Some(Path::new(r"C:\Program Files\Niubash")),
            InstallScope::AllUsers,
        );
        assert!(machine.contains(" /ALLUSERS "), "{machine}");
        assert!(!machine.contains("/CURRENTUSER"), "{machine}");
        assert!(
            machine.ends_with(r#"/DIR="C:\Program Files\Niubash""#),
            "{machine}"
        );

        let user = installer_parameters(
            Some(Path::new(r"C:\Users\me\AppData\Local\Programs\Niubash")),
            InstallScope::CurrentUser,
        );
        assert!(user.contains(" /CURRENTUSER "), "{user}");
        assert!(!user.contains("/ALLUSERS"), "{user}");

        // An unregistered tree keeps the per-user mode it always got, and a
        // run with no detectable tree carries no /DIR at all.
        let portable = installer_parameters(None, InstallScope::Unregistered);
        assert!(portable.ends_with(" /CURRENTUSER"), "{portable}");
        assert!(!portable.contains("/DIR="), "{portable}");

        for parameters in [&machine, &user, &portable] {
            for arg in INSTALLER_ARGS {
                assert!(parameters.contains(arg), "{arg} missing: {parameters}");
            }
        }
    }

    /// §9.1 matrix: each non-interactive condition blocks a
    /// non-elevated all-users update; an interactive desktop session,
    /// an already-elevated shell, and non-machine scopes never block.
    #[test]
    fn elevation_blocked_matches_the_no_prompt_matrix() {
        let machine = InstallScope::AllUsers;
        // Interactive desktop baseline: UAC path stays available.
        assert!(!elevation_blocked(machine, false, false, None, false, true));
        // Each condition alone blocks (acceptance A3's four rows).
        assert!(elevation_blocked(machine, false, true, None, false, true));
        assert!(elevation_blocked(
            machine,
            false,
            false,
            Some("true"),
            false,
            true
        ));
        assert!(elevation_blocked(
            machine,
            false,
            false,
            Some("YES"),
            false,
            true
        ));
        assert!(elevation_blocked(machine, false, false, None, true, true));
        assert!(elevation_blocked(machine, false, false, None, false, false));
        // CI=0 / false is not truthy.
        assert!(!elevation_blocked(
            machine,
            false,
            false,
            Some("0"),
            false,
            true
        ));
        assert!(!elevation_blocked(
            machine,
            false,
            false,
            Some("false"),
            false,
            true
        ));
        // Elevated shells and other scopes are never blocked.
        assert!(!elevation_blocked(
            machine,
            true,
            true,
            Some("1"),
            true,
            false
        ));
        assert!(!elevation_blocked(
            InstallScope::CurrentUser,
            false,
            true,
            Some("1"),
            true,
            false
        ));
    }

    /// Only an all-users tree asks for administrator rights, and never from
    /// a shell that already holds them.
    #[test]
    fn launch_elevation_requests_administrator_only_for_all_users_trees() {
        assert_eq!(
            launch_elevation(InstallScope::AllUsers, false),
            LaunchElevation::RequestAdministrator
        );
        assert_eq!(
            launch_elevation(InstallScope::AllUsers, true),
            LaunchElevation::Inherit
        );
        for scope in [InstallScope::CurrentUser, InstallScope::Unregistered] {
            for elevated in [false, true] {
                assert_eq!(
                    launch_elevation(scope, elevated),
                    LaunchElevation::Inherit,
                    "{scope:?} elevated={elevated}"
                );
            }
        }
    }

    /// A declined elevation prompt is a clean, explained failure: it names
    /// the untouched tree and both ways forward; any other launch failure
    /// keeps the installer path and the OS error.
    #[test]
    fn declined_elevation_reports_the_untouched_tree_and_the_way_forward() {
        let installer = Path::new(r"C:\Temp\niubash-win-x64-setup.exe");
        let tree = Path::new(r"C:\Program Files\Niubash");
        let cancelled =
            std::io::Error::from_raw_os_error(niubash_runtime::install_scope::ERROR_CANCELLED);

        let declined =
            launch_error(installer, Some(tree), InstallScope::AllUsers, &cancelled).to_string();
        assert!(
            declined.contains("administrator approval was not granted"),
            "{declined}"
        );
        assert!(declined.contains(r"C:\Program Files\Niubash"), "{declined}");
        assert!(declined.contains("was not updated"), "{declined}");
        assert!(declined.contains("niu --self-update"), "{declined}");
        assert!(declined.contains("elevated shell"), "{declined}");

        let cancelled_user =
            launch_error(installer, None, InstallScope::CurrentUser, &cancelled).to_string();
        assert!(
            cancelled_user.contains("this installation was not updated"),
            "{cancelled_user}"
        );
        assert!(
            !cancelled_user.contains("administrator"),
            "{cancelled_user}"
        );

        let other = std::io::Error::from_raw_os_error(2);
        let failed =
            launch_error(installer, Some(tree), InstallScope::AllUsers, &other).to_string();
        assert!(failed.starts_with("start installer"), "{failed}");
        assert!(failed.contains("niubash-win-x64-setup.exe"), "{failed}");
    }

    #[test]
    fn update_target_line_names_the_registered_scope() {
        let tree = Path::new(r"C:\Program Files\Niubash");
        assert_eq!(
            update_target_line(tree, InstallScope::AllUsers),
            r"Update target: C:\Program Files\Niubash (installed for all users)"
        );
        assert_eq!(
            update_target_line(tree, InstallScope::CurrentUser),
            r"Update target: C:\Program Files\Niubash (installed for current user)"
        );
        assert_eq!(
            update_target_line(tree, InstallScope::Unregistered),
            r"Update target: C:\Program Files\Niubash"
        );
    }

    /// The daily reminder warns an all-users install that the update asks
    /// for administrator approval; every other scope reads as before.
    #[test]
    fn update_hint_flags_the_all_users_approval() {
        let shared = update_hint("v9.9.9", InstallScope::AllUsers);
        assert!(shared.contains("update available: v9.9.9"), "{shared}");
        assert!(shared.contains("administrator approval"), "{shared}");
        for scope in [InstallScope::CurrentUser, InstallScope::Unregistered] {
            let hint = update_hint("v9.9.9", scope);
            assert_eq!(
                hint,
                "niubash: update available: v9.9.9 (run 'self-update' in the REPL, or \
                 'niu --self-update' outside it)"
            );
        }
    }

    /// niubash#997: Scoop's install receipt (either spelling) next to
    /// `niu.exe` marks the install as Scoop-owned; the shipped zip layout
    /// alone (niu.exe + winuxcmd/) does not.
    #[test]
    fn scoop_receipt_marks_the_install_root() {
        let root = std::env::temp_dir().join(format!(
            "niubash-self-update-scoop-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("winuxcmd")).unwrap();
        std::fs::write(root.join("niu.exe"), b"MZ").unwrap();
        assert!(!is_scoop_install_root(&root));
        for receipt in ["scoop-install.json", "install.json"] {
            std::fs::write(root.join(receipt), b"{\"architecture\": \"64bit\"}").unwrap();
            assert!(is_scoop_install_root(&root), "{receipt}");
            std::fs::remove_file(root.join(receipt)).unwrap();
        }
        assert!(!is_scoop_install_root(&root));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn builds_versioned_installer_asset() {
        let asset = versioned_installer_asset("unixwin/niubash", "v0.8.2", "x64");

        assert_eq!(asset.name, "niubash-v0.8.2-win-x64-setup.exe");
        assert_eq!(
            asset.browser_download_url,
            "https://github.com/unixwin/niubash/releases/download/v0.8.2/niubash-v0.8.2-win-x64-setup.exe"
        );
    }

    #[test]
    fn builds_stable_installer_asset_before_versioned_fallback() {
        let assets = installer_assets("unixwin/niubash", "v0.8.2", "x64");

        assert_eq!(assets[0].name, "niubash-win-x64-setup.exe");
        assert_eq!(
            assets[0].browser_download_url,
            "https://github.com/unixwin/niubash/releases/latest/download/niubash-win-x64-setup.exe"
        );
        assert_eq!(assets[1].name, "niubash-v0.8.2-win-x64-setup.exe");
    }

    #[test]
    fn builds_generic_github_release_asset_url() {
        assert_eq!(
            github_release_asset_url("unixwin/oh-my-niu", "v1.0.0", "oh-my-niu-1.0.0.zip"),
            "https://github.com/unixwin/oh-my-niu/releases/download/v1.0.0/oh-my-niu-1.0.0.zip"
        );
    }

    #[test]
    fn sanitizes_download_file_names() {
        assert_eq!(safe_asset_name("../bad setup.exe"), ".._bad_setup.exe");
    }

    #[test]
    fn digest_sidecar_shares_the_installer_asset_name_and_url() {
        let stable = installer_assets("unixwin/niubash", "v0.8.2", "x64");
        let stable_digest = digest_asset_for(&stable[0]);
        assert_eq!(stable_digest.name, "niubash-win-x64-setup.exe.sha256");
        assert_eq!(
            stable_digest.browser_download_url,
            "https://github.com/unixwin/niubash/releases/latest/download/niubash-win-x64-setup.exe.sha256"
        );

        let versioned_digest = digest_asset_for(&stable[1]);
        assert_eq!(
            versioned_digest.name,
            "niubash-v0.8.2-win-x64-setup.exe.sha256"
        );
        assert_eq!(
            versioned_digest.browser_download_url,
            "https://github.com/unixwin/niubash/releases/download/v0.8.2/niubash-v0.8.2-win-x64-setup.exe.sha256"
        );
    }

    #[test]
    fn parses_bare_hex_digest_sidecar() {
        let hex = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(parse_sha256_digest(hex).unwrap(), hex);
        assert_eq!(parse_sha256_digest(&format!("{hex}\n")).unwrap(), hex);
    }

    #[test]
    fn parses_coreutils_and_get_file_hash_sidecar_shapes() {
        let hex = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        // coreutils sha256sum text mode
        assert_eq!(
            parse_sha256_digest(&format!("{hex}  niubash-win-x64-setup.exe")).unwrap(),
            hex
        );
        // coreutils binary mode marker
        assert_eq!(
            parse_sha256_digest(&format!("{hex}*niubash-win-x64-setup.exe")).unwrap(),
            hex
        );
        // PowerShell Get-FileHash, uppercase with CRLF
        assert_eq!(
            parse_sha256_digest(&format!(
                "SHA256 (niubash-win-x64-setup.exe) = {} \r\n",
                hex.to_ascii_uppercase()
            ))
            .unwrap(),
            hex
        );
    }

    #[test]
    fn rejects_digest_sidecar_without_hex() {
        assert!(parse_sha256_digest("404: Not Found").is_err());
        assert!(parse_sha256_digest("").is_err());
        // Not-a-digest length or non-hex content must not parse.
        assert!(parse_sha256_digest("deadbeef").is_err());
    }

    #[test]
    fn digest_comparison_is_exact_and_length_safe() {
        let hex = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(digests_match(hex, hex));
        // Case folding happens in parse_sha256_digest, not in the comparison:
        // the compare is raw byte equality.
        assert!(!digests_match(hex, &hex.to_ascii_uppercase()));
        let mut tampered = hex.to_string();
        tampered.replace_range(0..1, "0");
        assert!(!digests_match(hex, &tampered));
        assert!(!digests_match(hex, "shorter"));
    }

    #[test]
    fn hashes_known_sha256_vector() {
        let path = temp_installer_path("sha-vector");
        std::fs::write(&path, b"abc").unwrap();

        let hex = sha256_hex_file(&path).unwrap();

        assert_eq!(
            hex,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn accepts_installer_matching_published_digest() {
        let path = temp_installer_path("digest-ok");
        std::fs::write(&path, b"MZinstaller-payload").unwrap();
        let expected = sha256_hex_file(&path).unwrap();

        verify_installer_digest(&path, &expected).unwrap();

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn aborts_installer_on_digest_mismatch() {
        let path = temp_installer_path("digest-bad");
        std::fs::write(&path, b"MZtampered-payload").unwrap();
        let expected = "0000000000000000000000000000000000000000000000000000000000000000";

        let err = verify_installer_digest(&path, expected)
            .unwrap_err()
            .to_string();

        assert!(err.contains("SHA-256 mismatch"), "{err}");
        assert!(err.contains("will NOT be run"), "{err}");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn aborts_installer_on_unreadable_digest_file() {
        let path = temp_installer_path("digest-missing-input");
        std::fs::write(&path, b"MZinstaller-payload").unwrap();
        let expected = sha256_hex_file(&path).unwrap();
        let missing = temp_installer_path("digest-missing-sidecar");

        let err = verify_installer_digest(&missing, &expected)
            .unwrap_err()
            .to_string();

        assert!(err.contains("read"), "{err}");
        let _ = std::fs::remove_file(path);
    }

    #[cfg(windows)]
    #[test]
    fn installer_args_keep_silent_forced_close_contract() {
        assert!(INSTALLER_ARGS.contains(&"/VERYSILENT"));
        assert!(INSTALLER_ARGS.contains(&"/CLOSEAPPLICATIONS"));
        assert!(INSTALLER_ARGS.contains(&"/FORCECLOSEAPPLICATIONS"));
    }

    #[test]
    fn accepts_windows_executable_installer_payload() {
        let path = temp_installer_path("valid");
        std::fs::write(&path, b"MZfake").unwrap();

        validate_installer_payload(&path).unwrap();

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn rejects_non_executable_installer_payload() {
        let path = temp_installer_path("invalid");
        std::fs::write(&path, b"<!doctype html>").unwrap();

        let err = validate_installer_payload(&path).unwrap_err().to_string();

        assert!(err.contains("not a Windows executable"), "{err}");
        let _ = std::fs::remove_file(path);
    }

    #[cfg(windows)]
    #[test]
    fn request_headers_include_generic_download_defaults() {
        let headers = request_headers_for_token(None);

        assert!(headers.contains("User-Agent: niubash/"));
        assert!(headers.contains("Accept: application/octet-stream"));
        assert!(!headers.contains("Authorization:"));
    }

    #[cfg(windows)]
    #[test]
    fn request_headers_can_include_clean_github_token() {
        let headers = request_headers_for_token(Some("  ghp_test  "));

        assert!(headers.contains("Authorization: Bearer ghp_test\r\n"));
    }

    #[cfg(windows)]
    #[test]
    fn request_headers_skip_header_injection_tokens() {
        let headers = request_headers_for_token(Some("good\r\nX-Bad: yes"));

        assert!(!headers.contains("Authorization:"));
    }

    #[cfg(windows)]
    #[test]
    fn response_error_detail_trims_and_limits_output() {
        let detail = response_error_detail(b"\n first line \nsecond line\nthird line\nfourth line");

        assert_eq!(detail, "first line second line third line");
    }

    #[test]
    fn extracts_latest_release_tag_from_redirect_url() {
        assert_eq!(
            latest_tag_from_url("https://github.com/unixwin/niubash/releases/tag/v0.8.2"),
            Some("v0.8.2".to_string())
        );
        assert_eq!(
            latest_tag_from_url(
                "https://github.com/unixwin/niubash/releases/tag/v0.8.2?expanded=true"
            ),
            Some("v0.8.2".to_string())
        );
        assert_eq!(
            latest_tag_from_url("https://github.com/unixwin/niubash/releases/latest"),
            None
        );
    }

    #[cfg(windows)]
    #[test]
    fn finds_install_root_from_winuxcmd_shim_path() {
        let root = std::env::temp_dir().join(format!(
            "niubash-self-update-root-test-{}",
            std::process::id()
        ));
        let shim = root.join("winuxcmd").join("bin").join("sh.exe");
        std::fs::create_dir_all(shim.parent().unwrap()).unwrap();
        std::fs::create_dir_all(root.join("winuxcmd")).unwrap();
        std::fs::write(root.join("niu.exe"), b"MZ").unwrap();
        std::fs::write(&shim, b"MZ").unwrap();

        assert_eq!(install_root_for_executable(&shim), Some(root.clone()));
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(windows)]
    #[test]
    fn parses_https_url_for_winhttp() {
        let parsed =
            ParsedUrl::parse("https://api.github.com/repos/unixwin/niubash/releases/latest?x=1")
                .unwrap();

        assert!(parsed.secure);
        assert_eq!(parsed.host, "api.github.com");
        assert_eq!(parsed.port, 443);
        assert_eq!(parsed.path, "/repos/unixwin/niubash/releases/latest?x=1");
    }

    #[cfg(windows)]
    #[test]
    fn strips_url_fragment_before_winhttp_request() {
        let parsed = ParsedUrl::parse("https://example.com/downloads/app.exe?x=1#asset").unwrap();

        assert_eq!(parsed.host, "example.com");
        assert_eq!(parsed.path, "/downloads/app.exe?x=1");
    }

    #[cfg(windows)]
    #[test]
    fn rejects_invalid_url_port() {
        assert!(ParsedUrl::parse("https://example.com:not-a-port/file").is_err());
    }

    #[test]
    fn compares_release_tags_without_downgrading() {
        assert!(release_is_newer("v0.8.2", "v0.8.1"));
        assert!(!release_is_newer("v0.8.1", "v0.8.1"));
        assert!(!release_is_newer("v0.8.0", "v0.8.1"));
    }

    #[test]
    fn handoff_exit_status_only_signals_when_installer_launched_under_handoff() {
        assert_eq!(
            handoff_exit_status(SelfUpdateOutcome::InstallerLaunched, true),
            Some(niubash_runtime::repl::SELF_UPDATE_HANDOFF_EXIT_CODE)
        );
        assert_eq!(
            handoff_exit_status(SelfUpdateOutcome::InstallerLaunched, false),
            None
        );
        assert_eq!(
            handoff_exit_status(SelfUpdateOutcome::NoInstall, true),
            None
        );
        assert_eq!(
            handoff_exit_status(SelfUpdateOutcome::NoInstall, false),
            None
        );
    }

    #[test]
    fn help_and_managed_installs_return_no_install() {
        assert_eq!(
            run_with_manager(&["--help".to_string()], None).unwrap(),
            SelfUpdateOutcome::NoInstall
        );
        assert_eq!(
            run_with_manager(&[], Some(ExternalManager::Scoop { global: false })).unwrap(),
            SelfUpdateOutcome::NoInstall
        );
        assert_eq!(
            run_with_manager(&[], Some(ExternalManager::Scoop { global: true })).unwrap(),
            SelfUpdateOutcome::NoInstall
        );
        assert_eq!(
            run_with_manager(&[], Some(ExternalManager::Store)).unwrap(),
            SelfUpdateOutcome::NoInstall
        );
    }

    #[test]
    fn already_current_newer_local_and_check_return_no_install() {
        let base_options = SelfUpdateOptions {
            repo: DEFAULT_REPO.to_string(),
            check: false,
            dry_run: false,
            force: false,
            no_elevate: false,
        };
        let current = GitHubRelease {
            tag_name: format!("v{}", env!("CARGO_PKG_VERSION")),
            html_url: "https://example.com/current".to_string(),
        };
        assert_eq!(
            run_resolved_update(&base_options, current).unwrap(),
            SelfUpdateOutcome::NoInstall
        );

        let older = GitHubRelease {
            tag_name: "v0.0.1".to_string(),
            html_url: "https://example.com/older".to_string(),
        };
        assert_eq!(
            run_resolved_update(&base_options, older).unwrap(),
            SelfUpdateOutcome::NoInstall
        );

        let check_options = SelfUpdateOptions {
            check: true,
            ..base_options
        };
        let newer = GitHubRelease {
            tag_name: "v999.0.0".to_string(),
            html_url: "https://example.com/newer".to_string(),
        };
        assert_eq!(
            run_resolved_update(&check_options, newer).unwrap(),
            SelfUpdateOutcome::NoInstall
        );
    }

    #[test]
    fn star_line_skips_fresh_install_and_fires_once_ever_on_upgrade() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "niubash-star-line-test-{}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);

        // Fresh install: no prior stamp -> silent, but records current version.
        assert_eq!(evaluate_post_update_star_line(&dir, "1.5.3"), None);
        assert_eq!(
            std::fs::read_to_string(dir.join("last-run-version.stamp"))
                .unwrap()
                .trim(),
            "1.5.3"
        );
        assert!(!dir.join("star-shown.stamp").exists());

        // Same version -> silent.
        assert_eq!(evaluate_post_update_star_line(&dir, "1.5.3"), None);

        // Downgrade -> silent, updates last-run stamp.
        assert_eq!(evaluate_post_update_star_line(&dir, "1.5.2"), None);

        // Upgrade -> prints the exact star line once and writes the permanent marker.
        let shown = evaluate_post_update_star_line(&dir, "1.5.4")
            .expect("upgrade from prior stamp should emit star line");
        assert_eq!(
            shown,
            "  ★ Thanks for updating to niu v1.5.4!\n    If niu makes your terminal a happier place, a star would mean a lot:\n    https://github.com/unixwin/niubash"
        );
        assert!(dir.join("star-shown.stamp").exists());

        // Subsequent launch on same version and any later upgrade -> never shown again.
        assert_eq!(evaluate_post_update_star_line(&dir, "1.5.4"), None);
        assert_eq!(evaluate_post_update_star_line(&dir, "1.6.0"), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn temp_installer_path(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "niubash-{name}-installer-{}-{nanos}.exe",
            std::process::id()
        ))
    }
}
