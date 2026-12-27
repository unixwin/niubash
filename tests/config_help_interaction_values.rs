//! `niu config help` must list every value `NIU_COMPLETION_INTERACTION`
//! accepts. The help line used to read `(insert|cycle)` and omitted
//! `select` — the built-in default — so a reader could not discover the
//! value the shell actually uses unless they triggered the parser error.
use std::path::PathBuf;
use std::process::{Command, Output};

fn niu_binary() -> PathBuf {
    let p = PathBuf::from(env!("CARGO_BIN_EXE_niu"));
    if p.exists() {
        return p;
    }
    let mut fallback = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    fallback.push("target");
    fallback.push("debug");
    fallback.push(if cfg!(windows) { "niu.exe" } else { "niubash" });
    fallback
}

fn run_config_help() -> Output {
    let home = std::env::temp_dir().join(format!(
        "niubash-config-help-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&home).unwrap();
    let output = Command::new(niu_binary())
        .args(["config", "help"])
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .output()
        .expect("run niu config help");
    let _ = std::fs::remove_dir_all(&home);
    output
}

#[test]
fn config_help_lists_every_completion_interaction_value() {
    let output = run_config_help();
    assert!(
        output.status.success(),
        "niu config help failed: {}",
        output.status
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let line = stdout
        .lines()
        .find(|line| line.contains("NIU_COMPLETION_INTERACTION"))
        .unwrap_or_else(|| panic!("no NIU_COMPLETION_INTERACTION line in:\n{stdout}"));
    for value in ["insert", "cycle", "select"] {
        assert!(
            line.contains(value),
            "help line {line:?} must list the accepted value {value:?}"
        );
    }
}
