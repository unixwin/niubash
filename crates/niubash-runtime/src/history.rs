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

include!("history_provider.rs");
include!("history_store.rs");
include!("history_ledger.rs");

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
