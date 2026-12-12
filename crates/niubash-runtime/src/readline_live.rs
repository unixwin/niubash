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

// --- Exported keymap diffs ------------------------------------------------

/// One leaf slot of an exported keymap trie.  Function slots compare by
/// pointer; macro slots compare by their byte text (`rl_macro_bind`
/// allocates a fresh C string on every bind, so pointer identity would
/// report a spurious plugin change after the host mirror rewrote the same
/// macro).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AbiSlot {
    Function(usize),
    Macro(Vec<u8>),
}

#[derive(Clone, Copy)]
struct RawEntry {
    kind: u8,
    function: usize,
}

impl RawEntry {
    fn read(map: *mut readline::KeymapEntry, key: usize) -> Self {
        // SAFETY: every map walked here is a KEYMAP_SIZE entry array owned
        // by the ABI (a built-in keymap or a libc allocation it returned).
        let entry = unsafe { ptr::read(map.add(key)) };
        Self {
            kind: entry.r#type,
            function: entry.function as usize,
        }
    }
}

fn root_map(root: usize) -> *mut readline::KeymapEntry {
    // The exported arrays live for the process lifetime.  Taking their
    // address (never a Rust reference) is the static_mut_refs-safe form.
    match root {
        ROOT_EMACS => ptr::addr_of_mut!(readline::emacs_standard_keymap).cast(),
        ROOT_VI_INSERT => ptr::addr_of_mut!(readline::vi_insertion_keymap).cast(),
        ROOT_VI_MOVEMENT => ptr::addr_of_mut!(readline::vi_movement_keymap).cast(),
        _ => ptr::null_mut(),
    }
}

fn root_mode(root: usize) -> KeymapMode {
    match root {
        ROOT_VI_INSERT => KeymapMode::ViInsert,
        ROOT_VI_MOVEMENT => KeymapMode::ViNormal,
        _ => KeymapMode::Emacs,
    }
}

fn root_keymap_name(root: usize) -> &'static str {
    match root {
        ROOT_VI_INSERT => "vi-insert",
        ROOT_VI_MOVEMENT => "vi-movement",
        _ => "emacs-standard",
    }
}

fn keymap_name_root(name: Option<&str>) -> usize {
    match name {
        Some("vi-insert") => ROOT_VI_INSERT,
        Some("vi") | Some("vi-move") | Some("vi-command") | Some("vi-movement") => ROOT_VI_MOVEMENT,
        // `emacs`, `emacs-standard`, `emacs-meta` and `emacs-ctlx`: the
        // host mirrors all four onto the single editor keymap whose keyseq
        // text carries the ESC / C-x prefix (`engine_keymap_applies`), so
        // the ABI mirror names the same one map.
        _ => ROOT_EMACS,
    }
}

fn macro_text(pointer: usize) -> Vec<u8> {
    if pointer == 0 {
        return Vec::new();
    }
    // SAFETY: an ISMACR slot holds a NUL-terminated libc allocation owned by
    // the ABI keymap; it stays valid until the slot is rebound.
    let bytes = unsafe { CStr::from_ptr(pointer as *const c_char) }.to_bytes();
    bytes.to_vec()
}

/// A byte at the last permitted depth is still a leaf. Store that byte
/// inline too, and use only the live prefix for comparisons (NUL is data).
struct KeymapLeaf {
    root: usize,
    path: [u8; MAX_KEYMAP_DEPTH + 1],
    len: usize,
    slot: AbiSlot,
}

impl KeymapLeaf {
    fn key(&self) -> (usize, &[u8]) {
        (self.root, &self.path[..self.len])
    }

    fn entry(&self) -> ((usize, &[u8]), &AbiSlot) {
        (self.key(), &self.slot)
    }
}

impl RawEntry {
    fn leaf(self) -> Option<AbiSlot> {
        if self.function == 0 {
            return None;
        }
        match self.kind {
            readline::ISFUNC => Some(AbiSlot::Function(self.function)),
            readline::ISMACR => Some(AbiSlot::Macro(macro_text(self.function))),
            _ => None,
        }
    }
}

/// Emit leaves in (root, raw byte path) order. A prefix's ANYOTHERKEY
/// shadow belongs to the prefix itself, so it precedes all descendants.
/// The root has no prefix. This keeps the walk linear even on launches
/// that never enter the editor, while still capturing macros by value.
fn collect_map(
    map: *mut readline::KeymapEntry,
    mut path: [u8; MAX_KEYMAP_DEPTH + 1],
    out: &mut Vec<KeymapLeaf>,
    root: usize,
    depth: usize,
) {
    if map.is_null() || depth > MAX_KEYMAP_DEPTH {
        return;
    }
    if depth != 0 {
        if let Some(slot) = RawEntry::read(map, readline::ANYOTHERKEY).leaf() {
            out.push(KeymapLeaf {
                root,
                path,
                len: depth,
                slot,
            });
        }
    }
    for key in 0..readline::ANYOTHERKEY {
        let entry = RawEntry::read(map, key);
        if entry.function == 0 {
            continue;
        }
        path[depth] = key as u8;
        if entry.kind == readline::ISKMAP {
            collect_map(
                entry.function as *mut readline::KeymapEntry,
                path,
                out,
                root,
                depth + 1,
            );
        } else if let Some(slot) = entry.leaf() {
            out.push(KeymapLeaf {
                root,
                path,
                len: depth + 1,
                slot,
            });
        }
    }
}

fn scan_maps() -> Vec<KeymapLeaf> {
    let roots = [ROOT_EMACS, ROOT_VI_INSERT, ROOT_VI_MOVEMENT];
    let mut out = Vec::with_capacity(roots.len() * readline::ANYOTHERKEY);
    for root in roots {
        collect_map(root_map(root), [0; MAX_KEYMAP_DEPTH + 1], &mut out, root, 0);
    }
    out
}

/// Host bindings can exceed the scanner's depth bound. Keep their full
/// paths even when there can be no matching leaf in the scanned maps.
type SlotKey = (usize, Vec<u8>);

static BASELINE: OnceLock<Vec<KeymapLeaf>> = OnceLock::new();
static INSTALLED_FINGERPRINT: Mutex<Option<u64>> = Mutex::new(None);
/// Host-owned keymap slots (engine `bind` / `bind -x` / macros / inputrc),
/// as last written into the ABI arrays.  `None` is an explicit host unbind
/// (`bind -r`), which is distinct from "the host has no opinion" (absent).
static HOST_MIRROR: Mutex<BTreeMap<SlotKey, Option<AbiSlot>>> = Mutex::new(BTreeMap::new());
/// Plugin macro binds already forwarded into the engine macro registry, so
/// the REPL does not re-register the same entry every prompt.
static FORWARDED_MACROS: Mutex<BTreeMap<SlotKey, Vec<u8>>> = Mutex::new(BTreeMap::new());

/// Capture the post-`rl_initialize` keymap state.  Must run before any rc
/// file, `enable -f`, or plugin can register a defun; the diff against this
/// snapshot is what distinguishes a plugin binding from a host default.
pub fn capture_baseline() {
    let _ = baseline();
}

fn baseline() -> &'static [KeymapLeaf] {
    // main captures eagerly, before rc and plugin writes. Retain the
    // original lazy fallback for library callers that omit that step.
    BASELINE.get_or_init(scan_maps)
}

fn pristine_slot(root: usize, path: &[u8]) -> Option<&'static AbiSlot> {
    let leaves = baseline();
    let index = leaves
        .binary_search_by(|leaf| leaf.key().cmp(&(root, path)))
        .ok()?;
    Some(&leaves[index].slot)
}

fn host_mirror() -> BTreeMap<(usize, Vec<u8>), Option<AbiSlot>> {
    HOST_MIRROR
        .lock()
        .map(|mirror| mirror.clone())
        .unwrap_or_default()
}

/// One plugin-owned key binding as the editor sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginKeyBinding {
    pub mode: KeymapMode,
    /// Reedline key units for the binding.  A Meta sequence is folded into
    /// one `ALT` combination; everything else keeps the GNU path length.
    pub keys: Vec<(KeyModifiers, KeyCode)>,
    /// `ReedlineEvent::ExecuteHostCommand` payload that dispatches it.
    pub payload: String,
}

/// One plugin-removed slot: the host mirror must drop the key the plugin
/// unbound rather than leave a stale editor binding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginKeyUnbind {
    pub mode: KeymapMode,
    pub keys: Vec<(KeyModifiers, KeyCode)>,
}

/// One plugin macro (`rl_macro_bind`): the editor has no macro storage of
/// its own, so the host routes these into the engine's macro registry, the
/// same data plane a rc `bind '"\C-t": "text"'` uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginMacroBinding {
    pub mode: KeymapMode,
    pub root: usize,
    pub path: Vec<u8>,
    /// Macro payload as GNU stores it in the keymap (post-translation raw
    /// bytes; decoded lossily for the engine's UTF-8 macro table).
    pub text: String,
    /// GNU keyseq spelling the engine registry stores (`\C-t`, `\e[A`).
    pub keyseq: String,
}

#[derive(Debug, Clone, Default)]
pub struct PluginState {
    pub fingerprint: u64,
    pub bindings: Vec<PluginKeyBinding>,
    pub unbinds: Vec<PluginKeyUnbind>,
    pub macros: Vec<PluginMacroBinding>,
}

fn hex_path(path: &[u8]) -> String {
    let mut out = String::with_capacity(path.len() * 2);
    for byte in path {
        use std::fmt::Write;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn parse_path(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    let mut path = Vec::with_capacity(hex.len() / 2);
    let bytes = hex.as_bytes();
    for pair in bytes.as_chunks::<2>().0 {
        let text = std::str::from_utf8(pair).ok()?;
        path.push(u8::from_str_radix(text, 16).ok()?);
    }
    Some(path)
}

fn payload_for(root: usize, path: &[u8]) -> String {
    format!(
        "{READLINE_ABI_HOST_COMMAND_PREFIX}{root} {}",
        hex_path(path)
    )
}

/// Parse a sentinel payload back into `(root, path)`.
pub fn parse_payload(payload: &str) -> Option<(usize, Vec<u8>)> {
    let rest = payload.strip_prefix(READLINE_ABI_HOST_COMMAND_PREFIX)?;
    let mut fields = rest.split_whitespace();
    let root = fields.next()?.parse().ok()?;
    let path = parse_path(fields.next()?)?;
    if fields.next().is_some() || path.is_empty() {
        return None;
    }
    Some((root, path))
}

/// Map a GNU raw key byte to the Reedline key the terminal delivers for it.
fn key_from_byte(byte: u8) -> (KeyModifiers, KeyCode) {
    use KeyModifiers as M;
    match byte {
        0x1b => (M::NONE, KeyCode::Esc),
        0x09 => (M::NONE, KeyCode::Tab),
        0x0d => (M::NONE, KeyCode::Enter),
        0x7f => (M::NONE, KeyCode::Backspace),
        0x00 => (M::CONTROL, KeyCode::Char('@')),
        0x01..=0x1a => (M::CONTROL, KeyCode::Char((b'a' + byte - 1) as char)),
        0x1c => (M::CONTROL, KeyCode::Char('\\')),
        0x1d => (M::CONTROL, KeyCode::Char(']')),
        0x1e => (M::CONTROL, KeyCode::Char('^')),
        0x1f => (M::CONTROL, KeyCode::Char('_')),
        0x20..=0x7e => (M::NONE, KeyCode::Char(byte as char)),
        other => (
            M::NONE,
            KeyCode::Char(char::from_u32(other as u32).unwrap_or('\u{fffd}')),
        ),
    }
}

/// Convert a raw GNU key path to Reedline key units.  A two-byte ESC path is
/// one Meta combination — that is how reedline's input layer delivers it.
fn keys_from_path(path: &[u8]) -> Option<Vec<(KeyModifiers, KeyCode)>> {
    if path.is_empty() {
        return None;
    }
    if path.len() == 2 && path[0] == 0x1b {
        let (modifiers, code) = key_from_byte(path[1]);
        return Some(vec![(modifiers | KeyModifiers::ALT, code)]);
    }
    Some(path.iter().map(|byte| key_from_byte(*byte)).collect())
}

/// Render a raw GNU key path back into the inputrc/bind spelling the engine
/// registry speaks.  `rl_untranslate_keyseq` owns the per-byte encoding
/// (`\C-x`, `\e`, `\M-~`), so the spelling round-trips through the ABI's own
/// `rl_translate_keyseq`.
fn gnu_spelling(path: &[u8]) -> String {
    let mut out = String::with_capacity(path.len() * 4);
    for byte in path {
        // SAFETY: rl_untranslate_keyseq returns a static C buffer valid
        // until the next call; it is copied out immediately.
        let pointer = unsafe { readline::rl_untranslate_keyseq(*byte as c_int) };
        if pointer.is_null() {
            continue;
        }
        let text = unsafe { CStr::from_ptr(pointer) };
        out.push_str(&text.to_string_lossy());
    }
    out
}

/// Diff the live keymaps against the pristine-defaults-plus-host-mirror
/// expectation and return the plugin-owned bindings, removed slots, macros,
/// and a fingerprint.  The fingerprint is stable across calls with no
/// keymap movement, so the REPL can rebuild only when a plugin actually
/// registered or removed something.
pub fn plugin_state() -> PluginState {
    let pristine = baseline();
    let mirror = host_mirror();
    let current = scan_maps();
    diff_maps(pristine, &mirror, &current)
}

fn diff_maps(
    pristine: &[KeymapLeaf],
    mirror: &BTreeMap<SlotKey, Option<AbiSlot>>,
    current: &[KeymapLeaf],
) -> PluginState {
    let mut defaults = pristine.iter().map(KeymapLeaf::entry).peekable();
    let mut live = current.iter().map(KeymapLeaf::entry).peekable();
    let mut host = mirror
        .iter()
        .map(|((root, path), slot)| ((*root, path.as_slice()), slot.as_ref()))
        .peekable();
    let mut state = PluginState::default();
    let mut hash = std::collections::hash_map::DefaultHasher::new();

    // All three inputs are ordered. Consume every occurrence of the
    // smallest key together, including an explicit host unbind (Some(None)).
    // Only changed slots need owned routing data.
    while let Some(key) = [
        defaults.peek().map(|e| e.0),
        live.peek().map(|e| e.0),
        host.peek().map(|e| e.0),
    ]
    .into_iter()
    .flatten()
    .min()
    {
        let default = defaults.next_if(|e| e.0 == key).map(|e| e.1);
        let before = host.next_if(|e| e.0 == key).map(|e| e.1).unwrap_or(default);
        let after = live.next_if(|e| e.0 == key).map(|e| e.1);
        if before == after {
            continue;
        }
        key.hash(&mut hash);
        let (root, path) = key;
        after.hash(&mut hash);

        let Some(keys) = keys_from_path(path) else {
            continue;
        };
        match after {
            Some(AbiSlot::Macro(text)) => state.macros.push(PluginMacroBinding {
                mode: root_mode(root),
                root,
                keyseq: gnu_spelling(path),
                text: String::from_utf8_lossy(text).into_owned(),
                path: path.to_vec(),
            }),
            Some(AbiSlot::Function(_)) => state.bindings.push(PluginKeyBinding {
                mode: root_mode(root),
                keys,
                payload: payload_for(root, path),
            }),
            None => state.unbinds.push(PluginKeyUnbind {
                mode: root_mode(root),
                keys,
            }),
        }
    }

    state.fingerprint = hash.finish();
    state
}

/// Plugin macros that still need to join the engine macro registry (a
/// plugin bound them with `rl_macro_bind` and the host has not forwarded
/// that exact text yet).  The REPL registers each one as an ordinary
/// engine `bind` macro, which both installs it in the editor keymap on the
/// next build and makes it visible to `bind -s` / `bind -p`.
pub fn plugin_macros_pending() -> Vec<PluginMacroBinding> {
    let forwarded = FORWARDED_MACROS
        .lock()
        .map(|map| map.clone())
        .unwrap_or_default();
    plugin_state()
        .macros
        .into_iter()
        .filter(|binding| {
            let text = binding.text.clone().into_bytes();
            forwarded
                .get(&(binding.root, binding.path.clone()))
                .map(Vec::as_slice)
                != Some(text.as_slice())
        })
        .collect()
}

/// Record that `plugin_macros_pending`'s entries were handed to the engine,
/// so a rejected/ignored spelling cannot cause a rebuild loop.
pub fn mark_plugin_macros_forwarded(macros: &[PluginMacroBinding]) {
    if let Ok(mut forwarded) = FORWARDED_MACROS.lock() {
        for binding in macros {
            forwarded.insert(
                (binding.root, binding.path.clone()),
                binding.text.clone().into_bytes(),
            );
        }
    }
}

/// Current plugin-state fingerprint (see [`plugin_state`]).
pub fn fingerprint() -> u64 {
    plugin_state().fingerprint
}

/// Record the keymap generation the editor was just built from.
pub fn mark_installed() {
    if let Ok(mut slot) = INSTALLED_FINGERPRINT.lock() {
        *slot = Some(fingerprint());
    }
}

/// Whether a plugin changed the keymaps since the last editor build.
pub fn is_stale() -> bool {
    let current = fingerprint();
    match INSTALLED_FINGERPRINT.lock() {
        Ok(slot) => slot.is_none_or(|installed| installed != current),
        Err(_) => true,
    }
}

// --- Host keymap -> ABI mirror --------------------------------------------

/// A C-callable body for the host commands the ABI funmap does not name.
/// `rl_function_of_keyseq` consumers see a non-null command with
/// `kind == ISFUNC`; the pointer is inert on purpose (the live editor, not
/// the ABI dispatcher, owns execution).
unsafe extern "C" fn host_command_sentinel(_count: c_int, _key: c_int) -> c_int {
    0
}

static HOST_FUNMAP_REGISTERED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

fn host_command_pointer() -> usize {
    host_command_sentinel as *const () as usize
}

fn host_function_pointer(name: &str) -> usize {
    if let Ok(cname) = CString::new(name) {
        // SAFETY: rl_named_function only reads the NUL-terminated name.
        let function = unsafe { readline::rl_named_function(cname.as_ptr()) };
        if let Some(function) = function {
            return function as usize;
        }
        // bash adds its own commands (`shell-expand-line`,
        // `glob-complete-word`, …) with rl_add_defun; the ABI funmap does
        // not know them.  Materialize the name once so a plugin that looks
        // up `rl_named_function("shell-expand-line")` gets the same slot as
        // `rl_function_of_keyseq`.
        let register = HOST_FUNMAP_REGISTERED
            .lock()
            .map(|mut names| names.insert(name.to_string()))
            .unwrap_or(false);
        if register {
            unsafe {
                readline::rl_add_defun(cname.as_ptr(), Some(host_command_sentinel), -1);
            }
        }
    }
    host_command_pointer()
}

/// Translate a GNU keyseq spelling into the raw bytes `rl_function_of_keyseq`
/// consumes, through the ABI's own inputrc translator. Production
/// mirroring reads the bind view's canonical bytes since GAP-3
/// (niubash#863); this stays for the ABI test surface, which
/// cross-checks the ABI's own translator against them.
#[cfg(test)]
fn translate_keyseq(keyseq: &str) -> Option<Vec<u8>> {
    let cseq = CString::new(keyseq).ok()?;
    let mut buffer = [0 as c_char; 256];
    let mut length: c_int = 0;
    // SAFETY: the buffer is 256 bytes (GNU MAX_KEYSEQ), and rl_translate_keyseq
    // writes at most that many plus the NUL.
    let rc =
        unsafe { readline::rl_translate_keyseq(cseq.as_ptr(), buffer.as_mut_ptr(), &mut length) };
    if rc != 0 || length <= 0 || length as usize > buffer.len() {
        return None;
    }
    Some(
        buffer[..length as usize]
            .iter()
            .map(|byte| *byte as u8)
            .collect(),
    )
}

/// Spell raw key bytes with octal escapes: every byte round-trips through
/// `rl_translate_keyseq` unchanged, including 0x80..=0xff (which the
/// `\M-` form would fold through the ESC meta prefix) and backslash.
fn octal_spelling(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 5);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(out, "\\{byte:03o}");
    }
    out
}

fn bind_raw_function(root: usize, path: &[u8], function: Option<usize>) -> bool {
    let spelling = octal_spelling(path);
    let Ok(cseq) = CString::new(spelling) else {
        return false;
    };
    let function = function.map(|pointer| {
        // SAFETY: a keymap ISFUNC slot holds an `int (*)(int, int)`; the
        // pointer came from rl_named_function, rl_add_defun or the ABI's
        // own default table.
        unsafe {
            std::mem::transmute::<usize, unsafe extern "C" fn(c_int, c_int) -> c_int>(pointer)
        }
    });
    // SAFETY: cseq is NUL-terminated; the map is one of the exported roots.
    unsafe { readline::rl_bind_keyseq_in_map(cseq.as_ptr(), function, root_map(root)) == 0 }
}

fn bind_raw_macro(root: usize, path: &[u8], text: &[u8]) -> bool {
    let spelling = octal_spelling(path);
    let payload = octal_spelling(text);
    let (Ok(cseq), Ok(cbody)) = (CString::new(spelling), CString::new(payload)) else {
        return false;
    };
    // SAFETY: both strings are NUL-terminated; rl_macro_bind copies them.
    unsafe { readline::rl_macro_bind(cseq.as_ptr(), cbody.as_ptr(), root_map(root)) == 0 }
}

/// Mirror the engine's `bind` / `bind -x` / macro / inputrc entries into the
/// exported ABI keymaps, and undo entries the host has since rebound or
/// removed.  Only *changed* host slots are written, so a plugin binding on
/// an untouched host key survives; a later host rebind of that key wins,
/// like GNU's last-write rule.
pub fn sync_host_keymap(
    entries: &[rubash::api::BindEntryView],
    removals: &[rubash::api::BindRemovalView],
) -> bool {
    let mut desired: BTreeMap<(usize, Vec<u8>), Option<AbiSlot>> = BTreeMap::new();

    // GAP-3 (niubash#863): the key paths are the bind view's
    // canonical bytes — the engine's own `keyseq_bytes` output —
    // so the ABI mirror reads the same byte entries the editor
    // bridge does instead of re-translating the written spellings
    // through `rl_translate_keyseq` here.
    for removal in removals {
        let root = keymap_name_root(Some(&removal.keymap));
        if !removal.bytes.is_empty() {
            desired.insert((root, removal.bytes.clone()), None);
        }
    }
    for entry in entries {
        let root = keymap_name_root(Some(&entry.keymap));
        if entry.bytes.is_empty() {
            continue;
        }
        let path = entry.bytes.clone();
        let value = match &entry.kind {
            rubash::api::BindKindView::Function { name } => {
                AbiSlot::Function(host_function_pointer(name))
            }
            rubash::api::BindKindView::Execute { .. } => AbiSlot::Function(host_command_pointer()),
            rubash::api::BindKindView::Macro { text } => AbiSlot::Macro(text.as_bytes().to_vec()),
            // A keymap-valued binding (ISKMAP, lib/readline/bind.c:1845)
            // has no host ABI slot of its own: mirror it as the function
            // the engine's dump face renders for that slot
            // (rl_function_dumper), so the host key still reaches
            // readline's own keymap dispatch.
            rubash::api::BindKindView::Keymap { .. } => {
                AbiSlot::Function(host_function_pointer("prefix-meta"))
            }
        };
        desired.insert((root, path), Some(value));
    }

    let Ok(mut mirror) = HOST_MIRROR.lock() else {
        return false;
    };
    let mut changed = false;

    let stale: Vec<(usize, Vec<u8>)> = mirror
        .keys()
        .filter(|key| !desired.contains_key(*key))
        .cloned()
        .collect();
    capture_baseline();
    for (root, path) in stale {
        // The host dropped its opinion about this key (a cleared `bind -r`
        // tombstone, or an entry removed from the registry): put the
        // pristine ABI default back, or unbind a slot the defaults never
        // filled.
        let applied = match pristine_slot(root, &path) {
            Some(AbiSlot::Function(function)) => bind_raw_function(root, &path, Some(*function)),
            Some(AbiSlot::Macro(text)) => bind_raw_macro(root, &path, text),
            None => bind_raw_function(root, &path, None),
        };
        if applied {
            changed = true;
        }
        mirror.remove(&(root, path));
    }

    for (key, value) in desired {
        if mirror.get(&key) == Some(&value) {
            continue;
        }
        let applied = match &value {
            Some(AbiSlot::Function(function)) => bind_raw_function(key.0, &key.1, Some(*function)),
            Some(AbiSlot::Macro(text)) => bind_raw_macro(key.0, &key.1, text),
            None => bind_raw_function(key.0, &key.1, None),
        };
        if applied {
            changed = true;
            mirror.insert(key, value);
        }
    }

    changed
}

/// The keymap name a plugin macro at `root` should be registered under.
pub fn root_keymap_for_registry(root: usize) -> &'static str {
    root_keymap_name(root)
}

fn look_up(root: usize, path: &[u8]) -> Option<usize> {
    let mut map = root_map(root);
    if map.is_null() || path.is_empty() {
        return None;
    }
    for (index, byte) in path.iter().enumerate() {
        let entry = RawEntry::read(map, *byte as usize);
        if index + 1 == path.len() {
            return (entry.kind == readline::ISFUNC && entry.function != 0)
                .then_some(entry.function);
        }
        if entry.kind != readline::ISKMAP || entry.function == 0 {
            return None;
        }
        map = entry.function as *mut readline::KeymapEntry;
    }
    None
}

/// Dispatch the plugin function for `(root, path)`.  Returns false when the
/// slot has since been unbound or changed to a macro, so the caller can
/// ignore the stale sentinel instead of firing the wrong command.
pub fn dispatch(root: usize, path: &[u8]) -> bool {
    let Some(function) = look_up(root, path) else {
        return false;
    };
    let key = path.last().copied().unwrap_or(0) as c_int;
    // SAFETY: rl_add_defun/rl_bind_key only accept a `rl_command_func_t`
    // (int (*)(int, int)), and the ABI stored exactly that pointer.
    let callback: unsafe extern "C" fn(c_int, c_int) -> c_int = unsafe {
        std::mem::transmute::<usize, unsafe extern "C" fn(c_int, c_int) -> c_int>(function)
    };
    unsafe { callback(1, key) };
    true
}

/// Flat (single-key) plugin bindings for one editor keymap.
pub(crate) fn plugin_flat_bindings(target: NativeKeymapTarget) -> Vec<PluginKeyBinding> {
    let mode = mode_for_target(target);
    plugin_state()
        .bindings
        .into_iter()
        .filter(|binding| binding.mode == mode && binding.keys.len() == 1)
        .collect()
}

/// Single-key plugin unbinds for one editor keymap.
pub(crate) fn plugin_flat_unbinds(target: NativeKeymapTarget) -> Vec<PluginKeyUnbind> {
    let mode = mode_for_target(target);
    plugin_state()
        .unbinds
        .into_iter()
        .filter(|unbind| unbind.mode == mode && unbind.keys.len() == 1)
        .collect()
}

/// Multi-key plugin unbinds for one editor keymap.  The chord layer filters
/// these out after its default/host entries are assembled.
pub(crate) fn plugin_chord_unbinds(
    target: NativeKeymapTarget,
) -> Vec<Vec<(KeyModifiers, KeyCode)>> {
    let mode = mode_for_target(target);
    plugin_state()
        .unbinds
        .into_iter()
        .filter(|unbind| unbind.mode == mode && unbind.keys.len() >= 2)
        .map(|unbind| unbind.keys)
        .collect()
}

/// Multi-key plugin bindings for one editor keymap, as the chord layer's
/// `(keys, event)` pairs.
pub(crate) fn plugin_chords(
    target: NativeKeymapTarget,
) -> Vec<(Vec<(KeyModifiers, KeyCode)>, ReedlineEvent)> {
    let mode = mode_for_target(target);
    plugin_state()
        .bindings
        .into_iter()
        .filter(|binding| binding.mode == mode && binding.keys.len() >= 2)
        .map(|binding| {
            (
                binding.keys,
                ReedlineEvent::ExecuteHostCommand(binding.payload),
            )
        })
        .collect()
}

fn mode_for_target(target: NativeKeymapTarget) -> KeymapMode {
    match target {
        NativeKeymapTarget::Emacs => KeymapMode::Emacs,
        NativeKeymapTarget::ViInsert => KeymapMode::ViInsert,
        NativeKeymapTarget::ViNormal => KeymapMode::ViNormal,
    }
}

/// Apply the flat plugin layer to a host keymap.  Called from the editor
/// build's script layer, before the user's `NIU_BINDKEYS` layer, so a user
/// binding still wins like GNU's last-write rule.
pub(crate) fn add_plugin_keybindings<S: crate::repl::KeybindingSink + ?Sized>(
    keybindings: &mut S,
    target: NativeKeymapTarget,
) {
    for unbind in plugin_flat_unbinds(target) {
        let (modifiers, code) = unbind.keys[0];
        keybindings.remove_binding(modifiers, code);
    }
    for binding in plugin_flat_bindings(target) {
        let (modifiers, code) = binding.keys[0];
        keybindings.add_binding(
            modifiers,
            code,
            ReedlineEvent::ExecuteHostCommand(binding.payload),
        );
    }
}

#[cfg(test)]
#[path = "readline_live_tests.rs"]
mod tests;
