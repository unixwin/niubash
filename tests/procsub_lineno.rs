//! A process substitution runs in a respawned `niu -c` whose first line
//! must retain the substitution's line number in the parent script.

use std::process::{Command, Output};

fn run_script(body: &str) -> Output {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("case.sh"), body).unwrap();
    Command::new(env!("CARGO_BIN_EXE_niu"))
        .arg("case.sh")
        .current_dir(home.path())
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env_remove("BASH_ENV")
        .env_remove("NIU_ENV")
        .output()
        .expect("run niu")
}

#[test]
fn procsub_lineno_tracks_parent_script_line() {
    for line in [2, 3] {
        let script = format!("{}cat <(echo $LINENO)\n", ":\n".repeat(line - 1));
        let out = run_script(&script);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert!(out.stderr.is_empty(), "{out:?}");
        assert_eq!(out.stdout, format!("{line}\n").as_bytes());
    }
}

#[test]
fn procsub_arithmetic_error_reports_parent_script_line() {
    let out = run_script(":\ncat <(echo $((1/0)))\n");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("line 2: 1/0: division by 0"), "{stderr}");
}
