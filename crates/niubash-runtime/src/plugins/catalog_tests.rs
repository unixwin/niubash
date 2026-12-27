mod tests {
    use super::super::*;

    #[test]
    fn catalog_covers_the_three_managers_with_origins() {
        let entries = catalog_entries();
        let ids: Vec<&str> = entries.iter().map(|entry| entry.id).collect();
        // Registration order: the flagship manager (oh-my-bash) first.
        assert_eq!(ids, ["oh-my-bash", "bash-it", "bash-completion"], "{ids:?}");
        for entry in &entries {
            assert!(entry.origin.starts_with("https://github.com/"), "{entry:?}");
            assert!(!entry.license.is_empty(), "{entry:?}");
            assert!(!entry.summary.is_empty(), "{entry:?}");
        }
        // The GPL project is annotated as such (fetch-on-demand only).
        let bash_completion = catalog_entry("bash-completion").unwrap();
        assert_eq!(bash_completion.license, "GPL-2.0-or-later");
    }

    #[test]
    fn catalog_entry_lookup_misses_cleanly() {
        assert!(catalog_entry("nope").is_none());
    }
}
