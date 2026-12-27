use super::*;

#[cfg(test)]
mod encoded_command_tests {
    use super::*;

    #[test]
    fn base64_decodes_padded_unpadded_and_wrapped_payloads() {
        assert_eq!(
            decode_base64_utf8("ZWNobyBoZWxsbw==").unwrap(),
            "echo hello"
        );
        assert_eq!(
            decode_base64_utf8("v1:ZWNobyBoZWxsbw==").unwrap(),
            "echo hello"
        );
        assert_eq!(decode_base64_utf8("YWJj").unwrap(), "abc");
        assert_eq!(decode_base64_utf8("YQ==").unwrap(), "a");
        assert_eq!(decode_base64_utf8("YQ").unwrap(), "a");
        assert_eq!(
            decode_base64_utf8(" ZWN obw =").unwrap(),
            "echo", // stray whitespace and '=' are ignored anywhere
        );
        assert!(decode_base64_utf8("ZWNoby*").is_err());
        // 0xFF 0xFF: never valid UTF-8, rejected with the payload diagnostic.
        assert!(decode_base64_utf8("//8=").is_err());
    }

    #[test]
    fn spelling_table_is_exactly_the_alias_family() {
        assert!(is_encoded_command_word("--encoded-command"));
        assert!(is_encoded_command_word("--ec"));
        // The PowerShell spelling folds case like a PowerShell parameter.
        assert!(is_encoded_command_word("-EncodedCommand"));
        assert!(is_encoded_command_word("-encodedcommand"));
        assert!(is_encoded_command_word("-ENCODEDCOMMAND"));
        assert!(is_encoded_command_word("-EnCoDeDcOmMaNd"));
        // The GNU-style spellings stay case-sensitive, and single-dash
        // words are never the alias: `-ec` keeps its GNU `-e -c` meaning.
        assert!(!is_encoded_command_word("--Encoded-Command"));
        assert!(!is_encoded_command_word("--EC"));
        assert!(!is_encoded_command_word("-ec"));
        assert!(!is_encoded_command_word("-encoded-command"));
    }
}

#[cfg(test)]
mod launcher_dispatch_tests {
    use super::*;

    fn argv(words: &[&str]) -> Vec<String> {
        let mut args = vec!["niu".to_string()];
        args.extend(words.iter().map(|word| word.to_string()));
        args
    }

    fn index_of(words: &[&str]) -> Option<usize> {
        launcher_dispatch_index(&argv(words))
    }

    #[test]
    fn finds_a_launcher_word_after_plain_flags() {
        assert_eq!(index_of(&["-e", "--encoded-command", "payload"]), Some(2));
        assert_eq!(index_of(&["--norc", "-u", "--encoded-command"]), Some(3));
    }

    #[test]
    fn encoded_command_aliases_are_launcher_words() {
        // niubash#474: `-EncodedCommand` (PowerShell spelling,
        // case-insensitive) and `--ec` resolve wherever the canonical
        // spelling is found, including behind value-taking option words.
        assert_eq!(index_of(&["--ec", "payload"]), Some(1));
        assert_eq!(index_of(&["-EncodedCommand", "payload"]), Some(1));
        assert_eq!(index_of(&["-encodedcommand", "payload"]), Some(1));
        assert_eq!(index_of(&["-ENCODEDCOMMAND", "payload"]), Some(1));
        assert_eq!(index_of(&["-e", "--ec", "payload"]), Some(2));
        assert_eq!(index_of(&["-o", "pipefail", "-EncodedCommand"]), Some(3));
    }

    #[test]
    fn encoded_command_aliases_keep_cluster_and_operand_boundaries() {
        // `--ec` is the alias; single-dash `-ec` stays the GNU `-e -c`
        // cluster and hands the next word to the engine as the command.
        assert_eq!(index_of(&["-ec", "--ec", "x"]), None);
        assert_eq!(index_of(&["-lc", "-EncodedCommand", "x"]), None);
        assert_eq!(index_of(&["--", "--ec"]), None);
        assert_eq!(index_of(&["script.sh", "-EncodedCommand"]), None);
        // Double-dash GNU long spellings stay case-sensitive:
        // `--Encoded-Command` is left for the engine to reject.
        assert_eq!(index_of(&["--Encoded-Command", "x"]), None);
    }

    #[test]
    fn value_taking_clusters_consume_their_next_word() {
        // `-eo pipefail` is `-e` plus `-o` whose value is the NEXT word
        // (rubash#697): the launcher word after it is still findable.
        assert_eq!(
            index_of(&["-eo", "pipefail", "--encoded-command", "payload"]),
            Some(3)
        );
        assert_eq!(
            index_of(&["-euo", "pipefail", "--encoded-command"]),
            Some(3)
        );
        // `-o`/`-O` take their value as before.
        assert_eq!(index_of(&["-o", "pipefail", "--encoded-command"]), Some(3));
        assert_eq!(index_of(&["-O", "extglob", "--encoded-command"]), Some(3));
    }

    #[test]
    fn command_and_stdin_clusters_route_to_the_engine() {
        // A cluster containing `c`/`s` hands the next operand to the engine,
        // so a launcher-looking word after it is that command's argument.
        assert_eq!(index_of(&["-lc", "--encoded-command", "x"]), None);
        assert_eq!(index_of(&["-ec", "--encoded-command", "x"]), None);
        assert_eq!(index_of(&["-s", "--encoded-command"]), None);
    }

    #[test]
    fn operands_and_end_of_options_route_to_the_engine() {
        assert_eq!(index_of(&["script.sh", "--encoded-command"]), None);
        assert_eq!(index_of(&["--", "--encoded-command"]), None);
    }

    #[test]
    fn unknown_option_words_still_let_the_launcher_word_through() {
        // The engine route reports the invalid option; the launcher word is
        // still found so the handler can surface the same usage error.
        assert_eq!(index_of(&["-Z", "--encoded-command"]), Some(2));
    }

    fn wants_interactive(words: &[&str]) -> bool {
        interactive_launch_wanted(&argv(words))
    }

    #[test]
    fn interactive_flags_in_the_leading_option_run_keep_the_console() {
        assert!(wants_interactive(&["-i"]));
        assert!(wants_interactive(&["-l"]));
        assert!(wants_interactive(&["--interactive"]));
        assert!(wants_interactive(&["--login"]));
        assert!(wants_interactive(&["-lc", "echo hi"]));
    }

    #[test]
    fn interactive_flag_after_a_value_taking_option_still_counts() {
        // niubash#455's second rail: `--rcfile <rc> -i` is the per-asset
        // gate's own spawn shape — the -i is an option, not part of the
        // rcfile value, so the run is interactive and keeps its console.
        assert!(wants_interactive(&["--rcfile", "probe.rc", "-i"]));
        assert!(wants_interactive(&["--init-file", "probe.rc", "-i"]));
        assert!(wants_interactive(&["-o", "vi", "-i"]));
        assert!(wants_interactive(&["-eo", "pipefail", "-i"]));
        // ...but the value word itself is never scanned: `-i` AS the
        // rcfile operand is GNU's meaning too (a file literally named -i).
        assert!(!wants_interactive(&["--rcfile", "-i"]));
        assert!(!wants_interactive(&["-o", "-i"]));
    }

    #[test]
    fn option_run_ends_before_positional_words() {
        // Words after a `-c`/`-s` route or the first operand are the
        // engine's positional parameters, never option flags — a stray
        // `-i` there must not read as interactive.
        assert!(!wants_interactive(&["-c", "echo hi", "-i"]));
        assert!(!wants_interactive(&["script.sh", "-i"]));
        assert!(!wants_interactive(&["--", "-i"]));
    }

    #[test]
    fn plainly_non_interactive_invocations_release() {
        assert!(!wants_interactive(&["-c", "echo hi"]));
        assert!(!wants_interactive(&["script.sh"]));
        assert!(!wants_interactive(&["setup"]));
        assert!(!wants_interactive(&["-e", "-u", "script.sh"]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // The dump face's implementation lives in the engine library
    // (rubash#1977); these tests pin the library entry through the
    // same call shapes the host used when it owned the code.
    use rubash::locale::{collect_locale_strings, render_locale_string_dump};

    fn dumped_bodies(input: &str) -> Vec<String> {
        let mut strings = Vec::new();
        collect_locale_strings(input, 1, &mut strings);
        strings.into_iter().map(|(_, body)| body).collect()
    }

    /// GNU bash 5.3.0 (`--dump-strings`, probed case-by-case): locale
    /// strings dump only where the word lexer sees `$"`, never in comment
    /// text, here-doc bodies, single-quoted text, double-quoted spans or
    /// backtick bodies; assignment RHS and command substitutions do.
    #[test]
    fn dump_strings_recognition_matches_gnu_word_lexer() {
        assert_eq!(dumped_bodies("echo $\"plain\""), vec!["plain"]);
        assert_eq!(dumped_bodies("echo a$\"mid\"dle"), vec!["mid"]);
        assert_eq!(dumped_bodies("x=$\"assign.rhs\""), vec!["assign.rhs"]);
        assert_eq!(dumped_bodies("echo $\"one\" $\"two\""), vec!["one", "two"]);
        assert_eq!(dumped_bodies("echo $\"a\"$\"b\""), vec!["a", "b"]);
        assert!(dumped_bodies("# comment with $\"in.comment\" text").is_empty());
        assert!(dumped_bodies("echo '$\"single.quoted\" not locale'").is_empty());
        assert!(dumped_bodies("echo \"$\"dqp\" tail\"").is_empty());
        assert!(dumped_bodies("echo \"a$\"b\"c\"").is_empty());
        assert!(dumped_bodies("echo `echo $\"in.backtick\"`").is_empty());
        assert!(dumped_bodies("echo \\$\"escaped.dollar\"").is_empty());
        assert_eq!(
            dumped_bodies("cat <<EOF\nheredoc body with $\"in.heredoc\"\nEOF\necho $\"after\""),
            vec!["after"]
        );
    }

    /// GNU prints the raw body text between the quotes, verbatim: escapes
    /// stay escaped (`locale.c locale_expand` printf("\"%s\"\n", temp)).
    #[test]
    fn dump_strings_keeps_escapes_raw() {
        assert_eq!(
            dumped_bodies("echo $\"esc \\\"q1\\\" q2\""),
            vec!["esc \\\"q1\\\" q2"]
        );
        assert_eq!(
            dumped_bodies("echo $\"tail.backslash\\\\\""),
            vec!["tail.backslash\\\\"]
        );
        // A real newline inside the string stays in the dumped body.
        assert_eq!(dumped_bodies("echo $\"multi\nline\""), vec!["multi\nline"]);
    }

    /// Command substitutions are re-lexed (parse.y:4100), whichever quoting
    /// context hides them; backtick bodies are not.
    #[test]
    fn dump_strings_recurses_into_command_substitutions() {
        assert_eq!(
            dumped_bodies("echo $(echo $\"in.comsub\")"),
            vec!["in.comsub"]
        );
        assert_eq!(
            dumped_bodies("echo pre$(echo $\"midcomsub\")post"),
            vec!["midcomsub"]
        );
        assert_eq!(
            dumped_bodies("echo \"$(echo $\"quotedcomsub\")\""),
            vec!["quotedcomsub"]
        );
        assert_eq!(
            dumped_bodies("echo $(( $(echo $\"arithcomsub\") + 1 ))"),
            vec!["arithcomsub"]
        );
    }

    /// locale.c mk_msgstr: `"` and `\` backslash-escaped, embedded newlines
    /// split as `\n` + quote close/reopen with an empty first msgid, entry
    /// anchored by `#: name:lineno` (line = the `$"` line).
    #[test]
    fn dump_po_strings_matches_gnu_format() {
        let render = |input: &str| {
            let mut strings = Vec::new();
            collect_locale_strings(input, 1, &mut strings);
            render_locale_string_dump(&strings, true, "probe.sh")
        };
        assert_eq!(
            render("echo $\"plain\""),
            "#: probe.sh:1\nmsgid \"plain\"\nmsgstr \"\"\n"
        );
        assert_eq!(
            render("echo $\"esc \\\"q1\\\" q2\""),
            "#: probe.sh:1\nmsgid \"esc \\\\\\\"q1\\\\\\\" q2\"\nmsgstr \"\"\n"
        );
        assert_eq!(
            render("echo $\"multi\nline\""),
            "#: probe.sh:1\nmsgid \"\"\n\"multi\\n\"\n\"line\"\nmsgstr \"\"\n"
        );
        // One entry per string, anchored on its own line.
        assert_eq!(
            render("echo $\"one\" $\"two\"\necho $\"three\""),
            "#: probe.sh:1\nmsgid \"one\"\nmsgstr \"\"\n\
             #: probe.sh:1\nmsgid \"two\"\nmsgstr \"\"\n\
             #: probe.sh:2\nmsgid \"three\"\nmsgstr \"\"\n"
        );
        assert_eq!(
            render("echo $\"\""),
            "#: probe.sh:1\nmsgid \"\"\nmsgstr \"\"\n"
        );
    }

    /// GNU yy_input_name() convention: the script path as given, the literal
    /// `-c` for -c input, the shell's own argv[0] for standard input.
    #[test]
    fn invocation_source_name_follows_gnu_convention() {
        let mut invocation = ShellInvocation::parse(&[]).unwrap();
        assert_eq!(invocation_source_name(&invocation), process_argv0());
        invocation.command = Some("echo hi".to_string());
        assert_eq!(invocation_source_name(&invocation), "-c");
        invocation.command = None;
        invocation.script = Some("D:/repo/probe.sh".to_string());
        assert_eq!(invocation_source_name(&invocation), "D:/repo/probe.sh");
    }

    /// niubash#692: the --debug dispatch must hand the invocation's
    /// explicit --rcfile to the engine preset — dropping it was the
    /// defect — and --norc must gate it like every other route.
    #[test]
    fn debug_startup_file_maps_rcfile_unless_norc() {
        let mut invocation = ShellInvocation::parse(&[]).unwrap();
        assert_eq!(debug_startup_file(&invocation), None);
        invocation.rc_file = Some("rc.sh".to_string());
        assert_eq!(debug_startup_file(&invocation), Some("rc.sh".to_string()));
        invocation.no_rc = true;
        assert_eq!(debug_startup_file(&invocation), None);
    }
}
