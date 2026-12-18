//! The api-seam structure ratchet (niubash#1121, tightened by its
//! closure).
//!
//! History: the host's engine reaches used to be enumerable in one
//! retained-seam module (`engine_seam.rs`), whose in-crate test
//! scanned every OTHER source file for confined engine modules and
//! tier-C executor-door calls. The rubash#4249 Phase-1 contract faces
//! retired every retained row, the seam module was deleted, and this
//! test is the tightened form: there is no seam left to hold a reach,
//! so NO source of this crate — library, integration tests, and
//! in-crate test modules alike — may name a confined engine module
//! (`rubash::executor`, `rubash::script_driver`, `rubash::builtins`,
//! `rubash::history`, the `Executor`/`ExecuteError` crate re-exports)
//! or call the tier-C door (`Session::executor` / `Session::executor_mut`),
//! and the `niu` binary never calls the door either. The tier-B
//! families the API ledger deliberately keeps in the engine's modules
//! (`lexer`, `parser`, `history_expand`, `special_paths`, `invocation`,
//! `usage`, and the crate-root `Ast`/`Token`/`decode_to_visible_text`
//! re-exports) stay allowed everywhere.
//!
//! A new engine reach does not belong here — it belongs on
//! `rubash::api` (an engine-side PR, the #1121 direction), or, if one
//! is genuinely retained, back behind a seam module with a census row
//! and an exemption in this scanner. Either way this test must fail
//! first.

use std::path::{Path, PathBuf};

/// Engine module roots no source may name, whether as a
/// `rubash::<root>` path or as a `<root>` item of a brace-list `use`
/// of the rubash crate. The match is on the whole first segment, so
/// the tier-B neighbours (`history_expand`, `lexer`, `parser`,
/// `special_paths`, `invocation`, `usage`) stay allowed.
const CONFINED_ROOTS: [&str; 6] = [
    "executor",
    "Executor",
    "ExecuteError",
    "script_driver",
    "builtins",
    "history",
];

/// The tier-C executor door, in receiver and associated spelling.
const DOOR_CALLS: [&str; 4] = [
    ".executor(",
    ".executor_mut(",
    "Session::executor(",
    "Session::executor_mut(",
];

/// The first path segment after each `rubash::` in `text`, with the
/// byte offset of the reach. A brace-list `use` of the crate yields
/// one entry per top-level item.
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

/// The top-level items of a use list; `list` starts just past the
/// opening brace.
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

/// The scanner must see what it is meant to forbid: every confined
/// spelling is caught, and the tier-B neighbours are not.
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
    let glued = ["let note = my_", "rubash", "::executor::Executor;"].concat();
    assert!(rubash_path_roots(&glued).is_empty());
}

/// The tightened structure ratchet: no source of this crate (library
/// and integration tests alike, in-crate test modules included) names
/// a confined engine module or calls the executor door, and the `niu`
/// binary never calls the door. A reach whose contract face has not
/// landed goes back behind a seam module with a census row and an
/// explicit exemption here — never inline at its call site.
#[test]
fn retained_engine_reaches_stay_behind_the_seam() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut runtime = Vec::new();
    rust_sources(&manifest.join("src"), &mut runtime);
    rust_sources(&manifest.join("tests"), &mut runtime);
    assert!(
        runtime.iter().any(|path| path.ends_with("shell.rs")),
        "the source walk must reach this crate's own sources"
    );

    // This file is the only exemption: it is the scanner, and it must
    // spell the forbidden roots and the door to define them (the
    // scanner self-test proves it sees them). Every OTHER file — the
    // library, the in-crate test modules, every integration test — is
    // scanned without exception.
    let ratchet = manifest.join("tests").join("api_seam_ratchet.rs");

    let mut violations = Vec::new();
    for path in &runtime {
        if *path == ratchet {
            continue;
        }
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
        for door in DOOR_CALLS {
            for (offset, _) in text.match_indices(door) {
                violations.push(format!(
                    "{}:{}: executor door `{door}`",
                    path.display(),
                    line_of(&text, offset)
                ));
            }
        }
    }

    // The `niu` binary's sources: its driver-layer engine reaches
    // are its own (recorded in the API ledger §2), but the executor
    // door is the runtime's to hold, behind the narrow `Shell` faces.
    let binary_src = manifest.join("..").join("..").join("src");
    let mut binary = Vec::new();
    rust_sources(&binary_src, &mut binary);
    for path in &binary {
        let text = std::fs::read_to_string(path).unwrap();
        for door in DOOR_CALLS {
            for (offset, _) in text.match_indices(door) {
                violations.push(format!(
                    "{}:{}: executor door `{door}`",
                    path.display(),
                    line_of(&text, offset)
                ));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "engine reaches past rubash::api must live on the contract \
         (rubash#4249 Phase 1 closed niubash#1121's retained seam; a \
         genuinely retained reach needs a seam module with a census row \
         and an explicit exemption in this scanner):\n{}",
        violations.join("\n")
    );
}
