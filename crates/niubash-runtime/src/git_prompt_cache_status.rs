// Subprocess `git status` runner, timeout wait, and porcelain-v2 parser.
// Included from `git_prompt_cache.rs` (niubash#894 split).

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
