mod tests {
    use super::super::*;
    use crate::history::LiveFileBackedHistory;
    use ruline::{FileBackedHistory, HistoryItem};

    #[test]
    fn returns_history_suffix_for_prefix() {
        let mut history = FileBackedHistory::default();
        history
            .save(HistoryItem::from_command_line("git status --short"))
            .unwrap();

        let config = AutosuggestConfig::default();
        let mut hinter = HistoryAutosuggestHinter::new(&config, Arc::new(AtomicBool::new(false)));

        assert_eq!(
            hinter.handle("git", 3, &history, false, ""),
            " status --short"
        );
        assert_eq!(hinter.complete_hint(), " status --short");
        assert_eq!(hinter.next_hint_token(), " status");
    }

    #[test]
    fn issue673_multiline_entry_remainder_is_not_offered_across_lines() {
        let mut history = FileBackedHistory::default();
        history
            .save(HistoryItem::from_command_line(
                "for i in 1 2\ndo\necho $i\ndone",
            ))
            .unwrap();

        let config = AutosuggestConfig::default();
        let mut hinter = HistoryAutosuggestHinter::new(&config, Arc::new(AtomicBool::new(false)));

        // Mid-continuation (the audit shape): the typed prefix covers
        // only the loop header, so the entry's remainder spans three
        // untyped lines — no ghost may be painted or accepted.
        assert_eq!(hinter.handle("for i in 1 2", 10, &history, false, ""), "");
        assert_eq!(hinter.complete_hint(), "");
        assert_eq!(hinter.handle("for i in 1 2\n", 11, &history, false, ""), "");
        assert_eq!(hinter.complete_hint(), "");

        // Once the typed prefix covers the entry's earlier lines, the
        // single-line remainder completes the current line as usual.
        assert_eq!(
            hinter.handle("for i in 1 2\ndo\necho $i\n", 22, &history, false, ""),
            "done"
        );
        assert_eq!(hinter.complete_hint(), "done");
    }

    #[test]
    fn suppresses_large_buffers() {
        let mut history = FileBackedHistory::default();
        history
            .save(HistoryItem::from_command_line("git status --short"))
            .unwrap();

        let config = AutosuggestConfig {
            buffer_max_size: Some(2),
            ..Default::default()
        };
        let mut hinter = HistoryAutosuggestHinter::new(&config, Arc::new(AtomicBool::new(false)));

        assert_eq!(hinter.handle("git", 3, &history, false, ""), "");
        assert_eq!(hinter.complete_hint(), "");
    }

    #[test]
    fn parses_highlight_style_subset() {
        let style = parse_highlight_style("fg=#ff00ff,bg=cyan,bold,underline");

        assert_eq!(style.foreground, Some(Color::Rgb(255, 0, 255)));
        assert_eq!(style.background, Some(Color::Cyan));
        assert!(style.is_bold);
        assert!(style.is_underline);
    }

    #[test]
    fn none_style_returns_plain_style() {
        assert!(parse_style("none", Style::new().fg(Color::Red)).is_plain());
    }

    #[test]
    fn autosuggest_sees_history_from_a_finished_session_only() {
        // niubash#773 (was autosuggest_sees_history_saved_by_another_
        // session, the live-refresh pin): a concurrent session's
        // history is NOT suggested from — GNU sessions are isolated,
        // and one Up press (or one ghost-text lookup) must never
        // surface a command another terminal just typed. Once that
        // session has ended and its lines are in the file, a fresh
        // reader suggests them.
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("history");
        let mut writer = LiveFileBackedHistory::with_file(100, path.clone());
        let reader = LiveFileBackedHistory::with_file(100, path.clone());

        writer
            .save(HistoryItem::from_command_line("cd D:/projects"))
            .unwrap();

        let mut hinter = HistoryAutosuggestHinter::new(
            &AutosuggestConfig::default(),
            Arc::new(AtomicBool::new(false)),
        );
        assert_eq!(hinter.handle("cd", 2, &reader, false, ""), "");

        writer.flush_at_session_end();
        let fresh_reader = LiveFileBackedHistory::with_file(100, path);
        assert_eq!(
            hinter.handle("cd", 2, &fresh_reader, false, ""),
            " D:/projects"
        );
    }

    #[test]
    fn stands_down_while_completion_menu_open() {
        // Ghost + grid must never paint over the same word: while the
        // completion menu reports itself visible, the hinter yields no
        // suggestion (fish parity). The flag clears with the menu and the
        // hint comes back on the same line.
        let mut history = FileBackedHistory::default();
        history
            .save(HistoryItem::from_command_line("git status --short"))
            .unwrap();

        let config = AutosuggestConfig::default();
        let menu_open = Arc::new(AtomicBool::new(false));
        let mut hinter = HistoryAutosuggestHinter::new(&config, menu_open.clone());
        assert_eq!(
            hinter.handle("git", 3, &history, false, ""),
            " status --short"
        );

        menu_open.store(true, Ordering::Relaxed);
        assert_eq!(hinter.handle("git", 3, &history, false, ""), "");
        assert_eq!(hinter.complete_hint(), "");

        menu_open.store(false, Ordering::Relaxed);
        assert_eq!(
            hinter.handle("git", 3, &history, false, ""),
            " status --short"
        );
    }

    #[test]
    fn parse_highlight_style_ignores_multibyte_utf8_in_hex_color() {
        let default_fg = parse_highlight_style("").foreground;
        assert_eq!(parse_highlight_style("fg=#中文").foreground, default_fg);
        assert_eq!(parse_highlight_style("fg=#aé123").foreground, default_fg);
        let style = parse_highlight_style("fg=#中文,bold");
        assert_eq!(style.foreground, default_fg);
        assert!(style.is_bold);
    }
}
