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

#[test]
fn logout_is_login_only_preserves_status_and_defers_to_the_dotfile() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    write(home, "cfg/bash/bash_logout", "echo logout\nfalse\n");
    let run = |flags, body| {
        shell(home)
            .env("XDG_CONFIG_HOME", home.join("cfg"))
            .args([flags, body])
            .output()
            .unwrap()
    };
    check(run("-lc", ":"), b"", 0);
    check(run("-c", "exit 12"), b"", 12);
    check(run("-lc", "(exit 1); exit 12"), b"logout\n", 12);
    write(home, ".bash_logout", "echo dot\n");
    check(run("-lc", "exit 7"), b"dot\n", 7);
}

#[test]
fn inputrc_prefers_explicit_path_then_dotfile_then_xdg() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let read = |cmd: &mut Command| {
        let out = cmd
            .args(["--norc", "--noprofile", "-ic", "bind -v"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .find(|line| line.starts_with("set bell-style "))
            .unwrap()
            .to_owned()
    };
    write(home, ".config/readline/inputrc", "set bell-style visible\n");
    assert_eq!(read(&mut shell(home)), "set bell-style visible");
    write(home, "cfg/readline/inputrc", "set bell-style none\n");
    assert_eq!(
        read(shell(home).env("XDG_CONFIG_HOME", home.join("cfg"))),
        "set bell-style none"
    );
    write(home, ".inputrc", "set bell-style none\n");
    assert_eq!(read(&mut shell(home)), "set bell-style none");
    assert_eq!(
        read(shell(home).env("INPUTRC", home.join("absent"))),
        "set bell-style audible"
    );
    assert_eq!(
        read(shell(home).env("INPUTRC", home.join(".config/readline/inputrc"))),
        "set bell-style visible"
    );
}

#[test]
fn requote_defun_is_listed_once_and_can_be_bound() {
    let dir = tempfile::tempdir().unwrap();
    let name = "shell-expand-and-requote-line";
    let out = shell(dir.path())
        .args(["--norc", "-ic", "bind -l"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let listing = String::from_utf8(out.stdout).unwrap();
    assert_eq!(listing.lines().filter(|s| *s == name).count(), 1);
    let script = format!(r#"bind '"\C-t": {name}'; bind -q {name}"#);
    check(
        shell(dir.path())
            .args(["--norc", "-ic", &script])
            .output()
            .unwrap(),
        format!("{name} can be invoked via \"\\C-t\".\n").as_bytes(),
        0,
    );
}
