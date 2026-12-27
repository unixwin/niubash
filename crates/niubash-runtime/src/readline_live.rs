//! Live routing between the in-process GNU readline C ABI and the editor
//! (niubash#775).
//!
//! [`readline-abi`](readline) owns the exported `rl_*` state: its
//! `rl_line_buffer`/`rl_point`/`rl_end`/`rl_mark` globals, the readline
//! state bits, and the GNU-layout keymap arrays.  Before this module the
//! exported state was standalone: a loadable builtin could read and write a
//! private buffer, but the interactive Reedline editor never saw it.
//!
//! The directions wired here are:
//!
//! * **editor → ABI** at every host boundary (`read_line` start, a `bind -x`
//!   command, a widget, an accepted line).  The live buffer/point are copied
//!   into `rl_line_buffer`/`rl_point`/`rl_end`, and `rl_readline_state` and
//!   `rl_mark` are put in their boundary shape.
//! * **ABI → editor** after any host command that touched the ABI.  The
//!   exported buffer is read back as UTF-8 (invalid bytes are clamped to the
//!   valid prefix), the editor buffer/point are updated, and an active GNU
//!   mark becomes a selection.
//!
//! Plugin key registrations (`rl_add_defun`, `rl_bind_key*`,
//! `rl_unbind_*`) land in the ABI keymap arrays, not in a Rust callback the
//! editor could observe.  [`plugin_state`] snapshots those arrays right after
//! `rl_initialize` (the baseline) and diffs them against the live arrays.  A
//! changed slot becomes a host binding to a `__niu_readline_abi` sentinel;
//! the sentinel dispatches the plugin's C function and then applies the ABI
//! buffer back to the editor.  Because Reedline keymaps are baked at editor
//! build time, the REPL compares [`fingerprint`] between prompts and rebuilds
//! losslessly (the buffer is empty at that boundary) when a plugin registered
//! or removed a binding at runtime.
//!
//! The reverse, host → ABI direction is [`sync_host_keymap`]: the engine's
//! `bind` / `bind -x` / macro / inputrc entries are written into the exported
//! keymap arrays, so a loadable builtin's `rl_function_of_keyseq[_len]` sees
//! the same keymap the editor uses.  [`plugin_state`] treats host-owned slots
//! as part of its baseline, so a host bind never looks like a plugin bind and
//! a plugin rebind of the same key still does.
//!
//! The one-shot readline controls are consumed at a host-command resume:
//! [`take_pending_input`] injects the queued key, [`take_done`] submits the
//! line, [`begin_read`] runs the hooks in GNU order, and only a fresh
//! `readline()` resets `rl_mark`/`rl_done`/`rl_pending_input` (GNU
//! `rl_initialize`).

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{CStr, CString};
use std::hash::{Hash, Hasher};
use std::os::raw::{c_char, c_int, c_ulong};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use ruline::{EditCommand, KeyCode, KeyModifiers, Reedline, ReedlineEvent};

use crate::keymap_registry::KeymapMode;
use crate::repl::NativeKeymapTarget;

/// Sentinel prefix carried by `ReedlineEvent::ExecuteHostCommand` for a key
/// a loadable builtin bound through the readline ABI.  The payload is
/// `"<root> <hex-path>"`.
pub const READLINE_ABI_HOST_COMMAND_PREFIX: &str = "__niu_readline_abi ";

const RL_STATE_READCMD: c_ulong = 0x0000_0008;
const RL_STATE_DISPATCHING: c_ulong = 0x0000_0020;
const RL_STATE_INPUTPENDING: c_ulong = 0x0002_0000;
const RL_STATE_DONE: c_ulong = 0x0200_0000;
const RL_STATE_EOF: c_ulong = 0x0800_0000;

const ROOT_EMACS: usize = 0;
const ROOT_VI_INSERT: usize = 1;
const ROOT_VI_MOVEMENT: usize = 2;

const MAX_KEYMAP_DEPTH: usize = 8;

// --- ABI state helpers ----------------------------------------------------

fn abi_line_buffer() -> *mut c_char {
    // SAFETY: reading the exported pointer is an atomic-sized read of a
    // process-wide global; callers use the result only while the ABI is not
    // being re-initialized.
    unsafe { ptr::addr_of!(readline::rl_line_buffer).read() }
}

fn abi_point() -> c_int {
    unsafe { ptr::addr_of!(readline::rl_point).read() }
}

fn abi_end() -> c_int {
    unsafe { ptr::addr_of!(readline::rl_end).read() }
}

fn abi_mark() -> c_int {
    unsafe { ptr::addr_of!(readline::rl_mark).read() }
}

fn set_abi_point(value: c_int) {
    unsafe { ptr::addr_of_mut!(readline::rl_point).write(value) };
}

fn set_abi_end(value: c_int) {
    unsafe { ptr::addr_of_mut!(readline::rl_end).write(value) };
}

fn set_abi_mark(value: c_int) {
    unsafe { ptr::addr_of_mut!(readline::rl_mark).write(value) };
}

fn set_abi_done(value: c_int) {
    unsafe { ptr::addr_of_mut!(readline::rl_done).write(value) };
}

fn set_abi_pending_input(value: c_int) {
    unsafe { ptr::addr_of_mut!(readline::rl_pending_input).write(value) };
}

fn deactivate_abi_mark() {
    // A fresh readline line starts with no active region, so an old plugin
    // selection must not leak into the new line.
    unsafe { readline::rl_deactivate_mark() };
}

fn readline_state() -> c_ulong {
    unsafe { ptr::addr_of!(readline::rl_readline_state).read() }
}

fn set_readline_state(value: c_ulong) {
    unsafe { ptr::addr_of_mut!(readline::rl_readline_state).write(value) };
}

fn add_state(bits: c_ulong) {
    set_readline_state(readline_state() | bits);
}

fn remove_state(bits: c_ulong) {
    set_readline_state(readline_state() & !bits);
}

/// Clamp a byte offset to `len` and then back to a UTF-8 character boundary.
fn clamp_boundary(text: &str, position: usize) -> usize {
    let mut position = position.min(text.len());
    while position > 0 && !text.is_char_boundary(position) {
        position -= 1;
    }
    position
}

/// Replace the exported line buffer with `text`, placing point/mark as
/// requested.  `mark == None` keeps the current exported mark (clamped).
fn write_abi_line(text: &str, point: usize, mark: Option<c_int>) {
    let bytes = text.as_bytes();
    // SAFETY: rl_extend_line_buffer grows the libc allocation used by the
    // exported pointer; all writes below stay inside the requested length.
    unsafe {
        readline::rl_extend_line_buffer(bytes.len() as c_int);
        let buffer = ptr::addr_of!(readline::rl_line_buffer).read();
        if buffer.is_null() {
            return;
        }
        // `rl_line_buffer` is `*mut c_char` and `c_char` is `u8` on Android
        // (making the cast look redundant) but `i8` on x86_64
        // Linux/macOS/Windows, where the `*mut u8` cast is required.
        #[allow(clippy::unnecessary_cast)]
        ptr::copy_nonoverlapping(bytes.as_ptr(), buffer as *mut u8, bytes.len());
        *buffer.add(bytes.len()) = 0;
    }
    let point = clamp_boundary(text, point);
    set_abi_end(bytes.len() as c_int);
    set_abi_point(point as c_int);
    let mark = match mark {
        Some(value) => value.clamp(-1, bytes.len() as c_int),
        None => abi_mark().clamp(-1, bytes.len() as c_int),
    };
    set_abi_mark(mark);
}

/// A copy of the exported line state (the unit plugin mutations are detected
/// against).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AbiLineSnapshot {
    pub text: String,
    pub point: usize,
    pub end: usize,
    pub mark: c_int,
}

/// Read the exported line as UTF-8.  A plugin is a C caller: a malformed
/// byte sequence is not allowed to poison the Rust editor, so only the valid
/// prefix is adopted (the same clamp the editor applies on write-back).
fn read_abi_line() -> AbiLineSnapshot {
    let end = abi_end().max(0) as usize;
    let buffer = abi_line_buffer();
    let mut text = String::new();
    if !buffer.is_null() && end > 0 {
        // SAFETY: rl_end is the number of valid bytes in rl_line_buffer and
        // the ABI always keeps a trailing NUL.
        let bytes = unsafe { std::slice::from_raw_parts(buffer as *const u8, end) };
        text = match std::str::from_utf8(bytes) {
            Ok(valid) => valid.to_string(),
            Err(error) => {
                let valid = &bytes[..error.valid_up_to()];
                String::from_utf8_lossy(valid).into_owned()
            }
        };
    }
    let point = clamp_boundary(&text, abi_point().max(0) as usize);
    let mark = abi_mark().clamp(-1, text.len() as c_int);
    let end = text.len();
    AbiLineSnapshot {
        text,
        point,
        end,
        mark,
    }
}

/// Copy the live editor state into the exported ABI globals.  This is the
/// editor → ABI half of the boundary bridge.
pub fn sync_editor_to_abi(buffer: &str, point: usize, mark: Option<c_int>) {
    write_abi_line(buffer, point, mark);
}

/// Apply the exported ABI line back to the live editor.  Returns whether the
/// editor buffer changed.  An active GNU mark is represented as a selection;
/// otherwise the point is restored without selecting.
pub fn sync_abi_to_editor(line_editor: &mut Reedline) -> bool {
    let snapshot = read_abi_line();
    let mut changed = false;

    if line_editor.current_buffer_contents() != snapshot.text {
        line_editor.run_edit_commands(&[
            EditCommand::Clear,
            EditCommand::InsertString(snapshot.text.clone()),
        ]);
        changed = true;
    }

    let mark_active = unsafe { readline::rl_mark_active_p() != 0 };
    let current_point = line_editor.current_insertion_point();
    if mark_active && snapshot.mark >= 0 && snapshot.mark as usize != snapshot.point {
        line_editor.run_edit_commands(&[
            EditCommand::MoveToPosition {
                position: snapshot.mark as usize,
                select: false,
            },
            EditCommand::MoveToPosition {
                position: snapshot.point,
                select: true,
            },
        ]);
        changed = true;
    } else if current_point != snapshot.point {
        line_editor.run_edit_commands(&[EditCommand::MoveToPosition {
            position: snapshot.point,
            select: false,
        }]);
        changed = true;
    }

    // Canonicalize the exported globals to what the editor actually adopted
    // (the plugin may have written a non-boundary point or an invalid tail).
    set_abi_end(snapshot.end as c_int);
    set_abi_point(snapshot.point as c_int);
    changed
}

/// Snapshot the exported line before a host command so the REPL can tell
/// whether the command (or a plugin it invoked) mutated it.
pub fn snapshot_abi_line() -> AbiLineSnapshot {
    read_abi_line()
}

pub fn abi_line_changed(before: &AbiLineSnapshot) -> bool {
    read_abi_line() != *before
}

/// A readline line is in progress (GNU: between `readline()`'s
/// `rl_initialize()` and its return).  A host-command keypress suspends
/// and resumes the editor *inside* one line, so the boundary code must
/// tell a resume apart from a fresh prompt: only a fresh `readline()`
/// resets `rl_done`/`rl_pending_input`/the mark, exactly like GNU's
/// `rl_initialize` (readline.c:1224); a resume consumes them instead.
static LINE_OPEN: AtomicBool = AtomicBool::new(false);
static STARTUP_HOOK_RUN: AtomicBool = AtomicBool::new(false);

/// Boundary entered just before the editor reads a line: mirror the live
/// buffer, set the prompt, run the readline hooks, and reset the one-shot
/// state only when this is a fresh `readline()` (not a host-command
/// resume).
pub fn begin_read(line_editor: &mut Reedline, prompt: &str) {
    if let Ok(prompt) = CString::new(prompt) {
        // SAFETY: rl_set_prompt copies the NUL-terminated string.  GNU
        // sets the prompt before `rl_initialize` (readline.c:377-379).
        unsafe { readline::rl_set_prompt(prompt.as_ptr()) };
    }
    let fresh_line = !LINE_OPEN.swap(true, Ordering::SeqCst);
    let buffer = line_editor.current_buffer_contents().to_string();
    let point = line_editor.current_insertion_point();
    if fresh_line {
        // GNU `_rl_init_line_state`: point = end = mark = 0, then
        // `rl_deactivate_mark` (readline.c:444, 781).
        sync_editor_to_abi(&buffer, point, Some(0));
        deactivate_abi_mark();
        set_abi_pending_input(0);
        reset_pending_key_state();
        set_abi_done(0);
        remove_state(RL_STATE_DONE | RL_STATE_EOF | RL_STATE_INPUTPENDING);
    } else {
        // Resume inside the same line: keep the plugin's mark alive and
        // carry a live editor selection back into `rl_mark`.
        let mark = line_editor
            .current_selection()
            .map(|(start, _)| start as c_int);
        sync_editor_to_abi(&buffer, point, mark);
    }
    add_state(RL_STATE_READCMD);

    // GNU ordering (readline.c:425-472): rl_initialize → startup hook →
    // deactivate mark → prompt display → pre-input hook → read the first
    // key.  A hook may edit `rl_line_buffer`, so write the result back to
    // the live editor before it starts reading.
    if fresh_line {
        // One `readline()` call per line, including PS2 continuation
        // prompts; a host-command resume stays inside the same call and
        // must not re-run the hooks.
        let before = read_abi_line();
        run_startup_hook_once();
        run_pre_input_hook();
        if read_abi_line() != before {
            sync_abi_to_editor(line_editor);
        }
    }
}

fn run_startup_hook_once() {
    if STARTUP_HOOK_RUN.swap(true, Ordering::SeqCst) {
        return;
    }
    // SAFETY: reading a function-pointer global; the hook is a C callback
    // the host process installed and owns.
    let hook = unsafe { ptr::addr_of!(readline::rl_startup_hook).read() };
    if let Some(hook) = hook {
        unsafe { hook() };
    }
}

fn run_pre_input_hook() {
    // SAFETY: same contract as the startup hook; GNU runs it before every
    // line (readline.c:471).
    let hook = unsafe { ptr::addr_of!(readline::rl_pre_input_hook).read() };
    if let Some(hook) = hook {
        unsafe { hook() };
    }
}

/// Consume `rl_pending_input`: the plugin-queued key is returned once and
/// the global cleared, the GNU `rl_read_key` behaviour (input.c:786-790).
pub fn take_pending_input() -> Option<c_int> {
    let value = unsafe { ptr::addr_of!(readline::rl_pending_input).read() };
    if value == 0 {
        return None;
    }
    set_abi_pending_input(0);
    remove_state(RL_STATE_INPUTPENDING);
    Some(value)
}

/// Consume `rl_done`: a plugin that set it asked readline to return the
/// current line immediately.
pub fn take_done() -> bool {
    let value = unsafe { ptr::addr_of!(readline::rl_done).read() };
    if value == 0 {
        return false;
    }
    set_abi_done(0);
    true
}

/// Bytes of a multi-byte character a plugin queued one
/// `rl_pending_input` at a time, held until the sequence completes
/// (niubash#851). GNU's buffer is bytes, so a lead byte is simply the
/// first byte of the character; the editor's buffer is a `String`,
/// so the bytes are reassembled here instead of being dropped.
/// Reset at every fresh `readline()` (`begin_read`), like
/// `rl_pending_input` itself.
static PENDING_RAW_BYTES: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// An ESC queued as `rl_pending_input` is GNU's meta prefix, not a
/// key of its own (niubash#851): it arms this flag and the NEXT
/// pending key dispatches as Alt+key through the GNU meta defaults
/// ([`meta_pending_command`]). Before the fix the ESC fell into the
/// unmapped arm and vanished, taking the Alt+key binding with it.
static PENDING_META: AtomicBool = AtomicBool::new(false);

/// Drop the held pending-key state (a fresh `readline()` boundary).
fn reset_pending_key_state() {
    if let Ok(mut held) = PENDING_RAW_BYTES.lock() {
        held.clear();
    }
    PENDING_META.store(false, Ordering::SeqCst);
}

/// The GNU emacs-meta defaults for a key arriving after an ESC
/// prefix (lib/readline/emacs_keymap.c): word motion/kill/case and
/// yank-pop. A meta key with no default here returns `None` — GNU
/// rings the bell for it; the ESC was still consumed as a prefix,
/// which is the observable difference from dropping it.
fn meta_pending_command(byte: u8) -> Option<EditCommand> {
    match byte {
        b'b' => Some(EditCommand::MoveWordLeft { select: false }),
        b'f' => Some(EditCommand::MoveWordRight { select: false }),
        b'd' => Some(EditCommand::CutWordRight),
        0x7f => Some(EditCommand::CutWordLeft),
        b'u' => Some(EditCommand::UppercaseWord),
        b'l' => Some(EditCommand::LowercaseWord),
        b'c' => Some(EditCommand::CapitalizeWord),
        b't' => Some(EditCommand::SwapWords),
        b'y' => Some(EditCommand::YankPop),
        _ => None,
    }
}

/// Insert the held raw bytes into the editor, decoding what has
/// accumulated: a complete UTF-8 sequence inserts its character(s);
/// an incomplete tail stays held for the next pending byte; invalid
/// bytes flush lossy (the replacement character) instead of being
/// silently lost (niubash#851).
fn flush_pending_raw_bytes(line_editor: &mut Reedline, final_flush: bool) {
    let mut held = match PENDING_RAW_BYTES.lock() {
        Ok(held) => held,
        Err(_) => return,
    };
    if held.is_empty() {
        return;
    }
    match std::str::from_utf8(&held) {
        Ok(_) => {
            let text = String::from_utf8_lossy(&held).into_owned();
            held.clear();
            drop(held);
            line_editor.run_edit_commands(&[EditCommand::InsertString(text)]);
        }
        Err(err) if err.error_len().is_none() && !final_flush => {
            // Incomplete multi-byte tail: keep holding.
        }
        Err(_) => {
            let text = String::from_utf8_lossy(&held).into_owned();
            held.clear();
            drop(held);
            line_editor.run_edit_commands(&[EditCommand::InsertString(text)]);
        }
    }
}

/// Inject one plugin-queued key into the live editor.  Returns the line
/// when the key accepts it (`rl_pending_input = '\r'`), mirroring
/// `rl_read_key` → keymap dispatch for the common editing keys.  The
/// pinned Reedline exposes no public event-injection entry point, so the
/// keys readline dispatches through its default map are replayed as the
/// equivalent `EditCommand` here (see docs/audit/readline-live-abi.md).
pub fn apply_pending_key(line_editor: &mut Reedline, key: c_int) -> Option<String> {
    let byte = u8::try_from(key).ok()?;
    // ESC arms the meta prefix (niubash#851); the next key dispatches
    // through the meta defaults. A second ESC simply re-arms. A
    // high byte after ESC has no meta default and falls through to
    // the raw-byte path below.
    if PENDING_META.swap(false, Ordering::SeqCst) && byte < 0x80 && byte != 0x1b {
        if let Some(command) = meta_pending_command(byte) {
            line_editor.run_edit_commands(&[command]);
        }
        let buffer = line_editor.current_buffer_contents().to_string();
        let point = line_editor.current_insertion_point();
        sync_editor_to_abi(&buffer, point, None);
        return None;
    }
    if byte == 0x1b {
        PENDING_META.store(true, Ordering::SeqCst);
        return None;
    }
    if byte >= 0x80 {
        // niubash#851: GNU passes the byte through as a raw byte of
        // the buffer; reassemble the character here (see
        // PENDING_RAW_BYTES) instead of dropping every byte ≥ 0x80.
        if let Ok(mut held) = PENDING_RAW_BYTES.lock() {
            held.push(byte);
        }
        flush_pending_raw_bytes(line_editor, false);
        let buffer = line_editor.current_buffer_contents().to_string();
        let point = line_editor.current_insertion_point();
        sync_editor_to_abi(&buffer, point, None);
        return None;
    }
    // An ASCII/control key after a held raw tail: the tail can no
    // longer complete, so flush it lossy before this key (byte order
    // is preserved) rather than dropping it.
    flush_pending_raw_bytes(line_editor, true);
    if byte == b'\r' || byte == b'\n' {
        return Some(line_editor.current_buffer_contents().to_string());
    }
    let command = match byte {
        0x00 => {
            // set-mark: GNU C-@ / C-SPC starts an active region at point.
            unsafe {
                readline::rl_set_mark(1, 0);
                readline::rl_activate_mark();
            }
            None
        }
        0x01 => Some(EditCommand::MoveToLineStart { select: false }),
        0x02 => Some(EditCommand::MoveLeft { select: false }),
        0x04 => Some(EditCommand::Delete),
        0x05 => Some(EditCommand::MoveToLineEnd { select: false }),
        0x06 => Some(EditCommand::MoveRight { select: false }),
        0x08 | 0x7f => Some(EditCommand::Backspace),
        0x09 => Some(EditCommand::Complete),
        0x0b => Some(EditCommand::CutToLineEnd),
        0x14 => Some(EditCommand::SwapGraphemes),
        0x15 => Some(EditCommand::CutFromLineStart),
        0x17 => Some(EditCommand::CutWordLeft),
        0x19 => Some(EditCommand::Yank),
        0x1f => Some(EditCommand::Undo),
        0x20..=0x7e => Some(EditCommand::InsertChar(byte as char)),
        _ => None,
    };
    if let Some(command) = command {
        line_editor.run_edit_commands(&[command]);
    }
    let buffer = line_editor.current_buffer_contents().to_string();
    let point = line_editor.current_insertion_point();
    sync_editor_to_abi(&buffer, point, None);
    None
}

/// Boundary after a line was accepted: the submitted text stays visible to a
/// command/plugin running after readline returns, exactly as GNU keeps the
/// accepted line in `rl_line_buffer` until the next `readline()` call.  A
/// live selection's anchor becomes `rl_mark` (GNU does not reset it on
/// accept), and the next fresh line resets it like `rl_initialize`.
pub fn finish_accepted(line: &str, mark: Option<c_int>) {
    sync_editor_to_abi(line, line.len(), Some(mark.unwrap_or(0)));
    LINE_OPEN.store(false, Ordering::SeqCst);
    set_abi_pending_input(0);
    remove_state(RL_STATE_READCMD | RL_STATE_DISPATCHING);
    add_state(RL_STATE_DONE);
    set_abi_done(1);
}

/// Boundary after Ctrl-C/Ctrl-D/eof: the line was abandoned.
pub fn finish_abandoned() {
    sync_editor_to_abi("", 0, Some(0));
    deactivate_abi_mark();
    LINE_OPEN.store(false, Ordering::SeqCst);
    set_abi_pending_input(0);
    remove_state(RL_STATE_READCMD | RL_STATE_DISPATCHING);
    add_state(RL_STATE_DONE);
    set_abi_done(1);
}

/// Bracket a plugin callback with GNU's `RL_STATE_DISPATCHING` bit.  A
/// plugin that inspects the state while running sees what readline would
/// show during command dispatch.
pub fn dispatch_state_begin() {
    add_state(RL_STATE_DISPATCHING);
}

pub fn dispatch_state_end() {
    remove_state(RL_STATE_DISPATCHING);
}

include!("readline_live_keymap.rs");

#[cfg(test)]
#[path = "readline_live_tests.rs"]
mod tests;
