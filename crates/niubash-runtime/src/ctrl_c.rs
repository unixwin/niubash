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

include!("ctrl_c_console.rs");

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

include!("ctrl_c_keys.rs");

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
