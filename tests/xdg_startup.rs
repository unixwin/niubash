//! Startup and readline selection through the public command-line entry point.
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn write(home: &Path, name: &str, text: &str) {
    let path = home.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn shell(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_niu"));
    cmd.current_dir(home)
        .stdin(Stdio::null())
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("TERM", "dumb");
    for name in [
        "NIU_RC_POLICY",
        "INPUTRC",
        "XDG_CONFIG_HOME",
        "BASH_ENV",
        "NIU_ENV",
        "ENV",
    ] {
        cmd.env_remove(name);
    }
    cmd
}

fn check(output: Output, stdout: &[u8], code: i32) {
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    assert_eq!(output.stdout, stdout, "{output:?}");
}

#[test]
fn interactive_xdg_rc_respects_primary_dotfiles_and_explicit_options() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let run = || {
        shell(home)
            .args(["--noprofile", "-ic", ":"])
            .output()
            .unwrap()
    };
    write(home, ".config/bash/bashrc", "echo XDG\n");
    check(run(), b"XDG\n", 0);
    check(
        shell(home).args(["--norc", "-ic", ":"]).output().unwrap(),
        b"",
        0,
    );
    check(
        shell(home)
            .args(["--rcfile", "missing", "-ic", ":"])
            .output()
            .unwrap(),
        b"",
        0,
    );
    check(shell(home).args(["-c", ":"]).output().unwrap(), b"", 0);
    write(home, ".bashrc", "echo dot\n");
    check(run(), b"", 0);
    check(
        shell(home)
            .env("NIU_RC_POLICY", "bashrc-fallback")
            .args(["-ic", ":"])
            .output()
            .unwrap(),
        b"dot\n",
        0,
    );
    write(home, ".niubashrc", "echo primary\n");
    check(run(), b"primary\n", 0);
}

#[test]
fn login_uses_config_profile_after_bash_dotfiles_and_before_profile() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let run = || {
        shell(home)
            .env("XDG_CONFIG_HOME", home.join("cfg"))
            .args(["-lc", ":"])
            .output()
            .unwrap()
    };
    write(home, ".profile", "echo fallback\n");
    write(home, ".config/bash/bash_profile", "echo wrong\n");
    check(run(), b"fallback\n", 0);
    write(home, "cfg/bash/bash_profile", "echo profile\n");
    check(run(), b"profile\n", 0);
    write(home, ".bash_login", "echo login\n");
    check(run(), b"login\n", 0);
    write(home, ".bash_profile", "echo dot\n");
    check(run(), b"dot\n", 0);
}
