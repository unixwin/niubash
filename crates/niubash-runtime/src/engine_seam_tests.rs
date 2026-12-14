mod tests {
    use std::path::{Path, PathBuf};

    use super::super::*;

    /// Engine module roots no source outside this file may name,
    /// whether as a `rubash::<root>` path or as a `<root>` item of a
    /// brace-list `use` of the rubash crate: the executor module and
    /// its crate-root re-exports, the driver hooks, the builtins, and
    /// the engine's history list. The match is on the whole first
    /// segment, so `history_expand` (tier B) stays allowed.
    const CONFINED_ROOTS: [&str; 6] = [
        "executor",
        "Executor",
        "ExecuteError",
        "script_driver",
        "builtins",
        "history",
    ];

    /// The tier-C executor door, in receiver and associated
    /// spelling.
    const DOOR_CALLS: [&str; 4] = [
        ".executor(",
        ".executor_mut(",
        "Session::executor(",
        "Session::executor_mut(",
    ];

    /// The first path segment after each `rubash::` in `text`, with
    /// the byte offset of the reach. A brace-list `use` of the crate
    /// yields one entry per top-level item.
    fn rubash_path_roots(text: &str) -> Vec<(String, usize)> {
        const CRATE: &str = "rubash::";
        let mut roots = Vec::new();
        let mut from = 0;
        while let Some(found) = text[from..].find(CRATE) {
            let start = from + found;
            from = start + CRATE.len();
            let glued = text[..start]
                .chars()
                .next_back()
                .is_some_and(|ch| ch.is_alphanumeric() || ch == '_');
            if glued {
                continue;
            }
            let rest = &text[from..];
            match rest.strip_prefix('{') {
                Some(list) => roots.extend(
                    use_list_items(list)
                        .into_iter()
                        .map(|item| (first_segment(item), start)),
                ),
                None => roots.push((first_segment(rest), start)),
            }
        }
        roots
    }

    fn first_segment(path: &str) -> String {
        path.trim_start()
            .chars()
            .take_while(|ch| ch.is_alphanumeric() || *ch == '_')
            .collect()
    }

    /// The top-level items of a use list; `list` starts just past
    /// the opening brace.
    fn use_list_items(list: &str) -> Vec<&str> {
        let mut items = Vec::new();
        let mut depth = 0usize;
        let mut item_start = 0;
        for (index, ch) in list.char_indices() {
            match ch {
                '{' => depth += 1,
                '}' if depth == 0 => {
                    items.push(&list[item_start..index]);
                    break;
                }
                '}' => depth -= 1,
                ',' if depth == 0 => {
                    items.push(&list[item_start..index]);
                    item_start = index + 1;
                }
                _ => {}
            }
        }
        items
    }

    fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                rust_sources(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                out.push(path);
            }
        }
    }

    fn line_of(text: &str, offset: usize) -> usize {
        text[..offset].matches('\n').count() + 1
    }

    fn door_calls(path: &Path, text: &str, violations: &mut Vec<String>) {
        for door in DOOR_CALLS {
            for (offset, _) in text.match_indices(door) {
                violations.push(format!(
                    "{}:{}: executor door `{door}`",
                    path.display(),
                    line_of(text, offset)
                ));
            }
        }
    }

    /// The scanner must see what it is meant to forbid: every
    /// confined spelling is caught, and the tier-B neighbours are
    /// not.
    #[test]
    fn ratchet_scanner_catches_confined_spellings() {
        let sample = "use rubash::{decode_to_visible_text, executor::Executor, lexer::tokenize};\n\
                      use rubash::api::{RunOptions, Session};\n\
                      let poll = rubash::executor::ExecuteError::SigintUnwind;\n\
                      rubash::script_driver::inject_console_ctrl_c();\n\
                      let size = rubash::history::SessionHistory::size_limit(None);\n\
                      let engine = rubash::history_expand::HistChars::default();\n";
        let roots: Vec<String> = rubash_path_roots(sample)
            .into_iter()
            .map(|(root, _)| root)
            .collect();
        assert_eq!(
            roots,
            [
                "decode_to_visible_text",
                "executor",
                "lexer",
                "api",
                "executor",
                "script_driver",
                "history",
                "history_expand",
            ]
        );
        let confined: Vec<&str> = roots
            .iter()
            .map(String::as_str)
            .filter(|root| CONFINED_ROOTS.contains(root))
            .collect();
        assert_eq!(
            confined,
            ["executor", "executor", "script_driver", "history"]
        );

        // An identifier that merely ends in `rubash` is not the crate.
        // Assembled at run time: the API ledger's completeness scan
        // (rubash scripts/check-api-ledger.py) reads string literals
        // too, and must not count this sample as a consumed path.
        let glued = ["let note = my_", "rubash", "::executor::Executor;"].concat();
        assert!(rubash_path_roots(&glued).is_empty());
    }

    /// The structure ratchet (niubash#1121): outside the seam (this
    /// file and its extracted test suite), no source of this crate
    /// (library and integration tests alike, in-crate test modules
    /// included) names a confined engine module or calls the executor
    /// door, and the `niu` binary never calls the executor door. A
    /// reach that has no contract face yet goes in this module with a
    /// census row; one whose face has landed is migrated instead.
    #[test]
    fn retained_engine_reaches_stay_behind_the_seam() {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let seam = manifest.join("src").join("engine_seam.rs");
        let seam_tests = manifest.join("src").join("engine_seam_tests.rs");
        let mut runtime = Vec::new();
        rust_sources(&manifest.join("src"), &mut runtime);
        rust_sources(&manifest.join("tests"), &mut runtime);
        assert!(
            runtime.contains(&seam),
            "the source walk must reach this crate's own sources"
        );

        let mut violations = Vec::new();
        for path in runtime
            .iter()
            .filter(|path| **path != seam && **path != seam_tests)
        {
            let text = std::fs::read_to_string(path).unwrap();
            for (root, offset) in rubash_path_roots(&text) {
                if CONFINED_ROOTS.contains(&root.as_str()) {
                    violations.push(format!(
                        "{}:{}: engine module `{root}` named outside the seam",
                        path.display(),
                        line_of(&text, offset)
                    ));
                }
            }
            door_calls(path, &text, &mut violations);
        }

        // The `niu` binary's sources: its driver-layer engine reaches
        // are its own (see the census), but the executor door is the
        // runtime's to hold, behind the narrow `Shell` faces.
        let binary_src = manifest.join("..").join("..").join("src");
        let mut binary = Vec::new();
        rust_sources(&binary_src, &mut binary);
        for path in &binary {
            let text = std::fs::read_to_string(path).unwrap();
            door_calls(path, &text, &mut violations);
        }

        assert!(
            violations.is_empty(),
            "engine reaches past rubash::api must live in engine_seam.rs \
             or its test suite (niubash#1121 ratchet):\n{}",
            violations.join("\n")
        );
    }

    /// The host classification keeps the engine's routing classes
    /// apart and renders everything else the way the engine displays
    /// it.
    #[test]
    fn ast_outcome_classifies_engine_errors() {
        assert_eq!(AstOutcome::classify(Ok(())), AstOutcome::Completed);
        assert_eq!(
            AstOutcome::classify(Err(ExecuteError::ExitCode(3))),
            AstOutcome::ExitCode(3)
        );
        assert_eq!(
            AstOutcome::classify(Err(ExecuteError::Return(4))),
            AstOutcome::Return(4)
        );
        assert_eq!(
            AstOutcome::classify(Err(ExecuteError::ExpansionFailure(1))),
            AstOutcome::ExpansionFailure(1)
        );
        assert_eq!(
            AstOutcome::classify(Err(ExecuteError::FatalFunctionError(2))),
            AstOutcome::FatalFunctionError(2)
        );
        assert_eq!(
            AstOutcome::classify(Err(ExecuteError::SigintUnwind)),
            AstOutcome::SigintUnwind
        );
        assert_eq!(
            AstOutcome::classify(Err(ExecuteError::CommandNotFound("nope".to_string()))),
            AstOutcome::CommandNotFound("nope".to_string())
        );
        let closed = std::io::Error::from_raw_os_error(232);
        let rendered = ExecuteError::IoError(std::io::Error::from_raw_os_error(232)).to_string();
        assert_eq!(
            AstOutcome::classify(Err(ExecuteError::IoError(closed))),
            AstOutcome::Failed {
                message: rendered,
                broken_pipe: true,
            }
        );
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let rendered =
            ExecuteError::IoError(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
                .to_string();
        assert_eq!(
            AstOutcome::classify(Err(ExecuteError::IoError(denied))),
            AstOutcome::Failed {
                message: rendered,
                broken_pipe: false,
            }
        );
    }
}
