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
