// History entry saving, HISTCONTROL/HISTIGNORE filtering, and erasedups rewrite.
// Included from `history.rs` (niubash#894 split).

impl LiveFileBackedHistory {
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
