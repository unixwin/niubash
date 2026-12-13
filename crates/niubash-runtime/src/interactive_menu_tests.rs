mod tests {
    use super::super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn release_events_are_ignored() {
        // Windows reports Press + Release for every keystroke; handling both
        // would move the cursor twice and let a key-up confirm the next menu.
        {
            let kind = KeyEventKind::Release;
            let ev = KeyEvent::new_with_kind(KeyCode::Down, KeyModifiers::NONE, kind);
            assert_eq!(key_action(&ev, 0, 3), MenuAction::Ignore);
            let ev = KeyEvent::new_with_kind(KeyCode::Enter, KeyModifiers::NONE, kind);
            assert_eq!(key_action(&ev, 0, 3), MenuAction::Ignore);
        }
    }

    #[test]
    fn arrow_press_moves_once() {
        assert_eq!(key_action(&key(KeyCode::Down), 0, 3), MenuAction::MoveTo(1));
        assert_eq!(key_action(&key(KeyCode::Up), 2, 3), MenuAction::MoveTo(1));
        // Holding a key repeats it; repeats should still navigate.
        let ev = KeyEvent::new_with_kind(KeyCode::Down, KeyModifiers::NONE, KeyEventKind::Repeat);
        assert_eq!(key_action(&ev, 0, 3), MenuAction::MoveTo(1));
    }

    #[test]
    fn arrows_clamp_at_edges() {
        assert_eq!(key_action(&key(KeyCode::Up), 0, 3), MenuAction::MoveTo(0));
        assert_eq!(key_action(&key(KeyCode::Down), 2, 3), MenuAction::MoveTo(2));
    }

    #[test]
    fn enter_confirms_and_esc_uses_default() {
        assert_eq!(key_action(&key(KeyCode::Enter), 1, 3), MenuAction::Confirm);
        assert_eq!(key_action(&key(KeyCode::Esc), 1, 3), MenuAction::UseDefault);
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(key_action(&ctrl_c, 1, 3), MenuAction::Abort);
    }

    #[test]
    fn digits_jump_to_option() {
        assert_eq!(
            key_action(&key(KeyCode::Char('2')), 0, 3),
            MenuAction::MoveTo(1)
        );
        assert_eq!(
            key_action(&key(KeyCode::Char('9')), 0, 3),
            MenuAction::Ignore
        );
        assert_eq!(
            key_action(&key(KeyCode::Char('0')), 0, 3),
            MenuAction::Ignore
        );
    }

    #[test]
    fn wide_glyphs_count_two_columns() {
        assert_eq!(char_width('a'), 1);
        assert_eq!(char_width('│'), 1);
        assert_eq!(char_width('中'), 2);
        assert_eq!(char_width('，'), 2);
        assert_eq!(char_width('Ａ'), 2);
        assert_eq!(display_width("中文ab"), 6);
        assert_eq!(display_width("\x1b[7m中文\x1b[0m"), 4);
    }

    #[test]
    fn clip_line_uses_display_width() {
        // Five ASCII chars fit in five columns; three CJK chars do not.
        assert_eq!(clip_line("abcde", 5), "abcde");
        // "中文a" fills all five columns exactly; the trailing "bc" is cut,
        // so a reset is appended to close any open styling.
        assert_eq!(clip_line("中文abc", 5), "中文a\x1b[0m");
        // A wide glyph that would straddle the limit is cut whole.
        assert_eq!(clip_line("ab中c", 3), "ab\x1b[0m");
        // ANSI sequences never consume budget.
        assert_eq!(clip_line("\x1b[7m中文\x1b[0m", 4), "\x1b[7m中文\x1b[0m");
    }

    #[test]
    fn pad_display_aligns_mixed_scripts() {
        assert_eq!(pad_display("中文", 6), "中文  ");
        assert_eq!(pad_display("abc", 2), "abc");
        assert_eq!(display_width(&pad_display("中文ab", 10)), 10);
    }
}
