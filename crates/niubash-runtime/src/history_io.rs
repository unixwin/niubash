// History-file read accounting, Windows DACL helpers, and staged I/O.
// Included from `history.rs` (niubash#894 split).

// niubash#622: history-file read accounting. The #622 investigation
// first blamed history loading for an interactive-startup residual
// that turned out to be interactive init proper, so the load path now
// counts its own reads permanently: every full store load
// (`HistoryStore::load_from_file`), every raw line count
// (`count_file_lines`), and every raw read the session-end reconcile
// performs is tallied here, and the `issue622_*` pins assert on the
// tallies. Set `NIU_TRACE_HISTORY=1` (also `true`/`on`, the
// `NIU_TRACE_STARTUP` idiom) to print each event with its elapsed
// time to stderr; the counters run either way (one atomic add per
// event) and stay silent unless the trace is enabled.
static HISTORY_FULL_LOADS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static HISTORY_LINE_COUNTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static HISTORY_RECONCILE_READS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// Full history-file loads performed so far in this process.
pub(crate) fn history_full_load_count() -> usize {
    HISTORY_FULL_LOADS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Raw history-file line counts performed so far in this process.
pub(crate) fn history_line_count_count() -> usize {
    HISTORY_LINE_COUNTS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Raw reads by the session-end reconcile performed so far.
pub(crate) fn history_reconcile_read_count() -> usize {
    HISTORY_RECONCILE_READS.load(std::sync::atomic::Ordering::Relaxed)
}

fn history_trace_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var("NIU_TRACE_HISTORY")
            .map(|value| {
                ["1", "true", "on"]
                    .iter()
                    .any(|name| value.eq_ignore_ascii_case(name))
            })
            .unwrap_or(false)
    })
}

fn trace_history_event(event: &str, path: &Path, elapsed: std::time::Duration) {
    if history_trace_enabled() {
        use std::io::Write as _;
        let _ = writeln!(
            std::io::stderr(),
            "NIU_TRACE_HISTORY: {} {} (loads={} counts={} reconcile_reads={}) in {:.1} ms",
            event,
            path.display(),
            history_full_load_count(),
            history_line_count_count(),
            history_reconcile_read_count(),
            elapsed.as_micros() as f64 / 1000.0,
        );
    }
}

fn note_history_full_load(path: &Path, elapsed: std::time::Duration) {
    HISTORY_FULL_LOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    trace_history_event("load", path, elapsed);
}

fn note_history_line_count(path: &Path, elapsed: std::time::Duration) {
    HISTORY_LINE_COUNTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    trace_history_event("line-count", path, elapsed);
}

fn note_history_reconcile_read(path: &Path, elapsed: std::time::Duration) {
    HISTORY_RECONCILE_READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    trace_history_event("reconcile-read", path, elapsed);
}

/// On Windows, reset the DACL of the history file to grant the current
/// process full access. This handles the case where the file was created
/// by a different security context (e.g., Codex sandbox) and has
/// restrictive ACLs that cause "Access Denied" (os error 5) on read.
///
/// Setting a NULL DACL with the PROTECTED flag removes all access control,
/// which is safe for user-local state files like shell history.
#[cfg(windows)]
fn reset_history_file_dacl(path: &std::path::Path) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    let path_wide: Vec<u16> = OsStr::new(path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        windows_sys::Win32::Security::Authorization::SetNamedSecurityInfoW(
            path_wide.as_ptr(),
            windows_sys::Win32::Security::Authorization::SE_FILE_OBJECT,
            windows_sys::Win32::Security::DACL_SECURITY_INFORMATION
                | windows_sys::Win32::Security::PROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(), // pSidOwner
            std::ptr::null_mut(), // pSidGroup
            std::ptr::null_mut(), // pDacl (NULL = full access)
            std::ptr::null_mut(), // pSacl
        );
        // Best-effort: ignore errors; the caller will report the real I/O error if retry still fails.
    }
}

/// Best-effort fix: if the file exists and we suspect ACL issues, reset the DACL.
/// On non-Windows platforms this is a no-op.
fn ensure_history_file_accessible(path: &std::path::Path) {
    #[cfg(windows)]
    {
        // Only attempt if the file exists (Path::exists returns false on any error, including permission denied).
        // Try to get metadata; if it fails with PermissionDenied, fix the DACL.
        match std::fs::metadata(path) {
            Ok(_) => {} // File exists and is accessible – nothing to do.
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                reset_history_file_dacl(path);
            }
            _ => {} // Not found or other error – nothing to fix here.
        }
    }
    let _ = path; // suppress unused-variable warning on non-windows
}

/// niubash#703: does this raw history-file line start a GNU timestamp?
/// lib/readline/histfile.c:140 `HIST_TIMESTAMP_START`: the history
/// comment char (`#`) followed by a digit — only the FIRST character
/// after the `#` is tested, so `#123abc` is a stamp line too, and a
/// genuine command line of that shape cannot round-trip through a
/// timestamped file (GNU's own accepted ambiguity, confirmed against
/// bash 5.3.20: the line is consumed as the next entry's stamp).
fn is_stamp_line(line: &str) -> bool {
    let bytes = line.as_bytes();
    bytes.len() > 1 && bytes[0] == b'#' && bytes[1].is_ascii_digit()
}

/// niubash#703: the `#<unix-seconds>` stamp readline's `hist_inittime`
/// (lib/readline/history.c) puts on every entry as it joins the list —
/// at record time for typed lines, at read time for file entries that
/// carry no stamp line of their own. The same shape the engine's
/// `SessionHistory::now_stamp` produces.
fn now_stamp() -> String {
    let epoch = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    format!("#{epoch}")
}

/// Encode one history line exactly as reedline stores it on disk (an
/// embedded newline becomes the literal four characters `<\n>`).
fn encode_history_line(text: &str) -> String {
    text.replace('\n', "<\\n>")
}

/// Decode one raw history-file line back to its entry text (the exact
/// inverse of [`encode_history_line`], matching reedline's load path).
fn decode_history_line(line: &str) -> String {
    line.replace("<\\n>", "\n")
}

/// Stream `entries` to `path` in reedline's on-disk encoding — the
/// staging writer `replace_all` uses (niubash#595), shared with the
/// erasedups rewrite (niubash#646). Byte shape: each entry's `\n`
/// segments joined by `<\n>`, terminated by `\n` (so `""` writes a bare
/// newline and `"\n"` writes `<\n>\n`).
fn write_entries_staged(path: &Path, entries: &[String]) -> io::Result<()> {
    write_pairs_staged(path, entries, &[])
}

/// niubash#703: [`write_entries_staged`] with GNU stamp lines: entry
/// `i` is preceded by `stamps[i]` when that stamp is non-empty
/// (histfile.c:738 — the stamp line is written only when the entry
/// HAS one). Used to stage a list whose stamps must survive the
/// staging round trip (a timestamped foreign file loaded through
/// `read_history`'s fallback).
fn write_pairs_staged(path: &Path, entries: &[String], stamps: &[String]) -> io::Result<()> {
    use std::io::{BufWriter, Write as _};
    use std::sync::atomic::{AtomicU64, Ordering};

    static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("history");
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));

    let write_res = (|| -> io::Result<()> {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        let mut writer = BufWriter::new(file);
        for (index, entry) in entries.iter().enumerate() {
            if let Some(stamp) = stamps.get(index).filter(|stamp| !stamp.is_empty()) {
                writer.write_all(stamp.as_bytes())?;
                writer.write_all(b"\n")?;
            }
            for (i, segment) in entry.split('\n').enumerate() {
                if i > 0 {
                    writer.write_all(b"<\\n>")?;
                }
                writer.write_all(segment.as_bytes())?;
            }
            writer.write_all(b"\n")?;
        }
        writer.flush()?;
        writer
            .into_inner()
            .map_err(io::IntoInnerError::into_error)?
            .sync_all()
    })();

    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }

    Ok(())
}

/// Append one history line to the file using reedline's on-disk encoding,
/// without touching the reader. Callers that append on the store's behalf
/// (`history -a`) flip the store's on-disk flags for exactly the lines
/// they wrote, so the accounting never goes stale (niubash#773).
fn append_line_to_file(path: &Path, text: &str) -> io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(file, "{}", encode_history_line(text))?;
    Ok(())
}

/// Count the lines of a file the way reedline's load path counts entries
/// (a trailing partial line still counts). Used for ledger bases; an
/// unreadable file counts as empty.
fn count_file_lines(path: &Path) -> usize {
    // niubash#622: a line count is a full file read; it is tallied
    // with the other history-file reads (see the accounting block at
    // the top of this file).
    let started = std::time::Instant::now();
    let counted = std::fs::read_to_string(path)
        .map(|contents| contents.lines().count())
        .unwrap_or(0);
    note_history_line_count(path, started.elapsed());
    counted
}
