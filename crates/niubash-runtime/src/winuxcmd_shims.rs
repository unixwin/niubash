//! Bundled shim reconciliation, `env` face healing, and shape diagnostics
//! extracted from `winuxcmd.rs` (niubash#894).

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};

use super::ShimImages;

// Unlike the MSIX engine refresh, a shim install must never replace
// an entry that appeared after the initial check or backup.
pub(super) fn materialize_link(source: &Path, target: &Path) -> Result<()> {
    match std::fs::hard_link(source, target) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Err(e.into()),
        Err(_) => {}
    }
    copy_without_replace(source, target)
}

pub(super) fn copy_without_replace(source: &Path, target: &Path) -> Result<()> {
    let mut staged = tempfile::NamedTempFile::new_in(target.parent().unwrap_or(Path::new(".")))?
        .into_temp_path();
    std::fs::copy(source, &staged)?;
    move_without_replace(&staged, target)?;
    staged.disable_cleanup(true);
    Ok(())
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
            if crate::shell_links::same_file(&engine, &target)
                || (forwarder.is_file() && crate::shell_links::same_file(&forwarder, &target))
            {
                report.already_current.push(target);
                continue;
            }
            // A byte-identical copy is the right image in the fallback
            // shape; prefer the real hardlink where linking works so the
            // on-disk state matches `wpm install` and staleness stays
            // visible to identity checks.
            let identical = [&engine, &forwarder].into_iter().find(|image| {
                image.is_file() && crate::shell_links::same_file_bytes(image, &target)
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
        if crate::shell_links::same_file(&engine, &target) {
            report.already_current.push(target);
            continue;
        }
        if crate::shell_links::same_file_bytes(&engine, &target) {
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
/// failure restore the original unless another writer claimed the name.
/// In that case retain the backup and report its path.
pub(super) fn replace_with_link_keeping_backup(
    image: &Path,
    target: &Path,
) -> Result<Option<PathBuf>> {
    if !target.exists() {
        materialize_link(image, target)?;
        return Ok(None);
    }
    match move_to_backup(target) {
        Ok(backup) => match materialize_link(image, target) {
            Ok(()) => Ok(Some(backup)),
            Err(error) => {
                // Put the original back rather than leaving the name missing.
                if let Err(restore) = move_without_replace(&backup, target) {
                    return Err(error).context(format!(
                        "could not restore {} from {} ({restore}); original retained there",
                        target.display(),
                        backup.display()
                    ));
                }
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
pub(super) fn move_to_backup(target: &Path) -> std::io::Result<PathBuf> {
    use std::io::ErrorKind;

    let date = compact_utc_date();
    let mut base = target.file_name().unwrap_or_default().to_os_string();
    base.push(format!(".bak-{date}"));
    for n in 1..=u32::MAX {
        let mut name = base.clone();
        if n > 1 {
            name.push(format!("-{n}"));
        }
        let backup = target.with_file_name(name);
        match move_without_replace(target, &backup) {
            Ok(()) => return Ok(backup),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(ErrorKind::AlreadyExists.into())
}

// Claim and move in one operation. Closing a create_new placeholder
// before a replacing rename would let another writer swap it out.
#[cfg(windows)]
pub(super) fn move_without_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileW;

    // Canonicalize the parent only. This keeps long Windows paths usable
    // and moves a symlink itself rather than its referent.
    let wide = |path: &Path| -> std::io::Result<Vec<u16>> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let name = path.file_name().ok_or(std::io::ErrorKind::InvalidInput)?;
        Ok(parent
            .canonicalize()?
            .join(name)
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect())
    };
    let (from, to) = (wide(from)?, wide(to)?);
    // SAFETY: both NUL-terminated buffers live through the synchronous call.
    if unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
pub(super) fn move_without_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)?;
    Ok(())
}

#[cfg(not(any(
    windows,
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple"
)))]
pub(super) fn move_without_replace(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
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
pub(super) fn civil_from_days(days: i64) -> (i64, u32, u32) {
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
