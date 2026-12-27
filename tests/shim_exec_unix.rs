//! The forwarding shim (`src/bin/bash.rs`) replaces itself with the
//! shell on POSIX hosts, like a GNU bash binary started directly.
//! Fail-first against the spawn-and-relay shim: the pid and signal pins
//! fail there; the status, face and stdin pins are guards.
#![cfg(unix)]

use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn shim() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_bash"))
}

fn niu() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_niu"))
}

fn shim_command(program: &std::path::Path) -> Command {
    let mut command = Command::new(program);
    command
        .env("NIU_SHELL", niu())
        .env_remove("NIU_INVOKED_AS")
        .env("HOME", std::env::temp_dir());
    command
}

/// GNU: the shell's `$$` is the pid its parent started (shell.c
/// `shell_pid = getpid()`). Base: the shim's child had its own pid.
#[test]
fn shim_dollar_dollar_is_the_started_pid() {
    let child = shim_command(&shim())
        .args(["-c", "echo $$"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let started = child.id();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let reported: u32 = String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .unwrap();
    assert_eq!(
        reported, started,
        "the shim must exec the shell, not spawn it"
    );
}

/// GNU: a shell killed by SIGTERM is reported by wait(2) as killed by
/// signal 15 (the caller's `$?` is 143). Base: the relay exited 1.
#[test]
fn shim_signal_death_reaches_the_caller() {
    let status = shim_command(&shim())
        .args(["-c", "kill -TERM $$"])
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(15), "status: {status:?}");
}

/// Guard: ordinary exit statuses pass through unchanged.
#[test]
fn shim_exit_status_passes_through() {
    let status = shim_command(&shim())
        .args(["-c", "exit 7"])
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(7));
}

/// Guard: the invocation face still reaches the host through
/// NIU_INVOKED_AS across exec (GNU set_shell_name: `$0` is argv[0]).
#[test]
fn shim_face_survives_exec() {
    let dir = std::env::temp_dir().join(format!("niu-shim-exec-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let face = dir.join("sh");
    std::os::unix::fs::symlink(shim(), &face).unwrap();
    let output = shim_command(&face)
        .args(["-c", "echo $0; set -o | grep -w posix"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some("sh"));
    let posix = lines.next().unwrap_or_default();
    assert!(posix.split_whitespace().last() == Some("on"), "{text:?}");
    let _ = std::fs::remove_dir_all(dir);
}

/// Guard: stdin is the caller's stdin after exec.
#[test]
fn shim_stdin_is_inherited() {
    use std::io::Write as _;
    let mut child = shim_command(&shim())
        .args(["-c", "read line; echo got:$line"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"hello\n").unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "got:hello");
}
