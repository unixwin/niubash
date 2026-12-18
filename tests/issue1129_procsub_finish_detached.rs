//! Pins for niubash#1129 (engine side: rubash#4296, PR #4298): a shell
//! whose stdout is redirected into a persistent output process
//! substitution must exit promptly even when the substitution's body
//! is still running, and the body's stream must still be delivered.
//!
//! Before the niubash wiring (the engine's detached-procsub-finish
//! opt-in plus the `--internal-procsub-body` dispatch in niu's main),
//! the exit sweep ran the deferred body SYNCHRONOUSLY on the exiting
//! thread: `niu -c 'exec > >(sleep 5)'` took the body's whole 5s.
//! GNU bash exits in milliseconds — its procsub reader is a real
//! child the exit never waits for.
//!
//! Harness note (the trap the rubash pin documents): the detached
//! body inherits niu's stdout/stderr, so a pipe would stay open until
//! the body ends and mask the very timing being measured. The child's
//! stdio therefore goes to files, and only niu's own exit is timed.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn niu_binary() -> PathBuf {
    if let Ok(path) = std::env::var("NIU_TEST_BINARY") {
        return PathBuf::from(path);
    }
    PathBuf::from(env!("CARGO_BIN_EXE_niu"))
}

struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(tag: &str) -> ScratchDir {
        let path = std::env::temp_dir().join(format!("niubash-1129-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create scratch dir");
        ScratchDir(path)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Run `niu -c <script>` inside `scratch` with stdio on files; return
/// how long niu ITSELF took to exit.
fn run_niu_timed(scratch: &ScratchDir, script: &str) -> Duration {
    let stdout = fs::File::create(scratch.path("stdout.txt")).expect("create stdout file");
    let stderr = fs::File::create(scratch.path("stderr.txt")).expect("create stderr file");
    let start = Instant::now();
    let mut child = Command::new(niu_binary())
        .arg("-c")
        .arg(script)
        .current_dir(&scratch.0)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .spawn()
        .expect("spawn niu");
    let status = child.wait().expect("wait for niu");
    assert!(
        status.success(),
        "niu -c {script:?} failed: {status}; stderr: {}",
        fs::read_to_string(scratch.path("stderr.txt")).unwrap_or_default()
    );
    start.elapsed()
}

#[test]
fn procsub_finish_exit_does_not_wait_for_body() {
    let scratch = ScratchDir::new("bounded");
    let elapsed = run_niu_timed(&scratch, "exec > >(sleep 5)");
    // The unwired baseline is the body's whole lifetime (~5s); the
    // wired shell exits as soon as its own work is done (startup is
    // tens of milliseconds), so 2.5s separates the two shapes with
    // wide margin on both sides.
    assert!(
        elapsed < Duration::from_millis(2500),
        "niu exit took {elapsed:?}; the procsub body must run detached, not on the exiting thread"
    );
}

#[test]
fn procsub_finish_exit_still_delivers_stream() {
    let scratch = ScratchDir::new("delivers");
    run_niu_timed(
        &scratch,
        "exec > >(cat > LOG); printf 'one\\ntwo\\nthree\\n'",
    );
    // The detached body delivers asynchronously: poll for the full
    // stream instead of asserting at niu's exit. (On the synchronous
    // baseline the file is already complete when niu exits; this pin
    // holds on both sides — it guards the #652 delivery face.)
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(text) = fs::read_to_string(scratch.path("LOG")) {
            if text == "one\ntwo\nthree\n" {
                return;
            }
        }
        assert!(
            Instant::now() < deadline,
            "LOG not complete within 10s of niu's exit"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}
