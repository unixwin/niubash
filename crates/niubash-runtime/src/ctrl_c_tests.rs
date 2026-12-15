mod ctrl_c_record_tests {
    use super::super::is_ctrl_c_key_record;

    const LEFT_CTRL: u32 = 0x0008;
    const RIGHT_CTRL: u32 = 0x0004;
    const SHIFT: u32 = 0x0010;

    #[test]
    fn etx_unit_is_ctrl_c() {
        assert!(is_ctrl_c_key_record(true, true, 0x03, 0x43, LEFT_CTRL));
        // Even with no modifier bits recorded, the ETX unit alone is
        // the byte a terminal sends for the chord.
        assert!(is_ctrl_c_key_record(true, true, 0x03, 0, 0));
    }

    #[test]
    fn injected_c_key_with_ctrl_is_ctrl_c() {
        // WriteConsoleInputW harness shape: 'C' VK + Ctrl, NUL char.
        assert!(is_ctrl_c_key_record(true, true, 0, 0x43, LEFT_CTRL));
        assert!(is_ctrl_c_key_record(true, true, 0, 0x43, RIGHT_CTRL));
        // Writers that fill the char unit: 'C' (shiftless press still
        // reports the uppercase unit when CapsLock/Shift is involved in
        // the writer's table) and 'c'.
        assert!(is_ctrl_c_key_record(true, true, 0x43, 0x43, LEFT_CTRL));
        assert!(is_ctrl_c_key_record(true, true, 0x63, 0x43, LEFT_CTRL));
    }

    #[test]
    fn plain_and_shifted_c_are_not_ctrl_c() {
        assert!(!is_ctrl_c_key_record(true, true, 0x63, 0x43, 0));
        assert!(!is_ctrl_c_key_record(true, true, 0x43, 0x43, SHIFT));
        // Ctrl+Shift+C is the terminal's copy chord, not an interrupt.
        assert!(!is_ctrl_c_key_record(
            true,
            true,
            0x43,
            0x43,
            LEFT_CTRL | SHIFT
        ));
    }

    #[test]
    fn release_and_non_key_records_are_not_ctrl_c() {
        assert!(!is_ctrl_c_key_record(true, false, 0x03, 0x43, LEFT_CTRL));
        assert!(!is_ctrl_c_key_record(false, true, 0x03, 0x43, LEFT_CTRL));
    }

    #[test]
    fn issue877_ctrl_z_record_shapes() {
        use super::super::is_ctrl_z_key_record;
        // SUB unit: what the console reports for a real Ctrl+Z press.
        assert!(is_ctrl_z_key_record(true, true, 0x1a, 0x5A, LEFT_CTRL));
        assert!(is_ctrl_z_key_record(true, true, 0x1a, 0, 0));
        // Injector shapes: 'Z' VK + Ctrl, char unit NUL / 'Z' / 'z'.
        assert!(is_ctrl_z_key_record(true, true, 0, 0x5A, LEFT_CTRL));
        assert!(is_ctrl_z_key_record(true, true, 0, 0x5A, RIGHT_CTRL));
        assert!(is_ctrl_z_key_record(true, true, 0x5A, 0x5A, LEFT_CTRL));
        assert!(is_ctrl_z_key_record(true, true, 0x7A, 0x5A, LEFT_CTRL));
        // Not ^Z: plain/shifted z, Ctrl+Shift+Z, releases, non-key
        // records, and the Ctrl+C shapes.
        assert!(!is_ctrl_z_key_record(true, true, 0x7A, 0x5A, 0));
        assert!(!is_ctrl_z_key_record(true, true, 0x5A, 0x5A, SHIFT));
        assert!(!is_ctrl_z_key_record(
            true,
            true,
            0x5A,
            0x5A,
            LEFT_CTRL | SHIFT
        ));
        assert!(!is_ctrl_z_key_record(true, false, 0x1a, 0x5A, LEFT_CTRL));
        assert!(!is_ctrl_z_key_record(false, true, 0x1a, 0x5A, LEFT_CTRL));
        assert!(!is_ctrl_z_key_record(true, true, 0x03, 0x43, LEFT_CTRL));
        assert!(!is_ctrl_c_key_record(true, true, 0x1a, 0x5A, LEFT_CTRL));
    }

    #[test]
    fn issue877_ctrl_z_raw_mode_record_is_the_programs_data() {
        // #724 gate: processed input off -> never offered.
        use super::super::{CtrlZDelivery, CtrlZStep};
        let mut delivery = CtrlZDelivery::default();
        let now = std::time::Instant::now();
        assert_eq!(delivery.step(true, false, now), CtrlZStep::Idle);
        assert_eq!(delivery.step(false, true, now), CtrlZStep::Idle);
        assert_eq!(delivery.step(true, true, now), CtrlZStep::Offer);
    }

    #[test]
    fn issue877_ctrl_z_refusal_retries_within_grace_then_holds() {
        use super::super::{CtrlZDelivery, CtrlZStep};
        let mut delivery = CtrlZDelivery::default();
        let t0 = std::time::Instant::now();
        assert_eq!(delivery.step(true, true, t0), CtrlZStep::Offer);
        delivery.offered(false, t0);
        // Inside the grace window (the command's spawn race): re-offer.
        let t1 = t0 + CtrlZDelivery::GRACE / 2;
        assert_eq!(delivery.step(true, true, t1), CtrlZStep::Offer);
        delivery.offered(false, t1);
        // Past it, measured from the FIRST refusal: hold, no re-offer.
        let t2 = t0 + CtrlZDelivery::GRACE;
        assert_eq!(delivery.step(true, true, t2), CtrlZStep::Hold);
        // Once the record left the queue the refusal is forgotten; a
        // new ^Z is offered afresh.
        assert_eq!(delivery.step(false, true, t2), CtrlZStep::Idle);
        assert_eq!(delivery.step(true, true, t2), CtrlZStep::Offer);
    }

    #[test]
    fn issue877_ctrl_z_accepted_delivery_keeps_watching() {
        // Not one-shot: an accepted ^Z resets the state, so a later ^Z
        // in the same line (the next command) is offered again.
        use super::super::{CtrlZDelivery, CtrlZStep};
        let mut delivery = CtrlZDelivery::default();
        let t0 = std::time::Instant::now();
        assert_eq!(delivery.step(true, true, t0), CtrlZStep::Offer);
        delivery.offered(true, t0);
        let later = t0 + CtrlZDelivery::GRACE * 4;
        assert_eq!(delivery.step(true, true, later), CtrlZStep::Offer);
    }

    #[test]
    fn issue1215_ctrl_quit_record_shapes() {
        use super::super::{is_ctrl_quit_key_record, is_ctrl_z_key_record};
        // FS unit: what the console reports for a real Ctrl+\ press.
        assert!(is_ctrl_quit_key_record(true, true, 0x1c, 0xDC, LEFT_CTRL));
        assert!(is_ctrl_quit_key_record(true, true, 0x1c, 0, 0));
        // Injector shapes: the backslash key (VK_OEM_5) + Ctrl, char
        // unit NUL or the backslash itself.
        assert!(is_ctrl_quit_key_record(true, true, 0, 0xDC, LEFT_CTRL));
        assert!(is_ctrl_quit_key_record(true, true, 0, 0xDC, RIGHT_CTRL));
        assert!(is_ctrl_quit_key_record(true, true, 0x5C, 0xDC, LEFT_CTRL));
        // Not Ctrl+\: plain/shifted backslash (the layout's `|` is not
        // this chord), Ctrl+Shift+\, releases, non-key records, and
        // the Ctrl+C / Ctrl+Z shapes.
        assert!(!is_ctrl_quit_key_record(true, true, 0x5C, 0xDC, 0));
        assert!(!is_ctrl_quit_key_record(true, true, 0x7C, 0xDC, 0));
        assert!(!is_ctrl_quit_key_record(true, true, 0x5C, 0xDC, SHIFT));
        assert!(!is_ctrl_quit_key_record(
            true,
            true,
            0x5C,
            0xDC,
            LEFT_CTRL | SHIFT
        ));
        assert!(!is_ctrl_quit_key_record(true, false, 0x1c, 0xDC, LEFT_CTRL));
        assert!(!is_ctrl_quit_key_record(false, true, 0x1c, 0xDC, LEFT_CTRL));
        assert!(!is_ctrl_quit_key_record(true, true, 0x03, 0x43, LEFT_CTRL));
        assert!(!is_ctrl_quit_key_record(true, true, 0x1a, 0x5A, LEFT_CTRL));
        assert!(!is_ctrl_c_key_record(true, true, 0x1c, 0xDC, LEFT_CTRL));
        assert!(!is_ctrl_z_key_record(true, true, 0x1c, 0xDC, LEFT_CTRL));
    }

    #[test]
    fn issue1215_ctrl_quit_raw_mode_record_is_the_programs_data() {
        // #724 gate: processed input off -> never offered.
        use super::super::{CtrlQuitDelivery, CtrlQuitStep};
        let mut delivery = CtrlQuitDelivery::default();
        let now = std::time::Instant::now();
        assert_eq!(delivery.step(true, false, now), CtrlQuitStep::Idle);
        assert_eq!(delivery.step(false, true, now), CtrlQuitStep::Idle);
        assert_eq!(delivery.step(true, true, now), CtrlQuitStep::Offer);
    }

    #[test]
    fn issue1215_ctrl_quit_refusal_retries_within_grace_then_holds() {
        // The engine refuses while no quit window is open (the shell
        // holds the terminal — GNU's interactive SIG_IGN). The spawn
        // race gets the same grace the ^Z leg uses; past it the
        // refused press is held for its eventual reader.
        use super::super::{CtrlQuitDelivery, CtrlQuitStep};
        let mut delivery = CtrlQuitDelivery::default();
        let t0 = std::time::Instant::now();
        assert_eq!(delivery.step(true, true, t0), CtrlQuitStep::Offer);
        delivery.offered(false, t0);
        // Inside the grace window (the command's spawn race): re-offer.
        let t1 = t0 + CtrlQuitDelivery::GRACE / 2;
        assert_eq!(delivery.step(true, true, t1), CtrlQuitStep::Offer);
        delivery.offered(false, t1);
        // Past it, measured from the FIRST refusal: hold, no re-offer.
        let t2 = t0 + CtrlQuitDelivery::GRACE;
        assert_eq!(delivery.step(true, true, t2), CtrlQuitStep::Hold);
        // Once the record left the queue the refusal is forgotten; a
        // new Ctrl-\ is offered afresh.
        assert_eq!(delivery.step(false, true, t2), CtrlQuitStep::Idle);
        assert_eq!(delivery.step(true, true, t2), CtrlQuitStep::Offer);
    }

    #[test]
    fn issue1215_ctrl_quit_accepted_delivery_keeps_watching() {
        // Not one-shot: an accepted Ctrl-\ dies with its window (the
        // engine's wait that took the request), so the state resets and
        // a later Ctrl-\ in the same line (the next command's wait) is
        // offered again.
        use super::super::{CtrlQuitDelivery, CtrlQuitStep};
        let mut delivery = CtrlQuitDelivery::default();
        let t0 = std::time::Instant::now();
        assert_eq!(delivery.step(true, true, t0), CtrlQuitStep::Offer);
        delivery.offered(true, t0);
        let later = t0 + CtrlQuitDelivery::GRACE * 4;
        assert_eq!(delivery.step(true, true, later), CtrlQuitStep::Offer);
    }

    #[test]
    fn foreground_watch_arm_is_inert_without_a_console() {
        // Test processes run with redirected stdin: arming must be a
        // silent no-op and dropping must not hang.
        let _watch = super::super::ForegroundWatch::arm();
        let _watch = super::super::ForegroundWatch::arm();
    }

    #[test]
    fn issue724_raw_mode_record_is_the_foreground_programs_data() {
        // A raw-mode foreground program (ssh/vim/less class) disabled
        // processed input precisely to consume 0x03 itself; a queued
        // Ctrl+C record is its input and must not earn a synthesized
        // delivery.
        assert!(!super::super::queued_ctrl_c_earns_synthesized_delivery(
            true, false
        ));
    }

    #[test]
    fn issue669_processed_mode_record_still_earns_delivery() {
        // The #669 shape is unchanged: processed input on, yet a
        // record sits queued — the server synthesis was bypassed and
        // the delivery is owed. A non-Ctrl+C record never earns one.
        assert!(super::super::queued_ctrl_c_earns_synthesized_delivery(
            true, true
        ));
        assert!(!super::super::queued_ctrl_c_earns_synthesized_delivery(
            false, true
        ));
        assert!(!super::super::queued_ctrl_c_earns_synthesized_delivery(
            false, false
        ));
    }

    #[test]
    fn issue971_close_logoff_shutdown_request_session_end() {
        use super::super::{
            classify_console_control_event, ConsoleControlAction::*, CTRL_CLOSE_EVENT,
            CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT,
        };
        // The named codes carry the real Win32 values on both
        // platforms (the windows_sys names on Windows, the shadow
        // constants above off it): CLOSE = 2, LOGOFF = 5,
        // SHUTDOWN = 6.
        assert_eq!(CTRL_CLOSE_EVENT, 2);
        assert_eq!(CTRL_LOGOFF_EVENT, 5);
        assert_eq!(CTRL_SHUTDOWN_EVENT, 6);
        // Literal event codes as well, so the classification table
        // is pinned even if a name could drift: 2/5/6 request the
        // session end. (2 is CTRL_CLOSE_EVENT — an earlier draft
        // of this test asserted it kept going under a wrong
        // BREAK = 2 label; on Windows that assertion is false.)
        assert_eq!(classify_console_control_event(2), RequestSessionEnd);
        assert_eq!(classify_console_control_event(5), RequestSessionEnd);
        assert_eq!(classify_console_control_event(6), RequestSessionEnd);
        assert_eq!(
            classify_console_control_event(CTRL_CLOSE_EVENT),
            RequestSessionEnd
        );
        assert_eq!(
            classify_console_control_event(CTRL_LOGOFF_EVENT),
            RequestSessionEnd
        );
        assert_eq!(
            classify_console_control_event(CTRL_SHUTDOWN_EVENT),
            RequestSessionEnd
        );
    }

    #[test]
    fn issue971_ctrl_c_break_and_unknown_keep_going() {
        use super::super::{classify_console_control_event, ConsoleControlAction::*, CTRL_C_EVENT};
        // CTRL_C_EVENT is really 0, on both platforms (shadow
        // constants above; windows_sys names on Windows). The
        // handler intercepts C before the classifier runs, and the
        // classifier itself never requests a session end for it.
        assert_eq!(CTRL_C_EVENT, 0);
        assert_eq!(classify_console_control_event(CTRL_C_EVENT), KeepGoing);
        assert_eq!(classify_console_control_event(0), KeepGoing);
        // CTRL_BREAK_EVENT = 1: out of scope for #971, unchanged.
        assert_eq!(classify_console_control_event(1), KeepGoing);
        // 3 names no Win32 console event; unknown codes pass
        // through to the default handler, unchanged.
        assert_eq!(classify_console_control_event(3), KeepGoing);
        assert_eq!(classify_console_control_event(7), KeepGoing);
        assert_eq!(classify_console_control_event(u32::MAX), KeepGoing);
    }

    #[test]
    fn issue971_close_state_request_is_one_shot_and_waitable() {
        use super::super::ConsoleCloseState;
        use std::time::Duration;
        let state = ConsoleCloseState::new();
        assert!(!state.is_requested());
        // A wait with nothing requested times out instead of hanging.
        assert!(!state.wait_done(Duration::from_millis(1)));
        // The first request wins; a second event does not re-arm.
        assert!(state.request());
        assert!(!state.request());
        assert!(state.is_requested());
        // Completion unblocks a waiter immediately.
        let state = std::sync::Arc::new(state);
        let waiter = std::sync::Arc::clone(&state);
        let done = std::thread::spawn(move || waiter.wait_done(Duration::from_secs(5)));
        std::thread::sleep(Duration::from_millis(10));
        state.notify_done();
        assert!(done.join().unwrap());
        assert!(state.wait_done(Duration::from_millis(1)));
    }

    #[test]
    fn issue971_session_end_flush_handle_is_send_and_sync() {
        // The handler thread runs the fallback flush off the REPL
        // thread, so the handle must cross threads.
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<crate::history::SessionEndFlushHandle>();
    }

    #[test]
    fn issue1146_set_prompt_read_active_clears_stale_ctrl_c_latch() {
        #[cfg(windows)]
        {
            super::super::CTRL_C_RECEIVED.store(true, std::sync::atomic::Ordering::SeqCst);
            super::super::set_prompt_read_active(true);
            assert!(!super::super::consume_ctrl_c());
            super::super::set_prompt_read_active(false);
        }
        #[cfg(not(windows))]
        {
            super::super::set_prompt_read_active(true);
            assert!(!super::super::consume_ctrl_c());
            super::super::set_prompt_read_active(false);
        }
    }
}
