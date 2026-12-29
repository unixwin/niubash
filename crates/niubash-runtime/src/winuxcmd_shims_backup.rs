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
