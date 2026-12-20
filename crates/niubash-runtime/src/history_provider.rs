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
