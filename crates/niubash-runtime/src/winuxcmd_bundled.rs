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
#[cfg(windows)]
fn refresh_packaged_engine(source: &Path, target: &Path) -> Result<()> {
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
        if let Err(error) = refresh_packaged_engine(exe, &engine_link) {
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
