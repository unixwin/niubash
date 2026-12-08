//! Regression pin for niubash#1192: inheriting Windows `cmd.exe`'s
//! `PROMPT=$P$G` environment variable must not seed or overwrite `PS1`
//! when starting `niu --norc -i`.

use std::process::Command;

#[test]
fn issue1192_cmd_prompt_env_does_not_seed_ps1_under_norc() {
    let output = Command::new(env!("CARGO_BIN_EXE_niu"))
        .args(["--norc", "-i", "-c", "printf '%s' "${PS1-}""])
        .env("PROMPT", "$P$G")
        .env_remove("PS1")
        .output()
        .expect("run niu");
    assert!(
        output.status.success(),
        "niu exited {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let ps1 = String::from_utf8_lossy(&output.stdout);
    assert!(
        !ps1.is_empty(),
        "default interactive PS1 must stay non-empty under PROMPT=$P$G"
    );
    assert_ne!(
        ps1, r"\[$P$G\]",
        "cmd.exe PROMPT=$P$G must never seed PS1"
    );
    assert!(
        !ps1.contains("$P$G"),
        "cmd.exe PROMPT=$P$G leaked into PS1: {ps1:?}"
    );
}
