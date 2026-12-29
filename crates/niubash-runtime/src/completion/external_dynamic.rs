impl ExternalCompletionPlugin {
    /// Read a fresh disk-cache entry for `cache_key` from `dir`,
    /// warming the in-memory cache on a hit. Returns the cached
    /// values, or None on any miss (no directory, absent file,
    /// unparsable, identity mismatch, stale). The identity check is
    /// niubash#845's: an entry written for a different key (owner,
    /// args, TTL, or tool) is not this call's entry, whichever
    /// directory it is read from — the primary directory and the
    /// niubash#841 legacy fallback are held to the same rule.
    fn read_disk_cache(
        &self,
        dir: Option<&Path>,
        cache_key: &CacheKey,
        mem_key: &str,
        tool_path: Option<&Path>,
    ) -> Option<Vec<String>> {
        let cache_file = dir?.join(cache_key.filename());
        if !cache_file.exists() {
            return None;
        }
        let contents = std::fs::read_to_string(&cache_file).ok()?;
        let disk: DiskCache = toml::from_str(&contents).ok()?;
        if disk.cache_identity != mem_key || disk.is_stale(tool_path) {
            log::debug!(
                "ExternalCompletionPlugin: disk cache stale {:?}",
                cache_file
            );
            return None;
        }
        log::debug!("ExternalCompletionPlugin: disk cache hit {:?}", cache_file);
        // Warm in-memory cache (niubash#833: poison recovery)
        self.mem_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                mem_key.to_string(),
                MemEntry {
                    values: disk.values.clone(),
                    tool_mtime_secs: disk.tool_mtime_secs,
                    expires_at_secs: (disk.ttl_secs > 0).then(|| disk.written_secs + disk.ttl_secs),
                },
            );
        Some(disk.values)
    }

    /// Run (or use cached) dynamic sub-process to obtain candidate values.
    ///
    /// Lookup order:
    ///   1. In-memory cache (same session, already verified)
    ///   2. Disk cache file (survives restarts; validated via mtime / TTL)
    ///      2b. Pre-rename legacy disk cache, read-only (niubash#841)
    ///   3. Sub-process execution → write disk cache → populate memory cache
    fn resolve_dynamic(
        &self,
        owner_command: &str,
        spec: &DynamicCommand,
        context: &CompletionContext,
    ) -> Option<CompletionResult> {
        let tool_path = which_tool(
            &spec.cmd,
            context.session_path.as_deref(),
            context.session_pathext.as_deref(),
        );
        let tool_mtime_secs = tool_path
            .as_deref()
            .and_then(|p| std::fs::metadata(p).ok())
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map(|d| d.as_secs());
        // niubash#845: ONE key over every input (owner, cmd, args,
        // TTL, tool identity) drives the mem cache, the disk file
        // name, and the disk entry validation below.
        let cache_key = CacheKey::new(owner_command, spec, tool_path.clone());
        let mem_key = cache_key.identity();
        let now_secs = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        // ── 1. In-memory cache ────────────────────────────────────────────────
        // niubash#833: recover a poisoned mem-cache lock instead of
        // treating every lookup as a miss (which respawned the
        // values_from_command subprocess on every TAB).
        {
            let mem = self.mem_cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = mem.get(&mem_key) {
                if entry.is_fresh(now_secs, tool_mtime_secs) {
                    return self.filter_values(&entry.values, context);
                }
            }
        }

        // ── 2. Disk cache ─────────────────────────────────────────────────────
        if let Some(values) = self.read_disk_cache(
            self.cache_dir.as_deref(),
            &cache_key,
            &mem_key,
            tool_path.as_deref(),
        ) {
            return self.filter_values(&values, context);
        }
        // niubash#841: read-fallback to the pre-rename cache
        // directory. Legacy entries are served (and warmed into
        // memory) but the legacy directory is never written again —
        // the next subprocess refresh lands in the primary directory.
        if let Some(values) = self.read_disk_cache(
            self.legacy_cache_dir.as_deref(),
            &cache_key,
            &mem_key,
            tool_path.as_deref(),
        ) {
            return self.filter_values(&values, context);
        }

        // ── 3. Sub-process ────────────────────────────────────────────────────
        log::debug!(
            "ExternalCompletionPlugin: running {:?} {:?}",
            spec.cmd,
            spec.args
        );
        let values = run_dynamic_command(
            spec,
            context.session_path.as_deref(),
            self.cache_dir.as_deref(),
            DYNAMIC_COMMAND_TIMEOUT,
        )?;

        let written_secs = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        // Write disk cache
        if let Some(ref cache_dir) = self.cache_dir {
            let disk = DiskCache {
                source_cmd: format!("{} {}", spec.cmd, spec.args.join(" ")),
                cache_identity: mem_key.clone(),
                tool_path: tool_path
                    .as_ref()
                    .map(|path| path.to_string_lossy().into_owned()),
                written_secs,
                ttl_secs: spec.cache_ttl_secs.unwrap_or(0),
                tool_mtime_secs,
                values: values.clone(),
            };
            match toml::to_string_pretty(&disk) {
                Ok(serialised) => {
                    let cache_file = cache_dir.join(cache_key.filename());
                    if let Err(e) = std::fs::write(&cache_file, serialised) {
                        log::warn!(
                            "ExternalCompletionPlugin: failed to write cache {:?}: {}",
                            cache_file,
                            e
                        );
                    } else {
                        log::debug!(
                            "ExternalCompletionPlugin: wrote disk cache {:?}",
                            cache_file
                        );
                    }
                }
                Err(e) => {
                    log::warn!("ExternalCompletionPlugin: serialise error: {}", e);
                }
            }
        }

        // Update in-memory cache (niubash#833: poison recovery)
        self.mem_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                mem_key,
                MemEntry {
                    values: values.clone(),
                    tool_mtime_secs,
                    expires_at_secs: spec
                        .cache_ttl_secs
                        .map(|ttl| written_secs.saturating_add(ttl)),
                },
            );

        self.filter_values(&values, context)
    }

    /// Filter a value list by the current word and configured match behavior.
    fn filter_values(
        &self,
        values: &[String],
        context: &CompletionContext,
    ) -> Option<CompletionResult> {
        let word = context.get_current_word().unwrap_or_default();
        let matches: Vec<String> = values
            .iter()
            .filter(|v| context.behavior.matches(v, &word))
            .cloned()
            .collect();
        if matches.is_empty() {
            None
        } else {
            Some(CompletionResult::new(matches))
        }
    }
}

/// niubash#839: failure warnings are once-per-session per shape. A
/// broken tool would otherwise warn on every Tab press; silence after
/// the first warning keeps the failure discoverable (it is in the
/// log) without spamming it, and — the point of the change — a
/// failure is never again indistinguishable from a legitimately
/// empty result in the log.
static DYNAMIC_WARNED_SPAWN: AtomicBool = AtomicBool::new(false);
static DYNAMIC_WARNED_NONZERO: AtomicBool = AtomicBool::new(false);
static DYNAMIC_WARNED_TIMEOUT: AtomicBool = AtomicBool::new(false);

fn warn_dynamic_once(flag: &AtomicBool, message: String) {
    if !flag.swap(true, Ordering::SeqCst) {
        log::warn!("ExternalCompletionPlugin: {}", message);
    }
}

/// Run one dynamic completion tool with a bounded wait, returning its
/// stdout lines on success (niubash#839).
///
/// Failure shapes are DISTINCT in the log and all return `None`
/// (no candidates — the same user-visible degradation as a
/// legitimately empty result, which logs nothing): spawn failure,
/// non-zero exit, and timeout each warn once per session. Stdout
/// goes to a scratch file, not a pipe, so a tool that out-writes the
/// pipe buffer cannot wedge the bounded wait (the same isolation
/// shape as the git prompt's spawn). The session PATH, when the
/// completer snapshot carries one, is handed to the child so the
/// spawn resolves the same tool `which_tool` fingerprinted.
fn run_dynamic_command(
    spec: &DynamicCommand,
    session_path: Option<&str>,
    scratch_dir: Option<&Path>,
    timeout: Duration,
) -> Option<Vec<String>> {
    static SCRATCH_SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SCRATCH_SEQ.fetch_add(1, Ordering::Relaxed);
    let scratch = scratch_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(std::env::temp_dir)
        .join(format!(
            "niu-dynamic-completion-{}-{}.out",
            std::process::id(),
            seq
        ));
    let sink = match std::fs::File::create(&scratch) {
        Ok(file) => file,
        Err(err) => {
            warn_dynamic_once(
                &DYNAMIC_WARNED_SPAWN,
                format!(
                    "dynamic completion tool '{}' could not start (scratch file): {}",
                    spec.cmd, err
                ),
            );
            return None;
        }
    };
    let mut command = crate::console_guard::suppressed_command(&spec.cmd);
    command
        .args(&spec.args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::from(sink));
    if let Some(path) = session_path {
        command.env("PATH", path);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) => {
            warn_dynamic_once(
                &DYNAMIC_WARNED_SPAWN,
                format!(
                    "dynamic completion tool '{}' failed to spawn: {}",
                    spec.cmd, err
                ),
            );
            let _ = std::fs::remove_file(&scratch);
            return None;
        }
    };
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    break None;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => break None,
        }
    };
    let Some(status) = status else {
        warn_dynamic_once(
            &DYNAMIC_WARNED_TIMEOUT,
            format!(
                "dynamic completion tool '{}' exceeded the {}s completion bound and was killed",
                spec.cmd,
                timeout.as_secs()
            ),
        );
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_file(&scratch);
        return None;
    };
    if !status.success() {
        warn_dynamic_once(
            &DYNAMIC_WARNED_NONZERO,
            format!(
                "dynamic completion tool '{}' exited with {} (no candidates served)",
                spec.cmd, status
            ),
        );
        let _ = std::fs::remove_file(&scratch);
        return None;
    }
    let stdout = std::fs::read_to_string(&scratch).unwrap_or_default();
    let _ = std::fs::remove_file(&scratch);
    Some(
        stdout
            .lines()
            .map(|line| line.trim().to_string())
            .filter(|line| !line.is_empty())
            .collect(),
    )
}

fn merge_command_def(existing: &mut CommandDef, incoming: CommandDef) {
    if existing.description.is_none() {
        existing.description = incoming.description;
    }

    for flag in incoming.flags {
        if let Some(existing_flag) = existing
            .flags
            .iter_mut()
            .find(|existing_flag| same_flag(existing_flag, &flag))
        {
            merge_flag_def(existing_flag, flag);
        } else {
            existing.flags.push(flag);
        }
    }

    for subcommand in incoming.subcommands {
        if !existing
            .subcommands
            .iter()
            .any(|existing_subcommand| existing_subcommand.name == subcommand.name)
        {
            existing.subcommands.push(subcommand);
        }
    }
}

fn merge_flag_def(existing: &mut FlagDef, incoming: FlagDef) {
    if existing.short.is_none() {
        existing.short = incoming.short;
    }
    if existing.long.is_none() {
        existing.long = incoming.long;
    }
    if existing.description.is_none() {
        existing.description = incoming.description;
    }
    if !existing.takes_value {
        existing.takes_value = incoming.takes_value;
    }
    if existing.values_source.is_none() {
        existing.values_source = incoming.values_source;
    }
}

fn same_flag(left: &FlagDef, right: &FlagDef) -> bool {
    left.long.is_some() && left.long == right.long
        || left.short.is_some() && left.short == right.short
}

/// Locate a tool binary in PATH, returning its full path (for mtime checks).
///
/// niubash#839: the probe runs against the SESSION env PATH the
/// completer snapshots (`session_path`), not the process PATH. A tool
/// that exists only on the session PATH — an interactive
/// `export PATH=...` the process env never saw — was invisible to the
/// mtime fingerprint even though the spawn below resolves it, so its
/// cache entry could never go stale. `None` keeps the stateless
/// fallback: the process PATH, for contexts built outside a session.
/// The candidate suffixes for a Windows tool probe: the bare name
/// first, then the PATHEXT entries (niubash#845). PATHEXT comes from
/// the session env when the completer snapshot carries it, else the
/// process env; the historical `.exe .bat .cmd` list is only the
/// fallback when neither env sets PATHEXT at all. Before #845 the
/// list was hardcoded, so a tool whose extension lived only in a
/// session PATHEXT (`.py`, a custom `.ps1` shim, …) was missed →
/// `tool_path = None` → the mtime leg of staleness was skipped and a
/// ttl-less disk entry survived binary upgrades forever.
#[cfg_attr(not(windows), allow(dead_code))] // pinned cross-platform; consumed on Windows
fn pathext_extensions(session_pathext: Option<&str>) -> Vec<String> {
    let raw = session_pathext
        .map(str::to_string)
        .or_else(|| std::env::var("PATHEXT").ok());
    let mut extensions = vec![String::new()];
    match raw {
        Some(raw) => {
            for entry in raw.split(';') {
                let entry = entry.trim();
                if entry.starts_with('.') && !extensions.iter().any(|e| e == entry) {
                    extensions.push(entry.to_string());
                }
            }
            if extensions.len() == 1 {
                extensions.extend([".exe", ".bat", ".cmd"].iter().map(|s| s.to_string()));
            }
        }
        None => extensions.extend([".exe", ".bat", ".cmd"].iter().map(|s| s.to_string())),
    }
    extensions
}

fn which_tool(
    name: &str,
    session_path: Option<&str>,
    session_pathext: Option<&str>,
) -> Option<PathBuf> {
    // Probe PATHEXT-style suffixes on Windows only, mirroring
    // `resolve_command_path` in runtime.rs. On Unix the bare name is the
    // only candidate — a literal `name.exe` in an earlier PATH directory
    // must not shadow the real extensionless `name` — and it must carry an
    // executable bit.
    let extensions: Vec<String> = if cfg!(windows) {
        pathext_extensions(session_pathext)
    } else {
        vec![String::new()]
    };

    let path_env = match session_path {
        Some(path) => path.to_string(),
        None => std::env::var("PATH").ok()?,
    };
    for dir in std::env::split_paths(&path_env) {
        for ext in &extensions {
            let candidate = dir.join(format!("{}{}", name, ext));
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// True when `path` names a file we may execute: a regular file, plus — on
/// Unix — any executable bit set.
#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    match std::fs::metadata(path) {
        Ok(metadata) => metadata.is_file() && metadata.permissions().mode() & 0o111 != 0,
        Err(_) => false,
    }
}
