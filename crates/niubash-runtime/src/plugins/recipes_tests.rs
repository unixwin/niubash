mod tests {
    use super::super::*;

    #[test]
    fn compiled_in_index_parses_and_is_unique() {
        let all = recipes();
        assert!(
            all.len() > 400,
            "expected a full seed index, got {}",
            all.len()
        );
        let mut ids: Vec<&str> = all.iter().map(|r| r.id.as_str()).collect();
        let total = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), total, "duplicate recipe ids in the index");
    }

    #[test]
    fn manager_rows_derive_from_adapters() {
        for id in ["oh-my-bash", "bash-it", "bash-completion"] {
            let found = recipe(id).expect("manager row");
            assert_eq!(found.category, RecipeCategory::Manager);
            assert!(matches!(found.driver, Some(RecipeDriver::Git { .. })));
        }
        // The generic adapter has no catalog row (never auto-installed).
        assert!(recipe("generic").is_none());
    }

    #[test]
    fn seed_covers_the_named_ecosystem_assets() {
        for id in [
            "omb-theme-agnoster",
            "omb-plugin-git",
            "bashit-alias-git",
            "bashit-plugin-fzf", // if present in corpus
            "bash-completion",
            "bash-preexec",
            "bpkg",
            "basher",
            "starship",
            "fzf",
            "bash-git-prompt",
            "sexy-bash-prompt",
        ] {
            if id == "bashit-plugin-fzf" {
                // corpus-dependent; only assert when present
                continue;
            }
            assert!(recipe(id).is_some(), "missing seed recipe '{id}'");
        }
    }

    #[test]
    fn every_category_has_rows() {
        // The five named classes (managers/themes/plugins/completions/
        // prompts) plus the omb alias rows must all be non-empty.
        for category in [
            RecipeCategory::Manager,
            RecipeCategory::Theme,
            RecipeCategory::Plugin,
            RecipeCategory::Completion,
            RecipeCategory::Prompt,
            RecipeCategory::Alias,
        ] {
            let count = recipes()
                .iter()
                .filter(|recipe| recipe.category == category)
                .count();
            assert!(count > 0, "category '{}' has no rows", category.as_str());
        }
        let prompts = recipes()
            .iter()
            .filter(|recipe| recipe.category == RecipeCategory::Prompt)
            .count();
        assert!(prompts >= 4, "prompt category too thin: {prompts}");
    }

    #[test]
    fn download_recipes_carry_platform_rows() {
        let starship = recipe("starship").expect("starship recipe");
        let Some(RecipeDriver::Download { downloads, .. }) = &starship.driver else {
            panic!("starship must be an executable-tool (download) recipe");
        };
        assert!(downloads.contains_key("windows-x64"), "{downloads:?}");
        assert!(downloads.contains_key("linux-x64"), "{downloads:?}");
    }

    /// Download retraction (owner ruling 2026-10-04): the rows stay as
    /// catalog metadata and `add` recommends package managers — fully
    /// offline, no fetch is ever attempted.
    #[test]
    fn download_recipes_recommend_package_managers_instead_of_fetching() {
        let fzf = recipe("fzf").expect("fzf recipe");
        let Some(RecipeDriver::Download { version, .. }) = &fzf.driver else {
            panic!("fzf must be an executable-tool (download) recipe");
        };
        let report = install("fzf").expect("install is a recommendation, never a fetch");
        assert_eq!(report.recipe_id, "fzf");
        assert!(
            report.summary.contains("package manager"),
            "{}",
            report.summary
        );
        assert!(
            report.summary.contains(version.as_str()),
            "{}",
            report.summary
        );
        let joined = report.next.join("\n");
        // Windows: wpm first (owner correction 2026-10-03), winget/scoop as
        // alternatives; non-Windows: native managers only, zero wpm
        // strings (the 688f224 red line holds — the line never compiles in).
        #[cfg(windows)]
        {
            assert!(joined.contains("wpm install fzf"), "{joined}");
            assert!(
                joined.find("wpm install") < joined.find("winget install"),
                "{joined}"
            );
        }
        #[cfg(not(windows))]
        assert!(
            !joined.contains("wpm"),
            "no wpm strings on non-Windows:\n{joined}"
        );
        assert!(
            joined.contains("winget install --id junegunn.fzf"),
            "{joined}"
        );
        assert!(joined.contains("scoop install fzf"), "{joined}");
        assert!(joined.contains("sudo apt install fzf"), "{joined}");
        assert!(joined.contains("sudo dnf install fzf"), "{joined}");
        assert!(joined.contains("brew install fzf"), "{joined}");
        assert!(
            joined.contains("https://github.com/junegunn/fzf/"),
            "the upstream URL must be the dead-end-free fallback:\n{joined}"
        );
        // Every recommendation line is a copy-pasteable command (the URL
        // excepted) and mentions no niu download verb.
        assert!(
            !joined.contains("niu plugin tool"),
            "retracted tool verbs must not surface:\n{joined}"
        );
    }

    /// Rows without a curated spelling table still recommend honestly
    /// (wpm on Windows + search-oriented generic lines + upstream), and
    /// niugit — carried by the wpm index but no public package manager —
    /// leads with wpm on Windows and points at its GitHub releases.
    #[test]
    fn uncurated_and_own_project_tools_recommend_upstream() {
        let niugit = install("niugit").expect("niugit recommendation");
        let joined = niugit.next.join("\n");
        #[cfg(windows)]
        assert!(joined.contains("wpm install niugit"), "{joined}");
        assert!(
            joined.contains("https://github.com/unixwin/niu-git/"),
            "{joined}"
        );
        assert!(
            !joined.contains("winget install --id"),
            "niu-git has no winget package:\n{joined}"
        );
        // The shell-facing one-liner exists for every known tool row and
        // names the platform's primary channel.
        for id in [
            "fzf", "starship", "ripgrep", "fd", "bat", "eza", "zoxide", "dust", "duf", "direnv",
        ] {
            let first =
                first_recommendation(id).unwrap_or_else(|| panic!("{id}: no first_recommendation"));
            #[cfg(windows)]
            assert_eq!(first, format!("wpm install {id}"), "{id}: {first}");
            #[cfg(not(windows))]
            assert!(
                first.starts_with("sudo apt") || first.starts_with("brew"),
                "{id}: {first}"
            );
        }
        assert!(first_recommendation("erdtree").is_some());
    }

    #[test]
    fn asset_recipes_reference_known_managers() {
        for found in recipes() {
            if let Some(manager) = &found.manager {
                assert!(
                    recipe(manager).is_some(),
                    "recipe '{}' references unknown manager '{manager}'",
                    found.id
                );
            }
        }
    }

    #[test]
    fn info_only_recipes_explain_instead_of_installing() {
        let ble = recipe("ble.sh").expect("ble.sh recipe");
        assert!(
            ble.driver.is_none(),
            "ble.sh is info-only (build from source)"
        );
    }

    /// The audited upstream-root entry files for every curated generic
    /// recipe (driver=git, kind=generic, entry=<file>) — observed 2026-10-02
    /// against each origin's root listing (GitHub contents API, wt61/journeyfix
    /// G1). The journey's `distro apply full` failed on bash-preexec because
    /// the seed named the bare id while upstream ships `bash-preexec.sh`
    /// (`sources.rs` entry validation: "entry file 'bash-preexec' not found").
    /// Every new curated generic entry must be audited into this table; a
    /// drifted `entry` fails here instead of inside a user's install.
    const AUDITED_UPSTREAM_ROOT_ENTRIES: &[(&str, &str)] = &[
        ("bash-preexec", "bash-preexec.sh"),
        ("liquidprompt", "liquidprompt"),
        ("bash-git-prompt", "gitprompt.sh"),
        ("bpkg", "bpkg.sh"),
        // niubash#171 collection curation (audited 2026-10-02 via the
        // GitHub contents API, wt61 pattern): the four independent recipes
        // the built-in collections carry.
        ("complete-alias", "complete_alias"),
        ("fzf-git.sh", "fzf-git.sh"),
        ("bash-sensible", "sensible.bash"),
        ("git-flow-completion", "git-flow-completion.bash"),
    ];

    #[test]
    fn curated_generic_entries_match_audited_upstream_roots() {
        for found in recipes() {
            let Some(RecipeDriver::Git {
                kind,
                entry: Some(entry),
                ..
            }) = &found.driver
            else {
                continue;
            };
            if kind != "generic" {
                continue;
            }
            let audited = AUDITED_UPSTREAM_ROOT_ENTRIES
                .iter()
                .find(|(id, _)| *id == found.id)
                .unwrap_or_else(|| {
                    panic!(
                        "curated generic recipe '{}' is not in the upstream-root audit table — \
                         audit its origin root and pin the entry file here",
                        found.id
                    )
                });
            assert_eq!(
                entry, &audited.1,
                "recipe '{}' entry drifted from the audited upstream root \
                 ({} ships '{}'): re-audit before changing the seed",
                found.id, found.id, audited.1
            );
        }
        // The table itself stays exactly as large as the curated set — an
        // orphaned row is a stale audit, not coverage.
        let curated: Vec<&str> = recipes()
            .iter()
            .filter_map(|found| match &found.driver {
                Some(RecipeDriver::Git {
                    kind,
                    entry: Some(_),
                    ..
                }) if kind == "generic" => Some(found.id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            curated.len(),
            AUDITED_UPSTREAM_ROOT_ENTRIES.len(),
            "audit table size must track the curated generic set: {curated:?}"
        );
    }

    /// The loader's dry run on a fixture skeleton: the recipe's declared entry
    /// must exist in a tree shaped like the upstream root, using the exact
    /// production validation path (`sources::add_source` with the recipe's
    /// request shape — offline, local-directory origin). This is the check the
    /// journey's `distro apply full` performs for real against GitHub.
    #[test]
    fn curated_entries_pass_the_loader_dry_run_on_a_skeleton() {
        use super::super::super::super::sources;
        let _guard = crate::test_support::PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        struct EnvGuard {
            name: &'static str,
            previous: Option<std::ffi::OsString>,
        }
        impl Drop for EnvGuard {
            fn drop(&mut self) {
                match &self.previous {
                    Some(value) => std::env::set_var(self.name, value),
                    None => std::env::remove_var(self.name),
                }
            }
        }
        let temp = std::env::temp_dir().join(format!(
            "niu-recipes-dryrun-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&temp).unwrap();
        let _root = EnvGuard {
            name: "NIU_PLUGIN_SOURCES_ROOT",
            previous: std::env::var_os("NIU_PLUGIN_SOURCES_ROOT"),
        };
        // Deliberately set AFTER the guard: the skeleton mirrors the audited
        // upstream root (the pinned entry file is the only required member).
        std::env::set_var(
            "NIU_PLUGIN_SOURCES_ROOT",
            temp.join("sources").to_string_lossy().as_ref(),
        );
        for (id, entry) in AUDITED_UPSTREAM_ROOT_ENTRIES {
            let skeleton = temp.join(id);
            std::fs::create_dir_all(&skeleton).unwrap();
            std::fs::write(skeleton.join(entry), "# fixture skeleton\n").unwrap();
            // The file adapter requires at least one *.sh/*.bash to detect
            // the tree (liquidprompt's real root ships tests.sh alongside
            // its extension-less entry).
            std::fs::write(skeleton.join("tests.sh"), "# skeleton probe\n").unwrap();
            let found = recipe(id).expect("curated generic recipe");
            let RecipeDriver::Git {
                kind,
                entry: Some(declared),
                origin: _,
            } = found.driver.as_ref().unwrap()
            else {
                panic!("{id}: expected a generic git driver with an entry");
            };
            assert_eq!(kind, "generic");
            let request = sources::SourceInstallRequest {
                adapter: Some("file".to_string()),
                origin: skeleton.to_string_lossy().into_owned(),
                id: Some(id.to_string()),
                entry: Some(declared.clone()),
                ..Default::default()
            };
            let record = sources::add_source(request)
                .unwrap_or_else(|err| panic!("{id}: loader dry run failed: {err:#}"));
            let _ = sources::remove_source(&record.id);
        }
        let _ = std::fs::remove_dir_all(&temp);
    }
}
