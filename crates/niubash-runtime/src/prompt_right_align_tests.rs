mod tests {
    use super::super::*;

    const COLS: u16 = 80;

    #[test]
    fn plain_prompt_passes_through() {
        let rendered = "\u{1}\u{1b}[36m\u{2}repo/path\u{1}\u{1b}[0m\u{2}\nP3$ ";
        let split = split_right_align(rendered, COLS);
        assert_eq!(split.left, rendered);
        assert_eq!(split.right, None);
        assert!(!split.right_on_last_line);
    }

    #[test]
    fn oh_my_bash_cuf_jump_splits_the_tail() {
        // oh-my-bash powerline-multiline: \033[500C + \033[${N}D + tail.
        let rendered = concat!(
            "\u{1}\u{1b}[34;1m\u{2}\u{f07c} \u{1}\u{1b}[0m\u{2}",
            " D:/repo/start \u{1}\u{1b}[0;30m\u{2}",
            "\u{1b}[500C\u{1b}[11D",
            "\u{1}[~\u{1b}[33;1m 12:34 \u{1b}[0m",
            "\n\u{1}\u{1b}[32;1m\u{2}\u{276f} ",
        );
        let split = split_right_align(rendered, COLS);
        assert!(
            !split.left.contains("\u{1b}[500C"),
            "jump must be dropped from the left: {:?}",
            split.left
        );
        assert!(
            !split.left.contains("\u{1b}[11D"),
            "back-move must be dropped from the left: {:?}",
            split.left
        );
        assert_eq!(split.right.unwrap(), "\u{1}[~\u{1b}[33;1m 12:34 \u{1b}[0m");
        // The jump is on the top line, not the input line.
        assert!(!split.right_on_last_line);
        // The input line stays intact in the left prompt.
        assert!(split.left.contains('\n'));
        assert!(split.left.ends_with("\u{276f} "));
    }

    #[test]
    fn bash_it_cha_style_cuf_with_padding_splits() {
        // bash-it powerline-multiline: RIGHT_PAD + \e[500C + \e[ND + tail.
        let rendered = "path  \u{1b}[500C\u{1b}[9D right-seg \u{1b}[0m\n\u{276f} ";
        let split = split_right_align(rendered, COLS);
        assert_eq!(split.left, "path  \n\u{276f} ");
        assert_eq!(split.right.as_deref(), Some(" right-seg \u{1b}[0m"));
    }

    #[test]
    fn cha_into_right_half_is_a_jump() {
        // The \e[${cols}G idiom (powerbash10k uses it before an erase, which
        // disqualifies; this case has a clean tail instead).
        let rendered = "left \u{1b}[72G\u{1b}[8D clock \u{1b}[0m\n\u{276f} ";
        let split = split_right_align(rendered, COLS);
        assert_eq!(split.left, "left \n\u{276f} ");
        assert_eq!(split.right.as_deref(), Some(" clock \u{1b}[0m"));
    }

    #[test]
    fn powerbash10k_erase_up_tail_is_not_plain_text_and_passes_through() {
        // powerbash10k: 80-char filler wraps, then CSI 80 G, CSI 1 K, CSI 1 A,
        // CSI n D, tail. The erase/row-move between jump and tail disqualifies
        // the idiom: bytes must pass through untouched.
        let filler = "\u{b7}".repeat(80);
        let rendered =
            format!("segs {filler}\u{1b}[80G\u{1b}[1K\u{1b}[1A\u{1b}[17D tail\n\u{276f} ");
        let split = split_right_align(&rendered, COLS);
        assert_eq!(split.left, rendered);
        assert_eq!(split.right, None);
    }

    #[test]
    fn save_restore_idiom_passes_through() {
        // The \e[s .. \e[u bracket would leave a dangling restore in the
        // editor-managed tail; not the plain-text idiom, keep the bytes.
        let rendered = "left \u{1b}[s\u{1b}[75C\u{1b}[5D right \u{1b}[u\n\u{276f} ";
        let split = split_right_align(rendered, COLS);
        assert_eq!(split.left, rendered);
        assert_eq!(split.right, None);
    }

    #[test]
    fn forward_move_with_room_is_not_a_jump() {
        // \e[10C with 60 free columns is ordinary inline movement.
        let rendered = "left \u{1b}[10C mid\n\u{276f} ";
        let split = split_right_align(rendered, COLS);
        assert_eq!(split.left, rendered);
        assert_eq!(split.right, None);
    }

    #[test]
    fn cjk_tail_width_feeds_the_margin_test() {
        // A wide-CJK tail: the jump still clamps at the margin regardless of
        // the tail's width; the split must keep the tail byte-exact.
        let rendered = "left \u{1b}[500C\u{1b}[10D \u{9879}\u{76ee} \u{1b}[0m\n\u{276f} ";
        let split = split_right_align(rendered, COLS);
        assert_eq!(split.right.as_deref(), Some(" \u{9879}\u{76ee} \u{1b}[0m"));
        assert!(!split.left.contains("\u{1b}[500C"));
    }

    #[test]
    fn jump_on_final_line_reports_right_on_last_line() {
        // A single-line PS1 whose right-aligned tail shares the input line.
        let rendered = "path \u{1b}[500C\u{1b}[6D 17:04\n";
        let split = split_right_align(rendered, COLS);
        assert_eq!(split.right.as_deref(), Some(" 17:04"));
        // The line's newline stays with the left prompt.
        assert_eq!(split.left, "path \n");
        assert!(split.right_on_last_line);
    }

    #[test]
    fn sgr_inside_tail_is_kept() {
        let rendered = "path \u{1b}[500C\u{1b}[8D\u{1b}[33;1m 12:34 \u{1b}[0m\n\u{276f} ";
        let split = split_right_align(rendered, COLS);
        assert_eq!(split.right.as_deref(), Some("\u{1b}[33;1m 12:34 \u{1b}[0m"));
    }

    #[test]
    fn narrow_terminal_still_detects_the_clamping_jump() {
        let rendered = "left \u{1b}[500C\u{1b}[4D tail\n\u{276f} ";
        let split = split_right_align(rendered, 20);
        assert_eq!(split.right.as_deref(), Some(" tail"));
    }

    #[test]
    fn middle_line_jump_passes_through() {
        // The editor can only place its right prompt on the first or last
        // line; a tail on a middle line would move to the wrong row.
        let rendered = "top\nmid \u{1b}[500C\u{1b}[4D tail\n\u{276f} ";
        let split = split_right_align(rendered, COLS);
        assert_eq!(split.left, rendered);
        assert_eq!(split.right, None);
    }
}
