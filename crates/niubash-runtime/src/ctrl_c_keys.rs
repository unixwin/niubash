// Console key-record classification and Ctrl+Z / Ctrl+\ delivery state
// machines extracted from `ctrl_c.rs` (Refs #894).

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
