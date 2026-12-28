//! Help spellings across the `niu plugin` family. `help` is accepted as a
//! word by `niu config help`, `niu skill help`, `niu plugin recipe help`,
//! `niu plugin distro help` and `niu plugin mirror help`; `niu plugin help`,
//! `niu plugin source help`, `niu plugin update --help` and
//! `niu plugin sync --help` used to be rejected as unknown subcommands or
//! options instead of printing the usage.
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

fn run_plugin(args: &[&str]) -> Output {
    let home = std::env::temp_dir().join(format!(
        "niubash-plugin-help-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&home).unwrap();
    let output = Command::new(niu_binary())
        .args(args)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .output()
        .unwrap_or_else(|err| panic!("failed to run niu {args:?}: {err}"));
    let _ = std::fs::remove_dir_all(&home);
    output
}

#[test]
fn plugin_help_spellings_print_usage_and_succeed() {
    let cases: &[(&[&str], &str)] = &[
        (&["plugin", "help"], "Usage:  niu plugin <command>"),
        (
            &["plugin", "source", "help"],
            "Usage:  niu plugin source <command>",
        ),
        (
            &["plugin", "update", "--help"],
            "Usage:  niu plugin source <command>",
        ),
        (
            &["plugin", "update", "-h"],
            "Usage:  niu plugin source <command>",
        ),
        (
            &["plugin", "sync", "--help"],
            "Usage:  niu plugin <command>",
        ),
        (&["plugin", "sync", "-h"], "Usage:  niu plugin <command>"),
    ];
    for (args, needle) in cases {
        let output = run_plugin(args);
        assert!(
            output.status.success(),
            "niu {args:?} must succeed, got {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains(needle),
            "niu {args:?} must print {needle:?}, got:\n{stdout}"
        );
    }
}
