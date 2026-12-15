mod tests {
    use super::super::*;

    const SAMPLE: &str = r#"
_mytool() {
    local opts
    opts="-h -V --help --version --type --color"
    case "${prev}" in
        --type|-t)
            COMPREPLY=($(compgen -W "file dir symlink" -- "${cur}"))
            return 0
            ;;
        --color)
            COMPREPLY=($(compgen -W "auto always never" -- "${cur}"))
            return 0
            ;;
        --output)
            COMPREPLY=($(compgen -f "${cur}"))
            return 0
            ;;
        *)
            COMPREPLY=()
            ;;
    esac
}
"#;

    #[test]
    fn test_extract_opts() {
        let flags = extract_opts_flags(SAMPLE);
        assert!(flags.contains(&"--help".to_string()));
        assert!(flags.contains(&"--type".to_string()));
        assert!(flags.contains(&"-h".to_string()));
    }

    #[test]
    fn test_case_static() {
        let info = parse_case_block(SAMPLE);
        assert_eq!(
            info.get("--color"),
            Some(&FlagValueInfo::Static(vec![
                "auto".to_string(),
                "always".to_string(),
                "never".to_string()
            ]))
        );
    }

    #[test]
    fn test_case_path() {
        let info = parse_case_block(SAMPLE);
        assert_eq!(info.get("--output"), Some(&FlagValueInfo::Path));
    }

    #[test]
    fn test_pairing_same_static() {
        // --type and implicit -t are NOT in opts here, so just verify no crash
        let flags = extract_opts_flags(SAMPLE);
        let info = parse_case_block(SAMPLE);
        let defs = build_flag_defs(&flags, &info);
        // --color should have static values
        let color_def = defs.iter().find(|d| d.long.as_deref() == Some("--color"));
        assert!(color_def.is_some());
        assert!(color_def.unwrap().takes_value);
    }
}
