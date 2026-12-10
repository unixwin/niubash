//! Live, file-backed history for the interactive Reedline session.

use std::{
    collections::VecDeque,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::SystemTime,
};

use ruline::{
    CommandLineSearch, History, HistoryItem, HistoryItemId, HistorySessionId, ReedlineError,
    ReedlineErrorVariants, Result, SearchDirection, SearchQuery,
};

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

/// Adapter exposing the host Reedline history to Rubash builtins.
pub(crate) struct RubashHistoryProvider {
    inner: LiveFileBackedHistory,
}

impl std::fmt::Debug for RubashHistoryProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RubashHistoryProvider")
            .finish_non_exhaustive()
    }
}

impl Drop for RubashHistoryProvider {
    fn drop(&mut self) {
        // GNU bash ends every session that remembers history by writing
        // the final list to $HISTFILE (bashhist.c exit_shell ->
        // write_history; the shell overwrites HISTFILE unless histappend
        // is set). niubash#773: recording never writes mid-session, so
        // this exit write (flush_at_session_end's reconcile) is the
        // primary write for the session's lines — and it is also the
        // only thing that carries a GNU `history -c` to the file: the
        // builtin clears the in-memory list only
        // (builtins/history.def:169-176, niubash#182), and bash's
        // file-side counterpart of a cleared list is exactly this exit
        // write. Best-effort like every history-file write: it never
        // fails the session and never reaches stderr. Sessions that
        // terminate through std::process::exit (nonzero `-c` statuses,
        // the exit-jump path) skip Drop; the host's explicit
        // flush_session_history call covers the normal exit paths.
        self.flush_at_session_end();
    }
}

impl RubashHistoryProvider {
    /// Build the host history provider.
    ///
    /// Infallible by contract: a history file that cannot be opened (denied
    /// ACL, sandboxed restricted token, path is a directory, unwritable
    /// parent) degrades to an in-memory history with a `log::warn!`
    /// diagnostic instead of aborting shell startup. GNU bash treats the
    /// history file the same way: `bashhist.c:320 load_history()` reads the
    /// file only when `file_exists()` succeeds and tolerates every other
    /// I/O failure (it retries `read_history` only on `EINTR`), so an
    /// unreadable `HISTFILE` never stops the shell.
    pub(crate) fn with_file(capacity: usize, path: PathBuf) -> Self {
        Self {
            inner: LiveFileBackedHistory::with_file(capacity, path),
        }
    }

    /// Session-end history write (the GNU exit path). See
    /// [`LiveFileBackedHistory::flush_at_session_end`] for the semantics.
    pub(crate) fn flush_at_session_end(&mut self) {
        self.inner.flush_at_session_end();
    }

    /// Session-end flush handle (niubash#971): the same write as a
    /// handle the Windows console-close path can run off the REPL
    /// thread (see `ctrl_c`).
    pub(crate) fn session_end_flush_handle(&self) -> SessionEndFlushHandle {
        self.inner.session_end_flush_handle()
    }

    /// Move the session's backing file to `new_path` (niubash#661: a
    /// mid-session `export HISTFILE=...`). See
    /// [`LiveFileBackedHistory::retarget`].
    pub(crate) fn retarget(&mut self, new_path: PathBuf) {
        self.inner.retarget(new_path);
    }

    /// The file this provider's history is backed by, when it has one.
    pub(crate) fn backing_file(&self) -> Option<PathBuf> {
        self.inner.backing_file()
    }

    /// The ledger shared with this provider's editor twin (niubash#569).
    pub(crate) fn ledger(&self) -> Arc<Mutex<SessionLedger>> {
        self.inner.ledger()
    }

    /// The session's shared history state (niubash#773): the editor
    /// twin is built over it, so both instances hold the session's
    /// one list.
    pub(crate) fn shared_state(&self) -> Arc<Mutex<HistoryState>> {
        self.inner.shared_state()
    }

    /// The HIST* settings cell shared with this provider's editor twin
    /// (niubash#646).
    pub(crate) fn settings(&self) -> Arc<Mutex<HistorySettings>> {
        self.inner.settings()
    }

    /// The `history -w` face, plain or timestamped (niubash#703).
    /// With `timestamps` present — the engine passes it only while
    /// HISTTIMEFORMAT exists as a variable (variables.c sv_histtimefmt
    /// arms `history_write_timestamps`) — each entry that carries a
    /// stamp is preceded by its `#<epoch>` line (histfile.c:738
    /// history_write_slow: the stamp is written only when the entry
    /// HAS one); without it, the write is the plain face, unchanged.
    fn write_history_face(&mut self, path: &str, timestamps: Option<&[String]>) -> io::Result<()> {
        ensure_history_file_accessible(std::path::Path::new(path));
        use rubash::api::HistoryProvider as _;
        let entries = self.entries()?;
        // The stamps run parallel to the entry list (the trait
        // contract); a slot the caller did not cover reads as the
        // empty stamp — the entry is written without a stamp line.
        let mut pairs: Vec<(String, String)> = entries
            .into_iter()
            .enumerate()
            .map(|(index, entry)| {
                let stamp = timestamps
                    .and_then(|stamps| stamps.get(index))
                    .cloned()
                    .unwrap_or_default();
                (entry, stamp)
            })
            .collect();
        // niubash#646: GNU's write_history truncates the written file
        // to HISTFILESIZE lines (histfile.c history_write); the
        // limit counts command lines and a kept entry's stamp line
        // travels with it (histfile.c:633 `lines +=
        // history_write_timestamps`), so the tail cut applies to
        // pairs, and the ledger reset below counts what was written.
        pairs = match self.inner.settings().lock() {
            Ok(settings) => match settings.histfilesize {
                Some(limit) if pairs.len() > limit => pairs[pairs.len() - limit..].to_vec(),
                _ => pairs,
            },
            Err(_) => pairs,
        };
        if pairs.is_empty() {
            std::fs::write(path, "")?;
        } else {
            let mut lines: Vec<String> = Vec::new();
            for (entry, stamp) in &pairs {
                if !stamp.is_empty() {
                    // The stamp line is written raw: `#<epoch>` is
                    // already its file shape.
                    lines.push(stamp.clone());
                }
                // Encode embedded newlines the way reedline stores
                // them, so a multi-line entry survives the round
                // trip (the old raw join wrote literal newlines into
                // the file).
                lines.push(encode_history_line(entry));
            }
            std::fs::write(path, lines.join("\n") + "\n")?;
        }
        // niubash#569: -w commits this session's pending lines. To the
        // backing file it is an authoritative rewrite, so the cleared
        // set resets too and the base moves to the rewritten file; to a
        // foreign file only the pending set commits (the backing file
        // still holds the cleared lines for the session-end removal).
        // niubash#773: the rewrite settles BOTH accountings — the
        // ledger's reset below and the store's on-disk bits
        // (`note_backing_rewritten`): the store's flags are what the
        // flush faces read, so leaving them unset let the next flush
        // re-append the lines this rewrite had just placed.
        let requested = std::path::Path::new(path);
        let is_backing = self
            .inner
            .backing_file()
            .is_some_and(|backing| backing == requested);
        if is_backing {
            self.inner.note_backing_rewritten();
        }
        let ledger = self.inner.ledger();
        if let Ok(mut ledger) = ledger.lock() {
            if is_backing {
                ledger.reset(pairs.len());
            } else {
                ledger.commit();
            }
        }
        Ok(())
    }

    /// The `history -a` face, plain or timestamped (niubash#703).
    ///
    /// niubash#569/#570: -a appends this session's pending lines
    /// (bashhist.c appends history_lines_this_session), judged by the
    /// ledger, not by content. The old content check subtracted any
    /// line already present in the file — which dropped a second
    /// session's same-text line (#570) — and it re-appended lines the
    /// live sync had already written, which is what broke the bash-it
    /// theme interlock (niubash#182): codeword/gitline run
    /// `history -a && history -c && history -r` from PROMPT_COMMAND
    /// on every prompt, and re-appending the whole list doubled the
    /// file each cycle, which `history -r` then loaded back into
    /// memory — a self-amplifying loop that wedged the session.
    /// To the backing file, only lines not yet on disk are appended
    /// (niubash#773: recording never writes, so this face performs
    /// the session's first write for them); to a foreign file, all
    /// pending lines are appended (the foreign file never receives
    /// this session's writes). Either way the pending set commits: a
    /// later -c must not remove lines -a already wrote.
    ///
    /// With `stamped` set, each appended entry that carries a stamp
    /// is preceded by its `#<epoch>` line (histfile.c:815
    /// history_append — a stamped entry is two file lines). The
    /// stamps are the pending lines' own, captured at their saves:
    /// the trait contract leaves the appended tail to the host's
    /// pending-set accounting, and those are the same stamps the
    /// engine's `timestamps` argument reports for the tail entries.
    fn append_history_face(&mut self, path: &str, stamped: bool) -> io::Result<()> {
        ensure_history_file_accessible(std::path::Path::new(path));
        let requested = std::path::Path::new(path);
        let is_backing = self
            .inner
            .backing_file()
            .is_some_and(|backing| backing == requested);
        let ledger = self.inner.ledger();
        let to_append: Vec<(String, String)> = {
            let ledger = ledger
                .lock()
                .map_err(|_| io::Error::other("history ledger lock poisoned"))?;
            if is_backing {
                ledger
                    .pending
                    .iter()
                    .filter(|p| !p.synced)
                    .map(|p| (p.text.clone(), p.stamp.clone()))
                    .collect()
            } else {
                ledger
                    .pending
                    .iter()
                    .map(|p| (p.text.clone(), p.stamp.clone()))
                    .collect()
            }
        };
        if to_append.is_empty() {
            // Still a commit: -a commits the pending set even when
            // there is nothing new to write (the common all-synced case).
            // Returning early without committing would leave the lines
            // pending, so a later -c would remove lines -a already
            // covered — the exact bug this ledger exists to prevent.
            if let Ok(mut ledger) = ledger.lock() {
                ledger.note_appended(to_append.len());
                ledger.commit();
            }
            return Ok(());
        }
        for (line, stamp) in &to_append {
            if stamped && !stamp.is_empty() {
                // append_line_to_file encodes its argument; a stamp
                // contains no newline, so the encoding is the identity
                // and the line lands byte-exact.
                append_line_to_file(std::path::Path::new(path), stamp)?;
            }
            append_line_to_file(std::path::Path::new(path), line)?;
        }
        if is_backing {
            // niubash#773: the append landed exactly the store's
            // unwritten entries, in list order — flip their on-disk
            // bits. The list itself does not change, so nothing is
            // reloaded (the pre-#773 face rebuilt the reader here
            // purely to resync its prefix accounting; a clear's view
            // hide is untouched either way, niubash#614).
            self.inner.note_backing_appended(to_append.len());
        }
        // Commit only after the append succeeded: on failure the lines
        // stay pending, so a later -a or the session-end write can still
        // place them (committing first would lose them from the file).
        if let Ok(mut ledger) = ledger.lock() {
            ledger.note_appended(to_append.len());
            ledger.commit();
        }
        Ok(())
    }
}

/// The GNU history variables that govern the REPL record/list/file faces,
/// snapshotted from the shell environment by the host
/// (`Shell::refresh_history_settings`, niubash#646).
///
/// GNU reads these variables at the moment of the operation they govern
/// (bashhist.c: check_history_control / history_should_ignore at record
/// time, sv_histsize for the list, HISTFILESIZE at the session-end
/// write), so the host refreshes this cell at every prompt boundary and
/// once more after the EXIT trap, and the history objects consult the
/// snapshot instead of reaching back into the executor. Values are kept
/// raw (the two pattern/control strings) or pre-parsed with the engine's
/// own mapping (`SessionHistory::size_limit`, variables.c sv_histsize).
///
/// HISTTIMEFORMAT's arming is not snapshotted for the faces the
/// engine drives — that decision lives on the engine side of the
/// boundary: the engine invokes the provider's timestamped faces
/// only while the variable exists (variables.c sv_histtimefmt:
/// `history_write_timestamps = (v != 0)`), passing the stamps
/// through the `HistoryProvider` stamp channel (rubash#2157, wired
/// on this side by niubash#703), and the store's reader consumes
/// `#<epoch>` lines under histfile.c's model. A snapshot feeding
/// THOSE faces would be a second, diverging arming source for the
/// same face. The one snapshot below (`histtimeformat_armed`,
/// niubash#734) feeds only the write faces the engine never
/// invokes — the store flushes (the `-r` pre-flush, the retarget and
/// replace settles) and the session-end flush's write path —
/// whose GNU counterparts (histfile.c's append/write faces, driven
/// in-session and by bashhist.c's exit path) stamp while armed and
/// which have no other arming source on this side of the boundary.
#[derive(Clone)]
pub(crate) struct HistorySettings {
    /// Raw `HISTCONTROL` value (colon-separated tokens).
    pub(crate) histcontrol: String,
    /// Raw `HISTIGNORE` value (colon-separated fnmatch patterns).
    pub(crate) histignore: String,
    /// `HISTSIZE` through `SessionHistory::size_limit`: `Some(n)` stifles
    /// the list view to its last `n` entries; `None` is unstifled.
    pub(crate) histsize: Option<usize>,
    /// `HISTFILESIZE` through the same mapping: `Some(n)` truncates the
    /// history file to its last `n` lines at the session-end write and
    /// after `history -w`; `None` never truncates.
    pub(crate) histfilesize: Option<usize>,
    /// The `histappend` shopt state. GNU's exit write consults it
    /// (bashhist.c: force_append_history selects the append branch of
    /// maybe_save_shell_history); the session-end flush does the same
    /// (see `LiveFileBackedHistory::flush_at_session_end`).
    pub(crate) histappend: bool,
    /// The `history` shell option (`set -o history`) state
    /// (niubash#660). GNU records a typed line only while the option is
    /// on (bashhist.c: remember_on_history gates maybe_add_history);
    /// the editor instance's record funnel consults this snapshot and
    /// drops the line while it is off. `history -s` is NOT gated: GNU
    /// pushes `-s` operands through add_history unconditionally
    /// (builtins/history.def), verified against bash 5.3.20.
    pub(crate) history_enabled: bool,
    /// niubash#734: the `HISTTIMEFORMAT` arming bit — armed iff the
    /// variable exists (variables.c sv_histtimefmt; set-but-empty
    /// arms too). Consulted ONLY by the host-driven write faces (the
    /// store flush's appends and the session-end flush's write path):
    /// while armed, each entry they write is preceded by its
    /// `#<epoch>` stamp from the store's stamps vector (histfile.c:
    /// a stamped entry is two file lines, on the append face as on
    /// the write face). The engine-driven faces never read this bit;
    /// their arming arrives through the stamp channel (niubash#703).
    pub(crate) histtimeformat_armed: bool,
}

impl Default for HistorySettings {
    fn default() -> Self {
        Self {
            histcontrol: String::new(),
            histignore: String::new(),
            histsize: None,
            histfilesize: None,
            histappend: false,
            // GNU interactive shells default the option ON; a snapshot
            // that was never refreshed must fail open to recording, not
            // silently swallow a session's lines.
            history_enabled: true,
            // Unarmed is the byte-preserving default: a snapshot that
            // was never refreshed writes the plain stream, exactly as
            // before niubash#734.
            histtimeformat_armed: false,
        }
    }
}

impl rubash::api::HistoryProvider for RubashHistoryProvider {
    fn entries(&mut self) -> io::Result<Vec<String>> {
        let items = self
            .inner
            .search(SearchQuery::all_that_contain_rev(String::new()))
            .map_err(|error| io::Error::other(error.to_string()))?;
        Ok(items
            .into_iter()
            .rev()
            .map(|item| item.command_line)
            .collect())
    }

    fn clear(&mut self) -> io::Result<()> {
        // GNU `history -c` (builtins/history.def:185) clears the in-memory
        // list ONLY and leaves the file untouched — the file is written by
        // `-a`/`-w` explicitly. Routing -c through reedline's truncating
        // clear erased the file, so a bash-it theme's per-prompt
        // `-c && -r` cycle loaded nothing back (niubash#182).
        self.inner
            .clear_memory()
            .map_err(|error| io::Error::other(error.to_string()))
    }

    fn append(&mut self, command: String) -> io::Result<()> {
        self.inner
            .save(HistoryItem::from_command_line(command))
            .map(|_| ())
            .map_err(|error| io::Error::other(error.to_string()))
    }

    fn replace(&mut self, entries: Vec<String>) -> io::Result<()> {
        // Full rewrite (`history -d`, the interactive recording veto, the
        // rewrite of a recorded raw line to its history expansion):
        // memory AND file end up holding exactly `entries`. This cannot be
        // a clear plus per-entry appends — reedline's save drops an entry
        // identical to the previous one, and the expansion rewrite
        // records a text identical to the previous entry by definition
        // (rubash#1248) — so it goes through the staging rebuild in
        // `LiveFileBackedHistory::replace_all`.
        self.inner
            .replace_all(entries)
            .map_err(|error| io::Error::other(error.to_string()))
    }

    fn write_history(&mut self, path: &str) -> io::Result<()> {
        self.write_history_face(path, None)
    }

    fn entry_timestamps(&mut self) -> Vec<String> {
        // niubash#703: the host side of the rubash#2157 stamp channel —
        // the store's stamps for the current list view, parallel to
        // `entries()`.
        self.inner.view_stamps()
    }

    fn write_history_timestamped(&mut self, path: &str, timestamps: &[String]) -> io::Result<()> {
        // The engine calls this only while HISTTIMEFORMAT exists as
        // a variable; an empty slice is the "no channel" signal and
        // keeps the plain face, byte-identical to before.
        if timestamps.is_empty() {
            return self.write_history(path);
        }
        self.write_history_face(path, Some(timestamps))
    }

    fn read_history(&mut self, path: &str) -> io::Result<()> {
        ensure_history_file_accessible(std::path::Path::new(path));
        // niubash#800: GNU `history -r` (builtins/history.def:300 -> histfile.c:267
        // read_history_range(filename, 0, -1)) reads the WHOLE file and APPENDS
        // every entry to the existing in-memory list through add_history
        // (histfile.c:439) — nothing is replaced, cleared, or deduped, so a
        // second `-r` appends the same lines again (verified WSL GNU 5.3.20:
        // L1/L2 re-appended at list positions 422-423 on the second `-r`).
        // The old host face flushed the session's unwritten lines and rebuilt
        // the list from the file (the niubash#182 fast path), which made `-r`
        // an observable no-op whenever the file already matched the list —
        // the marker probe of niubash#800 never surfaced the file's lines.
        // The cycle safety #182 actually needed is that `-r` never WRITES the
        // file: pure append keeps it byte-identical, the `-a && -c && -r`
        // cycle still reaches its fixed point (-c empties the list, `-r`
        // appends the file back once), and the delivered entries arrive
        // flagged on-disk (`load_from_read`), so neither a later `-a` nor
        // the session-end write can re-append them.
        //
        // A missing file is a silent failure that still returns rc 1:
        // histfile.c's `error_and_exit` returns errno and history.def:344
        // maps a nonzero result to EXECUTION_FAILURE with the read-error
        // report compiled out (history.def:303, rubash#1852) — NotFound
        // therefore maps to Err, which the engine's file face turns into
        // status 1 with no diagnostic.
        let content = std::fs::read_to_string(path)?;
        let requested = std::path::Path::new(path);
        let is_backing = self
            .inner
            .backing_file()
            .is_some_and(|backing| backing == requested);
        let units =
            group_history_file_units(content.lines().map(|line| line.to_string()).collect());
        let mut total = 0usize;
        for unit in &units {
            let Some(raw) = &unit.entry else {
                continue;
            };
            total += 1;
            let entry = decode_history_line(raw);
            if entry.is_empty() {
                continue;
            }
            // niubash#703: a `#<epoch>` line travels as the following
            // entry's stamp (histfile.c:424-456); an unstamped entry takes
            // the read time (hist_inittime via add_history).
            let stamp = unit.stamps.last().cloned();
            self.inner
                .load_from_read(entry, stamp)
                .map_err(|error| io::Error::other(error.to_string()))?;
        }
        // history.def:301 `history_lines_in_file = history_lines_read_from_file`:
        // after reading the whole file, a later `history -n` must not
        // re-deliver the lines `-r` just appended. The position is a fact
        // about the BACKING file only — a foreign `-r` read never re-bases
        // it (this session's `-n` positions against its own backing).
        // The re-read also ends the `-c` view hide and cancels the #642
        // session-end removal of the cleared base lines (`note_view_reloaded`):
        // GNU's exit write rewrites the file from the LIST, and after `-r`
        // the list holds those lines again, so they must survive the write.
        if is_backing {
            if let Ok(mut ledger) = self.inner.ledger().lock() {
                ledger.read_position = Some(total);
                ledger.note_view_reloaded();
            }
        }
        Ok(())
    }

    fn append_history(&mut self, path: &str) -> io::Result<()> {
        self.append_history_face(path, false)
    }

    fn append_history_timestamped(&mut self, path: &str, timestamps: &[String]) -> io::Result<()> {
        // As with the write face: an empty slice keeps the plain
        // face. Otherwise the appended tail is this host's pending
        // set (the trait contract), whose lines carry the stamps
        // captured at their saves — the same stamps `timestamps`
        // reports for the tail entries.
        if timestamps.is_empty() {
            return self.append_history(path);
        }
        self.append_history_face(path, true)
    }

    fn read_new_history(&mut self, path: &str) -> io::Result<()> {
        ensure_history_file_accessible(std::path::Path::new(path));
        let content = match std::fs::read_to_string(path) {
            Ok(c) => c,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        let requested = std::path::Path::new(path);
        let is_backing = self
            .inner
            .backing_file()
            .is_some_and(|backing| backing == requested);
        if is_backing {
            // niubash#645/#773: POSITION semantics, like GNU's
            // read_history_range(filename, history_lines_in_file, -1)
            // (histfile.c:267): deliver the backing file's entries
            // past this session's read position — exactly once each,
            // duplicates included, since positions count entries,
            // never texts. The pre-#773 face diffed by content set,
            // which swallowed a duplicate line another session
            // appended (#645's probe) and could not express "already
            // consumed" for a text the list happens to hold. The
            // whole-reader reload it used as its fast path is gone
            // too: -n appends to the list, it never rebuilds it.
            // Delivered entries join flagged on disk with no pending
            // line (see `LiveFileBackedHistory::load_from_read`), so
            // a later -a cannot re-append them (the #182 loop), and
            // the read position settles to the file's entry total
            // even when nothing was delivered (a shrunk file simply
            // re-bases the position).
            let units =
                group_history_file_units(content.lines().map(|line| line.to_string()).collect());
            let total = units.iter().filter(|unit| unit.entry.is_some()).count();
            let ledger = self.inner.ledger();
            let position = {
                let mut ledger = ledger
                    .lock()
                    .map_err(|_| io::Error::other("history ledger lock poisoned"))?;
                match ledger.read_position {
                    Some(position) => position,
                    None => {
                        let position = self.inner.loaded_entry_count();
                        ledger.read_position = Some(position);
                        position
                    }
                }
            };
            let mut entry_index = 0usize;
            for unit in &units {
                let Some(raw) = &unit.entry else {
                    continue;
                };
                entry_index += 1;
                if entry_index <= position {
                    continue;
                }
                let entry = decode_history_line(raw);
                if entry.is_empty() {
                    continue;
                }
                let stamp = unit.stamps.last().cloned();
                self.inner
                    .load_from_read(entry, stamp)
                    .map_err(|error| io::Error::other(error.to_string()))?;
            }
            if let Ok(mut ledger) = ledger.lock() {
                ledger.read_position = Some(total);
            }
            return Ok(());
        }
        let existing = self.entries()?;
        let existing_set: std::collections::HashSet<&str> =
            existing.iter().map(|s| s.as_str()).collect();
        // niubash#703: as in `read_history`, `#<epoch>` lines are
        // consumed as the following entry's stamp — they are never
        // "missing entries", and the entry they precede keeps the
        // stamp it arrived with (see `save_unfiltered_stamped`).
        let mut pending_stamp: Option<String> = None;
        let mut missing: Vec<(String, String)> = Vec::new();
        for line in content.lines() {
            if is_stamp_line(line) {
                pending_stamp = Some(line.to_string());
                continue;
            }
            let text = line.trim().to_string();
            if text.is_empty() {
                continue;
            }
            let stamp = pending_stamp.take().unwrap_or_else(now_stamp);
            if !existing_set.contains(text.as_str()) {
                missing.push((text, stamp));
            }
        }
        if missing.is_empty() {
            return Ok(());
        }
        // Fallback (memory-only degraded session, or a foreign path):
        // the pre-#773 content-diff shape, kept for foreign files —
        // the positional counter governs the backing file, and a
        // foreign file's lines were never this session's to position
        // against.
        // niubash#646: loads bypass the record filters (GNU's read
        // path applies no HISTCONTROL/HISTIGNORE filtering), so these
        // go through the unfiltered save, not the provider append.
        // niubash#703: the stamped variant carries each line's own
        // file stamp (or the read time for an unstamped line).
        for (line, stamp) in missing {
            self.inner
                .save_unfiltered_stamped(HistoryItem::from_command_line(line), stamp)
                .map_err(|error| io::Error::other(error.to_string()))?;
        }
        Ok(())
    }
}

const HISTORY_LOCK_ERROR: &str = "history mutex is poisoned";

pub(crate) struct HistoryState {
    history: HistoryStore,
    /// File backing for this history. `None` once the shell degraded to a
    /// memory-only history because the file was or became inaccessible.
    path: Option<PathBuf>,
    /// Set once an I/O failure has been reported for the current file
    /// backing, so a degraded session does not warn on every command. GNU
    /// bash stays silent about history file I/O failures.
    warned_io_failure: bool,
    /// niubash#614: length of the raw reader prefix hidden from list
    /// queries by this session's latest `history -c`. The raw entries
    /// still hold the cleared lines (the file keeps them until the
    /// session-end write, niubash#569); list queries answer from the
    /// suffix past this prefix instead.
    hidden_prefix: usize,
    /// The ledger view generation `hidden_prefix` was taken from (see
    /// [`SessionLedger::note_cleared`]).
    applied_view_gen: u64,
    /// The HIST* settings cell shared with the twin instance
    /// (niubash#646); the same `Arc` is held by
    /// [`LiveFileBackedHistory::settings`].
    settings: Arc<Mutex<HistorySettings>>,
    /// Latest `HISTSIZE` snapshot applied to the list view, refreshed
    /// from `settings` by `sync_view` on every query: the view keeps
    /// only the last this many raw entries, on top of the clear hide
    /// (the fold happens in `view_bounds`).
    view_histsize: Option<usize>,
}

/// Host-owned history entry store: the entry list and its on-disk
/// accounting, held inside `HistoryState` in place of reedline's
/// `FileBackedHistory`.
///
/// Why this exists (niubash redundancy cleanup, audit item H-04):
/// reedline's only write path is `sync()`, which re-reads and re-merges
/// the WHOLE history file on every call — so every recorded line cost a
/// full-file read even though the wrapper already tracks the file with
/// its own per-entry accounting and session ledger. The store keeps reedline's
/// exact entry semantics — the same record filter, capacity rule,
/// search-window arithmetic, unsupported-feature errors, and merge
/// shape, transcribed from reedline 0.52.1's `file_backed.rs` — but owns
/// the on-disk accounting itself (one `on_disk` flag per entry), so a
/// write face appends just the unwritten entries (`flush`) and the
/// file is re-read only by the faces that rebuild the store from it
/// (construction and the explicit reloads, via `merge_from_disk`).
///
/// The file is written only at the explicit faces (niubash#773: GNU
/// session semantics — `history -a`/`-w`, the retarget settle, the
/// session-end flush): `flush` appends exactly the entries whose
/// `on_disk` flag is unset, in list order, so foreign appends are
/// never rolled back and writing never has to re-read the file.
struct HistoryStore {
    capacity: usize,
    entries: VecDeque<String>,
    /// niubash#703: each entry's `#<epoch>` stamp, parallel to
    /// `entries` (`stamps.len() == entries.len()` is the invariant
    /// every mutation below maintains). GNU stores a stamp on every
    /// list entry — readline/history.c `hist_inittime` stamps each
    /// `add_history`, and histfile.c's read path attaches a file's
    /// `#<epoch>` line to the entry that follows it — so the store
    /// does the same: saves stamp with the record time, loads take
    /// the file's stamp line or the read time. The stamps feed the
    /// `HistoryProvider` stamp channel (`entry_timestamps` and the
    /// two timestamped file faces) and, while HISTTIMEFORMAT is
    /// armed, the host-driven write faces (niubash#734: the `-a`
    /// face and the session-end flush write through `flush`); an
    /// unarmed session's on-disk stream stays stamp-free, so its
    /// file bytes are unchanged.
    stamps: VecDeque<String>,
    /// niubash#773: per-entry "already in the backing file" flags,
    /// parallel to `entries`/`stamps`. GNU's accounting is two
    /// counters, not a prefix property (bashhist.c:
    /// `history_lines_in_file` vs `history_lines_this_session`), and
    /// the same holds here: a line an explicit `history -n` loaded
    /// sits in the list already on disk, with session lines that are
    /// not on disk on both sides of it, so "on disk" is a per-entry
    /// fact, not a split index. `flush` appends exactly the unflagged
    /// entries, in list order.
    on_disk: VecDeque<bool>,
}

impl HistoryStore {
    /// In-memory store (no backing file). Callers clamp `capacity` the
    /// way `in_memory_history` does.
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: VecDeque::new(),
            stamps: VecDeque::new(),
            on_disk: VecDeque::new(),
        }
    }

    /// Load the backing file the way `FileBackedHistory::with_file`
    /// does: a fresh store merged against the file. Construction fails
    /// exactly where reedline's does (capacity overflow, unreadable or
    /// undecodable file), so the caller's degrade-to-memory fallback
    /// keeps its current shape.
    fn load_from_file(capacity: usize, path: &Path) -> io::Result<Self> {
        if capacity == usize::MAX {
            return Err(io::Error::other(
                "History capacity too large to be addressed safely",
            ));
        }
        let mut store = Self::new(capacity);
        // niubash#622: every full load is counted (and timed under
        // NIU_TRACE_HISTORY) — see the accounting block at the top of
        // this file. Not a write face (niubash#734): the fold-in keeps
        // the plain stream; only `flush`'s legs stamp, while armed.
        let started = std::time::Instant::now();
        let merged = store.merge_from_disk(path, false);
        note_history_full_load(path, started.elapsed());
        merged?;
        Ok(store)
    }

    /// Reedline's entry construction: this history stores no info
    /// except the command line (file_backed.rs `construct_entry`).
    fn construct_entry(id: Option<HistoryItemId>, command_line: String) -> HistoryItem {
        HistoryItem {
            id,
            start_timestamp: None,
            command_line,
            session_id: None,
            hostname: None,
            cwd: None,
            duration: None,
            exit_status: None,
            more_info: None,
        }
    }

    /// Record one entry (file_backed.rs `save`): an entry identical to
    /// the previous one, an empty entry, or any entry at capacity zero
    /// is not appended; at capacity the oldest entry is retired first
    /// (and the on-disk accounting follows it — see the struct docs).
    fn save(&mut self, item: HistoryItem) -> HistoryItem {
        let entry = item.command_line;
        let entry_id =
            if (self.entries.back() != Some(&entry)) && !entry.is_empty() && self.capacity > 0 {
                if self.entries.len() == self.capacity {
                    self.entries.pop_front();
                    self.stamps.pop_front();
                    self.on_disk.pop_front();
                }
                self.entries.push_back(entry.clone());
                // niubash#703: hist_inittime — every recorded entry
                // carries its record-time stamp.
                self.stamps.push_back(now_stamp());
                // niubash#773: a recorded entry is not on disk until a
                // write face puts it there.
                self.on_disk.push_back(false);
                Some(HistoryItemId::new((self.entries.len() - 1) as i64))
            } else {
                None
            };
        Self::construct_entry(entry_id, entry)
    }

    /// niubash#570/#773: record a line positionally, bypassing the
    /// consecutive-duplicate filter in `save` while keeping its
    /// capacity rule and its record-time stamp (niubash#703). The
    /// entry starts unwritten: like every recorded line, it reaches
    /// the file only at an explicit write face.
    pub(crate) fn push_recorded(&mut self, entry: String) {
        if self.capacity == 0 {
            return;
        }
        if self.entries.len() == self.capacity {
            self.entries.pop_front();
            self.stamps.pop_front();
            self.on_disk.pop_front();
        }
        self.entries.push_back(entry);
        self.stamps.push_back(now_stamp());
        self.on_disk.push_back(false);
    }

    /// niubash#773: append an entry an explicit read face loaded
    /// from the file (`history -n`'s positional delivery), flagged
    /// on disk, carrying the file's own stamp when it has one
    /// (niubash#703) and the read-time stamp otherwise — the pairing
    /// `load_from_file` produces. No record filters: GNU's read path
    /// has none. Capacity discipline matches `save`.
    pub(crate) fn push_loaded(&mut self, entry: String, stamp: Option<String>) {
        if self.capacity == 0 {
            return;
        }
        if self.entries.len() == self.capacity {
            self.entries.pop_front();
            self.stamps.pop_front();
            self.on_disk.pop_front();
        }
        self.entries.push_back(entry);
        self.stamps.push_back(stamp.unwrap_or_else(now_stamp));
        self.on_disk.push_back(true);
    }

    /// niubash#773: every entry in the store is settled against the
    /// backing file — an authoritative rewrite (`history -w` to the
    /// backing file) has just disposed of the whole list: the entries
    /// it wrote are in the file, and the ones its cuts left out (the
    /// HISTFILESIZE tail cut in `write_history_face`, the HISTSIZE
    /// view stifle) were dropped from the file deliberately — GNU's
    /// write_history leaves them out for good, and append faces only
    /// ever take the list's tail, so a later `flush` must write only
    /// entries recorded after the rewrite. The store-side twin of
    /// the ledger's `reset` (which settles the pending set on the
    /// same face); without it, the first later flush (the `-r`
    /// pre-flush, the session-end append) re-appended every entry
    /// the rewrite had already placed, starting with the `-w` line
    /// itself (niubash#571's chain drive caught exactly that).
    pub(crate) fn mark_all_on_disk(&mut self) {
        for bit in &mut self.on_disk {
            *bit = true;
        }
    }

    /// niubash#773: mark the oldest `count` unwritten entries as on
    /// disk, in list order — the store-side half of an explicit
    /// append face (`history -a`) that wrote exactly those entries
    /// to the backing file.
    pub(crate) fn mark_oldest_unwritten_on_disk(&mut self, count: usize) {
        let mut remaining = count;
        for bit in &mut self.on_disk {
            if remaining == 0 {
                break;
            }
            if !*bit {
                *bit = true;
                remaining -= 1;
            }
        }
    }

    fn load(&self, id: HistoryItemId) -> Result<HistoryItem> {
        Ok(Self::construct_entry(
            Some(id),
            self.entries
                .get(id.0 as usize)
                .ok_or(ReedlineError(ReedlineErrorVariants::OtherHistoryError(
                    "Item does not exist",
                )))?
                .clone(),
        ))
    }

    fn count(&self, query: SearchQuery) -> Result<i64> {
        // file_backed.rs: "todo: this could be done cheaper"
        Ok(self.search(query)?.len() as i64)
    }

    /// The reader's own filter machinery (file_backed.rs `search`),
    /// transcribed: time filters and extra-info filters are unsupported
    /// and error, id bounds are exclusive outside / inclusive inside,
    /// and the command-line filter is Prefix/Substring/Exact plus the
    /// `not_command_line` exclusion.
    fn search(&self, query: SearchQuery) -> Result<Vec<HistoryItem>> {
        self.search_filtered(query, None)
    }

    /// [`Self::search`] with the query's `not_command_line` exclusion
    /// supplied out of band. The field is `pub(crate)` to reedline, so
    /// a query that carries it (only reedline's own `HistoryCursor`
    /// builds one) cannot be read back from outside the crate; the
    /// wrapper reconstructs the value from the cursor's closed query
    /// shape instead (see `LiveFileBackedHistory::cursor_not_command_line`).
    fn search_filtered(
        &self,
        query: SearchQuery,
        not_command_line: Option<&str>,
    ) -> Result<Vec<HistoryItem>> {
        if query.start_time.is_some() || query.end_time.is_some() {
            return Err(ReedlineError(
                ReedlineErrorVariants::HistoryFeatureUnsupported {
                    history: "FileBackedHistory",
                    feature: "filtering by time",
                },
            ));
        }

        if query.filter.hostname.is_some()
            || query.filter.cwd_exact.is_some()
            || query.filter.cwd_prefix.is_some()
            || query.filter.exit_successful.is_some()
        {
            return Err(ReedlineError(
                ReedlineErrorVariants::HistoryFeatureUnsupported {
                    history: "FileBackedHistory",
                    feature: "filtering by extra info",
                },
            ));
        }
        let (min_id, max_id) = {
            let start = query.start_id.map(|e| e.0);
            let end = query.end_id.map(|e| e.0);
            if let SearchDirection::Backward = query.direction {
                (end, start)
            } else {
                (start, end)
            }
        };
        // add one to make it inclusive
        let min_id = min_id.map(|e| e + 1).unwrap_or(0);
        // subtract one to make it inclusive
        let max_id = max_id
            .map(|e| e - 1)
            .unwrap_or(self.entries.len() as i64 - 1);
        if max_id < 0 || min_id > self.entries.len() as i64 - 1 {
            return Ok(vec![]);
        }
        let intrinsic_limit = max_id - min_id + 1;
        let limit = if let Some(given_limit) = query.limit {
            std::cmp::min(intrinsic_limit, given_limit) as usize
        } else {
            intrinsic_limit as usize
        };
        let filter = |(idx, cmd): (usize, &String)| {
            if !match &query.filter.command_line {
                Some(CommandLineSearch::Prefix(p)) => cmd.starts_with(p),
                Some(CommandLineSearch::Substring(p)) => cmd.contains(p),
                Some(CommandLineSearch::Exact(p)) => cmd == p,
                None => true,
            } {
                return None;
            }
            if let Some(str) = not_command_line {
                if cmd == str {
                    return None;
                }
            }
            Some(Self::construct_entry(
                Some(HistoryItemId::new(idx as i64)),
                cmd.to_string(),
            ))
        };

        let iter = self
            .entries
            .iter()
            .enumerate()
            .skip(min_id as usize)
            .take(intrinsic_limit as usize);
        if let SearchDirection::Backward = query.direction {
            Ok(iter.rev().filter_map(filter).take(limit).collect())
        } else {
            Ok(iter.filter_map(filter).take(limit).collect())
        }
    }

    fn update(&self) -> Result<()> {
        Err(ReedlineError(
            ReedlineErrorVariants::HistoryFeatureUnsupported {
                history: "FileBackedHistory",
                feature: "updating entries",
            },
        ))
    }

    fn delete(&self) -> Result<()> {
        Err(ReedlineError(
            ReedlineErrorVariants::HistoryFeatureUnsupported {
                history: "FileBackedHistory",
                feature: "removing entries",
            },
        ))
    }

    /// Empty the in-memory list and reset the on-disk accounting
    /// (file_backed.rs `clear`'s memory half). The file side effect
    /// reedline's `clear` also has — removing the backing file — is the
    /// callers' own step, in the same order (see `clear_memory` and
    /// the `History::clear` impl).
    fn clear_entries(&mut self) {
        self.entries.clear();
        self.stamps.clear();
        self.on_disk.clear();
    }

    /// The (entry, stamp) pairs in list order (niubash#703). The zip
    /// is defensive: a stamp slot this store somehow lacks reads as
    /// the empty stamp, the GNU "carries none" shape.
    fn pairs(&self) -> Vec<(String, String)> {
        self.entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                (
                    entry.clone(),
                    self.stamps.get(index).cloned().unwrap_or_default(),
                )
            })
            .collect()
    }

    /// niubash#703: after a staging rebuild (replace_all / retarget /
    /// erasedups), the reloaded entries took read-time stamps from
    /// the plain staged file. Restore the stamps of the entries that
    /// survived the rebuild: `old_pairs` is matched as an
    /// order-preserving subsequence (multiplicity honored), so a
    /// surviving entry keeps its own stamp, a deleted entry's stamp
    /// dies with it, and a genuinely new or rewritten entry keeps
    /// the read-time stamp the reload gave it.
    fn realign_stamps(&mut self, old_pairs: &[(String, String)]) {
        let mut next = 0usize;
        for index in 0..self.entries.len() {
            let mut probe = next;
            while probe < old_pairs.len() && old_pairs[probe].0 != self.entries[index] {
                probe += 1;
            }
            if probe < old_pairs.len() {
                if let Some(stamp) = self.stamps.get_mut(index) {
                    *stamp = old_pairs[probe].1.clone();
                }
                next = probe + 1;
            }
        }
    }

    /// Write the unwritten entries to the backing file — reedline
    /// `sync`'s write half with its read half removed. The file gains
    /// exactly the entries whose `on_disk` flag is unset, appended in
    /// list order (niubash#773: the unflagged entries need not form a
    /// suffix — read-loaded entries sit among them already flagged —
    /// so no prefix invariant is needed and no merge fallback runs).
    ///
    /// niubash#734: this is the one write face behind the `history
    /// -a` accounting flush and the session-end flush's append step,
    /// and GNU stamps on both (histfile.c's append face in-session,
    /// bashhist.c's `maybe_save_shell_history` at exit). With
    /// `write_timestamps` set (HISTTIMEFORMAT armed), each written
    /// entry is preceded by its stamp line — the stamp is written
    /// only when the entry HAS one (histfile.c:738) — fed by the
    /// parallel `stamps` vector. Unset, the byte stream is exactly
    /// the plain one.
    fn flush(&mut self, path: &Path, write_timestamps: bool) -> io::Result<()> {
        // niubash#890: no directory creation here. GNU's history write
        // faces (lib/readline/histfile.c write_history / the append
        // face behind history -a) open the file and create nothing
        // else: when the parent directory does not exist the open
        // fails and the caller degrades silently. The default HISTFILE
        // is $HOME/.niubash_history, so the recursive create_dir_all
        // this replaces manufactured an entire nonexistent HOME tree
        // as a side effect of a flush. The file itself is still
        // created by the open below whenever its parent exists.
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        for ((line, stamp), on_disk) in self
            .entries
            .iter()
            .zip(self.stamps.iter())
            .zip(self.on_disk.iter_mut())
        {
            if *on_disk {
                continue;
            }
            if write_timestamps && !stamp.is_empty() {
                writeln!(file, "{stamp}")?;
            }
            writeln!(file, "{}", encode_history_line(line))?;
            *on_disk = true;
        }
        file.flush()?;
        Ok(())
    }

    /// Reedline `sync`'s merge, transcribed (file_backed.rs:199-287):
    /// read the whole file, fold this store's unwritten tail onto it,
    /// drop the foreign head when the total exceeds capacity (the file
    /// is rewritten to the kept lines), otherwise append the tail.
    /// Afterwards the file holds exactly `entries` and every entry is
    /// flagged on disk. This is the only store operation that reads
    /// the file, and since niubash#773 it runs only where a store is
    /// built from the file (construction, the explicit reload faces):
    /// no per-operation refresh re-reads the file anymore.
    /// niubash#734: `write_timestamps` is `flush`'s arming, threaded
    /// through — the merge's own write legs (the capacity rewrite and
    /// the tail append) stamp exactly the way `flush`'s append leg
    /// does. Construction/reload fold-ins (`load_from_file`) pass
    /// false: they are not write faces, and their bytes stay plain.
    fn merge_from_disk(&mut self, path: &Path, write_timestamps: bool) -> io::Result<()> {
        use std::io::{BufRead, BufReader};

        // The unwritten entries (niubash#773: the unflagged ones, in
        // list order — they need not form a suffix, since read-loaded
        // entries sit among them already flagged).
        let own_entries: Vec<String> = self
            .entries
            .iter()
            .zip(self.on_disk.iter())
            .filter(|(_, on_disk)| !**on_disk)
            .map(|(entry, _)| entry.clone())
            .collect();
        let own_stamps: Vec<String> = self
            .stamps
            .iter()
            .zip(self.on_disk.iter())
            .filter(|(_, on_disk)| !**on_disk)
            .map(|(stamp, _)| stamp.clone())
            .collect();

        // niubash#890: same rule as flush — the merge's write legs
        // create the file, never its parent directories.
        let file = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .read(true)
            .truncate(false)
            .open(path)?;
        // niubash#703: the read face of the stamp channel, mirroring
        // histfile.c read_history_range (lib/readline/histfile.c:424-456):
        // a `#<digit>` line (HIST_TIMESTAMP_START, histfile.c:140) is
        // held as the pending stamp for the next entry line, never
        // loaded as an entry; an entry with no stamp line of its own
        // takes the read time (hist_inittime via add_history), which
        // is what GNU displays for it once HISTTIMEFORMAT is set.
        let mut foreign_entries: VecDeque<String> = VecDeque::new();
        let mut foreign_stamps: VecDeque<String> = VecDeque::new();
        {
            let mut pending_stamp: Option<String> = None;
            for line in BufReader::new(&file).lines() {
                let raw = line?;
                if is_stamp_line(&raw) {
                    pending_stamp = Some(raw);
                    continue;
                }
                foreign_entries.push_back(decode_history_line(&raw));
                foreign_stamps.push_back(pending_stamp.take().unwrap_or_else(now_stamp));
            }
        }
        drop(file);

        let truncate = if foreign_entries.len() + own_entries.len() > self.capacity {
            let drop_count = foreign_entries
                .len()
                .saturating_sub(self.capacity.saturating_sub(own_entries.len()));
            foreign_entries = foreign_entries.split_off(drop_count);
            foreign_stamps = foreign_stamps.split_off(drop_count);
            true
        } else {
            false
        };

        if truncate {
            let mut kept: Vec<String> = foreign_entries.iter().cloned().collect();
            kept.extend(own_entries.iter().cloned());
            if write_timestamps {
                let mut kept_stamps: Vec<String> = foreign_stamps.iter().cloned().collect();
                kept_stamps.extend(own_stamps.iter().cloned());
                write_pairs_staged(path, &kept, &kept_stamps)?;
            } else {
                write_entries_staged(path, &kept)?;
            }
        } else if !own_entries.is_empty() {
            let mut file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)?;
            for (line, stamp) in own_entries.iter().zip(own_stamps.iter()) {
                if write_timestamps && !stamp.is_empty() {
                    writeln!(file, "{stamp}")?;
                }
                writeln!(file, "{}", encode_history_line(line))?;
            }
            file.flush()?;
        }

        foreign_entries.extend(own_entries);
        self.entries = foreign_entries;
        foreign_stamps.extend(own_stamps);
        self.stamps = foreign_stamps;
        // The merge's write legs leave the file holding exactly the
        // list, so every entry is on disk now.
        self.on_disk = self.entries.iter().map(|_| true).collect();
        Ok(())
    }
}

/// A Reedline file history with GNU session semantics (niubash#773).
///
/// The entry store (`HistoryStore`) is host-owned. A session loads
/// the file once at construction and answers every query from its
/// own in-memory list: lines another shell writes to the file
/// mid-session are never merged in on access (the pre-#773 signature
/// gate did exactly that, so one Up press could surface a command
/// another terminal had just typed). Cross-session visibility is
/// explicit only — `history -n`/`-r` — and this session's lines
/// reach the file only at the explicit write faces (`history
/// -a`/`-w`) and at session end, matching bashhist.c (load_history
/// at startup, maybe_append_history at `-a`,
/// maybe_save_shell_history at exit). The type keeps its pre-#773
/// name; "live" now refers to the shared in-session state, not to
/// live file refresh.
///
/// The history file is auxiliary state: a sandboxed restricted token may be
/// able to execute commands while being unable to open, stat, or update the
/// user's profile history file. Every file failure therefore degrades the
/// backing to memory-only with a `log::warn!` diagnostic instead of failing
/// the operation or the shell, mirroring GNU bash's tolerance in
/// `bashhist.c:320 load_history()`.
pub(crate) struct LiveFileBackedHistory {
    capacity: usize,
    /// niubash#773: shared with the twin instance (provider/editor) —
    /// one session has ONE history list, as in GNU, where the builtin
    /// and readline read the same in-memory list. Before #773 the
    /// twins held separate stores over one file and stayed in sync
    /// only through the per-access file refresh this issue removes.
    state: Arc<Mutex<HistoryState>>,
    /// Shared with the provider/editor twin over the same file (niubash#569).
    ledger: Arc<Mutex<SessionLedger>>,
    /// Shared with the provider/editor twin over the same file
    /// (niubash#646): the HIST* settings snapshot the host refreshes.
    settings: Arc<Mutex<HistorySettings>>,
    /// niubash#660: the editor instance (the one reedline records typed
    /// lines into) carries this gate; its record funnel drops a line
    /// while the settings snapshot says the `history` shell option is
    /// off. The provider instance never carries it: `history -s`
    /// reaches the list through the provider's `append`, and GNU adds
    /// `-s` operands even with the option off.
    gate_on_history_option: bool,
}

/// Clamp so the memory-only fallback is always constructible (the
/// file-backed constructor rejects `capacity == usize::MAX`).
fn in_memory_history(capacity: usize) -> HistoryStore {
    HistoryStore::new(capacity.min(usize::MAX - 1))
}

/// Report a history-file I/O failure once per file backing. The message goes
/// through `log::warn!` so `-c`/script stdout and stderr stay byte-stable.
fn warn_io_failure(state: &mut HistoryState, context: &str, error: impl std::fmt::Display) {
    if !state.warned_io_failure {
        state.warned_io_failure = true;
        log::warn!("{context}: {error}");
    }
}

impl LiveFileBackedHistory {
    /// Build the live history. Infallible: a history file that cannot be
    /// opened degrades to an in-memory history (see the struct docs for the
    /// GNU citation). A file that cannot be loaded at all (restricted
    /// token, denied ACL) degrades the same way instead of aborting
    /// shell startup with `os error 5`.
    ///
    /// There is exactly one sharing semantics (niubash#572): every session
    /// refreshes from the shared file, so cross-session lines are visible
    /// to navigation and builtins alike — the retired NIU_HISTORY_MODE
    /// switch and its private-mode capacity split are gone.
    pub(crate) fn with_file(capacity: usize, path: PathBuf) -> Self {
        let base_lines = count_file_lines(&path);
        Self::with_shared_ledger(
            capacity,
            path,
            Arc::new(Mutex::new(SessionLedger::new(base_lines))),
        )
    }

    /// Build the live history over a ledger shared with a twin instance
    /// (niubash#569): in a REPL the provider instance and the editor
    /// history instance are distinct objects over one file, and only a
    /// shared ledger lets -c (provider side) account for lines the editor
    /// side recorded. The base comes from the ledger, not this call.
    pub(crate) fn with_shared_ledger(
        capacity: usize,
        path: PathBuf,
        ledger: Arc<Mutex<SessionLedger>>,
    ) -> Self {
        Self::with_shared_ledger_and_settings(
            capacity,
            path,
            ledger,
            Arc::new(Mutex::new(HistorySettings::default())),
        )
    }

    /// Build the live history over a ledger AND a settings cell shared
    /// with a twin instance (niubash#569/#646): the host installs the
    /// provider with both cells, and the editor twin is built over the
    /// same pair so record-time filters and list stifling agree.
    pub(crate) fn with_shared_ledger_and_settings(
        capacity: usize,
        path: PathBuf,
        ledger: Arc<Mutex<SessionLedger>>,
        settings: Arc<Mutex<HistorySettings>>,
    ) -> Self {
        // On Windows, ensure the history file has accessible ACLs before opening.
        // Codex sandbox and similar environments may create files with restrictive
        // permissions that block read access (os error 5).
        ensure_history_file_accessible(&path);

        let state = match HistoryStore::load_from_file(capacity, &path) {
            Ok(history) => HistoryState {
                history,
                path: Some(path.clone()),
                warned_io_failure: false,
                hidden_prefix: 0,
                applied_view_gen: 0,
                settings: Arc::clone(&settings),
                view_histsize: None,
            },
            Err(error) => {
                // History is auxiliary state. A restricted token may be
                // able to execute in the workspace while being unable to
                // open or update the user's profile history file. Keep the
                // shell usable with an in-memory history in that case.
                let mut state = HistoryState {
                    history: in_memory_history(capacity),
                    path: None,
                    warned_io_failure: true,
                    hidden_prefix: 0,
                    applied_view_gen: 0,
                    settings: Arc::clone(&settings),
                    view_histsize: None,
                };
                warn_io_failure(
                    &mut state,
                    &format!(
                        "history file {} unavailable; using in-memory history",
                        path.display()
                    ),
                    error,
                );
                state
            }
        };
        let this = Self {
            capacity,
            state: Arc::new(Mutex::new(state)),
            ledger,
            settings,
            gate_on_history_option: false,
        };
        // niubash#773: a fresh session's `-n` read position starts at
        // the entry count its startup load consumed (GNU:
        // history_lines_in_file = history_lines_read_from_file,
        // bashhist.c:345). A ledger adopted from a live twin already
        // carries its position and keeps it.
        let loaded = this.loaded_entry_count();
        if let Ok(mut ledger) = this.ledger.lock() {
            if ledger.read_position.is_none() {
                ledger.read_position = Some(loaded);
            }
        }
        this
    }

    /// Build the editor twin over the provider instance's state
    /// (niubash#773): the twin adopts the provider's store wholesale —
    /// no file load of its own — so both instances answer from the
    /// session's one list. The ledger is adopted the same way
    /// (niubash#569); the settings cell rides inside the shared state
    /// and is re-exposed here for the instance-level accessor.
    pub(crate) fn with_shared_state(
        capacity: usize,
        state: Arc<Mutex<HistoryState>>,
        ledger: Arc<Mutex<SessionLedger>>,
    ) -> Self {
        let settings = state
            .lock()
            .map(|state| Arc::clone(&state.settings))
            .unwrap_or_else(|_| Arc::new(Mutex::new(HistorySettings::default())));
        Self {
            capacity,
            state,
            ledger,
            settings,
            gate_on_history_option: false,
        }
    }

    /// The shared session state (niubash#773): the handle the editor
    /// twin is built over, via [`Self::with_shared_state`].
    pub(crate) fn shared_state(&self) -> Arc<Mutex<HistoryState>> {
        Arc::clone(&self.state)
    }

    /// Mark this instance as the editor's recording surface
    /// (niubash#660): its saves are dropped while the `history` shell
    /// option is off. Called by `build_line_editor` on the instance it
    /// hands to reedline; provider instances are never marked.
    pub(crate) fn set_history_option_gate(&mut self) {
        self.gate_on_history_option = true;
    }

    /// The ledger shared with this history's twin instance, if any.
    pub(crate) fn ledger(&self) -> Arc<Mutex<SessionLedger>> {
        Arc::clone(&self.ledger)
    }

    /// The HIST* settings cell shared with this history's twin instance
    /// (niubash#646).
    pub(crate) fn settings(&self) -> Arc<Mutex<HistorySettings>> {
        Arc::clone(&self.settings)
    }

    fn lock(&self) -> Result<MutexGuard<'_, HistoryState>> {
        self.state
            .lock()
            .map_err(|_| ReedlineError::from(history_lock_error()))
    }

    /// Apply the ledger's latest list-view generation to this instance
    /// (niubash#614). The file deliberately keeps a cleared session's
    /// lines until the session-end write (niubash#569), and a twin
    /// instance with its own store still holds those lines at the head
    /// of its raw list — the view filter masks exactly that raw prefix
    /// so the cleared lines stay out of its answers. niubash#773: in
    /// the shared-state wiring the clearing instance empties the one
    /// store itself and zeroes its own prefix (see `clear_memory`);
    /// the hide remains for the separate-store twin. The filter is a
    /// prefix length, not a text set.
    fn sync_view(state: &mut HistoryState, ledger: &Mutex<SessionLedger>) {
        if let Ok(ledger) = ledger.lock() {
            if ledger.view_gen != state.applied_view_gen {
                state.hidden_prefix = ledger.view_hidden_len;
                state.applied_view_gen = ledger.view_gen;
            }
        }
        // niubash#646: the HISTSIZE stifle tracks the settings cell on
        // every query, not just on view generations — GNU reads the
        // variable at the moment of the operation, and the host
        // refreshes the cell at prompt boundaries.
        if let Ok(settings) = state.settings.lock() {
            state.view_histsize = settings.histsize;
        }
    }

    /// The hidden prefix clamped to the reader's current length, plus
    /// that length. If the file shrank below the clear point (a foreign
    /// rewrite), everything currently in the list predates the clear.
    ///
    /// niubash#646: the HISTSIZE stifle folds in here — the view starts
    /// past the LATER of the clear hide and the stifle, so every list
    /// face (search/count/load, the provider's entries) sees the same
    /// last-`HISTSIZE` window GNU's stifled list would show. The raw
    /// list and the file keep everything; only the view is stifled,
    /// which is also what GNU's exit append produces on disk.
    fn view_bounds(state: &HistoryState) -> (usize, usize) {
        let raw_len = state
            .history
            .count(SearchQuery::all_that_contain_rev(String::new()))
            .map(|count| count as usize)
            .unwrap_or(0);
        let stifle = state
            .view_histsize
            .map(|limit| raw_len.saturating_sub(limit))
            .unwrap_or(0);
        (state.hidden_prefix.max(stifle).min(raw_len), raw_len)
    }

    /// Answer a list query from the post-clear view (niubash#614). The
    /// query runs as a full scan through the reader's own filter
    /// machinery — so time and extra-info filters keep the reader's
    /// exact behavior, including its unsupported-feature errors — then
    /// the hidden prefix is dropped, ids are re-based onto the view,
    /// and the original id window and limit are applied in view space
    /// with the reader's own window arithmetic (file_backed.rs: bounds
    /// are exclusive outside, inclusive inside; a non-positive limit
    /// behaves as unbounded, matching its `as usize` wrap).
    fn view_search(
        state: &HistoryState,
        query: SearchQuery,
        not_command_line: Option<&str>,
    ) -> Result<Vec<HistoryItem>> {
        let (hidden, raw_len) = Self::view_bounds(state);
        let view_len = raw_len - hidden;
        let direction = query.direction;
        let (min_id, max_id) = {
            let start = query.start_id.map(|id| id.0);
            let end = query.end_id.map(|id| id.0);
            if let SearchDirection::Backward = direction {
                (end, start)
            } else {
                (start, end)
            }
        };
        let min_id = min_id.map(|id| id + 1).unwrap_or(0);
        let max_id = max_id.map(|id| id - 1).unwrap_or(view_len as i64 - 1);
        let intrinsic_limit = max_id - min_id + 1;
        let limit = match query.limit {
            Some(given) => std::cmp::min(intrinsic_limit, given),
            None => intrinsic_limit,
        };
        let scan = SearchQuery {
            direction,
            start_time: query.start_time,
            end_time: query.end_time,
            start_id: None,
            end_id: None,
            limit: None,
            filter: query.filter,
        };
        let mut items: Vec<HistoryItem> = state
            .history
            .search_filtered(scan, not_command_line)?
            .into_iter()
            .filter_map(|mut item| {
                let raw_id = item.id?.0;
                if raw_id < hidden as i64 {
                    return None;
                }
                item.id = Some(HistoryItemId::new(raw_id - hidden as i64));
                Some(item)
            })
            .collect();
        if max_id < 0 || min_id > view_len as i64 - 1 {
            return Ok(Vec::new());
        }
        items.retain(|item| {
            let id = item.id.map(|id| id.0).unwrap_or(-1);
            id >= min_id && (intrinsic_limit <= 0 || id - min_id < intrinsic_limit)
        });
        let take = if limit < 0 {
            usize::MAX
        } else {
            limit as usize
        };
        items.truncate(take);
        Ok(items)
    }

    /// Reconstruct a query's `not_command_line` exclusion, which the
    /// store cannot read off the query itself (the field is
    /// `pub(crate)` to reedline). reedline's `HistoryCursor` is the
    /// only producer of such queries (cursor.rs `get_search_filter`,
    /// with `skip_dupes` hardcoded on): its shape is closed — limit 1,
    /// `start_id` set to the entry it is currently showing, no end id
    /// and no time bounds — and the excluded value is by construction
    /// that entry's command line, so it can be re-derived from the
    /// store at the same id (view ids re-based by the hidden prefix,
    /// the same shift `History::load` applies). Every other query
    /// shape maps to `None`, which is exactly what every public
    /// `SearchFilter` constructor produces.
    fn cursor_not_command_line(state: &HistoryState, query: &SearchQuery) -> Option<String> {
        if query.limit != Some(1)
            || query.end_id.is_some()
            || query.start_time.is_some()
            || query.end_time.is_some()
        {
            return None;
        }
        let start_id = query.start_id?;
        let (hidden, _) = Self::view_bounds(state);
        state
            .history
            .load(HistoryItemId::new(start_id.0 + hidden as i64))
            .ok()
            .map(|item| item.command_line)
    }

    /// Sync the reader to the file and report whether the file actually
    /// received the entries (niubash#569: the ledger needs this to know
    /// which saved lines are already in the file and which are still
    /// pending). A memory-only session has no file, so it never syncs.
    /// The failure itself is still swallowed: GNU bash never fails a
    /// command because the history file cannot be written — append/exit
    /// writes report nothing (bashhist.c), and only the explicit
    /// `history -w`/`-a` builtins surface I/O errors. Keep the entries in
    /// memory, warn once, and let later reads still see them.
    /// niubash#734: the snapshotted HISTTIMEFORMAT arming bit for the
    /// host-driven write faces (see `HistorySettings`). A poisoned
    /// settings cell fails closed to the plain stream — the
    /// byte-preserving default.
    fn write_timestamps_armed(state: &HistoryState) -> bool {
        state
            .settings
            .lock()
            .map(|settings| settings.histtimeformat_armed)
            .unwrap_or(false)
    }

    fn sync_state(state: &mut HistoryState) -> bool {
        match state.path.clone() {
            Some(path) => match state
                .history
                .flush(&path, Self::write_timestamps_armed(state))
            {
                Ok(()) => true,
                Err(error) => {
                    warn_io_failure(state, "history file sync failed", error);
                    false
                }
            },
            None => false,
        }
    }

    /// The number of entries the in-memory list currently holds.
    pub(crate) fn loaded_entry_count(&self) -> usize {
        self.state
            .lock()
            .map(|state| state.history.entries.len())
            .unwrap_or(0)
    }

    /// niubash#773: load one entry an explicit `history -n` read
    /// delivered from the backing file: flagged on disk (it came
    /// from the file) and given NO ledger pending line — GNU's read
    /// path never makes a line this session's to append
    /// (`history -a` appends `history_lines_this_session` only,
    /// bashhist.c:450-477).
    pub(crate) fn load_from_read(&mut self, entry: String, stamp: Option<String>) -> Result<()> {
        let mut state = self.lock()?;
        state.history.push_loaded(entry, stamp);
        Ok(())
    }

    /// niubash#773: the provider's `history -a` face appended this
    /// session's unwritten entries to the backing file — flip the
    /// store's on-disk bits for exactly that many entries. The list
    /// itself does not change, so nothing is reloaded.
    pub(crate) fn note_backing_appended(&self, count: usize) {
        if count == 0 {
            return;
        }
        if let Ok(mut state) = self.state.lock() {
            state.history.mark_oldest_unwritten_on_disk(count);
        }
    }

    /// niubash#773: the provider's `history -w` face rewrote the
    /// backing file from the list — settle the store's on-disk bits
    /// wholesale, the store-side half of the ledger's `reset` on
    /// that face (see `HistoryStore::mark_all_on_disk`). The list
    /// itself does not change, so nothing is reloaded.
    pub(crate) fn note_backing_rewritten(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.history.mark_all_on_disk();
        }
    }

    /// Replace the whole list with exactly `entries` — the
    /// `HistoryProvider::replace` contract (`history -d`, the interactive
    /// recording veto, and pre_process_line's rewrite of a recorded raw
    /// line to its history expansion).
    ///
    /// This cannot be built from per-entry saves: the store's `save`
    /// (reedline's record filter, transcribed) drops an entry identical
    /// to the one before it ("only saves a value if it's different than the last
    /// value") — editor UX for typed lines, not list semantics. GNU's
    /// history list holds consecutive duplicates, and the expansion
    /// rewrite records a text that is by definition equal to the previous
    /// entry (`!!` expands to it), so a clear-and-save rewrite silently
    /// lost exactly that entry (rubash#1248). Reedline's load path
    /// applies no such filter, so the exact list is staged through a
    /// file and the reader rebuilt from it. A degraded memory-only
    /// session stages through a scratch file in the temp dir and keeps
    /// the rebuilt reader bound to it (the wrapper still reports no
    /// backing file); if even the staging fails there, fall back to the
    /// clear-and-save rewrite rather than failing the caller.
    pub(crate) fn replace_all(&mut self, entries: Vec<String>) -> Result<()> {
        self.replace_all_inner(entries, None)
    }

    fn replace_all_inner(
        &mut self,
        entries: Vec<String>,
        stamps: Option<Vec<String>>,
    ) -> Result<()> {
        let capacity = self.capacity;
        // Clone the ledger handle before taking the state lock (see save).
        let ledger = Arc::clone(&self.ledger);
        let mut state = self.lock()?;
        let state = &mut *state;
        // niubash#703: the pairs the rebuild must preserve — the
        // caller's own pairings for a stamped load, the current
        // list's pairings otherwise (see `HistoryStore::realign_stamps`).
        let keep_pairs: Vec<(String, String)> = match &stamps {
            Some(stamps) => entries
                .iter()
                .cloned()
                .zip(stamps.iter().cloned())
                .collect(),
            None => state.history.pairs(),
        };
        let staged_path = match state.path.clone() {
            Some(path) => path,
            None => std::env::temp_dir()
                .join(format!("niubash-history-stage-{}.tmp", std::process::id())),
        };
        // Reedline's on-disk escaping (file_backed.rs `encode_entry`): an
        // embedded newline is stored as the literal four characters
        // `<\n>`, and the load path decodes it back.
        //
        // niubash#595: stream the staged file instead of building one
        // giant String first — a 100k-entry list used to allocate the
        // whole file twice over (the joined String, then the write).
        // Byte-identical output: each entry's `\n` segments joined by
        // `<\n>`, terminated by `\n` (so `""` writes a bare newline and
        // `"\n"` writes `<\n>\n`, exactly as the old join did).
        let entry_count = entries.len();
        let staged = match &stamps {
            Some(stamps) => write_pairs_staged(&staged_path, &entries, stamps),
            None => write_entries_staged(&staged_path, &entries),
        };
        let rebuilt = staged.and_then(|()| HistoryStore::load_from_file(capacity, &staged_path));
        match rebuilt {
            Ok(history) => {
                state.history = history;
                state.history.realign_stamps(&keep_pairs);
                // niubash#569: the file now holds exactly `entries`, so
                // this session's pending and cleared sets both reset and
                // the base moves to the rewritten file's line count.
                // niubash#614: the reset also ends any clear hide — the
                // rewritten list is the view, in full.
                if let Ok(mut ledger) = ledger.lock() {
                    ledger.reset(entry_count);
                }
                Self::sync_view(state, &ledger);
                Ok(())
            }
            Err(error) => {
                if state.path.is_some() {
                    return Err(ReedlineError::from(error));
                }
                // Memory-only staging failed: history is auxiliary state,
                // so degrade to the clear-and-save rewrite (which cannot
                // hold consecutive duplicates) instead of failing. (The
                // store is memory-only here, so clearing it has no file
                // side effect to reproduce.)
                state.history.clear_entries();
                for entry in entries {
                    let _ = state.history.save(HistoryItem::from_command_line(entry));
                }
                state.history.realign_stamps(&keep_pairs);
                Self::sync_state(state);
                // The rewrite is authoritative here too (niubash#614).
                if let Ok(mut ledger) = ledger.lock() {
                    ledger.note_view_reloaded();
                }
                Self::sync_view(state, &ledger);
                Ok(())
            }
        }
    }

    /// GNU `history -c`: empty the in-memory list WITHOUT touching the
    /// backing file (builtins/history.def:169-176 clears the list
    /// only; the file changes only via `-a`/`-w` or the session-end
    /// write). niubash#773: nothing here writes to the file at all —
    /// the snapshot read below only captures which base lines this
    /// clear retires, for the ledger's session-end removal pass
    /// (niubash#642/#733).
    pub(crate) fn clear_memory(&mut self) -> Result<()> {
        // Clone the ledger handle before taking the state lock (see save).
        let ledger = Arc::clone(&self.ledger);
        let mut state = self.lock()?;
        let state = &mut *state;
        // niubash#614: the raw list length at clear time is the prefix
        // the ledger records for the view hide (see
        // SessionLedger::note_cleared).
        let view_len_at_clear = state
            .history
            .count(SearchQuery::all_that_contain_rev(String::new()))
            .map(|count| count as usize)
            .unwrap_or(0);
        let snapshot = state
            .path
            .as_deref()
            .and_then(|path| std::fs::read(path).ok());
        // niubash#642: the snapshot's decoded lines are what the ledger
        // captures as the cleared base set — the file still holds the
        // base lines mid-session (they leave only at the session-end
        // write), so the snapshot IS the base the clear retires.
        // niubash#733: the snapshot is grouped into entry+stamp units
        // first — the cleared base set is an ENTRY view (a stamp line
        // is the following entry's timestamp, histfile.c:140, never an
        // entry), matching the store's list, which no longer contains
        // stamp lines since niubash#703.
        let snapshot_units: Vec<HistoryFileUnit> = snapshot
            .as_deref()
            .map(|bytes| {
                group_history_file_units(
                    String::from_utf8_lossy(bytes)
                        .lines()
                        .map(|line| line.to_string())
                        .collect(),
                )
            })
            .unwrap_or_default();
        state.history.clear_entries();
        // niubash#569: -c drops this session's pending lines from the
        // session's set. The file is untouched mid-session (the pinned
        // #182 behavior); the session-end write removes exactly these
        // lines from the file instead of truncating it. Committed lines
        // (-a/-w already ran) are not in pending, so they survive.
        // niubash#614: the same call records the view hide, applied to
        // a twin instance with its own store at its next query (this
        // instance's store was just emptied — see the reset below).
        if let Ok(mut ledger) = ledger.lock() {
            // niubash#642 + niubash#733: the base lines this clear
            // retires are the entries of the snapshot units inside the
            // startup base window — the ledger keeps that window in
            // RAW lines, so translate it against the snapshot's units.
            // Lines another shell appended after startup sit past the
            // window and are never this session's to remove.
            let base_window = units_within_raw_prefix(&snapshot_units, ledger.base_lines);
            let cleared_base: Vec<String> = snapshot_units[..base_window]
                .iter()
                .filter_map(|unit| unit.entry.as_deref().map(decode_history_line))
                .collect();
            ledger.note_cleared(view_len_at_clear, cleared_base);
        }
        Self::sync_view(state, &ledger);
        // niubash#773: this store was just emptied, so no cleared
        // prefix remains in it for the hide to mask — zero it back
        // out (the trait `clear` does the same for its store). The
        // ledger's hide value now serves only a twin with its own
        // store (the fallback wiring), whose list still begins with
        // the cleared lines. Without the reset, the stale prefix
        // length would mask every line recorded after the clear
        // (view_bounds clamps it to the new list's length), and the
        // session-end flush would mistake the session for an
        // empty-list one and truncate the file. The
        // refresh-resurrection the hide was built against
        // (niubash#614) cannot occur anymore: nothing reloads the
        // file into this store.
        state.hidden_prefix = 0;
        Ok(())
    }

    /// The file this history is backed by, when it has one.
    pub(crate) fn backing_file(&self) -> Option<PathBuf> {
        self.state.lock().ok().and_then(|state| state.path.clone())
    }

    /// niubash#703: the stamps of the current list view — the same
    /// window `History::search` answers from (post-clear hide,
    /// post-HISTSIZE stifle), so element `i` is the stamp of the
    /// `i`-th entry the provider's `entries()` reports. Lossy like
    /// every history read: a poisoned lock yields the empty vec and
    /// the engine falls back to its own dispatch-time stamp ledger.
    pub(crate) fn view_stamps(&self) -> Vec<String> {
        let ledger = Arc::clone(&self.ledger);
        let Ok(mut state) = self.state.lock() else {
            return Vec::new();
        };
        Self::sync_view(&mut state, &ledger);
        let (hidden, raw_len) = Self::view_bounds(&state);
        state
            .history
            .stamps
            .iter()
            .skip(hidden)
            .take(raw_len.saturating_sub(hidden))
            .cloned()
            .collect()
    }

    /// Move this history's backing file to `new_path` mid-session
    /// (niubash#661: the user assigned `HISTFILE` a new value and the
    /// host's prompt-boundary refresh noticed). GNU reads HISTFILE at
    /// the moment of each operation it governs, so the session stream
    /// follows the live value: lines recorded so far settle into the
    /// old file (niu syncs live — they belong to the period it was the
    /// file of record), and from here on saves and the session-end
    /// write target the new file.
    ///
    /// The switch re-bases the store's on-disk accounting on the new
    /// file by staging the current list view into it — the same
    /// rebuild `replace_all` performs, ledger reset included — which
    /// is what keeps the store's "file prefix == list prefix"
    /// invariant true for the new path: merely repointing `path`
    /// would make the flush fast path append only the tail past the
    /// OLD file's line count and silently skip earlier session lines.
    /// A side effect of staging is that the new file receives the list
    /// at switch time rather than at exit; under niu's live-sync model
    /// the end state is the one GNU's exit write produces. The switch
    /// is atomic on failure: if the new file cannot be staged and
    /// loaded back, the old backing stays in place and the failure is
    /// reported once, like every history I/O failure.
    pub(crate) fn retarget(&mut self, new_path: PathBuf) {
        if self.backing_file().as_deref() == Some(new_path.as_path()) {
            return;
        }
        ensure_history_file_accessible(&new_path);
        let capacity = self.capacity;
        // Clone the ledger handle before taking the state lock (see save).
        let ledger = Arc::clone(&self.ledger);
        // The list the new file must hold: the post-clear view, the
        // same list the provider's `entries()` reports.
        let entries: Vec<String> = self
            .search(SearchQuery::all_that_contain_rev(String::new()))
            .map(|items| {
                items
                    .into_iter()
                    .rev()
                    .map(|item| item.command_line)
                    .collect()
            })
            .unwrap_or_default();
        // niubash#703: the view's stamps ride along so the rebuilt
        // store keeps the pairings (see `HistoryStore::realign_stamps`).
        let keep_pairs: Vec<(String, String)> =
            entries.iter().cloned().zip(self.view_stamps()).collect();
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let state = &mut *state;
        // Settle the unwritten tail into the file of record so far.
        Self::sync_state(state);
        let staged = write_entries_staged(&new_path, &entries)
            .and_then(|()| HistoryStore::load_from_file(capacity, &new_path));
        match staged {
            Ok(history) => {
                state.history = history;
                state.history.realign_stamps(&keep_pairs);
                state.path = Some(new_path);
                // The staged file IS the list now (niubash#614: the
                // reset also ends any clear hide).
                if let Ok(mut ledger) = ledger.lock() {
                    ledger.reset(entries.len());
                }
                Self::sync_view(state, &ledger);
            }
            Err(error) => {
                warn_io_failure(
                    state,
                    &format!(
                        "history file {} could not be adopted; keeping the previous history file",
                        new_path.display()
                    ),
                    error,
                );
            }
        }
    }

    /// Session-end history write: leave the backing file holding exactly
    /// what the session's final in-memory list holds (the file-side
    /// counterpart of bashhist.c exit_shell -> write_history).
    ///
    /// Every provider save already syncs to the file, so the list and the
    /// file can only diverge through GNU `history -c`, which clears the
    /// in-memory list and deliberately leaves the file alone
    /// (builtins/history.def:185 — the bash-it theme `-c && -r` cycle
    /// reloads those lines mid-session, niubash#182). bash still ends the
    /// session by writing the list to HISTFILE, so a list that `-c`
    /// emptied truncates the file at exit; a non-empty final list takes
    /// the `-a` dedupe append instead of a blind overwrite, so lines
    /// another shell appended after our last sync are never rolled back.
    ///
    /// Best-effort like every history-file write: a failure warns once and
    /// never reaches stderr (`-c` one-shot stderr stays byte-stable).
    pub(crate) fn flush_at_session_end(&mut self) {
        flush_history_at_session_end(self.capacity, &self.state, &self.ledger);
    }

    /// Session-end history flush handle (niubash#971): the same write
    /// the funnel runs, as cloned `Arc` state the Windows console-close
    /// path can run off the REPL thread (see `ctrl_c`). The flush only
    /// touches `Arc<Mutex<…>>` state, so it is safe to run from the
    /// console handler thread when the main thread never reaches the
    /// session-end funnel (bounded fallback; see the #971 REPORT §4).
    pub(crate) fn session_end_flush_handle(&self) -> SessionEndFlushHandle {
        SessionEndFlushHandle {
            capacity: self.capacity,
            state: Arc::clone(&self.state),
            ledger: Arc::clone(&self.ledger),
        }
    }

    /// Save one entry without the niubash#646 record filters. Only
    /// file loads use this (read_new_history's fallback): GNU's read
    /// path applies no HISTCONTROL/HISTIGNORE filtering to lines it
    /// loads, exactly like its `-r`/`-n` list semantics.
    /// niubash#703: save without the niubash#646 record filters, for
    /// a line loaded from a timestamped file (`read_new_history`'s
    /// fallback): the file's own `#<epoch>` stamp replaces the
    /// read-time stamp the load assigns, so the entry keeps the
    /// stamp it arrived with.
    pub(crate) fn save_unfiltered_stamped(
        &mut self,
        item: HistoryItem,
        stamp: String,
    ) -> Result<HistoryItem> {
        self.save_entry(item, false, Some(stamp))
    }

    fn save_entry(
        &mut self,
        item: HistoryItem,
        apply_filters: bool,
        stamp_override: Option<String>,
    ) -> Result<HistoryItem> {
        let capacity = self.capacity;
        // Clone the ledger handle before taking the state lock: the lock
        // borrows `self` mutably, so the handle must already be owned.
        let ledger = Arc::clone(&self.ledger);
        let gate_on_history_option = self.gate_on_history_option;
        let mut state = self.lock()?;
        let state = &mut *state;
        let text = item.command_line.clone();
        if text.is_empty() {
            // Reedline drops empty saves, and GNU records no empty lines
            // either — keep that one filter.
            return Ok(item);
        }

        // niubash#646: the GNU record-time filters, in bashhist.c's
        // order — HISTIGNORE (history_should_ignore) is consulted
        // before the HISTCONTROL bits (check_history_control:
        // ignorespace, then ignoredups/erasedups against the previous
        // entry). A filtered line is not an error: the caller gets its
        // item back and the line simply never reaches the list, the
        // file, or the ledger — GNU adds nothing for it either. Every
        // record path funnels through here: typed lines via reedline,
        // and `history -s` via the provider's append (GNU -s goes
        // through check_add_history the same way). Only file loads
        // bypass the filters (save_entry with apply_filters = false,
        // used by read_new_history's fallback), exactly like GNU's
        // read path.
        if apply_filters && gate_on_history_option {
            // niubash#660: GNU records a typed line only while the
            // `history` shell option is on (bashhist.c:
            // remember_on_history gates maybe_add_history, ahead of
            // every HISTCONTROL/HISTIGNORE filter). Only the editor
            // instance carries this gate; the provider instance does
            // not, so `history -s` (provider append) keeps adding
            // while the option is off, exactly as GNU's -s does. A
            // gated line is not an error: it simply never reaches the
            // list, the file, or the ledger.
            let history_enabled = state
                .settings
                .lock()
                .map(|settings| settings.history_enabled)
                .unwrap_or(true);
            if !history_enabled {
                return Ok(item);
            }
        }
        if apply_filters {
            let settings = state
                .settings
                .lock()
                .map(|settings| settings.clone())
                .unwrap_or_default();
            if !settings.histignore.is_empty() || !settings.histcontrol.is_empty() {
                Self::sync_view(state, &ledger);
                let (hidden, _) = Self::view_bounds(state);
                let view_entries: Vec<String> = state
                    .history
                    .search(SearchQuery::all_that_contain_rev(String::new()))
                    .map(|items| {
                        items
                            .into_iter()
                            .rev()
                            .map(|item| item.command_line)
                            .collect::<Vec<String>>()
                    })
                    .unwrap_or_default();
                let view_entries = &view_entries[hidden.min(view_entries.len())..];
                let last_entry = view_entries.last().map(String::as_str);
                if history_should_ignore(&text, last_entry.unwrap_or(""), &settings.histignore) {
                    return Ok(item);
                }
                let control = HistControl::parse(&settings.histcontrol);
                if control.ignore_space && (text.starts_with(' ') || text.starts_with('\t')) {
                    return Ok(item);
                }
                if control.ignore_dups && last_entry == Some(text.as_str()) {
                    return Ok(item);
                }
                if control.erase_dups && view_entries.iter().any(|entry| entry == &text) {
                    // Remove every earlier copy from the raw list and
                    // the file, then fall through to the normal save:
                    // the deduped list's last entry cannot equal the
                    // new text anymore, so the plain save path records
                    // it at the end, where GNU puts it.
                    Self::erase_duplicate_entries(capacity, state, &ledger, &text);
                }
            }
        }
        // niubash#570: the store's save (reedline's record filter) drops
        // an entry identical to the previous one, but GNU history is
        // positional — consecutive duplicates in one session, and the
        // same line typed in two sessions, are all kept (dual-same probe:
        // two sessions typing `echo SAMECMD` must leave two copies in the
        // file). When the new line equals the last one, bypass the
        // filter with a positional push, and the returned item carries
        // the new entry's id (reedline's engine records it as
        // `history_last_run_id`). niubash#773: the push is memory-only —
        // the pre-#773 face appended the line to the file immediately
        // and rebuilt the reader from the reload, an early write GNU
        // never makes (recorded lines reach the file at `history -a`,
        // `-w`, or exit — bashhist.c:450-477, 488-530) and exactly the
        // write that would let another session's `history -n` surface
        // this line while this session is still live.
        let last_is_same = state
            .history
            .search(SearchQuery::last_with_search(
                ruline::SearchFilter::anything(None),
            ))
            .ok()
            .and_then(|mut items| items.pop())
            .is_some_and(|last| last.command_line == text);
        if last_is_same {
            state.history.push_recorded(text.clone());
            // niubash#703: an override stamp replaces the record-time
            // stamp the push assigned, mirroring the plain save path
            // below.
            if let Some(stamp) = &stamp_override {
                if let Some(last) = state.history.stamps.back_mut() {
                    *last = stamp.clone();
                }
            }
            let stamp = state
                .history
                .stamps
                .back()
                .cloned()
                .unwrap_or_else(now_stamp);
            if let Ok(mut ledger) = ledger.lock() {
                ledger.note_saved(text, stamp, false);
            }
            let saved = state
                .history
                .search(SearchQuery::last_with_search(
                    ruline::SearchFilter::anything(None),
                ))
                .ok()
                .and_then(|mut items| items.pop())
                .unwrap_or(item);
            return Ok(saved);
        }
        // niubash#703: capture the stamp of the entry this save
        // recorded (the store's new tail stamp), so the ledger's
        // pending line carries it for the append face. A store-level
        // drop (capacity zero) records nothing; the pending line then
        // takes a fresh stamp, as it did a fresh identity before.
        let entries_before = state.history.entries.len();
        let saved = state.history.save(item);
        let recorded = state.history.entries.len() > entries_before;
        if recorded {
            if let Some(stamp) = &stamp_override {
                if let Some(last) = state.history.stamps.back_mut() {
                    *last = stamp.clone();
                }
            }
        }
        let stamp = if recorded {
            state
                .history
                .stamps
                .back()
                .cloned()
                .unwrap_or_else(now_stamp)
        } else {
            now_stamp()
        };
        // niubash#773: recording never writes the file — the pending
        // line is unsynced until an explicit face (-a/-w, the -r
        // pre-flush, or the session-end write) lands it.
        if let Ok(mut ledger) = ledger.lock() {
            ledger.note_saved(text, stamp, false);
        }
        Ok(saved)
    }

    /// niubash#646, HISTCONTROL=erasedups: remove every earlier entry
    /// equal to `text` from the raw list AND the backing file, before
    /// the new copy is saved at the end.
    ///
    /// GNU erases from the in-memory list only. niu's staging rewrite
    /// also rewrites the file: copies an earlier write face already
    /// landed would otherwise stay on disk and resurrect at the next
    /// session's load, and the rebuild keeps the store's on-disk
    /// accounting exact (afterwards the staged file IS the list). The
    /// rewrite goes through the same staging rebuild `replace_all`
    /// uses, but WITHOUT its ledger reset: pending lines of other
    /// texts stay pending (the staged file holds them verbatim, so the
    /// session-end accounting still matches), erased pending lines
    /// leave the pending set (their file copies are gone), and the
    /// ledger base shrinks by the erased copies that sat inside it.
    /// Copies inside the clear's hidden prefix are cleared lines the
    /// flush would remove anyway; erasing them early just shrinks the
    /// view hide by the same count.
    fn erase_duplicate_entries(
        capacity: usize,
        state: &mut HistoryState,
        ledger: &Arc<Mutex<SessionLedger>>,
        text: &str,
    ) {
        let raw_entries: Vec<String> = state
            .history
            .search(SearchQuery::all_that_contain_rev(String::new()))
            .map(|items| {
                items
                    .into_iter()
                    .rev()
                    .map(|item| item.command_line)
                    .collect::<Vec<String>>()
            })
            .unwrap_or_default();
        if !raw_entries.iter().any(|entry| entry == text) {
            return;
        }
        let (base_lines, hidden_prefix) = match ledger.lock() {
            Ok(ledger) => (ledger.base_lines, state.hidden_prefix),
            Err(_) => (0, state.hidden_prefix),
        };
        let erased_in_prefix = raw_entries
            .iter()
            .take(hidden_prefix.min(raw_entries.len()))
            .filter(|entry| *entry == text)
            .count();
        let kept_in_base = raw_entries
            .iter()
            .take(base_lines.min(raw_entries.len()))
            .filter(|entry| *entry != text)
            .count();
        let kept: Vec<String> = raw_entries
            .into_iter()
            .filter(|entry| entry != text)
            .collect();
        let staged_path = match state.path.clone() {
            Some(path) => path,
            None => std::env::temp_dir()
                .join(format!("niubash-history-stage-{}.tmp", std::process::id())),
        };
        // niubash#703: the kept entries keep their stamps across the
        // staging rebuild (see `HistoryStore::realign_stamps`).
        let keep_pairs = state.history.pairs();
        let staged = write_entries_staged(&staged_path, &kept);
        let rebuilt = staged.and_then(|()| HistoryStore::load_from_file(capacity, &staged_path));
        match rebuilt {
            Ok(history) => {
                state.history = history;
                state.history.realign_stamps(&keep_pairs);
                if let Ok(mut ledger) = ledger.lock() {
                    ledger.pending.retain(|pending| pending.text != text);
                    // niubash#773: the staged file now holds every
                    // kept entry, so the retained pending lines are
                    // on disk.
                    ledger.mark_all_synced();
                    ledger.base_lines = kept_in_base;
                    if erased_in_prefix > 0 {
                        ledger.note_view_prefix_shrank(erased_in_prefix);
                    }
                }
                if erased_in_prefix > 0 {
                    state.hidden_prefix = state.hidden_prefix.saturating_sub(erased_in_prefix);
                }
                Self::sync_view(state, ledger);
            }
            Err(error) => {
                // History is auxiliary state: a failed erase leaves
                // the duplicates in place (the pre-#646 behavior for
                // this line) instead of failing the save.
                warn_io_failure(state, "history erasedups rewrite failed", error);
            }
        }
    }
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
    let file = std::fs::File::create(path)?;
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
    writer.flush()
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

/// Remove `cleared` lines from raw (still-encoded) file lines as a
/// subsequence starting at `start`: for each cleared line in order, drop
/// its first occurrence at or after the previous drop. Lines before
/// `start` predate the session and are never its own; a cleared line with
/// no occurrence left is simply gone already. Multiplicity is honored:
/// clearing the same line twice removes two occurrences.
/// niubash#733: one entry of the raw history file as the session-end
/// reconcile sees it: the entry's raw line plus the `#<epoch>` stamp
/// lines preceding it. The reader consumes a stamp line as the
/// FOLLOWING entry's timestamp (histfile.c:140 HIST_TIMESTAMP_START;
/// see `is_stamp_line`), so in the raw file a stamp and its entry are
/// one unit: the reconcile must never remove or truncate one without
/// the other — an orphaned stamp re-pairs with the next surviving
/// entry at the next load. Stamp lines with no following entry (a
/// dangling tail a foreign writer left) form a unit with no entry:
/// cleared text never matches it, and HISTFILESIZE never counts it.
struct HistoryFileUnit {
    /// The stamp lines preceding the entry, in file order.
    stamps: Vec<String>,
    /// The entry's raw (encoded) line, when one follows the stamps.
    entry: Option<String>,
}

impl HistoryFileUnit {
    /// Raw file lines this unit occupies.
    fn raw_len(&self) -> usize {
        self.stamps.len() + usize::from(self.entry.is_some())
    }

    /// The unit's raw lines, in file order.
    fn into_lines(self) -> impl Iterator<Item = String> {
        self.stamps.into_iter().chain(self.entry)
    }
}

/// niubash#733: group raw history-file lines into entry+stamp units.
/// The grouping partitions the input exactly — flattening the units
/// reproduces the original line sequence — so on a file without
/// stamp lines every unit is a single entry line and the reconcile
/// behaves exactly as the raw-line model did.
fn group_history_file_units(lines: Vec<String>) -> Vec<HistoryFileUnit> {
    let mut units = Vec::new();
    let mut stamps: Vec<String> = Vec::new();
    for line in lines {
        if is_stamp_line(&line) {
            stamps.push(line);
        } else {
            units.push(HistoryFileUnit {
                stamps: std::mem::take(&mut stamps),
                entry: Some(line),
            });
        }
    }
    if !stamps.is_empty() {
        units.push(HistoryFileUnit {
            stamps,
            entry: None,
        });
    }
    units
}

/// niubash#733: how many units sit completely inside the first
/// `raw_lines` raw lines — the unit coordinate of a raw-line boundary
/// (the session ledger keeps its base window in raw lines,
/// `SessionLedger::base_lines`; the reconcile translates it against
/// the actual file it is about to rewrite).
fn units_within_raw_prefix(units: &[HistoryFileUnit], raw_lines: usize) -> usize {
    let mut covered = 0usize;
    let mut count = 0usize;
    for unit in units {
        if covered + unit.raw_len() > raw_lines {
            break;
        }
        covered += unit.raw_len();
        count += 1;
    }
    count
}

/// niubash#733: cleared-line removal on entry+stamp units — the
/// forward-subsequence match runs on entry lines (encoded, exactly
/// as the raw-line model matched them), and a matched unit leaves
/// with all its stamp lines.
fn remove_cleared_units(
    units: Vec<HistoryFileUnit>,
    cleared: &[String],
    start: usize,
) -> Vec<HistoryFileUnit> {
    let encoded: Vec<String> = cleared.iter().map(|c| encode_history_line(c)).collect();
    let mut out = Vec::with_capacity(units.len());
    let mut next = 0usize;
    for (index, unit) in units.into_iter().enumerate() {
        if index >= start
            && next < encoded.len()
            && unit.entry.as_deref() == Some(encoded[next].as_str())
        {
            next += 1;
        } else {
            out.push(unit);
        }
    }
    out
}

/// The HISTCONTROL bits the record path consults (niubash#646),
/// mirroring bashhist.c check_history_control: values are
/// colon-separated tokens; `ignoreboth` is ignorespace + ignoredups;
/// unknown tokens are ignored, as are the values when the variable is
/// unset or empty.
#[derive(Clone, Copy, Default)]
struct HistControl {
    ignore_space: bool,
    ignore_dups: bool,
    erase_dups: bool,
}

impl HistControl {
    fn parse(value: &str) -> Self {
        let mut control = Self::default();
        for token in value.split(':') {
            match token {
                "ignorespace" => control.ignore_space = true,
                "ignoredups" => control.ignore_dups = true,
                "ignoreboth" => {
                    control.ignore_space = true;
                    control.ignore_dups = true;
                }
                "erasedups" => control.erase_dups = true,
                _ => {}
            }
        }
        control
    }
}

/// Mirror of bashhist.c history_should_ignore (niubash#646): the
/// colon-separated HISTIGNORE patterns are trimmed, empty ones are
/// skipped, `&` anywhere in a pattern is replaced by the previous
/// history entry's text, and the (substituted) pattern must match the
/// WHOLE line as a shell glob. The engine's own copy of this function
/// (rubash history.rs) is private to the engine's session list, so the
/// host carries the same semantics for the REPL record path.
fn history_should_ignore(line: &str, last_entry: &str, histignore: &str) -> bool {
    if histignore.is_empty() {
        return false;
    }
    for raw in histignore.split(':') {
        let pattern = raw.trim();
        if pattern.is_empty() {
            continue;
        }
        let substituted = pattern.replace('&', last_entry);
        let pattern_chars: Vec<char> = substituted.chars().collect();
        let line_chars: Vec<char> = line.chars().collect();
        if glob_full_match(&pattern_chars, &line_chars) {
            return true;
        }
    }
    false
}

/// Whole-string shell glob match (`*`, `?`, `[...]` classes with
/// ranges and `^`/`!` negation, `\` quoting the next character) — the
/// fnmatch semantics HISTIGNORE patterns use, without fnmatch's
/// pathname/period flags (bashhist.c passes 0 flags beyond the
/// extended-glob toggle, and history lines are not pathnames).
fn glob_full_match(pattern: &[char], text: &[char]) -> bool {
    glob_match_at(pattern, 0, text, 0)
}

fn glob_match_at(pattern: &[char], mut pi: usize, text: &[char], mut ti: usize) -> bool {
    while pi < pattern.len() {
        match pattern[pi] {
            '*' => {
                let mut star_end = pi;
                while star_end < pattern.len() && pattern[star_end] == '*' {
                    star_end += 1;
                }
                if star_end == pattern.len() {
                    return true;
                }
                for skip in ti..=text.len() {
                    if glob_match_at(pattern, star_end, text, skip) {
                        return true;
                    }
                }
                return false;
            }
            '?' => {
                if ti >= text.len() {
                    return false;
                }
                pi += 1;
                ti += 1;
            }
            '[' => {
                if ti >= text.len() {
                    return false;
                }
                match glob_class_match(pattern, pi, text[ti]) {
                    Some((true, next)) => {
                        pi = next;
                        ti += 1;
                    }
                    Some((false, _)) => return false,
                    None => {
                        // No closing bracket: a literal '['.
                        if text[ti] != '[' {
                            return false;
                        }
                        pi += 1;
                        ti += 1;
                    }
                }
            }
            '\\' if pi + 1 < pattern.len() => {
                if ti >= text.len() || text[ti] != pattern[pi + 1] {
                    return false;
                }
                pi += 2;
                ti += 1;
            }
            literal => {
                if ti >= text.len() || text[ti] != literal {
                    return false;
                }
                pi += 1;
                ti += 1;
            }
        }
    }
    ti == text.len()
}

fn next_class_char(pattern: &[char], index: usize) -> Option<(char, usize)> {
    let ch = *pattern.get(index)?;
    if ch == '\\' {
        pattern.get(index + 1).map(|&escaped| (escaped, index + 2))
    } else {
        Some((ch, index + 1))
    }
}

/// Match one character against a `[...]` class starting at
/// `pattern[start]`. Returns `(matched, index just past ']'`), or
/// `None` when the class is unterminated (the `[` is literal then).
fn glob_class_match(pattern: &[char], start: usize, c: char) -> Option<(bool, usize)> {
    let mut i = start + 1;
    let negated = i < pattern.len() && (pattern[i] == '^' || pattern[i] == '!');
    if negated {
        i += 1;
    }
    let mut matched = false;
    let mut first = true;
    while i < pattern.len() && (pattern[i] != ']' || first) {
        first = false;
        let (lo, after_lo) = next_class_char(pattern, i)?;
        if after_lo + 1 < pattern.len() && pattern[after_lo] == '-' && pattern[after_lo + 1] != ']'
        {
            let (hi, after_hi) = next_class_char(pattern, after_lo + 1)?;
            if lo <= c && c <= hi {
                matched = true;
            }
            i = after_hi;
        } else {
            if lo == c {
                matched = true;
            }
            i = after_lo;
        }
    }
    if i >= pattern.len() {
        return None;
    }
    Some((matched != negated, i + 1))
}

/// One line this session saved, plus whether it reached the backing file.
struct PendingLine {
    text: String,
    /// niubash#703: the entry's `#<epoch>` stamp, captured from the
    /// store at save time so the append face can write the stamp
    /// line ahead of the entry (histfile.c history_append: a stamped
    /// entry is two file lines).
    stamp: String,
    synced: bool,
}

/// A session's own history bookkeeping, shared between the provider
/// instance (which runs -a/-c/-w/-r and the session-end write) and the
/// editor history instance (which records typed lines). The two instances
/// are distinct objects over one file, so the ledger — not either
/// instance's memory — is what makes -c and the session-end write agree
/// about which lines this session owns.
///
/// GNU model this implements (bashhist.c): a session's typed lines are
/// "pending" until an explicit -a/-w commits them; `history -c` drops the
/// pending set, and the session-end write must not contain lines that
/// were pending at clear time. A write face can land a pending line
/// mid-session, so -c's file effect is deferred to the session-end
/// write, which removes exactly the cleared lines that reached the
/// file instead of truncating it (niubash#773: lines never written
/// need no removal — the reconcile reads the file as it stands).
pub(crate) struct SessionLedger {
    pending: Vec<PendingLine>,
    cleared: Vec<String>,
    /// niubash#642: base lines — already in the file when this session
    /// started — that a `history -c` in this session cleared, as plain
    /// entry texts. `cleared` alone cannot cover them: they were never
    /// this session's pending lines, so without this set the
    /// session-end write left them in the file and the next session
    /// loaded lines the user had cleared ("already cleared lines come
    /// back"). GNU's exit write leaves them too (bashhist.c
    /// maybe_save_shell_history only appends session lines); #642 rules
    /// the stronger contract for niubash — what the user cleared stays
    /// cleared. Removal at flush time is confined to the file's first
    /// `base_lines` lines, the window the base occupied at startup, so
    /// a foreign line appended later is never mistaken for a base line
    /// even when it shares the cleared text.
    ///
    /// Replaced wholesale on every clear (a later clear's file snapshot
    /// is the authority; the file does not change mid-session, so the
    /// base window it captures is the same one). Dropped by an explicit
    /// re-read (the lines are loaded back into the list on purpose) and
    /// by an authoritative rewrite, and consumed once the flush has
    /// applied it.
    cleared_base: Vec<String>,
    base_lines: usize,
    /// niubash#614: generation counter for the session's list view.
    /// `-c` bumps it and records how many raw entries the clear hides
    /// (`view_hidden_len`); an explicit re-read (`-r`/`-n`) or an
    /// authoritative rewrite bumps it back to a zero hide. Each history
    /// instance applies the latest generation to its own reader before
    /// answering list queries, so lines this session cleared stay out
    /// of the in-session list even though they remain in the file until
    /// the session-end write removes them.
    view_gen: u64,
    view_hidden_len: usize,
    /// niubash#773: how many entries of the backing file this session
    /// has consumed by reading — GNU's `history_lines_in_file`
    /// (bashhist.c:345), in ENTRY units (a stamp line belongs to its
    /// entry's unit, niubash#733, never a line of its own).
    /// `history -n` delivers the file's entries past this position
    /// and settles it to the file's entry total
    /// (read_history_range, histfile.c:267); `-a` advances it by the
    /// appended count (bashhist.c:476-477); `reset` re-bases it.
    /// `None` until a backing store has been loaded over this ledger.
    read_position: Option<usize>,
}

impl SessionLedger {
    fn new(base_lines: usize) -> Self {
        Self {
            pending: Vec::new(),
            cleared: Vec::new(),
            cleared_base: Vec::new(),
            base_lines,
            view_gen: 0,
            view_hidden_len: 0,
            read_position: None,
        }
    }

    fn note_saved(&mut self, text: String, stamp: String, synced: bool) {
        self.pending.push(PendingLine {
            text,
            stamp,
            synced,
        });
    }

    /// Commit pending lines (-a/-w): they are part of the file now, so a
    /// later -c must not remove them.
    fn commit(&mut self) {
        self.pending.clear();
    }

    /// niubash#773: every pending line is now in the backing file —
    /// an explicit face flushed the store wholesale (the `-r`
    /// pre-flush in `reload_from_file`, the erasedups staging
    /// rewrite). A later `-a` must not append them again.
    fn mark_all_synced(&mut self) {
        for line in &mut self.pending {
            line.synced = true;
        }
    }

    /// niubash#773: an append face landed `count` lines in a file —
    /// GNU advances `history_lines_in_file` by the appended count on
    /// both the backing and the foreign face (bashhist.c:476-477;
    /// the counter pair does not distinguish files).
    fn note_appended(&mut self, count: usize) {
        if let Some(position) = &mut self.read_position {
            *position += count;
        }
    }

    /// -c: pending lines leave the session's set and await removal from
    /// the file at session end. Committed lines are untouched.
    ///
    /// niubash#614: the clear also hides the whole in-memory list from
    /// this session's list view until an explicit re-read — GNU -c
    /// empties the list, seeds included. `view_len` is the raw entry
    /// count at clear time. For a twin instance with its own store,
    /// whose raw list still begins with the cleared lines, that count
    /// is the prefix length to mask; lines it records afterwards land
    /// past the prefix and stay visible. (In the shared-state wiring
    /// the clearing instance empties the one store outright — see
    /// `clear_memory`, niubash#773.)
    fn note_cleared(&mut self, view_len: usize, cleared_base: Vec<String>) {
        self.cleared.extend(self.pending.drain(..).map(|p| p.text));
        // niubash#642: the base lines this clear retires are the
        // caller-computed base window (see `clear_memory`): the file
        // snapshot's entries inside the window the base occupied at
        // startup, in entry units (niubash#733 — stamp lines are not
        // entries and never enter the set). Lines another shell
        // appended after startup sit past the window and are never
        // this session's to remove. Replace, don't extend: appends
        // since any earlier clear land past the base window, so a
        // later clear's snapshot captures the same base window again
        // (extending would double-count a text and could eat a
        // foreign same-text line at flush time).
        self.cleared_base = cleared_base;
        self.view_hidden_len = view_len;
        self.view_gen += 1;
    }

    /// niubash#646 (erasedups): `removed` entries were physically
    /// removed from the raw list's hidden prefix (they were cleared
    /// lines the erase rewrote out of the file early), so the view
    /// hide shrinks by that many instead of masking live entries.
    fn note_view_prefix_shrank(&mut self, removed: usize) {
        self.view_hidden_len = self.view_hidden_len.saturating_sub(removed);
    }

    /// An explicit re-read (`history -r`/`-n`) loads file lines back
    /// into the list on purpose — the bash-it `-c && -r` cycle depends
    /// on it (niubash#182) — so the clear's view hide ends here.
    fn note_view_reloaded(&mut self) {
        self.view_hidden_len = 0;
        // niubash#642: the re-read loads the cleared base lines back
        // into the list on purpose (the bash-it `-a && -c && -r`
        // fixed point depends on it), so the session-end write must
        // not remove them after all.
        self.cleared_base.clear();
        self.view_gen += 1;
    }

    /// Authoritative rewrite (-w to the backing file, replace): the file
    /// now holds exactly what memory holds, so both sets reset and the
    /// base moves to the rewritten file's line count.
    fn reset(&mut self, base_lines: usize) {
        self.pending.clear();
        self.cleared.clear();
        self.cleared_base.clear();
        self.base_lines = base_lines;
        // The rewritten file's entries are exactly the list's, and
        // the list is what this session has read (niubash#773).
        self.read_position = Some(base_lines);
        // The rewritten file IS the list now; a stale clear hide would
        // mask its first entries (niubash#614).
        self.view_hidden_len = 0;
        self.view_gen += 1;
    }

    /// Settle at session end: pending lines are committed when their file
    /// write succeeded; when it failed, the unsynced ones stay pending for
    /// a later explicit flush. Cleared lines are consumed when their
    /// removal succeeded.
    fn settle(&mut self, appended_ok: bool, removed_ok: bool, base_lines: usize) {
        if appended_ok {
            self.pending.clear();
        } else {
            self.pending.retain(|p| !p.synced);
        }
        if removed_ok {
            self.cleared.clear();
            self.cleared_base.clear();
        }
        self.base_lines = base_lines;
    }
}

/// niubash#971: the session-end history flush as a handle the
/// Windows console-close path can run off the REPL thread (see
/// `ctrl_c`). The flush only touches `Arc<Mutex<...>>` state, so
/// it is safe to run from the console handler thread when the main
/// thread never reaches the session-end funnel (bounded fallback;
/// see the #971 REPORT section 4).
///
/// Off Windows the handle is constructed and passed to the no-op
/// registration stub but never flushed (there is no console handler),
/// so the fields and `flush` are dead there by design.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct SessionEndFlushHandle {
    capacity: usize,
    state: Arc<Mutex<HistoryState>>,
    ledger: Arc<Mutex<SessionLedger>>,
}

impl SessionEndFlushHandle {
    /// Run the session-end flush: the identical write
    /// [`LiveFileBackedHistory::flush_at_session_end`] performs.
    /// Best-effort like every history-file write: never fails,
    /// never reaches stderr. A second flush after the first is a
    /// no-op (the unsynced set is empty, the cleared sets are
    /// empty, and a non-empty list is never truncated), so a
    /// handler-thread fallback racing the main thread funnel flush
    /// is harmless.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn flush(&self) {
        flush_history_at_session_end(self.capacity, &self.state, &self.ledger);
    }
}

/// The session-end history flush, factored out of
/// [`LiveFileBackedHistory::flush_at_session_end`] so the
/// console-close fallback (niubash#971) can run the identical write
/// from the handler thread against cloned `Arc` state. Takes only
/// what the write needs: the list capacity and the shared
/// state/ledger cells.
fn flush_history_at_session_end(
    capacity: usize,
    state: &Arc<Mutex<HistoryState>>,
    ledger: &Arc<Mutex<SessionLedger>>,
) {
    // Clone the ledger handle before taking the state lock (see save).
    let ledger = Arc::clone(ledger);
    let Ok(mut state) = state.lock() else {
        return;
    };
    let state = &mut *state;
    let Some(path) = state.path.clone() else {
        // Degraded memory-only session: no backing file to reconcile,
        // and none must be created.
        return;
    };
    // niubash#773: the list below is this session's own — it is NOT
    // re-read from the file here. The reconcile further down reads
    // the file directly for its removal and truncation passes, so
    // lines another shell appended survive without ever entering
    // this session's list.
    let entries: Vec<String> = match state
        .history
        .search(SearchQuery::all_that_contain_rev(String::new()))
    {
        Ok(items) => items
            .into_iter()
            .rev()
            .map(|item| item.command_line)
            .collect(),
        Err(error) => {
            warn_io_failure(state, "history list read at session end failed", error);
            return;
        }
    };
    // Snapshot the ledger without holding its lock across file I/O.
    let (unsynced, cleared, cleared_base, base_lines) = match ledger.lock() {
        Ok(ledger) => (
            ledger
                .pending
                .iter()
                .filter(|p| !p.synced)
                .map(|p| p.text.clone())
                .collect::<Vec<String>>(),
            ledger.cleared.clone(),
            ledger.cleared_base.clone(),
            ledger.base_lines,
        ),
        Err(_) => (Vec::new(), Vec::new(), Vec::new(), 0),
    };
    // niubash#646: the session-end write consults the final
    // histappend/HISTFILESIZE values — the host refreshed the
    // settings cell once more after the EXIT trap ran, so values
    // the trap itself set are the ones that govern the write.
    // niubash#734: the HISTTIMEFORMAT arming bit rides the same
    // final snapshot and governs step (a)'s write shape.
    let (histappend, histfilesize, histtimeformat_armed) = state
        .settings
        .lock()
        .map(|settings| {
            (
                settings.histappend,
                settings.histfilesize,
                settings.histtimeformat_armed,
            )
        })
        .unwrap_or((false, None, false));
    if entries.is_empty() && cleared.is_empty() && cleared_base.is_empty() {
        // Only an existing file needs truncating; a session without
        // history must not create an empty one. (Pinned by
        // session_end_write_carries_a_cleared_list_to_the_file: a
        // cleared list with nothing pending truncates, exactly as
        // before.) When either cleared set is non-empty the file
        // is reconciled by removal below instead — truncating
        // would delete seeds and foreign lines, which
        // session_end_write_never_rolls_back_foreign_file_lines
        // forbids.
        if !path.exists() {
            return;
        }
        if let Err(error) = std::fs::write(&path, "") {
            warn_io_failure(state, "history file truncate at session end failed", error);
            return;
        }
        if let Ok(mut ledger) = ledger.lock() {
            ledger.reset(0);
        }
        return;
    }
    // niubash#569: reconcile the file with this session's ledger.
    // (a) Append the session's unwritten entries (niubash#773:
    // recording never wrote them, so in the common case this is
    // the session's only write; it is also the read-only-recovery
    // leg — a save that succeeded in memory while the file was
    // unwritable lands here when the file is writable again).
    // Write them THROUGH the store, not by raw appends: the
    // store's unwritten entries (their unset on-disk flags) are
    // exactly those lines, and its flush advances that accounting
    // as it writes them, so no later write can place the same
    // lines a second time — the duplication
    // session_end_write_appends_missing_entries_without_duplicates
    // catches where the read-only leg behaves (Windows CI; the
    // local uid-0 artifact masks the leg and hides this one).
    let mut appended_ok = unsynced.is_empty();
    let mut file_changed = false;
    if !unsynced.is_empty() {
        match state.history.flush(&path, histtimeformat_armed) {
            Ok(()) => {
                appended_ok = true;
                file_changed = true;
            }
            Err(error) => {
                warn_io_failure(state, "history file append at session end failed", error);
            }
        }
    }
    // (b) Remove exactly the lines this session cleared. The
    // session's own lines (`cleared`) go as a forward subsequence
    // from the ledger base: lines before the base predate the
    // session, and lines committed by -a/-w left the pending set
    // before -c, so both survive. The base lines the session
    // cleared (`cleared_base`, niubash#642) go as a second pass
    // confined to the base window — the file's first `base_lines`
    // lines, where the base sat at startup; the first pass removes
    // nothing before the base, so the window is intact — and a
    // foreign line appended later is never eaten, even when it
    // shares the cleared text.
    //
    // With histappend on, GNU's exit write takes the append branch
    // (bashhist.c maybe_save_shell_history + force_append_history)
    // and `history -c` has already zeroed the session-line counter
    // (bash_clear_history): only post-clear lines are appended and
    // the base lines stay. An earlier write face (`-a`/`-w`, an
    // erasedups rewrite) may have written the cleared own lines to
    // the file mid-session, so the first pass still runs in append
    // mode — it is what makes the end state match GNU's (the
    // niubash#569 grid: seeds plus post-clear lines).
    // Only the base pass is append-mode-exempt: removing cleared
    // base lines is #642's stronger-than-GNU contract, and it
    // belongs to the overwrite-flavored default mode.
    let mut removed_ok = cleared.is_empty() && (histappend || cleared_base.is_empty());
    if !removed_ok {
        // niubash#622: the reconcile's removal pass reads the raw
        // file; tallied as a reconcile read (see the accounting
        // block at the top of this file).
        let read_started = std::time::Instant::now();
        let contents = std::fs::read_to_string(&path);
        note_history_reconcile_read(&path, read_started.elapsed());
        match contents {
            Ok(contents) => {
                let file_lines: Vec<String> = contents.lines().map(|l| l.to_string()).collect();
                let total = file_lines.len();
                // niubash#733: removal runs on entry+stamp units,
                // not raw lines — a `#<epoch>` line is the
                // FOLLOWING entry's timestamp (histfile.c:140
                // HIST_TIMESTAMP_START), so removing an entry by
                // raw text alone would orphan its stamp onto the
                // next surviving entry. The ledger's base stays a
                // raw line count; translate its boundary into unit
                // coordinates on this file (the first pass removes
                // nothing before the base, so the boundary is the
                // same for the second pass's window).
                let units = group_history_file_units(file_lines);
                let base_units = units_within_raw_prefix(&units, base_lines);
                let mut kept = units;
                if !cleared.is_empty() {
                    kept = remove_cleared_units(kept, &cleared, base_units);
                }
                if !histappend && !cleared_base.is_empty() {
                    let window = base_units.min(kept.len());
                    let tail: Vec<HistoryFileUnit> = kept.drain(window..).collect();
                    let mut prefix = remove_cleared_units(kept, &cleared_base, 0);
                    prefix.extend(tail);
                    kept = prefix;
                }
                let kept_lines: Vec<String> = kept
                    .into_iter()
                    .flat_map(HistoryFileUnit::into_lines)
                    .collect();
                let removed = total - kept_lines.len();
                if removed > 0 {
                    let rewritten = if kept_lines.is_empty() {
                        String::new()
                    } else {
                        kept_lines.join("\n") + "\n"
                    };
                    match std::fs::write(&path, rewritten) {
                        Ok(()) => {
                            removed_ok = true;
                            file_changed = true;
                        }
                        Err(error) => {
                            warn_io_failure(
                                state,
                                "history file clear at session end failed",
                                error,
                            );
                        }
                    }
                } else {
                    // Nothing to remove: the cleared lines are already
                    // gone (another session rewrote the file, or -w
                    // already truncated it). Nothing to reconcile.
                    removed_ok = true;
                }
            }
            Err(error) => {
                warn_io_failure(state, "history file read at session end failed", error);
            }
        }
    }
    // (c) niubash#646: HISTFILESIZE truncates the file to its last
    // lines once the write settles — bashhist.c's
    // maybe_save_shell_history ends with sv_histsize(
    // "HISTFILESIZE"), and histfile.c applies it to the file tail.
    if let Some(limit) = histfilesize {
        // niubash#622: the truncation pass reads the raw file
        // (GNU's history_truncate_file reads it too, histfile.c);
        // tallied as a reconcile read.
        let read_started = std::time::Instant::now();
        let contents = std::fs::read_to_string(&path);
        note_history_reconcile_read(&path, read_started.elapsed());
        match contents {
            Ok(contents) => {
                let file_lines: Vec<String> = contents.lines().map(|l| l.to_string()).collect();
                // niubash#733: HISTFILESIZE counts ENTRIES, not raw
                // lines — GNU's history_truncate_file decrements
                // its counter only at a newline whose next line
                // does not start a timestamp (histfile.c:636) and
                // starts the kept tail at the first kept entry's
                // stamp line (histfile.c:651). Group into
                // entry+stamp units and keep the last `limit`
                // entry-carrying units, whole.
                let units = group_history_file_units(file_lines);
                let entries = units.iter().filter(|unit| unit.entry.is_some()).count();
                if entries > limit {
                    let mut to_skip = entries - limit;
                    let mut cut = units.len();
                    for (index, unit) in units.iter().enumerate() {
                        if unit.entry.is_none() {
                            continue;
                        }
                        if to_skip == 0 {
                            cut = index;
                            break;
                        }
                        to_skip -= 1;
                    }
                    let kept_lines: Vec<String> = units
                        .into_iter()
                        .skip(cut)
                        .flat_map(HistoryFileUnit::into_lines)
                        .collect();
                    let rewritten = if kept_lines.is_empty() {
                        String::new()
                    } else {
                        kept_lines.join("\n") + "\n"
                    };
                    match std::fs::write(&path, rewritten) {
                        Ok(()) => {
                            file_changed = true;
                        }
                        Err(error) => {
                            warn_io_failure(
                                state,
                                "history file size truncation at session end failed",
                                error,
                            );
                        }
                    }
                }
            }
            Err(error) => {
                warn_io_failure(
                    state,
                    "history file read for size truncation at session end failed",
                    error,
                );
            }
        }
    }
    if file_changed {
        // Rebuild the reader from the reconciled file so its
        // in-memory list matches the file (step (b) may have removed
        // lines the reader still holds). The rebuilt store's
        // on-disk accounting covers its whole list — step (a)
        // flushed it, or there was nothing pending — so no later
        // write can re-place those lines. The rebuild cannot
        // resurrect cleared lines — they are already gone from the
        // file — and seeds reappearing in memory are committed file
        // lines, harmless at session end.
        if let Ok(history) = HistoryStore::load_from_file(capacity, &path) {
            state.history = history;
        }
    }
    if let Ok(mut ledger) = ledger.lock() {
        ledger.settle(appended_ok, removed_ok, count_file_lines(&path));
    };
}

impl History for LiveFileBackedHistory {
    fn save(&mut self, item: HistoryItem) -> Result<HistoryItem> {
        self.save_entry(item, true, None)
    }
    fn load(&self, id: HistoryItemId) -> Result<HistoryItem> {
        let mut state = self.lock()?;
        Self::sync_view(&mut state, &self.ledger);
        let (hidden, _) = Self::view_bounds(&state);
        if hidden == 0 {
            return state.history.load(id);
        }
        // niubash#614: view ids are raw ids shifted by the hidden
        // prefix. The view is a suffix of the raw list, so an id
        // outside the view is outside the raw list too and the
        // reader's own "Item does not exist" error stands.
        let mut item = state
            .history
            .load(HistoryItemId::new(id.0 + hidden as i64))?;
        item.id = Some(id);
        Ok(item)
    }

    fn count(&self, query: SearchQuery) -> Result<i64> {
        let mut state = self.lock()?;
        Self::sync_view(&mut state, &self.ledger);
        let (hidden, _) = Self::view_bounds(&state);
        if hidden == 0 {
            return state.history.count(query);
        }
        Ok(Self::view_search(&state, query, None)?.len() as i64)
    }

    fn search(&self, query: SearchQuery) -> Result<Vec<HistoryItem>> {
        let mut state = self.lock()?;
        Self::sync_view(&mut state, &self.ledger);
        let (hidden, _) = Self::view_bounds(&state);
        let not_command_line = Self::cursor_not_command_line(&state, &query);
        if hidden == 0 {
            return state
                .history
                .search_filtered(query, not_command_line.as_deref());
        }
        Self::view_search(&state, query, not_command_line.as_deref())
    }

    fn update(
        &mut self,
        id: HistoryItemId,
        updater: &dyn Fn(HistoryItem) -> HistoryItem,
    ) -> Result<()> {
        let mut state = self.lock()?;
        let state = &mut *state;
        // The store keeps reedline's answer verbatim: file-backed
        // histories do not support update.
        let _ = (id, updater);
        state.history.update()
    }

    fn clear(&mut self) -> Result<()> {
        let mut state = self.lock()?;
        let state = &mut *state;
        // Reedline's clear emptied the list AND removed the backing
        // file; the store only owns the list, so the removal is spelled
        // out here, in the same order (entries first, then the file).
        state.history.clear_entries();
        if let Some(path) = state.path.clone() {
            std::fs::remove_file(path)?;
        }
        // The reader is empty now; a stale view hide must not mask
        // entries recorded after this clear (niubash#614).
        state.hidden_prefix = 0;
        Ok(())
    }

    fn delete(&mut self, id: HistoryItemId) -> Result<()> {
        let mut state = self.lock()?;
        let state = &mut *state;
        // The store keeps reedline's answer verbatim: file-backed
        // histories do not support delete.
        let _ = id;
        state.history.delete()
    }

    fn sync(&mut self) -> io::Result<()> {
        // niubash#773: deliberate no-op. Reedline's contract for
        // `sync()` is "make the recorded lines durable", but GNU's
        // timing writes at the explicit faces (`-a`/`-w`) and at
        // session end only — syncing here would put this session's
        // lines in the file early, where another session's
        // `history -n` could pick them up while this session is
        // still live. The host never calls `sync()` per recorded
        // line (the pinned reedline's engine exposes `sync_history`
        // as a host API niu does not call), so nothing is lost:
        // `LiveFileBackedHistory::drop` also writes nothing, and an
        // editor rebuild mid-session no longer flushes the session's
        // lines early.
        Ok(())
    }

    fn session(&self) -> Option<HistorySessionId> {
        // Reedline's file-backed history never carries a session id
        // (its `session` is a constant `None`); the store keeps that.
        None
    }
}

fn history_lock_error() -> io::Error {
    io::Error::other(HISTORY_LOCK_ERROR)
}

impl Drop for LiveFileBackedHistory {
    fn drop(&mut self) {
        let _ = self.sync();
    }
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
