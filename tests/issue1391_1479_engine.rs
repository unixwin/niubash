//! Exercise the embedded engine through the shipped host entry point.
#[path = "interactive/driver.rs"]
mod driver;

use std::process::{Command, Stdio};
use std::time::Duration;

#[test]
fn escaped_pipeline_commands_reach_builtins() {
    // Use only builtins so this also runs without WinuxCmd command links.
    let output = Command::new(env!("CARGO_BIN_EXE_niu"))
        .args([
            "-c",
            r#"\builtin printf 'a\n' | { read -r v; echo "$v"; }
echo b | \builtin read -r v; echo "rc=$?"
echo c | \command read -r v; echo "rc=$?"
pr\intf 'd\n' | { read -r v; echo "$v"; }"#,
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["a", "rc=0", "rc=0", "d"]
    );
}

const KEYS: &str = r#"echo BEGIN
IFS= read -rsn1 -t 4 a && IFS= read -rsn2 -t 4 b &&
[[ "$a" == $'\x1b' && "$b" == '[B' ]] || exit 11
echo NEXT
IFS= read -rsn1 -t 4 a && IFS= read -rsn1 -t 4 b &&
[[ "$a" == $'\x1b' && "$b" == j ]] || exit 12
echo KEYS_OK"#;

#[test]
fn arrow_escape_and_ordinary_key_over_pipe() {
    use std::io::Write;
    let mut child = Command::new(env!("CARGO_BIN_EXE_niu"))
        .args(["-c", KEYS])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"\x1b[B\x1bj")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stdout.ends_with(b"KEYS_OK\n") || output.stdout.ends_with(b"KEYS_OK\r\n"));
}

#[test]
fn arrow_escape_and_ordinary_key_on_terminal() {
    if !driver::require_pty_or_skip("issue1391") {
        return;
    }
    let mut session = driver::NiuSession::spawn_cli(
        "issue1391",
        &["-c".into(), KEYS.into()],
        &[],
        &[],
        (100, 30),
        Duration::from_secs(10),
    );
    // Allow read to set one-character mode before injecting each key.
    let settle = || std::thread::sleep(Duration::from_millis(400));
    session.expect("BEGIN");
    settle();
    session.send("\x1b[B");
    session.expect("NEXT");
    settle();
    session.send("\x1b");
    settle();
    session.send("j");
    session.expect("KEYS_OK");
    assert_eq!(session.wait_exit(), 0);
}

#[test]
fn escaped_pipeline_commands_reach_functions_and_external_programs() {
    // Use this build as the external command so no cat.exe or other
    // command links are needed on a clean Windows runner.
    let niu = std::path::Path::new(env!("CARGO_BIN_EXE_niu"));
    let output = Command::new(niu)
        .env("PATH", niu.parent().unwrap())
        .args([
            "-c",
            r#"consume() { read -r v; echo "function=$v"; }
echo one | con\sume
echo two | \niu -c 'read -r v; echo "external=$v"'
echo three | \command n\iu -c 'read -r v; echo "command=$v"'"#,
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["function=one", "external=two", "command=three"]
    );
}
