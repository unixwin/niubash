mod tests {
    use super::super::*;

    #[test]
    fn parses_basic_styles() {
        let colors = FileColors::parse("di=01;34:ln=01;36:ex=01;32:*.tar=01;31");
        let dir = colors.style_for(CandidateKind::Directory, "x").unwrap();
        assert!(dir.is_bold);
        assert_eq!(dir.foreground, Some(Color::Blue));
        let link = colors.style_for(CandidateKind::Symlink, "x").unwrap();
        assert_eq!(link.foreground, Some(Color::Cyan));
        let exec = colors.style_for(CandidateKind::Executable, "x").unwrap();
        assert_eq!(exec.foreground, Some(Color::Green));
        let tar = colors.style_for(CandidateKind::File, "a.tar").unwrap();
        assert!(tar.is_bold);
        assert_eq!(tar.foreground, Some(Color::Red));
        // A plain file with no `fi` key gets no style.
        assert!(colors.style_for(CandidateKind::File, "a.txt").is_none());
    }

    #[test]
    fn extension_match_is_case_insensitive_and_final_only() {
        let colors = FileColors::parse("*.TAR=31");
        assert!(colors.style_for(CandidateKind::File, "a.tar").is_some());
        assert!(colors.style_for(CandidateKind::File, "a.TAR").is_some());
        assert!(colors.style_for(CandidateKind::File, ".hidden").is_none());
    }

    #[test]
    fn extended_and_bright_color_codes() {
        let fixed = parse_style("38;5;203").unwrap();
        assert_eq!(fixed.foreground, Some(Color::Fixed(203)));
        let rgb = parse_style("38;2;1;2;3").unwrap();
        assert_eq!(rgb.foreground, Some(Color::Rgb(1, 2, 3)));
        let bright = parse_style("91").unwrap();
        assert_eq!(bright.foreground, Some(Color::LightRed));
        let bright_bg = parse_style("102").unwrap();
        assert_eq!(bright_bg.background, Some(Color::LightGreen));
        let reset_then_color = parse_style("0;32").unwrap();
        assert!(!reset_then_color.is_bold);
        assert_eq!(reset_then_color.foreground, Some(Color::Green));
    }

    #[test]
    fn empty_spec_means_no_colors_and_absent_means_defaults() {
        assert!(FileColors::parse("").is_empty());
        assert!(FileColors::resolve(Some("")).is_empty());
        assert!(!FileColors::resolve(None).is_empty());
        let defaults = FileColors::defaults();
        assert!(defaults.style_for(CandidateKind::Directory, "x").is_some());
        assert!(defaults.style_for(CandidateKind::File, "a.zip").is_some());
    }
}
