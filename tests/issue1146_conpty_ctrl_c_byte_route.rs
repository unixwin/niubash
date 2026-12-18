//! niubash#1146 — ConPTY byte-stream Ctrl+C (`0x03` written to the PTY input
//! pipe) and console `CTRL_C_EVENT` during foreground command execution must
//! interrupt the foreground command (`sleep` and builtin busy loops) with
//! `$? = 130` while keeping the interactive shell alive.

#[path = "interactive/driver.rs"]
mod driver;

#[cfg(windows)]
#[test]
fn issue1146_conpty_ctrl_c_byte_route_interrupts_foreground_sleep_and_loop() {
    use std::time::{Duration, Instant};
    use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;

    let root = std::env::temp_dir().join(format!(
        "niu-issue1146-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let bin_dir = root.join("sleep-bin");
    std::fs::create_dir_all(&bin_dir).expect("create sleep placeholder dir");
    std::fs::write(bin_dir.join("sleep.exe"), b"placeholder").expect("write sleep.exe");

    let bin_posix = bin_dir.to_string_lossy().replace('\\', "/");
    let rc = format!("{}PATH=\"{bin_posix}:$PATH\"\n", driver::default_rc());

    // Simulate a parent/harness that holds IgnoreCtrlC = TRUE across spawn
    // (in addition to portable-pty's CREATE_NEW_PROCESS_GROUP on Windows).
    unsafe {
        let _ = SetConsoleCtrlHandler(None, 1);
    }
    let session_opt = std::panic::catch_unwind(|| {
        driver::NiuSession::spawn_custom("issue1146", &rc, &[], (120, 30), Duration::from_secs(15))
    });
    unsafe {
        let _ = SetConsoleCtrlHandler(None, 0);
    }
    let Ok(mut session) = session_opt else {
        eprintln!("SKIP issue1146: ConPTY unavailable on this host");
        let _ = std::fs::remove_dir_all(&root);
        return;
    };

    session.wait_ready();

    // 1. Foreground `sleep 10` interrupted via 0x03 byte on ConPTY input pipe.
    session.send_line("echo SLEEP1146_BEGIN; sleep 10");
    session.expect("SLEEP1146_BEGIN");
    std::thread::sleep(Duration::from_millis(300));
    let started = Instant::now();
    session.send(driver::CTRL_C);
    session.expect_prompt();
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "0x03 byte over ConPTY must interrupt sleep 10 promptly, took {:?}\n{}",
        started.elapsed(),
        session.transcript()
    );
    session.send_line("echo SLEEP1146_RC=$?");
    session.expect("SLEEP1146_RC=130");
    session.expect_prompt();

    // 2. Foreground builtin busy loop `while :; do :; done` interrupted via
    //    0x03 byte on ConPTY input pipe.
    session.send_line("echo LOOP1146_BEGIN; while :; do :; done");
    session.expect("LOOP1146_BEGIN");
    std::thread::sleep(Duration::from_millis(300));
    let loop_started = Instant::now();
    session.send(driver::CTRL_C);
    session.expect_prompt();
    assert!(
        loop_started.elapsed() < Duration::from_secs(5),
        "0x03 byte over ConPTY must interrupt busy loop promptly, took {:?}\n{}",
        loop_started.elapsed(),
        session.transcript()
    );
    session.send_line("echo LOOP1146_RC=$?");
    session.expect("LOOP1146_RC=130");
    session.expect_prompt();

    // 3. Subsequent prompt Ctrl+C still dispatches a trapped INT (verifying
    //    that the foreground CTRL_C_EVENT did not leave a stale prompt latch).
    session.send_line("trap 'echo PROMPT1146_TRAPPED' INT");
    session.expect_prompt();
    session.send(driver::CTRL_C);
    session.expect("PROMPT1146_TRAPPED");
    session.expect_prompt();

    session.send_line("exit 0");
    assert_eq!(session.wait_exit(), 0);
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(not(windows))]
#[test]
fn issue1146_conpty_ctrl_c_byte_route_compiles_off_windows() {
    let _ = driver::CTRL_C;
}
