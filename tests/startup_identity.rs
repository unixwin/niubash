//! Startup files run in the shell that will execute the body. Invocation
//! state survives edits to shell variables and nested source frames.
use std::io::Write;
use std::process::{Command, Stdio};

fn check(args: &[&str], startup: &str, stdin: &str, expected: &str) {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("startup"), startup).unwrap();
    std::fs::write(home.path().join("nested"), "echo inside:$0:$BASH_ARGV0\n").unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_niu"));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.arg0("engine");
    }
    let mut child = command
        .current_dir(home.path())
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env_remove("NIU_ENV")
        .env_remove("BASH_ARGV0")
        .env_remove("BASH_EXECUTION_STRING")
        .env_remove("SHELLOPTS")
        .env_remove("POSIXLY_CORRECT")
        .env("BASH_ENV", "./startup")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert_eq!(output.stdout, expected.as_bytes(), "{output:?}");
}

#[cfg(unix)] // CommandExt::arg0 supplies an exact invocation name.
#[test]
fn stdin_source_preserves_zero_through_temporary_and_detached_argv0() {
    check(
        &["-s", "arg"],
        "BASH_ARGV0=seed source ./nested\necho rc:$0:$BASH_ARGV0\n",
        "unset BASH_ARGV0; BASH_ARGV0=plain; echo body:$0:$BASH_ARGV0:$1\n",
        "inside:engine:seed\nrc:engine:engine\nbody:engine:plain:arg\n",
    );
}

#[test]
fn startup_edits_survive_without_changing_the_pending_command() {
    let body = "echo $0:$-:${BASH_EXECUTION_STRING-unset}";
    check(
        &["-c", body, "named"],
        "echo \"$0:$-:$BASH_EXECUTION_STRING\"\nBASH_ARGV0=real\nunset BASH_EXECUTION_STRING\n",
        "",
        &format!("named:hBc:{body}\nreal:hBc:unset\n"),
    );
}

#[test]
fn stdin_assignment_does_not_add_c_and_only_explicit_s_is_early() {
    let startup = "BASH_EXECUTION_STRING=late\necho rc:$-\n";
    let body = "echo body:$-:$BASH_EXECUTION_STRING\n";
    check(&["-s"], startup, body, "rc:hBs\nbody:hBs:late\n");
    check(&[], startup, body, "rc:hB\nbody:hBs:late\n");
}

#[test]
fn only_file_entry_rebinds_zero_and_leaves_an_ordinary_variable_alone() {
    check(
        &["nested"],
        "echo rc:$0\nBASH_ARGV0=real\n",
        "",
        "rc:nested\ninside:nested:nested\n",
    );
    check(
        &["--", "nested"],
        "echo rc:$0\nunset BASH_ARGV0; BASH_ARGV0=plain\n",
        "",
        "rc:nested\ninside:nested:plain\n",
    );
}
