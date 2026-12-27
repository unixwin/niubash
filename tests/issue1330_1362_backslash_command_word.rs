//! Regression tests for #1330 and #1362: backslash-escaped command words
//! (`\builtin`, `\command`, `\typeset`, `b\uiltin`, `\echo`) emitted by Claude
//! Code, mise, and zoxide init hooks must unquote and execute like GNU bash
//! rather than failing with exit code 127.
//!
//! Upstream fix: unixwin/rubash#4775.

use std::process::Command;

fn run_script(script: &str) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_niu"))
        .args(["--norc", "-c", script])
        .env_remove("BASH_ENV")
        .env_remove("NIU_ENV")
        .output()
        .expect("run niu");
    assert!(
        output.status.success(),
        "niu -c failed ({:?}): stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("utf-8 stdout")
}

#[test]
fn backslash_escaped_command_words_execute_like_gnu() {
    assert_eq!(run_script(r"\builtin echo hi"), "hi\n");
    assert_eq!(run_script(r"b\uiltin echo ok"), "ok\n");
    assert_eq!(run_script(r"\echo hello"), "hello\n");
    assert_eq!(run_script(r"\command printf '%s' zoxide-ok"), "zoxide-ok");
    assert_eq!(
        run_script(r#"\typeset v=42; \builtin printf '%s' "$v""#),
        "42"
    );
}

#[test]
fn backslash_builtin_with_heredoc_and_and_chain() {
    let script = r#"
\builtin printf '%s' "step1" && IFS= \builtin read -r line <<'HEREDOC' && \builtin printf '%s' "$line" && \builtin printf '%s' "step3"
:{a,b}:
HEREDOC
"#;
    assert_eq!(run_script(script), "step1:{a,b}:step3");
}
