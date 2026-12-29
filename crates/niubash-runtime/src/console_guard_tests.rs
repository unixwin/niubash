use super::*;

#[test]
fn ensure_input_bits_forces_cooked_bits_and_clears_vt_input() {
    let restored = ensure_input_bits(ENABLE_VIRTUAL_TERMINAL_INPUT);
    assert_ne!(restored & ENABLE_PROCESSED_INPUT, 0);
    assert_ne!(restored & ENABLE_LINE_INPUT, 0);
    assert_ne!(restored & ENABLE_ECHO_INPUT, 0);
    assert_eq!(restored & ENABLE_VIRTUAL_TERMINAL_INPUT, 0);

    // Existing non-VT bits (e.g. ENABLE_EXTENDED_FLAGS 0x0080) are preserved.
    let with_extra = ensure_input_bits(0x0080 | ENABLE_VIRTUAL_TERMINAL_INPUT);
    assert_ne!(with_extra & 0x0080, 0);
    assert_eq!(with_extra & ENABLE_VIRTUAL_TERMINAL_INPUT, 0);
}

#[test]
fn ensure_vt_bits_forces_output_bits() {
    let restored = ensure_vt_bits(0);
    assert_ne!(restored & ENABLE_PROCESSED_OUTPUT, 0);
    assert_ne!(restored & ENABLE_WRAP_AT_EOL_OUTPUT, 0);
    assert_ne!(restored & ENABLE_VIRTUAL_TERMINAL_PROCESSING, 0);

    // Existing bits are preserved.
    let with_extra = ensure_vt_bits(0x8000_0000);
    assert_ne!(with_extra & 0x8000_0000, 0);
}

#[test]
fn capture_and_restore_is_safe_and_idempotent() {
    let baseline = capture();
    prefer_utf8_code_page();
    enable_vt_output();
    restore(&baseline);
    restore(&baseline);
    // niubash#1214: the session-end replay shares restore's skips and is
    // idempotent with it.
    super::super::restore_at_exit();
    super::super::restore_at_exit();
}

/// niubash#1129: the bit `prompt_input_mode` strips is the SDK's
/// `ENABLE_VIRTUAL_TERMINAL_INPUT`.
#[test]
fn issue1129_local_vt_input_constant_matches_the_sdk() {
    assert_eq!(
        super::super::VIRTUAL_TERMINAL_INPUT,
        windows_sys::Win32::System::Console::ENABLE_VIRTUAL_TERMINAL_INPUT
    );
}

/// niubash#1129 test rail: point STD_INPUT_HANDLE at this
/// process's console input buffer (`CONIN$`) for the guard's
/// lifetime, so the console-mode tests below run whenever a
/// console is attached — the REPL's stdin IS that buffer, while a
/// test runner's stdin is often a pipe. `None` without a console.
/// The previous handle is put back (and `CONIN$` closed) on drop,
/// panics included; tests run single-threaded in this repo
/// (.cargo/config.toml), so the swap is never observed elsewhere.
struct ConsoleStdin {
    previous: windows_sys::Win32::Foundation::HANDLE,
    conin: windows_sys::Win32::Foundation::HANDLE,
}

impl ConsoleStdin {
    fn open() -> Option<ConsoleStdin> {
        use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
        use windows_sys::Win32::Storage::FileSystem::{
            CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        };
        let name: Vec<u16> = "CONIN$".encode_utf16().chain(std::iter::once(0)).collect();
        let conin = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        if conin.is_null() || conin == INVALID_HANDLE_VALUE {
            return None;
        }
        let previous = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
        unsafe { SetStdHandle(STD_INPUT_HANDLE, conin) };
        Some(ConsoleStdin { previous, conin })
    }
}

impl Drop for ConsoleStdin {
    fn drop(&mut self) {
        unsafe {
            SetStdHandle(STD_INPUT_HANDLE, self.previous);
            windows_sys::Win32::Foundation::CloseHandle(self.conin);
        }
    }
}

/// niubash#1129, read-boundary face: a prompt-machinery child
/// (PROMPT_COMMAND, a precmd hook, a PS1 command substitution)
/// runs AFTER the loop-top `restore` and may leave the console
/// in VT input mode; `prepare_prompt_read` must hand the editor
/// the baseline anyway. Needs a console input buffer; skips
/// without one.
#[test]
fn issue1129_prepare_prompt_read_clears_vt_input_left_after_restore() {
    use windows_sys::Win32::System::Console::ENABLE_VIRTUAL_TERMINAL_INPUT;
    let Some(_stdin) = ConsoleStdin::open() else {
        eprintln!("skip: no console attached");
        return;
    };
    let Some(original) = console_mode(STD_INPUT_HANDLE) else {
        eprintln!("skip: CONIN$ reports no console mode");
        return;
    };
    let baseline = capture();
    // The polluting child runs between the loop-top restore and
    // the read.
    set_console_mode(STD_INPUT_HANDLE, original | ENABLE_VIRTUAL_TERMINAL_INPUT);
    let polluted = console_mode(STD_INPUT_HANDLE).unwrap_or(0);
    prepare_prompt_read(&baseline);
    let at_read = console_mode(STD_INPUT_HANDLE).unwrap_or(u32::MAX);
    // Hand the runner's console back before asserting.
    set_console_mode(STD_INPUT_HANDLE, original);
    if polluted & ENABLE_VIRTUAL_TERMINAL_INPUT == 0 {
        eprintln!("skip: this console refuses ENABLE_VIRTUAL_TERMINAL_INPUT");
        return;
    }
    assert_eq!(
        at_read & ENABLE_VIRTUAL_TERMINAL_INPUT,
        0,
        "the read must not start in VT input mode (mode {at_read:#06x})"
    );
    assert_eq!(
        at_read,
        (original | ENABLE_PROCESSED_INPUT | ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT)
            & !ENABLE_VIRTUAL_TERMINAL_INPUT,
        "every other stdin bit is the baseline's"
    );
}

/// niubash#1214: after the line editor leaves raw mode (or exits early
/// with raw/VT bits still active), `prepare_foreground_command` must
/// restore `ENABLE_PROCESSED_INPUT | ENABLE_LINE_INPUT |
/// ENABLE_ECHO_INPUT` and clear `ENABLE_VIRTUAL_TERMINAL_INPUT` before
/// the foreground command runs.
#[test]
fn issue1214_prepare_foreground_command_restores_canonical_bits_after_raw_mode() {
    use windows_sys::Win32::System::Console::ENABLE_VIRTUAL_TERMINAL_INPUT;
    let Some(_stdin) = ConsoleStdin::open() else {
        eprintln!("skip: no console attached");
        return;
    };
    let Some(original) = console_mode(STD_INPUT_HANDLE) else {
        eprintln!("skip: CONIN$ reports no console mode");
        return;
    };
    let baseline = capture();
    let raw_mode = (original & !(ENABLE_PROCESSED_INPUT | ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT))
        | ENABLE_VIRTUAL_TERMINAL_INPUT;
    set_console_mode(STD_INPUT_HANDLE, raw_mode);
    prepare_foreground_command(&baseline);
    let at_fg = console_mode(STD_INPUT_HANDLE).unwrap_or(0);
    set_console_mode(STD_INPUT_HANDLE, original);
    assert_ne!(
        at_fg & ENABLE_PROCESSED_INPUT,
        0,
        "isig/processed must be on"
    );
    assert_ne!(at_fg & ENABLE_LINE_INPUT, 0, "icanon/line input must be on");
    assert_ne!(at_fg & ENABLE_ECHO_INPUT, 0, "echo must be on");
    assert_eq!(
        at_fg & ENABLE_VIRTUAL_TERMINAL_INPUT,
        0,
        "VT input must be cleared before foreground execution"
    );
}

/// niubash#1129, baseline face: niu launched by a parent that
/// left VT input on captured the polluted mode as its baseline,
/// and the loop-top restore then re-polluted every prompt. The
/// captured stdin baseline is sanitized like the output modes.
#[test]
fn issue1129_capture_sanitizes_a_stdin_baseline_inherited_with_vt_input() {
    use windows_sys::Win32::System::Console::ENABLE_VIRTUAL_TERMINAL_INPUT;
    let Some(_stdin) = ConsoleStdin::open() else {
        eprintln!("skip: no console attached");
        return;
    };
    let Some(original) = console_mode(STD_INPUT_HANDLE) else {
        eprintln!("skip: CONIN$ reports no console mode");
        return;
    };
    set_console_mode(STD_INPUT_HANDLE, original | ENABLE_VIRTUAL_TERMINAL_INPUT);
    let polluted = console_mode(STD_INPUT_HANDLE).unwrap_or(0);
    let baseline = capture();
    set_console_mode(STD_INPUT_HANDLE, original);
    if polluted & ENABLE_VIRTUAL_TERMINAL_INPUT == 0 {
        eprintln!("skip: this console refuses ENABLE_VIRTUAL_TERMINAL_INPUT");
        return;
    }
    let captured = baseline
        .stdin_mode
        .expect("stdin is a console, so the baseline holds its mode");
    assert_eq!(captured & ENABLE_VIRTUAL_TERMINAL_INPUT, 0);
    // #1214 also restores cooked mode when the inherited input was raw.
    assert_eq!(
        captured,
        (polluted | ENABLE_PROCESSED_INPUT | ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT)
            & !ENABLE_VIRTUAL_TERMINAL_INPUT
    );
}

/// niubash#1129, decoder face (vendored crossterm delta 3): the
/// console host re-encodes a key at WRITE time while the input
/// buffer is in VT input mode, so a key typed while a background
/// child had the mode flipped stays a virtual-key-less byte
/// record even after the mode is sane again (measured on a
/// Windows 10 19045 classic console: Ctrl+D `vk=0 uc=0x04`,
/// Backspace `vk=0 uc=0x7f`, Esc/Tab/Ctrl+R likewise; only Enter
/// keeps its VK there — under ConPTY Enter loses it too). Upstream
/// crossterm dropped those records — Ctrl+D did nothing — and
/// inserted a literal DEL for Backspace. Drives the real console
/// host and reads back through the editor's own crossterm
/// reader; skips without a console input buffer.
#[test]
fn issue1129_keys_queued_under_vt_input_decode_as_their_keys() {
    use crossterm29::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
    use windows_sys::Win32::System::Console::{
        GetNumberOfConsoleInputEvents, ReadConsoleInputW, WriteConsoleInputW, ENABLE_ECHO_INPUT,
        ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT, ENABLE_VIRTUAL_TERMINAL_INPUT, INPUT_RECORD,
        INPUT_RECORD_0, KEY_EVENT, KEY_EVENT_RECORD, KEY_EVENT_RECORD_0, LEFT_CTRL_PRESSED,
    };

    let Some(_stdin) = ConsoleStdin::open() else {
        eprintln!("skip: no console attached");
        return;
    };
    let Some(original) = console_mode(STD_INPUT_HANDLE) else {
        eprintln!("skip: CONIN$ reports no console mode");
        return;
    };
    let stdin = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    let drain = || loop {
        let mut pending = 0u32;
        if unsafe { GetNumberOfConsoleInputEvents(stdin, &mut pending) } == 0 || pending == 0 {
            break;
        }
        let mut buffer: Vec<INPUT_RECORD> = vec![unsafe { std::mem::zeroed() }; pending as usize];
        let mut read = 0u32;
        if unsafe { ReadConsoleInputW(stdin, buffer.as_mut_ptr(), pending, &mut read) } == 0 {
            break;
        }
    };
    let key = |vk: u16, unit: u16, state: u32| INPUT_RECORD {
        EventType: KEY_EVENT as u16,
        Event: INPUT_RECORD_0 {
            KeyEvent: KEY_EVENT_RECORD {
                bKeyDown: 1,
                wRepeatCount: 1,
                wVirtualKeyCode: vk,
                wVirtualScanCode: 0,
                uChar: KEY_EVENT_RECORD_0 { UnicodeChar: unit },
                dwControlKeyState: state,
            },
        },
    };

    drain();
    // A raw VT reader's mode (Node's raw TTY, a TUI toolkit).
    set_console_mode(
        STD_INPUT_HANDLE,
        (original & !(ENABLE_PROCESSED_INPUT | ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT))
            | ENABLE_VIRTUAL_TERMINAL_INPUT,
    );
    let polluted = console_mode(STD_INPUT_HANDLE).unwrap_or(0);
    // The records the console host queues for the keystrokes
    // themselves; the VT mode re-encodes them on the way in.
    let typed = [
        key(0x44, 0x04, LEFT_CTRL_PRESSED), // Ctrl+D
        key(0x08, 0x08, 0),                 // Backspace
        key(0x1B, 0x1B, 0),                 // Esc
        key(0x09, 0x09, 0),                 // Tab
        key(0x52, 0x12, LEFT_CTRL_PRESSED), // Ctrl+R
    ];
    let mut written = 0u32;
    unsafe { WriteConsoleInputW(stdin, typed.as_ptr(), typed.len() as u32, &mut written) };
    // The editor reads after the mode is sane again — the
    // re-encoding has already happened.
    set_console_mode(STD_INPUT_HANDLE, original);
    if polluted & ENABLE_VIRTUAL_TERMINAL_INPUT == 0 {
        drain();
        eprintln!("skip: this console refuses ENABLE_VIRTUAL_TERMINAL_INPUT");
        return;
    }

    let mut decoded = Vec::new();
    while decoded.len() < typed.len() {
        if !event::poll(std::time::Duration::from_millis(500)).unwrap_or(false) {
            break;
        }
        match event::read() {
            Ok(Event::Key(key)) if key.kind == KeyEventKind::Press => {
                decoded.push((key.code, key.modifiers));
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    drain();
    assert_eq!(
        decoded,
        vec![
            (KeyCode::Char('d'), KeyModifiers::CONTROL),
            (KeyCode::Backspace, KeyModifiers::NONE),
            (KeyCode::Esc, KeyModifiers::NONE),
            (KeyCode::Tab, KeyModifiers::NONE),
            (KeyCode::Char('r'), KeyModifiers::CONTROL),
        ],
        "keys queued under VT input mode must reach the editor as their keys"
    );
}

/// niubash#1129, decoder face: an ordinary Ctrl+D record (the
/// shape conhost queues outside VT input mode, and ConPTY
/// synthesizes for a fed 0x04 byte) decodes by key identity —
/// unchanged from upstream on a Latin layout.
#[test]
fn issue1129_ordinary_ctrl_d_record_decodes_as_ctrl_d() {
    use crossterm29::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
    use windows_sys::Win32::System::Console::{
        GetNumberOfConsoleInputEvents, ReadConsoleInputW, WriteConsoleInputW,
        ENABLE_VIRTUAL_TERMINAL_INPUT, INPUT_RECORD, INPUT_RECORD_0, KEY_EVENT, KEY_EVENT_RECORD,
        KEY_EVENT_RECORD_0, LEFT_CTRL_PRESSED,
    };

    let Some(_stdin) = ConsoleStdin::open() else {
        eprintln!("skip: no console attached");
        return;
    };
    let Some(original) = console_mode(STD_INPUT_HANDLE) else {
        eprintln!("skip: CONIN$ reports no console mode");
        return;
    };
    let stdin = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    let drain = || loop {
        let mut pending = 0u32;
        if unsafe { GetNumberOfConsoleInputEvents(stdin, &mut pending) } == 0 || pending == 0 {
            break;
        }
        let mut buffer: Vec<INPUT_RECORD> = vec![unsafe { std::mem::zeroed() }; pending as usize];
        let mut read = 0u32;
        if unsafe { ReadConsoleInputW(stdin, buffer.as_mut_ptr(), pending, &mut read) } == 0 {
            break;
        }
    };
    drain();
    set_console_mode(STD_INPUT_HANDLE, original & !ENABLE_VIRTUAL_TERMINAL_INPUT);
    let record = INPUT_RECORD {
        EventType: KEY_EVENT as u16,
        Event: INPUT_RECORD_0 {
            KeyEvent: KEY_EVENT_RECORD {
                bKeyDown: 1,
                wRepeatCount: 1,
                wVirtualKeyCode: 0x44,
                wVirtualScanCode: 0,
                uChar: KEY_EVENT_RECORD_0 { UnicodeChar: 0x04 },
                dwControlKeyState: LEFT_CTRL_PRESSED,
            },
        },
    };
    let mut written = 0u32;
    unsafe { WriteConsoleInputW(stdin, &record, 1, &mut written) };
    set_console_mode(STD_INPUT_HANDLE, original);
    let mut decoded = None;
    while decoded.is_none() {
        if !event::poll(std::time::Duration::from_millis(500)).unwrap_or(false) {
            break;
        }
        if let Ok(Event::Key(key)) = event::read() {
            if key.kind == KeyEventKind::Press {
                decoded = Some((key.code, key.modifiers));
            }
        }
    }
    drain();
    assert_eq!(decoded, Some((KeyCode::Char('d'), KeyModifiers::CONTROL)));
}

/// niubash#852 (CI-verifies, windows-only code): the std
/// handles must be restored even when the guarded operation
/// reports failure — a partially-failed console allocation
/// used to leave them swapped.
#[test]
fn issue852_preserve_std_handles_restores_on_failure() {
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_OUTPUT_HANDLE};
    let before = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    let ok = unsafe { preserve_std_handles(|| false) };
    assert!(!ok, "the guarded failure must still report false");
    assert_eq!(
        unsafe { GetStdHandle(STD_OUTPUT_HANDLE) },
        before,
        "a failed guarded call must not leave std handles swapped"
    );
}
