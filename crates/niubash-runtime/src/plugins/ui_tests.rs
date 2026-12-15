mod tests {
    use super::super::*;

    #[test]
    fn command_table_has_no_duplicate_verbs() {
        let mut ids: Vec<&str> = UI_VERBS.iter().map(|entry| entry.verb).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), UI_VERBS.len());
    }

    #[test]
    fn help_footer_lists_every_cli_form() {
        let footer = help_footer();
        for entry in UI_VERBS {
            assert!(footer.contains(entry.cli), "missing {:#?}", entry.cli);
        }
    }

    #[test]
    fn row_line_matches_the_lazy_anatomy() {
        let row = UiRow {
            id: "oh-my-bash".into(),
            kind: UiRowKind::Source { missing: true },
            state: "missing".into(),
            hint: "abc123 · oh-my-bash".into(),
        };
        let line = row.line();
        assert!(line.contains("[missing]"), "{line}");
        assert!(line.contains("oh-my-bash — "), "{line}");
        // Piped output must stay escape-free (text_style is TTY-gated).
        assert!(!line.contains('\x1b'), "{line:?}");
    }

    #[test]
    fn verbs_for_source_follow_the_missing_state() {
        // niubash#647: no trust verb exists; every source row offers the
        // lifecycle verbs, and a missing tree additionally offers removal.
        let ready = UiRowKind::Source { missing: false };
        let labels: Vec<&str> = ready.verbs().iter().map(|entry| entry.verb).collect();
        assert!(labels.contains(&"update"), "{labels:?}");
        assert!(!labels.contains(&"remove-source"), "{labels:?}");
        let missing = UiRowKind::Source { missing: true };
        let labels: Vec<&str> = missing.verbs().iter().map(|entry| entry.verb).collect();
        assert!(labels.contains(&"remove-source"), "{labels:?}");
    }

    #[test]
    fn info_only_recipes_offer_no_verbs() {
        let kind = UiRowKind::Recipe {
            installable: false,
            installed: false,
        };
        assert!(kind.verbs().is_empty());
    }

    #[test]
    fn inventory_orders_sections_attention_first() {
        let sections = inventory();
        let titles: Vec<&str> = sections.iter().map(|s| s.title.as_str()).collect();
        let needs = titles
            .iter()
            .position(|t| t.starts_with("Needs repair"))
            .expect("missing-tree section exists");
        let ready = titles
            .iter()
            .position(|t| t.starts_with("Installed & ready"))
            .expect("ready section exists");
        let collections = titles
            .iter()
            .position(|t| t.starts_with("Collections"))
            .expect("collections section exists");
        let global = titles
            .iter()
            .position(|t| t.starts_with("Global"))
            .expect("global section exists");
        assert!(needs < ready, "{titles:?}");
        assert!(ready < collections, "{titles:?}");
        assert!(collections < global, "{titles:?}");
    }

    #[test]
    fn apply_verb_rejects_unknown_verbs() {
        let err = apply_verb("explode", "x").unwrap_err().to_string();
        assert!(err.contains("no such UI verb"), "{err}");
    }

    #[test]
    fn theme_rows_offer_activation_verbs() {
        let theme = UiRowKind::Theme {
            source_id: "oh-my-bash".into(),
        };
        let labels: Vec<&str> = theme.verbs().iter().map(|entry| entry.verb).collect();
        assert!(labels.contains(&"enable"), "{labels:?}");
        assert!(labels.contains(&"disable"), "{labels:?}");
    }

    /// niubash#170: an installed theme-bearing source contributes a
    /// Themes section whose rows are theme rows (the preview pane's
    /// subjects), one per theme, sorted by name.
    #[test]
    fn inventory_lists_a_themes_section_for_theme_sources() {
        use crate::test_support::PROCESS_STATE_LOCK;
        use std::path::PathBuf;
        use std::time::{SystemTime, UNIX_EPOCH};

        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let temp =
            std::env::temp_dir().join(format!("ui-theme-section-{}-{nanos}", std::process::id()));
        std::env::set_var(
            "NIU_PLUGIN_SOURCES_ROOT",
            temp.join("sources").to_string_lossy().to_string(),
        );
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::plugins::sources::add_source(crate::plugins::sources::SourceInstallRequest {
                adapter: None,
                origin: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../../tests/fixtures/sources/oh-my-bash")
                    .to_string_lossy()
                    .into_owned(),
                ref_name: None,
                commit: None,
                expected_checksum: None,
                id: None,
                entry: None,
                fetch_budget: None,
                credential_guard: false,
            })
            .expect("fixture source add must succeed");

            let sections = inventory();
            let themes = sections
                .iter()
                .find(|section| section.title.starts_with("Themes"))
                .expect("installed theme source must contribute a Themes section");
            assert!(!themes.rows.is_empty(), "{:?}", themes.rows);
            let names: Vec<&str> = themes.rows.iter().map(|row| row.id.as_str()).collect();
            assert!(names.contains(&"robbyrussell"), "{names:?}");
            assert!(
                names.windows(2).all(|pair| pair[0] <= pair[1]),
                "theme rows must be sorted by name: {names:?}"
            );
            for row in &themes.rows {
                let UiRowKind::Theme { source_id } = &row.kind else {
                    panic!("theme section row must be a Theme row: {row:?}");
                };
                assert_eq!(source_id, "oh-my-bash", "{row:?}");
            }
        }));
        std::env::remove_var("NIU_PLUGIN_SOURCES_ROOT");
        let _ = crate::plugins::sources::remove_source("oh-my-bash");
        let _ = std::fs::remove_dir_all(&temp);
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    }
}
