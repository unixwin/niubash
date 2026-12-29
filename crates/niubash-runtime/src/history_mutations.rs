impl LiveFileBackedHistory {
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
}
