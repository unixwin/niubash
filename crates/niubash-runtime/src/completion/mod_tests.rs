mod tests {
    use super::super::*;

    #[test]
    fn test_get_current_word() {
        let ctx = CompletionContext::new(
            PathBuf::from("/home/user"),
            "echo hello world".to_string(),
            10,
        );
        assert_eq!(ctx.get_current_word(), Some("hello".to_string()));
    }

    #[test]
    fn completion_behavior_matches_prefix_and_substring_modes() {
        let default_behavior = CompletionBehavior::default();
        assert!(default_behavior.matches("grep", "gre"));
        assert!(default_behavior.matches("grep", "GRE"));
        assert!(!default_behavior.matches("grep", "ep"));

        let substring = CompletionBehavior {
            match_mode: CompletionMatchMode::Substring,
            ..CompletionBehavior::default()
        };
        assert!(substring.matches("grep", "ep"));

        let case_sensitive = CompletionBehavior {
            case_sensitive: true,
            ..CompletionBehavior::default()
        };
        assert!(case_sensitive.matches("grep", "gre"));
        assert!(!case_sensitive.matches("grep", "GRE"));
    }

    #[test]
    fn test_get_current_word_handles_escapes_and_quotes() {
        let escaped =
            CompletionContext::new(PathBuf::from("/home/user"), "ls two\\ w".to_string(), 9);
        let escaped_word = escaped.get_current_shell_word().unwrap();
        assert_eq!(escaped_word.value, "two w");
        assert_eq!(escaped_word.start, 3);
        assert_eq!(escaped.current_word_span(), Some((3, 9)));

        let quoted =
            CompletionContext::new(PathBuf::from("/home/user"), "ls \"two w".to_string(), 9);
        let quoted_word = quoted.get_current_shell_word().unwrap();
        assert_eq!(quoted_word.value, "two w");
        assert_eq!(quoted_word.quote, Some('"'));
        assert_eq!(quoted_word.start, 3);
    }

    #[test]
    fn test_is_command_position_for_partial_and_empty_commands() {
        let empty = CompletionContext::new(PathBuf::from("/home/user"), "".to_string(), 0);
        assert!(empty.is_command_position());

        let partial = CompletionContext::new(PathBuf::from("/home/user"), "gre".to_string(), 3);
        assert!(partial.is_command_position());

        let after_pipe =
            CompletionContext::new(PathBuf::from("/home/user"), "ls | gre".to_string(), 8);
        assert!(after_pipe.is_command_position());

        let arg = CompletionContext::new(PathBuf::from("/home/user"), "echo gre".to_string(), 8);
        assert!(!arg.is_command_position());

        let escaped_arg =
            CompletionContext::new(PathBuf::from("/home/user"), "echo two\\ w".to_string(), 11);
        assert!(!escaped_arg.is_command_position());

        let quoted_pipe = CompletionContext::new(
            PathBuf::from("/home/user"),
            "echo \"|\" | gre".to_string(),
            14,
        );
        assert!(quoted_pipe.is_command_position());
    }

    #[test]
    fn test_extglob_pipe_is_not_a_command_separator() {
        // niubash#530: in `ls @(a|b)` the `|` separates extglob
        // alternatives, not commands; the current word is the whole
        // pattern and the command name is still `ls`.
        //
        // GAP-9 (niubash#863): that verdict is only true with
        // `extglob` on — with the option off GNU parses `ls @(a|b)`
        // as a pipeline (`ls @(a | b)`), and the engine's token
        // view reports exactly that (probe: off-state spans `@`,
        // `(`, `a`, `|` Pipe, `b`, `)`; on-state span `@(a|b)`).
        // The old host scanner treated extglob groups as one word
        // unconditionally, ignoring shopt state; the view is the
        // authority now, so this pin carries its precondition
        // explicitly: the context is built from a live session
        // with `shopt -s extglob`. The gate is process-global, so
        // the test takes PROCESS_STATE_LOCK and restores the gate
        // before asserting.
        let _env_lock = crate::test_support::PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut shell = crate::shell::Shell::new().unwrap();
        shell.execute_script("shopt -s extglob").unwrap();
        let mut ctx =
            CompletionContext::new(PathBuf::from("/home/user"), "ls @(a|b)".to_string(), 9);
        ctx.token_view = Some(shell.session().token_view("ls @(a|b)"));
        shell.execute_script("shopt -u extglob").unwrap();
        assert_eq!(ctx.get_current_word(), Some("@(a|b)".to_string()));
        assert_eq!(ctx.get_command_name(), Some("ls".to_string()));

        // A real pipe still starts a new segment.
        let piped = CompletionContext::new(PathBuf::from("/home/user"), "ls | gre".to_string(), 8);
        assert!(piped.is_command_position());
        assert_eq!(piped.get_command_name(), Some("gre".to_string()));
    }

    #[test]
    fn test_extglob_off_pipe_is_a_command_separator() {
        // GAP-9 (niubash#863): the extglob-off counterpart of #530.
        // With `extglob` off (the GNU default) the `|` in
        // `ls @(a|b)` IS a pipe: the view reports `b` as the new
        // segment's command word and `)` as the word under the
        // cursor. This is the GNU-faithful verdict the old host
        // scanner's unconditional extglob treatment hid.
        let _env_lock = crate::test_support::PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut shell = crate::shell::Shell::new().unwrap();
        shell.execute_script("shopt -u extglob").unwrap();
        let ctx = CompletionContext::new(PathBuf::from("/home/user"), "ls @(a|b)".to_string(), 9);
        assert_eq!(ctx.get_current_word(), Some(")".to_string()));
        assert_eq!(ctx.get_command_name(), Some("b".to_string()));
    }

    #[test]
    fn test_is_path_completion() {
        let ctx =
            CompletionContext::new(PathBuf::from("/home/user"), "cat /tmp/fil".to_string(), 12);
        assert!(ctx.is_path_completion());
    }

    #[test]
    fn test_blank_argument_position_is_path_completion() {
        let arg = CompletionContext::new(PathBuf::from("/home/user"), "ls ".to_string(), 3);
        assert!(arg.is_path_completion());

        let after_pipe =
            CompletionContext::new(PathBuf::from("/home/user"), "ls | ".to_string(), 5);
        assert!(!after_pipe.is_path_completion());
        assert!(after_pipe.is_command_position());
    }

    #[test]
    fn test_is_variable_completion() {
        let ctx = CompletionContext::new(PathBuf::from("/home/user"), "echo $HOM".to_string(), 9);
        assert!(ctx.is_variable_completion());
    }

    #[test]
    fn test_prev_token_handles_escaped_values() {
        let value = CompletionContext::new(
            PathBuf::from("/home/user"),
            "cmd --flag two\\ w".to_string(),
            17,
        );
        assert_eq!(value.get_prev_token(), Some("--flag".to_string()));

        let blank =
            CompletionContext::new(PathBuf::from("/home/user"), "cmd --flag ".to_string(), 11);
        assert_eq!(blank.get_prev_token(), Some("--flag".to_string()));
    }
}
