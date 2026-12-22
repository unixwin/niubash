//! Windows console input watcher for `ForegroundWatch` (niubash#669/#877/#1215).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use windows_sys::Win32::Foundation::{HANDLE, WAIT_FAILED, WAIT_OBJECT_0};
use windows_sys::Win32::System::Console::{
    GenerateConsoleCtrlEvent, GetConsoleMode, GetNumberOfConsoleInputEvents, PeekConsoleInputW,
    ReadConsoleInputW, WriteConsoleInputW, CTRL_C_EVENT, ENABLE_PROCESSED_INPUT, INPUT_RECORD,
    KEY_EVENT,
};
use windows_sys::Win32::System::Threading::{Sleep, WaitForSingleObject};

use super::{
    is_ctrl_c_key_record, is_ctrl_quit_key_record, is_ctrl_z_key_record,
    mark_self_forwarded_ctrl_c, CtrlQuitDelivery, CtrlQuitStep, CtrlZDelivery, CtrlZStep,
};
use crate::typeahead_guard::stdin_console_handle;

/// Wake latency when the queue is empty. The wait below returns the
/// instant a record lands, so this only bounds the stop check.
const POLL_MS: u32 = 20;

/// Records inspected per peek. A Ctrl+C pressed during a foreground
/// command sits within a handful of records of the head; a deeper
/// queue means the press is stale typeahead for the next prompt,
/// which the editor will read as its own Ctrl+C — not this watch's
/// delivery to make.
const PEEK_DEPTH: usize = 128;

pub(super) struct Watch {
    stop: Arc<AtomicBool>,
}

impl Watch {
    pub(super) fn arm() -> Option<Watch> {
        // niubash#1146: re-assert that CTRL_C_EVENT delivery is not
        // masked on the console before entering a foreground wait, and
        // clear any stale self-forward count from an earlier command.
        unsafe {
            let _ = windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 0);
        }
        super::SELF_FORWARDED_CTRL_C.store(0, Ordering::SeqCst);
        let handle = stdin_console_handle()?;
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let spawned = std::thread::Builder::new()
            .name("niu-ctrlc-watch".to_string())
            .spawn(move || {
                // Move the OwnedHandle itself across: it carries
                // the unsafe Send impl (the typeahead sweeper moves
                // its handle the same way); the raw HANDLE field is
                // not Send, so destructure a pair to force
                // whole-variable capture instead of disjoint field
                // capture of `handle.0` alone. The handle drops
                // (closes) when the thread ends.
                let (handle, stop) = (handle, thread_stop);
                run(handle.0, stop);
            })
            .is_ok();
        if !spawned {
            return None;
        }
        Some(Watch { stop })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // Detached by design (the typeahead sweeper parks the same
        // way): the thread polls on a POLL_MS cadence and exits on
        // its own; joining here would tax every REPL line by up to
        // one cadence.
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn run(conin: HANDLE, stop: Arc<AtomicBool>) {
    let mut ctrl_z = CtrlZDelivery::default();
    let mut ctrl_quit = CtrlQuitDelivery::default();
    loop {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let wait = unsafe { WaitForSingleObject(conin, POLL_MS) };
        if wait == WAIT_FAILED {
            return;
        }
        if wait != WAIT_OBJECT_0 {
            continue; // timeout: queue still empty
        }
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let queued = peek_queued(conin);
        let processed = processed_input_enabled(conin);
        if super::queued_ctrl_c_earns_synthesized_delivery(queued.ctrl_c, processed) {
            deliver(conin);
            return; // one-shot
        }
        // niubash#877: the Ctrl+Z leg (see CtrlZDelivery). Both
        // legs run off the one peek above. The engine's answer is
        // the accept handshake: it takes the record only while one
        // of its own stoppable foreground waits is armed (the
        // engine owns those faces), so a ^Z that lands while the
        // shell itself holds the terminal is refused and the
        // record stays queued for the re-offer (`Hold`), exactly
        // as before.
        match ctrl_z.step(queued.ctrl_z, processed, std::time::Instant::now()) {
            CtrlZStep::Idle => {}
            CtrlZStep::Offer => {
                let accepted = rubash::api::ConsoleSignalHandle::new().offer_console_stop();
                ctrl_z.offered(accepted, std::time::Instant::now());
                if accepted {
                    consume_first_record(conin, record_is_ctrl_z);
                }
            }
            CtrlZStep::Hold => {}
        }
        // niubash#1215: the Ctrl+\ leg (see CtrlQuitDelivery). Same
        // shape as the ^Z leg: the engine's answer is the accept
        // handshake over its foreground-quit face — it takes the
        // request only while a quit-eligible foreground wait holds
        // an open quit window (rubash#4607), so a Ctrl-\ that lands
        // while the shell itself holds the terminal (or under
        // `trap '' QUIT`) is refused and the press is a no-op (GNU's
        // interactive SIG_IGN), the record staying queued for the
        // re-offer (`Hold`) exactly as the ^Z leg holds a refused
        // record.
        match ctrl_quit.step(queued.ctrl_quit, processed, std::time::Instant::now()) {
            CtrlQuitStep::Idle => {}
            CtrlQuitStep::Offer => {
                let accepted = rubash::api::ConsoleSignalHandle::new().offer_console_quit();
                ctrl_quit.offered(accepted, std::time::Instant::now());
                if accepted {
                    consume_first_record(conin, record_is_ctrl_quit);
                }
            }
            CtrlQuitStep::Hold => {}
        }
        // niubash#1094, now the ONE cadence yield for both legs:
        // the input handle is level-triggered — a non-empty queue
        // makes the wait above return at once, so without this
        // yield a peek that earns no delivery fell straight back
        // into the wait and spun wait -> peek (up to 128 records)
        // -> GetConsoleMode at full speed, one console server
        // round trip per iteration (~1 core while typeahead sat
        // queued). Yield one cadence instead: a later Ctrl+C
        // waits at most POLL_MS longer, and no record is consumed
        // here — the queue belongs to the foreground program /
        // the next prompt. The Ctrl+C delivery arm above returns
        // before this, so its one-shot path keeps its latency; the
        // ^Z leg's re-offer and hold ride this same cadence
        // instead of carrying their own sleeps, so a wake pays one
        // yield, never two.
        unsafe { Sleep(POLL_MS) };
    }
}

fn record_is_ctrl_c(record: &INPUT_RECORD) -> bool {
    if record.EventType != KEY_EVENT as u16 {
        return false;
    }
    // SAFETY: EventType is KEY_EVENT, so the KeyEvent arm is active.
    let key = unsafe { &record.Event.KeyEvent };
    is_ctrl_c_key_record(
        true,
        key.bKeyDown != 0,
        // SAFETY: union read of the active KeyEvent arm.
        unsafe { key.uChar.UnicodeChar },
        key.wVirtualKeyCode,
        key.dwControlKeyState,
    )
}

/// niubash#877: the Ctrl+Z twin of [`record_is_ctrl_c`].
fn record_is_ctrl_z(record: &INPUT_RECORD) -> bool {
    if record.EventType != KEY_EVENT as u16 {
        return false;
    }
    // SAFETY: EventType is KEY_EVENT, so the KeyEvent arm is active.
    let key = unsafe { &record.Event.KeyEvent };
    is_ctrl_z_key_record(
        true,
        key.bKeyDown != 0,
        // SAFETY: union read of the active KeyEvent arm.
        unsafe { key.uChar.UnicodeChar },
        key.wVirtualKeyCode,
        key.dwControlKeyState,
    )
}

/// niubash#1215: the Ctrl+\ twin of [`record_is_ctrl_c`].
fn record_is_ctrl_quit(record: &INPUT_RECORD) -> bool {
    if record.EventType != KEY_EVENT as u16 {
        return false;
    }
    // SAFETY: EventType is KEY_EVENT, so the KeyEvent arm is active.
    let key = unsafe { &record.Event.KeyEvent };
    is_ctrl_quit_key_record(
        true,
        key.bKeyDown != 0,
        // SAFETY: union read of the active KeyEvent arm.
        unsafe { key.uChar.UnicodeChar },
        key.wVirtualKeyCode,
        key.dwControlKeyState,
    )
}

/// What one peek of the first [`PEEK_DEPTH`] records holds.
struct Queued {
    ctrl_c: bool,
    ctrl_z: bool,
    ctrl_quit: bool,
}

fn peek_queued(conin: HANDLE) -> Queued {
    let mut buffer: Vec<INPUT_RECORD> = vec![unsafe { std::mem::zeroed() }; PEEK_DEPTH];
    let mut read = 0u32;
    let ok = unsafe { PeekConsoleInputW(conin, buffer.as_mut_ptr(), PEEK_DEPTH as u32, &mut read) };
    if ok == 0 || read == 0 {
        return Queued {
            ctrl_c: false,
            ctrl_z: false,
            ctrl_quit: false,
        };
    }
    buffer.truncate(read as usize);
    Queued {
        ctrl_c: buffer.iter().any(record_is_ctrl_c),
        ctrl_z: buffer.iter().any(record_is_ctrl_z),
        ctrl_quit: buffer.iter().any(record_is_ctrl_quit),
    }
}

/// niubash#724: the console input buffer's current
/// `ENABLE_PROCESSED_INPUT` state — the term that decides whether a
/// queued Ctrl+C record is a delivery the server skipped (#669) or
/// the foreground program's own data (#724). The mode belongs to
/// the shared input buffer, so this reads the mode the foreground
/// program itself established for its run. An unreadable mode is
/// treated as processed: synthesis is suppressed only on positively
/// observed raw mode, never on a failed probe.
fn processed_input_enabled(conin: HANDLE) -> bool {
    let mut mode = 0u32;
    if unsafe { GetConsoleMode(conin, &mut mode) } == 0 {
        return true;
    }
    mode & ENABLE_PROCESSED_INPUT != 0
}

/// Perform the delivery the console server skipped for a queued
/// Ctrl+C record. See the `ForegroundWatch` doc for the three legs.
fn deliver(conin: HANDLE) {
    // Mark BEFORE generating: the broadcast also reaches this
    // process, and its handler must not queue a second note or set
    // the prompt flag for an event the watch already accounted.
    mark_self_forwarded_ctrl_c();
    rubash::api::ConsoleSignalHandle::new().console_interrupt();
    if unsafe { GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0) } == 0 {
        let _ = super::take_self_forwarded_ctrl_c();
    }
    consume_first_record(conin, record_is_ctrl_c);
}

/// Remove the first queued record `matches` selects (a Ctrl+C, or
/// a Ctrl+Z for niubash#877), requeueing everything
/// else in order (the drain-and-rewrite the typeahead writeback
/// uses: `WriteConsoleInputW` only appends, so order is preserved
/// by rewriting the survivors behind nothing else pending). If the
/// foreground command already consumed the record itself, nothing
/// matches and the queue is rewritten unchanged.
fn consume_first_record(conin: HANDLE, matches: fn(&INPUT_RECORD) -> bool) {
    let mut pending: Vec<INPUT_RECORD> = Vec::new();
    loop {
        let mut count = 0u32;
        if unsafe { GetNumberOfConsoleInputEvents(conin, &mut count) } == 0 || count == 0 {
            break;
        }
        let mut batch: Vec<INPUT_RECORD> = vec![unsafe { std::mem::zeroed() }; count as usize];
        let mut read = 0u32;
        let ok = unsafe { ReadConsoleInputW(conin, batch.as_mut_ptr(), count, &mut read) };
        if ok == 0 || read == 0 {
            break;
        }
        batch.truncate(read as usize);
        pending.extend(batch);
    }
    if let Some(pos) = pending.iter().position(matches) {
        pending.remove(pos);
    }
    if !pending.is_empty() {
        unsafe {
            let mut written = 0u32;
            WriteConsoleInputW(conin, pending.as_ptr(), pending.len() as u32, &mut written);
        }
    }
}
