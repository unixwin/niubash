/// Install request for `add_source` / `update_source` (§12.2).
#[derive(Debug, Clone, Default)]
pub struct SourceInstallRequest {
    /// Adapter kind hint. When `None`, the fetched tree is auto-detected.
    pub adapter: Option<String>,
    /// Git URL or local directory path.
    pub origin: String,
    /// Git ref for URL origins; defaults to `HEAD`.
    pub ref_name: Option<String>,
    /// Exact commit to fetch (git origins) — the lockfile pin used by
    /// `restore_source`. Takes precedence over `ref_name`'s tip.
    pub commit: Option<String>,
    /// Expected tree checksum (hex sha256). Verified on staging before
    /// promotion; mismatch aborts and leaves any existing install intact.
    pub expected_checksum: Option<String>,
    /// Explicit source id (multi-install shapes — wild file sources and
    /// bpkg packages — derive one from the origin when absent).
    pub id: Option<String>,
    /// Recipe-named entry file (git-driver "generic" recipes): verified to
    /// exist in the fetched tree before promotion — an honest failure for a
    /// stale recipe, caught at install time. Manager adapters ignore it
    /// (their own layout detect already ran); file sources name it in the
    /// recommended enable verb (`niu plugin enable <id>/<entry>`).
    pub entry: Option<String>,
    /// Hard wall-clock budget for the git transport phase of this install.
    /// The `--bootstrap` startup form sets [`STARTUP_FETCH_BUDGET`]; every
    /// other caller leaves it `None` and gets the verb budget
    /// ([`VERB_FETCH_BUDGET`], niubash#293) — a user-invoked fetch is
    /// bounded too, so a dead origin costs one budget, not a hung verb and
    /// a hand-killed niu leaving orphan git helpers. On expiry the git
    /// process tree is killed and the install fails like any fetch failure
    /// (memoized at startup; the error names the timed-out origin).
    pub fetch_budget: Option<Duration>,
    /// Startup-only credential guards (`GIT_TERMINAL_PROMPT=0`, empty
    /// credential helper): an auth-demanding origin fails the startup fetch
    /// instead of hanging the session behind a hidden prompt. Explicit
    /// verbs keep git's own prompting behavior — a user-invoked add may
    /// legitimately answer a prompt (within the fetch budget).
    pub credential_guard: bool,
}

struct FetchedSource {
    staging: PathBuf,
    adapter: &'static dyn PluginSourceAdapter,
    /// Resolved install id: the manager id for manager-shaped trees, the
    /// derived/explicit id for file-shaped ones.
    id: String,
    version: String,
    commit_sha: Option<String>,
}

/// The full `git` argument list for a shallow clone of `origin` at
/// `ref_name`, including the CRLF guard and the active mirror's insteadOf
/// config (§14.8: the recorded origin stays canonical — GitHub URL in the
/// registry, mirror applied only as a git config key at transport time).
/// Pure, so the insteadOf wiring is testable without spawning git.
/// `credential_guard` (the budgeted startup path only) additionally clears
/// credential helpers so an auth-demanding origin fails the fetch instead
/// of hanging the session; explicit verbs keep git's own prompting
/// behavior (a user-invoked sync may legitimately answer a prompt).
fn clone_arg_list(origin: &str, ref_name: &str, credential_guard: bool) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-c".into(),
        // OMB has no .gitattributes; CRLF would kill sourcing (§9).
        "core.autocrlf=false".into(),
    ];
    if credential_guard {
        args.extend(["-c".into(), "credential.helper=".into()]);
    }
    args.extend(super::mirrors::git_clone_args(origin));
    args.extend(["clone".into(), "--depth".into(), "1".into()]);
    if ref_name != "HEAD" {
        args.extend(["--branch".into(), ref_name.to_string()]);
    }
    args.push(origin.to_string());
    args
}

/// Per-fetch git transport limits: the wall-clock deadline that bounds the
/// whole phase (computed ONCE per install so multi-command fetches — init +
/// fetch + checkout — share one budget), plus the startup-only credential
/// guards. Decoupled (niubash#293): an explicit verb is budgeted but keeps
/// git's prompting behavior; only the startup form guards credentials.
#[derive(Debug, Clone, Copy, Default)]
struct FetchLimits {
    deadline: Option<Instant>,
    /// The configured budget, for the failure message.
    budget: Option<Duration>,
    credential_guard: bool,
}

impl FetchLimits {
    fn from_request(request: &SourceInstallRequest) -> Self {
        let budget = Some(request.fetch_budget.unwrap_or_else(verb_fetch_budget));
        FetchLimits {
            deadline: budget.map(|budget| Instant::now() + budget),
            budget,
            credential_guard: request.credential_guard,
        }
    }
}

fn git_clone_to(
    staging: &Path,
    origin: &str,
    ref_name: &str,
    limits: FetchLimits,
) -> anyhow::Result<()> {
    let args = clone_arg_list(origin, ref_name, limits.credential_guard);
    let mut command = Command::new("git");
    command.args(&args).arg(staging);
    run_git_bounded(command, limits, "clone", origin)
}

/// Fetch one exact commit without a branch clone: init + shallow
/// `fetch origin <sha>` + checkout FETCH_HEAD. Works on GitHub (allows
/// fetching reachable SHAs) and local repositories. Mirror insteadOf
/// config rides along (§14.8): every subcommand gets the same `-c` keys —
/// insteadOf only affects URL resolution at fetch time, so `remote add`
/// keeps storing the canonical origin.
fn git_fetch_commit_to(
    staging: &Path,
    origin: &str,
    commit: &str,
    limits: FetchLimits,
) -> anyhow::Result<()> {
    let mirror_args = super::mirrors::git_clone_args(origin);
    let guarded = limits.credential_guard;
    let run = |args: &[&str]| -> anyhow::Result<()> {
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(staging)
            .arg("-c")
            .arg("core.autocrlf=false")
            .args(&mirror_args);
        if guarded {
            // `-c` keys must precede the subcommand.
            command.arg("-c").arg("credential.helper=");
        }
        command.args(args);
        run_git_bounded(command, limits, args.first().copied().unwrap_or(""), origin)
    };
    fs::create_dir_all(staging)?;
    run(&["init", "-q"])?;
    run(&["remote", "add", "origin", origin])?;
    if run(&["fetch", "--depth", "1", "-q", "origin", commit]).is_err() {
        // Some servers refuse fetch-by-sha; fall back to a plain shallow
        // clone of the default branch and check the commit out from it.
        fs::remove_dir_all(staging)?;
        git_clone_to(staging, origin, "HEAD", limits)?;
        run(&["checkout", "-q", commit])?;
        return Ok(());
    }
    run(&["checkout", "-q", "FETCH_HEAD"])?;
    Ok(())
}

/// Credential-prompt guards for the budgeted (startup) git runs: `git`
/// never asks — neither on the terminal (`GIT_TERMINAL_PROMPT`) nor through
/// an askpass program (`GIT_ASKPASS`); the `-c credential.helper=` arg
/// (which must precede the subcommand) comes from the arg-list builders.
/// An auth-demanding origin fails the fetch instead of hanging the
/// session behind a hidden prompt.
fn apply_credential_guards(command: &mut Command) {
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "echo");
}

/// The proxy environment a spawned `git` must carry (niubash#294): every
/// known proxy variable that is set in this process, forwarded explicitly,
/// plus the case-variant mirror — a `HTTP_PROXY`-only environment gains
/// `http_proxy` (and vice versa) so curl inside git finds a spelling it
/// honors regardless of how the parent's block was normalized. Pure enough
/// to assert on the Command (`get_envs`) without spawning.
fn proxy_env_forwarding() -> Vec<(String, std::ffi::OsString)> {
    let mut out: Vec<(String, std::ffi::OsString)> = Vec::new();
    for name in PROXY_ENV_VARS {
        if let Some(value) = std::env::var_os(name) {
            out.push((name.to_string(), value));
        }
    }
    for (upper, lower) in [
        ("HTTP_PROXY", "http_proxy"),
        ("HTTPS_PROXY", "https_proxy"),
        ("ALL_PROXY", "all_proxy"),
        ("NO_PROXY", "no_proxy"),
    ] {
        let upper_value = std::env::var_os(upper);
        let lower_value = std::env::var_os(lower);
        match (upper_value, lower_value) {
            (Some(value), None) => out.push((lower.to_string(), value)),
            (None, Some(value)) => out.push((upper.to_string(), value)),
            _ => {}
        }
    }
    out
}

fn apply_proxy_passthrough(command: &mut Command) {
    for (name, value) in proxy_env_forwarding() {
        command.env(name, value);
    }
}

/// One bounded, proxy-forwarding, tree-killing `git clone` for the plugin
/// verbs that fetch a tree outside the source-install pipeline (`distro
/// import`, niubash#293/#294): the verb budget bounds it, the process tree
/// dies at the deadline, and the clone honors the user's proxy environment
/// exactly like a manual `git clone`.
pub(crate) fn git_clone_bounded(origin: &str, dest: &Path) -> anyhow::Result<()> {
    let args = clone_arg_list(origin, "HEAD", false);
    let mut command = Command::new("git");
    command.args(&args).arg(dest);
    let budget = verb_fetch_budget();
    run_git_bounded(
        command,
        FetchLimits {
            deadline: Some(Instant::now() + budget),
            budget: Some(budget),
            credential_guard: false,
        },
        "clone",
        origin,
    )
}

/// Run one git command to completion under the fetch limits (every verb's
/// transport is bounded now — niubash#293; only the startup form adds the
/// credential guards). The deadline closes the slowsource P0's two failure
/// modes — a TLS reset that costs git's whole handshake and a dropped SYN
/// that hangs it for minutes — and the verb-level twin: a bad origin used
/// to hang an explicit `niu plugin add`/`sync` for minutes until the user
/// killed niu, leaving orphan `git.exe` helpers behind. `status()` has no
/// timeout; this polls instead. On expiry the whole process tree is killed
/// (see `kill_on_close_job`) and the error NAMES the origin and budget, so
/// the report says which source hung.
fn run_git_bounded(
    mut command: Command,
    limits: FetchLimits,
    subcommand: &str,
    origin: &str,
) -> anyhow::Result<()> {
    if limits.credential_guard {
        apply_credential_guards(&mut command);
    }
    // niubash#294: the proxy environment rides along explicitly — the
    // child's clone must behave like the user's manual `git clone`.
    apply_proxy_passthrough(&mut command);
    // A kill-on-close job binds the whole git process tree: killing
    // `git.exe` alone orphans `git-remote-https`, which keeps writing the
    // staging clone and holds the files a synchronous cleanup then blocks
    // on (measured: a 300ms budget turned into a 5.2s wall purely on the
    // orphan's own TLS-failure schedule). Closing the job handle at scope
    // end terminates everything still running under it.
    crate::console_guard::suppress_orphan_console(&mut command);
    let job = kill_on_close_job();
    let mut child = command
        .spawn()
        .with_context(|| "failed to run git; is git.exe on PATH?")?;
    crate::console_guard::adopt_orphan_console(child.id());
    job.assign(&child);
    // Poll instead of `status()`: std has no wait-with-timeout, and 20ms
    // granularity is far below any real clone's duration.
    const POLL: Duration = Duration::from_millis(20);
    loop {
        match child.try_wait()? {
            Some(status) => {
                if !status.success() {
                    // niubash#809 F1: a git child that died ABNORMALLY (a
                    // fatal NTSTATUS — the real-network mid-clone disconnect
                    // observed in the T8 D5 evidence) must fail through this
                    // same unified path with a diagnostic that says what
                    // happened. On Windows every termination surfaces as
                    // `code(): Some(_)`; the fatal range (>= 0x8000_0000,
                    // i.e. negative as i32) is an abnormal termination, not
                    // a small exit status — report it as such instead of
                    // printing a misleading "status -1". Normal non-zero
                    // exits (git's 128 family) keep the pinned wording the
                    // D1-D4 evidence and tests rely on.
                    match status.code() {
                        Some(code) if (code as u32) >= 0x8000_0000 => {
                            anyhow::bail!(
                                "git {subcommand} of '{origin}' was terminated abnormally \
                                 (exit status {code:#010x}); the fetch was interrupted — \
                                 retry the command, or raise the budget with --timeout"
                            );
                        }
                        Some(code) => anyhow::bail!(
                            "git {subcommand} of '{origin}' exited with status {code}"
                        ),
                        None => anyhow::bail!(
                            "git {subcommand} of '{origin}' was terminated without an exit \
                             status (killed); the fetch was interrupted — retry the command"
                        ),
                    }
                }
                return Ok(());
            }
            None => {
                if limits
                    .deadline
                    .is_some_and(|deadline| Instant::now() >= deadline)
                {
                    let _ = child.kill();
                    let _ = child.wait();
                    anyhow::bail!(
                        "git {subcommand} of '{origin}' timed out after {}s (fetch \
                         budget; `--timeout <seconds>` raises it) — nothing was \
                         installed",
                        limits.budget.map(|budget| budget.as_secs()).unwrap_or(0)
                    );
                }
                std::thread::sleep(POLL);
            }
        }
    }
}

/// A kill-on-close job object (Windows): dropping the handle terminates
/// every process still assigned to it, so a timed-out git fetch cannot
/// leave a download tree behind. A construction failure yields a null
/// handle and only loses the tree-kill, never the run.
#[cfg(windows)]
pub struct JobGuard(HANDLE);

#[cfg(windows)]
impl JobGuard {
    /// Bind a spawned child into the job (best effort: an assignment
    /// failure only loses the tree-kill, never the run).
    pub fn assign<T: std::os::windows::io::AsRawHandle>(&self, child: &T) {
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
        unsafe {
            AssignProcessToJobObject(self.0, child.as_raw_handle());
        }
    }
}

#[cfg(windows)]
impl Drop for JobGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // KILL_ON_JOB_CLOSE: this closes every surviving process in the
            // tree (the timed-out git's remote helper included).
            unsafe { CloseHandle(self.0) };
        }
    }
}

#[cfg(windows)]
fn kill_on_close_job() -> JobGuard {
    use windows_sys::Win32::System::JobObjects::{
        CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return JobGuard(std::ptr::null_mut());
        }
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &limits as *const _ as *const _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ) == 0
        {
            CloseHandle(job);
            return JobGuard(std::ptr::null_mut());
        }
        JobGuard(job)
    }
}

#[cfg(not(windows))]
fn kill_on_close_job() -> UnixJobGuard {
    UnixJobGuard
}

/// Non-Windows stand-in: the child kill already takes git down; POSIX
/// children of a killed git lose their transport when the pipe breaks.
#[cfg(not(windows))]
pub struct UnixJobGuard;

#[cfg(not(windows))]
impl UnixJobGuard {
    pub fn assign<T>(&self, _child: &T) {}
}

/// Shared fetch pipeline (§12.2): fetch to staging, detect adapter, compute
/// the tree checksum, and verify the expected checksum when provided.
/// Staging is always removed on failure.
fn fetch_source_to_staging(request: &SourceInstallRequest) -> anyhow::Result<FetchedSource> {
    let origin = request.origin.trim();
    if origin.is_empty() {
        anyhow::bail!("source origin is empty");
    }
    let staging = unique_staging_path();
    if let Some(parent) = staging.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::create_dir_all(&staging)?;
    let staging_for_cleanup = staging.clone();
    // Every git transport phase is bounded (niubash#293): the startup form
    // carries its tight `STARTUP_FETCH_BUDGET`, every other caller gets the
    // verb budget (`VERB_FETCH_BUDGET`, `--timeout`-overridable). The
    // deadline is computed once here, so a multi-command fetch (init +
    // fetch + checkout) shares one budget. The local-snapshot path is plain
    // file IO (no network child) and stays unbudgeted.
    let limits = FetchLimits::from_request(request);
    let origin_path = Path::new(origin);
    let result = (|| -> anyhow::Result<FetchedSource> {
        // Origin semantics: an explicit ref or commit forces git semantics
        // (a local git repository path is also a directory and must clone,
        // not snapshot — the working tree may be ahead of the requested
        // ref). Without either, directories and plain files snapshot and
        // everything else clones (niubash#300: a bare file path is a valid
        // wild source — snapshot-copied like a directory).
        let commit = request
            .commit
            .clone()
            .filter(|value| !value.trim().is_empty());
        let explicit_ref = request
            .ref_name
            .clone()
            .filter(|value| value != LOCAL_ORIGIN_REF);
        let local_tree = origin_path.is_dir() || origin_path.is_file();
        let ref_name = match &explicit_ref {
            Some(value) => value.clone(),
            None if commit.is_some() || !local_tree => "HEAD".to_string(),
            None => LOCAL_ORIGIN_REF.to_string(),
        };
        if commit.is_some() {
            git_fetch_commit_to(&staging, origin, commit.as_deref().unwrap(), limits)?;
        } else if ref_name == LOCAL_ORIGIN_REF && origin_path.is_file() {
            // Single-file wild source (niubash#300): snapshot the file into
            // its own tree, byte-faithful.
            let name = origin_path.file_name().ok_or_else(|| {
                anyhow!("cannot determine a file name for the local origin '{origin}'")
            })?;
            fs::copy(origin_path, staging.join(name)).with_context(|| {
                format!(
                    "failed to snapshot {} into the source tree",
                    origin_path.display()
                )
            })?;
        } else if ref_name == LOCAL_ORIGIN_REF {
            copy_tree(origin_path, &staging)?;
        } else {
            git_clone_to(&staging, origin, &ref_name, limits)?;
        }

        let adapter = match &request.adapter {
            Some(kind) => {
                let adapter =
                    adapter_for(kind).ok_or_else(|| anyhow!("unknown source kind '{kind}'"))?;
                if !adapter.detect(&staging) {
                    anyhow::bail!(
                        "fetched tree at '{}' does not look like '{}'",
                        origin,
                        adapter.id()
                    );
                }
                adapter
            }
            // §14.6.1 base layer: any known manager first, then the open
            // file-source fallback (a tree with at least one sourceable
            // *.sh/*.bash file or extension-less shebang script —
            // candidates are enumerated honestly at enable time, never
            // guessed here).
            None => detect_for_install(&staging).ok_or_else(|| {
                anyhow!(
                    "no supported plugin manager detected in '{}' and no sourceable \
                     *.sh/*.bash files or extension-less shebang scripts either; {}",
                    origin,
                    supported_adapters_hint()
                )
            })?,
        };
        let id = derive_install_id(adapter, origin, request.id.as_deref())?;
        let version = adapter.installed_version(&staging);
        // Recipe-named entry: the recipe declared which file this source is
        // about — verify it exists before promoting (honest failure for a
        // stale recipe; wt47's detect_entry contract, expressed once here
        // instead of per-adapter).
        if let Some(entry) = request
            .entry
            .as_deref()
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
        {
            if !staging.join(entry).is_file() {
                anyhow::bail!("entry file '{entry}' not found in the fetched tree of '{origin}'");
            }
        }
        let checksum_sha256 = tree_sha256(&staging)?;
        if let Some(expected) = request.expected_checksum.as_deref() {
            if !checksum_sha256.eq_ignore_ascii_case(expected.trim()) {
                anyhow::bail!(
                    "checksum mismatch for source '{}': expected {}, got {}",
                    id,
                    expected,
                    checksum_sha256
                );
            }
        }
        let commit_sha = git_head_full_sha(&staging);
        Ok(FetchedSource {
            staging,
            adapter,
            id,
            version,
            commit_sha,
        })
    })();
    if let Err(fetch_error) = result {
        // niubash#809 F1: a failed fetch must not strand its staging tree.
        // On Windows a freshly killed git process tree can still hold
        // handles on the staging files for a few milliseconds after
        // `wait()` returns (job termination is asynchronous), so the
        // removal gets a short bounded retry; if the tree STILL cannot be
        // removed, the error names the leftover and its remedy instead of
        // silently leaving a `.staging-*` directory behind.
        if let Err(clean_error) = remove_staging_with_retry(&staging_for_cleanup) {
            return Err(fetch_error.context(format!(
                "staging {} could not be removed after the failed fetch ({clean_error}); \
                 `niu plugin clean` removes it",
                staging_for_cleanup.display()
            )));
        }
        return Err(fetch_error);
    }
    result
}

/// Remove a staging tree, tolerating an already-missing directory and the
/// Windows handle-release lag of a freshly killed git process tree (the
/// kill-on-close job initiates termination, but a `git-remote-https` that
/// still has a pack file open makes the first removal fail with a sharing
/// violation). Bounded: a few hundred milliseconds of retry, then the
/// error is the caller's to report.
fn remove_staging_with_retry(staging: &Path) -> std::io::Result<()> {
    const ATTEMPTS: u32 = 10;
    let mut delay = Duration::from_millis(25);
    for attempt in 0..ATTEMPTS {
        match fs::remove_dir_all(staging) {
            Ok(()) => return Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) if attempt + 1 == ATTEMPTS => return Err(err),
            Err(_) => {}
        }
        std::thread::sleep(delay);
        delay = (delay * 2).min(Duration::from_millis(200));
    }
    unreachable!("the loop returns on its final attempt")
}

fn unique_staging_path() -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    sources_root().join(format!(".staging-{}-{stamp}", std::process::id()))
}

/// Remove an installed tree, tolerating an already-missing directory
/// (sources whose tree is missing restore/rollback onto a fresh fetch).
fn remove_tree_if_present(path: &Path) -> anyhow::Result<()> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.into()),
    }
}

fn promote_staging(staging: &Path, dest: &Path) -> anyhow::Result<()> {
    if fs::rename(staging, dest).is_err() {
        copy_tree(staging, dest)?;
        let _ = fs::remove_dir_all(staging);
    }
    Ok(())
}
