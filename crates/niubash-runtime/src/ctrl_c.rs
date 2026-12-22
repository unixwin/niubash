//! Ctrl+C handling, split by who owns the OS-level signal surface.
//!
//! Windows: the HOST owns the console control surface. The engine's signal
//! backend there is a cross-process file mailbox (`register_signal_mailbox`,
//! rubash `src/builtins/kill.rs`), not kernel signals, so this module's
//! `SetConsoleCtrlHandler` intercept is the sole in-process receiver. The
//! handler only stores a flag and returns TRUE (don't terminate); the REPL
//! reacts at prompt-redraw time via reedline's `Signal::CtrlC` ->
//! `consume_ctrl_c()` -> the host-side trapint framework hooks.
//!
//! niubash#669: the handler above only ever fires for a CTRL_C_EVENT the
//! console server *generated*. A Ctrl+C that reaches the console as a raw
//! input record — harness-injected `WriteConsoleInputW` key records, or a
//! record queued while the input buffer sat in raw mode — is never
//! translated into an event, so during a foreground command nothing in
//! the process reacts: the virtual `sleep` and the sliced external wait
//! poll an empty mailbox until the command ends on its own (measured on
//! a real Windows PTY harness: `sleep 10` + ^C, no reaction at all, where
//! GNU in the same harness settles 130 at once — GNU/MSYS synthesizes the
//! signal inside its own runtime and never depends on the server event).
//! [`ForegroundWatch`] closes that leg on the host side: while the REPL
//! runs a foreground line it peeks the console input queue, and a queued
//! Ctrl+C key record gets the delivery the server skipped — the engine
//! mailbox note plus a `GenerateConsoleCtrlEvent` group broadcast for
//! real children — and is consumed so the next prompt does not read the
//! same ^C a second time.
//!
//! niubash#724: that synthesis is only owed while the console input
//! buffer has `ENABLE_PROCESSED_INPUT` set. The mode is a property of
//! the shared input buffer, so it is the foreground program's own
//! declaration: a program that disabled processed input (ssh, vim,
//! less — the raw-mode class) did so precisely to consume `0x03` as a
//! data byte itself, the way a POSIX program clearing `ISIG` owns the
//! byte. Its queued Ctrl+C records are its input, not a skipped
//! delivery, and synthesizing anyway double-delivers: the byte reaches
//! the program *and* a `CTRL_C_EVENT` reaches every process sharing
//! the console (a group-0 broadcast cannot be scoped to the child —
//! for `CTRL_C_EVENT` the system delivers console-wide regardless of
//! the group argument), driving raw-mode programs down their event
//! exit path: an interactive ssh session dies on a later Ctrl+C even
//! though the remote host already echoed `^C` from the forwarded byte.
//! The watch therefore samples the input mode at fire time and stays
//! silent under raw mode; see
//! [`queued_ctrl_c_earns_synthesized_delivery`].
//!
//! niubash#877: the same watch is the delivery face for a foreground
//! Ctrl+Z. A console has no VSUSP: ^Z is never an event, only a queued
//! `0x1a` key record, so while a foreground command runs nobody would
//! act on it. GNU's terminal turns it into SIGTSTP for the foreground
//! job, which stops (the shell sees the stop through its WUNTRACED
//! wait; `jobs` lists it, `fg`/`bg` resume it). The watch offers a
//! queued ^Z record to the engine's stop face through
//! `rubash::api::ConsoleSignalHandle::offer_console_stop` (the
//! `Send + Sync` contract handle of rubash#4249 Phase 1 over the
//! rubash#3467 driver hook — the #1121 seam row retired behind it)
//! under the same #724
//! processed-input gate (a raw-mode program owns `0x1a` as data), and
//! consumes the record only when the engine accepted it — at any other
//! moment the shell itself is "in the foreground" and the record stays
//! where it is, exactly as before. Unlike Ctrl+C the ^Z delivery is not
//! one-shot: the stopped command settles and the line continues, so a
//! later command of the same line can be stopped too. See
//! [`CtrlZDelivery`].
//!
//! niubash#1215: the same watch is the delivery face for a foreground
//! Ctrl+\ — the terminal's SIGQUIT. A console has no quit event
//! (`CTRL_BREAK` is the chord Windows reserves, and no `CTRL_QUIT`
//! exists), so a Ctrl-\ press is only a queued `0x1c` key record, and
//! while a foreground command runs nobody would act on it. GNU's
//! terminal turns it into SIGQUIT for the foreground job, which dies
//! (`$? = 131`, `Quit` notice) while the shell survives and returns to
//! its prompt; an interactive shell itself never dies by Ctrl-\ (`sig.c`
//! sets SIGQUIT to SIG_IGN), so with no foreground job the press is a
//! no-op. The watch offers a queued `0x1c` record to the engine's
//! foreground-quit face through
//! `rubash::api::ConsoleSignalHandle::offer_console_quit` (the same
//! contract handle over the rubash#4607 driver hook) under the same
//! #724 processed-input gate (a raw-mode
//! program owns `0x1c` as data), and consumes the record only when the
//! engine accepted it — the request then lands on the innermost open
//! quit window, whose wait terminates the job with SIGQUIT. A refusal
//! (the shell holds the terminal, or `trap '' QUIT`) is GNU's
//! interactive SIG_IGN: no delivery, no self-signal, and the record is
//! held for its eventual reader past the same grace window the ^Z leg
//! uses (the engine's spawn race applies here too). The delivery is not
//! one-shot — every foreground command's wait holds its own window. See
//! [`CtrlQuitDelivery`].
//!
//! niubash#971: the same handler must also answer console close /
//! logoff / shutdown events (`CTRL_CLOSE_EVENT` and kin), which the
//! old code passed through (`return 0`) so the default handler called
//! `ExitProcess` and the session-end funnel — EXIT trap plus the
//! history flush — never ran: closing a Windows Terminal tab lost the
//! whole session's history. GNU saves history on SIGHUP for exactly
//! this shape (bash 5.3 sig.c `termsig_handler`: "the history will
//! not be saved when an interactive shell is running in a terminal
//! window that gets closed with the `close' button") and then runs
//! the EXIT trap before dying by the signal. The handler therefore
//! requests a main-thread session end ([`ConsoleCloseState`]) and
//! waits, bounded, for the flush to land; a prompt-blocked REPL is
//! woken by injecting one Ctrl+C key record into the console input
//! queue (reedline reads it as `Signal::CtrlC`, and the post-read
//! close check diverts to the funnel), a foreground execution is
//! aborted through the engine mailbox note instead, and a main thread
//! that never gets there is covered by a handler-thread fallback
//! flush of the registered [`crate::history::SessionEndFlushHandle`]
//! (the flush only touches `Arc<Mutex<...>>` state). The handler never
//! runs shell code itself, and the process still dies by the system
//! termination (`0xC000013A`), matching GNU's death-by-SIGHUP.
//!
//! Unix: the ENGINE owns the kernel signal surface. `Executor` init calls
//! `register_signal_mailbox` (rubash `src/executor/init.rs`) ->
//! `kernel_signals::install()` (rubash `src/builtins/kill.rs`), which
//! registers signal_hook handlers for INT/TERM/HUP/QUIT/USR1/USR2 for the
//! whole process lifetime; deliveries are drained at command boundaries by
//! `run_pending_signal_traps`. The host must NOT install a second OS
//! handler for that set:
//! - a replace-style registration (`libc::signal`/`sigaction`) would
//!   overwrite signal-hook's action and swallow deliveries out of the
//!   engine's queue (traps would never fire, untrapped-INT exit lost);
//! - a signal-hook-style registration composes (signal-hook-registry runs
//!   every chained action), so each kernel SIGINT would be
//!   double-dispatched: once through the host flag here (`run_trap_hooks`
//!   from the REPL) and once through the engine's own command-boundary
//!   trap dispatch.
//!
//! The engine queue also has no non-destructive peek (`take_pending_signals`
//! drains it), so the host cannot poll it from the prompt loop either. The
//! host's only unix reaction point is reedline's `Signal::CtrlC` — while
//! the prompt owns the tty in raw mode no kernel SIGINT is generated at
//! all (the `0x03` byte is read as a keystroke).
//!
//! niubash#974: SIGHUP is the one gap in that settlement. A hangup (tab
//! close: kernel SIGHUP plus a dead pty, or a bare `kill -HUP`) reaches
//! the engine's queue correctly, but at the prompt nothing ever runs a
//! command boundary, and the parked `read_line` returns neither for the
//! queued note nor for the dead tty — the session hung forever and lost
//! its whole history and its EXIT trap. The repair is a DOORBELL, not a
//! handler: one extra signal-hook-registry action for SIGHUP whose whole
//! body stores `true` into an `AtomicBool` shared with the line editor
//! (reedline's `with_break_signal`). It is deliberately NOT one of the
//! two prohibited registrations above: it replaces nothing (the
//! registry composes it alongside the engine's own action), it never
//! touches the engine queue (no take, no requeue), and it dispatches no
//! trap logic — its only consumer is the editor's input loop, which
//! returns `Signal::ExternalBreak` so the REPL can hand the delivery to
//! the engine's own boundary dispatch (`Shell::dispatch_prompt_hangup`)
//! on the main thread. Adjudication — trapped action, ignore, or the
//! untrapped termsig death — stays the engine's alone, exactly as for a
//! delivery drained by a submitted line. The registration is scoped to
//! the interactive REPL (`install_hangup_doorbell`, called from
//! `run_repl`): script routes never register, so their SIGHUP keeps the
//! plain kernel default disposition.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};

#[cfg(windows)]
static CTRL_C_RECEIVED: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
use windows_sys::Win32::System::Console::{
    SetConsoleCtrlHandler, WriteConsoleInputW, CTRL_CLOSE_EVENT, CTRL_C_EVENT, CTRL_LOGOFF_EVENT,
    CTRL_SHUTDOWN_EVENT, INPUT_RECORD, KEY_EVENT,
};

/// Win32 console control event codes, for the pure classifier below.
/// On Windows these resolve to the `windows_sys` names imported above.
/// Off Windows the shadows carry the same real Win32 values —
/// verified against the vendored `windows_sys` 0.59.0 and 0.61.2
/// sources (`Windows::Win32::System::Console`): CTRL_C_EVENT = 0,
/// CTRL_BREAK_EVENT = 1, CTRL_CLOSE_EVENT = 2, CTRL_LOGOFF_EVENT = 5,
/// CTRL_SHUTDOWN_EVENT = 6 — so the classification table the unit
/// tests pin off Windows is the Windows table itself.
#[cfg(not(windows))]
#[cfg_attr(not(windows), allow(dead_code))]
const CTRL_C_EVENT: u32 = 0;
#[cfg(not(windows))]
const CTRL_CLOSE_EVENT: u32 = 2;
#[cfg(not(windows))]
const CTRL_LOGOFF_EVENT: u32 = 5;
#[cfg(not(windows))]
const CTRL_SHUTDOWN_EVENT: u32 = 6;

#[cfg(windows)]
unsafe extern "system" fn ctrl_handler(ctrl_type: u32) -> i32 {
    if ctrl_type == CTRL_C_EVENT {
        // niubash#669: a CTRL_C_EVENT this process generated itself
        // (ForegroundWatch's group broadcast) reaches this handler too;
        // the watch already queued the engine note for that press, so
        // skip the flag and the note to avoid double dispatch.
        if take_self_forwarded_ctrl_c() {
            return 1; // handled — don't terminate the shell
        }
        // niubash#1146: only record the prompt-side latch while a prompt
        // read is active. During a foreground command the engine mailbox
        // note below is consumed by the foreground wait itself; leaving
        // CTRL_C_RECEIVED set across command end would cause the next
        // prompt Signal::CtrlC to think the handler already queued its
        // prompt SIGINT and skip queue_prompt_sigint.
        if AT_PROMPT.load(Ordering::SeqCst) {
            CTRL_C_RECEIVED.store(true, Ordering::SeqCst);
        }
        // Host swallows the event so the shell survives, but the engine's
        // in-process waits (sleep_interruptibly, external wait slices)
        // only poll the rubash signal mailbox — inject SIGINT there so
        // Ctrl+C aborts the foreground command (niubash D8) instead of
        // waiting for it to finish. At the reedline prompt the console is
        // in raw mode so this handler rarely fires; the `0x03` keystroke
        // path is Signal::CtrlC + consume_ctrl_c.
        rubash::api::ConsoleSignalHandle::new().console_interrupt();
        return 1; // handled — don't terminate the shell
    }
    if classify_console_control_event(ctrl_type) == ConsoleControlAction::RequestSessionEnd {
        // niubash#971: close/logoff/shutdown — request the main-thread
        // session end (history flush + EXIT trap) and wait, bounded,
        // for the flush to land; the system terminates the process
        // after this handler returns, so the exit code stays
        // 0xC000013A.
        handle_console_close();
        return 1; // handled — the funnel (or the fallback flush) ran
    }
    0 // pass through for other signals
}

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

/// niubash#616: deliver exactly one SIGINT to the engine's pending-signal
/// queue for a prompt Ctrl+C, so the REPL can run the engine's boundary
/// dispatch (`Shell::dispatch_prompt_interrupt`) and a trapped INT fires
/// at the prompt like GNU. `handler_already_queued` is the Windows
/// `consume_ctrl_c()` result: when the console handler fired, it already
/// queued the delivery via the engine note (script_driver::inject_console_ctrl_c), and a second one would
/// dispatch twice. On unix there is no host handler, so nothing is ever
/// pre-queued and the delivery is a real self-raise — it travels through
/// the engine's own kernel disposition (signal-hook), which is a
/// delivery, not a second registration (see the module header). When the
/// user ignores SIGINT (`trap '' INT`), the kernel discards the raise
/// before the engine ever sees it, matching GNU.
pub fn queue_prompt_sigint(handler_already_queued: bool) {
    if handler_already_queued {
        return;
    }
    #[cfg(windows)]
    {
        rubash::api::ConsoleSignalHandle::new().console_interrupt();
    }
    #[cfg(not(windows))]
    {
        // SAFETY: `raise` is async-signal-safe and merely delivers the
        // signal to this process; the engine's installed handler records
        // it in its queue for the boundary poll the caller runs next.
        unsafe {
            libc::raise(libc::SIGINT);
        }
    }
}

// ---------------------------------------------------------------------------
// niubash#974: the SIGHUP doorbell (unix). See the module header for why
// a flag-only registry action is not the prohibited second handler: it
// queues nothing, dispatches nothing, and exists only to make the
// parked editor return so the REPL can run the engine's own boundary
// dispatch on the main thread.

#[cfg(unix)]
use std::sync::OnceLock;

/// The doorbell flag: set by the SIGHUP registry action, shared with
/// every line editor the REPL builds (reedline's `with_break_signal`
/// swaps it inside its input loop and returns
/// `Signal::ExternalBreak`). One flag per process, created on first
/// use so the editor built before registration and the action
/// registered at `run_repl` entry name the same cell.
#[cfg(unix)]
static HANGUP_DOORBELL: OnceLock<Arc<AtomicBool>> = OnceLock::new();

/// The shared SIGHUP doorbell flag (niubash#974).
#[cfg(unix)]
pub fn hangup_doorbell() -> Arc<AtomicBool> {
    HANGUP_DOORBELL
        .get_or_init(|| Arc::new(AtomicBool::new(false)))
        .clone()
}

/// Take the doorbell flag (niubash#974): `true` when a SIGHUP delivery
/// rang it since the last take. The REPL checks it at the top of every
/// prompt iteration — a hangup that landed while a command owned the
/// terminal (where the engine's in-run boundaries already adjudicated
/// it) or in the sliver before a read is dispatched there, not left
/// for the editor's next cycle.
#[cfg(unix)]
pub fn take_hangup_doorbell() -> bool {
    hangup_doorbell().swap(false, Ordering::SeqCst)
}

/// Register the SIGHUP doorbell action (niubash#974). Called once from
/// `run_repl` entry; interactive sessions only — script routes never
/// call it, so their SIGHUP disposition stays the kernel default. The
/// action composes inside signal-hook's registry next to the engine's
/// own: deliveries still queue in the engine untouched, and a SIGHUP
/// the user trapped or ignored is adjudicated by the engine's dispatch
/// (ignore flips the disposition to SIG_IGN, so the registry action
/// stops firing at all). Registration failure leaves the flag
/// unsettable — the session keeps the pre-#974 behavior rather than
/// failing to start.
#[cfg(unix)]
pub fn install_hangup_doorbell() {
    static REGISTERED: OnceLock<()> = OnceLock::new();
    REGISTERED.get_or_init(|| {
        let flag = hangup_doorbell();
        // SAFETY: the action only stores into an `AtomicBool` — an
        // async-signal-safe operation — and captures nothing else.
        let registered = unsafe {
            signal_hook::low_level::register(libc::SIGHUP, move || {
                flag.store(true, Ordering::SeqCst);
            })
        };
        if let Err(error) = registered {
            log::debug!("ctrl_c: SIGHUP doorbell registration failed: {error}");
        }
    });
}

/// niubash#669: does a console input record describe a Ctrl+C key press?
/// Field-level predicate over the record's primitives so it is testable
/// off Windows. `unicode_char` is the record's UTF-16 code unit,
/// `virtual_key` its virtual-key code, `control_state` the
/// `dwControlKeyState` bits (LEFT_CTRL_PRESSED 0x0008, RIGHT_CTRL_PRESSED
/// 0x0004, SHIFT_PRESSED 0x0010).
///
/// Two shapes count, matching what the line editor itself treats as
/// Ctrl+C when it reads the queue:
/// - the ETX unit (0x03) — the byte-oriented form a terminal delivers;
/// - the 'C' key with a Ctrl modifier and no Shift — the form
///   `WriteConsoleInputW` injectors write when they synthesize the chord
///   as a key record (char unit NUL or 'C'/'c' depending on the writer).
// On non-Windows the only consumers are this module's unit tests
// (the watch itself is Windows-only); keep the cross-check
// `-D warnings` line green there.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn is_ctrl_c_key_record(
    is_key_event: bool,
    key_down: bool,
    unicode_char: u16,
    virtual_key: u16,
    control_state: u32,
) -> bool {
    if !is_key_event || !key_down {
        return false;
    }
    if unicode_char == 0x03 {
        return true;
    }
    const VK_C: u16 = 0x43;
    const CTRL_PRESSED: u32 = 0x0008 | 0x0004;
    const SHIFT_PRESSED: u32 = 0x0010;
    virtual_key == VK_C
        && control_state & CTRL_PRESSED != 0
        && control_state & SHIFT_PRESSED == 0
        && matches!(unicode_char, 0 | 0x43 | 0x63)
}

/// niubash#724: the foreground watch's fire decision, as a pure
/// function of the two facts sampled per wake: whether the peeked
/// queue holds a Ctrl+C record, and whether the console input buffer
/// currently has `ENABLE_PROCESSED_INPUT` set.
///
/// - Processed input on + a record queued: in this mode the console
///   server turns a real Ctrl+C press into a `CTRL_C_EVENT` and never
///   queues it, so a queued record means the synthesis was bypassed
///   (records injected straight into the input buffer — the #669
///   shape) and the delivery is owed.
/// - Processed input off: the foreground program disabled it to
///   consume `0x03` as data (ssh, vim, less — the POSIX `ISIG`-off
///   class), so the record is that program's input. Synthesizing
///   would double-deliver — the byte, plus a console-wide event the
///   program never asked for — and force it down its event exit
///   path (#724). The watch stays silent.
///
/// Field-level like [`is_ctrl_c_key_record`] so the decision table is
/// testable off Windows; the Windows watch reads the live mode with
/// `GetConsoleMode` at fire time.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn queued_ctrl_c_earns_synthesized_delivery(
    record_is_ctrl_c: bool,
    processed_input_enabled: bool,
) -> bool {
    record_is_ctrl_c && processed_input_enabled
}

/// niubash#877: does a console input record carry a Ctrl+Z press?
/// The [`is_ctrl_c_key_record`] shapes for the Z chord:
/// - the SUB unit (0x1a) — the byte-oriented form a terminal delivers
///   (and what the console itself reports for a real Ctrl+Z press);
/// - the 'Z' key (VK 0x5A) with a Ctrl modifier and no Shift — the
///   `WriteConsoleInputW` injector form (char unit NUL, 'Z' or 'z').
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn is_ctrl_z_key_record(
    is_key_event: bool,
    key_down: bool,
    unicode_char: u16,
    virtual_key: u16,
    control_state: u32,
) -> bool {
    if !is_key_event || !key_down {
        return false;
    }
    if unicode_char == 0x1a {
        return true;
    }
    const VK_Z: u16 = 0x5A;
    const CTRL_PRESSED: u32 = 0x0008 | 0x0004;
    const SHIFT_PRESSED: u32 = 0x0010;
    virtual_key == VK_Z
        && control_state & CTRL_PRESSED != 0
        && control_state & SHIFT_PRESSED == 0
        && matches!(unicode_char, 0 | 0x5A | 0x7A)
}

/// niubash#1215: does a console input record carry a Ctrl+\ press?
/// The [`is_ctrl_z_key_record`] shapes for the backslash chord:
/// - the FS unit (0x1c) — the byte a terminal delivers for Ctrl-\ (and
///   what the console itself reports for a real press of the chord);
/// - the backslash key (VK_OEM_5, 0xDC) with a Ctrl modifier and no
///   Shift — the `WriteConsoleInputW` injector form (char unit NUL or
///   the backslash itself; the layout's shifted `|` is not this chord).
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn is_ctrl_quit_key_record(
    is_key_event: bool,
    key_down: bool,
    unicode_char: u16,
    virtual_key: u16,
    control_state: u32,
) -> bool {
    if !is_key_event || !key_down {
        return false;
    }
    if unicode_char == 0x1c {
        return true;
    }
    const VK_OEM_5: u16 = 0xDC;
    const CTRL_PRESSED: u32 = 0x0008 | 0x0004;
    const SHIFT_PRESSED: u32 = 0x0010;
    virtual_key == VK_OEM_5
        && control_state & CTRL_PRESSED != 0
        && control_state & SHIFT_PRESSED == 0
        && matches!(unicode_char, 0 | 0x5C)
}

/// niubash#877: what the watch does with a queued Ctrl+Z on one wake.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CtrlZStep {
    /// Nothing to do this wake.
    Idle,
    /// Offer the record to the engine's stop face.
    Offer,
    /// A record is queued but the engine refused it and the grace
    /// window is over: leave it to whoever reads the input next and
    /// back off instead of spinning on the signaled input handle.
    Hold,
}

/// niubash#877: the watch's Ctrl+Z decision, kept as a small state
/// machine so it is testable off Windows (time is passed in).
///
/// - No ^Z record queued: idle, and any earlier refusal is forgotten.
/// - Processed input off (#724): the record is the raw-mode program's
///   data; idle.
/// - Otherwise offer it to the engine. The engine accepts only while a
///   stoppable foreground wait is armed (rubash#3467) — the spawn of a
///   command takes a moment, so a ^Z pressed right as the line starts
///   is re-offered for [`CtrlZDelivery::GRACE`] after the first
///   refusal. Past the grace window the record is stale for this
///   purpose (GNU drops a ^Z that lands while the shell itself holds
///   the terminal: an interactive shell ignores SIGTSTP) and is held
///   for its eventual reader, never re-offered while it stays queued.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Default)]
pub(crate) struct CtrlZDelivery {
    refused_since: Option<std::time::Instant>,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl CtrlZDelivery {
    pub(crate) const GRACE: std::time::Duration = std::time::Duration::from_millis(250);

    pub(crate) fn step(
        &mut self,
        record_is_ctrl_z: bool,
        processed_input_enabled: bool,
        now: std::time::Instant,
    ) -> CtrlZStep {
        if !record_is_ctrl_z {
            self.refused_since = None;
            return CtrlZStep::Idle;
        }
        if !processed_input_enabled {
            return CtrlZStep::Idle;
        }
        match self.refused_since {
            Some(since) if now.duration_since(since) >= Self::GRACE => CtrlZStep::Hold,
            _ => CtrlZStep::Offer,
        }
    }

    /// Record the engine's answer to an [`CtrlZStep::Offer`].
    pub(crate) fn offered(&mut self, accepted: bool, now: std::time::Instant) {
        if accepted {
            self.refused_since = None;
        } else if self.refused_since.is_none() {
            self.refused_since = Some(now);
        }
    }
}

/// niubash#1215: what the watch does with a queued Ctrl+\ on one wake.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CtrlQuitStep {
    /// Nothing to do this wake.
    Idle,
    /// Offer the record to the engine's foreground-quit face.
    Offer,
    /// A record is queued but the engine refused it and the grace
    /// window is over: the press was GNU's interactive SIG_IGN (the
    /// shell held the terminal, or `trap '' QUIT` ignores SIGQUIT) —
    /// leave it to whoever reads the input next and back off instead
    /// of spinning on the signaled input handle.
    Hold,
}

/// niubash#1215: the watch's Ctrl+\ decision, kept as a small state
/// machine so it is testable off Windows (time is passed in). The
/// [`CtrlZDelivery`] twin over the engine's quit face (rubash#4607):
///
/// - No `0x1c` record queued: idle, and any earlier refusal is
///   forgotten.
/// - Processed input off (#724): the record is the raw-mode program's
///   data; idle.
/// - Otherwise offer it to the engine. The engine accepts only while a
///   quit-eligible foreground wait holds an open quit window
///   (rubash#4607) — the spawn of a command takes a moment, so a Ctrl-\
///   pressed right as the line starts is re-offered for
///   [`CtrlQuitDelivery::GRACE`] after the first refusal. Past the
///   grace window the record is stale for this purpose (GNU's
///   interactive SIG_IGN drops a Ctrl-\ that lands while the shell
///   itself holds the terminal) and is held for its eventual reader,
///   never re-offered while it stays queued. Acceptance is not
///   one-shot: the accepting wait dies with its window and the next
///   command's wait holds its own.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Default)]
pub(crate) struct CtrlQuitDelivery {
    refused_since: Option<std::time::Instant>,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl CtrlQuitDelivery {
    pub(crate) const GRACE: std::time::Duration = std::time::Duration::from_millis(250);

    pub(crate) fn step(
        &mut self,
        record_is_ctrl_quit: bool,
        processed_input_enabled: bool,
        now: std::time::Instant,
    ) -> CtrlQuitStep {
        if !record_is_ctrl_quit {
            self.refused_since = None;
            return CtrlQuitStep::Idle;
        }
        if !processed_input_enabled {
            return CtrlQuitStep::Idle;
        }
        match self.refused_since {
            Some(since) if now.duration_since(since) >= Self::GRACE => CtrlQuitStep::Hold,
            _ => CtrlQuitStep::Offer,
        }
    }

    /// Record the engine's answer to an [`CtrlQuitStep::Offer`].
    pub(crate) fn offered(&mut self, accepted: bool, now: std::time::Instant) {
        if accepted {
            self.refused_since = None;
        } else if self.refused_since.is_none() {
            self.refused_since = Some(now);
        }
    }
}

/// niubash#669: number of `GenerateConsoleCtrlEvent` broadcasts this
/// process generated itself (see `ForegroundWatch`). The console handler
/// fires for those too — the broadcast reaches every process in the
/// group, including this one — and must skip them: the watch already
/// queued the engine note for the delivery it synthesized, so a second
/// note (and a prompt-side flag) would double-dispatch one Ctrl+C.
#[cfg(windows)]
static SELF_FORWARDED_CTRL_C: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

#[cfg(windows)]
fn mark_self_forwarded_ctrl_c() {
    SELF_FORWARDED_CTRL_C.fetch_add(1, Ordering::SeqCst);
}

/// Consume one self-forwarded mark, returning whether one was pending.
/// A real Ctrl+C racing a synthesized one can consume the mark instead;
/// the outcome is still exactly one queued note for the press the watch
/// saw, so the race costs nothing observable.
#[cfg(windows)]
fn take_self_forwarded_ctrl_c() -> bool {
    SELF_FORWARDED_CTRL_C
        .try_update(Ordering::SeqCst, Ordering::SeqCst, |v| v.checked_sub(1))
        .is_ok()
}

/// niubash#669: host-side Ctrl+C watch for the foreground-execution
/// window. Armed by the REPL around the execution of one submitted line
/// (RAII: dropping ends the watch); a no-op off Windows and whenever
/// stdin is not an interactive console.
///
/// Why this exists: the console handler in this module only fires for a
/// server-generated CTRL_C_EVENT. A Ctrl+C that sits in the console
/// input queue as a key record — injected by PTY harnesses through
/// `WriteConsoleInputW`, or queued during a raw-mode stretch — never
/// becomes an event, and while a foreground command runs nobody reads
/// the queue, so the press was simply invisible until the command ended
/// on its own (the #669 measurement: `sleep 10` + ^C, no reaction; GNU
/// in the same harness synthesizes the signal in-runtime and settles
/// 130 immediately). The watch peeks the queue without consuming it; a
/// queued Ctrl+C record gets the delivery the server skipped:
///
/// 1. the engine mailbox note (the same `inject_console_ctrl_c` the
///    console handler performs), so the virtual `sleep` and the sliced
///    external wait abort with 130;
/// 2. a `GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0)` group broadcast, so
///    a real child sharing the console process group receives the
///    standard event;
/// 3. consumption of exactly that record, so the next prompt does not
///    read the same press again as a prompt interrupt.
///
/// One gate on all three legs (niubash#724): the delivery is owed
/// only while the console input buffer has `ENABLE_PROCESSED_INPUT`
/// set, sampled at fire time. A foreground program that cleared it
/// (ssh, vim, less) owns the queued record as data; for its presses
/// the watch neither synthesizes nor consumes — it keeps watching,
/// because the same line may later run a command in the #669 shape.
///
/// Peeking never takes input away from the foreground command (the
/// command owns the terminal in this window — `cat`/`read`/`ssh` must
/// see console stdin); the only consumption is the single Ctrl+C record
/// at the moment the command is being aborted anyway. One-shot per arm:
/// after a delivery the watch thread exits.
///
/// The same peek serves the two further console chords that are never
/// server events, only queued key records, offered to the engine under
/// the same gate: Ctrl+Z (niubash#877, [`CtrlZDelivery`], the engine
/// stop face) and Ctrl-\ (niubash#1215, [`CtrlQuitDelivery`], the
/// engine foreground-quit face of rubash#4607). Unlike the Ctrl+C arm
/// those deliveries are not one-shot — the record is consumed only when
/// the engine accepted the offer, and the watch keeps watching.
pub struct ForegroundWatch {
    // Held only for its Drop (disarming stops the watcher thread);
    // the value itself is never read.
    #[cfg(windows)]
    _inner: Option<watch_imp::Watch>,
}

impl ForegroundWatch {
    /// Arm the watch for one foreground execution. Cheap when it cannot
    /// apply (non-console stdin, non-Windows): returns a disarmed guard.
    pub fn arm() -> Self {
        #[cfg(windows)]
        {
            Self {
                _inner: watch_imp::Watch::arm(),
            }
        }
        #[cfg(not(windows))]
        {
            Self {}
        }
    }
}

#[cfg(windows)]
#[path = "ctrl_c_watch.rs"]
mod watch_imp;

#[cfg(test)]
#[path = "ctrl_c_tests.rs"]
mod tests;
