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

/// Exit status of a `--self-update` run whose installer failed: the
/// installer was started but came back with a non-zero exit code (a
/// rolled-back install, most often niu.exe held open by a running
/// session), or the run refused to start it for exactly that reason.
/// Distinct from the generic `1` so scripts and the REPL's `$?` can tell
/// "nothing was updated, your session is safe" apart from every other
/// failure mode.
pub const INSTALLER_FAILED_EXIT_CODE: i32 = 7;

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
    /// The installer failed (a non-zero exit the run waited for) or was
    /// refused before launch (a busy install). Nothing was replaced; the
    /// run reports the honest failure and exits
    /// [`INSTALLER_FAILED_EXIT_CODE`].
    InstallerFailed,
}

pub fn run(args: &[String]) -> Result<()> {
    let outcome = run_with_manager(args, external_manager())?;
    if let Some(code) = handoff_exit_status(
        outcome,
        std::env::var_os(niubash_runtime::repl::SELF_UPDATE_HANDOFF_ENV).is_some(),
    ) {
        crate::piped_stdout::finish_and_exit(code);
    }
    if outcome == SelfUpdateOutcome::InstallerFailed {
        crate::piped_stdout::finish_and_exit(INSTALLER_FAILED_EXIT_CODE);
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
    match launch_installer(&installer_path)? {
        InstallerRun::Waited(0) => {
            println!("{}", update_finished_message(&release.tag_name));
            Ok(SelfUpdateOutcome::InstallerLaunched)
        }
        InstallerRun::Waited(code) => {
            println!("{}", installer_failed_message(code));
            Ok(SelfUpdateOutcome::InstallerFailed)
        }
        InstallerRun::BusyRefused => Ok(SelfUpdateOutcome::InstallerFailed),
        InstallerRun::Detached => {
            println!(
                "Installer started. Niubash will finish updating after open Niubash sessions close."
            );
            Ok(SelfUpdateOutcome::InstallerLaunched)
        }
    }
}

/// What running the installer produced. The waited verdicts replace the old
/// fire-and-forget shape, where a rolled-back install (niu.exe locked by a
/// running session: Inno's DeleteFile exits 5, /SUPPRESSMSGBOXES defaults
/// the retry prompt to Abort) was invisible to the user behind the
/// "will finish updating after open Niubash sessions close" promise.
/// Off Windows the launch stub bails before any verdict exists, so no
/// variant is ever constructed there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
enum InstallerRun {
    /// This process spawned the installer and waited for it; the payload
    /// is the installer's exit code (0 = the install landed).
    Waited(i32),
    /// The installer was handed to Windows through an elevation prompt
    /// (unelevated all-users tree) and cannot be waited on safely: this
    /// process cannot park its own image inside the administrator-owned
    /// tree, so waiting would itself hold niu.exe locked. The launch is
    /// the historical fire-and-forget.
    Detached,
    /// The launch was refused before the installer ran: another session
    /// holds the installation's executables, so the run would have rolled
    /// back. The refusal message names the sessions and the way forward.
    BusyRefused,
}

/// The success line after a waited installer exit of 0. The install has
/// already landed at this point — the old "will finish updating after
/// open Niubash sessions close" promise would be false — so the line says
/// what actually happened to the version and the open sessions.
fn update_finished_message(tag: &str) -> String {
    format!(
        "Update finished: Niubash {tag} is installed. Open Niubash sessions keep the previous \
         version until they are restarted."
    )
}

/// The failure line after a waited installer exit that was not 0. Inno
/// Setup has rolled its install back at this point, so the installation is
/// byte-for-byte what it was, and the leading cause is a niu.exe image
/// (the shell or a bash/sh face hardlink) still mapped by a running
/// session — the advice names that.
fn installer_failed_message(code: i32) -> String {
    format!(
        "Update failed: the Niubash installer exited with code {code}. Your installation is \
         unchanged. Close other Niubash sessions and run `niu --self-update` again."
    )
}

/// The refusal line when the launch is skipped because other sessions hold
/// the installation's executables. Starting the installer anyway would roll
/// back with exit code 5 (DeleteFile against a mapped image), silently in
/// the old fire-and-forget shape — the refusal spends one line instead.
/// Only the Windows launch path (which can be refused) reaches this.
#[cfg_attr(not(windows), allow(dead_code))]
fn busy_sessions_message(holders: usize, install_dir: &Path) -> String {
    format!(
        "Update failed: {holders} other Niubash session(s) are running from {}. Your installation \
         is unchanged. Close them and run `niu --self-update` again.",
        install_dir.display()
    )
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
/// scope that owns it (niubash#1144), and report what it actually did.
///
/// When this process can (an already-elevated or per-user tree), the
/// installer runs as a real child: this process first parks the
/// installation's executable images (its own niu.exe image included) out of
/// the names the installer must replace, so waiting does not itself lock
/// the install, then blocks on the installer and surfaces its exit code —
/// a rolled-back install now reports as [`InstallerRun::Waited`] with the
/// installer's code instead of printing the old success promise and
/// exiting 0 while the installer silently aborted.
///
/// An unelevated all-users tree is administrator-owned, so its installer
/// must run elevated and this process can neither park its image inside
/// the tree nor wait without holding niu.exe locked. It asks for the
/// elevation itself (`runas`) instead of leaving it to the installer: the
/// launch call returns only once the prompt was answered, so a declined
/// prompt surfaces here — while the REPL session that handed off is still
/// alive — as a plain error, and nothing was started, changed, or closed.
/// Before prompting, the run refuses honestly when other sessions hold
/// the installation's executables, because the elevated installer would
/// roll back against their image locks and the fire-and-forget launch
/// could never see it. An already-elevated shell takes the waited path.
#[cfg(windows)]
fn launch_installer(installer_path: &Path) -> Result<InstallerRun> {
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
        if let Some(install_dir) = &install_dir {
            let excluded = handoff_excluded_pids();
            match sessions_holding_install_images(install_dir, &excluded) {
                Some(0) => {}
                Some(holders) => {
                    println!("{}", busy_sessions_message(holders, install_dir));
                    return Ok(InstallerRun::BusyRefused);
                }
                // An unreadable process table must not turn a launchable
                // update into a refusal: proceed as before and let the
                // installer behave exactly as it did historically.
                None => {}
            }
        }
        println!(
            "This installation is shared by all users: approve the Windows administrator \
             prompt to update it."
        );
        let parameters = installer_parameters(install_dir.as_deref(), scope);
        niubash_runtime::install_scope::launch_detached(installer_path, &parameters, elevation)
            .map_err(|error| launch_error(installer_path, install_dir.as_deref(), scope, &error))?;
        return Ok(InstallerRun::Detached);
    }

    if let Some(install_dir) = &install_dir {
        let running_exe = std::env::current_exe()
            .with_context(|| "determine the running executable for the update")?;
        park_install_executables(install_dir, &running_exe)?;
    }
    let parameters = installer_parameters(install_dir.as_deref(), scope);
    println!("Waiting for the Niubash installer to finish...");
    let code = run_installer_and_wait(installer_path, &parameters)?;
    Ok(InstallerRun::Waited(code))
}

/// Spawn `program` with `parameters` through CreateProcessW, block until it
/// exits, and return its exit code. The installer is a short-lived silent
/// Inno Setup run, so a plain blocking wait needs no message pump; the
/// caller has already parked its own image, so the wait cannot deadlock the
/// install it is waiting on.
#[cfg(windows)]
fn run_installer_and_wait(program: &Path, parameters: &str) -> Result<i32> {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_FAILED, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        CreateProcessW, GetExitCodeProcess, WaitForSingleObject, CREATE_NO_WINDOW, INFINITE,
        PROCESS_INFORMATION, STARTUPINFOW,
    };

    let application = wide_null(&program.to_string_lossy());
    let mut command_line = wide_null(&format!("\"{}\" {parameters}", program.display()));
    // SAFETY: STARTUPINFOW is a plain C struct for which all-zero is the
    // documented "unused" state of every optional field.
    let mut startup: STARTUPINFOW = unsafe { std::mem::zeroed() };
    startup.cb = size_of::<STARTUPINFOW>() as u32;
    let mut process: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: both string buffers are NUL-terminated and outlive the call;
    // `command_line` is a writable buffer as CreateProcessW requires; the
    // two out-structs are live and correctly sized.
    let created = unsafe {
        CreateProcessW(
            application.as_ptr(),
            command_line.as_mut_ptr(),
            ptr::null(),
            ptr::null(),
            0,
            CREATE_NO_WINDOW,
            ptr::null(),
            ptr::null(),
            &mut startup,
            &mut process,
        )
    };
    if created == 0 {
        return Err(anyhow::anyhow!(
            "start installer {} failed: {}",
            program.display(),
            std::io::Error::last_os_error()
        ));
    }

    // SAFETY: `process.hProcess` is a live handle from CreateProcessW above.
    let wait = unsafe { WaitForSingleObject(process.hProcess, INFINITE) };
    let mut exit_code = 0_u32;
    // SAFETY: `process.hProcess` is a live handle and the out-parameter is a
    // live u32.
    let queried = wait == WAIT_OBJECT_0
        && unsafe { GetExitCodeProcess(process.hProcess, &mut exit_code) } != 0;
    let wait_error = std::io::Error::last_os_error();
    // SAFETY: both handles come from the successful CreateProcessW above and
    // are closed exactly once.
    unsafe {
        CloseHandle(process.hThread);
        CloseHandle(process.hProcess);
    }
    if queried {
        Ok(exit_code as i32)
    } else {
        let action = if wait == WAIT_FAILED {
            "waiting for the installer"
        } else {
            "reading the installer exit code"
        };
        Err(anyhow::anyhow!(
            "{action} {} failed: {wait_error}",
            program.display()
        ))
    }
}

/// The forwarding shim faces inside `install_dir` that the installer payload
/// replaces (`winuxcmd\bin` and `winuxcmd\usr\bin`, `bash.exe` and `sh.exe`).
#[cfg_attr(not(windows), allow(dead_code))]
fn forwarding_shim_paths(install_dir: &Path) -> Vec<PathBuf> {
    let mut names = Vec::with_capacity(4);
    for segments in [&["winuxcmd", "bin"][..], &["winuxcmd", "usr", "bin"][..]] {
        let mut dir = install_dir.to_path_buf();
        for seg in segments {
            dir.push(seg);
        }
        for face in ["bash.exe", "sh.exe"] {
            names.push(dir.join(face));
        }
    }
    names
}

/// The executable names inside `install_dir` that the installer payload
/// replaces and a running session can hold mapped: the shell itself
/// (`niu.exe`) and the bash/sh faces the relinker hardlinks onto it, in the
/// two directories the payload stages them in.
#[cfg_attr(not(windows), allow(dead_code))]
fn install_executable_paths(install_dir: &Path) -> Vec<PathBuf> {
    let mut names = vec![install_dir.join("niu.exe")];
    names.extend(forwarding_shim_paths(install_dir));
    names
}

/// The names [`park_install_executables`] must clear for `running_exe`'s
/// installation: every payload-replaced executable name, plus the name this
/// process actually runs under when it is not already covered (a face at a
/// path the payload does not stage).
#[cfg(windows)]
fn park_targets(install_dir: &Path, running_exe: &Path) -> Vec<PathBuf> {
    let mut names = install_executable_paths(install_dir);
    names.push(running_exe.to_path_buf());
    let mut unique: Vec<PathBuf> = Vec::new();
    for name in names {
        if !unique
            .iter()
            .any(|kept| niubash_runtime::install_scope::same_install_dir(kept, &name))
        {
            unique.push(name);
        }
    }
    unique
}

/// Park this process's own image and the shell faces it hardlinks before
/// the installer replaces the tree, and put the names back as plain copies.
///
/// A process's mapped image blocks DeleteFile on the underlying file object
/// whatever name it is reached through, so a waiting `niu --self-update`
/// would make its own installer roll back (Inno logs `DeleteFile failed
/// with code 5` and, under `/SUPPRESSMSGBOXES`, aborts). Renaming works
/// where deleting does not — NTFS allows a rename of a running executable —
/// so parking the names frees the installer's way: the object stays alive
/// under `<name>.old-<pid>` (a shape the installer's `[InstallDelete]` and
/// `[UninstallDelete]` sweeps already clean), every original name returns
/// as an unmapped copy the payload can replace freely, and sessions keep
/// running the previous version until they exit. On any failure the parked
/// names are renamed back — nothing has been launched yet, so the tree is
/// restored exactly.
#[cfg(windows)]
fn park_install_executables(install_dir: &Path, running_exe: &Path) -> Result<()> {
    let parked_suffix = format!(".old-{}", std::process::id());
    let mut parked = Vec::new();
    for name in park_targets(install_dir, running_exe) {
        let parked_path = name.with_file_name(format!(
            "{}{parked_suffix}",
            name.file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default()
        ));
        match rename_allowing_mapped(&name, &parked_path) {
            Ok(true) => parked.push((name, parked_path)),
            Ok(false) => {}
            Err(error) => {
                restore_parked(&parked, false);
                return Err(anyhow::Error::new(error)
                    .context(format!("park {} for the update", name.display())));
            }
        }
    }
    for (original, parked_path) in &parked {
        if let Err(error) = copy_file(parked_path, original) {
            // The copies so far are byte-identical to what they replaced, so
            // renaming every parked name back over them restores the tree.
            restore_parked(&parked, true);
            return Err(anyhow::Error::new(error).context(format!(
                "restore {} after parking it for the update",
                original.display()
            )));
        }
    }
    Ok(())
}

/// Rename every parked name back onto its original. When `over_copies` is
/// set, a copy already occupies the original name and the rename must
/// replace it — the copy is byte-identical, so either way the tree ends as
/// it started.
#[cfg(windows)]
fn restore_parked(parked: &[(PathBuf, PathBuf)], over_copies: bool) {
    for (original, parked_path) in parked {
        let _ = if over_copies {
            rename_replacing(original, parked_path).map(|_| ())
        } else {
            rename_allowing_mapped(parked_path, original).map(|_| ())
        };
    }
}

/// MoveFileExW from `from` to `to`. A mapped (running) image renames fine;
/// a stale parked twin from a crashed prior run is replaced. The boolean
/// says whether a rename happened, and a missing source is reported as
/// `Ok(false)`.
#[cfg(windows)]
fn rename_allowing_mapped(from: &Path, to: &Path) -> std::io::Result<bool> {
    use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING};

    let from_wide = wide_null(&from.to_string_lossy());
    let to_wide = wide_null(&to.to_string_lossy());
    // SAFETY: both buffers are NUL-terminated and outlive the call.
    let moved = unsafe {
        MoveFileExW(
            from_wide.as_ptr(),
            to_wide.as_ptr(),
            MOVEFILE_REPLACE_EXISTING,
        )
    };
    if moved != 0 {
        Ok(true)
    } else if from.is_file() {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(false)
    }
}

/// MoveFileExW that may replace an existing target (a restore over a
/// byte-identical copy).
#[cfg(windows)]
fn rename_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING};

    let from_wide = wide_null(&from.to_string_lossy());
    let to_wide = wide_null(&to.to_string_lossy());
    // SAFETY: both buffers are NUL-terminated and outlive the call.
    let moved = unsafe {
        MoveFileExW(
            from_wide.as_ptr(),
            to_wide.as_ptr(),
            MOVEFILE_REPLACE_EXISTING,
        )
    };
    if moved != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// CopyFileW `from` onto `to`, replacing whatever is there.
#[cfg(windows)]
fn copy_file(from: &Path, to: &Path) -> std::io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::CopyFileW;

    let from_wide = wide_null(&from.to_string_lossy());
    let to_wide = wide_null(&to.to_string_lossy());
    // SAFETY: both buffers are NUL-terminated and outlive the call.
    let copied = unsafe { CopyFileW(from_wide.as_ptr(), to_wide.as_ptr(), 0) };
    if copied != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// One live process observed during the busy-install pre-flight scan.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone)]
struct ProcessImageEntry {
    pid: u32,
    parent_pid: u32,
    created_at: Option<u64>,
    image: Option<PathBuf>,
}

/// A bash/sh face can also be a hardlink or a byte copy of the shell.
/// Only a match to the distinct staged forwarder justifies an exemption.
#[cfg_attr(not(windows), allow(dead_code))]
fn is_forwarding_shim(install_dir: &Path, image: &Path) -> bool {
    fn regular_len(path: &Path) -> Option<u64> {
        let meta = std::fs::symlink_metadata(path).ok()?;
        (meta.is_file() && meta.len() > 0).then_some(meta.len())
    }

    let payload = niubash_runtime::shell_links::shim_payload_path(install_dir);
    let shell = install_dir.join("niu.exe");
    let (Some(len), Some(shell_len)) = (regular_len(&payload), regular_len(&shell)) else {
        return false;
    };
    if regular_len(image) != Some(len) {
        return false;
    }
    let (Ok(face), Ok(shim)) = (std::fs::read(image), std::fs::read(payload)) else {
        return false;
    };
    face.len() as u64 == len
        && face == shim
        && (shell_len != len || std::fs::read(shell).is_ok_and(|bytes| bytes != face))
}

/// Count processes in `entries` running one of `install_dir`'s payload-replaced
/// executables outside `exclude`, also exempting any waiting forwarding shim
/// (`winuxcmd\{bin,usr\bin}\{bash,sh}.exe`) that is the direct parent of an
/// excluded process in this hand-off chain (niubash#1354).
///
/// The forwarding shim blocks on `Command::status()` and exits the moment its
/// child `niu.exe` exits, so it releases its mapped image alongside the
/// hand-off session. Unrelated shims (other tabs) and outer `niu.exe` parents
/// (nested shells) are not exempted and still count as busy holders.
#[cfg_attr(not(windows), allow(dead_code))]
fn count_holding_install_images(
    install_dir: &Path,
    entries: &[ProcessImageEntry],
    exclude: &[u32],
) -> usize {
    let targets = install_executable_paths(install_dir);
    let shims = forwarding_shim_paths(install_dir);

    let mut effective_exclude = exclude.to_vec();
    for &excluded_pid in exclude {
        if let Some(child) = entries.iter().find(|entry| entry.pid == excluded_pid) {
            let ppid = child.parent_pid;
            if ppid != 0 && !effective_exclude.contains(&ppid) {
                let parent_is_shim = entries
                    .iter()
                    .find(|entry| entry.pid == ppid)
                    // A snapshot can contain an unrelated process that
                    // reused the original parent's PID. Require a known
                    // start time no later than the child's.
                    .filter(|parent| {
                        matches!((parent.created_at, child.created_at),
                                 (Some(p), Some(c)) if p <= c)
                    })
                    .and_then(|entry| entry.image.as_deref())
                    .is_some_and(|image| {
                        shims.iter().any(|shim| {
                            niubash_runtime::install_scope::same_install_dir(shim, image)
                        }) && is_forwarding_shim(install_dir, image)
                    });
                if parent_is_shim {
                    effective_exclude.push(ppid);
                }
            }
        }
    }

    entries
        .iter()
        .filter(|entry| !effective_exclude.contains(&entry.pid))
        .filter(|entry| {
            entry.image.as_deref().is_some_and(|image| {
                targets
                    .iter()
                    .any(|target| niubash_runtime::install_scope::same_install_dir(target, image))
            })
        })
        .count()
}

/// How many processes outside `exclude` run one of `install_dir`'s
/// payload-replaced executables (`None` when the process table cannot be
/// read). A holder keeps its image's file object mapped, which blocks the
/// installer's DeleteFile of that name and rolls the update back.
#[cfg(windows)]
fn sessions_holding_install_images(install_dir: &Path, exclude: &[u32]) -> Option<usize> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };

    // SAFETY: PROCESSENTRY32W is a plain C struct whose `dwSize` field is
    // the only one the first call reads.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    // SAFETY: the snapshot handle is a live out-parameter of the call.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return None;
    }
    // SAFETY: `entry` is initialized with its `dwSize` and the snapshot
    // handle is live.
    if unsafe { Process32FirstW(snapshot, &mut entry) } == 0 {
        // SAFETY: `snapshot` was created above and is closed exactly once.
        unsafe { CloseHandle(snapshot) };
        return None;
    }

    let mut entries = Vec::new();
    loop {
        let pid = entry.th32ProcessID;
        let (image, created_at) = process_image_and_start(pid, !exclude.contains(&pid));
        entries.push(ProcessImageEntry {
            pid,
            parent_pid: entry.th32ParentProcessID,
            created_at,
            image,
        });
        // SAFETY: `entry` stays initialized and the snapshot handle is live.
        if unsafe { Process32NextW(snapshot, &mut entry) } == 0 {
            break;
        }
    }
    // SAFETY: `snapshot` was created above and is closed exactly once.
    unsafe { CloseHandle(snapshot) };
    Some(count_holding_install_images(install_dir, &entries, exclude))
}

/// Read the image and creation time from the same handle. Excluded
/// hand-off processes need only a creation time. A failed time query
/// must not discard an otherwise known holder's image.
#[cfg(windows)]
fn process_image_and_start(pid: u32, read_image: bool) -> (Option<PathBuf>, Option<u64>) {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    // SAFETY: the process handle is owned until CloseHandle below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return (None, None);
    }
    let image = if read_image {
        let mut buffer = [0_u16; 1024];
        let mut size = buffer.len() as u32;
        // SAFETY: buffer holds size writable UTF-16 units.
        let queried = unsafe {
            QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buffer.as_mut_ptr(), &mut size)
        };
        (queried != 0).then(|| PathBuf::from(String::from_utf16_lossy(&buffer[..size as usize])))
    } else {
        None
    };
    let [mut start, mut exit, mut kernel, mut user] = [FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    }; 4];
    // SAFETY: the handle is open and all four FILETIME outputs are distinct.
    let timed = unsafe { GetProcessTimes(process, &mut start, &mut exit, &mut kernel, &mut user) };
    // SAFETY: this function owns the handle and closes it once.
    unsafe { CloseHandle(process) };
    let created_at = (timed != 0)
        .then(|| (u64::from(start.dwHighDateTime) << 32) | u64::from(start.dwLowDateTime));
    (image, created_at)
}

/// PIDs the busy-install pre-flight must not count: this process itself,
/// and — under the REPL hand-off — the parent session that exits the
/// moment the hand-off exit code lands, before the installer touches any
/// file.
#[cfg(windows)]
fn handoff_excluded_pids() -> Vec<u32> {
    let mut pids = vec![std::process::id()];
    if let Some(parent) = handoff_parent_pid() {
        pids.push(parent);
    }
    pids
}

#[cfg(windows)]
fn handoff_parent_pid() -> Option<u32> {
    parse_pid(
        std::env::var(niubash_runtime::repl::SELF_UPDATE_PARENT_PID_ENV)
            .ok()
            .as_deref(),
    )
}

/// A decimal process id out of an environment variable's spelling; other
/// shapes (empty, whitespace-only, non-numeric) are absent. Only the
/// Windows pre-flight (whose exemption list holds the hand-off parent)
/// consumes it in production.
#[cfg_attr(not(windows), allow(dead_code))]
fn parse_pid(raw: Option<&str>) -> Option<u32> {
    raw.map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| value.parse().ok())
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
fn launch_installer(_installer_path: &Path) -> Result<InstallerRun> {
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
#[path = "self_update_tests.rs"]
mod tests;
