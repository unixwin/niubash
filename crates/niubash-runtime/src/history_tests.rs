use super::*;
use rubash::api::HistoryProvider;
use ruline::{HistoryItem, SearchQuery};

#[test]
fn unavailable_history_file_falls_back_to_memory() {
    let temp = tempfile::tempdir().unwrap();
    let parent = temp.path().join("history-parent");
    std::fs::write(&parent, "not a directory").unwrap();
    let path = parent.join("history");

    let mut history = LiveFileBackedHistory::with_file(100, path);
    history
        .save(HistoryItem::from_command_line("echo fallback"))
        .unwrap();

    let commands = history
        .search(SearchQuery::all_that_contain_rev(String::new()))
        .unwrap()
        .into_iter()
        .map(|item| item.command_line)
        .collect::<Vec<_>>();
    assert_eq!(commands, vec!["echo fallback"]);
    assert_eq!(std::fs::read_to_string(parent).unwrap(), "not a directory");
}

/// niubash#890: a history flush must never manufacture directories.
/// GNU's write faces (lib/readline/histfile.c write_history and the
/// append face behind `history -a`) open $HISTFILE and create
/// nothing else; the default HISTFILE is $HOME/.niubash_history,
/// so the recursive create_dir_all the write faces used to run
/// materialized an entire nonexistent HOME tree as a flush side
/// effect. A missing parent now fails the open (NotFound) and the
/// callers' existing silent-degrade paths take it from there.
#[test]
fn flush_creates_no_directories_for_a_missing_parent() {
    let temp = tempfile::tempdir().unwrap();
    let missing_home = temp.path().join("no-such-home");
    let path = missing_home.join(".niubash_history");

    let mut store = HistoryStore::new(100);
    store.save(HistoryItem::from_command_line("echo one"));
    let err = store
        .flush(&path, false)
        .expect_err("flush into a missing parent must fail, not create it");
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound, "{err}");
    assert!(
        !missing_home.exists(),
        "the flush must not create the parent tree"
    );

    // The merge face (construction / explicit reloads) follows the
    // same rule, and construction from such a path fails the same
    // way — that failure is what the provider's degrade-to-memory
    // fallback keys on.
    let mut store = HistoryStore::new(100);
    assert!(store.merge_from_disk(&path, false).is_err());
    assert!(!missing_home.exists());
    assert!(HistoryStore::load_from_file(100, &path).is_err());
    assert!(!missing_home.exists());
}

/// The flip side of niubash#890: only directory creation went
/// away — with the parent present, the flush still creates the
/// history FILE itself.
#[test]
fn flush_still_creates_the_file_when_the_parent_exists() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(".niubash_history");
    let mut store = HistoryStore::new(100);
    store.save(HistoryItem::from_command_line("echo one"));
    store.flush(&path, false).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "echo one\n");
}

#[test]
fn cursor_shaped_search_skips_entries_equal_to_the_shown_one() {
    // reedline's HistoryCursor (skip_dupes hardcoded on) navigates
    // with limit 1 and start_id = the entry it is showing, carrying
    // its skip value in the filter's `not_command_line` field —
    // `pub(crate)` in reedline, so outside code can neither set nor
    // read it (this test's query physically carries None). The
    // wrapper rebuilds the exclusion from that closed shape:
    // stepping back from the second "echo dup" must land on
    // "echo other", not on the first "echo dup".
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    let mut history = LiveFileBackedHistory::with_file(100, path);
    for line in ["echo other", "echo dup", "echo dup"] {
        history.save(HistoryItem::from_command_line(line)).unwrap();
    }
    let query = SearchQuery {
        direction: SearchDirection::Backward,
        start_time: None,
        end_time: None,
        start_id: Some(HistoryItemId::new(2)),
        end_id: None,
        limit: Some(1),
        filter: ruline::SearchFilter::anything(None),
    };
    let found = history.search(query).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].command_line, "echo other");
    assert_eq!(found[0].id, Some(HistoryItemId::new(0)));
}

#[test]
fn directory_history_path_degrades_to_memory() {
    // A directory where the history file should be is the classic
    // restricted-token / misconfigured-profile shape: the file cannot be
    // opened at all. The shell must still get a working in-memory
    // history (niubash#134: construction must never fail).
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history-dir");
    std::fs::create_dir_all(&path).unwrap();

    let mut history = LiveFileBackedHistory::with_file(100, path.clone());
    history
        .save(HistoryItem::from_command_line("echo dir"))
        .unwrap();

    let commands = history
        .search(SearchQuery::all_that_contain_rev(String::new()))
        .unwrap()
        .into_iter()
        .map(|item| item.command_line)
        .collect::<Vec<_>>();
    assert_eq!(commands, vec!["echo dir"]);
    assert!(path.is_dir(), "directory must be left untouched");
}

#[test]
fn provider_construction_is_infallible_for_unopenable_files() {
    // The `-c` one-shot contract (README/dsh agents): the history
    // provider must construct even when the history path is unusable.
    let temp = tempfile::tempdir().unwrap();
    let parent = temp.path().join("blocker");
    std::fs::write(&parent, "file, not a dir").unwrap();
    let mut provider = RubashHistoryProvider::with_file(100, parent.join(".niubash_history"));
    let entries = provider.entries().unwrap();
    assert!(entries.is_empty());
    provider.append("memory only".to_string()).unwrap();
    assert_eq!(provider.entries().unwrap(), vec!["memory only"]);
}

#[test]
fn provider_replace_preserves_consecutive_duplicates() {
    // rubash#1248: the provider `replace` contract is an exact list
    // rewrite. The interactive expansion rewrite calls it with a list
    // whose last two entries are identical (the expansion of `!!`
    // replaces the recorded raw line) — reedline's save-level
    // duplicate filter must not eat the second one.
    use rubash::api::HistoryProvider as _;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    let mut provider = RubashHistoryProvider::with_file(100, path.clone());
    provider.append("T1248=${T1248}alpha".to_string()).unwrap();
    provider.append("!!".to_string()).unwrap();
    provider
        .replace(vec![
            "T1248=${T1248}alpha".to_string(),
            "T1248=${T1248}alpha".to_string(),
        ])
        .unwrap();
    assert_eq!(
        provider.entries().unwrap(),
        ["T1248=${T1248}alpha", "T1248=${T1248}alpha"]
    );
    // A later append still lands after the rewritten pair.
    provider.append("echo next".to_string()).unwrap();
    assert_eq!(
        provider.entries().unwrap(),
        ["T1248=${T1248}alpha", "T1248=${T1248}alpha", "echo next"]
    );
    // And after the session-end write the backing file holds
    // exactly the same three lines (the replace staged the pair;
    // the later append lands at session end, niubash#773).
    drop(provider);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "T1248=${T1248}alpha\nT1248=${T1248}alpha\necho next\n"
    );
}

#[test]
fn issue595_replace_all_streams_byte_identical_staging() {
    // niubash#595: `replace_all` used to build the whole staged file
    // as one giant String before writing it. The streaming writer
    // must produce byte-identical staging, including the awkward
    // shapes: embedded newlines escape to `<\n>`, empty entries are
    // bare newlines, and consecutive duplicates survive (the
    // reedline load path decodes `<\n>` back on read).
    use rubash::api::HistoryProvider as _;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    let mut provider = RubashHistoryProvider::with_file(100, path.clone());
    provider
        .replace(vec![
            "plain".to_string(),
            "multi\nline".to_string(),
            "".to_string(),
            "dup".to_string(),
            "dup".to_string(),
            "\n".to_string(),
        ])
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "plain\nmulti<\\n>line\n\ndup\ndup\n<\\n>\n"
    );
    assert_eq!(
        provider.entries().unwrap(),
        ["plain", "multi\nline", "", "dup", "dup", "\n"]
    );
}

#[test]
fn provider_replace_preserves_duplicates_when_memory_only() {
    // The degraded memory-only provider stages its replace through a
    // scratch file; the exact-list contract holds there too.
    use rubash::api::HistoryProvider as _;
    let temp = tempfile::tempdir().unwrap();
    let parent = temp.path().join("blocker");
    std::fs::write(&parent, "file, not a dir").unwrap();
    let mut provider = RubashHistoryProvider::with_file(100, parent.join(".niubash_history"));
    provider.append("same".to_string()).unwrap();
    provider
        .replace(vec!["same".to_string(), "same".to_string()])
        .unwrap();
    assert_eq!(provider.entries().unwrap(), ["same", "same"]);
}

#[test]
fn saved_entries_are_visible_to_a_new_session_only() {
    // niubash#773 (was saved_entries_are_visible_to_another_history_
    // instance, the niubash#572 live-refresh pin): a concurrently
    // running instance does NOT see this session's saves — GNU
    // sessions are isolated — but a fresh instance started after
    // this session's end sees them all.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    let mut first = LiveFileBackedHistory::with_file(100, path.clone());
    let second = LiveFileBackedHistory::with_file(100, path.clone());

    first
        .save(HistoryItem::from_command_line("cd first"))
        .unwrap();
    first
        .save(HistoryItem::from_command_line("cd second"))
        .unwrap();

    let matches = second
        .search(SearchQuery::all_that_contain_rev("cd".to_string()))
        .unwrap();
    assert!(
        matches.is_empty(),
        "a live session never sees another session's saves"
    );

    first.flush_at_session_end();
    let third = LiveFileBackedHistory::with_file(100, path);
    let matches = third
        .search(SearchQuery::all_that_contain_rev("cd".to_string()))
        .unwrap();
    let commands: Vec<_> = matches
        .into_iter()
        .map(|entry| entry.command_line)
        .collect();
    assert_eq!(commands, vec!["cd second", "cd first"]);
}

#[test]
fn consecutive_duplicate_saves_are_kept_positionally() {
    // niubash#570: GNU history is positional — typing the same line
    // twice in a row keeps both copies. Reedline's save drops an
    // entry identical to the previous one, so the wrapper records
    // the second copy with a positional push. niubash#773: the
    // push is memory-only; both copies reach the file at the
    // session-end write, like every recorded line.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    let mut history = LiveFileBackedHistory::with_file(100, path.clone());

    history
        .save(HistoryItem::from_command_line("echo same"))
        .unwrap();
    history
        .save(HistoryItem::from_command_line("echo same"))
        .unwrap();

    let commands = history
        .search(SearchQuery::all_that_contain_rev(String::new()))
        .unwrap()
        .into_iter()
        .map(|item| item.command_line)
        .collect::<Vec<_>>();
    assert_eq!(commands, vec!["echo same", "echo same"]);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap_or_default(),
        "",
        "recording writes nothing mid-session (niubash#773)"
    );
    history.flush_at_session_end();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "echo same\necho same\n",
        "both consecutive copies must reach the file"
    );
}

#[test]
fn same_line_from_two_instances_is_kept_twice() {
    // niubash#570 (dual-same probe): two sessions typing the identical
    // line must leave two copies in the shared file. Before the fix the
    // second session's save saw the first session's line as its last
    // entry and reedline dropped the second copy. niubash#773: each
    // session's list holds only its own copy (no cross-session
    // visibility), and the copies land in the file one per
    // session-end write, in end order.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "SEEDONE\nSEEDTWO\n").unwrap();

    let mut first = LiveFileBackedHistory::with_file(100, path.clone());
    let mut second = LiveFileBackedHistory::with_file(100, path.clone());
    first
        .save(HistoryItem::from_command_line("echo SAMECMD"))
        .unwrap();
    second
        .save(HistoryItem::from_command_line("echo SAMECMD"))
        .unwrap();

    let commands = second
        .search(SearchQuery::all_that_contain_rev(String::new()))
        .unwrap()
        .into_iter()
        .map(|item| item.command_line)
        .collect::<Vec<_>>();
    assert_eq!(
        commands,
        vec!["echo SAMECMD", "SEEDTWO", "SEEDONE"],
        "the second session sees only its own copy"
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "SEEDONE\nSEEDTWO\n",
        "nothing is written mid-session"
    );
    first.flush_at_session_end();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "SEEDONE\nSEEDTWO\necho SAMECMD\n"
    );
    second.flush_at_session_end();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "SEEDONE\nSEEDTWO\necho SAMECMD\necho SAMECMD\n",
        "the shared file must hold both sessions' copies"
    );
}

#[test]
fn saving_history_writes_the_file_at_session_end_not_before() {
    // niubash#773 (was saving_history_updates_the_file_before_drop,
    // the write-through pin): recording is memory-only; the file
    // gains the line at the session-end write.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    let mut history = LiveFileBackedHistory::with_file(100, path.clone());

    history
        .save(HistoryItem::from_command_line("echo live"))
        .unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), "");

    history.flush_at_session_end();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "echo live\n");
}

#[test]
fn live_history_does_not_refresh_from_later_external_writes() {
    // niubash#773 (was live_history_refreshes_from_later_external_
    // writes, the niubash#572 pin): the retired rule — a query
    // refreshes from the file, so another session's lines become
    // visible here — is exactly the defect #773 removes. GNU's
    // rule: a session's list is its startup read plus its own
    // activity and explicit `history -n`/`-r` reads; an external
    // append stays invisible to it and is seen by new sessions.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "old-one\nold-two\n").unwrap();

    let mut first = LiveFileBackedHistory::with_file(100, path.clone());
    first
        .save(HistoryItem::from_command_line("this-session"))
        .unwrap();

    // Another session appends after this one started.
    std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"from-another-session\n")
        .unwrap();

    let commands = first
        .search(SearchQuery::everything(
            ruline::SearchDirection::Forward,
            None,
        ))
        .unwrap()
        .into_iter()
        .map(|item| item.command_line)
        .collect::<Vec<_>>();
    assert_eq!(commands, vec!["old-one", "old-two", "this-session"]);

    // A new session over the file sees the external line; this
    // session's own line joins the file only at its session end,
    // appended after whatever landed meanwhile.
    let fresh = LiveFileBackedHistory::with_file(100, path.clone());
    let commands = fresh
        .search(SearchQuery::everything(
            ruline::SearchDirection::Forward,
            None,
        ))
        .unwrap()
        .into_iter()
        .map(|item| item.command_line)
        .collect::<Vec<_>>();
    assert_eq!(commands, vec!["old-one", "old-two", "from-another-session"]);
    first.flush_at_session_end();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "old-one\nold-two\nfrom-another-session\nthis-session\n"
    );
}

#[test]
fn issue773_dual_session_isolation_and_explicit_sync() {
    // niubash#773, the deliverable grid in provider terms (the
    // GNU two-session PTY probe is the oracle): sessions are
    // isolated mid-session; B's lines reach the file only at B's
    // `-a` or exit; A sees them only after its own `-n`, exactly
    // once, duplicates included; a new session sees everything
    // both sessions wrote.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "seed\n").unwrap();

    let mut a = RubashHistoryProvider::with_file(100, path.clone());
    let mut b = RubashHistoryProvider::with_file(100, path.clone());

    b.append("B-line".to_string()).unwrap();
    assert_eq!(
        a.entries().unwrap(),
        vec!["seed"],
        "B's line is invisible to A"
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "seed\n",
        "recording writes nothing"
    );

    b.append_history(path.to_str().unwrap()).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "seed\nB-line\n");
    assert_eq!(
        a.entries().unwrap(),
        vec!["seed"],
        "even with B's line in the file, A does not refresh"
    );

    a.read_new_history(path.to_str().unwrap()).unwrap();
    assert_eq!(a.entries().unwrap(), vec!["seed", "B-line"]);
    a.read_new_history(path.to_str().unwrap()).unwrap();
    assert_eq!(
        a.entries().unwrap(),
        vec!["seed", "B-line"],
        "a second -n delivers nothing twice"
    );

    // A duplicate of a text A already holds is delivered too:
    // positions count entries, not texts (niubash#645).
    b.append("seed".to_string()).unwrap();
    b.append_history(path.to_str().unwrap()).unwrap();
    a.read_new_history(path.to_str().unwrap()).unwrap();
    assert_eq!(a.entries().unwrap(), vec!["seed", "B-line", "seed"]);

    a.append("A-line".to_string()).unwrap();
    drop(a);
    drop(b);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "seed\nB-line\nseed\nA-line\n"
    );
    let mut c = RubashHistoryProvider::with_file(100, path);
    assert_eq!(
        c.entries().unwrap(),
        vec!["seed", "B-line", "seed", "A-line"],
        "a new session sees everything both sessions wrote"
    );
}

#[test]
fn append_history_does_not_duplicate_already_persisted_entries() {
    // niubash#182: GNU `history -a` appends only what the file lacks
    // (bashhist.c appends history_lines_this_session). Recording
    // never writes (niubash#773), so the first `-a` appends the
    // session's lines and every later one must be a no-op —
    // bash-it themes (codeword/gitline) run `history -a` on every
    // prompt, and re-appending the whole list doubled the file each
    // cycle.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "from-disk\n").unwrap();

    let mut provider = RubashHistoryProvider::with_file(100, path.clone());
    provider.append("echo one".to_string()).unwrap();
    provider.append("echo two".to_string()).unwrap();

    provider.append_history(path.to_str().unwrap()).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "from-disk\necho one\necho two\n",
        "entries already synced to the file are not re-appended"
    );

    // Idempotent: a second -a with nothing new must not re-append.
    provider.append_history(path.to_str().unwrap()).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "from-disk\necho one\necho two\n",
        "a second -a must not duplicate entries"
    );
}

#[test]
fn read_history_appends_the_whole_file_and_leaves_it_byte_identical() {
    // niubash#800: GNU `history -r` APPENDS the whole file to the
    // existing list (histfile.c read_history_range -> add_history per
    // line; verified WSL GNU 5.3.20 — a second `-r` re-appends the same
    // lines as duplicates). The startup load already put the file's
    // lines in the list, so the first `-r` doubles them.
    // niubash#182 interlock: the theme cycle is `history -a && history
    // -c && history -r` per prompt. `-r` must never WRITE the file —
    // pure append keeps it byte-identical and the cycle reaches a
    // fixed point (-c empties the list, `-r` appends the file back
    // once, and the delivered entries are flagged on-disk so `-a`
    // finds nothing pending).
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "loaded-one\nloaded-two\n").unwrap();

    let mut provider = RubashHistoryProvider::with_file(100, path.clone());
    provider.read_history(path.to_str().unwrap()).unwrap();
    assert_eq!(
        provider.entries().unwrap(),
        vec![
            "loaded-one".to_string(),
            "loaded-two".to_string(),
            "loaded-one".to_string(),
            "loaded-two".to_string()
        ],
        "-r appends the file's lines after the session's own (GNU shape)"
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "loaded-one\nloaded-two\n",
        "-r must not write the file"
    );

    // The full theme cycle reaches a fixed point: -c clears memory, -r
    // re-reads the same file, and neither grows it.
    for _ in 0..3 {
        provider.clear().unwrap();
        provider.read_history(path.to_str().unwrap()).unwrap();
        provider.append_history(path.to_str().unwrap()).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "loaded-one\nloaded-two\n",
        "repeated -a/-c/-r cycles must not grow the history"
    );
}

#[test]
fn read_history_missing_file_fails_silently() {
    // history.def:344 maps read_history's nonzero result (histfile.c
    // error_and_exit returns errno for a missing file) to
    // EXECUTION_FAILURE, with the read-error report compiled out
    // (history.def:303) — so the provider reports Err(NotFound) and the
    // engine's file face returns status 1 with no diagnostic
    // (niubash#800; verified WSL GNU 5.3.20: rc=1, silent).
    let temp = tempfile::tempdir().unwrap();
    // A foreign operand path: the backing file itself is created (empty)
    // by the provider's construction, so the missing-file face is only
    // reachable through an explicit operand that never existed.
    let backing = temp.path().join("backing");
    let path = temp.path().join("absent-history");
    let mut provider = RubashHistoryProvider::with_file(100, backing);
    let error = provider
        .read_history(path.to_str().unwrap())
        .expect_err("-r on a missing file is a failure");
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
}

#[test]
fn read_history_marks_delivered_lines_read_for_a_later_dash_n() {
    // history.def:301 `history_lines_in_file = history_lines_read_from_file`:
    // after `-r` read the whole file, a following `history -n` must not
    // re-deliver the lines `-r` just appended (niubash#800).
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "seedcmd\n").unwrap();

    let mut provider = RubashHistoryProvider::with_file(100, path.clone());
    provider.append("own-line".to_string()).unwrap();
    provider.read_history(path.to_str().unwrap()).unwrap();
    assert_eq!(
        provider.entries().unwrap(),
        vec![
            "seedcmd".to_string(),
            "own-line".to_string(),
            "seedcmd".to_string()
        ]
    );
    provider.read_new_history(path.to_str().unwrap()).unwrap();
    assert_eq!(
        provider.entries().unwrap(),
        vec![
            "seedcmd".to_string(),
            "own-line".to_string(),
            "seedcmd".to_string()
        ],
        "-n after -r re-delivers nothing"
    );
    // The session-end write places the one unwritten session line
    // exactly once — the -r-appended seedcmd copy is on-disk already.
    provider.flush_at_session_end();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "seedcmd\nown-line\n"
    );
}

#[test]
fn read_new_history_appends_only_missing_lines_without_duplication() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "loaded-one\nloaded-two\nloaded-three\n").unwrap();

    let mut provider = RubashHistoryProvider::with_file(100, path.clone());
    provider.read_new_history(path.to_str().unwrap()).unwrap();
    assert_eq!(
        provider.entries().unwrap(),
        vec!["loaded-one", "loaded-two", "loaded-three"]
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "loaded-one\nloaded-two\nloaded-three\n",
        "-n must not duplicate lines already on disk"
    );
}

#[test]
fn issue645_read_new_history_positional_delivery() {
    // niubash#645 (was read_new_history_does_not_duplicate_lines_
    // from_another_session): the old pin framed `history -n` as a
    // TEXT-SET dedupe — a line whose text is already known is not
    // delivered again. GNU's -n is POSITIONAL (histfile.c
    // read_history_range appends the file lines past the reader's
    // position): a second session appending a line whose text this
    // session already holds delivers a SECOND copy, and -n itself
    // adds nothing beyond what the file holds. Delivery is
    // explicit (niubash#773): the second session's lines reach the
    // file through its own `history -a` — the only mid-session
    // write — and this session picks them up with `history -n`;
    // the pin asserts exactly that end state.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "seedcmd\n").unwrap();

    let mut first = RubashHistoryProvider::with_file(100, path.clone());
    let mut second = RubashHistoryProvider::with_file(100, path.clone());

    // Phase 1 (the niubash#571 value, kept): a different-text line
    // from the other session is picked up once, and the file gains
    // no duplicate from the pickup itself.
    second.append("ls".to_string()).unwrap();
    second.append_history(path.to_str().unwrap()).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "seedcmd\nls\n");
    first.read_new_history(path.to_str().unwrap()).unwrap();
    assert_eq!(first.entries().unwrap(), vec!["seedcmd", "ls"]);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "seedcmd\nls\n",
        "-n must not duplicate the line it just picked up"
    );

    // Phase 2 (the positional semantics the old pin denied): the
    // other session appends the SAME text again. The line count
    // for that text goes 1 -> 2 in the list — a text-set dedupe
    // would have kept it at 1 — and a further -n changes nothing.
    second.append("ls".to_string()).unwrap();
    second.append_history(path.to_str().unwrap()).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "seedcmd\nls\nls\n");
    first.read_new_history(path.to_str().unwrap()).unwrap();
    assert_eq!(
        first.entries().unwrap(),
        vec!["seedcmd", "ls", "ls"],
        "a same-text line from another session is a second entry, not a dupe"
    );
    first.read_new_history(path.to_str().unwrap()).unwrap();
    assert_eq!(first.entries().unwrap(), vec!["seedcmd", "ls", "ls"]);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "seedcmd\nls\nls\n",
        "-n adds nothing beyond what the file holds"
    );
}

#[test]
fn clear_leaves_the_file_and_later_append_adds_only_new_entries() {
    // GNU `history -c` clears memory only; the file keeps its lines.
    // A later `history -a` appends exactly the new session entry.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");

    let mut provider = RubashHistoryProvider::with_file(100, path.clone());
    provider.append("echo gone".to_string()).unwrap();
    // The line reaches the file through the session's own `-a` —
    // GNU's only mid-session write (niubash#773).
    provider.append_history(path.to_str().unwrap()).unwrap();
    provider.clear().unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "echo gone\n",
        "-c must not touch the file"
    );
    assert!(provider.entries().unwrap().is_empty(), "-c clears memory");

    provider.append("echo kept".to_string()).unwrap();
    provider.append_history(path.to_str().unwrap()).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "echo gone\necho kept\n",
        "-a appends only the new session entry"
    );

    // And the theme's -c/-r cycle still reaches a fixed point on it.
    for _ in 0..3 {
        provider.clear().unwrap();
        provider.read_history(path.to_str().unwrap()).unwrap();
        provider.append_history(path.to_str().unwrap()).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "echo gone\necho kept\n"
    );
}

#[test]
fn append_history_after_write_does_not_duplicate() {
    // `history -w` writes the whole list; the next -a has nothing new.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");

    let mut provider = RubashHistoryProvider::with_file(100, path.clone());
    provider.append("echo written".to_string()).unwrap();
    provider.write_history(path.to_str().unwrap()).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "echo written\n");

    provider.append_history(path.to_str().unwrap()).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "echo written\n",
        "-a after -w must not duplicate"
    );
}

#[test]
fn issue773_write_history_settles_the_store_for_the_session_end_flush() {
    // niubash#773: `history -w` settles both accountings — the
    // ledger's pending set AND the store's on-disk bits. The
    // session-end flush appends through the store's bits, so a
    // line the rewrite already placed must not ride it a second
    // time; only lines recorded after the rewrite are appended.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "seed\n").unwrap();

    let mut provider = RubashHistoryProvider::with_file(100, path.clone());
    provider.append("echo before".to_string()).unwrap();
    provider.write_history(path.to_str().unwrap()).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "seed\necho before\n"
    );

    provider.append("echo after".to_string()).unwrap();
    provider.flush_at_session_end();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "seed\necho before\necho after\n",
        "the session-end flush appends only the line recorded after -w"
    );
}

#[test]
fn issue773_read_history_never_writes_the_file_after_a_write() {
    // niubash#571's chain shape at provider level, under the niubash#800
    // append face: after `-w` placed the whole list in the file, `-r`
    // appends the file's lines to the list WITHOUT touching the file —
    // there is no pre-flush anymore, so the rewrite's lines cannot land
    // twice, and the one line recorded after `-w` reaches the file
    // exactly once at the session end.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "seed\n").unwrap();

    let mut provider = RubashHistoryProvider::with_file(100, path.clone());
    provider.append("echo before".to_string()).unwrap();
    provider.write_history(path.to_str().unwrap()).unwrap();
    provider.append("echo after".to_string()).unwrap();
    provider.read_history(path.to_str().unwrap()).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "seed\necho before\n",
        "-r never writes the file, so nothing can land twice"
    );
    assert_eq!(
        provider.entries().unwrap(),
        vec![
            "seed".to_string(),
            "echo before".to_string(),
            "echo after".to_string(),
            "seed".to_string(),
            "echo before".to_string()
        ],
        "the GNU append shape: session lines, then the whole file"
    );
    provider.flush_at_session_end();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "seed\necho before\necho after\n",
        "the session-end write appends only the post-`-w` line, once"
    );
}

#[test]
fn session_end_write_carries_a_cleared_list_to_the_file() {
    // Interactive `history -c` as the last command of a session leaves
    // an EMPTY history file. The
    // -c builtin itself clears memory only (builtins/history.def:185,
    // niubash#182); bash's file-side counterpart of a cleared list is
    // the exit write (bashhist.c exit_shell -> write_history), which
    // the provider performs when the session ends.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "kept-one\nkept-two\n").unwrap();

    let mut provider = RubashHistoryProvider::with_file(100, path.clone());
    provider.clear().unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "kept-one\nkept-two\n",
        "-c itself must not touch the file"
    );

    drop(provider);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "",
        "the session-end write carries the cleared list to the file"
    );
}

#[test]
fn session_end_write_never_rolls_back_foreign_file_lines() {
    // -c mid-session, then another shell appends to the file before
    // this session ends (the concurrent-shells contract of
    // LiveFileBackedHistory): the session-end write must keep those
    // lines instead of blindly overwriting with the cleared list.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "kept-one\n").unwrap();

    let mut provider = RubashHistoryProvider::with_file(100, path.clone());
    provider.clear().unwrap();
    std::fs::write(&path, "kept-one\nfrom-another-shell\n").unwrap();

    drop(provider);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "from-another-shell\n",
        "the cleared base line is removed (niubash#642); the line \
         another shell appended survives the session-end write"
    );
}

#[test]
fn session_end_write_removes_lines_cleared_this_session() {
    // niubash#569 (h5 probe): lines typed, then cleared with -c, then
    // the session exits — the live sync already wrote them to the
    // file mid-session, so the session-end write must remove exactly
    // those lines instead of leaving them to resurrect for the next
    // session. Lines typed after the clear survive.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "SEEDONE\nSEEDTWO\n").unwrap();

    let mut provider = RubashHistoryProvider::with_file(100, path.clone());
    provider.append("MARKER".to_string()).unwrap();
    provider.append("AFTER".to_string()).unwrap();
    provider.clear().unwrap();
    provider.append("KEPT".to_string()).unwrap();

    drop(provider);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "KEPT\n",
        "cleared lines must not survive the session-end write — \
         the seeds this session cleared included (niubash#642)"
    );
}

#[test]
fn session_end_write_keeps_lines_committed_before_clear() {
    // niubash#569: -a commits pending lines, so a later -c must not
    // remove them — only lines still pending at clear time are
    // removed at session end.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "SEEDONE\nSEEDTWO\n").unwrap();

    let mut provider = RubashHistoryProvider::with_file(100, path.clone());
    provider.append("COMMITTED".to_string()).unwrap();
    provider.append_history(path.to_str().unwrap()).unwrap();
    provider.append("DOOMED".to_string()).unwrap();
    provider.clear().unwrap();

    drop(provider);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "COMMITTED\n",
        "-a-committed lines survive -c and the session-end write; \
         the cleared seeds do not (niubash#642)"
    );
}

#[test]
fn session_end_write_after_clear_removes_only_cleared_lines() {
    // niubash#569: a session that cleared its only line and then
    // exits with an empty list must remove that line without
    // truncating the file — the legacy truncate branch applies only
    // when nothing was cleared (pinned by
    // session_end_write_carries_a_cleared_list_to_the_file).
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "SEEDONE\nSEEDTWO\n").unwrap();

    let mut provider = RubashHistoryProvider::with_file(100, path.clone());
    provider.append("GONE".to_string()).unwrap();
    provider.clear().unwrap();

    drop(provider);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "",
        "every cleared line is gone — the session's own line and \
         the seeds it loaded (niubash#642)"
    );
}

#[test]
fn shared_ledger_lets_the_twin_account_for_cleared_lines() {
    // niubash#569: in a REPL the provider and the editor are distinct
    // history objects over one file. Lines the first instance records
    // must be removable by the second instance's -c at session end —
    // which only works when both share one ledger.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "SEEDONE\n").unwrap();

    let mut editor = LiveFileBackedHistory::with_file(100, path.clone());
    let ledger = editor.ledger();
    let mut provider_view = LiveFileBackedHistory::with_shared_ledger(100, path.clone(), ledger);
    editor
        .save(HistoryItem::from_command_line("TYPED"))
        .unwrap();
    provider_view.clear_memory().unwrap();
    provider_view.flush_at_session_end();

    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "",
        "the twin's -c removes the line the editor recorded and \
         the cleared seed (niubash#642)"
    );
}

#[test]
fn session_end_write_appends_missing_entries_without_duplicates() {
    // A non-empty final list takes the -a dedupe append. The
    // divergence it guards: an entry the file lacks must be
    // appended exactly once at session end — niubash#773's general
    // case (recording never writes), sharpened here with a
    // read-only window while the second entry is saved (the
    // transient-failure shape: the file locked by another process,
    // a read-only DACL).
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");

    let mut provider = RubashHistoryProvider::with_file(100, path.clone());
    provider.append("echo synced".to_string()).unwrap();
    provider.append_history(path.to_str().unwrap()).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "echo synced\n");

    let original = std::fs::metadata(&path).unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    std::fs::set_permissions(&path, readonly).unwrap();
    provider.append("echo lost".to_string()).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "echo synced\n",
        "the second entry is memory-only (the read-only window is \
         also #773's plain recording rule)"
    );
    std::fs::set_permissions(&path, original).unwrap();

    drop(provider);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "echo synced\necho lost\n",
        "the session-end append restores only the missing entry"
    );
}

#[test]
fn issue971_session_end_flush_handle_writes_without_the_repl_thread() {
    // niubash#971: the console-close fallback runs the session-end
    // flush from the handler thread, without the provider or the
    // REPL thread — the handle carries the same write over cloned
    // `Arc` state. The editor twin records the typed line; the
    // handle lands it in the file; a second flush (and the
    // provider's own Drop at the end) must not duplicate it.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "seed\n").unwrap();

    let provider = RubashHistoryProvider::with_file(100, path.clone());
    let mut editor =
        LiveFileBackedHistory::with_shared_state(100, provider.shared_state(), provider.ledger());
    editor
        .save(HistoryItem::from_command_line("echo CLOSE_MARKER"))
        .unwrap();
    // Mid-session the file still holds only the seed (#773:
    // recording never writes).
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "seed\n");

    let handle = provider.session_end_flush_handle();
    handle.flush();
    let contents = std::fs::read_to_string(&path).unwrap();
    assert!(
        contents.contains("echo CLOSE_MARKER"),
        "the handler-thread flush lands the session line: {contents:?}"
    );

    // A second flush is a no-op — and so is the provider's own
    // Drop below, which re-runs the funnel flush after the handle.
    handle.flush();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), contents);
    drop(editor);
    drop(provider);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), contents);
}

#[test]
fn issue614_cleared_list_does_not_resurrect_on_later_queries() {
    // niubash#614: after `history -c`, the in-session list must stay
    // cleared even though the file keeps the cleared lines until
    // the session-end write (niubash#569). Before the fix, the
    // first query after any later append rebuilt the reader from
    // the file and the whole pre-clear list came back — GNU lists
    // only the post-clear lines (oracle: bash 5.3.20 pty probe,
    // seeds + `echo MARKER` + `history -c` + `history` lists just
    // `history`). niubash#773: nothing rebuilds the reader from
    // the file at all; the pin now runs on the production wiring
    // (the editor twin over the provider's shared state) and
    // asserts the same end state.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "SEEDONE\nSEEDTWO\n").unwrap();

    let mut provider = RubashHistoryProvider::with_file(100, path.clone());
    let mut editor =
        LiveFileBackedHistory::with_shared_state(100, provider.shared_state(), provider.ledger());
    // The editor records the typed lines; the provider runs -c.
    editor
        .save(HistoryItem::from_command_line("echo MARKER"))
        .unwrap();
    editor
        .save(HistoryItem::from_command_line("history -c"))
        .unwrap();
    provider.clear().unwrap();
    assert!(
        provider.entries().unwrap().is_empty(),
        "-c empties the list"
    );

    // The next typed line joins the one shared list; no query can
    // resurrect the cleared lines, because nothing reloads them.
    editor
        .save(HistoryItem::from_command_line("history"))
        .unwrap();
    assert_eq!(
        provider.entries().unwrap(),
        vec!["history"],
        "the cleared lines must not resurrect in the builtin list"
    );
    // The editor twin's own view (navigation) agrees.
    let editor_view = editor
        .search(SearchQuery::everything(
            ruline::SearchDirection::Forward,
            None,
        ))
        .unwrap()
        .into_iter()
        .map(|item| item.command_line)
        .collect::<Vec<_>>();
    assert_eq!(editor_view, vec!["history"]);

    editor
        .save(HistoryItem::from_command_line("echo AFTER"))
        .unwrap();
    assert_eq!(provider.entries().unwrap(), vec!["history", "echo AFTER"]);

    // Mid-session the file still holds exactly the seeds: -c's
    // file effect stays deferred to the session-end write (#569),
    // and recording never writes at all (#773).
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "SEEDONE\nSEEDTWO\n"
    );
    drop(editor);
    drop(provider);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "history\necho AFTER\n",
        "the session-end write removes exactly the cleared lines, \
         seeds included (niubash#642)"
    );
}

#[test]
fn issue614_clear_hides_only_what_predates_the_clear() {
    // niubash#614, dual-session interleave (the #583 report §5.1
    // probe shape), restated under niubash#773's GNU session
    // semantics: a session's list holds its own lines only. What
    // predates A's -c in A's OWN list (A-OWN) is cleared and
    // stays gone; what A records after the clear shows. B's lines
    // are never in A's list at all — they reach A only through an
    // explicit `history -n`, which delivers them positionally,
    // including the one B appended before A's -c (it was never
    // A's to clear; GNU's -c empties only the caller's list).
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");

    let mut a = RubashHistoryProvider::with_file(100, path.clone());
    let mut b = RubashHistoryProvider::with_file(100, path.clone());
    b.append("B-BEFORE".to_string()).unwrap();
    a.append("A-OWN".to_string()).unwrap();
    a.clear().unwrap();
    b.append("B-AFTER".to_string()).unwrap();
    a.append("A-AFTER".to_string()).unwrap();

    assert_eq!(a.entries().unwrap(), vec!["A-AFTER"]);
    assert_eq!(b.entries().unwrap(), vec!["B-BEFORE", "B-AFTER"]);

    // B's lines reach the file at B's explicit append; A's -n
    // then delivers both, appended after A's own post-clear line.
    b.append_history(path.to_str().unwrap()).unwrap();
    a.read_new_history(path.to_str().unwrap()).unwrap();
    assert_eq!(a.entries().unwrap(), vec!["A-AFTER", "B-BEFORE", "B-AFTER"]);
}

#[test]
fn issue614_explicit_reread_restores_the_cleared_list() {
    // niubash#614: an explicit `history -r` after `-c` loads the
    // file back into the list on purpose (GNU; the bash-it
    // `-a && -c && -r` cycle depends on it, niubash#182), so the
    // clear's view hide ends at the re-read.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "loaded-one\nloaded-two\n").unwrap();

    let mut provider = RubashHistoryProvider::with_file(100, path.clone());
    provider.clear().unwrap();
    assert!(provider.entries().unwrap().is_empty());

    provider.read_history(path.to_str().unwrap()).unwrap();
    assert_eq!(
        provider.entries().unwrap(),
        vec!["loaded-one", "loaded-two"]
    );
    provider.append("echo new".to_string()).unwrap();
    assert_eq!(
        provider.entries().unwrap(),
        vec!["loaded-one", "loaded-two", "echo new"]
    );
    drop(provider);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "loaded-one\nloaded-two\necho new\n",
        "the session-end write appends the post-reread line"
    );
}

#[test]
fn session_end_write_skips_a_degraded_session() {
    // A memory-only session (unopenable file) has no backing file to
    // reconcile — and must not create one at session end.
    let temp = tempfile::tempdir().unwrap();
    let blocker = temp.path().join("blocker");
    std::fs::write(&blocker, "file, not a dir").unwrap();
    let path = blocker.join(".niubash_history");

    let mut provider = RubashHistoryProvider::with_file(100, path.clone());
    provider.append("echo memory".to_string()).unwrap();
    drop(provider);
    assert!(
        !path.exists(),
        "a degraded session must not materialize a history file"
    );
}

/// A provider whose shared settings cell is pre-loaded the way
/// `Shell::refresh_history_settings` would leave it (niubash#646).
fn provider_with_settings(
    path: &std::path::Path,
    configure: impl FnOnce(&mut HistorySettings),
) -> RubashHistoryProvider {
    let provider = RubashHistoryProvider::with_file(100, path.to_path_buf());
    let settings = provider.settings();
    let mut settings = settings.lock().unwrap();
    configure(&mut settings);
    drop(settings);
    provider
}

#[test]
fn issue642_dual_session_interleave_clear_reconciles() {
    // niubash#642, dual-session interleave, checked against the
    // four contamination criteria: A starts over two seeds, both
    // sessions append, A clears, B appends more, A appends and
    // ends. A's session-end write must remove the seeds A cleared
    // (no resurrection of cleared lines) and A's own cleared line,
    // while every line B appended — before AND after A's clear —
    // survives (no loss), nothing is written twice (no
    // duplication), and no lines merge. niubash#773: B's lines
    // reach the file through B's own `history -a` at the same
    // interleave points (the only mid-session write); the checked
    // end state is unchanged.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "seedA\nseedB\n").unwrap();

    let mut a = RubashHistoryProvider::with_file(100, path.clone());
    let mut b = RubashHistoryProvider::with_file(100, path.clone());
    a.append("A1".to_string()).unwrap();
    b.append("B1".to_string()).unwrap();
    b.append_history(path.to_str().unwrap()).unwrap();
    a.clear().unwrap();
    b.append("B2".to_string()).unwrap();
    b.append_history(path.to_str().unwrap()).unwrap();
    a.append("A2".to_string()).unwrap();

    drop(a);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "B1\nB2\nA2\n",
        "cleared seeds and A's cleared line are gone; B's lines all survive"
    );
    // B's own session end changes nothing further.
    drop(b);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "B1\nB2\nA2\n");
}

#[test]
fn issue642_clear_then_reread_keeps_base_lines() {
    // niubash#642 x niubash#182: an explicit re-read after -c
    // restores the cleared lines on purpose — the session-end
    // write must then keep them (the bash-it `-a && -c && -r`
    // fixed point).
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "seedA\nseedB\n").unwrap();

    let mut provider = RubashHistoryProvider::with_file(100, path.clone());
    provider.clear().unwrap();
    provider.read_history(path.to_str().unwrap()).unwrap();
    assert_eq!(provider.entries().unwrap(), vec!["seedA", "seedB"]);
    drop(provider);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "seedA\nseedB\n");
}

#[test]
fn issue646_histcontrol_ignoreboth_filters_recording() {
    // niubash#646: HISTCONTROL=ignoreboth on the REPL record path —
    // a duplicate of the previous entry and a space-prefixed line
    // are never recorded (GNU bashhist.c check_history_control),
    // in the list or in the file.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    let mut provider = provider_with_settings(&path, |settings| {
        settings.histcontrol = "ignoreboth".to_string();
    });
    provider.append("echo one".to_string()).unwrap();
    provider.append("echo one".to_string()).unwrap();
    provider.append(" secretcmd".to_string()).unwrap();
    provider.append("echo two".to_string()).unwrap();
    assert_eq!(provider.entries().unwrap(), vec!["echo one", "echo two"]);
    drop(provider);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "echo one\necho two\n",
        "the filtered lines are in neither the list nor, at session end, the file"
    );
}

#[test]
fn issue646_histignore_patterns_filter_recording() {
    // niubash#646: HISTIGNORE filters at record time (GNU
    // bashhist.c history_should_ignore): `secret*` matches the
    // whole line as a glob, and `&` stands for the previous entry —
    // the second `echo start` is ignored because the previous
    // RECORDED entry is `echo start` (the filtered secret line
    // never became an entry).
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    let mut provider = provider_with_settings(&path, |settings| {
        settings.histignore = "secret*:&".to_string();
    });
    provider.append("echo start".to_string()).unwrap();
    provider.append("secretstuff".to_string()).unwrap();
    provider.append("echo start".to_string()).unwrap();
    provider.append("echo other".to_string()).unwrap();
    assert_eq!(
        provider.entries().unwrap(),
        vec!["echo start", "echo other"]
    );
    drop(provider);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "echo start\necho other\n"
    );
}

#[test]
fn issue646_histcontrol_erasedups_removes_earlier_copies() {
    // niubash#646: HISTCONTROL=erasedups — recording `a` again
    // removes the earlier copy from the list and, via the staging
    // rewrite, from the file, and the new copy lands at the end,
    // where GNU puts it.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    let mut provider = provider_with_settings(&path, |settings| {
        settings.histcontrol = "erasedups".to_string();
    });
    provider.append("a".to_string()).unwrap();
    provider.append("b".to_string()).unwrap();
    provider.append("a".to_string()).unwrap();
    assert_eq!(provider.entries().unwrap(), vec!["b", "a"]);
    // The erase rewrite staged the kept list through the file, so
    // the file already holds `b`; the new copy of `a` is
    // memory-only until the session-end write (niubash#773).
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "b\n");
    drop(provider);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "b\na\n");
}

#[test]
fn issue646_histsize_stifles_the_list_view_only() {
    // niubash#646: HISTSIZE=3 — the list face shows only the last
    // three entries, while the file keeps everything (GNU's exit
    // append leaves the file's older lines in place the same way).
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    let mut provider = provider_with_settings(&path, |settings| {
        settings.histsize = Some(3);
    });
    for entry in ["e1", "e2", "e3", "e4", "e5"] {
        provider.append(entry.to_string()).unwrap();
    }
    assert_eq!(provider.entries().unwrap(), vec!["e3", "e4", "e5"]);
    drop(provider);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "e1\ne2\ne3\ne4\ne5\n",
        "the stifle is a view, not a file truncation — the \
         session-end write lands all five"
    );
}

#[test]
fn issue646_histfilesize_truncates_at_session_end() {
    // niubash#646: HISTFILESIZE=4 — the session-end write leaves
    // the file holding only its last four lines (bashhist.c
    // maybe_save_shell_history ends with the HISTFILESIZE stifle).
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "seed0\nseed1\nseed2\nseed3\nseed4\nseed5\n").unwrap();
    let mut provider = provider_with_settings(&path, |settings| {
        settings.histfilesize = Some(4);
    });
    provider.append("n1".to_string()).unwrap();
    provider.append("n2".to_string()).unwrap();
    drop(provider);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "seed4\nseed5\nn1\nn2\n"
    );
}

#[test]
fn issue733_session_end_clear_removes_stamps_with_their_entries() {
    // niubash#733: the backing file carries `#<epoch>` stamp lines
    // (shared with real bash, or written by the timestamped
    // faces). The session-end clear must remove each cleared entry
    // WITH its stamp line: entry+stamp is one unit (histfile.c:140
    // — the reader pairs a stamp with the FOLLOWING entry), so a
    // stamp left behind would re-pair with the next surviving
    // entry at the next load. The foreign stamped entry appended
    // after the clear keeps its own stamp, and no stamp from the
    // cleared base survives.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "#1700000001\necho first\n#1700000002\necho second\n").unwrap();

    let mut provider = RubashHistoryProvider::with_file(100, path.clone());
    assert_eq!(
        provider.entries().unwrap(),
        ["echo first", "echo second"],
        "stamp lines load as their entries' timestamps, not entries"
    );
    provider.append("echo doomed".to_string()).unwrap();
    provider.clear().unwrap();
    // Another shell appends a stamped entry after the clear.
    let mut contents = std::fs::read_to_string(&path).unwrap();
    contents.push_str("#1700000009\necho foreign\n");
    std::fs::write(&path, contents).unwrap();
    provider.append("echo kept".to_string()).unwrap();

    drop(provider);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "#1700000009\necho foreign\necho kept\n",
        "cleared entries leave with their stamps; the foreign \
         entry keeps its own; no orphan stamp re-pairs with \
         `echo kept`"
    );

    // And the next session loads exactly the survivors.
    let mut next = RubashHistoryProvider::with_file(100, path.clone());
    assert_eq!(next.entries().unwrap(), ["echo foreign", "echo kept"]);
}

#[test]
fn issue733_histfilesize_counts_entries_not_stamp_lines() {
    // niubash#733: HISTFILESIZE=2 on a stamped file of four
    // entries (eight raw lines) keeps the last TWO ENTRIES. The
    // raw-line count would keep a single entry (its stamp line
    // plus the entry line) — GNU counts command lines
    // (histfile.c history_truncate_file: the counter decrements
    // only at a newline whose next line starts no timestamp).
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(
        &path,
        "#1700000001\necho one\n#1700000002\necho two\n\
         #1700000003\necho three\n#1700000004\necho four\n",
    )
    .unwrap();
    let provider = provider_with_settings(&path, |settings| {
        settings.histfilesize = Some(2);
    });
    drop(provider);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "#1700000003\necho three\n#1700000004\necho four\n"
    );
}

#[test]
fn issue733_histfilesize_keeps_the_first_kept_entrys_stamp() {
    // niubash#733: HISTFILESIZE=3 on the same stamped file — the
    // kept tail starts at the first kept entry's STAMP line
    // (histfile.c:651 walks the cut back to a timestamp start),
    // never at the bare entry line: a cut between a stamp and its
    // entry would leave the entry to be re-paired with whatever
    // stamp precedes it at the next load.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(
        &path,
        "#1700000001\necho one\n#1700000002\necho two\n\
         #1700000003\necho three\n#1700000004\necho four\n",
    )
    .unwrap();
    let provider = provider_with_settings(&path, |settings| {
        settings.histfilesize = Some(3);
    });
    drop(provider);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "#1700000002\necho two\n#1700000003\necho three\n\
         #1700000004\necho four\n"
    );
}

#[test]
fn issue733_unstamped_file_reconcile_is_byte_identical() {
    // niubash#733 control: without stamp lines every unit is a
    // bare entry line and the reconcile is the raw-line model —
    // a clear followed by a session-end write on a plain file
    // lands byte-identically to the pre-#733 behavior.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "seed0\nseed1\nseed2\nseed3\n").unwrap();

    let mut provider = RubashHistoryProvider::with_file(100, path.clone());
    provider.append("echo doomed".to_string()).unwrap();
    provider.clear().unwrap();
    provider.append("echo kept".to_string()).unwrap();

    drop(provider);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "echo kept\n");
}

#[test]
fn issue646_histappend_keeps_cleared_base_lines_at_session_end() {
    // niubash#646: with histappend on, the session-end write takes
    // GNU's append branch (bashhist.c maybe_save_shell_history +
    // bash_clear_history zeroing the session counter): the cleared
    // BASE lines stay in the file — #642's base removal belongs to
    // the default mode — while the session's own cleared line is
    // still removed (GNU never wrote it in the first place; niu's
    // live sync did, so the flush cancels exactly that artifact,
    // the niubash#569 grid).
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "seedA\nseedB\n").unwrap();
    let mut provider = provider_with_settings(&path, |settings| {
        settings.histappend = true;
    });
    provider.append("OWN".to_string()).unwrap();
    provider.clear().unwrap();
    provider.append("KEPT".to_string()).unwrap();
    drop(provider);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "seedA\nseedB\nKEPT\n"
    );
}

#[test]
fn issue646_histfilesize_truncates_write_history() {
    // niubash#646: `history -w` writes at most HISTFILESIZE lines
    // (histfile.c history_write). niubash#773: the in-memory list
    // is the session's own (GNU's model), so it does NOT follow
    // the truncated file — w1 stays in the list until the session
    // ends, exactly as GNU's independent list behaves. (The
    // pre-#773 live-mirror reader followed the file; that
    // divergence is gone.)
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    let mut provider = provider_with_settings(&path, |settings| {
        settings.histfilesize = Some(2);
    });
    provider.append("w1".to_string()).unwrap();
    provider.append("w2".to_string()).unwrap();
    provider.append("w3".to_string()).unwrap();
    provider.write_history(path.to_str().unwrap()).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "w2\nw3\n");
    assert_eq!(provider.entries().unwrap(), vec!["w1", "w2", "w3"]);
}

#[test]
fn issue660_editor_saves_drop_lines_while_history_option_off() {
    // niubash#660: GNU records a typed line only while the
    // `history` shell option is on (bashhist.c
    // remember_on_history gates maybe_add_history). The editor
    // instance carries the gate; the provider does not — GNU's
    // `history -s` pushes its operand through add_history even
    // while the option is off (verified against bash 5.3.20: the
    // -s entry lands in the list and the file, the typed lines
    // around it do not).
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    let mut provider = RubashHistoryProvider::with_file(100, path.clone());
    // The production sharing: the editor twin is built over the
    // provider's session state (build_line_editor, niubash#773).
    let mut editor =
        LiveFileBackedHistory::with_shared_state(100, provider.shared_state(), provider.ledger());
    editor.set_history_option_gate();
    provider.settings().lock().unwrap().history_enabled = false;

    use ruline::History as _;
    editor
        .save(HistoryItem::from_command_line("secret-while-off"))
        .unwrap();
    assert!(
        !path.exists() || std::fs::read_to_string(&path).unwrap().is_empty(),
        "a line typed while the option is off must not reach the file"
    );
    assert!(provider.entries().unwrap().is_empty());

    // `history -s` (provider append) is not gated.
    provider.append("s-added-while-off".to_string()).unwrap();
    assert_eq!(provider.entries().unwrap(), vec!["s-added-while-off"]);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap_or_default(),
        "",
        "even the ungated -s line is memory-only until a write face (niubash#773)"
    );

    // The option back on: the editor records again — into the
    // same shared list — and the session-end write lands both
    // lines in order.
    provider.settings().lock().unwrap().history_enabled = true;
    editor
        .save(HistoryItem::from_command_line("visible-after-on"))
        .unwrap();
    assert_eq!(
        provider.entries().unwrap(),
        vec!["s-added-while-off", "visible-after-on"]
    );
    drop(editor);
    drop(provider);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "s-added-while-off\nvisible-after-on\n"
    );
}

#[test]
fn issue661_retarget_moves_backing_and_later_saves_follow() {
    // niubash#661: GNU reads HISTFILE at the moment of each
    // operation, so a mid-session redirect moves the stream: the
    // new file takes the session's list, later saves and the
    // session-end write land there, and the old file gains
    // nothing after the switch.
    let temp = tempfile::tempdir().unwrap();
    let a = temp.path().join("histA");
    let b = temp.path().join("histB");
    std::fs::write(&a, "seedA\n").unwrap();
    let mut provider = RubashHistoryProvider::with_file(100, a.clone());
    provider.append("session-line".to_string()).unwrap();
    assert_eq!(
        std::fs::read_to_string(&a).unwrap(),
        "seedA\n",
        "recording is memory-only (niubash#773): the line lands in              the old file at the retarget settle below"
    );

    provider.retarget(b.clone());
    assert_eq!(provider.backing_file(), Some(b.clone()));
    assert_eq!(
        std::fs::read_to_string(&a).unwrap(),
        "seedA\nsession-line\n",
        "the settle flushed the unwritten line to the old file"
    );
    assert_eq!(
        std::fs::read_to_string(&b).unwrap(),
        "seedA\nsession-line\n",
        "the new file holds the session list at switch time"
    );

    provider.append("after-redirect".to_string()).unwrap();
    assert_eq!(
        std::fs::read_to_string(&b).unwrap(),
        "seedA\nsession-line\n",
        "the post-redirect line is memory-only until the session-end write"
    );
    assert_eq!(
        std::fs::read_to_string(&a).unwrap(),
        "seedA\nsession-line\n",
        "the old file gains nothing after the switch"
    );

    // The session-end write (provider Drop) settles in B too.
    drop(provider);
    assert_eq!(
        std::fs::read_to_string(&b).unwrap(),
        "seedA\nsession-line\nafter-redirect\n"
    );
    assert_eq!(
        std::fs::read_to_string(&a).unwrap(),
        "seedA\nsession-line\n"
    );
}

#[test]
fn issue703_gnu_timestamped_file_loads_without_stamp_pollution() {
    // niubash#703, read face: a history file in GNU's timestamped
    // shape (what bash 5.3.20 writes with HISTTIMEFORMAT set —
    // verified against the oracle: every entry preceded by its
    // `#<epoch>` line) loads as entries + stamps, never as
    // stamp pseudo-entries. The second stamp is the ambiguity
    // edge from the oracle probes: a line shaped exactly like a
    // genuine `#1234567890` command is consumed as the FOLLOWING
    // entry's stamp (histfile.c:140 HIST_TIMESTAMP_START tests
    // only `#` + one digit).
    use rubash::api::HistoryProvider as _;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "#1700000001\necho first\n#1234567890\necho second\n").unwrap();
    let mut provider = RubashHistoryProvider::with_file(100, path);
    assert_eq!(provider.entries().unwrap(), ["echo first", "echo second"]);
    assert_eq!(
        provider.entry_timestamps(),
        ["#1700000001", "#1234567890"],
        "stamps stay paired with their entries"
    );

    // A stamp line mid-file (the shape `history -a` produces when
    // it appends stamped entries onto a plain file) is consumed
    // the same way; the unstamped head entry takes a read-time
    // stamp (hist_inittime), never an empty one.
    let path2 = temp.path().join("history2");
    std::fs::write(&path2, "echo plain-first\n#1234567890\necho plain-second\n").unwrap();
    let mut provider2 = RubashHistoryProvider::with_file(100, path2);
    assert_eq!(
        provider2.entries().unwrap(),
        ["echo plain-first", "echo plain-second"]
    );
    let stamps = provider2.entry_timestamps();
    assert_eq!(stamps.len(), 2);
    assert!(
        is_stamp_line(&stamps[0]),
        "unstamped entry takes a read-time stamp: {stamps:?}"
    );
    assert_eq!(stamps[1], "#1234567890");
}

#[test]
fn issue703_write_history_timestamped_emits_stamp_pairs() {
    // niubash#703, write face: with HISTTIMEFORMAT armed, the
    // provider's `history -w` writes two lines per stamped entry
    // (`#<epoch>` + command line) — histfile.c:738
    // history_write_slow, oracle-verified against bash 5.3.20.
    use rubash::api::HistoryProvider as _;
    let temp = tempfile::tempdir().unwrap();
    let backing = temp.path().join("history");
    std::fs::write(
        &backing,
        "#1700000001\necho first\n#1700000002\necho second\n",
    )
    .unwrap();
    let mut provider = RubashHistoryProvider::with_file(100, backing);
    let stamps = provider.entry_timestamps();
    let out = temp.path().join("written");
    provider
        .write_history_timestamped(out.to_str().unwrap(), &stamps)
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(&out).unwrap(),
        "#1700000001\necho first\n#1700000002\necho second\n"
    );
    // The trait's "no channel" signal (empty stamps) keeps the
    // plain face byte-identical.
    let out_plain = temp.path().join("written-plain");
    provider
        .write_history_timestamped(out_plain.to_str().unwrap(), &[])
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(&out_plain).unwrap(),
        "echo first\necho second\n"
    );
}

#[test]
fn issue703_append_history_timestamped_emits_stamp_pairs() {
    // niubash#703, append face: the session's pending lines land
    // in a foreign file as stamp/entry pairs (histfile.c:815
    // history_append), each entry preceded by the stamp captured
    // at its save; a second -a appends nothing (the pending set
    // committed). The entry/stamp alignment contract the engine
    // checks (`entry_timestamps` parallel to `entries`, at least
    // one stamp) holds for the live-recorded lines too.
    use rubash::api::HistoryProvider as _;
    let temp = tempfile::tempdir().unwrap();
    let backing = temp.path().join("history");
    let mut provider = RubashHistoryProvider::with_file(100, backing);
    provider.append("echo one".to_string()).unwrap();
    provider.append("echo two".to_string()).unwrap();
    let stamps = provider.entry_timestamps();
    assert_eq!(stamps.len(), 2);
    assert!(
        stamps.iter().all(|stamp| is_stamp_line(stamp)),
        "every recorded entry carries a stamp: {stamps:?}"
    );

    let foreign = temp.path().join("foreign");
    provider
        .append_history_timestamped(foreign.to_str().unwrap(), &stamps)
        .unwrap();
    let expected = format!("{}\necho one\n{}\necho two\n", stamps[0], stamps[1]);
    assert_eq!(std::fs::read_to_string(&foreign).unwrap(), expected);
    provider
        .append_history_timestamped(foreign.to_str().unwrap(), &stamps)
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(&foreign).unwrap(),
        expected,
        "the pending set committed; nothing is appended twice"
    );
}

#[test]
fn issue703_round_trip_save_load_keeps_pairs() {
    // niubash#703: save through the timestamped write face, load
    // through a fresh provider — entries and stamps stay paired
    // and stamp lines never come back as entries. The foreign
    // `history -r` face (the provider read fallback) pairs them
    // the same way.
    use rubash::api::HistoryProvider as _;
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source");
    std::fs::write(
        &source,
        "#1700000001\necho first\n#1700000002\necho second\n",
    )
    .unwrap();
    let mut provider = RubashHistoryProvider::with_file(100, source);
    let stamps = provider.entry_timestamps();
    let saved = temp.path().join("saved");
    provider
        .write_history_timestamped(saved.to_str().unwrap(), &stamps)
        .unwrap();

    let mut reloaded = RubashHistoryProvider::with_file(100, saved.clone());
    assert_eq!(reloaded.entries().unwrap(), ["echo first", "echo second"]);
    assert_eq!(reloaded.entry_timestamps(), ["#1700000001", "#1700000002"]);

    // `history -r` of the saved file into a memory-only provider
    // (the read fallback's replace path) keeps the same pairings.
    let blocker = temp.path().join("blocker");
    std::fs::write(&blocker, "file, not a dir").unwrap();
    let mut memory = RubashHistoryProvider::with_file(100, blocker.join("history"));
    memory.read_history(saved.to_str().unwrap()).unwrap();
    assert_eq!(memory.entries().unwrap(), ["echo first", "echo second"]);
    assert_eq!(memory.entry_timestamps(), ["#1700000001", "#1700000002"]);
}

#[test]
fn issue703_unarmed_faces_keep_plain_file_bytes() {
    // niubash#703 scope guard: with HISTTIMEFORMAT unset the
    // engine never calls the timestamped faces, and nothing about
    // the plain faces' file bytes changes — saves, -w and -a all
    // write one encoded line per entry, exactly as before the
    // stamp channel was wired. A `#` line that is NOT a stamp
    // line (`#` + non-digit, histfile.c:140) still loads as the
    // entry it is.
    use rubash::api::HistoryProvider as _;
    let temp = tempfile::tempdir().unwrap();
    let backing = temp.path().join("history");
    std::fs::write(&backing, "# not a stamp\necho seed\n").unwrap();
    let mut provider = RubashHistoryProvider::with_file(100, backing.clone());
    assert_eq!(provider.entries().unwrap(), ["# not a stamp", "echo seed"]);
    provider.append("echo live".to_string()).unwrap();
    assert_eq!(
        std::fs::read_to_string(&backing).unwrap(),
        "# not a stamp\necho seed\n",
        "recording writes nothing mid-session (niubash#773); the \
         plain line lands at the write faces below"
    );
    // -a to a foreign file appends this session's pending lines
    // (here only the live one), again as plain lines. This runs
    // BEFORE the -w below: -w commits the pending set, after which
    // -a has nothing to append (and, per histfile.c's append open
    // without O_CREAT, would not create the target either).
    let foreign = temp.path().join("foreign");
    provider.append_history(foreign.to_str().unwrap()).unwrap();
    assert_eq!(std::fs::read_to_string(&foreign).unwrap(), "echo live\n");
    let out = temp.path().join("written");
    provider.write_history(out.to_str().unwrap()).unwrap();
    assert_eq!(
        std::fs::read_to_string(&out).unwrap(),
        "# not a stamp\necho seed\necho live\n"
    );
}

#[test]
fn issue734_armed_session_end_append_writes_stamp_pairs() {
    // niubash#734 x niubash#773: while HISTTIMEFORMAT is armed,
    // the session-end flush's append carries the stamp line
    // (histfile.c: a stamped entry is two file lines) — the same
    // bytes the pre-#773 live sync wrote at record time. The
    // pre-existing plain seed line stays plain: the flush appends
    // only the new tail. A fresh provider over the result pairs
    // the entry with the exact stamp the flush wrote.
    use rubash::api::HistoryProvider as _;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    std::fs::write(&path, "echo seed\n").unwrap();
    let mut provider = provider_with_settings(&path, |settings| {
        settings.histtimeformat_armed = true;
    });
    provider.append("echo live".to_string()).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "echo seed\n",
        "recording writes nothing, armed or not (niubash#773)"
    );

    drop(provider);
    let content = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = content.lines().collect();
    assert_eq!(lines.len(), 3, "seed + stamp/entry pair: {content:?}");
    assert_eq!(lines[0], "echo seed");
    assert!(is_stamp_line(lines[1]), "stamp line: {:?}", lines[1]);
    assert_eq!(lines[2], "echo live");
    let written_stamp = lines[1].to_string();

    let mut reloaded = RubashHistoryProvider::with_file(100, path);
    assert_eq!(reloaded.entries().unwrap(), ["echo seed", "echo live"]);
    assert_eq!(reloaded.entry_timestamps()[1], written_stamp);
}

#[test]
fn issue734_armed_duplicate_writes_stamp_pairs_at_session_end() {
    // niubash#734 x niubash#570/#773: a duplicate of the last line
    // is recorded positionally (the store's record filter drops
    // consecutive duplicates; the positional push keeps it), and
    // while HISTTIMEFORMAT is armed the session-end flush writes
    // each copy as its own stamp/entry pair, the histfile.c
    // append shape.
    use rubash::api::HistoryProvider as _;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    let mut provider = provider_with_settings(&path, |settings| {
        settings.histtimeformat_armed = true;
    });
    provider.append("echo one".to_string()).unwrap();
    provider.append("echo one".to_string()).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap_or_default(),
        "",
        "recording writes nothing, armed or not (niubash#773)"
    );

    drop(provider);
    let content = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = content.lines().collect();
    assert_eq!(lines.len(), 4, "two stamp/entry pairs: {content:?}");
    assert!(is_stamp_line(lines[0]), "stamp line: {:?}", lines[0]);
    assert_eq!(lines[1], "echo one");
    assert!(is_stamp_line(lines[2]), "stamp line: {:?}", lines[2]);
    assert_eq!(lines[3], "echo one");
}

#[test]
fn issue734_armed_exit_flush_writes_stamp_pairs() {
    // niubash#734: a line recorded while the backing was
    // unavailable is written at session end (bashhist.c
    // maybe_save_shell_history: the exit append); while armed it
    // lands as a stamp/entry pair, like the line an earlier
    // session-end flush already wrote. niubash#773: recording is
    // memory-only in the first place — the directory swap stands
    // in for the unavailable backing. The written pair's bytes
    // are restored verbatim before the drop, so the final file
    // must be exactly pair + pair.
    use rubash::api::HistoryProvider as _;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    let mut provider = provider_with_settings(&path, |settings| {
        settings.histtimeformat_armed = true;
    });
    provider.append("echo synced".to_string()).unwrap();
    provider.flush_at_session_end();
    let synced_pair = std::fs::read_to_string(&path).unwrap();
    {
        let lines: Vec<&str> = synced_pair.lines().collect();
        assert_eq!(lines.len(), 2, "flushed pair: {synced_pair:?}");
        assert!(is_stamp_line(lines[0]), "stamp line: {:?}", lines[0]);
        assert_eq!(lines[1], "echo synced");
    }

    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    provider.append("echo lost".to_string()).unwrap();
    assert_eq!(
        provider.entries().unwrap(),
        ["echo synced", "echo lost"],
        "the unsynced line survives in memory"
    );
    std::fs::remove_dir(&path).unwrap();
    std::fs::write(&path, &synced_pair).unwrap();

    drop(provider);
    let content = std::fs::read_to_string(&path).unwrap();
    assert!(
        content.starts_with(&synced_pair),
        "the synced pair is untouched: {content:?}"
    );
    let lines: Vec<&str> = content.lines().collect();
    assert_eq!(lines.len(), 4, "two stamp/entry pairs: {content:?}");
    assert!(is_stamp_line(lines[2]), "stamp line: {:?}", lines[2]);
    assert_eq!(lines[3], "echo lost");
}

#[test]
fn issue734_unarmed_live_and_exit_writes_stay_plain() {
    // niubash#734 scope guard: with HISTTIMEFORMAT unset the
    // host-driven faces keep the exact pre-#734 bytes — a plain
    // line at the first session-end write, and the session-end
    // flush's append of the still-unwritten line is plain too
    // (the #703 unarmed pin guards the engine-driven faces the
    // same way). Same directory swap as the armed exit pin above.
    use rubash::api::HistoryProvider as _;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    let mut provider = RubashHistoryProvider::with_file(100, path.clone());
    provider.append("echo synced".to_string()).unwrap();
    provider.flush_at_session_end();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "echo synced\n");

    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    provider.append("echo lost".to_string()).unwrap();
    std::fs::remove_dir(&path).unwrap();
    std::fs::write(&path, "echo synced\n").unwrap();

    drop(provider);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "echo synced\necho lost\n",
        "unarmed, the exit flush appends the plain line"
    );
}

#[test]
fn histignore_bracket_classes_honor_backslash_escapes() {
    assert!(history_should_ignore("echo ]", "", r"echo [\]]"));
    assert!(!history_should_ignore(r"echo \]", "", r"echo [\]]"));
    assert!(history_should_ignore("echo -", "", r"echo [a\-z]"));
    assert!(!history_should_ignore("echo _", "", r"echo [a\-z]"));
    assert!(!history_should_ignore("echo m", "", r"echo [a\-z]"));
}

#[test]
fn write_pairs_staged_rewrites_via_temp_file_without_leaving_staging_debris() {
    let dir = tempfile::tempdir().expect("tempdir");
    let target = dir.path().join("histfile");
    std::fs::write(&target, b"original-entry\n").expect("seed target");

    let entries = vec!["first".to_string(), "line1\nline2".to_string()];
    let stamps = vec!["#1700000001".to_string(), String::new()];
    write_pairs_staged(&target, &entries, &stamps).expect("staged write succeeds");

    let body = std::fs::read_to_string(&target).expect("read rewritten target");
    assert_eq!(body, "#1700000001\nfirst\nline1<\\n>line2\n");

    let mut names: Vec<String> = std::fs::read_dir(dir.path())
        .expect("read_dir")
        .map(|entry| {
            entry
                .expect("dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    assert_eq!(names, vec!["histfile"]);

    // Failing to rename onto a directory must leave no temporary staging file behind.
    let dir_target = dir.path().join("cannot-replace-dir");
    std::fs::create_dir(&dir_target).expect("create dir target");
    assert!(write_pairs_staged(&dir_target, &entries, &stamps).is_err());
    let mut after_err: Vec<String> = std::fs::read_dir(dir.path())
        .expect("read_dir after err")
        .map(|entry| {
            entry
                .expect("dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    after_err.sort();
    assert_eq!(after_err, vec!["cannot-replace-dir", "histfile"]);
}
