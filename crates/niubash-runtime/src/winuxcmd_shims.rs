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

/// Claim a non-existent `<name>.bak-<yyyymmdd>[-N]` sibling atomically and
/// move `target` onto it without ever overwriting an existing backup
/// (niubash#1394).
fn move_aside_for_backup(target: &Path) -> std::io::Result<PathBuf> {
    const MAX_ATTEMPTS: u32 = 10_000;
    for _ in 0..MAX_ATTEMPTS {
        let candidate = next_backup_path(target);
        match rename_without_overwrite(target, &candidate) {
            Ok(()) => return Ok(candidate),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        format!(
            "exhausted {MAX_ATTEMPTS} backup names for '{}'",
            target.display()
        ),
    ))
}

/// Move `src` to `dst` without overwriting an existing `dst`.
///
/// `std::fs::rename` overwrites an existing destination on both Unix
/// (`rename(2)`) and Windows (`MoveFileExW` with `MOVEFILE_REPLACE_EXISTING`).
/// Using `MoveFileExW(..., 0)` on Windows atomically rejects an existing
/// destination while still moving running `.exe` files aside and working on
/// volumes without hard links (FAT32/exFAT).
#[cfg(windows)]
fn to_windows_verbatim_wide(path: &Path) -> std::io::Result<Vec<u16>> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStrExt;

    let abs = std::path::absolute(path)?;
    let units: Vec<u16> = abs.as_os_str().encode_wide().collect();
    // Already extended-length (`\\?\`) or device (`\\.\`) prefixed.
    let has_prefix = units.len() >= 4
        && units[0] == b'\\' as u16
        && units[1] == b'\\' as u16
        && (units[2] == b'?' as u16 || units[2] == b'.' as u16)
        && units[3] == b'\\' as u16;
    if has_prefix {
        let mut out = units;
        out.push(0);
        return Ok(out);
    }
    let is_unc = units.len() >= 2 && units[0] == b'\\' as u16 && units[1] == b'\\' as u16;
    let mut prefixed = OsString::new();
    if is_unc {
        prefixed.push(r"\\?\UNC\");
        let mut out: Vec<u16> = prefixed.encode_wide().collect();
        out.extend_from_slice(&units[2..]);
        out.push(0);
        Ok(out)
    } else {
        prefixed.push(r"\\?\");
        let mut out: Vec<u16> = prefixed.encode_wide().collect();
        out.extend_from_slice(&units);
        out.push(0);
        Ok(out)
    }
}

#[cfg(windows)]
fn rename_without_overwrite(src: &Path, dst: &Path) -> std::io::Result<()> {
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS};
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

    let src_wide = to_windows_verbatim_wide(src)?;
    let dst_wide = to_windows_verbatim_wide(dst)?;
    let ok = unsafe { MoveFileExW(src_wide.as_ptr(), dst_wide.as_ptr(), 0) };
    if ok != 0 {
        return Ok(());
    }
    let err = std::io::Error::last_os_error();
    if matches!(
        err.raw_os_error().map(|code| code as u32),
        Some(ERROR_ALREADY_EXISTS | ERROR_FILE_EXISTS)
    ) {
        return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, err));
    }
    Err(err)
}

/// Attempt a kernel-atomic no-overwrite rename (`renameat2(RENAME_NOREPLACE)`
/// on Linux/Android, `renamex_np(RENAME_EXCL)` on macOS). Returns `Ok(true)`
/// if renamed, `Ok(false)` if the kernel/filesystem does not support atomic
/// no-overwrite rename and the caller must leave both paths alone, or `Err` on an
/// error (including `AlreadyExists`).
#[cfg(any(target_os = "linux", target_os = "android"))]
fn try_atomic_rename_noreplace(src: &Path, dst: &Path) -> std::io::Result<bool> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    const RENAME_NOREPLACE: libc::c_uint = 1;
    let src_c = CString::new(src.as_os_str().as_bytes())
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let dst_c = CString::new(dst.as_os_str().as_bytes())
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let rc = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            src_c.as_ptr(),
            libc::AT_FDCWD,
            dst_c.as_ptr(),
            RENAME_NOREPLACE,
        )
    };
    if rc == 0 {
        return Ok(true);
    }
    let err = std::io::Error::last_os_error();
    match err.raw_os_error() {
        Some(libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP | libc::EXDEV) => Ok(false),
        _ => Err(err),
    }
}

#[cfg(target_os = "macos")]
fn try_atomic_rename_noreplace(src: &Path, dst: &Path) -> std::io::Result<bool> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let src_c = CString::new(src.as_os_str().as_bytes())
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let dst_c = CString::new(dst.as_os_str().as_bytes())
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let rc = unsafe { libc::renamex_np(src_c.as_ptr(), dst_c.as_ptr(), libc::RENAME_EXCL) };
    if rc == 0 {
        return Ok(true);
    }
    let err = std::io::Error::last_os_error();
    match err.raw_os_error() {
        Some(libc::ENOTSUP | libc::EINVAL | libc::EXDEV) => Ok(false),
        _ => Err(err),
    }
}

#[cfg(all(
    not(windows),
    not(any(target_os = "linux", target_os = "android", target_os = "macos"))
))]
fn try_atomic_rename_noreplace(_src: &Path, _dst: &Path) -> std::io::Result<bool> {
    Ok(false)
}

/// Both backup and restore require a single no-overwrite move. A separate
/// link or copy followed by unlink cannot provide that guarantee.
#[cfg(not(windows))]
fn rename_without_overwrite(src: &Path, dst: &Path) -> std::io::Result<()> {
    require_atomic_rename(src, dst, try_atomic_rename_noreplace)
}

#[cfg(not(windows))]
fn require_atomic_rename(
    src: &Path,
    dst: &Path,
    rename: impl FnOnce(&Path, &Path) -> std::io::Result<bool>,
) -> std::io::Result<()> {
    if rename(src, dst)? {
        return Ok(());
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        format!(
            "atomic rename without overwriting is unsupported from '{}' to '{}'; source left in place",
            src.display(),
            dst.display()
        ),
    ))
}

fn backup_candidate(target: &Path, date: &str, index: u32) -> PathBuf {
    let mut name = target
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    if index <= 1 {
        name.push(format!(".bak-{date}"));
    } else {
        name.push(format!(".bak-{date}-{index}"));
    }
    target.with_file_name(name)
}

/// The durable backup sibling for `target` (`awk.exe.bak-20261101`), with a
/// numeric suffix when several swaps land on the same date.
pub(super) fn next_backup_path(target: &Path) -> PathBuf {
    let date = compact_utc_date();
    let mut n = 1u32;
    loop {
        let path = backup_candidate(target, &date, n);
        if path.symlink_metadata().is_err() {
            return path;
        }
        n = n.saturating_add(1);
        if n == u32::MAX {
            return backup_candidate(target, &date, n);
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn unique_test_dir(prefix: &str) -> PathBuf {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("{prefix}-{}-{id}", std::process::id()))
    }

    #[cfg(not(windows))]
    #[test]
    fn unsupported_atomic_rename_preserves_source_and_leaves_destination_absent() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("awk.exe");
        let dst = next_backup_path(&src);
        std::fs::write(&src, b"standalone").unwrap();

        let err = require_atomic_rename(&src, &dst, |_, _| Ok(false)).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::Unsupported);
        assert!(err.to_string().contains("atomic rename"));
        assert!(err.to_string().contains("awk.exe"));
        assert_eq!(std::fs::read(&src).unwrap(), b"standalone");
        assert_eq!(
            dst.symlink_metadata().unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
    }

    #[cfg(unix)]
    #[test]
    fn metadata_failure_must_not_start_a_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("not-a-directory");
        std::fs::write(&file, b"original").unwrap();
        let target = file.join("awk.exe");
        let err = replace_keeping_backup(&target, |_| panic!("unexpected write")).unwrap_err();
        assert_eq!(
            err.downcast_ref::<std::io::Error>().unwrap().kind(),
            std::io::ErrorKind::NotADirectory
        );
        assert_eq!(std::fs::read(file).unwrap(), b"original");
    }

    #[test]
    fn backup_copy_creates_once_and_preserves_an_occupied_name() {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("winuxcmd.exe");
        let target = dir.path().join("awk.exe");
        std::fs::write(&image, b"image").unwrap();
        copy_new_shim(&image, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"image");
        std::fs::write(&image, b"newer").unwrap();
        let err = copy_new_shim(&image, &target).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(target).unwrap(), b"image");
    }

    #[test]
    fn partial_copy_failure_leaves_room_for_rollback() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("awk.exe");
        if HAS_ATOMIC_RENAME {
            std::fs::write(&target, b"original").unwrap();
        }
        let err = replace_keeping_backup(&target, |path| {
            stage_new_shim(path, |staged| {
                std::fs::write(staged, b"partial")?;
                Err(std::io::Error::other("copy interrupted"))
            })?;
            Ok(())
        })
        .unwrap_err();
        assert_eq!(err.to_string(), "copy interrupted");
        if HAS_ATOMIC_RENAME {
            assert_eq!(std::fs::read(target).unwrap(), b"original");
        }
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            usize::from(HAS_ATOMIC_RENAME)
        );
    }

    #[test]
    fn missing_target_needs_no_backup() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("awk.exe");
        let image = dir.path().join("winuxcmd.exe");
        std::fs::write(&image, b"image").unwrap();
        assert_eq!(
            replace_with_link_keeping_backup(&image, &target).unwrap(),
            None
        );
        assert_eq!(std::fs::read(target).unwrap(), b"image");
    }

    #[test]
    fn failed_restore_keeps_the_backup_and_reports_both_paths() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("awk.exe");
        std::fs::write(&target, b"standalone").unwrap();
        let err = replace_keeping_backup(&target, |path| {
            std::fs::write(path, b"occupied")?;
            Err(anyhow!("replacement failed"))
        })
        .unwrap_err();
        if !HAS_ATOMIC_RENAME {
            assert_eq!(
                err.downcast_ref::<std::io::Error>().unwrap().kind(),
                std::io::ErrorKind::Unsupported
            );
            assert_eq!(std::fs::read(target).unwrap(), b"standalone");
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
            return;
        }
        let backup = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path != &target)
            .unwrap();
        let message = err.to_string();
        assert!(message.contains("replacement failed"), "{message}");
        assert!(message.contains("failed to restore"), "{message}");
        assert!(message.contains(&target.display().to_string()), "{message}");
        assert!(message.contains(&backup.display().to_string()), "{message}");
        assert_eq!(std::fs::read(target).unwrap(), b"occupied");
        assert_eq!(std::fs::read(backup).unwrap(), b"standalone");
    }

    const HAS_ATOMIC_RENAME: bool = cfg!(any(
        windows,
        target_os = "linux",
        target_os = "android",
        target_os = "macos"
    ));

    const OCCUPIED_DESTINATION: std::io::ErrorKind = if HAS_ATOMIC_RENAME {
        std::io::ErrorKind::AlreadyExists
    } else {
        std::io::ErrorKind::Unsupported
    };

    #[test]
    fn rename_without_overwrite_refuses_to_clobber_existing_file() {
        // niubash#1394: claiming a backup name must fail with AlreadyExists
        // rather than silently overwriting a pre-existing backup file.
        let dir = unique_test_dir("winuxcmd-rename-no-clobber");
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("awk.exe");
        let dst = dir.join("awk.exe.bak-20261101");
        std::fs::write(&src, b"displaced-bytes").unwrap();
        std::fs::write(&dst, b"precious-existing-backup").unwrap();

        let err = rename_without_overwrite(&src, &dst)
            .expect_err("must refuse to overwrite existing destination");
        assert_eq!(err.kind(), OCCUPIED_DESTINATION, "{err:?}");
        assert_eq!(std::fs::read(&dst).unwrap(), b"precious-existing-backup");
        assert_eq!(std::fs::read(&src).unwrap(), b"displaced-bytes");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn backup_skips_dangling_symlink_without_overwriting() {
        // niubash#1394: a dangling symlink occupies the slot and must not be
        // treated as free or overwritten by a backup swap.
        use std::os::unix::fs::symlink;

        let dir = unique_test_dir("winuxcmd-backup-dangling-symlink");
        std::fs::create_dir_all(&dir).unwrap();
        let image = dir.join("winuxcmd.exe");
        let target = dir.join("awk.exe");
        std::fs::write(&image, b"new-shim-image").unwrap();
        std::fs::write(&target, b"original-standalone-awk").unwrap();

        let first = next_backup_path(&target);
        symlink(dir.join("nonexistent-target"), &first).unwrap();

        // next_backup_path must skip the dangling symlink.
        let second = next_backup_path(&target);
        assert_ne!(first, second);

        // rename_without_overwrite must also refuse to overwrite the dangling symlink.
        let err = rename_without_overwrite(&target, &first)
            .expect_err("must not overwrite dangling symlink");
        assert_eq!(err.kind(), OCCUPIED_DESTINATION, "{err:?}");
        assert!(first.symlink_metadata().unwrap().file_type().is_symlink());

        if !HAS_ATOMIC_RENAME {
            assert_eq!(std::fs::read(&target).unwrap(), b"original-standalone-awk");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }

        // Full swap advances to `second` and leaves the dangling symlink intact.
        let backup = replace_with_link_keeping_backup(&image, &target)
            .unwrap()
            .expect("should produce a backup");
        assert_eq!(backup, second);
        assert_eq!(std::fs::read(&backup).unwrap(), b"original-standalone-awk");
        assert_eq!(std::fs::read(&target).unwrap(), b"new-shim-image");
        assert!(first.symlink_metadata().unwrap().file_type().is_symlink());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn replace_with_link_keeping_backup_advances_suffix_and_restores_on_failure() {
        // niubash#1394: pre-existing backups are preserved when advancing suffixes,
        // and a failed link materialization restores the original file.
        let dir = unique_test_dir("winuxcmd-backup-swap-restore");
        std::fs::create_dir_all(&dir).unwrap();
        let image = dir.join("winuxcmd.exe");
        let target = dir.join("awk.exe");
        std::fs::write(&image, b"engine-image").unwrap();
        std::fs::write(&target, b"standalone-v1").unwrap();

        let first = next_backup_path(&target);
        std::fs::write(&first, b"older-backup").unwrap();

        let result = replace_with_link_keeping_backup(&image, &target);
        if !HAS_ATOMIC_RENAME {
            let err = result.unwrap_err();
            assert_eq!(
                err.downcast_ref::<std::io::Error>().unwrap().kind(),
                std::io::ErrorKind::Unsupported
            );
            assert_eq!(std::fs::read(&first).unwrap(), b"older-backup");
            assert_eq!(std::fs::read(&target).unwrap(), b"standalone-v1");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let backup = result.unwrap().expect("should return claimed backup path");
        assert_ne!(backup, first);
        assert_eq!(std::fs::read(&first).unwrap(), b"older-backup");
        assert_eq!(std::fs::read(&backup).unwrap(), b"standalone-v1");
        assert_eq!(std::fs::read(&target).unwrap(), b"engine-image");

        // Failing materialize_link (missing image) must restore `target` cleanly.
        std::fs::write(&target, b"standalone-v2").unwrap();
        let missing_image = dir.join("does-not-exist.exe");
        let err = replace_with_link_keeping_backup(&missing_image, &target)
            .expect_err("missing image should fail");
        assert!(!err.to_string().is_empty());
        assert_eq!(std::fs::read(&target).unwrap(), b"standalone-v2");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
