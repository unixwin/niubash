use std::io::IsTerminal;

use super::ConsoleBaseline;
use windows_sys::Win32::Foundation::{GetLastError, SetLastError, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::GetFileType;
use windows_sys::Win32::System::Console::{
    AttachConsole, FreeConsole, GetConsoleCP, GetConsoleMode, GetConsoleProcessList,
    GetConsoleWindow, GetStdHandle, SetConsoleCP, SetConsoleMode, SetConsoleOutputCP, SetStdHandle,
    ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT, ENABLE_PROCESSED_OUTPUT,
    ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING, ENABLE_WRAP_AT_EOL_OUTPUT,
    STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::Threading::SwitchToThread;
use windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible;

const UTF8_CODE_PAGE: u32 = 65001;

pub fn capture() -> ConsoleBaseline {
    ConsoleBaseline {
        // niubash#1129: sanitized like the output modes below, so a
        // baseline captured under a parent that left VT input on
        // still heals instead of re-polluting every prompt.
        // `ensure_input_bits` is a superset of `prompt_input_mode`
        // (it clears VT input and also forces the cooked bits), so
        // the read-boundary `prepare_prompt_read` re-asserts the
        // whole sanitized baseline, not just the VT bit.
        stdin_mode: console_mode(STD_INPUT_HANDLE).map(ensure_input_bits),
        stdout_mode: console_mode(STD_OUTPUT_HANDLE).map(ensure_vt_bits),
        stderr_mode: console_mode(STD_ERROR_HANDLE).map(ensure_vt_bits),
    }
}

pub fn prefer_utf8_code_page() {
    unsafe {
        let _ = SetConsoleCP(UTF8_CODE_PAGE);
        let _ = SetConsoleOutputCP(UTF8_CODE_PAGE);
    }
}

pub fn enable_vt_output() {
    for handle_id in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        if let Some(mode) = console_mode(handle_id) {
            set_console_mode(handle_id, ensure_vt_bits(mode));
        }
    }
}

pub fn release_orphan_console() {
    // GetConsoleCP()!=0 says a console is attached. The window rail is
    // VISIBILITY, not presence: a ConPTY pseudoconsole owns a NON-NULL
    // but invisible window (its headless host's), so non-NULL alone
    // would free the pty's only client and kill the session
    // (niubash#455). CREATE_NO_WINDOW consoles report no/hidden window
    // and stay kept either way.
    if unsafe { GetConsoleCP() } == 0 {
        return;
    }
    let mut pids = [0u32; 64];
    // The call reports the full attachment count even when the buffer
    // is short, so ==1 means "allocated for this process alone".
    // niubash#352: this rail runs before the window rail. All rails
    // must hold, so the order changes no outcome — but a console
    // inherited from a terminal (the common launch) fails here, before
    // `IsWindowVisible` would load user32.dll, which `niu` delay-loads
    // (build.rs DELAY_LOADED_DLLS) so that one-shot runs never pay for
    // it.
    if unsafe { GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32) } != 1 {
        return;
    }
    let window = unsafe { GetConsoleWindow() };
    if window.is_null() || unsafe { IsWindowVisible(window) } == 0 {
        return;
    }
    unsafe {
        FreeConsole();
        repair_dead_std_handles();
    }
}

/// niubash#455: a plainly spawned `niu -c`/`niu script` gets both its
/// orphan console AND its std handles from Windows — `FreeConsole`
/// destroys the console but leaves the three std slots pointing at it,
/// so every later external spawn inherits invalid handles: the engine's
/// stdio plan fails its handle dup ("Bad file descriptor", rc 126) and
/// a child that does run sees dead console I/O (blank render, dead
/// input — the exact #455 handoff failure). Re-point each dead slot at
/// an inheritable NUL handle: children spawn with valid stdio, reads
/// get EOF, writes are discarded — the same headless posture a
/// DETACHED invoker hands us via pipes.
unsafe fn repair_dead_std_handles() {
    for id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        let h = unsafe { GetStdHandle(id) };
        let dead = if h.is_null() || h == INVALID_HANDLE_VALUE {
            true
        } else {
            // A freed console's handles report either a lookup failure
            // or FILE_TYPE_CHAR; only real file/pipe handles survive.
            unsafe { SetLastError(0) };
            let t = unsafe { GetFileType(h) };
            t == 0 || t == windows_sys::Win32::Storage::FileSystem::FILE_TYPE_CHAR
        };
        if dead {
            if let Some(nul) = open_nul_handle() {
                unsafe { SetStdHandle(id, nul) };
            }
        }
    }
}

/// An inheritable `NUL` device handle. Leaked into the process's std
/// slot — like every std handle it lives for the process lifetime.
fn open_nul_handle() -> Option<windows_sys::Win32::Foundation::HANDLE> {
    use windows_sys::Win32::Foundation::GENERIC_READ;
    use windows_sys::Win32::Foundation::GENERIC_WRITE;
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    let sa = windows_sys::Win32::Security::SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<windows_sys::Win32::Security::SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: 1,
    };
    let name: Vec<u16> = "NUL".encode_utf16().chain(std::iter::once(0)).collect();
    let h = unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            &sa,
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if h.is_null() || h == INVALID_HANDLE_VALUE {
        None
    } else {
        Some(h)
    }
}

pub fn suppress_orphan_console(command: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    // CREATE_NO_WINDOW = 0x08000000 (WinBase.h). GetConsoleWindow() is
    // not the gate: under ConPTY it reports a NON-NULL handle (the
    // headless host's invisible PseudoConsoleWindow) while a console
    // is very much attached — GetConsoleCP()==0 means truly detached.
    if unsafe { GetConsoleCP() } == 0 && !try_alloc_hidden_console() {
        command.creation_flags(0x0800_0000);
    }
}

unsafe fn preserve_std_handles<F: FnOnce() -> bool>(f: F) -> bool {
    unsafe fn live_std_handle(id: u32) -> Option<*mut core::ffi::c_void> {
        let h = unsafe { GetStdHandle(id) };
        if h.is_null() || h == INVALID_HANDLE_VALUE {
            return None;
        }
        unsafe {
            SetLastError(0);
            if GetFileType(h) == 0 && GetLastError() != 0 {
                return None;
            }
        }
        Some(h)
    }

    let stdin = live_std_handle(STD_INPUT_HANDLE);
    let stdout = live_std_handle(STD_OUTPUT_HANDLE);
    let stderr = live_std_handle(STD_ERROR_HANDLE);
    let ok = f();
    // niubash#852: restore on partial failure too, not only on
    // success — a half-failed AllocConsoleWithOptions may already
    // have swapped some std handles, and leaving the swap in
    // place hands broken handles to every later adopt/spawn path.
    // Restoring unconditionally is safe: on full success the
    // handles are put back exactly as before, and when `f` never
    // touched them the restore is a no-op rewrite of the same
    // values.
    if let Some(h) = stdin {
        let _ = SetStdHandle(STD_INPUT_HANDLE, h);
    }
    if let Some(h) = stdout {
        let _ = SetStdHandle(STD_OUTPUT_HANDLE, h);
    }
    if let Some(h) = stderr {
        let _ = SetStdHandle(STD_ERROR_HANDLE, h);
    }
    ok
}

fn try_alloc_hidden_console() -> bool {
    #[repr(C)]
    struct AllocConsoleOptions {
        mode: i32,
        use_show_window: i32,
        show_window: u16,
    }
    type AllocConsoleWithOptionsFn =
        unsafe extern "system" fn(*const AllocConsoleOptions, *mut i32) -> i32;
    const ALLOC_CONSOLE_MODE_NO_WINDOW: i32 = 2;

    extern "system" {
        fn GetModuleHandleA(module_name: *const u8) -> *mut core::ffi::c_void;
        fn GetProcAddress(
            module: *mut core::ffi::c_void,
            proc_name: *const u8,
        ) -> *mut core::ffi::c_void;
    }

    unsafe {
        let module = GetModuleHandleA(c"kernelbase.dll".as_ptr().cast());
        if module.is_null() {
            return false;
        }
        let proc = GetProcAddress(module, c"AllocConsoleWithOptions".as_ptr().cast());
        if proc.is_null() {
            return false;
        }
        let func: AllocConsoleWithOptionsFn = core::mem::transmute(proc);
        preserve_std_handles(|| {
            let options = AllocConsoleOptions {
                mode: ALLOC_CONSOLE_MODE_NO_WINDOW,
                use_show_window: 0,
                show_window: 0,
            };
            let mut result = 0i32;
            let attached = func(&options, &mut result) >= 0 && GetConsoleCP() != 0;
            if attached {
                let _ = windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 0);
            }
            attached
        })
    }
}

pub fn adopt_orphan_console(child_pid: u32) {
    unsafe {
        if GetConsoleCP() != 0 {
            return;
        }
        const ERROR_INVALID_HANDLE: u32 = 6;
        const ERROR_GEN_FAILURE: u32 = 31;
        preserve_std_handles(|| {
            let start = std::time::Instant::now();
            let spin_limit = std::time::Duration::from_millis(30);
            let gen_failure_limit = std::time::Duration::from_millis(250);
            let invalid_handle_limit = std::time::Duration::from_millis(500);
            loop {
                if AttachConsole(child_pid) != 0 {
                    let _ = windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 0);
                    return true;
                }
                let err = GetLastError();
                let elapsed = start.elapsed();
                let keep_waiting = (err == ERROR_INVALID_HANDLE && elapsed < invalid_handle_limit)
                    || (err == ERROR_GEN_FAILURE && elapsed < gen_failure_limit);
                if !keep_waiting {
                    return false;
                }
                if elapsed < spin_limit {
                    if SwitchToThread() == 0 {
                        std::thread::yield_now();
                    }
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
        });
    }
}

pub fn restore(baseline: &ConsoleBaseline) {
    if let Some(mode) = baseline.stdin_mode {
        set_console_mode(STD_INPUT_HANDLE, ensure_input_bits(mode));
    }
    if let Some(mode) = baseline.stdout_mode {
        set_console_mode(STD_OUTPUT_HANDLE, ensure_vt_bits(mode));
    }
    if let Some(mode) = baseline.stderr_mode {
        set_console_mode(STD_ERROR_HANDLE, ensure_vt_bits(mode));
    }

    // Cursor commands are ANSI output; only emit them into a real
    // terminal so redirected stdout never receives escape bytes.
    if std::io::stdout().is_terminal() {
        let _ = crossterm::execute!(std::io::stdout(), crossterm::cursor::Show);
    }
}

/// Input modes niubash and its children rely on between interactive reads.
/// Forced in addition to whatever the snapshot saw so a baseline taken
/// after a parent TUI or child process polluted the console input mode
/// still heals (niubash#1129): `ENABLE_PROCESSED_INPUT`,
/// `ENABLE_LINE_INPUT`, and `ENABLE_ECHO_INPUT` are forced on, while
/// `ENABLE_VIRTUAL_TERMINAL_INPUT` is cleared (`crossterm::terminal`
/// `enable_raw_mode` only strips `LINE | ECHO | PROCESSED`, so a stale
/// `VT_INPUT` bit otherwise survives into `ReadConsoleInputW` and breaks
/// key translation).
fn ensure_input_bits(mode: u32) -> u32 {
    (mode | ENABLE_PROCESSED_INPUT | ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT)
        & !ENABLE_VIRTUAL_TERMINAL_INPUT
}

/// niubash#1129, read-boundary face: re-assert the (already sanitized)
/// stdin baseline immediately before the editor reads, after every
/// piece of prompt machinery for this prompt ran. `ensure_input_bits`
/// is idempotent and the baseline was captured through it, so
/// replaying the baseline is exactly `restore`'s stdin treatment.
pub fn prepare_prompt_read(baseline: &ConsoleBaseline) {
    if let Some(mode) = baseline.stdin_mode {
        set_console_mode(STD_INPUT_HANDLE, ensure_input_bits(mode));
    }
}

/// niubash#1214: post-read boundary re-asserting canonical cooked stdin
/// (`ENABLE_PROCESSED_INPUT | ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT`,
/// without `ENABLE_VIRTUAL_TERMINAL_INPUT`) before foreground execution.
pub fn prepare_foreground_command(baseline: &ConsoleBaseline) {
    if let Some(mode) = baseline.stdin_mode {
        set_console_mode(STD_INPUT_HANDLE, ensure_input_bits(mode));
    }
}

/// Output modes niubash relies on. Forced in addition to whatever the
/// snapshot saw so a baseline taken after pollution still heals.
fn ensure_vt_bits(mode: u32) -> u32 {
    mode | ENABLE_PROCESSED_OUTPUT | ENABLE_WRAP_AT_EOL_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING
}

fn console_mode(handle_id: u32) -> Option<u32> {
    unsafe {
        let handle = GetStdHandle(handle_id);
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut mode = 0;
        if GetConsoleMode(handle, &mut mode) != 0 {
            Some(mode)
        } else {
            None
        }
    }
}

fn set_console_mode(handle_id: u32, mode: u32) {
    unsafe {
        let handle = GetStdHandle(handle_id);
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return;
        }
        SetConsoleMode(handle, mode);
    }
}
