//! A process substitution runs in a new niu process. Its command string
//! starts at the substitution's line in the enclosing script.

use std::process::{Command, Output};

fn run_script(script: &str) -> Output {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    std::fs::write(home.join("case.sh"), script).unwrap();
    Command::new(env!("CARGO_BIN_EXE_niu"))
        .current_dir(home)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env_remove("BASH_ENV")
        .env_remove("NIU_ENV")
        .env_remove("NIU_COMPLETION_CACHE_DIR")
        .arg("case.sh")
        .output()
        .unwrap()
}

#[test]
fn procsub_lineno_tracks_parent_script_line() {
    for (prefix, expected) in [
        ("", "1\n"),
        (":\n", "2\n"),
        (":\n:\n", "3\n"),
        ("\n\n", "3\n"),
    ] {
        let out = run_script(&format!("{prefix}cat <(echo $LINENO)\n"));
        assert!(out.status.success(), "{prefix:?}: {out:?}");
        assert!(out.stderr.is_empty(), "{prefix:?}: {out:?}");
        assert_eq!(out.stdout, expected.as_bytes(), "{prefix:?}");
    }
}

#[test]
fn procsub_arithmetic_error_reports_parent_script_line() {
    let out = run_script(":\ncat <(echo $((1/0)))\n");
    // The producer fails, but cat still succeeds with an empty input.
    assert!(out.status.success(), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(error.contains("line 2: 1/0: division by 0"), "{error}");
}
