// `reedline::History` trait implementation for `LiveFileBackedHistory`.
// Included from `history_ledger.rs` (niubash#894 split).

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
