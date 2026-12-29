//! Bundled shim reconciliation, `env` face healing, and shape diagnostics
//! extracted from `winuxcmd.rs` (niubash#894).

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};

use super::{materialize_link, ShimImages};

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
/// failure restore the old file only if its name is still free. Otherwise
/// leave the original in the backup and report both paths.
fn replace_with_link_keeping_backup(image: &Path, target: &Path) -> Result<Option<PathBuf>> {
    replace_keeping_backup(target, |path| {
        std::fs::hard_link(image, path)
            .or_else(|err| {
                if err.kind() == std::io::ErrorKind::AlreadyExists {
                    return Err(err);
                }
                copy_new_shim(image, path)
            })
            .map_err(|err| {
                anyhow::Error::new(err).context(format!(
                    "could not create '{}' from '{}'",
                    path.display(),
                    image.display()
                ))
            })
    })
}

// Another writer can claim the name after the move or a failed hard link.
// Only create a new destination. The separate package refresh path may
// intentionally replace its old image and still uses materialize_link.
fn copy_new_shim(image: &Path, target: &Path) -> std::io::Result<()> {
    stage_new_shim(target, |staged| std::fs::copy(image, staged).map(|_| ()))
}

// A failed copy must leave the target free for no-overwrite rollback.
// Keep partial bytes in a private directory on the same filesystem.
fn stage_new_shim(
    target: &Path,
    copy: impl FnOnce(&Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let dir = builder.prefix(".niu-").tempdir_in(parent)?;
    let staged = dir.path().join("shim");
    copy(&staged)?;
    match rename_without_overwrite(&staged, target) {
        // Only the private staging file is cleaned up after publication.
        Err(err) if err.kind() == std::io::ErrorKind::Unsupported => {
            std::fs::hard_link(&staged, target)
        }
        result => result,
    }
}

fn replace_keeping_backup(
    target: &Path,
    materialize: impl FnOnce(&Path) -> Result<()>,
) -> Result<Option<PathBuf>> {
    match target.symlink_metadata() {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            materialize(target)?;
            return Ok(None);
        }
        Err(err) => {
            return Err(anyhow::Error::new(err).context(format!(
                "could not inspect '{}' for backup",
                target.display()
            )));
        }
    }
    let backup = move_aside_for_backup(target).map_err(|err| {
        if err.kind() == std::io::ErrorKind::Unsupported {
            return anyhow::Error::new(err);
        }
        anyhow::Error::new(err).context(format!(
            "could not move '{}' aside for backup; close programs running from it and retry",
            target.display()
        ))
    })?;
    match materialize(target) {
        Ok(()) => Ok(Some(backup)),
        Err(error) => match rename_without_overwrite(&backup, target) {
            // Put the original back rather than leaving the name missing.
            Ok(()) => Err(error),
            Err(restore_err) => Err(anyhow!(
                "{error:#}; additionally failed to restore '{}' from backup '{}': {restore_err}",
                target.display(),
                backup.display()
            )),
        },
    }
}

include!("winuxcmd_shims_backup.rs");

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

#[cfg(test)]
#[path = "winuxcmd_shims_tests.rs"]
mod tests;
