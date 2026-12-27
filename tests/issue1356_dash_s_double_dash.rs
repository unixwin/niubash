//! Regression tests for #1356: `niu -s -- x y` must drop `--` (matching GNU
//! bash) rather than leaving `--` as `$1` and inflating `$#` by one.
//!
//! Upstream fix: unixwin/rubash#4910.

use std::io::Write;
use std::process::{Command, Stdio};

fn run_stdin_script(args: &[&str], script: &str) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_niu"))
        .args(args)
        .env_remove("BASH_ENV")
        .env_remove("NIU_ENV")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn niu");
    child
        .stdin
        .as_mut()
        .expect("stdin pipe")
        .write_all(script.as_bytes())
        .expect("write script");
    let output = child.wait_with_output().expect("wait for niu");
    assert!(
        output.status.success(),
        "niu {args:?} failed ({:?}): stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("utf-8 stdout")
}

#[test]
fn dash_s_drops_double_dash_and_single_dash_markers() {
    let script = "printf '%s:' \"$#\"; printf '<%s>' \"$@\"";
    assert_eq!(
        run_stdin_script(&["-s", "--", "x", "y"], script),
        "2:<x><y>",
        "-s -- x y must drop -- and set $#=2"
    );
    assert_eq!(
        run_stdin_script(&["-se", "--", "x", "y"], script),
        "2:<x><y>",
        "-se -- x y must drop -- and set $#=2"
    );
    assert_eq!(
        run_stdin_script(&["-s", "-", "--", "x", "y"], script),
        "3:<--><x><y>",
        "-s - terminates option parsing so the following -- is positional $1"
    );
}
