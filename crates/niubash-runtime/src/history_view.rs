use super::*;

impl LiveFileBackedHistory {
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
    pub(super) fn sync_view(state: &mut HistoryState, ledger: &Mutex<SessionLedger>) {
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
    pub(super) fn view_bounds(state: &HistoryState) -> (usize, usize) {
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
    pub(super) fn view_search(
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
    pub(super) fn cursor_not_command_line(
        state: &HistoryState,
        query: &SearchQuery,
    ) -> Option<String> {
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
    pub(super) fn write_timestamps_armed(state: &HistoryState) -> bool {
        state
            .settings
            .lock()
            .map(|settings| settings.histtimeformat_armed)
            .unwrap_or(false)
    }

    pub(super) fn sync_state(state: &mut HistoryState) -> bool {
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
}
