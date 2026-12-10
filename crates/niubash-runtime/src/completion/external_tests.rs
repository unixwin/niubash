use super::*;

fn unique_temp_dir(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("{}-{}-{}", prefix, std::process::id(), nanos));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn spec(cmd: &str, args: &[&str]) -> DynamicCommand {
    DynamicCommand {
        cmd: cmd.to_string(),
        args: args.iter().map(|arg| arg.to_string()).collect(),
        cache_ttl_secs: None,
    }
}

/// niubash#839: the fingerprint probe reads the SESSION PATH the
/// completer snapshots — a tool living only in a session-only
/// directory is found through it and invisible without it.
#[test]
fn issue839_which_tool_probes_the_session_path() {
    let dir = unique_temp_dir("niubash-issue839-which");
    let file_name = if cfg!(windows) {
        "t839tool.exe"
    } else {
        "t839tool"
    };
    let tool = dir.join(file_name);
    std::fs::write(&tool, b"x").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let session_path = dir.to_string_lossy().into_owned();
    // On Windows the resolved path carries the PATHEXT entry's own
    // case (the ambient PATHEXT spells `.EXE`), which names the
    // same file as the on-disk `.exe`; compare case-insensitively
    // there. Elsewhere the comparison stays byte-exact.
    let found = which_tool("t839tool", Some(&session_path), None);
    if cfg!(windows) {
        assert_eq!(
            found.as_ref().map(|p| p.to_string_lossy().to_lowercase()),
            Some(tool.to_string_lossy().to_lowercase()),
            "a session-PATH-only tool must be fingerprint-visible"
        );
    } else {
        assert_eq!(
            found,
            Some(tool.clone()),
            "a session-PATH-only tool must be fingerprint-visible"
        );
    }
    let elsewhere = dir.join("elsewhere");
    assert_eq!(
        which_tool("t839tool", Some(&elsewhere.to_string_lossy()), None),
        None,
        "a PATH that lacks the tool must not find it"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// niubash#839: a missing tool is a spawn failure → `None`, the
/// same degradation as legit-empty but (via the once-per-session
/// warning in the implementation) no longer silent.
#[test]
fn issue839_missing_tool_yields_no_candidates() {
    let dir = unique_temp_dir("niubash-issue839-missing");
    assert_eq!(
        run_dynamic_command(
            &spec("niu-no-such-tool-839", &[]),
            None,
            Some(&dir),
            Duration::from_secs(2),
        ),
        None
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// niubash#845: the CacheKey covers every input — two specs that
/// differ only in args, TTL, or resolved tool path are different
/// keys (different identity AND different disk file); identical
/// inputs are the same key.
#[test]
fn issue845_cache_key_covers_args_ttl_and_tool_identity() {
    let base = spec("tool", &["list", "--type", "a"]);
    let other_args = spec("tool", &["list", "--type", "b"]);
    let mut other_ttl = spec("tool", &["list", "--type", "a"]);
    other_ttl.cache_ttl_secs = Some(300);
    let tool_a = PathBuf::from("/bin/tool");
    let tool_b = PathBuf::from("/opt/tool");

    let key = CacheKey::new("owner", &base, Some(tool_a.clone()));
    assert_eq!(key, CacheKey::new("owner", &base, Some(tool_a.clone())));
    for (label, other) in [
        (
            "args",
            CacheKey::new("owner", &other_args, Some(tool_a.clone())),
        ),
        (
            "ttl",
            CacheKey::new("owner", &other_ttl, Some(tool_a.clone())),
        ),
        ("tool path", CacheKey::new("owner", &base, Some(tool_b))),
        ("owner", CacheKey::new("other", &base, Some(tool_a.clone()))),
        ("missing tool", CacheKey::new("owner", &base, None)),
    ] {
        assert_ne!(
            key.identity(),
            other.identity(),
            "{label} must change the identity"
        );
        assert_ne!(
            key.filename(),
            other.filename(),
            "{label} must change the disk file"
        );
    }
}

/// niubash#845: the mem cache honors the TTL it was written with.
#[test]
fn issue845_mem_entry_honors_ttl_and_tool_mtime() {
    let entry = MemEntry {
        values: vec!["v".to_string()],
        tool_mtime_secs: Some(100),
        expires_at_secs: Some(1_000),
    };
    assert!(entry.is_fresh(999, Some(100)), "inside the TTL, same tool");
    assert!(!entry.is_fresh(1_000, Some(100)), "the TTL ran out");
    assert!(!entry.is_fresh(999, Some(101)), "the tool binary changed");
    let no_ttl = MemEntry {
        values: vec!["v".to_string()],
        tool_mtime_secs: Some(100),
        expires_at_secs: None,
    };
    assert!(
        no_ttl.is_fresh(u64::MAX - 1, Some(100)),
        "mtime-only entries do not expire"
    );
}

/// niubash#845: `.parsed.toml` files are keyed on the full source
/// path — same stem, different directories, different cache files.
#[test]
fn issue845_parsed_cache_keyed_on_full_source_path() {
    let dir = unique_temp_dir("niubash-issue845-parsed");
    let a = dir.join("a").join("_foo.bash");
    let b = dir.join("b").join("_foo.bash");
    std::fs::create_dir_all(a.parent().unwrap()).unwrap();
    std::fs::create_dir_all(b.parent().unwrap()).unwrap();
    std::fs::write(&a, "# a").unwrap();
    std::fs::write(&b, "# b").unwrap();
    assert_ne!(parsed_cache_file(&dir, &a), parsed_cache_file(&dir, &b));
    assert_eq!(parsed_cache_file(&dir, &a), parsed_cache_file(&dir, &a));
    let _ = std::fs::remove_dir_all(dir);
}

/// niubash#845: parsed-cache freshness is mtime EQUALITY — a
/// source re-materialized with an older mtime (the `>=` bug shape)
/// is stale, and so are both directions of disagreement.
#[test]
fn issue845_parsed_freshness_requires_mtime_equality() {
    assert!(parsed_cache_fresh(Some(500), Some(500)));
    assert!(
        !parsed_cache_fresh(Some(900), Some(500)),
        "cache newer than an older-mtime source must NOT be trusted"
    );
    assert!(
        !parsed_cache_fresh(Some(500), Some(900)),
        "source rewritten newer"
    );
    assert!(!parsed_cache_fresh(None, Some(500)), "no recorded mtime");
    assert!(
        !parsed_cache_fresh(Some(500), None),
        "no readable source mtime"
    );
    // The stored-mtime header round-trips through a real TOML doc.
    let body = format!("{}\ncommand = \"x\"\n", parsed_cache_mtime_header(500));
    assert_eq!(parsed_cache_stored_mtime(&body), Some(500));
    assert!(
        toml::from_str::<CommandDef>(&body).is_ok(),
        "the header is a TOML comment"
    );
}

/// niubash#845: a disk entry answers only for the tool identity
/// recorded in it — a different resolved path is stale even when
/// the TTL has not run out.
#[test]
fn issue845_disk_cache_stale_on_tool_identity_change() {
    let dir = unique_temp_dir("niubash-issue845-disk");
    let tool = dir.join("tool");
    std::fs::write(&tool, b"x").unwrap();
    let mtime_secs = std::fs::metadata(&tool)
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let entry = DiskCache {
        source_cmd: "tool".to_string(),
        cache_identity: "id".to_string(),
        tool_path: Some(tool.to_string_lossy().into_owned()),
        written_secs: SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
        ttl_secs: 0,
        tool_mtime_secs: Some(mtime_secs),
        values: vec!["v".to_string()],
    };
    assert!(!entry.is_stale(Some(&tool)), "same tool, same mtime: fresh");
    let other = dir.join("other-tool");
    assert!(
        entry.is_stale(Some(&other)),
        "a different resolved path is a different tool"
    );
    assert!(entry.is_stale(None), "the recorded tool vanished");
    let _ = std::fs::remove_dir_all(dir);
}

/// niubash#845: PATHEXT comes from the session value, not a
/// hardcoded list (the defaults only fill an unset/empty one).
#[test]
fn issue845_pathext_extensions_come_from_the_session_value() {
    assert_eq!(
        pathext_extensions(Some(".COM;.EXE;.PY")),
        vec![
            "".to_string(),
            ".COM".to_string(),
            ".EXE".to_string(),
            ".PY".to_string()
        ]
    );
    let defaults = pathext_extensions(None);
    // With no session value the function falls back to the ambient
    // PATHEXT environment before its built-in defaults, so the
    // case of the entries is the environment's own (`.EXE` on a
    // Windows runner, `.exe` in the built-in list). The claim this
    // pins is membership, not spelling: compare case-insensitively.
    let has_ext = |want: &str| defaults.iter().any(|e| e.eq_ignore_ascii_case(want));
    assert!(has_ext(".exe") && has_ext(".bat"));
}

/// niubash#845 end-to-end (unix): two `takes_value` flags sharing
/// one tool with different args must NOT share a cache entry —
/// the second flag's values are its own, not the first flag's.
#[cfg(unix)]
#[test]
fn issue845_flags_sharing_a_tool_with_different_args_do_not_collide() {
    let dir = unique_temp_dir("niubash-issue845-e2e");
    let mut flag_a = FlagDef {
        short: None,
        long: Some("--aa".to_string()),
        description: None,
        takes_value: true,
        values_source: None,
    };
    flag_a.values_source = Some(ValuesSource::Dynamic {
        values_from_command: spec("sh", &["-c", "printf 'from-a\\n'"]),
    });
    let mut flag_b = FlagDef {
        long: Some("--bb".to_string()),
        ..flag_a.clone()
    };
    flag_b.values_source = Some(ValuesSource::Dynamic {
        values_from_command: spec("sh", &["-c", "printf 'from-b\\n'"]),
    });
    let def = CommandDef {
        command: "t845".to_string(),
        description: None,
        flags: vec![flag_a, flag_b],
        subcommands: Vec::new(),
    };
    let mut definitions = HashMap::new();
    definitions.insert("t845".to_string(), def);
    let plugin = ExternalCompletionPlugin {
        definitions,
        mem_cache: Mutex::new(HashMap::new()),
        cache_dir: Some(dir.clone()),
        legacy_cache_dir: None,
    };
    let values_for = |input: &str| -> Vec<String> {
        let context = CompletionContext::new(dir.clone(), input.to_string(), input.len());
        plugin
            .complete(&context)
            .map(|result| result.completions)
            .unwrap_or_default()
    };
    assert_eq!(values_for("t845 --aa "), vec!["from-a".to_string()]);
    assert_eq!(
        values_for("t845 --bb "),
        vec!["from-b".to_string()],
        "the second flag must not be served the first flag's cached values"
    );
    // And the first flag still serves its own afterwards.
    assert_eq!(values_for("t845 --aa "), vec!["from-a".to_string()]);
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn issue839_dynamic_run_success_failure_and_timeout_shapes() {
    let dir = unique_temp_dir("niubash-issue839-run");
    // Success: stdout lines are the candidates.
    assert_eq!(
        run_dynamic_command(
            &spec("sh", &["-c", "printf 'alpha\\nbeta\\n'"]),
            None,
            Some(&dir),
            Duration::from_secs(5),
        ),
        Some(vec!["alpha".to_string(), "beta".to_string()])
    );
    // Non-zero exit: no candidates (and distinct in the log).
    assert_eq!(
        run_dynamic_command(
            &spec("sh", &["-c", "exit 3"]),
            None,
            Some(&dir),
            Duration::from_secs(5),
        ),
        None
    );
    // A hanging tool is bounded: killed at the timeout instead of
    // freezing the TAB path.
    let started = Instant::now();
    assert_eq!(
        run_dynamic_command(
            &spec("sh", &["-c", "sleep 5"]),
            None,
            Some(&dir),
            Duration::from_millis(300),
        ),
        None
    );
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "the bounded wait must return promptly, took {:?}",
        started.elapsed()
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// niubash#833: a poisoned mem-cache lock used to read as a
/// permanent cache miss, so `values_from_command` respawned its
/// subprocess on every TAB. The recovered guard must serve the
/// cached values instead.
#[cfg(unix)]
#[test]
fn issue833_poisoned_mem_cache_does_not_respawn_dynamic_command() {
    use std::os::unix::fs::PermissionsExt;

    let dir = std::env::temp_dir().join(format!(
        "niu-issue833-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let counter = dir.join("counter");
    let script = dir.join("tool.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho run >> \"{}\"\necho alpha\necho beta\n",
            counter.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut plugin = ExternalCompletionPlugin::new();
    // No disk cache: the in-memory cache is the only warm tier,
    // so a mem miss is directly observable as a subprocess respawn.
    plugin.cache_dir = None;
    plugin.definitions.insert(
        "issue833tool".to_string(),
        CommandDef {
            command: "issue833tool".to_string(),
            description: None,
            flags: vec![FlagDef {
                short: None,
                long: Some("--opt".to_string()),
                description: None,
                takes_value: true,
                values_source: Some(ValuesSource::Dynamic {
                    values_from_command: DynamicCommand {
                        cmd: script.to_string_lossy().into_owned(),
                        args: Vec::new(),
                        cache_ttl_secs: None,
                    },
                }),
            }],
            subcommands: Vec::new(),
        },
    );

    let runs = || {
        std::fs::read_to_string(&counter)
            .map(|s| s.lines().count())
            .unwrap_or(0)
    };
    let input = "issue833tool --opt ";
    let context = CompletionContext::new(PathBuf::from("."), input.to_string(), input.len());

    let first = plugin
        .complete(&context)
        .expect("dynamic values on first completion");
    assert!(first.completions.iter().any(|v| v == "alpha"));
    assert!(first.completions.iter().any(|v| v == "beta"));
    assert_eq!(runs(), 1, "first completion runs the subprocess once");

    let _ = plugin.complete(&context);
    assert_eq!(runs(), 1, "second completion is a warm mem-cache hit");

    // Poison the mem-cache lock the way a panic in a writer would.
    std::thread::scope(|scope| {
        let handle = scope.spawn(|| {
            let _guard = plugin.mem_cache.lock().unwrap();
            panic!("issue833: deliberate mem_cache poison");
        });
        assert!(handle.join().is_err());
    });
    assert!(
        plugin.mem_cache.lock().is_err(),
        "the lock must actually be poisoned for this pin to mean anything"
    );

    let third = plugin
        .complete(&context)
        .expect("dynamic values must survive mem-cache poison");
    assert_eq!(third.completions, first.completions);
    assert_eq!(
        runs(),
        1,
        "poisoned mem cache must not respawn the subprocess per TAB"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// niubash#841: the primary cache dir uses the NIU_ name and
/// ~/.niubash; the pre-rename WINSH_ name and ~/.winsh feed only
/// the read-only legacy fallback.
#[test]
fn issue841_cache_dir_resolution_uses_niu_names() {
    let _lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _restore = crate::test_support::ProcessEnvRestore::new(&[
        "NIU_COMPLETION_CACHE_DIR",
        "WINSH_COMPLETION_CACHE_DIR",
        "HOME",
        "USERPROFILE",
    ]);
    let home = unique_temp_dir("issue841-home");
    std::env::set_var("HOME", &home);
    std::env::remove_var("USERPROFILE");
    std::env::remove_var("NIU_COMPLETION_CACHE_DIR");
    std::env::remove_var("WINSH_COMPLETION_CACHE_DIR");

    // On Windows the resolver's home spelling is the long form
    // (runneradmin) while temp_dir hands out the 8.3 short form
    // (RUNNER~1) for the same directory; compare the home-based
    // expectations through the canonical long spelling there.
    // Elsewhere the comparison stays byte-exact.
    if cfg!(windows) {
        let spelled = |suffix: &str| -> Option<PathBuf> {
            std::fs::canonicalize(&home).ok().map(|base| {
                let base = base
                    .to_string_lossy()
                    .trim_start_matches(r"\\?\")
                    .to_string();
                suffix
                    .split('/')
                    .fold(PathBuf::from(base), |acc, part| acc.join(part))
            })
        };
        assert_eq!(resolve_cache_dir(), spelled(".niubash/completions/cache"));
        assert_eq!(legacy_cache_dir(), spelled(".winsh/completions/cache"));
    } else {
        assert_eq!(
            resolve_cache_dir(),
            Some(home.join(".niubash").join("completions").join("cache"))
        );
        assert_eq!(
            legacy_cache_dir(),
            Some(home.join(".winsh").join("completions").join("cache"))
        );
    }

    // The NIU_ variable names the primary directory.
    let custom = home.join("custom-cache");
    std::env::set_var("NIU_COMPLETION_CACHE_DIR", &custom);
    assert_eq!(resolve_cache_dir(), Some(custom.clone()));

    // The WINSH_ variable feeds only the legacy fallback — it
    // must not move the primary directory back.
    let legacy_custom = home.join("legacy-cache");
    std::env::set_var("WINSH_COMPLETION_CACHE_DIR", &legacy_custom);
    assert_eq!(legacy_cache_dir(), Some(legacy_custom));
    assert_eq!(resolve_cache_dir(), Some(custom));

    let _ = std::fs::remove_dir_all(&home);
}

/// niubash#841: a cache entry written by an older build into the
/// legacy directory is still served (no subprocess respawn), and
/// the legacy directory is not written in the process.
#[cfg(unix)]
#[test]
fn issue841_legacy_disk_cache_is_served_read_only() {
    use std::os::unix::fs::PermissionsExt;

    let root = unique_temp_dir("issue841-fallback");
    let primary = root.join("primary");
    let legacy = root.join("legacy");
    std::fs::create_dir_all(&primary).unwrap();
    std::fs::create_dir_all(&legacy).unwrap();
    let counter = root.join("counter");
    let script = root.join("tool.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho run >> \"{}\"\necho freshvalue\n",
            counter.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let cmd = script.to_string_lossy().into_owned();

    // Plant a legacy disk entry for this dynamic command. The
    // recorded tool mtime must match the script's, or the entry
    // is (correctly) judged stale.
    let tool_mtime_secs = std::fs::metadata(&script)
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Planted under the CURRENT key discipline (niubash#845):
    // the entry must carry the identity the resolver computes
    // for this exact dynamic command and resolved tool, and
    // live under that key's hashed filename, or the read is
    // (correctly) a miss.
    let spec = DynamicCommand {
        cmd: cmd.clone(),
        args: Vec::new(),
        cache_ttl_secs: None,
    };
    let cache_key = CacheKey::new("issue841tool", &spec, Some(script.clone()));
    let disk = DiskCache {
        source_cmd: cmd.clone(),
        cache_identity: cache_key.identity(),
        tool_path: Some(cmd.clone()),
        written_secs: SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        ttl_secs: 0,
        tool_mtime_secs: Some(tool_mtime_secs),
        values: vec!["legacyvalue".to_string()],
    };
    std::fs::write(
        legacy.join(cache_key.filename()),
        toml::to_string_pretty(&disk).unwrap(),
    )
    .unwrap();

    let mut plugin = ExternalCompletionPlugin::new();
    plugin.cache_dir = Some(primary.clone());
    plugin.legacy_cache_dir = Some(legacy.clone());
    plugin.definitions.insert(
        "issue841tool".to_string(),
        CommandDef {
            command: "issue841tool".to_string(),
            description: None,
            flags: vec![FlagDef {
                short: None,
                long: Some("--opt".to_string()),
                description: None,
                takes_value: true,
                values_source: Some(ValuesSource::Dynamic {
                    values_from_command: spec,
                }),
            }],
            subcommands: Vec::new(),
        },
    );

    let input = "issue841tool --opt ";
    let context = CompletionContext::new(PathBuf::from("."), input.to_string(), input.len());
    let result = plugin
        .complete(&context)
        .expect("the legacy disk entry must be served");
    assert_eq!(result.completions, vec!["legacyvalue".to_string()]);
    assert!(
        !counter.exists(),
        "a legacy hit must not respawn the subprocess"
    );
    assert!(
        std::fs::read_dir(&primary).unwrap().next().is_none(),
        "nothing is written anywhere on a legacy read hit"
    );

    let _ = std::fs::remove_dir_all(&root);
}

fn flag(long: &str) -> FlagDef {
    FlagDef {
        short: None,
        long: Some(long.to_string()),
        description: None,
        takes_value: false,
        values_source: None,
    }
}

fn git_def() -> CommandDef {
    CommandDef {
        command: "git".to_string(),
        description: None,
        flags: vec![flag("--version")],
        subcommands: vec![SubcommandDef {
            name: "checkout".to_string(),
            description: None,
            flags: vec![flag("--detach")],
        }],
    }
}

fn context(input: &str) -> CompletionContext {
    CompletionContext::new(PathBuf::new(), input.to_string(), input.len())
}

/// niubash#851: `effective_flags` must resolve the sub-command
/// from the current segment, not from whole-line token [1] —
/// `true; git checkout -<TAB>` serves checkout's flags, and a
/// quoted command word still resolves.
#[test]
fn issue851_effective_flags_uses_the_current_segment() {
    let def = git_def();

    let flags = ExternalCompletionPlugin::effective_flags(&def, &context("git checkout -"));
    assert_eq!(flags.len(), 1);
    assert_eq!(flags[0].long.as_deref(), Some("--detach"));

    let flags =
        ExternalCompletionPlugin::effective_flags(&def, &context("true; git checkout -"));
    assert_eq!(
        flags.len(),
        1,
        "the segment after `;` owns the completion, not the line's first command"
    );
    assert_eq!(flags[0].long.as_deref(), Some("--detach"));

    let flags = ExternalCompletionPlugin::effective_flags(&def, &context("'git' checkout -"));
    assert_eq!(flags[0].long.as_deref(), Some("--detach"));

    // No sub-command in the segment: top-level flags.
    let flags = ExternalCompletionPlugin::effective_flags(&def, &context("git -"));
    assert_eq!(flags[0].long.as_deref(), Some("--version"));
    let flags = ExternalCompletionPlugin::effective_flags(&def, &context("true; git -"));
    assert_eq!(flags[0].long.as_deref(), Some("--version"));
}
