use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn highlights_known_and_unknown_commands() {
    let highlighter = NiubashSyntaxHighlighter::new(&SyntaxHighlightConfig::default());
    let styled = highlighter.highlight("ls; definitely-not-a-niubash-command", 0);

    assert_eq!(
        style_for(&styled, "ls"),
        highlighter.style(SyntaxKind::Command)
    );
    assert_eq!(
        style_for(&styled, "definitely-not-a-niubash-command"),
        highlighter.style(SyntaxKind::UnknownToken)
    );
}

#[test]
fn highlights_main_syntax_tokens() {
    let highlighter = NiubashSyntaxHighlighter::new(&SyntaxHighlightConfig::default());
    let styled = highlighter.highlight("echo \"$HOME\" | grep --ignore-case foo # note", 0);

    assert_eq!(
        style_for(&styled, "echo"),
        highlighter.style(SyntaxKind::Builtin)
    );
    assert_eq!(
        style_for(&styled, "\"$HOME\""),
        highlighter.style(SyntaxKind::DoubleQuotedArgument)
    );
    assert_eq!(
        style_for(&styled, "|"),
        highlighter.style(SyntaxKind::CommandSeparator)
    );
    assert_eq!(
        style_for(&styled, "--ignore-case"),
        highlighter.style(SyntaxKind::DoubleHyphenOption)
    );
    assert_eq!(
        style_for(&styled, "# note"),
        highlighter.style(SyntaxKind::Comment)
    );
}

#[test]
fn highlights_engine_builtins_missing_from_the_old_static_table() {
    // GAP-9 (niubash#863): the builtin verdict comes from the
    // engine-folded role now, not the retired host table —
    // `printf` is an engine builtin the old `is_shell_builtin`
    // table never listed, so it used to fall through to the
    // known-command probe (Command) instead of painting
    // Builtin.
    let highlighter = NiubashSyntaxHighlighter::new(&SyntaxHighlightConfig::default());
    let styled = highlighter.highlight("printf '%s\\n' hello", 0);
    assert_eq!(
        style_for(&styled, "printf"),
        highlighter.style(SyntaxKind::Builtin)
    );
}

#[test]
fn highlights_existing_paths_and_prefixes() {
    let temp = unique_temp_dir("niubash-highlight-path");
    std::fs::create_dir_all(&temp).unwrap();
    let file = temp.join("sample.txt");
    std::fs::write(&file, "ok").unwrap();
    let prefix = temp.join("sam");
    let line = format!("cat {} {}", file.display(), prefix.display());

    let highlighter = NiubashSyntaxHighlighter::new(&SyntaxHighlightConfig::default());
    let styled = highlighter.highlight(&line, 0);

    assert_eq!(
        style_for(&styled, &file.display().to_string()),
        highlighter.style(SyntaxKind::Path)
    );
    assert_eq!(
        style_for(&styled, &prefix.display().to_string()),
        highlighter.style(SyntaxKind::PathPrefix)
    );

    let _ = std::fs::remove_dir_all(temp);
}

#[test]
fn highlights_aliases_and_exe_commands_as_commands() {
    let highlighter =
        NiubashSyntaxHighlighter::new_with_commands(&SyntaxHighlightConfig::default(), ["fetch"]);
    let styled = highlighter.highlight("fetch; which.exe winuxcmd", 0);

    assert_eq!(
        style_for(&styled, "fetch"),
        highlighter.style(SyntaxKind::Command)
    );
    assert_eq!(
        style_for(&styled, "which.exe"),
        highlighter.style(SyntaxKind::Command)
    );
}

#[test]
fn highlights_dynamic_functions_as_commands() {
    // GAP-4 (niubash#863): the function name reaches the
    // highlighter from the engine's live completion view, not
    // from a state field — define it in a real shell and hand
    // the shell to the highlighter, the same shape production
    // highlights in. GAP-7: the view is read through a short
    // completion attempt on that handle.
    let _env_lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT"]);
    let mut shell = crate::shell::Shell::new().unwrap();
    assert!(shell.execute_script("deploy_site() { true; }").is_ok());
    let shell = std::rc::Rc::new(std::cell::RefCell::new(shell));

    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from("."))));
    let highlighter = NiubashSyntaxHighlighter::new_with_commands_and_state(
        &SyntaxHighlightConfig::default(),
        std::iter::empty::<String>(),
        state,
    )
    .with_shell(shell.clone());
    let styled = highlighter.highlight("deploy_site --production", 0);

    assert_eq!(
        style_for(&styled, "deploy_site"),
        highlighter.style(SyntaxKind::Command)
    );
}

#[test]
fn highlights_existing_paths_at_command_position() {
    let temp = unique_temp_dir("niubash-highlight-command-path");
    std::fs::create_dir_all(&temp).unwrap();
    let file = temp.join("script.sh");
    std::fs::write(&file, "echo ok").unwrap();
    let line = file.display().to_string();

    let highlighter = NiubashSyntaxHighlighter::new(&SyntaxHighlightConfig::default());
    let styled = highlighter.highlight(&line, 0);

    assert_eq!(
        style_for(&styled, &line),
        highlighter.style(SyntaxKind::Path)
    );

    let _ = std::fs::remove_dir_all(temp);
}

#[test]
fn highlights_escaped_paths_as_paths() {
    let temp = unique_temp_dir("niubash-highlight-escaped-path");
    std::fs::create_dir_all(&temp).unwrap();
    let file = temp.join("two words.txt");
    std::fs::write(&file, "ok").unwrap();
    let line = format!("cat {}", file.display().to_string().replace(' ', "\\ "));

    let highlighter = NiubashSyntaxHighlighter::new(&SyntaxHighlightConfig::default());
    let styled = highlighter.highlight(&line, 0);

    assert_eq!(
        style_for(&styled, &file.display().to_string().replace(' ', "\\ ")),
        highlighter.style(SyntaxKind::Path)
    );

    let _ = std::fs::remove_dir_all(temp);
}

#[test]
fn honors_style_overrides_and_max_length() {
    let mut config = SyntaxHighlightConfig {
        max_length: Some(2),
        ..Default::default()
    };
    config
        .styles
        .insert("command".to_string(), "fg=magenta,bold".to_string());

    let highlighter = NiubashSyntaxHighlighter::new(&config);
    assert_eq!(
        highlighter.style(SyntaxKind::Command).foreground,
        Some(Color::Magenta)
    );
    assert!(highlighter.style(SyntaxKind::Command).is_bold);
    assert_eq!(highlighter.highlight("echo", 0).buffer[0].0, Style::new());
}

#[test]
fn highlights_plugin_provided_commands() {
    use crate::completion::external::{CommandDef, ExternalCompletionPlugin};

    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from("."))));
    {
        let mut s = state.lock().unwrap();
        let mut ext = ExternalCompletionPlugin::new();
        ext.load_definitions(vec![CommandDef {
            command: "dsh".to_string(),
            description: Some("DeepSeek Harness CLI".to_string()),
            flags: vec![],
            subcommands: vec![],
        }]);
        s.add_plugin(Arc::new(ext));
    }

    let highlighter = NiubashSyntaxHighlighter::new_with_commands_and_state(
        &SyntaxHighlightConfig::default(),
        std::iter::empty::<String>(),
        state,
    );
    let styled = highlighter.highlight("dsh web", 0);

    assert_eq!(
        style_for(&styled, "dsh"),
        highlighter.style(SyntaxKind::Command)
    );
}

#[test]
fn highlights_repl_only_commands_as_builtins() {
    // niu#260: `self-update` (and friends) are intercepted by the REPL
    // before engine command resolution, so they never appear on PATH and
    // must not be painted as unknown tokens.
    let highlighter = NiubashSyntaxHighlighter::new(&SyntaxHighlightConfig::default());

    for word in ["self-update", "update-niubash", "logout"] {
        let styled = highlighter.highlight(word, 0);
        assert_eq!(
            style_for(&styled, word),
            highlighter.style(SyntaxKind::Builtin),
            "expected {word} to highlight as builtin"
        );
    }
}

#[test]
fn repl_only_words_in_argument_position_stay_default() {
    let highlighter = NiubashSyntaxHighlighter::new(&SyntaxHighlightConfig::default());
    let styled = highlighter.highlight("echo self-update", 0);

    assert_eq!(
        style_for(&styled, "self-update"),
        highlighter.style(SyntaxKind::Default)
    );
}

/// Write a stand-in installed-command file for the live-probe tests.
/// On unix a PATH entry only counts as a command when it carries an
/// execute bit (GNU PATH lookup semantics), and `fs::write` creates
/// 0644 — which the probe correctly ignores there. Windows has no
/// execute bit; the `.exe` suffix matched via PATHEXT is what counts,
/// so the chmod is unix-only. (niubash#574)
fn write_probe_command(path: &std::path::Path) {
    std::fs::write(path, "binary").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// On-disk file name for a live-probe fixture command. On Windows
/// the engine resolves a bare word through PATHEXT, so the fixture
/// file carries the `.exe` suffix there. On unix the engine
/// resolves only the exact file name — verified against the engine
/// (rubash@368353e via the niu binary): a PATH holding only
/// `probe574fresh.exe` (0755) leaves `command -v probe574fresh`
/// at rc=1 and execution at rc=127, even with PATHEXT set — so
/// the unix fixture file uses the bare name. (niubash#574)
#[cfg(unix)]
fn probe_command_file_name(base: &str) -> String {
    base.to_string()
}

#[cfg(not(unix))]
fn probe_command_file_name(base: &str) -> String {
    format!("{base}.exe")
}

/// GAP-4 (niubash#863): a real shell whose session PATH is
/// `path` — the #574 live-probe pins read the probe env from
/// the engine's live completion view, so their env lives in
/// the session itself (the state fields they used to poke
/// retired with the snapshot). Returns the Rc; callers hand it
/// to the highlighter via `with_shell` (GAP-7: the attempt
/// handle replaces the installed bridge).
fn probe_shell(path: &str) -> std::rc::Rc<std::cell::RefCell<crate::shell::Shell>> {
    let mut shell = crate::shell::Shell::new().unwrap();
    shell.session_mut().variables().set("PATH", path);
    std::rc::Rc::new(std::cell::RefCell::new(shell))
}

fn probe_shell_set(
    shell: &std::rc::Rc<std::cell::RefCell<crate::shell::Shell>>,
    name: &str,
    value: &str,
) {
    shell
        .borrow_mut()
        .session_mut()
        .variables()
        .set(name, value);
}

/// niubash#574: a command installed mid-session is absent from the
/// startup command set, but the live probe finds it on PATH once the
/// memo is invalidated (the `wpm install` hook clears it).
#[test]
fn live_probe_renders_mid_session_install_known_after_invalidation() {
    let _env_lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT"]);
    let temp = unique_temp_dir("niubash-highlight-probe");
    std::fs::create_dir_all(&temp).unwrap();

    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from("."))));
    let shell = probe_shell(&temp.display().to_string());

    let highlighter = NiubashSyntaxHighlighter::new_with_commands_and_state(
        &SyntaxHighlightConfig::default(),
        std::iter::empty::<String>(),
        state.clone(),
    )
    .with_shell(shell.clone());

    let styled = highlighter.highlight("probe574fresh --help", 0);
    assert_eq!(
        style_for(&styled, "probe574fresh"),
        highlighter.style(SyntaxKind::UnknownToken)
    );

    // Install mid-session: the memoized miss still answers, so the name
    // keeps rendering unknown until the shell clears the memo.
    write_probe_command(&temp.join(probe_command_file_name("probe574fresh")));
    let styled = highlighter.highlight("probe574fresh --help", 0);
    assert_eq!(
        style_for(&styled, "probe574fresh"),
        highlighter.style(SyntaxKind::UnknownToken)
    );

    state.lock().unwrap().command_probe.clear();
    let styled = highlighter.highlight("probe574fresh --help", 0);
    assert_eq!(
        style_for(&styled, "probe574fresh"),
        highlighter.style(SyntaxKind::Command)
    );

    let _ = std::fs::remove_dir_all(temp);
}

/// The memo serves repeat paints: highlighting the same unknown name
/// must not re-walk PATH every keystroke (niubash#574 acceptance).
#[test]
fn live_probe_memo_prevents_repeated_path_walks() {
    let _env_lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT"]);
    let temp = unique_temp_dir("niubash-highlight-probe-memo");
    std::fs::create_dir_all(&temp).unwrap();

    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from("."))));
    let shell = probe_shell(&temp.display().to_string());

    let highlighter = NiubashSyntaxHighlighter::new_with_commands_and_state(
        &SyntaxHighlightConfig::default(),
        std::iter::empty::<String>(),
        state.clone(),
    )
    .with_shell(shell.clone());

    for flag in ["--help", "--version", "--flag"] {
        let styled = highlighter.highlight(&format!("probe574memo {flag}"), 0);
        assert_eq!(
            style_for(&styled, "probe574memo"),
            highlighter.style(SyntaxKind::UnknownToken)
        );
    }
    assert_eq!(state.lock().unwrap().command_probe.probe_count(), 1);

    let _ = std::fs::remove_dir_all(temp);
}

/// Gibberish still renders unknown through the probe path even after
/// invalidation — the probe answers what the filesystem says.
#[test]
fn live_probe_keeps_gibberish_unknown() {
    let _env_lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT"]);
    let temp = unique_temp_dir("niubash-highlight-probe-gibberish");
    std::fs::create_dir_all(&temp).unwrap();

    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from("."))));
    let shell = probe_shell(&temp.display().to_string());

    let highlighter = NiubashSyntaxHighlighter::new_with_commands_and_state(
        &SyntaxHighlightConfig::default(),
        std::iter::empty::<String>(),
        state.clone(),
    )
    .with_shell(shell.clone());

    state.lock().unwrap().command_probe.clear();
    let styled = highlighter.highlight("probe574notreal --help", 0);
    assert_eq!(
        style_for(&styled, "probe574notreal"),
        highlighter.style(SyntaxKind::UnknownToken)
    );

    let _ = std::fs::remove_dir_all(temp);
}

/// A PATH assignment or a `hash` table mutation retires the memo
/// through the fingerprint — no explicit clear needed (niubash#574).
#[test]
fn live_probe_retires_memo_when_path_or_hash_table_moves() {
    let _env_lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT"]);
    let temp_a = unique_temp_dir("niubash-highlight-probe-fp-a");
    let temp_b = unique_temp_dir("niubash-highlight-probe-fp-b");
    std::fs::create_dir_all(&temp_a).unwrap();
    std::fs::create_dir_all(&temp_b).unwrap();
    write_probe_command(&temp_b.join(probe_command_file_name("probe574fp")));

    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from("."))));
    let shell = probe_shell(&temp_a.display().to_string());

    let highlighter = NiubashSyntaxHighlighter::new_with_commands_and_state(
        &SyntaxHighlightConfig::default(),
        std::iter::empty::<String>(),
        state.clone(),
    )
    .with_shell(shell.clone());

    let styled = highlighter.highlight("probe574fp --help", 0);
    assert_eq!(
        style_for(&styled, "probe574fp"),
        highlighter.style(SyntaxKind::UnknownToken)
    );

    // PATH gained the install dir: the fingerprint moved, so the next
    // paint re-probes and finds the command with no explicit clear.
    // (GAP-4: the fingerprint is the engine's whole-env fingerprint,
    // so a PATH move — like the hash-table move below — retires the
    // memo through the same single key.)
    let grown = format!("{};{}", temp_a.display(), temp_b.display());
    probe_shell_set(&shell, "PATH", &grown);
    let styled = highlighter.highlight("probe574fp --help", 0);
    assert_eq!(
        style_for(&styled, "probe574fp"),
        highlighter.style(SyntaxKind::Command)
    );

    // A `hash` table mutation also retires the memo: shrink PATH again
    // so the miss is memoized under a new fingerprint, add the command
    // where the new PATH can see it, then flip the serialized table
    // the engine publishes on `hash -r`/`-d`/`-p`.
    probe_shell_set(&shell, "PATH", &temp_a.display().to_string());
    let styled = highlighter.highlight("probe574fp --help", 0);
    assert_eq!(
        style_for(&styled, "probe574fp"),
        highlighter.style(SyntaxKind::UnknownToken)
    );
    write_probe_command(&temp_a.join(probe_command_file_name("probe574fp")));
    probe_shell_set(&shell, "__RUBASH_HASH_TABLE", "probe574fp=D:/x$1$1");
    let styled = highlighter.highlight("probe574fp --help", 0);
    assert_eq!(
        style_for(&styled, "probe574fp"),
        highlighter.style(SyntaxKind::Command)
    );

    let _ = std::fs::remove_dir_all(temp_a);
    let _ = std::fs::remove_dir_all(temp_b);
}

/// Bare words only reach the PATH probe — names carrying a path
/// separator or drive colon stay path-kind candidates, never probes.
#[test]
fn live_probe_skips_path_shaped_words() {
    let _env_lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT"]);
    let temp = unique_temp_dir("niubash-highlight-probe-skip");
    std::fs::create_dir_all(&temp).unwrap();

    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from("."))));
    let shell = probe_shell(&temp.display().to_string());

    let highlighter = NiubashSyntaxHighlighter::new_with_commands_and_state(
        &SyntaxHighlightConfig::default(),
        std::iter::empty::<String>(),
        state.clone(),
    )
    .with_shell(shell.clone());

    let styled = highlighter.highlight("dir/probe574missing", 0);
    assert_eq!(
        style_for(&styled, "dir/probe574missing"),
        highlighter.style(SyntaxKind::UnknownToken)
    );
    assert_eq!(state.lock().unwrap().command_probe.probe_count(), 0);

    let _ = std::fs::remove_dir_all(temp);
}

fn style_for(styled: &StyledText, fragment: &str) -> Style {
    styled
        .buffer
        .iter()
        .find(|(_, text)| text == fragment)
        .or_else(|| {
            styled
                .buffer
                .iter()
                .find(|(_, text)| text.contains(fragment))
        })
        .map(|(style, _)| *style)
        .unwrap_or_else(|| panic!("missing fragment {fragment:?} in {:?}", raw_parts(styled)))
}

fn raw_parts(styled: &StyledText) -> Vec<String> {
    styled.buffer.iter().map(|(_, text)| text.clone()).collect()
}

/// niubash#627 G2: highlighting roots `/tmp` spellings in the
/// shared state's session tmp base (the engine-resolved TMPDIR
/// backing) — a file that exists only under that base highlights
/// as a path. A stateless highlighter falls back to the process
/// temp dir and misses the same spelling.
#[test]
fn issue627_g2_highlight_follows_the_states_tmp_base() {
    use std::sync::{Arc, Mutex};

    struct EnvGuard {
        name: &'static str,
        previous: Option<std::ffi::OsString>,
    }
    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match &self.previous {
                Some(value) => std::env::set_var(self.name, value),
                None => std::env::remove_var(self.name),
            }
        }
    }

    let _env_lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let scratch = std::env::temp_dir().join(format!(
        "niubash-g2-highlight-{}-{}",
        std::process::id(),
        nanos
    ));
    let root = scratch.join("root");
    let session_base = scratch.join("session-temp");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&session_base).unwrap();
    let file_name = format!("g2mark-{}.txt", std::process::id());
    std::fs::write(session_base.join(&file_name), "x").unwrap();
    let _root = EnvGuard {
        name: "NIU_ROOT",
        previous: std::env::var_os("NIU_ROOT"),
    };
    std::env::set_var("NIU_ROOT", &root);

    let mut state = CompletionState::new(PathBuf::from("/"));
    state.tmp_base = session_base.clone();
    let highlighter = NiubashSyntaxHighlighter::new_with_commands_and_state(
        &SyntaxHighlightConfig::default(),
        std::iter::empty::<String>(),
        Arc::new(Mutex::new(state)),
    );
    let line = format!("cat /tmp/{file_name}");
    let styled = highlighter.highlight(&line, 0);
    assert_eq!(
        style_for(&styled, &format!("/tmp/{file_name}")),
        highlighter.style(SyntaxKind::Path)
    );

    // Stateless: the process temp holds no such file, so the
    // spelling is not confirmed as a path.
    let plain = NiubashSyntaxHighlighter::new(&SyntaxHighlightConfig::default());
    let styled = plain.highlight(&line, 0);
    assert_ne!(
        style_for(&styled, &format!("/tmp/{file_name}")),
        plain.style(SyntaxKind::Path)
    );

    let _ = std::fs::remove_dir_all(scratch);
}

#[test]
fn issue628_simulated_spellings_are_paths() {
    // Classified spellings: the registry arm answers on every
    // platform for the shell-invented families (device, fd
    // alias, net); the /proc content spellings reach Path on
    // Windows through the registry and elsewhere through the
    // real procfs existence check — the styled outcome is the
    // same.
    for spelling in [
        "/dev/null",
        "/dev/zero",
        "/dev/full",
        "/dev/stdin",
        "/dev/stdout",
        "/dev/stderr",
        "/dev/fd/3",
        "/dev/tcp/127.0.0.1/80",
        "/dev/udp/example.invalid/53",
        "/proc/self/status",
        "/proc/self/exe",
        "/proc/self/root",
        "/dev/fd",
        "/dev/tcp",
        "/proc/self",
        "/proc",
    ] {
        assert_eq!(
            path_kind(spelling, &std::env::temp_dir()),
            Some(SyntaxKind::Path),
            "{spelling} must highlight as a path"
        );
    }
    // The registry pre-check itself: /proc directory spellings
    // are simulation only where the simulation lives.
    assert!(is_simulated_path("/dev/null"));
    assert!(is_simulated_path("/dev/fd/3"));
    assert!(is_simulated_path("/dev/tcp/127.0.0.1/80"));
    assert_eq!(is_simulated_path("/proc/self"), cfg!(windows));
    // niubash#758: the root link classifies through the same
    // registry arm as its sibling links.
    assert_eq!(is_simulated_path("/proc/self/root"), cfg!(windows));
    // The zero/full devices joined the registry as first-class
    // classes with the audit-D5 simulation (rubash#1898, landed
    // via rubash#2015), so the registry arm serves them now —
    // niubash#688 re-derived this pin from the registry.
    assert!(is_simulated_path("/dev/zero"));
    assert!(is_simulated_path("/dev/full"));
    // Spellings the registry does not serve are not simulated,
    // and ordinary words fall through to the existence check
    // untouched.
    assert!(!is_simulated_path("/etc/passwd"));
    assert!(!is_simulated_path("plain-word"));
}

#[test]
fn issue628_simulated_paths_do_not_render_as_unknown() {
    let highlighter = NiubashSyntaxHighlighter::new(&SyntaxHighlightConfig::default());

    // Command position: a simulated path used as the command
    // word must not fall to UnknownToken (the red foreground).
    let styled = highlighter.highlight("/dev/null", 0);
    assert_eq!(
        style_for(&styled, "/dev/null"),
        highlighter.style(SyntaxKind::Path)
    );

    // Argument position: recognized as paths, not left Default.
    let styled = highlighter.highlight("cat /dev/null /dev/fd/3", 0);
    assert_eq!(
        style_for(&styled, "/dev/null"),
        highlighter.style(SyntaxKind::Path)
    );
    assert_eq!(
        style_for(&styled, "/dev/fd/3"),
        highlighter.style(SyntaxKind::Path)
    );

    // The registry pre-check must not disarm the existence
    // check: a genuinely nonexistent ordinary path stays
    // unstyled as an argument and UnknownToken at command
    // position.
    let styled = highlighter.highlight("cat /no/such/file-xyz-628", 0);
    assert_eq!(
        style_for(&styled, "/no/such/file-xyz-628"),
        highlighter.style(SyntaxKind::Default)
    );
    let styled = highlighter.highlight("/no/such/file-xyz-628", 0);
    assert_eq!(
        style_for(&styled, "/no/such/file-xyz-628"),
        highlighter.style(SyntaxKind::UnknownToken)
    );
}

fn unique_temp_dir(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("{}-{}-{}", prefix, std::process::id(), nanos))
}
/// niubash#1208: with a wide PATH the first probe scans every
/// directory once into the PATH image; every later name — hit or
/// miss — is answered from the image, never by re-walking. (The
/// per-name memo alone could not do this: each growing prefix of a
/// typed command is a distinct name, hence a fresh walk.)
#[test]
fn live_probe_scans_wide_path_once_for_many_names() {
    let _env_lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT"]);
    let root = unique_temp_dir("niubash-1208-index");
    let mut dirs: Vec<PathBuf> = Vec::new();
    for d in 0..60 {
        let dir = root.join(format!("dir{d:02}"));
        std::fs::create_dir_all(&dir).unwrap();
        for f in 0..8 {
            write_probe_command(&dir.join(probe_command_file_name(&format!("idx{d}cmd{f}"))));
        }
        dirs.push(dir);
    }
    let path = std::env::join_paths(dirs.iter())
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from("."))));
    let shell = probe_shell(&path);
    let highlighter = NiubashSyntaxHighlighter::new_with_commands_and_state(
        &SyntaxHighlightConfig::default(),
        std::iter::empty::<String>(),
        state.clone(),
    )
    .with_shell(shell.clone());

    // Hits in the first and last PATH dirs render as commands.
    for name in ["idx0cmd0", "idx59cmd7", "idx30cmd3"] {
        let styled = highlighter.highlight(&format!("{name} --help"), 0);
        assert_eq!(
            style_for(&styled, name),
            highlighter.style(SyntaxKind::Command),
            "{name} should resolve through the image"
        );
    }
    // Misses render unknown — answered by absence from the image.
    for name in ["idx0cmd99", "neverinstalled", "idx60cmd0"] {
        let styled = highlighter.highlight(&format!("{name} --help"), 0);
        assert_eq!(
            style_for(&styled, name),
            highlighter.style(SyntaxKind::UnknownToken),
            "{name} should stay unknown"
        );
    }
    // Six names, one scan.
    assert_eq!(state.lock().unwrap().command_probe.probe_count(), 1);

    let _ = std::fs::remove_dir_all(root);
}

/// niubash#1208: the image is keyed by the probe's inputs, so a
/// PATH change retires it — a command that arrives with the new
/// PATH is recognised on the next paint, with exactly one rescan.
#[test]
fn live_probe_rebuilds_path_image_when_path_moves() {
    let _env_lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT"]);
    let root = unique_temp_dir("niubash-1208-rebuild");
    let dir_a = root.join("a");
    let dir_b = root.join("b");
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&dir_b).unwrap();
    write_probe_command(&dir_b.join(probe_command_file_name("probe1208late")));

    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from("."))));
    let shell = probe_shell(&dir_a.display().to_string());
    let highlighter = NiubashSyntaxHighlighter::new_with_commands_and_state(
        &SyntaxHighlightConfig::default(),
        std::iter::empty::<String>(),
        state.clone(),
    )
    .with_shell(shell.clone());

    let styled = highlighter.highlight("probe1208late --help", 0);
    assert_eq!(
        style_for(&styled, "probe1208late"),
        highlighter.style(SyntaxKind::UnknownToken)
    );
    assert_eq!(state.lock().unwrap().command_probe.probe_count(), 1);

    // PATH grows to cover the install dir: the next paint rescans
    // once and the command renders known.
    let grown = std::env::join_paths([&dir_a, &dir_b])
        .unwrap()
        .to_string_lossy()
        .into_owned();
    probe_shell_set(&shell, "PATH", &grown);
    let styled = highlighter.highlight("probe1208late --help", 0);
    assert_eq!(
        style_for(&styled, "probe1208late"),
        highlighter.style(SyntaxKind::Command)
    );
    assert_eq!(state.lock().unwrap().command_probe.probe_count(), 2);

    let _ = std::fs::remove_dir_all(root);
}

/// niubash#1208: the process-env probe behind shell-less
/// highlighters shares the image — one scan serves every name.
#[test]
fn process_probe_scans_wide_path_once_for_many_names() {
    let _env_lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT"]);
    let root = unique_temp_dir("niubash-1208-process");
    let mut dirs: Vec<PathBuf> = Vec::new();
    for d in 0..40 {
        let dir = root.join(format!("pdir{d:02}"));
        std::fs::create_dir_all(&dir).unwrap();
        for f in 0..6 {
            write_probe_command(&dir.join(probe_command_file_name(&format!("pidx{d}cmd{f}"))));
        }
        dirs.push(dir);
    }
    std::env::set_var("PATH", std::env::join_paths(dirs.iter()).unwrap());

    let highlighter = NiubashSyntaxHighlighter::new(&SyntaxHighlightConfig::default());
    for name in ["pidx0cmd0", "pidx39cmd5"] {
        let styled = highlighter.highlight(&format!("{name} --help"), 0);
        assert_eq!(
            style_for(&styled, name),
            highlighter.style(SyntaxKind::Command),
            "{name} should resolve through the image"
        );
    }
    let styled = highlighter.highlight("pidxnotreal --help", 0);
    assert_eq!(
        style_for(&styled, "pidxnotreal"),
        highlighter.style(SyntaxKind::UnknownToken)
    );
    assert_eq!(highlighter.local_probe.lock().unwrap().probe_count(), 1);

    let _ = std::fs::remove_dir_all(root);
}

/// Create a file symlink, failing loudly when the platform refuses:
/// the #1331 pin must never silently pass without a link on disk.
fn create_file_symlink(target: &std::path::Path, link: &std::path::Path) {
    #[cfg(windows)]
    let result = std::os::windows::fs::symlink_file(target, link);
    #[cfg(unix)]
    let result = std::os::unix::fs::symlink(target, link);
    result.unwrap_or_else(|e| {
        panic!(
            "create file symlink {} -> {} failed: {e}",
            link.display(),
            target.display()
        )
    });
}

/// niubash#1331: a PATH entry exposed through a symlink to a regular
/// file (gsudo's `sudo.exe` is the field case) must land in the PATH
/// image under the link's name. `DirEntry::metadata` does not follow
/// symlinks, so the index used to skip every link entry and the
/// highlighter painted the command UnknownToken even though `which`
/// and execution resolve it. A dangling link must stay out.
#[test]
fn path_index_includes_symlinks_to_regular_files() {
    let temp = unique_temp_dir("niubash-1331-symlink");
    std::fs::create_dir_all(&temp).unwrap();

    let real_name = probe_command_file_name("zzreal1331");
    let real = temp.join(&real_name);
    write_probe_command(&real);

    let link_name = probe_command_file_name("zzsym1331");
    let link = temp.join(&link_name);
    create_file_symlink(&real, &link);

    let dangling_name = probe_command_file_name("zzdangle1331");
    let dangling = temp.join(&dangling_name);
    create_file_symlink(&temp.join("zzmissing1331-target"), &dangling);

    let names = build_path_index(std::slice::from_ref(&temp));
    assert!(
        names.contains(&path_index_name(&real_name)),
        "regular file {real_name} must be indexed"
    );
    assert!(
        names.contains(&path_index_name(&link_name)),
        "symlink {link_name} -> regular file must be indexed (niubash#1331)"
    );
    assert!(
        !names.contains(&path_index_name(&dangling_name)),
        "dangling symlink {dangling_name} must not be indexed"
    );

    let _ = std::fs::remove_dir_all(temp);
}
