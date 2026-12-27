mod tests {
    use super::super::*;
    use ruline::Span;

    fn suggestion(value: &str, start: usize, end: usize) -> Suggestion {
        Suggestion {
            value: value.to_string(),
            display_override: None,
            description: None,
            style: None,
            extra: None,
            span: Span { start, end },
            append_whitespace: false,
            match_indices: None,
        }
    }

    #[test]
    fn common_prefix_is_the_shared_typed_extension() {
        let values = [
            suggestion("alpha.txt", 3, 5),
            suggestion("alpine.txt", 3, 5),
        ];
        assert_eq!(InsertStopMenu::common_prefix(&values), "alp");
    }

    #[test]
    fn common_prefix_of_a_lone_value_is_the_value() {
        let values = [suggestion("only-dir/", 3, 5)];
        assert_eq!(InsertStopMenu::common_prefix(&values), "only-dir/");
    }

    #[test]
    fn common_prefix_handles_multibyte_values() {
        let values = [suggestion("café-one", 3, 4), suggestion("café-two", 3, 4)];
        assert_eq!(InsertStopMenu::common_prefix(&values), "café-");
    }

    #[test]
    fn common_prefix_can_be_empty() {
        let values = [suggestion("alpha", 0, 1), suggestion("beta", 0, 1)];
        assert_eq!(InsertStopMenu::common_prefix(&values), "");
    }
}
