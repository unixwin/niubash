mod tests {
    use super::super::*;

    #[test]
    fn font_options_carry_a_face_and_a_recommendation() {
        for font in FONT_OPTIONS {
            assert!(font.label.contains("Nerd Font"));
            assert!(font.face.contains("Nerd Font"));
            // Every font must recommend at least one channel plus the
            // channel-free fallback (nerdfonts.com is always appended).
            assert!(!install_lines(font).is_empty(), "{}", font.label);
        }
    }

    #[test]
    fn install_lines_are_offline_and_name_the_channels() {
        for font in FONT_OPTIONS {
            let joined = install_lines(font).join("\n");
            assert!(joined.contains("nerdfonts.com"), "{}", font.label);
            if let Some(id) = font.winget_id {
                assert!(
                    joined.contains(&format!("winget install --id {id}")),
                    "{joined}"
                );
            }
        }
    }

    #[test]
    fn menu_labels_cover_options() {
        assert_eq!(menu_labels().len(), FONT_OPTIONS.len());
    }

    #[cfg(not(windows))]
    #[test]
    fn issue607_unix_font_dirs_cover_modern_fontconfig_and_prefix() {
        let home = Path::new("/home/u");
        let dirs = unix_font_dirs(Some(home), None, None);
        assert_eq!(
            dirs,
            vec![
                PathBuf::from("/home/u/.fonts"),
                PathBuf::from("/home/u/.local/share/fonts"),
            ]
        );
        // An explicit XDG_DATA_HOME replaces nothing but adds its fonts
        // dir — unless it is the default, which must not duplicate.
        let dirs = unix_font_dirs(
            Some(home),
            Some(Path::new("/xdg")),
            Some(Path::new("/data/data/com.termux/files/usr")),
        );
        assert_eq!(
            dirs,
            vec![
                PathBuf::from("/home/u/.fonts"),
                PathBuf::from("/home/u/.local/share/fonts"),
                PathBuf::from("/xdg/fonts"),
                PathBuf::from("/data/data/com.termux/files/usr/share/fonts"),
            ]
        );
        let dirs = unix_font_dirs(Some(home), Some(Path::new("/home/u/.local/share")), None);
        assert_eq!(dirs.len(), 2);
    }

    #[cfg(not(windows))]
    #[test]
    fn issue607_termux_font_is_judged_by_name_table_not_filename() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let termux_dir = home.join(".termux");
        std::fs::create_dir_all(&termux_dir).unwrap();
        // A realistic shape: binary padding around an ASCII name-table
        // family string. The filename is font.ttf — no "nerd" in it.
        let mut bytes = vec![0u8; 64];
        bytes.extend_from_slice(b"Hack Nerd Font Mono Regular");
        bytes.extend_from_slice(&[0u8; 16]);
        std::fs::write(termux_dir.join("font.ttf"), &bytes).unwrap();

        // Gated off without any Termux signal: the file is not read.
        assert!(!termux_font_file_is_nerd(false, None, home));
        assert!(!termux_font_file_is_nerd(
            false,
            Some(Path::new("/usr")),
            home
        ));
        // Either signal opens the probe.
        assert!(termux_font_file_is_nerd(true, None, home));
        assert!(termux_font_file_is_nerd(
            false,
            Some(Path::new("/data/data/com.termux/files/usr")),
            home
        ));

        // A non-Nerd family in the same file shape does not detect.
        let mut bytes = vec![0u8; 32];
        bytes.extend_from_slice(b"Hack Mono Regular");
        std::fs::write(termux_dir.join("font.ttf"), &bytes).unwrap();
        assert!(!termux_font_file_is_nerd(true, None, home));

        // UTF-16BE name-table records (Windows platform) also detect.
        let mut bytes = vec![0u8; 8];
        bytes.extend(
            "FiraCode Nerd Font"
                .encode_utf16()
                .flat_map(|u| u.to_be_bytes()),
        );
        std::fs::write(termux_dir.join("font.ttf"), &bytes).unwrap();
        assert!(termux_font_file_is_nerd(true, None, home));
    }
}
