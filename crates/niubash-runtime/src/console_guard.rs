//! Console baseline guard for the interactive REPL.
//!
//! Misbehaving child processes can leave the Windows console in a broken
//! state when they exit: Windows OpenSSH (`ssh.exe`) in particular saves the
//! console modes at startup and restores stale values on its failed-auth
//! path, which disables `ENABLE_VIRTUAL_TERMINAL_PROCESSING` /
//! `ENABLE_PROCESSED_OUTPUT` on the shared screen buffer handle. After that,
//! every escape sequence the REPL emits prints literally (`←[?25l`,
//! `♪◙`), the cursor stays hidden, and the prompt looks frozen.
//!
//! This mirrors what GNU bash does on Unix: snapshot the terminal discipline
//! at shell startup and restore it before every prompt. Here the discipline
//! is the console mode of the three standard handles:
//!
//! - stdin keeps whatever mode the shell started with (line input, echo,
//!   processed input) minus `ENABLE_VIRTUAL_TERMINAL_INPUT` (see
//!   [`prompt_input_mode`]); reedline re-enables raw mode itself on top of
//!   it for each `read_line`.
//! - stdout/stderr additionally get the VT-processing bits forced on, so a
//!   baseline captured *after* pollution is still repaired.
//!
//! The stdin mode is re-asserted twice per prompt (niubash#1129): by
//! [`restore`] at the top of the REPL loop, which hands the prompt
//! machinery (PROMPT_COMMAND, precmd hooks, PS1 command substitutions)
//! the baseline, and by [`prepare_prompt_read`] at the read boundary
//! itself, after that machinery ran — the console analog of readline's
//! `rl_prep_terminal`, which sets the terminal bits the editor needs
//! immediately before every read whatever the previous program left.
//!
//! Cursor visibility cannot be queried from the console API, so `restore`
//! always re-shows the cursor before the next prompt is drawn.

/// `ENABLE_VIRTUAL_TERMINAL_INPUT` (wincon.h), spelled locally so the
/// mode arithmetic below is platform-pure and testable everywhere.
const VIRTUAL_TERMINAL_INPUT: u32 = 0x0200;

/// niubash#1129: the console input mode niubash hands the line editor
/// (and the children of its prompt machinery), derived from `mode`:
/// every bit kept except `ENABLE_VIRTUAL_TERMINAL_INPUT`.
///
/// With that bit set the console host re-encodes every key record at
/// write time into VT byte records (`wVirtualKeyCode == 0`, the key's
/// identity reduced to its byte): Ctrl+D arrives as a lone `0x04` unit
/// with no virtual key and no control-key state (measured on Windows 10
/// 19045: `vk=0x44 uc=0x04 state=LEFT_CTRL` → `vk=0x00 uc=0x04
/// state=0`). The editor's console reader decodes keys from records,
/// not from a byte stream, so the bit is never one the editor wants —
/// and no well-behaved console child expects to inherit it either: a
/// program that reads VT input (Node's raw TTY mode, TUI toolkits) sets
/// the bit itself. A child that set it and died without restoring it
/// (an aborted agent CLI, a killed TUI), or a parent that launched niu
/// with it set, must not leave Ctrl+D dead at the prompt.
pub fn prompt_input_mode(mode: u32) -> u32 {
    mode & !VIRTUAL_TERMINAL_INPUT
}

/// Snapshot of the console modes niubash owns between interactive commands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ConsoleBaseline {
    stdin_mode: Option<u32>,
    stdout_mode: Option<u32>,
    stderr_mode: Option<u32>,
}

/// Capture the console baseline for the current process. Captured once at
/// REPL startup; call [`restore`] before every prompt redraw.
pub fn capture() -> ConsoleBaseline {
    platform::capture()
}

/// Prefer UTF-8 for Windows console I/O so native child tools render Unicode
/// filenames consistently. This is best-effort and a no-op off Windows.
pub fn prefer_utf8_code_page() {
    platform::prefer_utf8_code_page();
}

/// Force-enable ANSI VT processing on the stdout/stderr console handles.
/// Legacy conhost — the default terminal on Windows 10 — starts new
/// processes without `ENABLE_VIRTUAL_TERMINAL_PROCESSING`, so every escape
/// sequence prints literally until something opts in. Call once at startup
/// so early output like the setup wizard logo renders correctly; handles
/// that are not consoles are skipped.
pub fn enable_vt_output() {
    platform::enable_vt_output();
}

/// Restore the baseline console modes and re-show the cursor. Safe to call
/// when handles are redirected (non-console handles are skipped).
pub fn restore(baseline: &ConsoleBaseline) {
    platform::restore(baseline);
}

/// niubash#1129: re-assert the baseline stdin console mode at the read
/// boundary — call immediately before the line editor reads (and before
/// typeahead is reinjected, see below), after every piece of prompt
/// machinery for this prompt has run.
///
/// [`restore`] runs at the top of the REPL loop, which is BEFORE
/// PROMPT_COMMAND, the precmd hooks, PS1 command substitutions and the
/// readline startup hooks: a child any of those spawn that leaves the
/// console in `ENABLE_VIRTUAL_TERMINAL_INPUT` mode used to hand the
/// editor a read in which Ctrl+D (and every other control chord) was
/// re-encoded into a virtual-key-less byte record and silently dropped
/// — Ctrl+D "did nothing" at an empty prompt while plain typing still
/// worked. A classic console keeps Enter's virtual key; under ConPTY
/// Enter is re-encoded too, so a typed line was displayed but never ran
/// (the face the #1129 ConPTY harness reproduced). This is readline's
/// `rl_prep_terminal` placement:
/// the editor's own discipline is established right before the read,
/// whatever ran in between.
///
/// Ordering note: the console host translates records when they are
/// WRITTEN into the input buffer, so the mode must be sane before the
/// typeahead guard writes its saved records back — reinjected under VT
/// input mode they would come back re-encoded.
///
/// Only the stdin mode is touched (the output modes stay as [`restore`]
/// left them) and the cursor is not re-shown; a no-op when stdin was not
/// a console at capture time and off Windows.
pub fn prepare_prompt_read(baseline: &ConsoleBaseline) {
    platform::prepare_prompt_read(baseline);
}

/// niubash#1214: post-read boundary (`rl_deprep_terminal` analog) — re-assert
/// the sanitized canonical stdin mode immediately after the line editor's
/// `read_line` returns and before a foreground command or widget runs.
/// Guarantees `ENABLE_PROCESSED_INPUT | ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT`
/// are set and `ENABLE_VIRTUAL_TERMINAL_INPUT` is cleared even if the editor
/// exited early or left raw bits behind. No-op when stdin was not a console at
/// capture time and off Windows.
pub fn prepare_foreground_command(baseline: &ConsoleBaseline) {
    platform::prepare_foreground_command(baseline);
}

/// niubash#379, host level: a console-less invoker (agent/CI/git hook that
/// spawns `niu -c` plainly, without the `bash.exe` forwarder's
/// CREATE_NO_WINDOW/DETACHED_PROCESS) makes Windows auto-allocate a
/// *visible* console window for this console-subsystem binary before main()
/// runs. Releasing that console kills the window within milliseconds
/// instead of letting it outlive the whole command.
///
/// Safety rails, all required: `GetConsoleProcessList` must report this
/// process as the console's sole attachment (an inherited console — a real
/// terminal — has other processes on it and is never ours to free), and
/// `GetConsoleWindow()` must report a VISIBLE window — a *hidden* console
/// (CREATE_NO_WINDOW from the `bash.exe` forwarder, or ConPTY) is kept
/// alive so grandchildren inherit it for free instead of paying ~22 ms
/// per child spawn. ConPTY is the subtle rail: on current Windows a
/// pseudoconsole DOES own a window handle — it belongs to the headless
/// console host and is never shown — so a non-NULL window alone does not
/// discriminate; a lone ConPTY client (the journey/asset-timing gates'
/// `niu setup`, `niu --rcfile <rc> -i` PtyProcess spawns) is process-list
/// 1 with a non-NULL *invisible* window, and freeing it kills the pty's
/// only client and ends the session outputless (niubash#455, release run
/// 39363549422 J7 + every per-asset fp/rr phase). `IsWindowVisible` is the
/// discriminator that matches the harm: only a console that can paint a
/// window on the user's desktop is ours to release.
/// The CALLER decides whether the invocation might be
/// interactive before releasing: Windows binds the auto-allocated
/// console's handles onto the standard streams, so an is_terminal() check
/// cannot tell an agent's auto console from a user's freshly opened one.
///
/// Trade-off noted: `niu script.sh`-style non-interactive launches that
/// arrive with their own fresh console (file-association/double-click
/// spawns) lose the window — the script's output has nowhere to display.
/// Shipped shortcuts launch `wt -p` without args (interactive), so the
/// packaged faces never hit this; a user wanting a scripted window uses
/// `start cmd /k niu script.sh`.
pub fn release_orphan_console() {
    platform::release_orphan_console();
}

/// niubash#451, child level: when niu itself is attached to no console
/// (agent/CI spawn — e.g. a forwarder that launched us DETACHED, or after
/// `release_orphan_console` fired), a plainly spawned console-subsystem
/// child makes Windows allocate a *visible* console window for it.
/// CREATE_NO_WINDOW gives the child a hidden console with full console-API
/// access; under a real console or ConPTY (`GetConsoleCP()!=0`) this is a
/// no-op and children inherit the real console as before.
pub fn suppress_orphan_console(command: &mut std::process::Command) {
    platform::suppress_orphan_console(command);
}

/// `Command::new` + `suppress_orphan_console` — the form spawn sites use
/// when the Command is built inline for a fluent `.output()`/`.status()`.
pub fn suppressed_command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    let mut command = std::process::Command::new(program);
    platform::suppress_orphan_console(&mut command);
    command
}

/// niubash#462: claim the first child's hidden `CREATE_NO_WINDOW` console for
/// the host session so subsequent external spawns inherit it for free instead
/// of paying ~22 ms per child spawn.
pub fn adopt_orphan_console(child_pid: u32) {
    platform::adopt_orphan_console(child_pid);
}

#[cfg(windows)]
mod platform {
    use std::io::IsTerminal;

    use super::ConsoleBaseline;
    use windows_sys::Win32::Foundation::{GetLastError, SetLastError, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::GetFileType;
    use windows_sys::Win32::System::Console::{
        AttachConsole, FreeConsole, GetConsoleCP, GetConsoleMode, GetConsoleProcessList,
        GetConsoleWindow, GetStdHandle, SetConsoleCP, SetConsoleMode, SetConsoleOutputCP,
        SetStdHandle, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT,
        ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
        ENABLE_WRAP_AT_EOL_OUTPUT, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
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
            nLength: std::mem::size_of::<windows_sys::Win32::Security::SECURITY_ATTRIBUTES>()
                as u32,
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
                    let keep_waiting = (err == ERROR_INVALID_HANDLE
                        && elapsed < invalid_handle_limit)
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
        mode | ENABLE_PROCESSED_OUTPUT
            | ENABLE_WRAP_AT_EOL_OUTPUT
            | ENABLE_VIRTUAL_TERMINAL_PROCESSING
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

    #[cfg(test)]
    mod tests {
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
                super::super::prompt_input_mode(original),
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
            let raw_mode = (original
                & !(ENABLE_PROCESSED_INPUT | ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT))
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
            assert_eq!(captured, polluted & !ENABLE_VIRTUAL_TERMINAL_INPUT);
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
                GetNumberOfConsoleInputEvents, ReadConsoleInputW, WriteConsoleInputW,
                ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT,
                ENABLE_VIRTUAL_TERMINAL_INPUT, INPUT_RECORD, INPUT_RECORD_0, KEY_EVENT,
                KEY_EVENT_RECORD, KEY_EVENT_RECORD_0, LEFT_CTRL_PRESSED,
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
                if unsafe { GetNumberOfConsoleInputEvents(stdin, &mut pending) } == 0
                    || pending == 0
                {
                    break;
                }
                let mut buffer: Vec<INPUT_RECORD> =
                    vec![unsafe { std::mem::zeroed() }; pending as usize];
                let mut read = 0u32;
                if unsafe { ReadConsoleInputW(stdin, buffer.as_mut_ptr(), pending, &mut read) } == 0
                {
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
                ENABLE_VIRTUAL_TERMINAL_INPUT, INPUT_RECORD, INPUT_RECORD_0, KEY_EVENT,
                KEY_EVENT_RECORD, KEY_EVENT_RECORD_0, LEFT_CTRL_PRESSED,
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
                if unsafe { GetNumberOfConsoleInputEvents(stdin, &mut pending) } == 0
                    || pending == 0
                {
                    break;
                }
                let mut buffer: Vec<INPUT_RECORD> =
                    vec![unsafe { std::mem::zeroed() }; pending as usize];
                let mut read = 0u32;
                if unsafe { ReadConsoleInputW(stdin, buffer.as_mut_ptr(), pending, &mut read) } == 0
                {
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
    }
}

#[cfg(not(windows))]
mod platform {
    use super::ConsoleBaseline;

    // On Unix the terminal discipline lives in termios; reedline/crossterm
    // already bracket each read with raw-mode save/restore, and child
    // processes are expected to leave the tty alone. Keep this a no-op until
    // there is evidence of the same pollution class on Unix.
    pub fn capture() -> ConsoleBaseline {
        ConsoleBaseline::default()
    }

    pub fn prefer_utf8_code_page() {}

    pub fn enable_vt_output() {}

    pub fn release_orphan_console() {}

    pub fn suppress_orphan_console(_command: &mut std::process::Command) {}

    pub fn adopt_orphan_console(_child_pid: u32) {}

    pub fn restore(_baseline: &ConsoleBaseline) {}

    pub fn prepare_prompt_read(_baseline: &ConsoleBaseline) {}

    pub fn prepare_foreground_command(_baseline: &ConsoleBaseline) {}
}

#[cfg(not(windows))]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_and_restore_is_safe_and_idempotent() {
        let baseline = capture();
        enable_vt_output();
        restore(&baseline);
        restore(&baseline);
        prepare_prompt_read(&baseline);
        prepare_foreground_command(&baseline);
    }
}

#[cfg(test)]
mod prompt_input_mode_tests {
    use super::prompt_input_mode;

    /// niubash#1129: the prompt-time stdin mode strips exactly the VT
    /// input bit — the cooked bits a child inherits between commands,
    /// quick-edit/insert/extended flags and window/mouse input all
    /// survive untouched.
    #[test]
    fn issue1129_prompt_input_mode_strips_only_vt_input() {
        // conhost's default input mode, and the same with VT input on.
        assert_eq!(prompt_input_mode(0x01f7), 0x01f7);
        assert_eq!(prompt_input_mode(0x01f7 | 0x0200), 0x01f7);
        // The raw + VT mode a Node/TUI child leaves behind (measured:
        // 0x03f0) keeps its raw bits; only VT input goes.
        assert_eq!(prompt_input_mode(0x03f0), 0x01f0);
        assert_eq!(prompt_input_mode(0), 0);
        assert_eq!(prompt_input_mode(u32::MAX), !0x0200_u32);
    }
}
