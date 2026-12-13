//! The git prompt segment's cache core: platform-independent, and the
//! prompt's single git spawn point (niubash#592 phase one, niubash#685,
//! niubash#643).
//!
//! The segment's data still comes from the user's own `git` — fidelity
//! is the product promise (sparse checkouts, submodules, linked
//! worktrees, partial clones and fsmonitor state can only be answered
//! by the git the user actually runs; the libgit2 prompt silently
//! dropped the branch segment on old-owner repo trees once already).
//! What this layer changes is *when* the answer is computed and *who
//! waits for it*: nobody. A draw only ever reads the cache; the one
//! bounded spawn runs on a scoped background refresh thread.
//!
//! Freshness contract for one worktree's entry — the ruled #592
//! phase-one contract, exactly two inputs:
//!
//!  - **repo fingerprint**: the `.git/HEAD` contents plus the index
//!    file's stat (mtime/size), both read through the gitdir
//!    resolution so linked worktrees and submodules (a `.git` *file*)
//!    fingerprint their own HEAD and index. Branch switches and
//!    staging move one of the two, so the next read notices without
//!    any host cooperation.
//!  - **command-cycle mark**: the host marks the current repository's
//!    entry dirty after each completed interactive command cycle
//!    ([`invalidate_segment_for_cwd`]). A command can rewrite worktree
//!    files without touching HEAD or the index — exactly what the
//!    fingerprint cannot see.
//!
//! An entry is served without a refresh only while its fingerprint
//! still matches and no cycle mark has landed since it was computed.
//! Otherwise the read serves the entry as-is (the previous value, or
//! `None` on a cold cache — the first-draw face is an empty segment,
//! never a wait) and at most one background refresh per worktree
//! recomputes it: at most one spawn per command cycle per repository,
//! and redraw storms inside a cycle cost zero spawns. Worktree edits
//! made entirely outside this shell move neither input, so they are
//! picked up at the next command cycle at the latest — the design's
//! stated bound, deliberately not papered over with a timer: a TTL
//! would spawn on idle redraws, outside the per-cycle budget the
//! design promises.
//!
//! Redraw channel: a landed refresh writes the cache — the value
//! every prompt draw reads — and notifies the landing observers
//! registered with [`add_landing_observer`]. Within a pass, repaints
//! re-read the pass's stamped value (niubash#592 S2): renders never
//! touch the cache. The one mid-pass channel is the host's
//! (niubash#787): the interactive host observes the landing,
//! re-stamps the displayed pass's live Vcs cell in place, and
//! requests a single editor repaint — a host write on the landing
//! thread, not a render read, so the stamp contract holds.
//!
//! Worker hygiene: a refresh thread is scoped to one recompute — it
//! holds no engine lock, touches the cache lock only to store its
//! result, and exits when it lands. Nothing is joined and nothing is
//! parked across prompt sessions, so shell exit never waits on a
//! refresh; a git child outliving its shell is still bounded by the
//! status timeout below.
//!
//! Isolation of the one spawn, one rule per incident: never through a
//! shell (a missing git is an OS error, not a "command not found" on
//! the terminal), stdout piped to a scratch file and stderr discarded
//! (git warnings can never reach the screen), `--no-optional-locks` +
//! `GIT_OPTIONAL_LOCKS=0` (a prompt must never take `index.lock`),
//! `-c core.fsmonitor=false` (a prompt must never start or poke an
//! fsmonitor daemon), `GIT_TERMINAL_PROMPT=0`, no console window, and
//! the child is killed when it outlives the timeout. Outside a
//! repository the segment spawns nothing at all.
//!
//! This module is the platform-independent core the #592 design
//! called for: the Windows product faces (the gitbash factory prompt
//! in `git_prompt`, the segment engine in `prompt_segments`) read
//! through it, and its contract is pinned by the `issue643_*` tests
//! below on every platform.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// Hard bound for the prompt's git call; the child is killed past it. The
/// bound only bites on a pathological repository (a hook that hangs, a dead
/// network share); a healthy `status` finishes far inside it.
const STATUS_TIMEOUT: Duration = Duration::from_millis(2000);

/// Read budget for the status call. Porcelain v2 prints the `# branch.*`
/// headers first, so the head of the stream already answers the prompt; the
/// cap keeps the pipe and the reader bounded even in a repository with tens
/// of thousands of changed entries.
const STATUS_READ_CAP: usize = 8 * 1024;

/// The working tree containing `cwd`, if any: the nearest ancestor holding a
/// `.git` entry — a directory in an ordinary clone, a file in linked
/// worktrees and submodules. Cheaper than asking git, and outside a
/// repository it is the entire cost of the segment: nothing is spawned.
/// A bare repository has no worktree and no `.git` entry inside it, so
/// it resolves to `None` here like any other non-worktree directory.
pub(crate) fn find_worktree(cwd: &Path) -> Option<PathBuf> {
    std::iter::successors(Some(cwd), |dir| dir.parent())
        .find(|dir| {
            let marker = dir.join(".git");
            marker.is_dir() || marker.is_file()
        })
        .map(Path::to_path_buf)
}

/// The git segment of the prompt: `branch` / `branch*` (dirty) / short SHA
/// (detached) — `None` outside a repository, when git is unavailable, or
/// when the last read failed or timed out. Failures are silent by design:
/// the prompt degrades to "no branch" and the terminal stays clean.
///
/// The value comes from the cross-pass cache: this call never spawns on
/// the draw path and never waits — on a cold or stale entry it returns
/// the cached value (or `None`) and a background refresh lands the
/// fresh value for the next call.
pub fn branch_segment(cwd: &Path) -> Option<String> {
    let worktree = find_worktree(cwd)?;
    cached_segment(&worktree)
}

/// What the cache can know about a repository without spawning: the
/// HEAD file's contents (the branch ref or detached oid) and the index
/// file's stat. Both are read through the gitdir resolution so linked
/// worktrees and submodules (a `.git` *file*) fingerprint their own
/// HEAD and index, not the main worktree's.
#[derive(Clone, PartialEq, Eq)]
struct RepoFingerprint {
    head: Option<String>,
    index: Option<(std::time::SystemTime, u64)>,
}

/// Resolve a worktree's gitdir: the `.git` directory itself, or the
/// target of a `.git` file's `gitdir:` line (linked worktrees,
/// submodules), relative to the worktree when spelled relative.
fn resolve_gitdir(worktree: &Path) -> Option<PathBuf> {
    let dot = worktree.join(".git");
    if dot.is_dir() {
        return Some(dot);
    }
    let text = std::fs::read_to_string(&dot).ok()?;
    let target = text.trim().strip_prefix("gitdir:")?.trim();
    let path = Path::new(target);
    Some(if path.is_absolute() {
        path.to_path_buf()
    } else {
        worktree.join(path)
    })
}

/// Resolve a gitdir's commondir (the shared `.git` for linked
/// worktrees; the gitdir itself when no `commondir` file exists).
fn resolve_commondir(gitdir: &Path) -> PathBuf {
    if let Ok(text) = std::fs::read_to_string(gitdir.join("commondir")) {
        let target = text.trim();
        let path = Path::new(target);
        if path.is_absolute() {
            return path.to_path_buf();
        }
        return gitdir.join(path);
    }
    gitdir.to_path_buf()
}

/// Fingerprint the repository at `worktree`. The index is per-worktree
/// state, so its stat is taken at the gitdir first; the commondir is
/// the fallback for layouts that keep it there. A missing index (a
/// fresh `git init` has none) fingerprints as `None`.
fn repo_fingerprint(worktree: &Path) -> RepoFingerprint {
    let Some(gitdir) = resolve_gitdir(worktree) else {
        return RepoFingerprint {
            head: None,
            index: None,
        };
    };
    let head = std::fs::read_to_string(gitdir.join("HEAD"))
        .ok()
        .map(|text| text.trim().to_string());
    let stat = |path: PathBuf| {
        std::fs::metadata(path)
            .ok()
            .and_then(|meta| meta.modified().ok().map(|mtime| (mtime, meta.len())))
    };
    let index =
        stat(gitdir.join("index")).or_else(|| stat(resolve_commondir(&gitdir).join("index")));
    RepoFingerprint { head, index }
}

struct CachedSegment {
    /// The segment body exactly as `branch_segment` returns it; a
    /// stored `None` is a computed result ("no segment": git missing,
    /// failed or timed out), not a missing value.
    value: Option<String>,
    fingerprint: RepoFingerprint,
    /// Bumped by every command-cycle invalidation that lands while
    /// this entry lives; a refresh records the count it started under
    /// and only clears `dirty` when the count is unchanged on landing,
    /// so an invalidation mid-refresh is never lost.
    cycles: u64,
    dirty: bool,
    refreshing: bool,
}

#[derive(Default)]
struct SegmentCache {
    entries: std::collections::HashMap<PathBuf, CachedSegment>,
}

static SEGMENT_CACHE: std::sync::LazyLock<(std::sync::Mutex<SegmentCache>, std::sync::Condvar)> =
    std::sync::LazyLock::new(|| {
        (
            std::sync::Mutex::new(SegmentCache::default()),
            std::sync::Condvar::new(),
        )
    });

fn segment_cache_lock() -> std::sync::MutexGuard<'static, SegmentCache> {
    SEGMENT_CACHE
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Serve the segment for `worktree` from the cache, launching one
/// background refresh when the entry is cold or stale. Never blocks on
/// git; the only file inspection is the fingerprint (see above).
fn cached_segment(worktree: &Path) -> Option<String> {
    let fingerprint = repo_fingerprint(worktree);
    let mut launch: Option<(RepoFingerprint, u64)> = None;
    let value = {
        let mut cache = segment_cache_lock();
        match cache.entries.get_mut(worktree) {
            Some(entry) => {
                let fresh = !entry.dirty && entry.fingerprint == fingerprint;
                if !fresh && !entry.refreshing {
                    entry.refreshing = true;
                    launch = Some((fingerprint, entry.cycles));
                }
                entry.value.clone()
            }
            None => {
                cache.entries.insert(
                    worktree.to_path_buf(),
                    CachedSegment {
                        value: None,
                        fingerprint: fingerprint.clone(),
                        cycles: 0,
                        dirty: true,
                        refreshing: true,
                    },
                );
                launch = Some((fingerprint, 0));
                None
            }
        }
    };
    if let Some((fingerprint, cycles)) = launch {
        launch_refresh(worktree.to_path_buf(), fingerprint, cycles);
    }
    value
}

/// Live refresh threads per worktree right now (test builds only):
/// the worker hygiene gauge — a refresh thread exists only between
/// its launch and its landing, so a worktree's count returns to zero
/// whenever its refreshes have all landed, however many prompt
/// sessions have come and gone. Keyed per worktree like the spawn
/// counter below, so parallel tests never pollute each other's gauge.
#[cfg(test)]
static LIVE_REFRESHES: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<PathBuf, usize>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

/// Number of refresh threads currently running for `worktree` (test
/// builds only).
#[cfg(test)]
pub(crate) fn live_refresh_count(worktree: &Path) -> usize {
    LIVE_REFRESHES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(worktree)
        .copied()
        .unwrap_or(0)
}

#[cfg(test)]
struct LiveRefreshGuard(PathBuf);

#[cfg(test)]
impl LiveRefreshGuard {
    fn start(worktree: &Path) -> Self {
        let mut counts = LIVE_REFRESHES
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *counts.entry(worktree.to_path_buf()).or_insert(0) += 1;
        Self(worktree.to_path_buf())
    }
}

#[cfg(test)]
impl Drop for LiveRefreshGuard {
    fn drop(&mut self) {
        let mut counts = LIVE_REFRESHES
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(count) = counts.get_mut(&self.0) {
            *count = count.saturating_sub(1);
        }
    }
}

/// Recompute one worktree's segment on a detached thread. The thread
/// holds no engine lock and touches the cache lock only to store its
/// result; the spawn inside `read_status` keeps every isolation rule
/// from the module docs.
fn launch_refresh(worktree: PathBuf, fingerprint: RepoFingerprint, cycles: u64) {
    // The closure takes `worktree`; the spawn-failure fallback below
    // still needs the key, so keep a clone for it.
    let fallback_key = worktree.clone();
    let spawned = std::thread::Builder::new()
        .name("niu-git-prompt-refresh".to_string())
        .spawn(move || {
            #[cfg(test)]
            let _live = LiveRefreshGuard::start(&worktree);
            let computed = read_status(&worktree).map(|(name, status_dirty)| {
                if status_dirty {
                    format!("{name}*")
                } else {
                    name
                }
            });
            // The refresh proper ends at the store below: in test
            // builds the live-refresh gauge stops counting here, so
            // the niubash#643 no-leak pin measures recompute threads
            // exactly as it did before the landing publication
            // existed. The gauge guard is dropped BEFORE the store
            // and notify, so wait_for_segment_cache_idle returning
            // implies the gauge is already back at zero - dropping
            // after the notify let the waiter read the gauge before
            // this thread's drop ran (a contention-only flake on
            // loaded runners). The publication below is host-channel
            // work on this same thread and exits with it; nothing is
            // parked.
            #[cfg(test)]
            drop(_live);
            let landed = {
                let mut cache = segment_cache_lock();
                let mut landed = None;
                if let Some(entry) = cache.entries.get_mut(&worktree) {
                    entry.value = computed;
                    entry.fingerprint = fingerprint;
                    entry.dirty = entry.cycles != cycles;
                    entry.refreshing = false;
                    landed = Some(entry.value.clone());
                }
                SEGMENT_CACHE.1.notify_all();
                landed
            };
            // niubash#787: a landing is published to the registered
            // observers (the interactive host's idle-repaint channel)
            // after the value is stored and the cache lock released:
            // an observer may read the cache, and must never run
            // under its lock.
            if let Some(value) = landed {
                notify_landing_observers(&worktree, &value);
            }
        });
    if spawned.is_err() {
        // The refresh could not start; unstick the entry so a later
        // pass retries instead of waiting on a landing that never
        // comes.
        let mut cache = segment_cache_lock();
        if let Some(entry) = cache.entries.get_mut(&fallback_key) {
            entry.refreshing = false;
        }
        SEGMENT_CACHE.1.notify_all();
    }
}

/// The one landing-observer shape: a cheap, non-blocking callback
/// handed the worktree a refresh landed for and the value it stored.
pub(crate) type LandingObserver = std::sync::Arc<dyn Fn(&Path, &Option<String>) + Send + Sync>;

/// Observers notified every time a refresh lands a value in the
/// cache (niubash#787): the interactive host's idle-repaint channel
/// subscribes here so a landing can re-stamp the displayed prompt
/// pass and request one editor repaint. Observers run on the
/// refresh thread, after the value is stored and the cache lock
/// released; they must be cheap and must never wait on the cache.
static LANDING_OBSERVERS: std::sync::Mutex<Vec<LandingObserver>> =
    std::sync::Mutex::new(Vec::new());

/// Register a landing observer. Registering the same observer
/// instance twice is a no-op (the host re-registers on every editor
/// build with one shared closure).
pub(crate) fn add_landing_observer(observer: LandingObserver) {
    let mut observers = LANDING_OBSERVERS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !observers
        .iter()
        .any(|o| std::sync::Arc::ptr_eq(o, &observer))
    {
        observers.push(observer);
    }
}

fn notify_landing_observers(worktree: &Path, value: &Option<String>) {
    let observers = LANDING_OBSERVERS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    for observer in observers {
        observer(worktree, value);
    }
}

/// Mark the cached segment for the repository containing `cwd` dirty:
/// the host's command-cycle invalidation (see the freshness contract
/// above). A repository with no entry needs no mark — its next pass
/// computes cold anyway. Called on every platform since niubash#842
/// un-gated the host's per-line invalidation.
pub(crate) fn invalidate_segment_for_cwd(cwd: &Path) {
    let Some(worktree) = find_worktree(cwd) else {
        return;
    };
    let mut cache = segment_cache_lock();
    if let Some(entry) = cache.entries.get_mut(&worktree) {
        entry.cycles += 1;
        entry.dirty = true;
    }
}

/// The cache key `branch_segment` resolves for a path (test builds
/// only): probes key their spawn counts by the resolved worktree,
/// never by a fixture path's own spelling. Its consumers key through
/// the Windows prompt face (`git_prompt`'s re-export), so on other
/// platforms it has no caller in this crate's own tests.
#[cfg(test)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn worktree_key_for(cwd: &Path) -> Option<PathBuf> {
    find_worktree(cwd)
}

/// Block until no worktree has a refresh in flight (test builds only):
/// the deterministic landing point for cache assertions — event-driven
/// on the cache condvar, never a sleep or a poll.
#[cfg(test)]
pub(crate) fn wait_for_segment_cache_idle(timeout: Duration) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    let mut cache = segment_cache_lock();
    loop {
        if cache.entries.values().all(|entry| !entry.refreshing) {
            return true;
        }
        let now = std::time::Instant::now();
        if now >= deadline {
            return false;
        }
        let (guard, _) = SEGMENT_CACHE
            .1
            .wait_timeout(cache, deadline - now)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache = guard;
    }
}

// Spawn counter for the niubash#592/#643 acceptance probes (test builds
// only): `read_status` is the prompt's only git spawn point and runs
// exactly once per spawn, so counting its entries counts prompt git
// spawns exactly. The count is kept per worktree: the spawn runs on a
// refresh thread, not the caller's, so a thread-local count cannot see
// it — and per-worktree keys keep parallel tests isolated exactly as a
// thread-local count would, because every probe drives its own fixture
// repository. Production builds carry no counter.
#[cfg(test)]
static READ_STATUS_CALLS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<PathBuf, usize>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

/// Number of `read_status` calls for `worktree` so far (test builds
/// only).
#[cfg(test)]
pub(crate) fn read_status_call_count(worktree: &Path) -> usize {
    READ_STATUS_CALLS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(worktree)
        .copied()
        .unwrap_or(0)
}

/// One read-only `git status` for the prompt, with every isolation rule from
/// the module docs applied. Returns the branch name (or detached short SHA)
/// plus whether anything is dirty.
/// niubash#852: the scratch-file failure diagnostic for
/// [`read_status`] — emitted at most once per process, because the
/// prompt refresh would otherwise repeat it on every prompt. A
/// scratch that cannot be created or re-opened means the git
/// segment is missing for an environmental reason; that must not be
/// indistinguishable from a healthy empty segment.
static SCRATCH_FAILURE_WARNED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn warn_scratch_failure_once(action: &str, scratch: &Path, err: &std::io::Error) {
    if !SCRATCH_FAILURE_WARNED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        log::warn!(
            "git prompt segment: could not {action} the status scratch file {}: {err}; \
             the segment will stay empty until the scratch directory is usable",
            scratch.display()
        );
    }
}

fn read_status(worktree: &Path) -> Option<(String, bool)> {
    #[cfg(test)]
    {
        let mut counts = READ_STATUS_CALLS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *counts.entry(worktree.to_path_buf()).or_insert(0) += 1;
    }
    // stdout goes to a scratch file, not a pipe: a pipe needs either a drain
    // thread (whose hand-off costs a scheduler quantum on Windows, ~15 ms,
    // which would double the segment) or risks wedging the child once it
    // writes past the pipe buffer. The wait below is a precise Win32 wait on
    // the process handle, so nothing polls either. The per-call sequence
    // keeps concurrent refreshes (two repositories in one session) out of
    // each other's scratch.
    static SCRATCH_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SCRATCH_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let scratch =
        std::env::temp_dir().join(format!("niu-prompt-git-{}-{}.out", std::process::id(), seq));
    let mut command = Command::new("git");
    command
        // Never start or refresh an fsmonitor daemon from a prompt: those
        // daemons outlive the shell and hold handles on the installation's
        // own binaries.
        .arg("-c")
        .arg("core.fsmonitor=false")
        // GIT_OPTIONAL_LOCKS=0 as a flag: a prompt must never take
        // index.lock or refresh the index (oh-my-zsh documents the same
        // rule for its prompt wrapper).
        .arg("--no-optional-locks")
        .args(["status", "--porcelain=v2", "--branch"])
        .current_dir(worktree)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        // Discarded, not inherited: a broken repository, a dubious-ownership
        // refusal or a hook's chatter must never reach the screen.
        .stderr(Stdio::null())
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0");
    // Deliberately no CREATE_NO_WINDOW: it makes Windows allocate a fresh
    // hidden console for the child, measured at ~28 ms per prompt (21 ms ->
    // 50 ms for the whole call), which doubles the segment. A console child
    // inherits this shell's console and shows no window — and niu is a console
    // program by design (ConPTY and Windows Terminal included), so the flag
    // would only help a console-less parent that cannot run niu anyway.
    // GetConsoleWindow() is not a usable guard here: under ConPTY it reports
    // no window, which would put the cost straight back on the default path.
    let sink = match std::fs::File::create(&scratch) {
        Ok(file) => file,
        Err(err) => {
            // niubash#852: an unusable scratch file is a broken
            // environment, not a healthy empty segment — say so once
            // instead of returning the same silent None a clean
            // non-repository read produces.
            warn_scratch_failure_once("create", &scratch, &err);
            return None;
        }
    };
    command.stdout(Stdio::from(sink));
    crate::console_guard::suppress_orphan_console(&mut command);
    let mut child = match command.spawn() {
        Ok(child) => {
            crate::console_guard::adopt_orphan_console(child.id());
            child
        }
        Err(_) => {
            let _ = std::fs::remove_file(&scratch);
            return None;
        }
    };
    let finished = wait_with_timeout(&mut child, STATUS_TIMEOUT);
    if !finished {
        let _ = child.kill();
    }
    let _ = child.wait();
    // Bounded read: the branch headers are at the front of the stream, so a
    // capped read still answers even in a repository with tens of thousands
    // of changed entries.
    let bytes = {
        use std::io::Read;
        let mut buffer = Vec::with_capacity(STATUS_READ_CAP);
        match std::fs::File::open(&scratch) {
            Ok(file) => {
                let _ = file.take(STATUS_READ_CAP as u64).read_to_end(&mut buffer);
            }
            Err(err) => {
                // niubash#852: unreadable scratch masqueraded as a
                // healthy empty segment (empty buffer → parse →
                // None). Warn once and answer "no segment" openly;
                // an opened-but-empty scratch still parses quietly
                // below, which IS the healthy-empty case.
                warn_scratch_failure_once("open", &scratch, &err);
                let _ = std::fs::remove_file(&scratch);
                return None;
            }
        }
        buffer
    };
    let _ = std::fs::remove_file(&scratch);
    if !finished {
        return None;
    }
    parse_status(&bytes)
}

/// Wait for `child` to exit, up to `timeout`. Returns whether it exited by
/// itself; a timeout leaves the child running for the caller to kill.
///
/// Win32 `WaitForSingleObject` wakes the instant the process exits — polling
/// `try_wait` in a sleep loop costs a scheduler quantum (~15 ms) per hop on
/// Windows, which would double the segment's cost.
/// niubash#847: the Win32 wait predicate, factored pure so it is
/// pinned on every platform even though only the Windows wait
/// consumes it: a wait counts as "the child finished" ONLY on
/// `WAIT_OBJECT_0` (0). The pre-fix predicate was
/// `status == WAIT_OBJECT_0 || status != WAIT_TIMEOUT` — every
/// non-timeout status, including `WAIT_FAILED` (0xFFFFFFFF, a failed
/// wait on a broken handle) and `WAIT_ABANDONED_0`, counted as
/// finished, so the caller skipped its kill and blocked in
/// `child.wait()` unboundedly on a possibly-wedged git; the refresh
/// thread parked forever, `entry.refreshing` stayed true, and that
/// worktree's segment served its stale value for the whole session.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn wait_status_is_finished(status: u32) -> bool {
    status == 0 // WAIT_OBJECT_0
}

fn wait_with_timeout(child: &mut std::process::Child, timeout: Duration) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::HANDLE;
        use windows_sys::Win32::System::Threading::WaitForSingleObject;
        let handle = child.as_raw_handle() as HANDLE;
        // SAFETY: `handle` is the live process handle owned by `child`.
        let status = unsafe { WaitForSingleObject(handle, timeout.as_millis() as u32) };
        // niubash#847 / deep-audit A4-07 (same defect, both waves): only
        // WAIT_OBJECT_0 means "exited" — the factored predicate above
        // carries the rule and its cross-platform pin.
        wait_status_is_finished(status)
    }
    #[cfg(not(windows))]
    {
        let deadline = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < deadline {
            if let Ok(Some(_)) = child.try_wait() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        false
    }
}

/// Parse `git status --porcelain=v2 --branch` output:
///
/// ```text
/// # branch.oid <oid>|(initial)
/// # branch.head <name>|(detached)
/// 1 <XY> … | 2 … | u … | ? …
/// ```
///
/// The branch headers come first, so a capped read still answers. Any status
/// entry (tracked, renamed/copied, unmerged, untracked) marks the segment
/// dirty — the same set libgit2 was asked for before. A detached HEAD renders
/// the short SHA, and an unborn branch (fresh `git init`, where the previous
/// implementation showed nothing at all because libgit2's `head()` errors)
/// renders its branch name the way Git Bash does.
pub(crate) fn parse_status(bytes: &[u8]) -> Option<(String, bool)> {
    let text = String::from_utf8_lossy(bytes);
    let mut head: Option<&str> = None;
    let mut oid: Option<&str> = None;
    let mut dirty = false;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("# branch.oid ") {
            oid = Some(rest.trim());
        } else if let Some(rest) = line.strip_prefix("# branch.head ") {
            head = Some(rest.trim());
        } else if line.starts_with("1 ")
            || line.starts_with("2 ")
            || line.starts_with("u ")
            || line.starts_with("? ")
        {
            dirty = true;
        }
    }
    let name = match head? {
        "(detached)" => {
            let oid = oid?;
            if oid == "(initial)" {
                return None;
            }
            oid.chars().take(7).collect()
        }
        name if !name.is_empty() => name.to_string(),
        _ => return None,
    };
    Some((name, dirty))
}

#[cfg(test)]
#[path = "git_prompt_cache_tests.rs"]
mod tests;
