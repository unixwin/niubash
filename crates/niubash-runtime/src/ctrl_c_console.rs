/// niubash#971: what a console control event asks the host to do.
/// Pure over the event code so the table is testable off Windows; the
/// Windows handler passes the raw `ctrl_type` through, and the codes
/// are the Win32 values (windows_sys names them the same).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConsoleControlAction {
    /// Keep the current behavior: Ctrl+C keeps its handler path, and
    /// Ctrl+Break / unknown events pass through to the default handler.
    KeepGoing,
    /// A console close/logoff/shutdown event: end the session through
    /// the session-end funnel (GNU's SIGHUP shape).
    RequestSessionEnd,
}

// On non-Windows the only consumer is this module's unit tests (the
// handler itself is Windows-only); keep the cross-check
// `-D warnings` line green there.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn classify_console_control_event(ctrl_type: u32) -> ConsoleControlAction {
    match ctrl_type {
        CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT => {
            ConsoleControlAction::RequestSessionEnd
        }
        _ => ConsoleControlAction::KeepGoing,
    }
}

/// niubash#971: the console-close request + completion state, shared
/// between the console handler thread and the REPL main thread. The
/// handler only ever sets the request and waits for completion; the
/// main thread only ever reads the request and signals completion
/// after the session-end flush — no lock is taken on the hot path,
/// and the completion wait is bounded (see [`CLOSE_FLUSH_WAIT_MS`]).
pub(crate) struct ConsoleCloseState {
    requested: AtomicBool,
    done: Mutex<bool>,
    done_cv: Condvar,
}

impl ConsoleCloseState {
    pub(crate) const fn new() -> Self {
        Self {
            requested: AtomicBool::new(false),
            done: Mutex::new(false),
            done_cv: Condvar::new(),
        }
    }

    /// Mark a close requested; returns true only on the first call,
    /// so a second event (close followed by logoff) never re-injects
    /// a wake record or a second mailbox note.
    #[cfg(any(windows, test))]
    pub(crate) fn request(&self) -> bool {
        !self.requested.swap(true, Ordering::SeqCst)
    }

    pub(crate) fn is_requested(&self) -> bool {
        self.requested.load(Ordering::SeqCst)
    }

    /// Signal that the session-end flush landed.
    pub(crate) fn notify_done(&self) {
        let mut done = self.done.lock().unwrap_or_else(|e| e.into_inner());
        *done = true;
        self.done_cv.notify_all();
    }

    /// Wait up to `timeout` for the flush-done signal.
    #[cfg(any(windows, test))]
    pub(crate) fn wait_done(&self, timeout: std::time::Duration) -> bool {
        let done = self.done.lock().unwrap_or_else(|e| e.into_inner());
        if *done {
            return true;
        }
        let (done, _) = self
            .done_cv
            .wait_timeout(done, timeout)
            .unwrap_or_else(|e| e.into_inner());
        *done
    }
}

/// The process-wide close state (niubash#971).
static CONSOLE_CLOSE: ConsoleCloseState = ConsoleCloseState::new();

/// Whether the REPL main thread is blocked in `read_line` (niubash#971).
/// The handler injects its wake record only while this is set: during
/// foreground execution the console input queue belongs to the command,
/// and an injected record would either be consumed as the command's
/// input or mistaken by the ForegroundWatch for a skipped delivery
/// (#669/#724).
static AT_PROMPT: AtomicBool = AtomicBool::new(false);

/// niubash#971: has a console close/logoff/shutdown event requested the
/// session end? Read by the REPL loop (top + after every read) on all
/// platforms; only ever set on Windows.
pub(crate) fn console_close_requested() -> bool {
    CONSOLE_CLOSE.is_requested()
}

/// niubash#971: the session-end flush landed (called by the REPL close
/// path after the flush, before parking for the system termination).
pub(crate) fn notify_console_close_flush_done() {
    CONSOLE_CLOSE.notify_done();
}

/// niubash#971: record whether the REPL is blocked in `read_line`.
/// Set immediately before the read, cleared immediately after it
/// returns — the handler's wake-record gate.
pub(crate) fn set_prompt_read_active(active: bool) {
    #[cfg(windows)]
    if active {
        CTRL_C_RECEIVED.store(false, Ordering::SeqCst);
    }
    AT_PROMPT.store(active, Ordering::SeqCst);
}

/// How long the close handler waits for the main thread's session-end
/// flush before falling back to a handler-thread flush (niubash#971).
/// The system gives a close handler on the order of 5s before
/// terminating the process, so the bound stays inside that window.
#[cfg(windows)]
const CLOSE_FLUSH_WAIT_MS: u64 = 4_000;

/// niubash#971: the session-end flush handle the console-close path
/// falls back to when the main thread never reaches the session-end
/// funnel. Registered once at interactive entry (run_repl), after the
/// history provider is installed.
#[cfg(windows)]
static CLOSE_FLUSH_HANDLE: Mutex<Option<Arc<crate::history::SessionEndFlushHandle>>> =
    Mutex::new(None);

/// niubash#971: register the session-end flush handle (see
/// [`CLOSE_FLUSH_HANDLE`]).
#[cfg(windows)]
pub(crate) fn register_console_close_flush(handle: Arc<crate::history::SessionEndFlushHandle>) {
    if let Ok(mut slot) = CLOSE_FLUSH_HANDLE.lock() {
        *slot = Some(handle);
    }
}

/// Unix: no console control handler exists, so there is nothing to
/// register; the call site stays uniform.
#[cfg(not(windows))]
pub(crate) fn register_console_close_flush(_handle: Arc<crate::history::SessionEndFlushHandle>) {}

/// niubash#971: a console close/logoff/shutdown event arrived. Wake or
/// abort the main thread, then wait (bounded) for its session-end
/// flush; if it never lands, flush the history from this thread.
///
/// Runs on the console handler thread: it never touches the `Shell`
/// (an `Rc<RefCell<...>>` the main thread owns), never runs shell code,
/// and never takes a lock the main thread could be holding across a
/// wait — the only locks are the close state's own completion cell
/// and the flush handle slot.
#[cfg(windows)]
fn handle_console_close() {
    // First arrival only: wake the prompt or abort the foreground wait.
    if CONSOLE_CLOSE.request() {
        if AT_PROMPT.load(Ordering::SeqCst) {
            inject_prompt_wake_record();
        } else {
            // The main thread is running a foreground command: abort
            // its engine waits through the mailbox note (the same note
            // the Ctrl+C handler injects — the wait slices consume it,
            // so nothing stays queued for the EXIT trap's first
            // boundary). The foreground child itself receives the
            // close event directly and dies by default.
            rubash::api::ConsoleSignalHandle::new().console_interrupt();
        }
    }
    if CONSOLE_CLOSE.wait_done(std::time::Duration::from_millis(CLOSE_FLUSH_WAIT_MS)) {
        return;
    }
    // The main thread never got there (stuck foreground command, slow
    // EXIT trap): land the history from this thread, then return and
    // let the system terminate the process.
    flush_session_history_from_handler_thread();
}

/// niubash#971: wake a prompt-blocked `read_line` by injecting one
/// Ctrl+C key record (ETX unit, LEFT_CTRL_PRESSED) into the console
/// input queue. Reedline reads it as `Signal::CtrlC`, and the REPL's
/// post-read close check diverts to the session-end funnel instead of
/// the interrupt arm. Best-effort: without a console stdin there is
/// nothing to wake, and the fallback flush covers the history.
#[cfg(windows)]
fn inject_prompt_wake_record() {
    let Some(handle) = crate::typeahead_guard::stdin_console_handle() else {
        return;
    };
    let mut record: INPUT_RECORD = unsafe { std::mem::zeroed() };
    record.EventType = KEY_EVENT as u16;
    unsafe {
        let key = &mut record.Event.KeyEvent;
        key.bKeyDown = 1;
        key.wRepeatCount = 1;
        key.wVirtualKeyCode = 0x43; // 'C'
        key.wVirtualScanCode = 0x2E;
        key.uChar.UnicodeChar = 0x03;
        key.dwControlKeyState = 0x0008; // LEFT_CTRL_PRESSED
    }
    unsafe {
        let mut written = 0u32;
        WriteConsoleInputW(handle.0, &record, 1, &mut written);
    }
}

/// niubash#971: land the session history from the handler thread
/// (fallback when the main thread's session-end flush never lands
/// inside the bounded wait). The handle's flush only touches
/// `Arc<Mutex<...>>` state: it serializes against a main-thread flush
/// on the state lock, and a second flush after the first is a no-op,
/// so racing the funnel is harmless. Best-effort: no handle (or a
/// poisoned slot) simply means nothing to flush.
#[cfg(windows)]
fn flush_session_history_from_handler_thread() {
    let handle = CLOSE_FLUSH_HANDLE.lock().ok().and_then(|slot| slot.clone());
    if let Some(handle) = handle {
        handle.flush();
    }
}

/// Install the Ctrl+C handler. Call once at startup.
///
/// Windows-only effect; the unix body deliberately installs nothing (see
/// the module header for the engine-owns-signals contract).
#[cfg(windows)]
pub fn install() {
    unsafe {
        if SetConsoleCtrlHandler(Some(ctrl_handler), 1) == 0 {
            eprintln!("Warning: failed to set Ctrl+C handler");
        } else {
            // niubash#1146: clear any inherited IgnoreCtrlC attribute
            // (PEB ConsoleFlags CONSOLE_IGNORE_CTRL_C / conhost process
            // flag) once our handler is in the list. A parent that called
            // SetConsoleCtrlHandler(None, 1) or spawned niu with
            // CREATE_NEW_PROCESS_GROUP (portable-pty and ConPTY harnesses)
            // passes IgnoreCtrlC to the child, and registering a non-null
            // handler does not clear it — causing Windows to drop every
            // CTRL_C_EVENT (both conhost's translation of a 0x03 byte on
            // the ConPTY input pipe when ENABLE_PROCESSED_INPUT is on, and
            // GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0)).
            let _ = SetConsoleCtrlHandler(None, 0);
            log::debug!("Ctrl+C handler installed");
        }
    }
}

#[cfg(windows)]
pub fn consume_ctrl_c() -> bool {
    CTRL_C_RECEIVED.swap(false, Ordering::SeqCst)
}

/// Unix: always `false`. A `true` here would run the host-side trapint
/// framework hooks (see the REPL's `Signal::CtrlC` branch) *in addition*
/// to the engine's own dispatch of the same kernel SIGINT at the next
/// command boundary — and the engine's queue cannot be peeked without
/// draining it, so the host stays out of kernel-signal bookkeeping
/// entirely.
#[cfg(not(windows))]
pub fn consume_ctrl_c() -> bool {
    false
}

/// Unix: installs nothing on purpose — the rubash engine's
/// `kernel_signals` backend owns INT/TERM/HUP/QUIT/USR1/USR2 for the
/// process lifetime, and any second host registration would either
/// swallow engine deliveries (replace-style) or double-dispatch them
/// (chain-style). See the module header.
#[cfg(not(windows))]
pub fn install() {
    log::debug!(
        "ctrl_c: no host signal handler on unix; \
         rubash kernel_signals owns INT/TERM/HUP/QUIT/USR1/USR2"
    );
}
