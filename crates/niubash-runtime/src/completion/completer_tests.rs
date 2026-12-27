use super::*;

#[test]
fn test_completer_creation() {
    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from(
        "/home/user",
    ))));
    let completer = NiubashCompleter::new(state);
    assert!(completer.state.lock().is_ok());
}

#[test]
fn attempt_compdef_produces_candidates() {
    use crate::test_support::PROCESS_STATE_LOCK;
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Dropping this Shell must not take the test process's PATH
    // with it (see ProcessEnvRestore).
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT"]);

    let mut shell = crate::shell::Shell::new().unwrap();
    assert!(shell
        .execute_script(
            r#"
niu_git_comp() {
NIU_COMP_RESULT="alpha	First"$'\n'"beta"
}
"#
        )
        .is_ok());
    shell.compdefs = vec![("git".to_string(), "niu_git_comp".to_string())];
    let shell = std::rc::Rc::new(std::cell::RefCell::new(shell));

    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from("."))));
    let mut completer = NiubashCompleter::with_shell(state, shell.clone());
    let suggestions = completer.complete("git ", 4);

    let alpha = suggestions
        .iter()
        .find(|s| s.value == "alpha")
        .unwrap_or_else(|| panic!("missing compdef candidate, got {suggestions:?}"));
    assert_eq!(alpha.description.as_deref(), Some("First"));
    assert!(suggestions.iter().any(|s| s.value == "beta"));
    // Drop the Shell inside this test, while _env_restore is still
    // armed: the completer's handle holds an Rc clone, so drop it
    // first, then the test's own Rc.
    drop(completer);
    drop(shell);
}

/// B5 compdef word fidelity: NIU_COMP_WORDS must equal bash's
/// COMP_WORDS for the segment — the in-progress word appears exactly
/// once, and after trailing whitespace the current word is the empty
/// word at COMP_CWORD (previously the in-progress word was appended
/// a second time, and the trailing-space shape dropped the empty
/// word while COMP_CWORD still pointed at its slot).
#[test]
fn b5_compdef_words_match_bash_comp_words() {
    use crate::test_support::PROCESS_STATE_LOCK;
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT"]);

    let temp = unique_temp_dir("niubash-b5-compdef-words");
    std::fs::create_dir_all(&temp).unwrap();
    let dump = temp.join("dump.txt");
    let dump_native = dump.to_string_lossy().replace('\\', "/");
    let mut shell = crate::shell::Shell::new().unwrap();
    assert!(shell
        .execute_script(&format!(
            r#"
niu_git_comp() {{
echo "W=[$NIU_COMP_WORDS] C=$NIU_COMP_CWORD" > "{dump_native}"
NIU_COMP_RESULT="cand"
}}
"#
        ))
        .is_ok());
    shell.compdefs = vec![("git".to_string(), "niu_git_comp".to_string())];
    let shell = std::rc::Rc::new(std::cell::RefCell::new(shell));

    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from("."))));
    let mut completer = NiubashCompleter::with_shell(state, shell.clone());

    // Cursor inside the partial word: it is COMP_WORDS[COMP_CWORD],
    // present exactly once.
    let _ = completer.complete("git co", 6);
    assert_eq!(
        std::fs::read_to_string(&dump).unwrap().trim_end(),
        "W=[git co] C=1",
        "the in-progress word must not be duplicated in NIU_COMP_WORDS"
    );

    // Cursor after trailing whitespace: the current word is empty
    // but still occupies the COMP_CWORD slot.
    let _ = completer.complete("git ", 4);
    assert_eq!(
        std::fs::read_to_string(&dump).unwrap().trim_end(),
        "W=[git ] C=1",
        "the empty current word must occupy the COMP_CWORD slot"
    );

    let _ = std::fs::remove_dir_all(&temp);
}

/// niubash#836: a command with BOTH a GNU compspec and a
/// `NIU_COMPDEFS` compdef is owned by the compspec — the compdef's
/// candidates must not merge into its set. The control half (no
/// compspec registered) proves the compdef still fires there.
#[test]
fn issue836_compdef_skipped_when_compspec_owns_the_command() {
    use crate::test_support::PROCESS_STATE_LOCK;
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT"]);

    let mut shell = crate::shell::Shell::new().unwrap();
    assert!(shell
        .execute_script(
            r#"
niu_git_comp() {
NIU_COMP_RESULT="compdefonly"
}
complete -W 'speconly' git
"#
        )
        .is_ok());
    shell.compdefs = vec![("git".to_string(), "niu_git_comp".to_string())];
    let shell = std::rc::Rc::new(std::cell::RefCell::new(shell));

    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from("."))));
    let mut completer = NiubashCompleter::with_shell(state, shell.clone());
    let suggestions = completer.complete("git ", 4);
    assert_eq!(
        suggestions
            .iter()
            .map(|suggestion| suggestion.value.as_str())
            .collect::<Vec<_>>(),
        vec!["speconly"],
        "the compspec owns git: the compdef candidate must not merge in"
    );

    // Control: the same compdef without a compspec still produces
    // its candidate.
    let mut shell = crate::shell::Shell::new().unwrap();
    assert!(shell
        .execute_script(
            r#"
niu_git_comp() {
NIU_COMP_RESULT="compdefonly"
}
"#
        )
        .is_ok());
    shell.compdefs = vec![("git".to_string(), "niu_git_comp".to_string())];
    let shell = std::rc::Rc::new(std::cell::RefCell::new(shell));

    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from("."))));
    let mut completer = NiubashCompleter::with_shell(state, shell.clone());
    let suggestions = completer.complete("git ", 4);
    assert!(
        suggestions.iter().any(|s| s.value == "compdefonly"),
        "without a compspec the compdef must still fire, got {suggestions:?}"
    );
}

/// niubash#836: `command_words_before_cursor` must split on the
/// cursor segment's real separators only — a `|`/`;` inside quotes
/// is word text, not a command boundary.
#[test]
fn issue836_command_words_before_cursor_uses_the_quoted_segment() {
    let words = |input: &str| {
        let context = CompletionContext::new(PathBuf::from("."), input.to_string(), input.len());
        command_words_before_cursor(&context)
    };
    // The quoted `|` after the last real separator used to become
    // the boundary, leaving the fragment `b"` as the command word.
    assert_eq!(
        words("mycmd \"a|b\" ar"),
        Some(vec![
            "mycmd".to_string(),
            "a|b".to_string(),
            "ar".to_string()
        ])
    );
    assert_eq!(
        words("true; mycmd \"a|b\" ar"),
        Some(vec![
            "mycmd".to_string(),
            "a|b".to_string(),
            "ar".to_string()
        ])
    );
    assert_eq!(
        words("mycmd 'a;b' ar"),
        Some(vec![
            "mycmd".to_string(),
            "a;b".to_string(),
            "ar".to_string()
        ])
    );
    // Real separators still split.
    assert_eq!(
        words("echo \"a|b\"; mycmd ar"),
        Some(vec!["mycmd".to_string(), "ar".to_string()])
    );
    assert_eq!(
        words("ls | mycmd ar"),
        Some(vec!["mycmd".to_string(), "ar".to_string()])
    );
}

/// niubash#851: the compdef candidate filter must honor the
/// configured matcher like every other source. The compdef below
/// returns `Alpha`; completing `git AL` under the default
/// (case-insensitive) behavior must offer it — the old hardcoded
/// case-sensitive `starts_with` filter silently dropped it.
#[test]
fn issue851_compdef_filter_honors_the_configured_matcher() {
    use crate::test_support::PROCESS_STATE_LOCK;
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT"]);

    let mut shell = crate::shell::Shell::new().unwrap();
    assert!(shell
        .execute_script(
            r#"
niu_git_comp() {
NIU_COMP_RESULT="Alpha"$'\n'"beta"
}
"#
        )
        .is_ok());
    shell.compdefs = vec![("git".to_string(), "niu_git_comp".to_string())];
    let shell = std::rc::Rc::new(std::cell::RefCell::new(shell));

    let context = CompletionContext::new(PathBuf::from("."), "git AL".to_string(), 6);
    // GAP-7 (niubash#863): the direct compdef call now takes the
    // open attempt explicitly.
    let mut shell = shell.borrow_mut();
    let faces = shell.completion_host_faces();
    let mut attempt = shell.session_mut().begin_completion_attempt();
    let mut run = AttemptRun {
        attempt: &mut attempt,
        faces: &faces,
    };
    let result = compdef_suggestions(&context, Some(&mut run))
        .unwrap_or_else(|| panic!("compdef must produce candidates for `git AL`"));
    assert!(
        result.completions.iter().any(|value| value == "Alpha"),
        "case-insensitive matching must keep `Alpha` for query `AL`, got {:?}",
        result.completions
    );
    assert!(
        !result.completions.iter().any(|value| value == "beta"),
        "`beta` does not match `AL` in any mode"
    );
}
#[test]
fn compspec_candidates_flow_through_rubash_hook() {
    use crate::test_support::PROCESS_STATE_LOCK;
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Dropping this Shell must not take the test process's PATH
    // with it (see ProcessEnvRestore).
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT"]);

    let mut shell = crate::shell::Shell::new().unwrap();
    // Register a GNU compspec on the rubash executor via the `complete`
    // builtin, exactly as a user script would.
    assert!(shell
        .execute_script("complete -W 'alpha beta gamma' mycmd")
        .is_ok());
    let shell = std::rc::Rc::new(std::cell::RefCell::new(shell));

    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from("."))));
    let mut completer = NiubashCompleter::with_shell(state, shell.clone());
    // Completing the second word of `mycmd a`: the compspec wordlist
    // filtered by the prefix `a` must yield `alpha` through the hook.
    let suggestions = completer.complete("mycmd a", 7);

    assert!(
        suggestions.iter().any(|s| s.value == "alpha"),
        "missing compspec candidate alpha, got {suggestions:?}"
    );
    // Drop the Shell inside this test, while _env_restore is still
    // armed: the completer's handle holds an Rc clone, so drop it
    // first, then the test's own Rc.
    drop(completer);
    drop(shell);
}

#[test]
fn compspec_remote_path_replaces_only_the_path() {
    use crate::test_support::PROCESS_STATE_LOCK;
    let _lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _restore =
        crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT", "COMP_WORDBREAKS"]);
    let mut shell = crate::shell::Shell::new().unwrap();
    // Model ssh.bash's remote listing without making an SSH connection.
    shell
        .execute_script(
            "_remote() { COMPREPLY=(/opt/ha/config/); }; complete -o nospace -F _remote scp",
        )
        .unwrap();
    let shell = std::rc::Rc::new(std::cell::RefCell::new(shell));
    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from("."))));
    let mut completer = NiubashCompleter::with_shell(state, shell.clone());
    for prefix in [
        "scp h2:",
        "scp jan@h2:",
        "scp ",
        r#"scp "h2":"#,
        r"scp h\2:",
    ] {
        let mut line = format!("{prefix}/opt/ha/con");
        let suggestions = completer.complete(&line, line.len());
        assert_eq!(suggestions.len(), 1);
        let s = &suggestions[0];
        assert!(!s.append_whitespace);
        line.replace_range(s.span.start..s.span.end, &s.value);
        assert_eq!(line, format!("{prefix}/opt/ha/config/"));
    }

    // Whole-word replies and literal colons still replace the whole argument.
    for line in [r"scp h2\:/opt/ha/con", "scp 'h2:/opt/ha/con'", "scp C:/con"] {
        let suggestions = completer.complete(line, line.len());
        assert_eq!(suggestions[0].span.start, "scp ".len(), "{line}");
    }
    // Use a non-path-segment escape (`\-`) for backslash-quoted host equivalence:
    // under rubash#2919 / rubash#4771, `\` before `[a-zA-Z0-9._]` stays literal
    // on all platforms (so `h\2` does not dequote to `h2`).
    let hosts = ["h-2", r#""h-2""#, r"h\-2"];
    for reply in hosts {
        shell
            .borrow_mut()
            .execute_script(&format!(
                "_remote() {{ COMPREPLY=('{reply}:/opt/ha/config/'); }}"
            ))
            .unwrap();
        for host in hosts {
            let mut line = format!("scp {host}:/opt/ha/con");
            let suggestions = completer.complete(&line, line.len());
            let s = &suggestions[0];
            line.replace_range(s.span.start..s.span.end, &s.value);
            assert_eq!(line, format!("scp {reply}:/opt/ha/config/"));
        }
    }
    // Pin rubash#2919: `h\2` keeps its literal backslash, so a reply for `h2:`
    // does not match the `h\2:` host prefix and replaces only the path portion.
    shell
        .borrow_mut()
        .execute_script("_remote() { COMPREPLY=('h2:/opt/ha/config/'); }")
        .unwrap();
    let mut literal_bs_line = r"scp h\2:/opt/ha/con".to_string();
    let literal_bs_suggestions = completer.complete(&literal_bs_line, literal_bs_line.len());
    let s = &literal_bs_suggestions[0];
    assert_eq!(s.span.start, r"scp h\2:".len());
    literal_bs_line.replace_range(s.span.start..s.span.end, &s.value);
    assert_eq!(literal_bs_line, r"scp h\2:h2:/opt/ha/config/");

    shell
        .borrow_mut()
        .execute_script("COMP_WORDBREAKS=' ='; _remote() { COMPREPLY=(/opt/ha/config/); }")
        .unwrap();
    let line = "scp h2:/opt/ha/con";
    let suggestions = completer.complete(line, line.len());
    assert_eq!(suggestions[0].span.start, "scp ".len());

    // Rubash falls back to default breaks when the variable is empty.
    shell
        .borrow_mut()
        .execute_script(r#"COMP_WORDBREAKS=''; _remote() { COMPREPLY=("$2"); }"#)
        .unwrap();
    let suggestions = completer.complete(line, line.len());
    assert_eq!(suggestions[0].value, "/opt/ha/con");
    assert_eq!(suggestions[0].span.start, "scp h2:".len());
}

#[test]
fn issue837_engine_nospace_policy_reaches_suggestions() {
    use crate::test_support::PROCESS_STATE_LOCK;
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT"]);

    let mut shell = crate::shell::Shell::new().unwrap();
    // A compspec carrying -o nospace: the engine's insert policy
    // (rubash#2573 CompletionPolicy.suppress_append) must reach
    // the Suggestion's append_whitespace through the completer —
    // before niubash#837 the host used Session::complete and
    // the policy never crossed.
    assert!(shell
        .execute_script("complete -o nospace -W 'zzone zztwo' mycmd837")
        .is_ok());
    let shell = std::rc::Rc::new(std::cell::RefCell::new(shell));

    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from("."))));
    let mut completer = NiubashCompleter::with_shell(state, shell.clone());
    let suggestions = completer.complete("mycmd837 zz", 11);
    let zzone = suggestions
        .iter()
        .find(|s| s.value == "zzone")
        .unwrap_or_else(|| panic!("missing engine candidate, got {suggestions:?}"));
    assert!(
        !zzone.append_whitespace,
        "-o nospace must suppress the appended space: {zzone:?}"
    );
}

#[test]
fn fallback_escaped_trailing_blank_keeps_argument_separator() {
    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from("."))));
    let completer = NiubashCompleter::new(state);
    let context = CompletionContext::new(PathBuf::new(), "cmd al".to_string(), 6);
    for (path, append) in [
        ("alpha ", true),
        ("alpha\t", true),
        ("alpha  ", true),
        ("alpha /", false),
    ] {
        let text = crate::completion::path::format_shell_path(path, None);
        for suppress in [false, true] {
            let mut result = CompletionResult::with_descriptions(vec![text.clone()], vec![None]);
            result.suppress_append = suppress;
            let suggestions = completer.format_completions_for(result, &context);
            assert_eq!(
                suggestions[0].append_whitespace,
                append && !suppress,
                "{text:?}"
            );
        }
    }
    assert!(!should_append_completion_whitespace("alpha\\"));
    assert!(!should_append_completion_whitespace("alpha\\\\ "));
}

#[test]
fn issue837_format_completions_carries_descriptions_and_suppress_append() {
    // The shaping half of the contract: a CompletionResult
    // built the way the engine leg now builds it (descriptions
    // unzipped from Candidate.description, suppress_append from
    // the attempt's policy) must surface both on the Suggestion.
    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from("."))));
    let completer = NiubashCompleter::new(state);
    let mut result = CompletionResult::with_descriptions(
        vec!["alpha".to_string()],
        vec![Some("First".to_string())],
    );
    result.suppress_append = true;
    // GAP-9 (niubash#863): the retired `format_completions`
    // fresh-context wrapper is gone — the span now reads from
    // the pipeline's own context, so the test builds the same
    // context the wrapper used to build and calls
    // `format_completions_for` directly.
    let context = CompletionContext::new(PathBuf::new(), "cmd al".to_string(), 6);
    let suggestions = completer.format_completions_for(result, &context);
    assert_eq!(suggestions.len(), 1);
    assert_eq!(suggestions[0].description.as_deref(), Some("First"));
    assert!(!suggestions[0].append_whitespace);

    // Control: without the policy the text-shape rule appends.
    let result = CompletionResult::with_descriptions(
        vec!["alpha".to_string()],
        vec![Some("First".to_string())],
    );
    let suggestions = completer.format_completions_for(result, &context);
    assert!(suggestions[0].append_whitespace);
}

#[test]
fn compspec_owns_the_command_over_static_definition_tables() {
    use crate::test_support::PROCESS_STATE_LOCK;
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let mut shell = crate::shell::Shell::new().unwrap();
    // `git` ships a static definition table (subcommands + flags) in the
    // embedded assets. A compspec registered for it must own the command:
    // the static table contributes nothing.
    assert!(shell.execute_script("complete -W 'zzz' git").is_ok());
    let shell = std::rc::Rc::new(std::cell::RefCell::new(shell));

    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from("."))));
    let mut completer = NiubashCompleter::with_shell(state, shell.clone());
    let suggestions = completer.complete("git ", 4);

    assert_eq!(
        suggestions
            .iter()
            .map(|suggestion| suggestion.value.as_str())
            .collect::<Vec<_>>(),
        vec!["zzz"],
        "a compspec must suppress the static table and the path fallback"
    );
}

#[test]
fn issue830_compspec_probe_uses_cursor_segment_command_word() {
    use crate::test_support::PROCESS_STATE_LOCK;
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT"]);

    let mut shell = crate::shell::Shell::new().unwrap();
    assert!(shell.execute_script("complete -W 'zzz' git").is_ok());
    let shell = std::rc::Rc::new(std::cell::RefCell::new(shell));

    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from("."))));
    let mut completer = NiubashCompleter::with_shell(state, shell.clone());

    // niubash#830: the probe used to take the first whitespace
    // token of the WHOLE line, so on each of these lines it asked
    // has_compspec about the wrong word ("true;", "VAR=1", "(",
    // "sudo"), missed git's compspec, and let the static table
    // answer. The compspec must own git's arguments on all of
    // them: its candidate arrives and no static-table candidate
    // (e.g. the `checkout` subcommand) leaks in.
    for line in ["true; git ", "VAR=1 git ", "sudo x; git "] {
        let suggestions = completer.complete(line, line.len());
        let values: Vec<&str> = suggestions
            .iter()
            .map(|suggestion| suggestion.value.as_str())
            .collect();
        assert!(
            values.contains(&"zzz"),
            "{line:?}: compspec candidate must flow, got {values:?}"
        );
        assert!(
            !values.contains(&"checkout"),
            "{line:?}: static git table must stay suppressed, got {values:?}"
        );
    }

    // '( git ': the host-side contract is that the probe names
    // git, the compspec gate engages, and the static table stays
    // suppressed. Whether the engine then yields candidates
    // inside an unclosed subshell is the engine's own segment
    // handling, so this shape pins only the no-leak half.
    let suggestions = completer.complete("( git ", "( git ".len());
    assert!(
        !suggestions
            .iter()
            .any(|suggestion| suggestion.value == "checkout"),
        "'( git ': static git table must stay suppressed, got {suggestions:?}"
    );

    // The issue's headline regression shape, exact: the compspec
    // is the ONLY source for git's arguments after a separator.
    let suggestions = completer.complete("true; git ", "true; git ".len());
    assert_eq!(
        suggestions
            .iter()
            .map(|suggestion| suggestion.value.as_str())
            .collect::<Vec<_>>(),
        vec!["zzz"]
    );
}

#[test]
fn issue2856_empty_initial_compspec_gate() {
    // B5-11 (rubash#2856 / niubash#863): the host gate for the
    // `-E`/`-I` compspecs is `Session::has_compspec_at(line,
    // cursor)`, and a governing compspec answer suppresses the
    // cwd/alias/function overlays (ruling Q-C (i)). These shapes
    // are pinned at the completer layer because the PTY chain
    // drives the same shapes through TAB (niubash#927: a bare TAB
    // on an empty word reaches the completer exactly like a
    // non-empty word).
    use crate::test_support::PROCESS_STATE_LOCK;
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT"]);

    let temp_dir = unique_temp_dir("niubash-b511-empty-initial");
    std::fs::create_dir_all(&temp_dir).unwrap();

    let complete_with = |registrations: &str, line: &str, cursor: usize| -> Vec<String> {
        let mut shell = crate::shell::Shell::new().unwrap();
        assert!(shell.execute_script(registrations).is_ok());
        let shell = std::rc::Rc::new(std::cell::RefCell::new(shell));
        let state = Arc::new(Mutex::new(CompletionState::new(temp_dir.clone())));
        let mut completer = NiubashCompleter::with_shell(state, shell.clone());
        completer
            .complete(line, cursor)
            .iter()
            .map(|suggestion| suggestion.value.clone())
            .collect()
    };

    // Empty line + only `-E`: the wordlist owns the answer.
    assert_eq!(
        complete_with("complete -E -W 'eone etwo'", "", 0),
        vec!["eone".to_string(), "etwo".to_string()],
        "empty line + -E must return the -E wordlist with no cwd overlay"
    );
    // Whitespace-only at EOL + only `-I` (W1: `-E` does not
    // trigger here; `-I` does).
    assert_eq!(
        complete_with("complete -I -W 'ione itwo'", "   ", 3),
        vec!["ione".to_string(), "itwo".to_string()],
        "whitespace-only line at EOL + -I must return the -I wordlist with no cwd overlay"
    );
    // Column 0 ahead of the command name + only `-E` (W2: the
    // empty-line arm, not `-I`).
    assert_eq!(
        complete_with("complete -E -W 'eone etwo'", "   ls", 0),
        vec!["eone".to_string(), "etwo".to_string()],
        "column 0 ahead of the command name + -E must return the -E wordlist"
    );
    // Command word + only `-D` (Q-D guard): the wordlist never
    // governs; the host's command completion answers. The
    // command-word answer is pinned on the in-memory alias
    // overlay, not on PATH or the process cwd: the TAB path has
    // no PATH-command source (CommandCompleter is reachable
    // only via `complete_specific(Command)`), and a
    // cwd-dependent shape races with other tests in the
    // parallel lib run (CI red on #926).
    let values = complete_with(
        "complete -D -W 'dalpha dbeta'\nalias dprog='echo hi'",
        "d",
        1,
    );
    assert!(
        !values.iter().any(|value| value == "dalpha"),
        "command word + only -D must never offer the -D wordlist, got {values:?}"
    );
    assert!(
        values.iter().any(|value| value.ends_with("dprog")),
        "command word + only -D must offer host command completion, got {values:?}"
    );

    let _ = std::fs::remove_dir_all(temp_dir);
}

#[test]
fn glob_completion_uses_the_engine_glob_filename() {
    use crate::test_support::PROCESS_STATE_LOCK;
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT"]);

    let temp_dir = unique_temp_dir("niubash-glob-completion");
    std::fs::create_dir_all(&temp_dir).unwrap();
    for name in ["alpha.txt", "alpine.txt", "beta.txt"] {
        std::fs::write(temp_dir.join(name), name).unwrap();
    }

    let mut shell = crate::shell::Shell::new().unwrap();
    let script = format!("cd {}", temp_dir.display());
    assert!(shell.execute_script(&script).is_ok());
    let shell = std::rc::Rc::new(std::cell::RefCell::new(shell));

    let state = Arc::new(Mutex::new(CompletionState::new(temp_dir.clone())));
    let mut completer = NiubashCompleter::with_shell(state, shell.clone());
    let suggestions =
        completer.complete_specific(SpecificCompletion::Glob, "cat al*", "cat al*".len());

    assert_eq!(
        suggestions
            .iter()
            .map(|suggestion| suggestion.value.as_str())
            .collect::<Vec<_>>(),
        vec!["alpha.txt", "alpine.txt"],
        "glob-complete-word globs the word plus '*' through Session::glob_filename"
    );
    for suggestion in &suggestions {
        assert_eq!(suggestion.span.start, 4);
        assert_eq!(suggestion.span.end, 7);
    }

    let _ = std::fs::remove_dir_all(temp_dir);
}

#[test]
fn gap11_engine_directory_candidate_gets_slash_and_directory_style() {
    // GAP-11 (niubash#863): an engine-produced directory
    // candidate used to be accepted with a SPACE appended — the
    // host guessed append-whitespace from a trailing `/` the
    // engine never adds. The kind now drives it: a Directory
    // candidate arrives with a `/` and paints with the
    // directory style.
    use crate::test_support::PROCESS_STATE_LOCK;
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT"]);

    let temp_dir = unique_temp_dir("niubash-gap11-dir");
    std::fs::create_dir_all(temp_dir.join("srcdir")).unwrap();
    std::fs::write(temp_dir.join("somefile.tar"), "x").unwrap();

    let mut shell = crate::shell::Shell::new().unwrap();
    assert!(shell
        .execute_script(&format!("cd {}", temp_dir.display()))
        .is_ok());
    assert!(shell
        .execute_script("export LS_COLORS='di=01;34:ln=01;36:ex=01;32:*.tar=01;31'")
        .is_ok());
    assert!(shell.execute_script("complete -A directory mycmd").is_ok());
    let shell = std::rc::Rc::new(std::cell::RefCell::new(shell));

    let state = Arc::new(Mutex::new(CompletionState::new(temp_dir.clone())));
    let mut completer = NiubashCompleter::with_shell(state, shell.clone());
    let suggestions = completer.complete("mycmd src", "mycmd src".len());

    assert_eq!(
        suggestions
            .iter()
            .map(|suggestion| suggestion.value.as_str())
            .collect::<Vec<_>>(),
        vec!["srcdir/"],
        "an engine directory candidate must arrive with a trailing slash"
    );
    let dir = &suggestions[0];
    assert!(
        !dir.append_whitespace,
        "a directory candidate must not append a space"
    );
    let colors = crate::completion::FileColors::parse("di=01;34:ln=01;36:ex=01;32:*.tar=01;31");
    assert_eq!(
        dir.style,
        colors.style_for(crate::completion::CandidateKind::Directory, "srcdir")
    );

    let _ = std::fs::remove_dir_all(temp_dir);
}

#[test]
fn gap11_engine_file_candidate_gets_space_and_suffix_style() {
    // GAP-11 (niubash#863): the file half of the same contract
    // — an engine file candidate keeps its bare text, appends a
    // space on accept, and paints by the LS_COLORS suffix rule
    // (a plain file with no rule paints nothing).
    use crate::test_support::PROCESS_STATE_LOCK;
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT"]);

    let temp_dir = unique_temp_dir("niubash-gap11-file");
    std::fs::create_dir_all(temp_dir.join("srcdir")).unwrap();
    std::fs::write(temp_dir.join("somefile.tar"), "x").unwrap();
    std::fs::write(temp_dir.join("plain.txt"), "x").unwrap();

    let mut shell = crate::shell::Shell::new().unwrap();
    assert!(shell
        .execute_script(&format!("cd {}", temp_dir.display()))
        .is_ok());
    assert!(shell
        .execute_script("export LS_COLORS='di=01;34:ln=01;36:ex=01;32:*.tar=01;31'")
        .is_ok());
    assert!(shell.execute_script("complete -A file mycmd").is_ok());
    let shell = std::rc::Rc::new(std::cell::RefCell::new(shell));

    let state = Arc::new(Mutex::new(CompletionState::new(temp_dir.clone())));
    let mut completer = NiubashCompleter::with_shell(state, shell.clone());
    let colors = crate::completion::FileColors::parse("di=01;34:ln=01;36:ex=01;32:*.tar=01;31");

    let suggestions = completer.complete("mycmd somef", "mycmd somef".len());
    assert_eq!(
        suggestions
            .iter()
            .map(|suggestion| suggestion.value.as_str())
            .collect::<Vec<_>>(),
        vec!["somefile.tar"]
    );
    let file = &suggestions[0];
    assert!(file.append_whitespace);
    assert_eq!(
        file.style,
        colors.style_for(crate::completion::CandidateKind::File, "somefile.tar")
    );

    let suggestions = completer.complete("mycmd plain", "mycmd plain".len());
    assert_eq!(
        suggestions
            .iter()
            .map(|suggestion| suggestion.value.as_str())
            .collect::<Vec<_>>(),
        vec!["plain.txt"]
    );
    assert!(suggestions[0].append_whitespace);
    assert!(suggestions[0].style.is_none());

    let _ = std::fs::remove_dir_all(temp_dir);
}

#[test]
#[cfg(unix)]
fn gap11_engine_symlink_to_dir_is_directory_by_action() {
    // GAP-11 (niubash#863): the generator-classification
    // principle at the host boundary — the SAME entry is a
    // Directory under a directory action (the action follows
    // links) and a Symlink under a plain file listing.
    use crate::test_support::PROCESS_STATE_LOCK;
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT"]);

    let temp_dir = unique_temp_dir("niubash-gap11-symlink");
    std::fs::create_dir_all(temp_dir.join("realdir")).unwrap();
    std::os::unix::fs::symlink("realdir", temp_dir.join("linkdir")).unwrap();

    let mut shell = crate::shell::Shell::new().unwrap();
    assert!(shell
        .execute_script(&format!("cd {}", temp_dir.display()))
        .is_ok());
    assert!(shell
        .execute_script("export LS_COLORS='di=01;34:ln=01;36:ex=01;32:*.tar=01;31'")
        .is_ok());
    assert!(shell.execute_script("complete -A directory mycmd").is_ok());
    let shell = std::rc::Rc::new(std::cell::RefCell::new(shell));

    let state = Arc::new(Mutex::new(CompletionState::new(temp_dir.clone())));
    let mut completer = NiubashCompleter::with_shell(state, shell.clone());
    let colors = crate::completion::FileColors::parse("di=01;34:ln=01;36:ex=01;32:*.tar=01;31");

    let suggestions = completer.complete("mycmd link", "mycmd link".len());
    assert_eq!(
        suggestions
            .iter()
            .map(|suggestion| suggestion.value.as_str())
            .collect::<Vec<_>>(),
        vec!["linkdir/"]
    );
    assert!(!suggestions[0].append_whitespace);
    assert_eq!(
        suggestions[0].style,
        colors.style_for(crate::completion::CandidateKind::Directory, "linkdir")
    );

    // The same entry under a file action: a bare Symlink, space
    // appended, link paint.
    assert!(shell
        .borrow_mut()
        .execute_script("complete -A file mycmd")
        .is_ok());
    let suggestions = completer.complete("mycmd link", "mycmd link".len());
    assert_eq!(
        suggestions
            .iter()
            .map(|suggestion| suggestion.value.as_str())
            .collect::<Vec<_>>(),
        vec!["linkdir"]
    );
    assert!(suggestions[0].append_whitespace);
    assert_eq!(
        suggestions[0].style,
        colors.style_for(crate::completion::CandidateKind::Symlink, "linkdir")
    );

    let _ = std::fs::remove_dir_all(temp_dir);
}

#[test]
fn test_load_completion_dirs() {
    let mut state = CompletionState::new(PathBuf::from("."));
    state.load_completion_dirs(&[]);
    // Should have registered at least the command plugin
    assert!(state
        .plugins
        .iter()
        .any(|p| p.name() == "command-completion"));
}

#[test]
fn completer_span_covers_escaped_shell_word() {
    let temp_dir = unique_temp_dir("niubash-completer-span");
    std::fs::create_dir_all(&temp_dir).unwrap();
    std::fs::write(temp_dir.join("two words.txt"), "two").unwrap();

    let state = Arc::new(Mutex::new(CompletionState::new(temp_dir.clone())));
    let mut completer = NiubashCompleter::new(state);
    let input = "ls two\\ w";
    let suggestions = completer.complete(input, input.len());

    let suggestion = suggestions
        .iter()
        .find(|suggestion| suggestion.value == "two\\ words.txt")
        .unwrap_or_else(|| panic!("missing suggestion, got {suggestions:?}"));
    assert_eq!(suggestion.span.start, 3);
    assert_eq!(suggestion.span.end, input.len());

    let _ = std::fs::remove_dir_all(temp_dir);
}

/// niubash#747 (a): candidate generation over a 6000-entry
/// directory must not scale with per-entry stats. The old
/// enumeration paid ~36–90µs/entry (≈220–550 ms for this
/// directory). The hard guarantee here
/// is structural — the session cache's metadata counter stays
/// within the refinement window — with a loose clock bound as
/// an end-to-end smoke shape (parallel test load makes tight
/// budgets meaningless; the counter does not care).
#[test]
fn issue747_large_directory_candidate_generation_budget() {
    let temp_dir = unique_temp_dir("niubash-issue747-perf");
    std::fs::create_dir_all(&temp_dir).unwrap();
    for i in 0..6000 {
        std::fs::write(temp_dir.join(format!("entry{i:04}")), "x").unwrap();
    }

    let state = Arc::new(Mutex::new(CompletionState::new(temp_dir.clone())));
    let probe = {
        let state = state.lock().unwrap();
        DirCacheHandle::with_shared(
            state.dir_cache.clone(),
            SessionKey::new(temp_dir.clone(), String::new()),
        )
    };
    let mut completer = NiubashCompleter::new(state);
    let start = std::time::Instant::now();
    let suggestions = completer.complete("ls ", 3);
    let elapsed = start.elapsed();
    assert_eq!(
        suggestions.len(),
        6000,
        "every entry must be offered, got {}",
        suggestions.len()
    );
    // The load-bearing assertion is structural, not the clock:
    // one enumeration, and per-entry metadata bounded by the
    // refinement window — a return of the per-entry stat shape
    // (2000 stats) fails here on any machine, loaded or not.
    let (enumerations, metadata_calls) = probe.stats();
    assert_eq!(enumerations, 1, "one session query enumerates once");
    assert!(
        metadata_calls <= crate::completion::path::EXEC_REFINE_LIMIT,
        "per-entry metadata must stay bounded by the refinement \
         window, got {metadata_calls} for 6000 entries"
    );
    // The clock is a smoke bound only, sized for a loaded CI
    // machine: the pre-fix shape measured ~180 ms idle for this
    // directory on the issue's machine class and grows with the
    // entry count, while the stat-free shape stays flat.
    assert!(
        elapsed < std::time::Duration::from_millis(600),
        "6000-entry candidate generation took {elapsed:?}; \
         the per-entry stat shape must not come back"
    );

    let _ = std::fs::remove_dir_all(temp_dir);
}

/// niubash#747 (d): at command position the cwd overlay shares
/// the session listing — two queries in one session enumerate
/// the directory once, however many keystrokes re-ask.
#[test]
fn issue747_command_position_overlay_enumerates_once_per_session() {
    let temp_dir = unique_temp_dir("niubash-issue747-overlay");
    std::fs::create_dir_all(temp_dir.join("rundir")).unwrap();
    std::fs::write(temp_dir.join("run.sh"), "x").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            temp_dir.join("run.sh"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }

    let state = Arc::new(Mutex::new(CompletionState::new(temp_dir.clone())));
    let probe = {
        let state = state.lock().unwrap();
        DirCacheHandle::with_shared(
            state.dir_cache.clone(),
            SessionKey::new(temp_dir.clone(), String::new()),
        )
    };
    let before = probe.stats().0;
    let mut completer = NiubashCompleter::new(state);
    let first = completer.complete("ru", 2);
    let second = completer.complete("run", 3);
    assert!(first
        .iter()
        .any(|suggestion| suggestion.value == "./rundir/"));
    assert!(second
        .iter()
        .any(|suggestion| suggestion.value == "./rundir/"));
    assert_eq!(
        probe.stats().0 - before,
        1,
        "the cwd overlay must enumerate once per completion session"
    );

    let _ = std::fs::remove_dir_all(temp_dir);
}

#[test]
fn burndown_complete_specific_pins_the_gnu_source() {
    let temp_dir = unique_temp_dir("niubash-specific-completion");
    std::fs::create_dir_all(&temp_dir).unwrap();
    std::fs::write(temp_dir.join("spec-file-alpha.txt"), "x").unwrap();
    let state = Arc::new(Mutex::new(CompletionState::new(temp_dir.clone())));
    // GAP-4 (niubash#863): the alias, variable and directory
    // all reach the completer from one live shell (aliases from
    // the host map the attempt's faces capture, variables from
    // the engine view, the directory from the host-spelled
    // faces) — so this pin composes them on a real shell, the
    // same shape production completes in, instead of planting
    // them in state fields. GAP-7: the live shell arrives
    // through the completer's attempt-driving handle.
    let _env_lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT"]);
    let mut shell = crate::shell::Shell::new().unwrap();
    let cd = format!("cd {}", temp_dir.to_string_lossy().replace('\\', "/"));
    assert!(shell.execute_interactive_line(&cd).is_ok());
    assert!(shell
        .execute_interactive_line("alias niu_specific_command='echo niu'")
        .is_ok());
    assert!(shell.execute_script("NIU_SPECIFIC_VAR=1").is_ok());
    let shell = std::rc::Rc::new(std::cell::RefCell::new(shell));
    let mut completer = NiubashCompleter::with_shell(state, shell.clone());

    // complete-command ignores the cursor's argument position:
    // GNU's command_word_completion_function always completes a
    // command name (bashline.c:2005).
    let commands =
        completer.complete_specific(SpecificCompletion::Command, "echo niu_specific_co", 20);
    assert!(
        commands
            .iter()
            .any(|suggestion| suggestion.value == "niu_specific_command"),
        "command mode must complete the alias at argument position: {commands:?}"
    );

    // complete-variable completes a variable name, keeping the
    // user's `$` prefix (bashline.c:2568).
    let variables = completer.complete_specific(SpecificCompletion::Variable, "$NIU_SPECIFIC", 13);
    assert!(
        variables
            .iter()
            .any(|suggestion| suggestion.value == "$NIU_SPECIFIC_VAR"),
        "variable mode must complete the name: {variables:?}"
    );

    // complete-filename completes against the filesystem even at
    // an argument position (bashline.c:3896).
    let files = completer.complete_specific(SpecificCompletion::Filename, "echo spec-", 10);
    assert!(
        files
            .iter()
            .any(|suggestion| suggestion.value == "spec-file-alpha.txt"),
        "filename mode must complete the file: {files:?}"
    );

    let _ = std::fs::remove_dir_all(temp_dir);
}

#[test]
fn burndown_brace_completion_compresses_filename_matches() {
    let temp_dir = unique_temp_dir("niubash-brace-completion");
    std::fs::create_dir_all(&temp_dir).unwrap();
    std::fs::write(temp_dir.join("alpha-one.txt"), "x").unwrap();
    std::fs::write(temp_dir.join("alpha-two.txt"), "x").unwrap();
    std::fs::write(temp_dir.join("alpha three.txt"), "x").unwrap();
    let state = Arc::new(Mutex::new(CompletionState::new(temp_dir.clone())));
    let mut completer = NiubashCompleter::new(state);

    // `complete-into-braces` completes filenames first, then returns
    // exactly one compressed expression (bashline.c
    // bash_brace_completion -> bracecomp.c hack_braces_completion).
    let suggestions = completer.complete_specific(SpecificCompletion::Brace, "echo alpha-", 11);
    assert_eq!(
        suggestions
            .iter()
            .map(|suggestion| suggestion.value.as_str())
            .collect::<Vec<_>>(),
        vec!["alpha-{one.txt,two.txt}"],
        "brace completion must compress the filename matches: {suggestions:?}"
    );

    // The path completer's shell quoting is undone first: the raw
    // name is quoted once by bracecomp's sh_backslash_quote, not twice.
    let spaced = completer.complete_specific(SpecificCompletion::Brace, "echo alpha\\ t", 13);
    assert_eq!(
        spaced
            .iter()
            .map(|suggestion| suggestion.value.as_str())
            .collect::<Vec<_>>(),
        vec!["alpha\\ three.txt"],
        "a raw filename space is backslash-quoted exactly once: {spaced:?}"
    );

    let _ = std::fs::remove_dir_all(temp_dir);
}

fn unique_temp_dir(prefix: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("{}-{}-{}", prefix, std::process::id(), nanos))
}

mod cwd_priority_tests {
    use super::super::*;

    #[test]
    fn command_position_offers_matching_cwd_directory_ahead_of_path_commands() {
        // Build a temp cwd that contains a directory whose name shares a prefix
        // with a real PATH executable so we can prove directories win.
        let temp_dir = unique_temp_dir("niubash-cwd-priority");
        std::fs::create_dir_all(temp_dir.join("niubash")).unwrap();
        std::fs::create_dir_all(temp_dir.join("other")).unwrap();
        std::fs::write(temp_dir.join(" readme.txt"), "ignored").unwrap();

        let state = Arc::new(Mutex::new(CompletionState::new(temp_dir.clone())));
        let mut completer = NiubashCompleter::new(state);
        let suggestions = completer.complete("niu", 3);

        let dir_suggestion = suggestions
            .iter()
            .find(|suggestion| suggestion.value == "./niubash/")
            .unwrap_or_else(|| panic!("expected ./niubash/ ahead of PATH, got {suggestions:?}"));
        assert_eq!(dir_suggestion.span.start, 0);
        assert_eq!(dir_suggestion.span.end, 3);
        assert!(!dir_suggestion.append_whitespace);

        // Directories whose names do not match the prefix must not sneak in.
        assert!(
            !suggestions
                .iter()
                .any(|suggestion| suggestion.value == "./other/"),
            "unexpected ./other/ in {suggestions:?}"
        );

        let _ = std::fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn command_position_offers_matching_cwd_file_with_dot_slash() {
        // niubash#671 revised this pin: the fixture used to be a plain
        // data file (`winuxfile.txt`), which the command slot must NOT
        // offer — only an executable file qualifies. The `./` shape and
        // span contract for qualifying files are unchanged.
        let temp_dir = unique_temp_dir("niubash-cwd-priority-files");
        std::fs::create_dir_all(&temp_dir).unwrap();
        std::fs::write(temp_dir.join("winuxfile.txt"), "x").unwrap();
        std::fs::write(temp_dir.join("winuxrun.exe"), "x").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                temp_dir.join("winuxrun.exe"),
                std::fs::Permissions::from_mode(0o755),
            )
            .unwrap();
        }

        let state = Arc::new(Mutex::new(CompletionState::new(temp_dir.clone())));
        let mut completer = NiubashCompleter::new(state);
        let suggestions = completer.complete("win", 3);

        let file_suggestion = suggestions
            .iter()
            .find(|suggestion| suggestion.value == "./winuxrun.exe")
            .unwrap_or_else(|| panic!("expected cwd file with ./, got {suggestions:?}"));
        assert_eq!(file_suggestion.span.start, 0);
        assert_eq!(file_suggestion.span.end, 3);
        assert!(file_suggestion.append_whitespace);
        assert!(
            !suggestions
                .iter()
                .any(|suggestion| suggestion.value == "./winuxfile.txt"),
            "plain data file leaked into command position: {suggestions:?}"
        );

        let _ = std::fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn issue671_command_position_skips_plain_files_keeps_dirs_and_executables() {
        let temp_dir = unique_temp_dir("niubash-issue671");
        std::fs::create_dir_all(temp_dir.join("rundir")).unwrap();
        std::fs::write(temp_dir.join("runnotes.txt"), "x").unwrap();
        std::fs::write(temp_dir.join("runapp.exe"), "x").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                temp_dir.join("runapp.exe"),
                std::fs::Permissions::from_mode(0o755),
            )
            .unwrap();
        }

        let state = Arc::new(Mutex::new(CompletionState::new(temp_dir.clone())));
        let mut completer = NiubashCompleter::new(state);
        let suggestions = completer.complete("run", 3);

        assert!(
            suggestions
                .iter()
                .any(|suggestion| suggestion.value == "./rundir/"),
            "directory must stay offered: {suggestions:?}"
        );
        assert!(
            suggestions
                .iter()
                .any(|suggestion| suggestion.value == "./runapp.exe"),
            "executable file must stay offered: {suggestions:?}"
        );
        assert!(
            !suggestions
                .iter()
                .any(|suggestion| suggestion.value == "./runnotes.txt"),
            "plain data file must not be offered at command position: {suggestions:?}"
        );

        let _ = std::fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn command_position_empty_input_offers_cwd_entries() {
        let temp_dir = unique_temp_dir("niubash-cwd-priority-empty");
        std::fs::create_dir_all(temp_dir.join("localdir")).unwrap();
        std::fs::write(temp_dir.join("localfile.txt"), "x").unwrap();
        std::fs::write(temp_dir.join(".hidden"), "x").unwrap();

        let state = Arc::new(Mutex::new(CompletionState::new(temp_dir.clone())));
        let mut completer = NiubashCompleter::new(state);
        let suggestions = completer.complete("", 0);

        let dir_suggestion = suggestions
            .iter()
            .find(|suggestion| suggestion.value == "./localdir/")
            .unwrap_or_else(|| panic!("expected cwd dir on empty Tab, got {suggestions:?}"));
        assert!(!dir_suggestion.append_whitespace);

        // niubash#671 revised this pin: a plain data file is not a
        // command and must not be dumped into the empty-prompt list.
        assert!(
            !suggestions
                .iter()
                .any(|suggestion| suggestion.value == "./localfile.txt"),
            "plain data file leaked into empty-input command position: {suggestions:?}"
        );
        assert!(
            !suggestions
                .iter()
                .any(|suggestion| suggestion.value == ".hidden"),
            "hidden file leaked without dot prefix: {suggestions:?}"
        );

        let _ = std::fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn command_position_cwd_suggestions_respect_hidden_dot_prefix() {
        let temp_dir = unique_temp_dir("niubash-cwd-priority-hidden");
        std::fs::create_dir_all(temp_dir.join(".niubash")).unwrap();

        let state = Arc::new(Mutex::new(CompletionState::new(temp_dir.clone())));
        let mut completer = NiubashCompleter::new(state);

        // Without a dot prefix, hidden directories should not be offered.
        let visible = completer.complete("niu", 3);
        assert!(
            !visible
                .iter()
                .any(|suggestion| suggestion.value == ".niubash/"),
            "hidden dir leaked without dot prefix: {visible:?}"
        );

        // With a dot prefix, the hidden directory should appear.
        let dotted = completer.complete(".niu", 4);
        assert!(
            dotted
                .iter()
                .any(|suggestion| suggestion.value == ".niubash/"),
            "expected .niubash/ for dotted prefix, got {dotted:?}"
        );

        let _ = std::fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn argument_position_uses_path_completer_for_cwd_directories() {
        // After `echo `, we are not at command position. The directory
        // shortcut for command position must not fire; argument position is
        // served by the path completer, which legitimately surfaces matching
        // directories from cwd. We assert the directory appears (via
        // PathCompleter), and that the command-position shortcut did not run
        // by checking the suggestion span ends at the cursor rather than at
        // the start of the typed word. Both paths produce a directory entry,
        // but only the path completer runs at argument position.
        let temp_dir = unique_temp_dir("niubash-cwd-priority-arg");
        std::fs::create_dir_all(temp_dir.join("niubash")).unwrap();

        let state = Arc::new(Mutex::new(CompletionState::new(temp_dir.clone())));
        let mut completer = NiubashCompleter::new(state);
        let suggestions = completer.complete("echo niu", 8);

        let dir_suggestion = suggestions
            .iter()
            .find(|suggestion| suggestion.value == "niubash/")
            .unwrap_or_else(|| panic!("expected niubash/ via PathCompleter, got {suggestions:?}"));

        assert_eq!(dir_suggestion.span.start, 5);
        assert_eq!(dir_suggestion.span.end, 8);

        let _ = std::fs::remove_dir_all(temp_dir);
    }

    #[test]
    #[cfg(unix)]
    fn gap11_cwd_overlay_symlink_to_dir_completes_as_directory() {
        // GAP-11 (niubash#863): the `./` overlay used to route a
        // symlink-to-directory through the exec verdict and offer
        // it as `./name` painted Executable — the engine's `-d`
        // generation and GNU's display stat both treat the same
        // entry as a directory. The FILTER is unchanged (the link
        // still has to pass the exec verdict to be offered); only
        // the KIND changes: `./name/`, directory paint, no space.
        use crate::test_support::PROCESS_STATE_LOCK;
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT"]);

        let temp_dir = unique_temp_dir("niubash-gap11-overlay");
        std::fs::create_dir_all(temp_dir.join("realdir")).unwrap();
        std::os::unix::fs::symlink("realdir", temp_dir.join("linkdir")).unwrap();
        std::fs::write(temp_dir.join("tool.exe"), "x").unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                temp_dir.join("tool.exe"),
                std::fs::Permissions::from_mode(0o755),
            )
            .unwrap();
        }

        let mut shell = crate::shell::Shell::new().unwrap();
        assert!(shell
            .execute_script(&format!("cd {}", temp_dir.display()))
            .is_ok());
        assert!(shell
            .execute_script("export LS_COLORS='di=01;34:ln=01;36:ex=01;32:*.tar=01;31'")
            .is_ok());
        let shell = std::rc::Rc::new(std::cell::RefCell::new(shell));

        let state = Arc::new(Mutex::new(CompletionState::new(temp_dir.clone())));
        let mut completer = NiubashCompleter::with_shell(state, shell.clone());
        let colors = crate::completion::FileColors::parse("di=01;34:ln=01;36:ex=01;32:*.tar=01;31");

        let suggestions = completer.complete("link", 4);
        let link = suggestions
            .iter()
            .find(|suggestion| suggestion.value == "./linkdir/")
            .unwrap_or_else(|| panic!("expected ./linkdir/ in {suggestions:?}"));
        assert_eq!(link.span.start, 0);
        assert_eq!(link.span.end, 4);
        assert!(!link.append_whitespace);
        assert_eq!(
            link.style,
            colors.style_for(crate::completion::CandidateKind::Directory, "linkdir")
        );

        // Control: a plain executable file keeps the old shape —
        // `./tool.exe`, space appended, executable paint — so the
        // kind change is proven to be the symlink follow, not a
        // blanket reclassification of the overlay.
        let suggestions = completer.complete("tool", 4);
        let tool = suggestions
            .iter()
            .find(|suggestion| suggestion.value == "./tool.exe")
            .unwrap_or_else(|| panic!("expected ./tool.exe in {suggestions:?}"));
        assert!(tool.append_whitespace);
        assert_eq!(
            tool.style,
            colors.style_for(crate::completion::CandidateKind::Executable, "tool.exe")
        );

        let _ = std::fs::remove_dir_all(temp_dir);
    }

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("{}-{}-{}", prefix, std::process::id(), nanos))
    }
}
