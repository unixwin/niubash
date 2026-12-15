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
