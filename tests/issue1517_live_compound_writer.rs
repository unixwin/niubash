//! niubash#1517: a group, loop or subshell that writes into a shell reader
//! ran to its end before the reader saw a byte, so an endless one hung niu.
//! GNU starts every pipeline element before it waits for one
//! (execute_cmd.c:2620 execute_pipeline).

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn niu_binary() -> PathBuf {
    std::env::var_os("NIU_TEST_BINARY")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_niu")))
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("niubash-1517-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create scratch dir");
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Output goes to files: a writer that outlives niu would hold a pipe open.
fn run(tag: &str, args: &[&str], files: &[(&str, &str)]) -> (String, String) {
    let scratch = Scratch::new(tag);
    for (name, text) in files {
        fs::write(scratch.0.join(name), text).expect("write script");
    }
    let (out, err) = (scratch.0.join("out.txt"), scratch.0.join("err.txt"));
    let mut child = Command::new(niu_binary())
        .args(args)
        .current_dir(&scratch.0)
        .env_remove("BASH_ENV")
        .stdin(Stdio::null())
        .stdout(fs::File::create(&out).expect("create stdout file"))
        .stderr(fs::File::create(&err).expect("create stderr file"))
        .spawn()
        .expect("spawn niu");
    let start = Instant::now();
    while child.try_wait().expect("try_wait").is_none() {
        if start.elapsed() > Duration::from_secs(20) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("niu still running after 20s: {args:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let read = |path| String::from_utf8_lossy(&fs::read(path).unwrap()).replace("\r\n", "\n");
    (read(&out), read(&err))
}

const LIVE: &str = "{ echo a; sleep 3; echo b; } | \
    { read -r x; s=$SECONDS; read -r y; (( SECONDS > s )) && echo live || echo late; }";

#[test]
fn reader_gets_the_first_line_before_the_writer_ends() {
    let (out, err) = run("live", &["-c", LIVE], &[]);
    assert_eq!(out, "live\n", "{err:?}");
}

#[test]
fn reader_in_a_script_file_gets_the_first_line_before_the_writer_ends() {
    let (out, err) = run("live-file", &["s.sh"], &[("s.sh", LIVE)]);
    assert_eq!(out, "live\n", "{err:?}");
}

#[test]
fn endless_writers_end_with_their_reader() {
    for (tag, writer) in [
        ("group", "{ while :; do echo y; done; }"),
        ("loop", "while :; do echo y; done"),
        ("subshell", "( while :; do echo y; done )"),
        ("for", "for ((;;)); do echo y; done"),
    ] {
        let script =
            format!("{writer} | {{ read -r x; echo \"got $x\"; }}; echo \"${{PIPESTATUS[*]}}\"");
        let (out, err) = run(tag, &["-c", &script], &[]);
        assert_eq!(out, "got y\n141 0\n", "{writer}: {err:?}");
    }
}

/// The writer sees the shell's variables, functions, arguments and options.
#[test]
fn writer_keeps_the_state_of_the_shell() {
    let script = "v='a  b'; arr=(x 'y z'); f() { echo \"f:$1:$v\"; }; set -f; \
        { f \"$2\"; echo \"${arr[1]}\"; echo *; echo \"$$\"; v=changed; } | \
        { while IFS= read -r l; do [ \"$l\" = \"$$\" ] && l=pid; echo \"<$l>\"; done; }; echo \"$v\"";
    let (out, err) = run("state", &["-c", script, "niu", "one", "two  2"], &[]);
    assert_eq!(out, "<f:two  2:a  b>\n<y z>\n<*>\n<pid>\na  b\n", "{err:?}");
}

/// rubash#2345 policy: a script run by name of the shell stays inside niu's
/// process. Making pipelines concurrent must not change that.
#[test]
fn same_shell_script_child_stays_in_process() {
    let (out, err) = run(
        "child",
        &["-c", "\"$BASH\" ./child.sh > pid; read -r p < pid; [ \"$p\" = \"$$\" ] && echo same || echo other"],
        &[("child.sh", "echo $$\n")],
    );
    assert_eq!(out, "same\n", "{err:?}");
}
