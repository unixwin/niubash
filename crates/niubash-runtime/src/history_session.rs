// Session-end history flushing, retargeting, and view-stamp projection.
// Included from `history.rs` (niubash#894 split).

impl LiveFileBackedHistory {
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
}
