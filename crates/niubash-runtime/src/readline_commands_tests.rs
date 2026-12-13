mod tests {
    use super::super::*;

    #[test]
    fn issue765_dump_function_line_formats_match_gnu() {
        // bind.c rl_print_keybinding, non-readable form.
        assert_eq!(
            format_dump_function_line("abort", &[]),
            "abort is not bound to any keys"
        );
        assert_eq!(
            format_dump_function_line("abort", &["\\C-g".to_string()]),
            "abort can be found on \"\\C-g\"."
        );
        assert_eq!(
            format_dump_function_line("self-insert", &["a".into(), "b".into(), "c".into()]),
            "self-insert can be found on \"a\", \"b\", \"c\"."
        );
        let seven: Vec<String> = (0..7).map(|n| format!("\\C-{n}")).collect();
        assert_eq!(
            format_dump_function_line("x", &seven),
            "x can be found on \"\\C-0\", \"\\C-1\", \"\\C-2\", \"\\C-3\", \"\\C-4\", ..."
        );
    }

    #[test]
    fn issue765_funmap_names_cover_the_batch_sorted() {
        let names = funmap_names();
        for name in HOST_COMMAND_NAMES {
            assert!(names.contains(name), "{name} must be in the funmap");
        }
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(
            names, sorted,
            "funmap names are sorted like rl_funmap_names"
        );
        assert!(names.contains(&"insert-comment"));
        assert!(names.contains(&"re-read-init-file"));
    }

    #[test]
    fn issue766_tilde_word_span_follows_util_c() {
        // Point at the end of a bare tilde word.
        assert_eq!(tilde_word_span("cd ~", 4), Some((3, 4)));
        // A ~user word mid-line, point inside it.
        assert_eq!(tilde_word_span("ls ~root/x ok", 6), Some((3, 10)));
        // Point at end-of-buffer on the tilde itself.
        assert_eq!(tilde_word_span("~", 1), Some((0, 1)));
        // Non-tilde words do nothing.
        assert_eq!(tilde_word_span("cd /tmp", 7), None);
        assert_eq!(tilde_word_span("echo a~b", 8), None);
        // Whitespace before the word is the boundary.
        assert_eq!(tilde_word_span("x  ~/a", 6), Some((3, 6)));
    }

    #[test]
    fn issue767_history_completion_matches_gnu_generator() {
        let entries = vec![
            "git status".to_string(),
            "git commit -m \"hello world\"".to_string(),
            "ls ~/docs".to_string(),
        ];
        // Tokens are history_tokenize's exact substrings, sorted
        // and prefix-filtered: the quoted span is ONE token with
        // its quotes retained, so it answers to `"h`, not to `h`.
        assert_eq!(
            history_tokens("git commit -m \"hello world\""),
            vec!["git", "commit", "-m", "\"hello world\""]
        );
        assert_eq!(history_tokens("a;b"), vec!["a", ";", "b"]);
        assert_eq!(history_tokens("echo hi # there"), vec!["echo", "hi"]);
        assert_eq!(
            history_completion_matches(&entries, "git"),
            vec!["git".to_string()]
        );
        assert!(history_completion_matches(&entries, "h").is_empty());
        assert_eq!(
            history_completion_matches(&entries, "\"h"),
            vec!["\"hello world\"".to_string()]
        );
        assert!(history_completion_matches(&entries, "wo").is_empty());
        assert_eq!(
            history_completion_matches(&entries, "~"),
            vec!["~/docs".to_string()]
        );
        assert!(history_completion_matches(&entries, "zzz").is_empty());
        assert_eq!(common_prefix(&["foobar".into(), "foobaz".into()]), "fooba");
        assert_eq!(common_prefix(&["only".into()]), "only");
    }

    #[test]
    fn issue767_alias_positions_expand_command_words_only() {
        let aliases = vec![
            ("ll".to_string(), "ls -l".to_string()),
            ("g".to_string(), "git ".to_string()),
            ("st".to_string(), "status".to_string()),
        ];
        assert_eq!(expand_alias_positions("ll /tmp", &aliases), "ls -l /tmp");
        // Not in command position: untouched.
        assert_eq!(expand_alias_positions("echo ll", &aliases), "echo ll");
        // After a separator: command position again.
        assert_eq!(expand_alias_positions("cd /; ll", &aliases), "cd /; ls -l");
        // Trailing-blank alias makes the next word eligible. The
        // splice is verbatim (alias.c:465), so the value's trailing
        // blank AND the original separating blank both survive:
        // "git  status" with two blanks is GNU's own M-C-e output,
        // confirmed against the oracle binary.
        assert_eq!(expand_alias_positions("g st", &aliases), "git  status");
        // The substituted text is NOT rescanned: a value whose
        // first word names another alias stays as written (the
        // oracle's M-C-e turns `a /tmp` into `ll -h /tmp`), and a
        // self-referential value therefore terminates trivially.
        let chain = vec![
            ("a".to_string(), "ll -h".to_string()),
            ("ll".to_string(), "ls -l".to_string()),
            ("loop".to_string(), "loop -x".to_string()),
        ];
        assert_eq!(expand_alias_positions("a /tmp", &chain), "ll -h /tmp");
        assert_eq!(expand_alias_positions("loop", &chain), "loop -x");
        // Quoted and backslash-quoted words are never candidates.
        assert_eq!(expand_alias_positions("'ll' x", &aliases), "'ll' x");
        assert_eq!(expand_alias_positions("\\ll x", &aliases), "\\ll x");
        // Unknown words pass through.
        assert_eq!(expand_alias_positions("nope", &aliases), "nope");
    }

    #[test]
    fn issue767_history_expand_line_uses_session_entries() {
        let entries = vec!["git status".to_string(), "ls /tmp".to_string()];
        assert_eq!(
            history_expand_line("!!", &entries, None, false).as_deref(),
            Some("ls /tmp")
        );
        assert_eq!(
            history_expand_line("!git", &entries, None, false).as_deref(),
            Some("git status")
        );
        assert_eq!(
            history_expand_line("echo plain", &entries, None, false).as_deref(),
            Some("echo plain")
        );
        // An unresolvable designator is an error: the line is kept.
        assert_eq!(history_expand_line("!zzz", &entries, None, false), None);
    }

    #[test]
    fn issue767_completion_word_span_uses_readline_breaks() {
        assert_eq!(completion_word_span("git ch", 6), (4, 6));
        assert_eq!(completion_word_span("echo $HO", 8), (6, 8));
        assert_eq!(completion_word_span("ls ~/do", 7), (3, 7));
        // Mid-word point: the span covers the whole word.
        assert_eq!(completion_word_span("checkout", 5), (0, 8));
    }

    #[test]
    fn burndown_completion_replacement_follows_rl_complete_internal() {
        // A lone filename gains the word-breaking space ...
        assert_eq!(
            completion_replacement(&["README".into()], "RE").as_deref(),
            Some("README ")
        );
        // ... except a directory, which keeps its slash as the hint.
        assert_eq!(
            completion_replacement(&["src/".into()], "s").as_deref(),
            Some("src/")
        );
        // Several matches insert the longest common prefix.
        assert_eq!(
            completion_replacement(&["alpha".into(), "alpine".into()], "a").as_deref(),
            Some("alp")
        );
        // No progress (or no matches) is a ding, not an edit.
        assert_eq!(completion_replacement(&[], "a"), None);
        assert_eq!(
            completion_replacement(&["alpha".into(), "alpine".into()], "alp"),
            None
        );
    }
}
