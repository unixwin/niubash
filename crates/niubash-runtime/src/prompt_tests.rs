use super::*;
use crate::test_support::PROCESS_STATE_LOCK;
use std::path::PathBuf;

#[test]
fn renders_optional_right_prompt() {
    let prompt = NiubashPrompt::new(Some("left> ".to_string()), Some("right".to_string()));

    assert_eq!(prompt.render_prompt_right(), "right");
}

/// niubash#846: the template prompt's {status} token is fed by
/// the one produced channel, `NIU_LAST_EXIT_CODE` — and the
/// deleted orphan alias `NIU_LAST_STATUS` must NOT feed it (a
/// hand-set alias value is not shell data).
#[test]
fn issue846_status_token_reads_the_produced_channel_only() {
    let _guard = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&[
        "NIU_LAST_EXIT_CODE",
        "NIU_LAST_STATUS",
        "NIU_LAST_COMMAND_DURATION",
        "NIU_CMD_EXEC_TIME_MS",
    ]);
    std::env::remove_var("NIU_LAST_EXIT_CODE");
    std::env::set_var("NIU_LAST_STATUS", "9");
    let prompt = NiubashPrompt::new(Some("{status}X".to_string()), None);
    assert_eq!(
        prompt.render_prompt_left(),
        "X",
        "the orphan NIU_LAST_STATUS alias must not feed the status token"
    );
    std::env::remove_var("NIU_LAST_STATUS");
    std::env::set_var("NIU_LAST_EXIT_CODE", "7");
    assert_eq!(
        prompt.render_prompt_left(),
        "status:7 X",
        "the produced NIU_LAST_EXIT_CODE channel feeds the status token"
    );
    // The {command_execution_time} token renders the published
    // duration (producer pinned in shell.rs).
    std::env::set_var("NIU_CMD_EXEC_TIME_MS", "42");
    let prompt = NiubashPrompt::new(Some("{command_execution_time}".to_string()), None);
    assert_eq!(prompt.render_prompt_left(), "42");
}

// niubash#431 (wt91-allthemes F9 family): the engine's decode_prompt_string
// emits the readline prompt-ignore markers \x01/\x02 (RL_PROMPT_START/
// END_IGNORE) for `\[`/`\]` whenever line editing is active — a `set -o
// emacs`/`set -o vi` theme or user rc flips it on. GNU's readline strips
// them before display (display.c:437-463 expand_prompt, width accounting
// kept); reedline has no marker concept and prints render_prompt_* output
// verbatim, so BashPrompt — the channel every editor-rendered surface is
// built from — must strip them itself. Byte-verified WSL GNU 5.3.0: the
// terminal-bound prompt carries no \x01/\x02; PS0 is a DIFFERENT channel
// and keeps them (eval.c:164-176 writes the decoded string straight to
// stderr — verified `\x1b[31m` arrives wrapped in the raw marker bytes).

#[test]
fn issue787_bash_prompt_rebuilds_from_the_landed_segment() {
    // niubash#787: the gitbash factory face bakes its prompt per
    // pass; with the live channel attached, a landing re-stamps
    // the cell and the next render rebuilds from the landed
    // value instead of serving the cold bake.
    let _guard = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let cell = Arc::new(LiveVcsCell::new(None));
    let rebuild: SegmentRebuild = Arc::new(|segment: &Option<String>| match segment {
        Some(segment) => format!("user@h /repo ({segment})\r\n$ "),
        None => "user@h /repo\r\n$ ".to_string(),
    });
    let prompt = BashPrompt::new("user@h /repo\r\n$ ".to_string(), String::new()).with_live_vcs(
        cell.clone(),
        None,
        rebuild,
    );
    assert_eq!(prompt.render_prompt_left(), "user@h /repo\r\n$ ");
    assert!(cell.set_if_changed(&Some("main".to_string())));
    let left = prompt.render_prompt_left();
    assert!(left.contains("(main)"), "{left:?}");
    // A claimed PS1 (no channel attached) never rebuilds.
    let claimed = BashPrompt::new("theme$ ".to_string(), String::new());
    assert!(claimed.live_vcs_cell().is_none());
    assert_eq!(claimed.render_prompt_left(), "theme$ ");
}

#[test]
fn bash_prompt_strips_ignore_markers_from_left_right_and_multiline() {
    let _guard = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // bash-it colors.bash shape: purple="\[\e[0;35m\]" -> marker-wrapped
    // SGR in the rendered PS1, plus a marker-wrapped right-align tail and
    // a marker-wrapped PS2 continuation indicator.
    let left = "\x01\x1b[0;35m\x02user@h \x01\x1b[31m\x02\x1b[500C\x1b[6D\x01\x1b[0m\x02RIGHT\n$ ";
    let multiline = "> \x01\x1b[32m\x02cont\x01\x1b[0m\x02 ";
    let prompt = BashPrompt::new(left.to_string(), multiline.to_string());
    let rendered_left = prompt.render_prompt_left();
    let rendered_right = prompt.render_prompt_right();
    let rendered_multiline = prompt.render_prompt_multiline_indicator();
    for (channel, text) in [
        ("left", &rendered_left),
        ("right", &rendered_right),
        ("multiline", &rendered_multiline),
    ] {
        assert!(
            !text.contains('\x01') && !text.contains('\x02'),
            "{channel} channel leaks ignore markers: {text:?}"
        );
    }
    // The printable text and SGR colouring survive the strip.
    assert!(rendered_left.contains("user@h"), "{rendered_left:?}");
    assert!(
        rendered_left.contains('\x1b'),
        "SGR lost: {rendered_left:?}"
    );
    assert!(
        rendered_multiline.contains("cont"),
        "{rendered_multiline:?}"
    );
}

#[test]
fn bash_prompt_marker_strip_keeps_right_align_split_working() {
    let _guard = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // The oh-my-bash powerline-multiline shape (niubash#169): the surgery
    // jump must still split off a right prompt after the markers are
    // dropped — the strip may not reintroduce the linear-text-run
    // accounting disconnect the split exists to fix.
    let left = "left\x1b[500C\x1b[6DRIGHT $ ";
    let prompt = BashPrompt::new(left.to_string(), "> ".to_string());
    assert_eq!(prompt.render_prompt_right(), "RIGHT $ ");
    assert_eq!(prompt.render_prompt_left(), "left");
}

#[test]
fn foreign_git_bash_ps1_detection_covers_session_machinery() {
    // unixwin/niubash#117: the exact PS1 Git for Windows 2.54 exports
    // into child processes (from the issue report).
    let git_bash_default = concat!(
        r"\[\033]0;$TITLEPREFIX:$PWD\007\]",
        r"\n\[\033[32m\]\u@\h ",
        r"\[\033[35m\]$MSYSTEM ",
        r"\[\033[33m\]\w\[\033[36m\]`__git_ps1`\[\033[0m\]",
        r"\n$ "
    );
    assert!(is_foreign_git_bash_ps1(git_bash_default));
    // Minimal reproducers from the reopened issue (v1.2.4 retest).
    assert!(is_foreign_git_bash_ps1(r"\[\033]0;x\007\]`__git_ps1` $ "));
    assert!(is_foreign_git_bash_ps1(r"\[\e]0;$PWD\007\]\$ "));
    assert!(is_foreign_git_bash_ps1(r"\u@\h $MSYSTEM \w $ "));
    // A user's own (or plain GNU) PS1 carries none of the session
    // machinery and must never be discarded.
    assert!(!is_foreign_git_bash_ps1("\\s-\\v\\$ "));
    assert!(!is_foreign_git_bash_ps1(r"\u@\h:\w\$ "));
    assert!(!is_foreign_git_bash_ps1("niu> "));
    assert!(!is_foreign_git_bash_ps1(""));
    // A portable OSC title written directly (not in the Git Bash
    // \[...] bracket skeleton) is user content, not session machinery.
    assert!(!is_foreign_git_bash_ps1("\x1b]0;my title\x07$ "));
}

#[test]
fn omits_right_prompt_when_unset() {
    let prompt = NiubashPrompt::new(Some("left> ".to_string()), None);

    assert_eq!(prompt.render_prompt_right(), "");
}

#[test]
fn time_tokens_render_system_local_clock() {
    let prompt = NiubashPrompt::new(Some("{time} {time_24}".to_string()), None);

    let rendered = prompt.render_prompt_left();
    let expected = format_local_time();
    if rendered != format!("{expected} {expected}") {
        let expected = format_local_time();
        assert_eq!(rendered, format!("{expected} {expected}"));
    }
}

#[test]
fn cwd_values_track_cwd_and_home_changes_across_renders() {
    // Audit item A1: the cwd memo must never serve a value computed
    // under different inputs — moving cwd (same home) and moving
    // HOME (same cwd) both have to miss and recompute.
    let _process_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let home_a = unique_temp_dir("niubash-prompt-memo-home-a");
    let home_b = unique_temp_dir("niubash-prompt-memo-home-b");
    let proj_a = home_a.join("proj-a");
    let proj_b = home_a.join("proj-b");
    std::fs::create_dir_all(&proj_a).unwrap();
    std::fs::create_dir_all(&proj_b).unwrap();
    let _userprofile = EnvGuard::unset("USERPROFILE");
    let _style = EnvGuard::unset("NIU_PROMPT_CWD_STYLE");
    let prompt = NiubashPrompt::new(Some("{cwd}".to_string()), None);
    {
        let _home = EnvGuard::set("HOME", &home_a.to_string_lossy());
        let _cwd = CwdGuard::enter(&proj_a);
        let rendered = prompt.render_prompt_left();
        assert!(rendered.contains("~/proj-a"), "{rendered:?}");
        // A second render under identical inputs agrees (memo hit).
        let rendered = prompt.render_prompt_left();
        assert!(rendered.contains("~/proj-a"), "{rendered:?}");
    }
    {
        let _home = EnvGuard::set("HOME", &home_a.to_string_lossy());
        let _cwd = CwdGuard::enter(&proj_b);
        let rendered = prompt.render_prompt_left();
        assert!(rendered.contains("~/proj-b"), "{rendered:?}");
    }
    {
        let _home = EnvGuard::set("HOME", &home_b.to_string_lossy());
        let _cwd = CwdGuard::enter(&proj_a);
        let rendered = prompt.render_prompt_left();
        assert!(!rendered.contains("~/"), "{rendered:?}");
        assert!(rendered.contains("proj-a"), "{rendered:?}");
    }
}

#[test]
fn cwd_token_defaults_to_home_relative_display() {
    let _process_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let home = unique_temp_dir("niubash-prompt-home");
    let project = home.join("repo").join("project");
    std::fs::create_dir_all(&project).unwrap();
    let _home = EnvGuard::set("HOME", &home.to_string_lossy());
    let _userprofile = EnvGuard::unset("USERPROFILE");
    let _style = EnvGuard::unset("NIU_PROMPT_CWD_STYLE");
    let _cwd = CwdGuard::enter(&project);

    let prompt = NiubashPrompt::new(Some("{cwd} {cwd_base} %~".to_string()), None);
    let rendered = prompt.render_prompt_left();

    assert!(rendered.contains("~/repo/project"), "{rendered:?}");
    assert!(rendered.contains("project"), "{rendered:?}");
    assert!(
        !rendered.contains(&home.to_string_lossy().to_string()),
        "{rendered:?}"
    );

    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn cwd_token_accepts_shell_style_home_env() {
    let _process_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let home = unique_temp_dir("niubash-prompt-shell-home");
    let project = home.join("repo").join("project");
    std::fs::create_dir_all(&project).unwrap();
    let _home = EnvGuard::set("HOME", &host_to_shell_style_path(&home));
    let _userprofile = EnvGuard::unset("USERPROFILE");
    let _style = EnvGuard::unset("NIU_PROMPT_CWD_STYLE");
    let _cwd = CwdGuard::enter(&project);

    let prompt = NiubashPrompt::new(Some("{cwd}".to_string()), None);
    let rendered = prompt.render_prompt_left();

    assert!(rendered.contains("~/repo/project"), "{rendered:?}");
    assert!(!rendered.contains("/c/"), "{rendered:?}");
    assert!(!rendered.contains(&display_path(&home)), "{rendered:?}");

    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn default_indicators_render_vi_pair_and_stay_quiet_in_emacs() {
    // niubash#184: emacs mode stays quiet (bash ships no emacs-mode
    // indicator); vi insert/normal render the minimal ASCII pair so a
    // vi user can tell the modes apart (dd before you know the mode is
    // how edit sessions get destroyed).
    let prompt = NiubashPrompt::new(Some("left> ".to_string()), None);

    assert_eq!(prompt.render_prompt_indicator(PromptEditMode::Default), "");
    assert_eq!(prompt.render_prompt_indicator(PromptEditMode::Emacs), "");
    assert_eq!(
        prompt.render_prompt_indicator(PromptEditMode::Vi(PromptViMode::Insert)),
        "i "
    );
    assert_eq!(
        prompt.render_prompt_indicator(PromptEditMode::Vi(PromptViMode::Normal)),
        "- "
    );
    assert_eq!(prompt.render_prompt_multiline_indicator(), "> ");
    assert_eq!(
        prompt.render_prompt_history_search_indicator(PromptHistorySearch::new(
            PromptHistorySearchStatus::Passing,
            "git".to_string(),
        )),
        "(history search) "
    );
}

#[test]
fn mode_indicator_for_maps_live_reedline_mode() {
    // The continuation prompt maps the LIVE PromptEditMode reedline
    // passes per repaint: ESC inside a multi-line edit must flip the
    // indicator without extra plumbing.
    assert_eq!(mode_indicator_for(PromptEditMode::Emacs, "i ", "- "), "");
    assert_eq!(mode_indicator_for(PromptEditMode::Default, "i ", "- "), "");
    assert_eq!(
        mode_indicator_for(PromptEditMode::Vi(PromptViMode::Insert), "i ", "- "),
        "i "
    );
    assert_eq!(
        mode_indicator_for(PromptEditMode::Vi(PromptViMode::Normal), "i ", "- "),
        "- "
    );
    // Visual reuses the normal indicator (reedline DefaultPrompt does
    // the same for its defaults).
    assert_eq!(
        mode_indicator_for(PromptEditMode::Vi(PromptViMode::Visual), "i ", "- "),
        "- "
    );
}

#[test]
fn continuation_prompt_carries_vi_indicators() {
    use crate::repl::ContinuationPrompt;

    let backend = PromptBackend::Template(NiubashPrompt::new(Some("P1> ".into()), None));
    let continuation = ContinuationPrompt::new(&backend, backend.vi_indicators());

    assert_eq!(
        continuation.render_prompt_indicator(PromptEditMode::Vi(PromptViMode::Insert)),
        "i "
    );
    assert_eq!(
        continuation.render_prompt_indicator(PromptEditMode::Vi(PromptViMode::Normal)),
        "- "
    );
    assert_eq!(
        continuation.render_prompt_indicator(PromptEditMode::Emacs),
        ""
    );
}

#[test]
fn renders_configured_prompt_indicators() {
    let prompt = NiubashPrompt::new_with_indicators(
        Some("left> ".to_string()),
        None,
        PromptIndicators {
            default: "[{mode}] ".to_string(),
            emacs: "E ".to_string(),
            vi_insert: "I ".to_string(),
            vi_normal: "N ".to_string(),
            multiline: "M ".to_string(),
            history_search: "search:{term}:{status} ".to_string(),
            history_search_fail: "fail:{term}:{status} ".to_string(),
        },
    );

    assert_eq!(
        prompt.render_prompt_indicator(PromptEditMode::Default),
        "[default] "
    );
    assert_eq!(prompt.render_prompt_indicator(PromptEditMode::Emacs), "E ");
    assert_eq!(
        prompt.render_prompt_indicator(PromptEditMode::Vi(PromptViMode::Insert)),
        "I "
    );
    assert_eq!(
        prompt.render_prompt_indicator(PromptEditMode::Vi(PromptViMode::Normal)),
        "N "
    );
    assert_eq!(prompt.render_prompt_multiline_indicator(), "M ");
    assert_eq!(
        prompt.render_prompt_history_search_indicator(PromptHistorySearch::new(
            PromptHistorySearchStatus::Passing,
            "git".to_string(),
        )),
        "search:git:passing "
    );
    assert_eq!(
        prompt.render_prompt_history_search_indicator(PromptHistorySearch::new(
            PromptHistorySearchStatus::Failing,
            "oops".to_string(),
        )),
        "fail:oops:failing "
    );
}

#[test]
fn git_prompt_tokens_are_gone_after_retirement() {
    // The host no longer renders git status (issue #145): template text
    // mentioning the retired tokens must render as plain braces, and the
    // default template must not contain {git_prompt}.
    let prompt = NiubashPrompt::new(Some("{git} {git_branch}".to_string()), None);
    let rendered = prompt.render_prompt_left();
    assert!(rendered.contains("{git}"), "{rendered:?}");
    assert!(rendered.contains("{git_branch}"), "{rendered:?}");

    let default = NiubashPrompt::new(None, None);
    let rendered = default.render_prompt_left();
    assert!(!rendered.contains("{git"), "{rendered:?}");
}

fn unique_temp_dir(prefix: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("{}-{}-{}", prefix, std::process::id(), nanos))
}

fn host_to_shell_style_path(path: &Path) -> String {
    let display = display_path(path);
    if cfg!(windows) && display.len() >= 3 && display.as_bytes()[1] == b':' {
        let drive = (display.as_bytes()[0] as char).to_ascii_lowercase();
        format!("/{drive}/{}", &display[3..])
    } else {
        display
    }
}

fn display_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

struct EnvGuard {
    name: &'static str,
    previous: Option<std::ffi::OsString>,
}

impl EnvGuard {
    fn set(name: &'static str, value: &str) -> Self {
        let previous = std::env::var_os(name);
        std::env::set_var(name, value);
        Self { name, previous }
    }

    fn unset(name: &'static str) -> Self {
        let previous = std::env::var_os(name);
        std::env::remove_var(name);
        Self { name, previous }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        if let Some(previous) = &self.previous {
            std::env::set_var(self.name, previous);
        } else {
            std::env::remove_var(self.name);
        }
    }
}

struct CwdGuard {
    previous: PathBuf,
}

impl CwdGuard {
    fn enter(path: &Path) -> Self {
        let previous = std::env::current_dir().unwrap();
        std::env::set_current_dir(path).unwrap();
        Self { previous }
    }
}

impl Drop for CwdGuard {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(&self.previous);
    }
}
