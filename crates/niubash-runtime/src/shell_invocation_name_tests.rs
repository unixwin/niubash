#[cfg(windows)]
use super::tests::unique_temp_dir;
use super::tests::{test_shell, CwdGuard};
use super::{default_script_name_from, HookConfig, InteractiveExitSource};
use crate::test_support::PROCESS_STATE_LOCK;

#[test]
fn sh_shim_forward_yields_sh_as_dollar_zero() {
    // The sh.exe shim forwards its argv[0] stem verbatim.
    assert_eq!(default_script_name_from(Some("sh".to_string())), "sh");
    assert_eq!(
        default_script_name_from(Some("C:/x/winuxcmd/bin/sh.exe".to_string())),
        "sh"
    );
    assert_eq!(
        default_script_name_from(Some("\\usr\\bin\\ASH.EXE".to_string())),
        "ash"
    );
}

#[test]
fn login_marker_survives_into_dollar_zero() {
    // GNU shell.c set_shell_name keeps the leading `-': a login `sh'
    // shows $0 = -sh.
    assert_eq!(default_script_name_from(Some("-sh".to_string())), "-sh");
    assert_eq!(default_script_name_from(Some("-SH.exe".to_string())), "-sh");
}

#[test]
fn bash_and_rbash_faces_report_the_invocation_name() {
    // rubash#598 companion (niubash#321): the shim forwards the
    // bash/rbash stems too, and GNU set_shell_name binds $0 to argv[0]
    // for every face — `bash -c 'echo $0'` must read `bash`, not niu.
    assert_eq!(default_script_name_from(Some("bash".to_string())), "bash");
    assert_eq!(
        default_script_name_from(Some("C:/x/winuxcmd/bin/bash.exe".to_string())),
        "bash"
    );
    assert_eq!(default_script_name_from(Some("rbash".to_string())), "rbash");
    assert_eq!(
        default_script_name_from(Some("-BASH.EXE".to_string())),
        "-bash"
    );
}

#[test]
fn plain_niu_defaults_and_unknown_stems_bind_verbatim() {
    // A missing name keeps the historical `niu` default; `niu` itself
    // reports `niu` — the `.exe` suffix is a platform artifact, not
    // part of the name. Every other non-face argv[0] binds its
    // basename verbatim (niubash#3605 / rubash exec5.sub), keeping
    // the leading '-' login mark in $0 exactly as GNU's
    // dollar_vars[0] keeps argv[0] untouched.
    assert_eq!(default_script_name_from(None), "niu");
    assert_eq!(default_script_name_from(Some("niu".to_string())), "niu");
    assert_eq!(default_script_name_from(Some("niu.exe".to_string())), "niu");
    assert_eq!(default_script_name_from(Some("mysh".to_string())), "mysh");
    assert_eq!(
        default_script_name_from(Some("ohio-state".to_string())),
        "ohio-state"
    );
    assert_eq!(
        default_script_name_from(Some("-custom".to_string())),
        "-custom"
    );
    assert_eq!(
        default_script_name_from(Some("C:/x/bin/niubash.exe".to_string())),
        "niubash"
    );
}

#[test]
fn invoked_as_is_consumed_from_the_process_environment() {
    // The variable describes how THIS process was invoked, nothing a
    // child should inherit: reading it removes it, so a `niu` or `bash`
    // spawned later under `sh -c` starts clean and keeps its own
    // argv[0]-keyed GNU contract.
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let previous = std::env::var_os("NIU_INVOKED_AS");
    std::env::set_var("NIU_INVOKED_AS", "sh");
    assert_eq!(super::invoked_as_from_env(), Some("sh".to_string()));
    assert_eq!(std::env::var_os("NIU_INVOKED_AS"), None);
    // A consumed variable stays consumed; reading again yields None
    // without touching the environment a second time.
    assert_eq!(super::invoked_as_from_env(), None);
    match previous {
        Some(value) => std::env::set_var("NIU_INVOKED_AS", value),
        None => std::env::remove_var("NIU_INVOKED_AS"),
    }
}

/// niubash#627 end-to-end (Windows, where the namespaces are
/// simulated): the completion probe — the same state the REPL's
/// Tab reads — serves the registry's /dev names, the registry's
/// /proc enumeration, and the live fd table under /dev/fd/.
#[cfg(windows)]
#[test]
fn issue627_completion_probe_serves_simulated_namespaces() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());

    // Static tier: /dev/ lists the registry's simulated names.
    let dev = shell.completion_probe("cat /dev/", "cat /dev/".len());
    for expected in ["/dev/null", "/dev/stdin", "/dev/fd/", "/dev/tcp/"] {
        assert!(
            dev.contains(&expected.to_string()),
            "{dev:?} missing {expected}"
        );
    }

    // /proc/ enumerates through the registry's proc face.
    let proc_list = shell.completion_probe("cat /proc/", "cat /proc/".len());
    assert!(
        proc_list.contains(&"/proc/meminfo".to_string()),
        "{proc_list:?}"
    );
    assert!(
        proc_list.contains(&"/proc/self/".to_string()),
        "{proc_list:?}"
    );

    // Dynamic tier: the fd table decides — fd 3 appears once
    // opened and disappears once closed.
    let before = shell.completion_probe("cat /dev/fd/", "cat /dev/fd/".len());
    assert!(!before.contains(&"/dev/fd/3".to_string()), "{before:?}");
    shell.execute_interactive_line("exec 3>/dev/null").unwrap();
    let opened = shell.completion_probe("cat /dev/fd/", "cat /dev/fd/".len());
    assert!(opened.contains(&"/dev/fd/3".to_string()), "{opened:?}");
    shell.execute_interactive_line("exec 3>&-").unwrap();
    let closed = shell.completion_probe("cat /dev/fd/", "cat /dev/fd/".len());
    assert!(!closed.contains(&"/dev/fd/3".to_string()), "{closed:?}");

    // Net dirs complete nothing past the guide form.
    let net = shell.completion_probe("cat /dev/tcp/", "cat /dev/tcp/".len());
    assert!(net.is_empty(), "{net:?}");
}

/// niubash#831: the library probe surface and the REPL completer
/// surface agree over a compspec matrix — same attempt drivers,
/// same compdefs, same state. The `-F` leg is the #828 shape: the
/// hook yields an empty COMPREPLY, so both surfaces must return
/// zero candidates even though a matching file sits in the cwd
/// (the pre-fix probe had no engine source, `has_compspec`
/// collapsed to false, and the path fallback served the file the
/// REPL suppressed). GAP-7 (niubash#863): the REPL surface is a
/// completer carrying the shell handle; the probe drives its own
/// attempt from `&mut Shell` — two drivers, one guard contract.
#[test]
fn issue831_completion_probe_matches_repl_completer() {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::NiubashCompleter;

    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let temp = std::env::temp_dir().join(format!(
        "niubash-issue831-parity-{}-{}",
        std::process::id(),
        nanos
    ));
    std::fs::create_dir_all(&temp).unwrap();
    std::fs::write(temp.join("alpine.txt"), "x").unwrap();

    let mut shell = test_shell(HookConfig::default());
    let cd = format!("cd {}", temp.to_string_lossy().replace('\\', "/"));
    shell.execute_interactive_line(&cd).unwrap();
    shell
        .execute_script(
            r#"
complete -W 'alpha beta gamma' t831word
t831dyn() { COMPREPLY=(); }
complete -F t831dyn t831dyn
t831fn() { NIU_COMP_RESULT="compdef-one"; }
NIU_COMPDEFS="t831def:t831fn"
T831_PROBE_VAR=hello
"#,
        )
        .unwrap();
    // The REPL loads the rc-declared compdefs before the editor
    // runs; mirror that for the REPL surface. The probe surface
    // must load them itself (that is the #831 fix), so the probe
    // calls below deliberately do NOT repeat this call first —
    // they run after the shell is taken back out of the Rc, with
    // `compdefs` reset to prove the probe reloads them.
    shell.load_user_compdefs();

    let shell = Rc::new(RefCell::new(shell));
    shell.borrow().update_completion_state();
    let repl: Vec<Vec<String>> = {
        let repl_values = |input: &str| -> Vec<String> {
            let mut completer = NiubashCompleter::with_shell(
                shell.borrow().completion_state.clone(),
                shell.clone(),
            );
            completer
                .complete(input, input.len())
                .into_iter()
                .map(|suggestion| suggestion.value)
                .collect()
        };
        let matrix = [
            "t831word a",
            "t831dyn al",
            "t831def ",
            "echo $T831_PROBE_V",
            "t831wo",
        ];
        matrix.iter().map(|input| repl_values(input)).collect()
    };
    let matrix = [
        "t831word a",
        "t831dyn al",
        "t831def ",
        "echo $T831_PROBE_V",
        "t831wo",
    ];
    let mut shell = Rc::try_unwrap(shell)
        .unwrap_or_else(|_| panic!("completers dropped; shell Rc must be unique"))
        .into_inner();
    // Prove the probe (re)loads compdefs itself: without the fix
    // this reset leaves the compdef leg with no function to run.
    shell.compdefs = Vec::new();

    for (input, expected) in matrix.iter().zip(repl.iter()) {
        let probed = shell.completion_probe(input, input.len());
        assert_eq!(
            &probed, expected,
            "probe and REPL completer diverge for {input:?}"
        );
    }
    // The #828 shape, asserted directly: empty hook, matching file
    // in cwd — zero candidates, no path fallback.
    assert!(
        shell
            .completion_probe("t831dyn al", "t831dyn al".len())
            .is_empty(),
        "an empty -F compspec must suppress the path fallback in the probe too"
    );
    assert!(repl[1].is_empty(), "REPL surface agrees: {repl:?}");
    // And the compdef leg really served through the probe's own
    // compdef load.
    assert!(
        shell
            .completion_probe("t831def ", "t831def ".len())
            .contains(&"compdef-one".to_string()),
        "probe must serve compdef candidates without a manual load_user_compdefs"
    );

    let _ = std::fs::remove_dir_all(temp);
}

/// GAP-7 (niubash#863): the host's completion reads route
/// through the attempt guard, on every driver surface. The
/// values below are steered purely by session state defined
/// AFTER the last state sync (and, for the control, never
/// synced at all): a variable, a function, a `-W` compspec and
/// a compdef must all serve through (a) the editor flavor
/// (completer carrying the shell handle), (b) the probe
/// surface, and (c) an explicitly opened attempt — while a
/// shell-less completer over the same shared state serves
/// none of them, proving the candidates come from the guard
/// and not from a shadow source.
#[test]
fn gap7_host_reads_route_through_the_attempt_guard() {
    use super::NiubashCompleter;
    use std::cell::RefCell;
    use std::rc::Rc;

    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    shell
        .execute_script(
            r#"
GAP7_ROUTE_VAR=present
gap7routefn() { true; }
complete -W 'gap7wordone gap7wordtwo' gap7cmd
gap7comp() { NIU_COMP_RESULT="gap7defone"; }
NIU_COMPDEFS="gap7def:gap7comp"
"#,
        )
        .unwrap();
    shell.load_user_compdefs();
    // Deliberately NO update_completion_state after the
    // definitions: whatever serves these candidates read the
    // live session, not the shared state's snapshot fields.
    let state = shell.completion_state.clone();

    let var_line = "echo $GAP7_ROUTE_VA";
    let fn_line = "gap7routef";
    let spec_line = "gap7cmd gap7wordo";
    let def_line = "gap7def ";

    // (a) The editor flavor.
    let shell = Rc::new(RefCell::new(shell));
    let mut editor_completer = NiubashCompleter::with_shell(state.clone(), shell.clone());
    let editor_var = editor_completer.complete(var_line, var_line.len());
    assert!(
        editor_var.iter().any(|s| s.value == "$GAP7_ROUTE_VAR"),
        "editor flavor must serve the session variable through the guard: {editor_var:?}"
    );
    let editor_fn = editor_completer.complete(fn_line, fn_line.len());
    assert!(
        editor_fn.iter().any(|s| s.value == "gap7routefn"),
        "editor flavor must serve the session function through the guard: {editor_fn:?}"
    );
    let editor_spec = editor_completer.complete(spec_line, spec_line.len());
    assert!(
        editor_spec.iter().any(|s| s.value == "gap7wordone"),
        "editor flavor must serve the compspec through the guard: {editor_spec:?}"
    );
    let editor_def = editor_completer.complete(def_line, def_line.len());
    assert!(
        editor_def.iter().any(|s| s.value == "gap7defone"),
        "editor flavor must serve the compdef through the guard: {editor_def:?}"
    );
    drop(editor_completer);
    let mut shell = Rc::try_unwrap(shell)
        .unwrap_or_else(|_| panic!("editor completer dropped; shell Rc must be unique"))
        .into_inner();

    // (b) The probe surface.
    assert!(
        shell
            .completion_probe(var_line, var_line.len())
            .contains(&"$GAP7_ROUTE_VAR".to_string()),
        "probe must serve the session variable through the guard"
    );
    assert!(
        shell
            .completion_probe(spec_line, spec_line.len())
            .contains(&"gap7wordone".to_string()),
        "probe must serve the compspec through the guard"
    );
    assert!(
        shell
            .completion_probe(def_line, def_line.len())
            .contains(&"gap7defone".to_string()),
        "probe must serve the compdef through the guard"
    );

    // (c) An explicitly opened attempt.
    let faces = shell.completion_host_faces();
    let mut attempt = shell.session_mut().begin_completion_attempt();
    let mut driven = NiubashCompleter::new(state.clone());
    let attempt_fn = driven.complete_with_attempt(&mut attempt, &faces, fn_line, fn_line.len());
    assert!(
        attempt_fn.iter().any(|s| s.value == "gap7routefn"),
        "explicit attempt must serve the session function: {attempt_fn:?}"
    );
    let _ = attempt;

    // Control: no shell, no candidates.
    let mut bare = NiubashCompleter::new(state);
    assert!(
        !bare
            .complete(var_line, var_line.len())
            .iter()
            .any(|s| s.value == "$GAP7_ROUTE_VAR"),
        "a shell-less completer must not invent the session variable"
    );
    assert!(
        !bare
            .complete(fn_line, fn_line.len())
            .iter()
            .any(|s| s.value == "gap7routefn"),
        "a shell-less completer must not invent the session function"
    );
}

/// GAP-7 (niubash#863): a completer invoked INSIDE an open
/// attempt — nested in a compspec function's execution — reads
/// LIVE state at every depth. This is the exact inverse of the
/// retired GAP-4 pin (`gap4_reentry_nested_completer_has_no_
/// engine_source`): under the scoped bridge the nested
/// completer's engine faces were refused (the ACTIVE flag) and
/// both hits were false; through the guard, a nested completer
/// driven on the SAME attempt observes the side effects the
/// outer attempt's compspec function just landed — a function
/// it defined and a variable it set.
#[test]
fn gap7_nested_completion_inside_compspec_attempt_reads_live() {
    use super::NiubashCompleter;
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    shell
        .execute_script(
            r#"
gap7_outer() {
    gap7_inner_fn() { true; }
    GAP7_NESTED_VAR=present
    COMPREPLY=(seed)
}
complete -F gap7_outer gap7cmd
"#,
        )
        .unwrap();
    let state = shell.completion_state.clone();
    let faces = shell.completion_host_faces();
    let mut attempt = shell.session_mut().begin_completion_attempt();

    // The outer leg: the compspec function executes through
    // the guard and lands its side effects in the session.
    let outcome = attempt.complete_detailed("gap7cmd ", "gap7cmd ".len());
    assert!(
        outcome.candidates.iter().any(|c| c.text == "seed"),
        "the compspec function must run through the guard: {:?}",
        outcome
            .candidates
            .iter()
            .map(|c| &c.text)
            .collect::<Vec<_>>()
    );

    // The nested leg: a completer driven on the SAME attempt
    // sees the just-defined function and variable — live, at
    // depth, where the GAP-4 shape observed nothing.
    let mut nested = NiubashCompleter::new(state);
    let fn_hit = nested
        .complete_with_attempt(&mut attempt, &faces, "gap7_inner_f", "gap7_inner_f".len())
        .iter()
        .any(|s| s.value == "gap7_inner_fn");
    assert!(
        fn_hit,
        "nested completer must serve the function the compspec just defined"
    );
    let var_hit = nested
        .complete_with_attempt(
            &mut attempt,
            &faces,
            "$GAP7_NESTED_VA",
            "$GAP7_NESTED_VA".len(),
        )
        .iter()
        .any(|s| s.value == "$GAP7_NESTED_VAR");
    assert!(
        var_hit,
        "nested completer must serve the variable the compspec just set"
    );
}

/// GAP-7 (niubash#863): the widget-callback nesting — a
/// function invoked through the open attempt's function face
/// under the widget env contract (the guard form of
/// `Shell::run_widget_function`'s call) lands state that a
/// completer nested in the same attempt reads live.
#[test]
fn gap7_nested_completion_inside_widget_callback_reads_live() {
    use super::NiubashCompleter;
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    shell
        .execute_script(
            r#"
gap7_widget() {
    gap7_widget_fn() { true; }
    GAP7_WIDGET_VAR=present
    NIU_WIDGET_RESULT=""
}
"#,
        )
        .unwrap();
    let state = shell.completion_state.clone();
    let faces = shell.completion_host_faces();
    let mut attempt = shell.session_mut().begin_completion_attempt();

    // The widget callback executes through the guard, under
    // the same temporary env the host's widget driver passes.
    attempt
        .call_function_with_env(
            "gap7_widget",
            std::iter::empty::<String>(),
            [("NIU_WIDGET_BUFFER", "gap7"), ("NIU_WIDGET_CURSOR", "4")],
        )
        .expect("the widget callback must run through the guard");

    let mut nested = NiubashCompleter::new(state);
    let fn_hit = nested
        .complete_with_attempt(&mut attempt, &faces, "gap7_widget_f", "gap7_widget_f".len())
        .iter()
        .any(|s| s.value == "gap7_widget_fn");
    assert!(
        fn_hit,
        "nested completer must serve the function the widget callback defined"
    );
    let var_hit = nested
        .complete_with_attempt(
            &mut attempt,
            &faces,
            "$GAP7_WIDGET_VA",
            "$GAP7_WIDGET_VA".len(),
        )
        .iter()
        .any(|s| s.value == "$GAP7_WIDGET_VAR");
    assert!(
        var_hit,
        "nested completer must serve the variable the widget callback set"
    );
}

/// GAP-7 (niubash#863): the highlighter consulted under an
/// open attempt — the third nesting the GAP-4 adjudication
/// recorded dark (its bridge read was refused re-entrantly, so
/// the probe fell back to the process env and a session
/// function rendered unknown). Driven on the attempt's live
/// view, a function defined inside the attempt resolves as a
/// known command; the view captured before the definition
/// does not contain it.
#[test]
fn gap7_highlighter_under_an_open_attempt_reads_live() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());
    shell
        .execute_script("gap7hl_setup() { gap7_highlighted_fn() { true; }; }")
        .unwrap();
    let state = shell.completion_state.clone();
    let highlighter =
        crate::syntax_highlighting::NiubashSyntaxHighlighter::new_with_commands_and_state(
            &crate::config::SyntaxHighlightConfig::default(),
            std::iter::empty::<String>(),
            state.clone(),
        );

    let mut attempt = shell.session_mut().begin_completion_attempt();
    let view_before = attempt.session().completion_view();
    assert!(
        !highlighter.known_command_name_with_view("gap7_highlighted_fn", &view_before, &state),
        "the pre-definition view must not contain the function"
    );
    attempt
        .call_function_with_env(
            "gap7hl_setup",
            std::iter::empty::<String>(),
            std::iter::empty::<(&str, &str)>(),
        )
        .expect("the defining function must run through the guard");
    let view_live = attempt.session().completion_view();
    assert!(
        highlighter.known_command_name_with_view("gap7_highlighted_fn", &view_live, &state),
        "the highlighter must resolve a function defined inside the attempt, live"
    );
}

/// niubash#831: on a one-shot shell the probe forces the host
/// refresh past the `one_shot` early return — variable and
/// function candidates exist on the probe surface even though
/// no REPL will ever read the state. (GAP-7, niubash#863: the
/// candidates themselves now come from the live completion
/// view the probe's attempt serves; the forced refresh still
/// carries the host faces.)
#[test]
fn issue831_one_shot_probe_snapshots_state() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = crate::Shell::new_one_shot().unwrap();
    assert!(shell.one_shot);
    shell
        .execute_script("T831_OS_VAR=hello\nt831osfn() { true; }\n")
        .unwrap();
    assert!(
        shell
            .completion_probe("echo $T831_OS_V", "echo $T831_OS_V".len())
            .contains(&"$T831_OS_VAR".to_string()),
        "one-shot probe must snapshot env vars"
    );
    assert!(
        shell
            .completion_probe("t831osf", "t831osf".len())
            .contains(&"t831osfn".to_string()),
        "one-shot probe must snapshot functions"
    );
}

/// niubash#627 G2 end-to-end (Windows, where /tmp is the enclave
/// namespace): a session `TMPDIR` assignment moves /tmp
/// completion to the new backing directory on the very next
/// probe — the readers follow the session value the engine
/// resolves, not the process environment they used to read. A
/// subshell assignment does not leak back, and unsetting TMPDIR
/// returns completion to the process temp fallback.
#[cfg(windows)]
#[test]
fn issue627_g2_completion_follows_session_tmpdir() {
    struct EnvGuard {
        name: &'static str,
        previous: Option<std::ffi::OsString>,
    }
    impl EnvGuard {
        fn set(name: &'static str, value: &std::path::Path) -> Self {
            let previous = std::env::var_os(name);
            std::env::set_var(name, value);
            Self { name, previous }
        }
    }
    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match &self.previous {
                Some(value) => std::env::set_var(self.name, value),
                None => std::env::remove_var(self.name),
            }
        }
    }

    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let mut shell = test_shell(HookConfig::default());

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let scratch =
        std::env::temp_dir().join(format!("niubash-g2-shell-{}-{}", std::process::id(), nanos));
    let dir_a = scratch.join("a");
    let dir_b = scratch.join("b");
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&dir_b).unwrap();
    // The enclave resolver only answers with a shell root
    // configured (a real niu process always exports its own);
    // point it at a stub root for the test.
    let stub_root = scratch.join("root");
    std::fs::create_dir_all(&stub_root).unwrap();
    let _root_guard = EnvGuard::set("NIU_ROOT", &stub_root);
    std::fs::write(dir_a.join("g2alpha.txt"), "x").unwrap();
    std::fs::write(dir_b.join("g2beta.txt"), "x").unwrap();
    let slash = |dir: &std::path::Path| dir.to_string_lossy().replace('\\', "/");

    shell
        .execute_interactive_line(&format!("TMPDIR={}", slash(&dir_a)))
        .unwrap();
    let got = shell.completion_probe("cat /tmp/g2", "cat /tmp/g2".len());
    assert!(got.contains(&"/tmp/g2alpha.txt".to_string()), "{got:?}");
    assert!(!got.contains(&"/tmp/g2beta.txt".to_string()), "{got:?}");

    // Repointing the session value moves completion immediately.
    shell
        .execute_interactive_line(&format!("TMPDIR={}", slash(&dir_b)))
        .unwrap();
    let got = shell.completion_probe("cat /tmp/g2", "cat /tmp/g2".len());
    assert!(got.contains(&"/tmp/g2beta.txt".to_string()), "{got:?}");
    assert!(!got.contains(&"/tmp/g2alpha.txt".to_string()), "{got:?}");

    // A subshell assignment is scoped to the subshell (GNU
    // inheritance shape): the session value — and completion —
    // stay where the parent session put them.
    shell
        .execute_interactive_line(&format!("( TMPDIR={} )", slash(&dir_a)))
        .unwrap();
    let got = shell.completion_probe("cat /tmp/g2", "cat /tmp/g2".len());
    assert!(got.contains(&"/tmp/g2beta.txt".to_string()), "{got:?}");
    assert!(!got.contains(&"/tmp/g2alpha.txt".to_string()), "{got:?}");

    // Unsetting TMPDIR falls back to the process temp dir.
    shell.execute_interactive_line("unset TMPDIR").unwrap();
    let fallback_name = format!("g2fallback-{}.txt", std::process::id());
    let fallback_file = std::env::temp_dir().join(&fallback_name);
    std::fs::write(&fallback_file, "x").unwrap();
    let input = format!("cat /tmp/{}", &fallback_name[..fallback_name.len() - 4]);
    let got = shell.completion_probe(&input, input.len());
    assert!(got.contains(&format!("/tmp/{fallback_name}")), "{got:?}");
    let _ = std::fs::remove_file(fallback_file);
    let _ = std::fs::remove_dir_all(scratch);
}

/// niubash#627 G2 (non-Windows): the synced tmp base is whatever
/// the ENGINE resolves — off Windows there is no enclave, so a
/// session TMPDIR does not move it. The host takes the engine's
/// answer through the Session seam instead of inventing its own
/// TMPDIR read (the pre-G2 copies diverged exactly that way).
#[cfg(not(windows))]
#[test]
fn issue627_g2_tmp_base_is_the_engine_answer_off_windows() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut shell = test_shell(HookConfig::default());
    shell
        .execute_interactive_line("TMPDIR=/definitely/not/the/base")
        .unwrap();
    shell.update_completion_state();
    let state = shell.completion_state.lock().unwrap();
    assert_eq!(state.tmp_base, std::path::PathBuf::from("/tmp"));
}

/// niubash#863 GAP-5: the host's path reads route through the
/// Session faces — the completer's `/tmp` answer (the GAP-4
/// capture and the completion-state sync) and the absolute
/// script/profile shapes are the session's own resolution of
/// its live state, not a tier-C executor read and not a
/// process-global. The values below are steered purely by
/// session assignments the process environment never carried:
/// on Windows a session TMPDIR moves both `/tmp` reads and a
/// session shell root moves the profile path; off Windows a
/// session TMPDIR must not bend the engine's answer (the host
/// invents no resolution of its own either way).
#[test]
fn gap5_host_path_reads_route_through_the_session_face() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut shell = test_shell(HookConfig::default());
    #[cfg(windows)]
    let slash = |dir: &std::path::Path| dir.to_string_lossy().replace('\\', "/");

    #[cfg(windows)]
    {
        let root = unique_temp_dir("gap5-session-root");
        let session_tmp = root.join("session-temp");
        std::fs::create_dir_all(&session_tmp).unwrap();
        shell
            .execute_interactive_line(&format!("__RUBASH_SHELL_ROOT={}", slash(&root)))
            .unwrap();
        // The script/profile shape follows the session root.
        assert_eq!(
            shell.session().resolve_shell_path("/etc/profile"),
            root.join("etc").join("profile")
        );
        shell
            .execute_interactive_line(&format!("TMPDIR={}", slash(&session_tmp)))
            .unwrap();
        // Both `/tmp` host reads follow the session TMPDIR
        // through the Session face.
        assert_eq!(shell.session().resolve_shell_path("/tmp"), session_tmp);
        assert_eq!(shell.completion_host_faces().tmp_base, session_tmp);
        shell.update_completion_state();
        let state = shell.completion_state.lock().unwrap();
        assert_eq!(state.tmp_base, session_tmp);
        drop(state);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(not(windows))]
    {
        shell
            .execute_interactive_line("TMPDIR=/definitely/not/the/base")
            .unwrap();
        assert_eq!(
            shell.session().resolve_shell_path("/tmp"),
            std::path::PathBuf::from("/tmp")
        );
        assert_eq!(
            shell.completion_host_faces().tmp_base,
            std::path::PathBuf::from("/tmp")
        );
        shell.update_completion_state();
        let state = shell.completion_state.lock().unwrap();
        assert_eq!(state.tmp_base, std::path::PathBuf::from("/tmp"));
    }
}

/// GAP-6: the `&self` host probes and the full-table reads route
/// through the Session faces (`variable_value` /
/// `environment_full`), not through the tier-C executor seam.
/// Every value below is steered purely by session assignments
/// the process environment never carried: the probes must see
/// them while `std::env` does not.
#[test]
fn gap6_host_reads_route_through_the_session_faces() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut shell = test_shell(HookConfig::default());
    shell
        .execute_interactive_line("unset __RUBASH_POSIX_MODE")
        .unwrap();
    assert!(!shell.posix_mode_active());
    shell
        .execute_interactive_line("__RUBASH_POSIX_MODE=1")
        .unwrap();
    assert!(shell.posix_mode_active());
    shell
        .execute_interactive_line("PS1='GAP6-PROBE> '")
        .unwrap();
    assert!(shell.prompt_slot_claimed());
    shell.execute_interactive_line("PS1=''").unwrap();
    assert!(!shell.prompt_slot_claimed());
    shell
        .execute_interactive_line("NIU_TITLE=GAP6-TITLE")
        .unwrap();
    assert_eq!(shell.resolve_title_value(), "GAP6-TITLE");
    shell
        .execute_interactive_line("NIU_GAP6_PROBE_VAR=gap6-probe")
        .unwrap();
    assert_eq!(
        shell.session().variable_value("NIU_GAP6_PROBE_VAR"),
        Some("gap6-probe".to_string())
    );
    assert!(shell
        .session()
        .environment_full()
        .iter()
        .any(|(name, value)| name == "NIU_GAP6_PROBE_VAR" && value == "gap6-probe"));
    assert_eq!(
        shell.session().variable_value("NIU_GAP6_DEFINITELY_UNSET"),
        None
    );
    // The process environment never carried the novel probe var:
    // the probes read live session state, not the process env.
    // (`__RUBASH_POSIX_MODE` is deliberately NOT asserted here:
    // it is a builder-seeded exported var, and exported session
    // vars mirror into the process env by design.)
    assert!(std::env::var("NIU_GAP6_PROBE_VAR").is_err());
}

#[test]
#[cfg(windows)]
fn issue1192_inherited_prompt_dropped_on_windows() {
    let mut session = rubash::api::Session::builder()
        .build()
        .expect("test session builds");
    session.variables().set("PROMPT", "$P$G");
    session.variables().set("NIU_1192_NEIGHBOR", "kept");
    super::drop_inherited_prompt_env(&mut session);
    // The cmd.exe litter is gone, so no startup reader (the
    // generated loader, an rc file, a hand-sourced plugin) can
    // claim PS1 from it the way oh-my-bash.sh:152-153 does.
    assert_eq!(session.variables().resolved_value("PROMPT"), None);
    // Neighbouring variables are not the fixup's business.
    assert_eq!(
        session.variables().resolved_value("NIU_1192_NEIGHBOR"),
        Some("kept".to_string())
    );
    // Idempotent: a second pass with no PROMPT present is a no-op.
    super::drop_inherited_prompt_env(&mut session);
    assert_eq!(session.variables().resolved_value("PROMPT"), None);
}

#[test]
#[cfg(not(windows))]
fn issue1192_inherited_prompt_kept_off_windows() {
    // The drop is Windows-scoped: off Windows an exported PROMPT
    // is the calling user's deliberate act, not cmd.exe litter.
    let mut session = rubash::api::Session::builder()
        .build()
        .expect("test session builds");
    session.variables().set("PROMPT", "$P$G");
    super::drop_inherited_prompt_env(&mut session);
    assert_eq!(
        session.variables().resolved_value("PROMPT"),
        Some("$P$G".to_string())
    );
}

#[test]
fn issue1061_git_terminal_prompt_seeded_only_when_non_tty_and_unset() {
    let mut session = rubash::api::Session::builder()
        .build()
        .expect("test session builds");
    session.remove_env("GIT_TERMINAL_PROMPT");
    session.remove_env("GIT_ASKPASS");

    // When stdin is a terminal, never force GIT_TERMINAL_PROMPT=0.
    super::ensure_git_terminal_prompt_env_with_tty(&mut session, true);
    assert_eq!(
        session.variables().resolved_value("GIT_TERMINAL_PROMPT"),
        None
    );

    // When stdin is not a terminal and neither GIT_TERMINAL_PROMPT nor
    // GIT_ASKPASS is set, seed GIT_TERMINAL_PROMPT=0 as exported.
    super::ensure_git_terminal_prompt_env_with_tty(&mut session, false);
    assert_eq!(
        session.variables().resolved_value("GIT_TERMINAL_PROMPT"),
        Some("0".to_string())
    );
    assert!(session
        .environment_full()
        .iter()
        .any(|(name, value)| name == "GIT_TERMINAL_PROMPT" && value == "0"));

    // Explicit GIT_TERMINAL_PROMPT=1 must not be overwritten.
    session.variables().set("GIT_TERMINAL_PROMPT", "1");
    super::ensure_git_terminal_prompt_env_with_tty(&mut session, false);
    assert_eq!(
        session.variables().resolved_value("GIT_TERMINAL_PROMPT"),
        Some("1".to_string())
    );

    // When GIT_ASKPASS is set, leave GIT_TERMINAL_PROMPT untouched.
    session.remove_env("GIT_TERMINAL_PROMPT");
    session.variables().set("GIT_ASKPASS", "custom-askpass");
    super::ensure_git_terminal_prompt_env_with_tty(&mut session, false);
    assert_eq!(
        session.variables().resolved_value("GIT_TERMINAL_PROMPT"),
        None
    );
}

#[test]
fn issue1131_ignoreeof_defers_ctrl_d_until_limit_and_resets_on_command() {
    let mut shell = test_shell(HookConfig::default());
    shell.enter_interactive();

    assert!(!shell.should_defer_interactive_exit(InteractiveExitSource::Eof));

    shell.execute_interactive_line("IGNOREEOF=2").unwrap();
    assert!(shell.should_defer_interactive_exit(InteractiveExitSource::Eof));
    assert!(shell.should_defer_interactive_exit(InteractiveExitSource::Eof));
    assert!(!shell.should_defer_interactive_exit(InteractiveExitSource::Eof));

    shell.execute_interactive_line("IGNOREEOF=0").unwrap();
    assert!(!shell.should_defer_interactive_exit(InteractiveExitSource::Eof));

    shell.execute_interactive_line("unset IGNOREEOF").unwrap();
    shell.execute_interactive_line("ignoreeof=1").unwrap();
    shell.execute_interactive_line("set -o ignoreeof").unwrap();
    assert!(shell.should_defer_interactive_exit(InteractiveExitSource::Eof));
    assert!(shell.should_defer_interactive_exit(InteractiveExitSource::Eof));
    shell.execute_interactive_line(":").unwrap();

    shell.execute_interactive_line("IGNOREEOF=1").unwrap();
    assert!(shell.should_defer_interactive_exit(InteractiveExitSource::Eof));
    shell.execute_interactive_line(":").unwrap();
    assert!(shell.should_defer_interactive_exit(InteractiveExitSource::Eof));
    assert!(!shell.should_defer_interactive_exit(InteractiveExitSource::Eof));
}

#[test]
fn issue1131_stopped_jobs_defer_exit_and_honor_jobs_listing_latch() {
    let mut shell = test_shell(HookConfig::default());
    shell.enter_interactive();

    shell.execute_interactive_line("sleep 5 &").unwrap();
    shell.execute_interactive_line("kill -STOP %1").unwrap();

    shell.session_mut().set_last_status(42);
    assert!(shell.has_stopped_background_jobs());
    assert_eq!(shell.session().last_status(), 42);

    assert!(!shell.should_defer_interactive_exit(InteractiveExitSource::Eof));

    assert!(shell.should_defer_interactive_exit(InteractiveExitSource::ExitBuiltin));
    assert_eq!(shell.session().last_status(), 1);
    assert_eq!(shell.last_exit_code(), 1);
    assert!(!shell.should_defer_interactive_exit(InteractiveExitSource::ExitBuiltin));
    assert_eq!(shell.last_exit_code(), 1);

    shell.execute_interactive_line("jobs").unwrap();
    assert!(!shell.should_defer_interactive_exit(InteractiveExitSource::ExitBuiltin));
    shell.execute_interactive_line("jobs").unwrap();
    shell.execute_interactive_line(":").unwrap();
    assert!(shell.should_defer_interactive_exit(InteractiveExitSource::ExitBuiltin));
    assert_eq!(shell.last_exit_code(), 1);

    shell.execute_interactive_line(":").unwrap();
    assert_eq!(shell.execute_interactive_line("true; exit").unwrap(), 1);
    assert_eq!(shell.take_session_exit_jump(), None);
    assert!(!shell.should_defer_interactive_exit(InteractiveExitSource::ExitBuiltin));
    assert_eq!(shell.last_exit_code(), 1);

    shell.execute_interactive_line("f() { exit; }").unwrap();
    assert_eq!(shell.execute_interactive_line("f").unwrap(), 1);
    assert_eq!(shell.take_session_exit_jump(), None);
    assert!(!shell.should_defer_interactive_exit(InteractiveExitSource::ExitBuiltin));
    assert_eq!(shell.last_exit_code(), 1);

    shell.execute_interactive_line("kill -CONT %1").unwrap();
    shell
        .execute_interactive_line("kill %1 2>/dev/null; wait 2>/dev/null")
        .unwrap();
    assert!(!shell.should_defer_interactive_exit(InteractiveExitSource::ExitBuiltin));
}

#[test]
fn issue1215_winch_trap_fires_on_terminal_resize_and_respects_disposition() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH"]);
    let mut shell = test_shell(HookConfig::default());
    shell.enter_interactive();

    shell
        .execute_interactive_line("WINCH_COUNT=0; trap 'WINCH_COUNT=$((WINCH_COUNT + 1))' WINCH")
        .unwrap();

    // First observation establishes the baseline without firing WINCH.
    shell.apply_terminal_size_observation(100, 30, true);
    assert_eq!(
        shell.session().variable_value("WINCH_COUNT").as_deref(),
        Some("0")
    );
    assert_eq!(
        shell.session().variable_value("COLUMNS").as_deref(),
        Some("100")
    );
    assert_eq!(
        shell.session().variable_value("LINES").as_deref(),
        Some("30")
    );

    // Unchanged dimensions do not fire WINCH.
    shell.apply_terminal_size_observation(100, 30, true);
    assert_eq!(
        shell.session().variable_value("WINCH_COUNT").as_deref(),
        Some("0")
    );

    // Resizing from 100x30 to 120x40 fires the WINCH trap and updates vars.
    shell.apply_terminal_size_observation(120, 40, true);
    assert_eq!(
        shell.session().variable_value("WINCH_COUNT").as_deref(),
        Some("1")
    );
    assert_eq!(
        shell.session().variable_value("COLUMNS").as_deref(),
        Some("120")
    );
    assert_eq!(
        shell.session().variable_value("LINES").as_deref(),
        Some("40")
    );

    // With checkwinsize off, WINCH trap still fires while COLUMNS/LINES stay unchanged.
    shell
        .execute_interactive_line("shopt -u checkwinsize")
        .unwrap();
    shell.apply_terminal_size_observation(132, 45, true);
    assert_eq!(
        shell.session().variable_value("WINCH_COUNT").as_deref(),
        Some("2")
    );
    assert_eq!(
        shell.session().variable_value("COLUMNS").as_deref(),
        Some("120")
    );
    assert_eq!(
        shell.session().variable_value("LINES").as_deref(),
        Some("40")
    );

    // Ignored WINCH (`trap '' WINCH`) and reset WINCH (`trap - WINCH`) must
    // be no-ops and never disturb `$?` or arm a session exit jump.
    shell.execute_interactive_line("trap '' WINCH").unwrap();
    shell.session_mut().set_last_status(0);
    shell.apply_terminal_size_observation(140, 50, true);
    assert_eq!(
        shell.session().variable_value("WINCH_COUNT").as_deref(),
        Some("2")
    );
    assert_eq!(shell.session().last_status(), 0);
    assert_eq!(shell.take_session_exit_jump(), None);

    shell.execute_interactive_line("trap - WINCH").unwrap();
    shell.session_mut().set_last_status(0);
    shell.apply_terminal_size_observation(150, 55, true);
    assert_eq!(shell.session().last_status(), 0);
    assert_eq!(shell.take_session_exit_jump(), None);
}

#[test]
fn issue1215_winch_trap_exit_arms_session_exit_jump() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH"]);
    let mut shell = test_shell(HookConfig::default());
    shell.enter_interactive();

    shell
        .execute_interactive_line("trap 'exit 7' WINCH")
        .unwrap();
    assert_eq!(shell.apply_terminal_size_observation(100, 30, true), None);

    assert_eq!(
        shell.apply_terminal_size_observation(120, 40, true),
        Some(7)
    );
    assert_eq!(shell.take_session_exit_jump(), None);
}

#[test]
fn issue1215_winch_observation_isolates_prior_session_exit_jump() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _cwd_guard = CwdGuard::capture();
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH"]);
    let mut shell = test_shell(HookConfig::default());
    shell.enter_interactive();

    shell
        .execute_interactive_line("WINCH_SEEN=0; trap 'WINCH_SEEN=1' WINCH")
        .unwrap();
    assert_eq!(shell.apply_terminal_size_observation(100, 30, true), None);

    // A stale jump from outside the resize poll must never be reported as a
    // resize exit, whether or not a resize occurs.
    shell.session_exit_jump = Some(9);
    assert_eq!(shell.apply_terminal_size_observation(100, 30, true), None);
    assert_eq!(shell.apply_terminal_size_observation(120, 40, true), None);
    assert_eq!(
        shell.session().variable_value("WINCH_SEEN").as_deref(),
        Some("1")
    );
    assert_eq!(shell.take_session_exit_jump(), Some(9));
}
