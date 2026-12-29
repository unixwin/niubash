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
