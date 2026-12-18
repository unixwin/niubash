#![cfg(windows)]

//! niubash#1214: during foreground command execution the console is in the
//! canonical (cooked) face, never the line editor's raw face.
//!
//! The issue's ConPTY differential (winlayer-term DT1) ran `stty -a` at the
//! interactive prompt and read a raw-mode face (`-icanon`, no `isig`). The
//! face the dump prints is the rubash builtin's applet-shape text, but the
//! defect behind it was real: nothing re-asserted the canonical stdin
//! discipline after the editor's read, so the editor's raw console mode
//! could survive into foreground execution (`stty -g` reports the raw mode
//! DWORD honestly). The restore chain is now total — the loop-top
//! `restore`, the read-boundary `prepare_prompt_read` (niubash#1129), the
//! post-read `prepare_foreground_command` (niubash#1219) and the
//! session-end replay (this issue's exit face) — and this target pins the
//! user-visible contract under a real pseudo console:
//!
//! 1. the first foreground command of a session reads the canonical mode;
//! 2. a raw face a script set at one prompt (`stty raw`) does not survive
//!    into the next foreground command — the per-prompt guard re-asserts
//!    the discipline (the console analog of readline's `rl_prep_terminal`);
//! 3. a child process launched from the session (a program that itself
//!    depends on canonical-mode line reads or tty-layer signal characters,
//!    the issue's impact face) sees the canonical mode too.
//!
//! The mode is read with `stty -g`, the one honest face: it prints the
//! stdin console mode DWORD, so the pin is display-independent (the
//! `stty -a` dump's `isig`/`icanon` tokens and its trailing `sane -icanon`
//! summary are the rubash builtin's hardcoded applet shape and track no
//! mode bit; that rendering lives upstream in rubash's
//! `src/builtins/stty.rs::display_all_windows`).
//!
//! Gating follows the pty suites (`require_pty_or_skip`): hosted-CI ConPTY
//! sessions are not representative, so this runs on real desktops and
//! wherever `NIU_INTERACTIVE_TESTS=1` forces it.

#[path = "interactive/driver.rs"]
mod driver;

use driver::{default_rc, niu_binary, require_pty_or_skip, NiuSession, HEAVY_TIMEOUT};
use std::path::PathBuf;

/// `ENABLE_PROCESSED_INPUT | ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT` — the
/// console carriers of `isig`, `icanon` and `echo`.
const COOKED_MASK: u32 = 0x0001 | 0x0002 | 0x0004;
/// `ENABLE_VIRTUAL_TERMINAL_INPUT` — the bit a raw-mode reader (Node's raw
/// TTY, a TUI toolkit) sets and no child of a prompt should inherit.
const VT_INPUT: u32 = 0x0200;

fn canonical(mode: u32) -> bool {
    mode & COOKED_MASK == COOKED_MASK && mode & VT_INPUT == 0
}

/// The driver's deterministic PATH has no `stty`, and the engine's
/// console-mode builtin stands in only when the name resolves on PATH
/// (rubash#154/#282 — `type stty` reports the applet's path while dispatch
/// answers in-process). The session's PATH gains one directory holding a
/// copy of the built niu.exe named `stty.exe`: a native-image resolution
/// keeps the in-process answer, so the copy is never executed and the
/// builtin reads the session's real console.
fn staged_path() -> String {
    let dir = std::env::temp_dir().join(format!("niu-1214-stty-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("stage the stty stand-in directory");
    let stand_in = dir.join(if cfg!(windows) { "stty.exe" } else { "stty" });
    std::fs::copy(niu_binary(), &stand_in).expect("stage the stty stand-in copy");
    let system_root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\Windows"));
    std::env::join_paths([system_root.join("System32"), system_root, dir])
        .expect("join the staged PATH")
        .display()
        .to_string()
}

/// Strip ANSI escape sequences (CSI form) from a capture.
fn plain(capture: &str) -> String {
    let mut out = String::new();
    let mut chars = capture.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                while let Some(&n) = chars.peek() {
                    chars.next();
                    if ('@'..='~').contains(&n) {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// The mode a leg reported: the output line exactly `<label><hex>`.
fn labeled_mode(text: &str, label: &str) -> Option<u32> {
    for line in plain(text).split('\n') {
        if let Some(hex) = line.trim().strip_prefix(label) {
            if !hex.is_empty() && hex.chars().all(|c| c.is_ascii_hexdigit()) {
                return u32::from_str_radix(hex, 16).ok();
            }
        }
    }
    None
}

#[test]
fn foreground_commands_see_canonical_console_mode_under_conpty() {
    if !require_pty_or_skip("foreground_commands_see_canonical_console_mode_under_conpty") {
        return;
    }
    let mut s = NiuSession::spawn_custom(
        "issue1214",
        &default_rc(),
        &[("PATH".to_string(), staged_path())],
        (101, 33),
        HEAVY_TIMEOUT,
    );
    s.wait_ready();

    // Legs 1-3 in one batch, synchronized by a final sentinel: every
    // leg's report precedes the sentinel in the ordered pty stream.
    let exe = niu_binary().display().to_string();
    s.send_line("echo A=$(stty -g)");
    s.send_line("stty raw");
    s.send_line("echo B=$(stty -g)");
    s.send_line("stty sane");
    s.send_line(&format!("'{exe}' --norc -c 'echo C=$(stty -g)'"));
    s.send_line("stty -a");
    s.send_line("echo DONE-1214");

    let transcript = s.expect("DONE-1214");

    // Leg 1: the face at foreground command execution.
    let at_command = labeled_mode(&transcript, "A=").expect("leg A reported a mode");
    assert!(
        canonical(at_command),
        "the first foreground command must see the canonical face (mode {at_command:#x})"
    );

    // Leg 2: `stty raw` at one prompt must not survive into the next
    // foreground command — the per-prompt discipline re-assertion.
    let after_raw = labeled_mode(&transcript, "B=").expect("leg B reported a mode");
    assert!(
        canonical(after_raw),
        "a raw face set at one prompt must not survive into the next foreground \
         command (mode {after_raw:#x})"
    );

    // Leg 3: the child process's view — the issue's impact face.
    let child = labeled_mode(&transcript, "C=").expect("leg C reported a mode");
    assert!(
        canonical(child),
        "a child launched from the session must see the canonical face (mode {child:#x})"
    );

    // The dump face the issue's probe used must still answer (the builtin
    // keeps its applet-shape rendering; its hardcoded `isig`/`icanon`
    // tokens are upstream rubash's display, not a mode bit this pin reads).
    assert!(
        plain(&transcript).contains("speed 38400 baud"),
        "the stty -a dump leg must have run"
    );
}
