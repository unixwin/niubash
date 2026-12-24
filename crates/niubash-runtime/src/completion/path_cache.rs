// Session-scoped directory listing cache and executable fingerprint
// helpers extracted from `completion/path.rs` (niubash#894).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use crate::completion::CandidateKind;

#[cfg(windows)]
use super::is_pathext_executable;

// ─── Session-scoped directory listings (niubash#747) ─────────────────────
//
// Candidate enumeration used to pay a symlink-following stat(2) for
// EVERY directory entry — the LS_COLORS exec-bit refinement in the old
// `candidate_kind` — plus a fresh `read_dir` for every keystroke the
// editor re-queried with. On ordinary directories that is merely
// wasteful; on virtual trees (/proc, /sys, /dev) and very large
// directories it made Tab completion unusable.
//
// Enumeration now records only what `read_dir` already knows — the
// entry name and its dirent type — and never stats. A session-scoped
// cache keeps the enumerated listing for the (directory + line stem)
// being completed in, so navigation/filter re-queries filter the
// cached names instead of re-walking the directory. The one
// refinement that genuinely needs metadata (the Unix exec bit behind
// the LS_COLORS `ex` kind) is deferred until the candidate list is
// built and sorted, and runs for at most [`EXEC_REFINE_LIMIT`]
// regular-file candidates from the head of the list — the window a
// completion grid can show first. Verdicts are memoized on the cache
// with their metadata fingerprint (niubash#851): a re-query pays the
// one stat to revalidate the fingerprint, and the verdict is only
// recomputed when the fingerprint moved — so the stat stays bounded
// by the refinement window while a mid-session `chmod` is no longer
// invisible to the memo.

/// How many head-of-list regular-file candidates get their exec bit
/// refined (one stat each) per directory listing. A completion grid
/// shows at most a screenful (~100 cells); 128 covers the first
/// screen with margin.
pub(crate) const EXEC_REFINE_LIMIT: usize = 128;

/// How many directory listings one session cache retains. Drilling
/// into a subdirectory and back touches two; four leaves headroom
/// without letting a long session accumulate walks.
const MAX_CACHED_LISTINGS: usize = 4;

/// Identifies the completion session a directory listing belongs to:
/// the shell's current directory plus the input line up to the start
/// of the word being completed. Re-queries while the user types or
/// filters inside one word keep the key; starting a new word or a new
/// command line changes it and retires every cached listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionKey {
    current_dir: PathBuf,
    line_stem: String,
}

impl SessionKey {
    pub fn new(current_dir: PathBuf, line_stem: String) -> Self {
        Self {
            current_dir,
            line_stem,
        }
    }
}

/// A directory entry's kind as the dirent reports it — the only
/// classification enumeration is allowed to make (niubash#747).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListedKind {
    Directory,
    Symlink,
    /// Any other typed entry (regular file, fifo, socket, …).
    Other,
    /// The dirent carried no usable type (`file_type()` errored).
    Unknown,
}

impl ListedKind {
    fn from_file_type(file_type: &fs::FileType) -> Self {
        if file_type.is_dir() {
            ListedKind::Directory
        } else if file_type.is_symlink() {
            ListedKind::Symlink
        } else {
            ListedKind::Other
        }
    }

    /// The LS_COLORS kind this dirent kind alone proves — everything
    /// except `Executable`, which needs the mode bits (a stat).
    pub(super) fn candidate_kind(self) -> CandidateKind {
        match self {
            ListedKind::Directory => CandidateKind::Directory,
            ListedKind::Symlink => CandidateKind::Symlink,
            ListedKind::Other | ListedKind::Unknown => CandidateKind::File,
        }
    }
}

/// One enumerated directory entry: a name and its dirent kind.
#[derive(Debug, Clone)]
pub(crate) struct ListedEntry {
    pub name: String,
    pub kind: ListedKind,
}

/// An enumerated directory: the stat-free name list one session
/// reuses across re-queries.
#[derive(Debug)]
pub struct DirListing {
    entries: Vec<ListedEntry>,
    /// Directory mtime captured just after enumeration; a later
    /// mismatch retires the listing (adding/removing/renaming an
    /// entry bumps it). `None` when the platform reported no mtime —
    /// such a listing is trusted for its session. Filesystems with
    /// coarse mtime granularity can lag one tick behind a same-tick
    /// change; that is the snapshot semantics one completion session
    /// is allowed (procfs membership churn inside a session is the
    /// same accepted case).
    mtime: Option<SystemTime>,
}

impl DirListing {
    pub(crate) fn entries(&self) -> &[ListedEntry] {
        &self.entries
    }

    fn mtime_still_current(&self, dir: &Path) -> bool {
        match self.mtime {
            Some(recorded) => fs::metadata(dir)
                .and_then(|md| md.modified())
                .map(|now| now == recorded)
                .unwrap_or(false),
            None => true,
        }
    }
}

/// Enumerate one directory the stat-free way: names + dirent kinds.
/// `None` when the directory cannot be read at all (the old walk's
/// `read_dir` error case).
fn enumerate_dir(dir: &Path) -> Option<DirListing> {
    let read = fs::read_dir(dir).ok()?;
    let mut entries = Vec::new();
    for entry in read.flatten() {
        let kind = match entry.file_type() {
            Ok(ft) => ListedKind::from_file_type(&ft),
            Err(_) => ListedKind::Unknown,
        };
        entries.push(ListedEntry {
            name: entry.file_name().to_string_lossy().into_owned(),
            kind,
        });
    }
    let mtime = fs::metadata(dir).and_then(|md| md.modified()).ok();
    Some(DirListing { entries, mtime })
}

/// Enumerate without a session cache (contexts built outside the
/// completer's session plumbing, e.g. unit tests).
pub(crate) fn uncached_listing(dir: &Path) -> Option<Arc<DirListing>> {
    enumerate_dir(dir).map(Arc::new)
}

/// The shared directory-listing cache, owned by `CompletionState`
/// and lent to each query through a [`DirCacheHandle`].
#[derive(Debug, Default)]
pub struct DirListingCache {
    session: Option<SessionKey>,
    listings: Vec<(PathBuf, Arc<DirListing>)>,
    /// Memoized exec verdicts with the file fingerprint they were
    /// computed from (niubash#851): a verdict is reused only while
    /// the entry's metadata still matches the fingerprint, so a
    /// `chmod +x` mid-session — which changes the mode but neither
    /// the directory mtime nor the file's mtime/length — is picked
    /// up on the next query instead of serving the stale verdict
    /// until a new word retires the session.
    exec_verdicts: HashMap<(PathBuf, String), (bool, ExecFingerprint)>,
    enumerations: usize,
    metadata_calls: usize,
}

/// The metadata fingerprint one exec verdict was computed from
/// (niubash#851). On Unix it is the entry's (mtime, length, mode):
/// any of the three moving invalidates the verdict. On Windows the
/// verdict is a pure function of the entry NAME (PATHEXT), so the
/// fingerprint is constant and the verdict can never go stale for a
/// fixed key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ExecFingerprint {
    modified: Option<SystemTime>,
    len: u64,
    #[cfg(unix)]
    mode: u32,
}

/// One query's borrow of the shared listing cache, stamped with the
/// session the query belongs to. A session change clears the cache
/// on first touch.
#[derive(Debug, Clone)]
pub struct DirCacheHandle {
    shared: Arc<Mutex<DirListingCache>>,
    session: SessionKey,
}

impl DirCacheHandle {
    /// A standalone handle with its own cache (tests, probes).
    pub fn new(session: SessionKey) -> Self {
        Self {
            shared: Arc::new(Mutex::new(DirListingCache::default())),
            session,
        }
    }

    /// Wrap the completer state's shared cache for one session.
    pub(crate) fn with_shared(shared: Arc<Mutex<DirListingCache>>, session: SessionKey) -> Self {
        Self { shared, session }
    }

    /// The listing for `dir`, enumerating on first use in this
    /// session and reusing it while the directory's mtime holds.
    pub fn listing(&self, dir: &Path) -> Option<Arc<DirListing>> {
        let Ok(mut cache) = self.shared.lock() else {
            // A poisoned lock must not take path completion down:
            // answer uncached.
            return uncached_listing(dir);
        };
        if cache.session.as_ref() != Some(&self.session) {
            cache.session = Some(self.session.clone());
            cache.listings.clear();
            cache.exec_verdicts.clear();
        }
        if let Some(pos) = cache.listings.iter().position(|(d, _)| d == dir) {
            let (_, listing) = cache.listings.remove(pos);
            if listing.mtime_still_current(dir) {
                cache.listings.push((dir.to_path_buf(), listing.clone()));
                return Some(listing);
            }
            // Stale (the directory changed under the session):
            // fall through and re-enumerate.
        }
        let listing = Arc::new(enumerate_dir(dir)?);
        cache.enumerations += 1;
        cache.listings.push((dir.to_path_buf(), listing.clone()));
        if cache.listings.len() > MAX_CACHED_LISTINGS {
            cache.listings.remove(0);
        }
        Some(listing)
    }

    /// The exec verdict for one entry, memoized for the session with
    /// fingerprint revalidation (niubash#851). Computing a verdict is
    /// the ONLY per-entry metadata call left in completion: one stat
    /// per query for entries in the refinement window, with the
    /// verdict itself recomputed only when the entry's (mtime,
    /// length, mode) fingerprint has moved — a directory-mtime check
    /// alone can never see a `chmod`, which is exactly the staleness
    /// this memo used to serve until the session retired.
    pub fn exec_verdict(&self, dir: &Path, name: &str) -> bool {
        let Ok(mut cache) = self.shared.lock() else {
            return entry_is_executable(dir, name);
        };
        if cache.session.as_ref() != Some(&self.session) {
            // Asked outside the listing session: answer uncached
            // rather than polluting another session's memo.
            return entry_is_executable(dir, name);
        }
        let key = (dir.to_path_buf(), name.to_string());
        #[cfg(unix)]
        {
            cache.metadata_calls += 1;
        }
        let (verdict, fingerprint) = entry_exec_snapshot(dir, name);
        if let Some((memoized, memoized_fingerprint)) = cache.exec_verdicts.get(&key) {
            if *memoized_fingerprint == fingerprint {
                return *memoized;
            }
        }
        cache.exec_verdicts.insert(key, (verdict, fingerprint));
        verdict
    }

    /// (enumerations, per-entry metadata calls) so far — the
    /// structural evidence the niubash#747 pins assert on.
    pub fn stats(&self) -> (usize, usize) {
        match self.shared.lock() {
            Ok(cache) => (cache.enumerations, cache.metadata_calls),
            Err(_) => (0, 0),
        }
    }
}

/// Whether the entry at `dir`/`name` is executable, by the same
/// platform rule command resolution uses (niubash#671/#743): on Unix,
/// any execute bit (one stat, symlinks followed); on Windows, a
/// PATHEXT suffix — a pure name check.
pub(crate) fn entry_is_executable(dir: &Path, name: &str) -> bool {
    entry_exec_snapshot(dir, name).0
}

/// One stat of the entry at `dir`/`name`, yielding its exec verdict
/// (the [`entry_is_executable`] rule) together with the
/// [`ExecFingerprint`] the verdict was computed from (niubash#851).
fn entry_exec_snapshot(dir: &Path, name: &str) -> (bool, ExecFingerprint) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        match fs::metadata(dir.join(name)) {
            Ok(md) => {
                let mode = md.permissions().mode();
                (
                    mode & 0o111 != 0,
                    ExecFingerprint {
                        modified: md.modified().ok(),
                        len: md.len(),
                        mode,
                    },
                )
            }
            Err(_) => (
                false,
                ExecFingerprint {
                    modified: None,
                    len: 0,
                    mode: 0,
                },
            ),
        }
    }
    #[cfg(windows)]
    {
        let _ = dir;
        (
            is_pathext_executable(name),
            ExecFingerprint {
                modified: None,
                len: 0,
            },
        )
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (dir, name);
        (
            false,
            ExecFingerprint {
                modified: None,
                len: 0,
            },
        )
    }
}
