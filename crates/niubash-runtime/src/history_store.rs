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
