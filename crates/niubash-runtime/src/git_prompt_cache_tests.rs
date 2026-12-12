use super::*;

/// (worktree, landed value) pairs a test landing observer records.
type LandedLog = std::sync::Arc<std::sync::Mutex<Vec<(PathBuf, Option<String>)>>>;

/// Fixtures are real repositories: the segment reads the user's git,
/// so the tests drive the same path production does. A `false` means
/// git is not on PATH; the fixture then aborts quietly instead of
/// failing a machine that has no git.
fn git(dir: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// Same as `git`, but through an explicit git binary (the shim test
/// drives fixture plumbing through the real git so its PATH window
/// only ever sees prompt spawns in the log).
#[cfg(unix)]
fn git_with(binary: &Path, dir: &Path, args: &[&str]) -> bool {
    Command::new(binary)
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn init_repo(dir: &Path) -> bool {
    git(dir, &["init", "--quiet", "--initial-branch=main", "."])
}

fn repo_with_commit(dir: &Path) -> bool {
    init_repo(dir)
        && git(dir, &["add", "-A"])
        && git(dir, &["commit", "--quiet", "--allow-empty", "-m", "init"])
}

/// Drive one segment read to its settled value: the first call only
/// triggers the background refresh, so wait for the landing
/// (event-driven, never a poll), then read again.
fn settled_segment(dir: &Path) -> Option<String> {
    let _ = branch_segment(dir);
    assert!(
        wait_for_segment_cache_idle(Duration::from_secs(30)),
        "the segment refresh must land"
    );
    branch_segment(dir)
}

fn spawns(worktree: &Path) -> usize {
    read_status_call_count(worktree)
}

fn git_stdout(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match output {
        Ok(output) if output.status.success() => {
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        }
        _ => String::new(),
    }
}

/// niubash#847: only WAIT_OBJECT_0 means the child finished.
/// WAIT_FAILED (the wedged-handle shape) and WAIT_ABANDONED must
/// take the kill path, never the "finished" path. This predicate
/// is the whole fix; the Windows caller cannot be exercised from
/// a non-Windows build, so the predicate is pinned here on every
/// platform and the Windows wait itself is CI-verified.
#[test]
fn issue847_only_wait_object_0_counts_as_finished() {
    assert!(wait_status_is_finished(0), "WAIT_OBJECT_0");
    assert!(!wait_status_is_finished(258), "WAIT_TIMEOUT");
    assert!(!wait_status_is_finished(0xFFFF_FFFF), "WAIT_FAILED");
    assert!(!wait_status_is_finished(0x80), "WAIT_ABANDONED_0");
}

// ---- niubash#643: the #592 phase-one contract, pinned on the
// platform-independent core (the #685 cache tests, re-pinned under
// this issue, plus the faces the audit found unpinned). Every count
// below is a spawn count — the platform-independent evidence.

#[test]
fn issue643_first_draw_before_fill_is_empty_then_lands() {
    // The design's first-draw face: a cold entry draws an empty
    // segment rather than waiting for git; the value lands
    // asynchronously for the next draw.
    let tmp = tempfile::tempdir().unwrap();
    if !repo_with_commit(tmp.path()) {
        return;
    }
    assert_eq!(
        branch_segment(tmp.path()),
        None,
        "a cold cache serves no segment instead of waiting"
    );
    assert!(wait_for_segment_cache_idle(Duration::from_secs(30)));
    assert_eq!(spawns(tmp.path()), 1, "the cold draw costs one spawn");
    assert_eq!(branch_segment(tmp.path()).as_deref(), Some("main"));
}

#[test]
fn issue787_landing_notifies_observers_once_with_the_landed_value() {
    // niubash#787: the idle-repaint channel's source — a landing
    // publishes (worktree, landed value) to the registered
    // observers exactly once, and observing costs no spawn.
    let tmp = tempfile::tempdir().unwrap();
    if !repo_with_commit(tmp.path()) {
        return;
    }
    let seen: LandedLog = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    // niubash#789 test-face fix: the notice is published on the
    // refresh thread AFTER the store, outside the cache lock (see
    // launch_refresh — an observer may read the cache and must
    // never run under its lock), so cache-idle, the store's
    // visibility point, can be observed before the notice itself
    // lands. On Windows the woken test thread won that race 6/7
    // serial runs and the assert read an empty log. The recorder
    // therefore also signals this condvar and the test waits for
    // its own record (event-driven, never a poll) before pinning
    // the exact contents.
    let landed = std::sync::Arc::new((std::sync::Mutex::new(()), std::sync::Condvar::new()));
    let recorder = {
        let seen = seen.clone();
        let landed = landed.clone();
        std::sync::Arc::new(move |worktree: &Path, value: &Option<String>| {
            seen.lock()
                .unwrap()
                .push((worktree.to_path_buf(), value.clone()));
            let _guard = landed.0.lock().unwrap();
            landed.1.notify_all();
        }) as LandingObserver
    };
    add_landing_observer(recorder);
    assert_eq!(
        branch_segment(tmp.path()),
        None,
        "a cold cache serves no segment instead of waiting"
    );
    assert!(wait_for_segment_cache_idle(Duration::from_secs(30)));
    {
        let mut guard = landed.0.lock().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            if seen
                .lock()
                .unwrap()
                .iter()
                .any(|(worktree, _)| worktree == tmp.path())
            {
                break;
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                break; // the exactness assert below reports the empty log
            }
            let (next, _) = landed
                .1
                .wait_timeout(guard, deadline - now)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard = next;
        }
    }
    let mine: Vec<Option<String>> = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|(worktree, _)| worktree == tmp.path())
        .map(|(_, value)| value.clone())
        .collect();
    assert_eq!(
        mine,
        vec![Some("main".to_string())],
        "exactly one landing notice, carrying the landed value"
    );
    assert_eq!(spawns(tmp.path()), 1, "observing a landing spawns nothing");
}

#[test]
fn issue643_twenty_redraws_after_settle_spawn_zero() {
    // The design's headline count: redraws inside a repository,
    // with an unchanged fingerprint and no command cycle in
    // between, never spawn — twenty in a row here.
    let tmp = tempfile::tempdir().unwrap();
    if !repo_with_commit(tmp.path()) {
        return;
    }
    assert_eq!(settled_segment(tmp.path()).as_deref(), Some("main"));
    for _ in 0..20 {
        assert_eq!(branch_segment(tmp.path()).as_deref(), Some("main"));
    }
    assert_eq!(
        spawns(tmp.path()),
        1,
        "fingerprint-fresh redraws never spawn"
    );
}

#[test]
fn issue643_command_cycle_costs_one_spawn_and_dirty_flip_follows() {
    let tmp = tempfile::tempdir().unwrap();
    if !repo_with_commit(tmp.path()) {
        return;
    }
    std::fs::write(tmp.path().join("tracked.txt"), b"v1").unwrap();
    if !git(tmp.path(), &["add", "tracked.txt"])
        || !git(tmp.path(), &["commit", "--quiet", "-m", "add"])
    {
        return;
    }
    assert_eq!(settled_segment(tmp.path()).as_deref(), Some("main"));
    assert_eq!(spawns(tmp.path()), 1);
    // A worktree edit the fingerprint cannot see (it moves neither
    // HEAD nor the index), then the host's command-cycle mark.
    std::fs::write(tmp.path().join("tracked.txt"), b"v2").unwrap();
    invalidate_segment_for_cwd(tmp.path());
    // The stale value is served while the refresh runs — the read
    // never waits for the new state.
    assert_eq!(branch_segment(tmp.path()).as_deref(), Some("main"));
    assert!(wait_for_segment_cache_idle(Duration::from_secs(30)));
    assert_eq!(
        spawns(tmp.path()),
        2,
        "one command cycle costs exactly one background spawn"
    );
    assert_eq!(branch_segment(tmp.path()).as_deref(), Some("main*"));
    // The flip back to clean follows the same one-spawn cycle.
    std::fs::write(tmp.path().join("tracked.txt"), b"v1").unwrap();
    invalidate_segment_for_cwd(tmp.path());
    let _ = branch_segment(tmp.path());
    assert!(wait_for_segment_cache_idle(Duration::from_secs(30)));
    assert_eq!(spawns(tmp.path()), 3);
    assert_eq!(branch_segment(tmp.path()).as_deref(), Some("main"));
}

#[test]
fn issue643_inflight_refresh_dedups_and_marks_are_never_lost() {
    let tmp = tempfile::tempdir().unwrap();
    if !repo_with_commit(tmp.path()) {
        return;
    }
    assert_eq!(settled_segment(tmp.path()).as_deref(), Some("main"));
    assert_eq!(spawns(tmp.path()), 1);
    // Cycle A: the mark launches one refresh; a storm of reads
    // while it is in flight must not launch another.
    invalidate_segment_for_cwd(tmp.path());
    for _ in 0..10 {
        let _ = branch_segment(tmp.path());
    }
    // Cycle B lands mid-flight (if the flight is still out): the
    // mark is recorded in the entry's cycle count, so the landing
    // must not clear the dirty bit — one more refresh follows, and
    // reads after it are hits again. If cycle A's refresh already
    // landed, cycle B simply costs its own single refresh; either
    // way the total is bounded by one spawn per cycle.
    invalidate_segment_for_cwd(tmp.path());
    let _ = branch_segment(tmp.path());
    assert!(wait_for_segment_cache_idle(Duration::from_secs(30)));
    let _ = branch_segment(tmp.path());
    assert!(wait_for_segment_cache_idle(Duration::from_secs(30)));
    let total = spawns(tmp.path());
    assert!(
        (2..=3).contains(&total),
        "one spawn per command cycle, never more: total={total}"
    );
    assert_eq!(branch_segment(tmp.path()).as_deref(), Some("main"));
    let settled_at = spawns(tmp.path());
    for _ in 0..5 {
        let _ = branch_segment(tmp.path());
    }
    assert_eq!(
        spawns(tmp.path()),
        settled_at,
        "once the marks are drained, reads are hits"
    );
}

#[test]
fn issue643_head_move_by_checkout_invalidates_by_fingerprint() {
    let tmp = tempfile::tempdir().unwrap();
    if !repo_with_commit(tmp.path()) {
        return;
    }
    assert_eq!(settled_segment(tmp.path()).as_deref(), Some("main"));
    if !git(tmp.path(), &["switch", "--quiet", "-c", "side"]) {
        return;
    }
    // No command-cycle mark: the fingerprint alone notices HEAD
    // moving, triggers one refresh, and the settled value follows.
    let _ = branch_segment(tmp.path());
    assert!(wait_for_segment_cache_idle(Duration::from_secs(30)));
    assert_eq!(spawns(tmp.path()), 2);
    assert_eq!(branch_segment(tmp.path()).as_deref(), Some("side"));
}

#[test]
fn issue643_staging_and_commit_each_cost_one_background_spawn() {
    let tmp = tempfile::tempdir().unwrap();
    if !repo_with_commit(tmp.path()) {
        return;
    }
    assert_eq!(settled_segment(tmp.path()).as_deref(), Some("main"));
    assert_eq!(spawns(tmp.path()), 1);
    // Staging rewrites the index (its stat moves) without touching
    // HEAD: the fingerprint alone must notice, once.
    std::fs::write(tmp.path().join("staged.txt"), b"x").unwrap();
    if !git(tmp.path(), &["add", "staged.txt"]) {
        return;
    }
    let _ = branch_segment(tmp.path());
    assert!(wait_for_segment_cache_idle(Duration::from_secs(30)));
    assert_eq!(spawns(tmp.path()), 2, "staging costs exactly one spawn");
    assert_eq!(branch_segment(tmp.path()).as_deref(), Some("main*"));
    // The commit moves the repository on (the index is rewritten
    // with the recorded tree): one more refresh, back to clean.
    if !git(tmp.path(), &["commit", "--quiet", "-m", "stage it"]) {
        return;
    }
    let _ = branch_segment(tmp.path());
    assert!(wait_for_segment_cache_idle(Duration::from_secs(30)));
    assert_eq!(spawns(tmp.path()), 3, "the commit costs exactly one spawn");
    assert_eq!(branch_segment(tmp.path()).as_deref(), Some("main"));
}

#[test]
fn issue643_unstage_and_restore_invalidate_by_fingerprint() {
    let tmp = tempfile::tempdir().unwrap();
    if !init_repo(tmp.path()) {
        return;
    }
    std::fs::write(tmp.path().join("tracked.txt"), b"v1").unwrap();
    if !git(tmp.path(), &["add", "tracked.txt"])
        || !git(tmp.path(), &["commit", "--quiet", "-m", "add"])
    {
        return;
    }
    assert_eq!(settled_segment(tmp.path()).as_deref(), Some("main"));
    assert_eq!(spawns(tmp.path()), 1);
    // Worktree edit: only the cycle mark can see it.
    std::fs::write(tmp.path().join("tracked.txt"), b"v2").unwrap();
    invalidate_segment_for_cwd(tmp.path());
    let _ = branch_segment(tmp.path());
    assert!(wait_for_segment_cache_idle(Duration::from_secs(30)));
    assert_eq!(spawns(tmp.path()), 2);
    assert_eq!(branch_segment(tmp.path()).as_deref(), Some("main*"));
    // Stage it: the index stat moves.
    if !git(tmp.path(), &["add", "tracked.txt"]) {
        return;
    }
    let _ = branch_segment(tmp.path());
    assert!(wait_for_segment_cache_idle(Duration::from_secs(30)));
    assert_eq!(spawns(tmp.path()), 3);
    assert_eq!(branch_segment(tmp.path()).as_deref(), Some("main*"));
    // Unstage + restore (`reset --hard` rewrites the index and the
    // file): the fingerprint notices again, and the star goes away.
    if !git(tmp.path(), &["reset", "--quiet", "--hard", "HEAD"]) {
        return;
    }
    let _ = branch_segment(tmp.path());
    assert!(wait_for_segment_cache_idle(Duration::from_secs(30)));
    assert_eq!(spawns(tmp.path()), 4);
    assert_eq!(branch_segment(tmp.path()).as_deref(), Some("main"));
}

#[test]
fn issue643_repo_switch_keeps_entries_independent() {
    let repo_a = tempfile::tempdir().unwrap();
    if !repo_with_commit(repo_a.path()) {
        return;
    }
    let repo_b = tempfile::tempdir().unwrap();
    if !init_repo(repo_b.path()) {
        return;
    }
    if !git(repo_b.path(), &["switch", "--quiet", "-c", "other"])
        || !git(
            repo_b.path(),
            &["commit", "--quiet", "--allow-empty", "-m", "init"],
        )
    {
        return;
    }
    // Each repository is cold on its own first draw.
    assert_eq!(branch_segment(repo_a.path()), None);
    assert_eq!(branch_segment(repo_b.path()), None);
    assert!(wait_for_segment_cache_idle(Duration::from_secs(30)));
    assert_eq!(branch_segment(repo_a.path()).as_deref(), Some("main"));
    assert_eq!(branch_segment(repo_b.path()).as_deref(), Some("other"));
    assert_eq!(spawns(repo_a.path()), 1);
    assert_eq!(spawns(repo_b.path()), 1);
    // Alternating reads are per-repo hits: switching back never
    // recomputes the repository you returned to.
    for _ in 0..5 {
        assert_eq!(branch_segment(repo_a.path()).as_deref(), Some("main"));
        assert_eq!(branch_segment(repo_b.path()).as_deref(), Some("other"));
    }
    assert_eq!(spawns(repo_a.path()), 1);
    assert_eq!(spawns(repo_b.path()), 1);
    // A subdirectory of a repository shares the root's entry.
    let sub = repo_a.path().join("sub");
    std::fs::create_dir(&sub).unwrap();
    assert_eq!(branch_segment(&sub).as_deref(), Some("main"));
    assert_eq!(spawns(repo_a.path()), 1);
}

#[test]
fn issue643_non_repo_dir_renders_no_segment() {
    // Outside a repository the segment must not spawn anything:
    // `find_worktree` short-circuits before the cache or the spawn
    // point can be reached, which the `None` resolution pins
    // structurally (the shim pin below counts it end-to-end).
    let tmp = tempfile::tempdir().unwrap();
    assert!(find_worktree(tmp.path()).is_none());
    for _ in 0..3 {
        assert_eq!(branch_segment(tmp.path()), None);
    }
}

#[test]
fn issue643_bare_repo_yields_no_segment() {
    // A bare repository is a gitdir, not a worktree: there is no
    // worktree status to read (`git status` itself refuses there),
    // so the segment stays empty and nothing spawns — from the
    // bare root and from inside its subdirectories alike.
    let tmp = tempfile::tempdir().unwrap();
    if !git(
        tmp.path(),
        &[
            "init",
            "--quiet",
            "--bare",
            "--initial-branch=main",
            "bare.git",
        ],
    ) {
        return;
    }
    let bare = tmp.path().join("bare.git");
    assert!(find_worktree(&bare).is_none());
    assert_eq!(branch_segment(&bare), None);
    let hooks = bare.join("hooks");
    assert!(find_worktree(&hooks).is_none());
    assert_eq!(branch_segment(&hooks), None);
}

#[test]
fn issue643_submodule_git_file_indirection_reads_own_head() {
    // A submodule's `.git` is a *file* pointing into the parent's
    // `.git/modules/...`: the walk must accept that form, the
    // fingerprint must read the submodule's own HEAD/index there,
    // and the segment must follow the submodule's state.
    let src = tempfile::tempdir().unwrap();
    if !repo_with_commit(src.path()) {
        return;
    }
    let parent = tempfile::tempdir().unwrap();
    if !repo_with_commit(parent.path()) {
        return;
    }
    let added = Command::new("git")
        .arg("-C")
        .arg(parent.path())
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "protocol.file.allow=always"])
        .args(["submodule", "add", "--quiet"])
        .arg(src.path())
        .arg("sub")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false);
    if !added {
        return;
    }
    let sub = parent.path().join("sub");
    assert!(sub.join(".git").is_file(), "the submodule marker is a file");
    // Whether a fresh submodule starts attached to its branch or
    // detached at the recorded commit varies by git version; pin
    // the fixture to the recorded commit so the detached-HEAD
    // spelling the segment must report is the same on every git.
    let full = git_stdout(&sub, &["rev-parse", "HEAD"]);
    if full.len() < 7 {
        return;
    }
    if !git(&sub, &["checkout", "--quiet", "--detach", full.as_str()]) {
        return;
    }
    assert_eq!(
        settled_segment(&sub).as_deref(),
        Some(full[..7].to_string()).as_deref()
    );
    assert_eq!(spawns(&sub), 1);
    // Switching branch inside the submodule moves its own HEAD
    // (under the parent's .git/modules): the fingerprint follows.
    if !git(&sub, &["switch", "--quiet", "-c", "subwork"]) {
        return;
    }
    let _ = branch_segment(&sub);
    assert!(wait_for_segment_cache_idle(Duration::from_secs(30)));
    assert_eq!(spawns(&sub), 2);
    assert_eq!(branch_segment(&sub).as_deref(), Some("subwork"));
    // The parent's entry is untouched by the submodule's life.
    assert_eq!(settled_segment(parent.path()).as_deref(), Some("main*"));
}

#[test]
fn issue643_linked_worktree_git_file_reads_own_branch() {
    // Linked worktrees mark the repository with a `.git` *file*;
    // the walk has to accept that form and read the worktree's
    // own HEAD (its gitdir lives under the main repo's
    // `.git/worktrees/...`, with a commondir back-reference).
    let main = tempfile::tempdir().unwrap();
    if !repo_with_commit(main.path()) {
        return;
    }
    let linked = tempfile::tempdir().unwrap();
    let linked_path = linked.path().join("wt");
    if !git(
        main.path(),
        &[
            "worktree",
            "add",
            "--quiet",
            linked_path.to_str().unwrap(),
            "-b",
            "side",
        ],
    ) {
        return;
    }
    assert!(find_worktree(&linked_path).is_some());
    assert_eq!(settled_segment(&linked_path).as_deref(), Some("side"));
    assert_eq!(spawns(&linked_path), 1);
}

#[test]
fn issue643_detached_head_shows_the_short_sha() {
    let tmp = tempfile::tempdir().unwrap();
    if !repo_with_commit(tmp.path()) || !git(tmp.path(), &["switch", "--detach", "HEAD"]) {
        return;
    }
    let full = git_stdout(tmp.path(), &["rev-parse", "HEAD"]);
    if full.len() < 7 {
        return;
    }
    assert_eq!(
        settled_segment(tmp.path()).as_deref(),
        Some(full[..7].to_string()).as_deref()
    );
}

#[test]
fn issue643_unborn_head_and_first_index_appearance() {
    // A fresh `git init` has no commit and no index file at all:
    // the fingerprint's index leg is `None`, and the segment still
    // renders the unborn branch the way Git Bash does.
    let tmp = tempfile::tempdir().unwrap();
    if !init_repo(tmp.path()) {
        return;
    }
    assert!(!tmp.path().join(".git/index").exists());
    assert_eq!(settled_segment(tmp.path()).as_deref(), Some("main"));
    assert_eq!(spawns(tmp.path()), 1);
    // The first `git add` creates the index: the fingerprint's
    // index leg goes None -> Some, which must invalidate.
    std::fs::write(tmp.path().join("new.txt"), b"x").unwrap();
    if !git(tmp.path(), &["add", "new.txt"]) {
        return;
    }
    let _ = branch_segment(tmp.path());
    assert!(wait_for_segment_cache_idle(Duration::from_secs(30)));
    assert_eq!(spawns(tmp.path()), 2);
    assert_eq!(branch_segment(tmp.path()).as_deref(), Some("main*"));
}

#[test]
fn issue643_refresh_worker_does_not_leak_threads() {
    // Refresh threads are scoped to one recompute: after every
    // landing the live-thread gauge is back at zero, across
    // repeated cycles and across repositories — nothing is parked
    // between prompt sessions, and nothing needs joining at exit.
    let repo_a = tempfile::tempdir().unwrap();
    if !repo_with_commit(repo_a.path()) {
        return;
    }
    let repo_b = tempfile::tempdir().unwrap();
    if !repo_with_commit(repo_b.path()) {
        return;
    }
    assert_eq!(settled_segment(repo_a.path()).as_deref(), Some("main"));
    assert_eq!(settled_segment(repo_b.path()).as_deref(), Some("main"));
    assert_eq!(
        live_refresh_count(repo_a.path()),
        0,
        "no thread survives a landing"
    );
    assert_eq!(live_refresh_count(repo_b.path()), 0);
    for _ in 0..5 {
        invalidate_segment_for_cwd(repo_a.path());
        invalidate_segment_for_cwd(repo_b.path());
        let _ = branch_segment(repo_a.path());
        let _ = branch_segment(repo_b.path());
        assert!(wait_for_segment_cache_idle(Duration::from_secs(30)));
        assert_eq!(live_refresh_count(repo_a.path()), 0);
        assert_eq!(live_refresh_count(repo_b.path()), 0);
    }
    assert_eq!(spawns(repo_a.path()), 6, "one cold + five cycle spawns");
    assert_eq!(spawns(repo_b.path()), 6);
}

/// The counting-git-shim acceptance (niubash#643): a fake `git`
/// placed first on PATH counts every process the prompt spawns,
/// end to end, and delegates to the real git so repository state
/// stays real. Counts only the prompt's own signature — the
/// porcelain status call, keyed by the directory it ran in — so
/// fixture plumbing and other tests' repositories cannot pollute
/// the numbers. (The in-process `read_status` counter the other
/// pins use counts the same single spawn point from the inside;
/// this pin proves the spawn really is a PATH-resolved child
/// process — the user's own git — once per cycle.)
#[cfg(unix)]
#[test]
fn issue643_counting_git_shim_on_path_counts_prompt_spawns() {
    use std::os::unix::fs::PermissionsExt;

    struct PathGuard(Option<std::ffi::OsString>);
    impl Drop for PathGuard {
        fn drop(&mut self) {
            match &self.0 {
                Some(old) => std::env::set_var("PATH", old),
                None => std::env::remove_var("PATH"),
            }
            std::env::remove_var("NIU643_SHIM_LOG");
        }
    }

    // Resolve the real git before the shim shadows the name.
    let old_path = std::env::var_os("PATH");
    let real_git = old_path
        .as_ref()
        .and_then(|path| {
            std::env::split_paths(path).find_map(|dir| {
                let candidate = dir.join("git");
                candidate.is_file().then_some(candidate)
            })
        })
        .expect("git must be on PATH for the fixture repositories");

    let shim_dir = tempfile::tempdir().unwrap();
    let log_path = shim_dir.path().join("spawns.log");
    let shim_path = shim_dir.path().join("git");
    let script = format!(
        "#!/bin/sh\nprintf '%s|%s\\n' \"$PWD\" \"$*\" >> \"$NIU643_SHIM_LOG\"\nexec \"{}\" \"$@\"\n",
        real_git.display()
    );
    std::fs::write(&shim_path, script).unwrap();
    std::fs::set_permissions(&shim_path, std::fs::Permissions::from_mode(0o755)).unwrap();

    let repo = tempfile::tempdir().unwrap();
    if !git_with(
        &real_git,
        repo.path(),
        &["init", "--quiet", "--initial-branch=main", "."],
    ) || !git_with(
        &real_git,
        repo.path(),
        &["commit", "--quiet", "--allow-empty", "-m", "init"],
    ) {
        return;
    }
    let outside = tempfile::tempdir().unwrap();

    let _guard = PathGuard(old_path.clone());
    std::env::set_var("NIU643_SHIM_LOG", &log_path);
    let mut shimmed = std::ffi::OsString::from(shim_dir.path().as_os_str());
    if let Some(old) = &old_path {
        shimmed.push(":");
        shimmed.push(old);
    }
    std::env::set_var("PATH", shimmed);

    let prompt_spawns = |log: &Path, worktree: &Path| -> usize {
        std::fs::read_to_string(log)
            .unwrap_or_default()
            .lines()
            .filter(|line| {
                let Some((cwd, args)) = line.split_once('|') else {
                    return false;
                };
                Path::new(cwd) == worktree && args.contains("--porcelain=v2")
            })
            .count()
    };

    // Cold draw: empty face, exactly one real child process.
    assert_eq!(branch_segment(repo.path()), None);
    assert!(wait_for_segment_cache_idle(Duration::from_secs(30)));
    assert_eq!(prompt_spawns(&log_path, repo.path()), 1);
    assert_eq!(branch_segment(repo.path()).as_deref(), Some("main"));
    // Twenty redraws: still one.
    for _ in 0..20 {
        let _ = branch_segment(repo.path());
    }
    assert_eq!(prompt_spawns(&log_path, repo.path()), 1);
    // One command cycle: exactly one more.
    invalidate_segment_for_cwd(repo.path());
    let _ = branch_segment(repo.path());
    assert!(wait_for_segment_cache_idle(Duration::from_secs(30)));
    assert_eq!(prompt_spawns(&log_path, repo.path()), 2);
    // Outside a repository the prompt spawns nothing at all.
    assert_eq!(branch_segment(outside.path()), None);
    assert_eq!(prompt_spawns(&log_path, repo.path()), 2);
}

#[test]
fn parse_status_reads_branch_and_dirt() {
    let clean = b"# branch.oid 1111111111111111111111111111111111111111\n\
                  # branch.head main\n";
    assert_eq!(parse_status(clean), Some(("main".to_string(), false)));

    let dirty = b"# branch.oid 1111111111111111111111111111111111111111\n\
                  # branch.head main\n\
                  1 .M N... 100644 100644 100644 1111111 2222222 tracked.txt\n";
    assert_eq!(parse_status(dirty), Some(("main".to_string(), true)));

    let untracked = b"# branch.oid 1111111111111111111111111111111111111111\n\
                      # branch.head main\n\
                      ? new.txt\n";
    assert_eq!(parse_status(untracked), Some(("main".to_string(), true)));

    let unmerged =
        b"# branch.head side\nu UU N... 100644 100644 100644 100644 1111 2222 3333 c.txt\n";
    assert_eq!(parse_status(unmerged), Some(("side".to_string(), true)));

    let detached = b"# branch.oid 2222222222222222222222222222222222222222\n\
                     # branch.head (detached)\n";
    assert_eq!(parse_status(detached), Some(("2222222".to_string(), false)));

    let unborn = b"# branch.oid (initial)\n# branch.head main\n";
    assert_eq!(parse_status(unborn), Some(("main".to_string(), false)));

    // A capped or unexpected stream answers nothing rather than guessing.
    assert_eq!(parse_status(b""), None);
    assert_eq!(parse_status(b"warning: something\n"), None);
}

/// niubash#852: the scratch-failure diagnostic fires at most
/// once per process — the first failure latches the flag, later
/// failures (every prompt would hit one) stay quiet. This is
/// what distinguishes an unreadable scratch from a healthy empty
/// segment in the logs.
#[test]
fn issue852_scratch_failure_warns_once() {
    let err = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    warn_scratch_failure_once("open", Path::new("scratch.out"), &err);
    assert!(
        SCRATCH_FAILURE_WARNED.load(std::sync::atomic::Ordering::SeqCst),
        "the first scratch failure must latch the warn-once flag"
    );
    // A second call is a no-op by construction (the swap inside
    // the helper already returned true); the flag stays latched.
    warn_scratch_failure_once("create", Path::new("scratch.out"), &err);
    assert!(SCRATCH_FAILURE_WARNED.load(std::sync::atomic::Ordering::SeqCst));
}
