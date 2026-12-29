// File identity and byte-equality comparison helpers for shell link management.
// Included from `shell_links.rs` (niubash#894 split).

/// Whether two names refer to the same file. Hardlinks share one identity per
/// volume, which is what makes "already the right link" answerable. The
/// standard library exposes that identity only behind the unstable
/// `windows_by_handle` feature, so the Windows side asks the filesystem
/// directly.
#[cfg(windows)]
pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    matches!((file_identity(a), file_identity(b)), (Some(x), Some(y)) if x == y)
}

/// A file's on-volume identity: two paths with equal identities name the
/// same file (hardlinks share one). Windows: volume serial plus file index;
/// elsewhere: device plus inode.
#[cfg(windows)]
pub(crate) type FileIdentity = (u32, u32, u32);
#[cfg(not(windows))]
pub(crate) type FileIdentity = (u64, u64);

/// The identity of the file at `path`, following links; `None` when the
/// path is missing or names a directory. One read per call, so a caller
/// comparing many names against one image (the per-start command-link gate,
/// niubash#352) reads the image's identity once instead of once per pair.
/// On Windows a directory never opens here (no `FILE_FLAG_BACKUP_SEMANTICS`),
/// which is what makes `Some` double as the `is_file` answer.
#[cfg(windows)]
pub(crate) fn file_identity(path: &Path) -> Option<FileIdentity> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_READ_ATTRIBUTES,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: `wide` is NUL-terminated and outlives the call, the handle is
    // closed on both paths, and the out-parameter points at a live local.
    unsafe {
        let handle = CreateFileW(
            wide.as_ptr(),
            FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        );
        if handle == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        let ok = GetFileInformationByHandle(handle, &mut info);
        CloseHandle(handle);
        (ok != 0).then_some((
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ))
    }
}

#[cfg(not(windows))]
pub(crate) fn file_identity(path: &Path) -> Option<FileIdentity> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(path).ok().filter(|meta| meta.is_file())?;
    Some((meta.dev(), meta.ino()))
}

#[cfg(not(windows))]
pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let (Ok(meta_a), Ok(meta_b)) = (std::fs::metadata(a), std::fs::metadata(b)) else {
        return false;
    };
    meta_a.dev() == meta_b.dev() && meta_a.ino() == meta_b.ino()
}

/// Byte-for-byte equality for the copy-fallback shape: two paths that are
/// not the same file may still carry the same image (the Inno/zip payload
/// lays every bundled name down as a copy, and the niubash#464 relink
/// fallback lays faces down as shim copies). Sizes first so the common
/// "different image" answer costs two stats instead of two full reads.
///
/// The comparison streams both files in fixed chunks and stops at the
/// first differing chunk: the activation gate runs it on every shell
/// start (an MSIX install compares its materialized winuxcmd.exe copy
/// against the package image each time), and reading both multi-MB
/// images whole held two full copies in memory just to learn they differ
/// in the first page.
pub(crate) fn same_file_bytes(a: &Path, b: &Path) -> bool {
    use std::io::Read as _;
    const CHUNK: usize = 64 * 1024;

    let (Ok(a_meta), Ok(b_meta)) = (a.metadata(), b.metadata()) else {
        return false;
    };
    if a_meta.len() != b_meta.len() {
        return false;
    }
    let (Ok(mut a_file), Ok(mut b_file)) = (std::fs::File::open(a), std::fs::File::open(b)) else {
        return false;
    };
    let mut a_buf = vec![0u8; CHUNK];
    let mut b_buf = vec![0u8; CHUNK];
    loop {
        let a_len = match read_full(&mut a_file, &mut a_buf) {
            Ok(len) => len,
            Err(_) => return false,
        };
        let b_len = match read_full(&mut b_file, &mut b_buf) {
            Ok(len) => len,
            Err(_) => return false,
        };
        if a_len != b_len || a_buf[..a_len] != b_buf[..b_len] {
            return false;
        }
        if a_len == 0 {
            return true;
        }
    }

    /// Fill `buf` unless EOF comes first; returns the bytes read.
    fn read_full(file: &mut std::fs::File, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut filled = 0;
        while filled < buf.len() {
            match file.read(&mut buf[filled..]) {
                Ok(0) => break,
                Ok(read) => filled += read,
                // `std::fs::read` retries an interrupted read; so does this.
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                Err(err) => return Err(err),
            }
        }
        Ok(filled)
    }
}
