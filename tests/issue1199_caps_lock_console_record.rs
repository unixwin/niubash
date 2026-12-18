//! niubash#1199 — a Caps Lock key record on the *real* console must not
//! kill the shell.
//!
//! The reporter (Windows 10, niubash 1.5.4) pressed Caps Lock at the
//! prompt and the process died instantly; 1.5.3 was fine. Root cause: the
//! record falls through the vendored crossterm parser to
//! `get_char_for_key`, whose first delay-loaded `user32.dll` call went
//! through a thunk whose IAT slot sits outside the registered
//! `ImgDelayDescr` range of the shipped MSVC link, so
//! `__delayLoadHelper2` computed a negative index and faulted.
//!
//! ConPTY byte streams can never carry a Caps Lock record (there is no
//! VT encoding for it), so this test drives a real console instead: the
//! child inherits the test process's console — the same arrangement as a
//! user at a physical keyboard — and the test writes genuine
//! `KEY_EVENT_RECORD`s into that console's input with
//! `WriteConsoleInputW`. Hosts without a console skip.

#[cfg(windows)]
#[test]
fn issue1199_caps_lock_record_keeps_shell_alive() {
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, HANDLE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, GetFileType, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Console::{
        GetConsoleWindow, GetStdHandle, WriteConsoleInputW, INPUT_RECORD, INPUT_RECORD_0,
        KEY_EVENT, KEY_EVENT_RECORD, KEY_EVENT_RECORD_0,
    };

    const VK_CAPITAL: u16 = 0x14;
    const VK_RETURN: u16 = 0x0D;
    const CAPSLOCK_ON: u32 = 0x0080;

    fn key_record(vk: u16, scan: u16, ch: u16, state: u32, down: bool) -> INPUT_RECORD {
        let mut record: INPUT_RECORD = unsafe { std::mem::zeroed() };
        record.EventType = KEY_EVENT as u16;
        record.Event = INPUT_RECORD_0 {
            KeyEvent: KEY_EVENT_RECORD {
                bKeyDown: i32::from(down),
                wRepeatCount: 1,
                wVirtualKeyCode: vk,
                wVirtualScanCode: scan,
                uChar: KEY_EVENT_RECORD_0 { UnicodeChar: ch },
                dwControlKeyState: state,
            },
        };
        record
    }

    fn write_records(handle: HANDLE, records: &[INPUT_RECORD]) {
        let mut written = 0u32;
        let ok = unsafe {
            WriteConsoleInputW(handle, records.as_ptr(), records.len() as u32, &mut written)
        };
        assert!(ok != 0 && written as usize == records.len());
    }

    fn console_device(name: &str) -> HANDLE {
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        }
    }

    // Type text the way a physical keyboard reports it: real virtual-key
    // codes alongside the translated characters. The Enter goes in a
    // separate write afterwards — batched into the same burst as the
    // text, the editor's paste/typeahead detection treats the whole
    // thing as a paste and the Enter inserts instead of submitting.
    fn type_text(records: &mut Vec<INPUT_RECORD>, text: &str, state: u32) {
        for ch in text.encode_utf16() {
            let c = char::from_u32(u32::from(ch)).unwrap_or(' ');
            let vk = match c {
                'a'..='z' | 'A'..='Z' | '0'..='9' => c.to_ascii_uppercase() as u16,
                ' ' => 0x20,
                '>' | '.' => 0xBE,
                _ => 0,
            };
            records.push(key_record(vk, 0, ch, state, true));
            records.push(key_record(vk, 0, ch, state, false));
        }
    }

    fn press_enter() -> Vec<INPUT_RECORD> {
        vec![
            key_record(VK_RETURN, 0x1C, b'\r' as u16, 0, true),
            key_record(VK_RETURN, 0x1C, b'\r' as u16, 0, false),
        ]
    }

    // niu chooses interactive vs script mode from the standard handle
    // types: any redirected handle (pipe or file — CI runners, nextest)
    // means script mode, where records written to the console input are
    // never read. Skip in that case instead of failing spuriously.
    const FILE_TYPE_CHAR: u32 = 0x0002;
    // STD_INPUT_HANDLE / STD_OUTPUT_HANDLE / STD_ERROR_HANDLE (-10/-11/-12).
    let redirected = [0xFFFF_FFF6u32, 0xFFFF_FFF5, 0xFFFF_FFF4]
        .iter()
        .any(|&which| unsafe { GetFileType(GetStdHandle(which)) != FILE_TYPE_CHAR });
    if redirected {
        eprintln!("SKIP issue1199: a standard handle is redirected (script mode)");
        return;
    }
    if unsafe { GetConsoleWindow() }.is_null() {
        eprintln!("SKIP issue1199: test host has no console");
        return;
    }
    let conin = console_device("CONIN$");
    if conin.is_null() || conin as isize == -1 {
        eprintln!("SKIP issue1199: cannot open console input");
        return;
    }

    let root = std::env::temp_dir().join(format!(
        "niu-issue1199-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).expect("create sandbox home");
    std::fs::write(root.join(".niubashrc"), "PS1='N1199> '\n").expect("write rc");

    // No CREATE_NEW_CONSOLE: the child shares this console, exactly like
    // a shell started from an existing terminal window.
    let mut child = match std::process::Command::new(env!("CARGO_BIN_EXE_niu"))
        .env("HOME", &root)
        .env("USERPROFILE", &root)
        .env("LOCALAPPDATA", &root)
        .env("APPDATA", &root)
        .env("NIU_LANG", "en")
        .current_dir(&root)
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            eprintln!("SKIP issue1199: cannot spawn niu: {error}");
            let _ = std::fs::remove_dir_all(&root);
            return;
        }
    };
    struct KillOnDrop<'a>(&'a mut std::process::Child);
    impl Drop for KillOnDrop<'_> {
        fn drop(&mut self) {
            if self.0.try_wait().ok().flatten().is_none() {
                let _ = self.0.kill();
            }
        }
    }
    let _guard = KillOnDrop(&mut child);
    let child = &mut *_guard.0;

    // Startup: banner + prompt on the shared console.
    std::thread::sleep(Duration::from_secs(3));
    assert!(
        child.try_wait().expect("poll child").is_none(),
        "niu exited during startup"
    );

    // The reporter's key press: Caps Lock down+up, console state carrying
    // CAPSLOCK_ON, no character — the record that falls through the
    // parser to get_char_for_key.
    write_records(
        conin,
        &[
            key_record(VK_CAPITAL, 0x3A, 0, CAPSLOCK_ON, true),
            key_record(VK_CAPITAL, 0x3A, 0, CAPSLOCK_ON, false),
        ],
    );
    std::thread::sleep(Duration::from_millis(1500));
    assert!(
        child.try_wait().expect("poll child").is_none(),
        "niu died after a Caps Lock record (niubash#1199 regression)"
    );

    // Still responsive: type a command that leaves a file behind — the
    // marker appearing on disk is unambiguous proof the line executed,
    // with no dependence on screen-buffer scraping.
    let marker = root.join("issue1199marker");
    let mut records: Vec<INPUT_RECORD> = Vec::new();
    type_text(
        &mut records,
        "echo ISSUE1199ALIVE>issue1199marker",
        CAPSLOCK_ON,
    );
    write_records(conin, &records);
    std::thread::sleep(Duration::from_millis(400));
    write_records(conin, &press_enter());

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut executed = false;
    while Instant::now() < deadline {
        if std::fs::read_to_string(&marker).is_ok_and(|text| text.contains("ISSUE1199ALIVE")) {
            executed = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(
        executed,
        "typed command did not execute after Caps Lock (no marker file)"
    );

    // Clean shutdown through the same console.
    let mut records: Vec<INPUT_RECORD> = Vec::new();
    type_text(&mut records, "exit", 0);
    write_records(conin, &records);
    std::thread::sleep(Duration::from_millis(400));
    write_records(conin, &press_enter());
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(status) = child.try_wait().expect("poll child") {
            break Some(status);
        }
        if Instant::now() >= deadline {
            break None;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(
        status.is_some_and(|status| status.success()),
        "niu did not exit cleanly after `exit`: {status:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(not(windows))]
#[test]
fn issue1199_caps_lock_record_compiles_off_windows() {}
