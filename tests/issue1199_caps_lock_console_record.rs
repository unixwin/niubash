//! niubash#1199 — a Caps Lock key record on the *real* console must not
//! kill the shell.
//!
//! The reporter (Windows 10, niubash 1.5.4) pressed Caps Lock at the
//! prompt and the process died instantly; 1.5.3 was fine. Root cause: the
//! record falls through the vendored crossterm parser to
//! `get_char_for_key`, whose first delay-loaded `user32.dll` call went
//! through a thunk whose IAT slot sits outside the registered
//! `ImgDelayDescr` range of the shipped MSVC link, so
//! `__delayLoadHelper2` computed a negative index and faulted. ConPTY
//! byte streams can never carry a Caps Lock record (there is no VT
//! encoding for it), so this test drives a real console instead: the
//! child gets `CREATE_NEW_CONSOLE`, the test attaches to that console and
//! writes genuine `KEY_EVENT_RECORD`s with `WriteConsoleInputW`, exactly
//! like the console host does for a physical key press.

#[cfg(windows)]
#[test]
fn issue1199_caps_lock_record_keeps_shell_alive() {
    use std::io::Write as _;
    use std::os::windows::process::CommandExt as _;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, HANDLE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Console::{
        AttachConsole, FreeConsole, GetConsoleScreenBufferInfo, GetConsoleWindow,
        ReadConsoleOutputCharacterW, WriteConsoleInputW, CONSOLE_SCREEN_BUFFER_INFO, COORD,
        INPUT_RECORD, INPUT_RECORD_0, KEY_EVENT, KEY_EVENT_RECORD, KEY_EVENT_RECORD_0,
    };

    fn console_device(name: &str, access: u32) -> HANDLE {
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        unsafe {
            CreateFileW(
                wide.as_ptr(),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        }
    }

    const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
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

    fn scrape(handle: HANDLE) -> String {
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = unsafe { std::mem::zeroed() };
        if unsafe { GetConsoleScreenBufferInfo(handle, &mut info) } == 0 {
            return String::new();
        }
        let cells = (info.dwSize.X as usize) * (info.dwSize.Y as usize);
        let mut buffer = vec![0u16; cells];
        let mut read = 0u32;
        let origin = COORD { X: 0, Y: 0 };
        if unsafe {
            ReadConsoleOutputCharacterW(
                handle,
                buffer.as_mut_ptr(),
                cells as u32,
                origin,
                &mut read,
            )
        } == 0
        {
            return String::new();
        }
        buffer.truncate(read as usize);
        String::from_utf16_lossy(&buffer)
    }

    // Detach from our console, attach to the child's, and put everything
    // back on drop — the rest of the suite keeps running on this process.
    struct ConsoleSwap;
    impl ConsoleSwap {
        fn attach_to(pid: u32) -> Option<Self> {
            unsafe {
                if GetConsoleWindow().is_null() {
                    return None; // test host has no console to lend
                }
                if FreeConsole() == 0 || AttachConsole(pid) == 0 {
                    let _ = AttachConsole(ATTACH_PARENT_PROCESS);
                    return None;
                }
            }
            Some(Self)
        }
    }
    impl Drop for ConsoleSwap {
        fn drop(&mut self) {
            unsafe {
                let _ = FreeConsole();
                let _ = AttachConsole(ATTACH_PARENT_PROCESS);
            }
        }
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

    let spawned = std::process::Command::new(env!("CARGO_BIN_EXE_niu"))
        .env("HOME", &root)
        .env("USERPROFILE", &root)
        .env("LOCALAPPDATA", &root)
        .env("APPDATA", &root)
        .env("NIU_LANG", "en")
        .creation_flags(CREATE_NEW_CONSOLE)
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            eprintln!("SKIP issue1199: cannot spawn niu with a new console: {error}");
            let _ = std::fs::remove_dir_all(&root);
            return;
        }
    };
    let pid = child.id();

    // Startup: banner + prompt on the child's own console.
    std::thread::sleep(Duration::from_secs(3));
    assert!(
        child.try_wait().expect("poll child").is_none(),
        "niu exited during startup"
    );

    let Some(_swap) = ConsoleSwap::attach_to(pid) else {
        eprintln!("SKIP issue1199: cannot attach to the child console");
        let _ = child.kill();
        let _ = std::fs::remove_dir_all(&root);
        return;
    };
    // CONIN$/CONOUT$ name the attached console directly. GetStdHandle
    // would be wrong here: a test process started with redirected std
    // handles keeps them across AttachConsole, so the "console" handles
    // could silently be files/pipes instead.
    let conin = console_device("CONIN$", GENERIC_READ | GENERIC_WRITE);
    let conout = console_device("CONOUT$", GENERIC_READ | GENERIC_WRITE);
    assert!(
        !conin.is_null() && conin as isize != -1 && !conout.is_null() && conout as isize != -1,
        "cannot open the child console devices"
    );
    // From here on the child must not outlive the test, even on panic.
    struct KillOnDrop<'a>(&'a mut std::process::Child);
    impl Drop for KillOnDrop<'_> {
        fn drop(&mut self) {
            if self.0.try_wait().ok().flatten().is_none() {
                let _ = self.0.kill();
            }
        }
    }
    let mut guard = KillOnDrop(&mut child);
    let child = &mut *guard.0;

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

    // Still responsive: type a command as key records and read the echo
    // back off the child's screen buffer. Records carry the same virtual
    // key codes a physical keyboard produces — a zero VK with only a
    // UnicodeChar set is not accepted as typing.
    fn type_text(records: &mut Vec<INPUT_RECORD>, text: &str, state: u32) {
        for ch in text.encode_utf16() {
            let c = char::from_u32(u32::from(ch)).unwrap_or(' ');
            let vk = match c {
                'a'..='z' | 'A'..='Z' | '0'..='9' => c.to_ascii_uppercase() as u16,
                ' ' => 0x20,
                _ => 0,
            };
            records.push(key_record(vk, 0, ch, state, true));
            records.push(key_record(vk, 0, ch, state, false));
        }
        records.push(key_record(VK_RETURN, 0x1C, b'\r' as u16, 0, true));
        records.push(key_record(VK_RETURN, 0x1C, b'\r' as u16, 0, false));
    }

    let mut records: Vec<INPUT_RECORD> = Vec::new();
    type_text(&mut records, "echo ISSUE1199ALIVE", CAPSLOCK_ON);
    write_records(conin, &records);

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut screen = String::new();
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(250));
        screen = scrape(conout);
        if screen.matches("ISSUE1199ALIVE").count() >= 2 {
            break;
        }
    }
    assert!(
        screen.matches("ISSUE1199ALIVE").count() >= 2,
        "typed command did not execute after Caps Lock; screen:\n{screen}"
    );
    let _ = std::io::stdout().flush();

    // Clean shutdown through the same console.
    let mut records: Vec<INPUT_RECORD> = Vec::new();
    type_text(&mut records, "exit", 0);
    write_records(conin, &records);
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
    drop(_swap);
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(not(windows))]
#[test]
fn issue1199_caps_lock_record_compiles_off_windows() {}
