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
