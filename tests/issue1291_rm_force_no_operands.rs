//! Pins for niubash#1291: bare `rm -f` (and `-fr` / `-rf` / `--force` / `-f --`)
//! with no file operands must exit 0 silently when dispatched in-process by name,
//! matching POSIX / GNU coreutils and autoconf's `Your 'rm' program is bad` probe.
//! Upstream fix landed in unixwin/rubash#4650.

use std::path::PathBuf;
use std::process::Command;

fn niu_binary() -> PathBuf {
    if let Ok(path) = std::env::var("NIU_TEST_BINARY") {
        return PathBuf::from(path);
    }
    PathBuf::from(env!("CARGO_BIN_EXE_niu"))
}

#[test]
fn issue1291_rm_force_no_operands_exits_zero_silently() {
    let cases = [
        ("rm -f", ""),
        ("rm -fr", ""),
        ("rm -rf", ""),
        ("rm --force", ""),
        ("rm -f --", ""),
        ("command rm -f", ""),
        (
            "if rm -f && rm -fr && rm -rf; then echo OK; else echo BAD; fi",
            "OK",
        ),
    ];
    for (script, expected_stdout) in cases {
        let out = Command::new(niu_binary())
            .args(["--norc", "-c", script])
            .output()
            .expect("spawn niu");
        assert!(
            out.status.success(),
            "script `{script}` exited with {:?}, stderr={:?}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            out.stderr.is_empty(),
            "script `{script}` wrote stderr: {:?}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert_eq!(
            stdout.trim(),
            expected_stdout,
            "script `{script}` wrote unexpected stdout: {:?}",
            stdout
        );
    }
}

#[test]
fn issue1291_rm_without_force_no_operands_still_errors() {
    let out = Command::new(niu_binary())
        .args(["--norc", "-c", "rm"])
        .output()
        .expect("spawn niu");
    assert!(
        !out.status.success(),
        "bare `rm` without -f should exit non-zero"
    );
}
