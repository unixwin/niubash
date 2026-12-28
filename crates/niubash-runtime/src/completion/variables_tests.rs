mod tests {
    use super::super::*;

    #[test]
    fn test_get_environment_variables() {
        // Mutates the process env: serialize with every other env-touching
        // test (Windows env races — wt61).
        let _env_lock = crate::test_support::PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // Inject a deterministic variable so this test does not depend on host env shape.
        std::env::set_var("NIU_TEST_ENV", "1");
        let vars = VariableCompleter::get_environment_variables();
        assert!(vars.iter().any(|k| k == "NIU_TEST_ENV"));
    }

    #[test]
    fn test_get_common_variables() {
        let vars = VariableCompleter::get_common_variables();
        assert!(vars.contains(&"PATH".to_string()));
        assert!(vars.contains(&"HOME".to_string()));
    }

    #[test]
    fn dollar_completion_dedupes_and_matches_case_sensitively() {
        // Mutates the process env: serialize with every other env-touching
        // test (Windows env races — wt61).
        let _env_lock = crate::test_support::PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        std::env::set_var("NIU_TEST_DUP_VAR", "1");
        let mut env_vars = HashMap::new();
        // An exported variable sits in both the process environment and the
        // session table; the old merge pushed it twice.
        env_vars.insert("NIU_TEST_DUP_VAR".to_string(), "1".to_string());
        env_vars.insert("NIU_TEST_DUP_VAR_EXTRA".to_string(), "2".to_string());

        let input = "echo $NIU_TEST_DUP_VAR";
        let context = crate::completion::CompletionContext::new(
            std::path::PathBuf::from("."),
            input.to_string(),
            input.len(),
        );
        let result = VariableCompleter::complete(&context, &env_vars)
            .unwrap()
            .expect("a $-prefixed prefix completes");
        assert_eq!(
            result.completions,
            vec![
                "$NIU_TEST_DUP_VAR".to_string(),
                "$NIU_TEST_DUP_VAR_EXTRA".to_string(),
            ],
            "one variable is offered once, whatever tables it lives in"
        );

        // The `${` spelling is preserved, same as `complete_names`.
        let braced_input = "echo ${NIU_TEST_DUP_VAR";
        let braced_context = crate::completion::CompletionContext::new(
            std::path::PathBuf::from("."),
            braced_input.to_string(),
            braced_input.len(),
        );
        let braced = VariableCompleter::complete(&braced_context, &env_vars)
            .unwrap()
            .expect("a ${-prefixed prefix completes");
        assert_eq!(
            braced.completions,
            vec![
                "${NIU_TEST_DUP_VAR}".to_string(),
                "${NIU_TEST_DUP_VAR_EXTRA}".to_string(),
            ]
        );

        // Case-sensitive, like GNU's all_variables_matching_prefix: `$ho`
        // does not match `$HOME`.
        let lower_input = "echo $niu_test_dup_var";
        let lower_context = crate::completion::CompletionContext::new(
            std::path::PathBuf::from("."),
            lower_input.to_string(),
            lower_input.len(),
        );
        assert!(
            VariableCompleter::complete(&lower_context, &env_vars)
                .unwrap()
                .is_none(),
            "a lowercase prefix must not match uppercase variables"
        );

        std::env::remove_var("NIU_TEST_DUP_VAR");
    }

    #[test]
    fn burndown_complete_variable_names_follow_variable_completion_function() {
        // bashline.c:2568 variable_completion_function: a bare name
        // completes bare names; `$`/`${` prefixes are preserved.
        let mut env_vars = HashMap::new();
        env_vars.insert("NIU_COMPLETE_VAR_ALPHA".to_string(), "1".to_string());
        env_vars.insert("NIU_COMPLETE_VAR_ALPINE".to_string(), "2".to_string());
        env_vars.insert("UNRELATED_NAME".to_string(), "3".to_string());

        let bare = VariableCompleter::complete_names("NIU_COMPLETE_VAR_AL", &env_vars)
            .expect("a bare prefix completes");
        assert_eq!(
            bare.completions,
            vec![
                "NIU_COMPLETE_VAR_ALPHA".to_string(),
                "NIU_COMPLETE_VAR_ALPINE".to_string()
            ]
        );
        assert_eq!(bare.common_prefix.as_deref(), Some("NIU_COMPLETE_VAR_ALP"));

        let dollar = VariableCompleter::complete_names("$NIU_COMPLETE_VAR_ALP", &env_vars)
            .expect("a $-prefixed prefix completes");
        assert_eq!(
            dollar.completions,
            vec![
                "$NIU_COMPLETE_VAR_ALPHA".to_string(),
                "$NIU_COMPLETE_VAR_ALPINE".to_string()
            ]
        );

        let braced = VariableCompleter::complete_names("${NIU_COMPLETE_VAR_ALP", &env_vars)
            .expect("a ${-prefixed prefix completes");
        assert_eq!(
            braced.completions,
            vec![
                "${NIU_COMPLETE_VAR_ALPHA}".to_string(),
                "${NIU_COMPLETE_VAR_ALPINE}".to_string()
            ]
        );

        // The prefix is case-sensitive, like all_variables_matching_prefix.
        assert!(VariableCompleter::complete_names("niu_complete_var", &env_vars).is_none());
    }
}
