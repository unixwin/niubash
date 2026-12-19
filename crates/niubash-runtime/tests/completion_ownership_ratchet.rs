//! Structural ratchet for `niubash#894` (completion/ ownership ledger).
//!
//! Ensures every non-test `.rs` source file under
//! `crates/niubash-runtime/src/completion/` is explicitly registered in
//! `docs/audit/completion-ownership.md`, no deleted file lingers in the
//! ledger, and the menu/presentation modules stay explicitly marked as
//! `呈现，非生产`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn workspace_root() -> PathBuf {
    // CARGO_MANIFEST_DIR is `<repo>/crates/niubash-runtime`.
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

fn parse_ledger_rows(markdown: &str) -> BTreeMap<String, String> {
    let mut rows = BTreeMap::new();
    for line in markdown.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('|')
            || trimmed.starts_with("| ---")
            || trimmed.starts_with("| File ")
        {
            continue;
        }
        let cells: Vec<&str> = trimmed
            .trim_matches('|')
            .split('|')
            .map(str::trim)
            .collect();
        if cells.len() < 2 {
            continue;
        }
        let file = cells[0].trim_matches('`');
        if file.ends_with(".rs") {
            rows.insert(file.to_string(), cells[1].to_string());
        }
    }
    rows
}

#[test]
fn completion_ownership_ledger_matches_source_files_and_presentation_rulings() {
    let root = workspace_root();
    let completion_dir = root.join("crates/niubash-runtime/src/completion");
    let ledger_path = root.join("docs/audit/completion-ownership.md");

    let actual_files: BTreeSet<String> = std::fs::read_dir(&completion_dir)
        .expect("read completion dir")
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            if path.extension()?.to_str()? != "rs" {
                return None;
            }
            let name = path.file_name()?.to_str()?.to_string();
            if name.ends_with("_tests.rs") {
                return None;
            }
            Some(name)
        })
        .collect();

    let ledger_text = std::fs::read_to_string(&ledger_path)
        .expect("docs/audit/completion-ownership.md must exist");
    let rows = parse_ledger_rows(&ledger_text);
    let ledger_files: BTreeSet<String> = rows.keys().cloned().collect();

    let missing: Vec<_> = actual_files.difference(&ledger_files).collect();
    let stale: Vec<_> = ledger_files.difference(&actual_files).collect();

    assert!(
        missing.is_empty() && stale.is_empty(),
        "docs/audit/completion-ownership.md is out of sync with crates/niubash-runtime/src/completion/:\n  missing from ledger: {missing:?}\n  stale in ledger: {stale:?}"
    );

    // The menu & styling modules must remain explicitly classified as
    // presentation-only ("呈现，非生产") per the #894/#863 ruling.
    for presentation_mod in [
        "column_menu.rs",
        "cycle_menu.rs",
        "gnu_menu.rs",
        "insert_menu.rs",
        "menu_open.rs",
        "file_colors.rs",
    ] {
        let role = rows
            .get(presentation_mod)
            .unwrap_or_else(|| panic!("{presentation_mod} missing from ledger"));
        assert!(
            role.contains("呈现，非生产"),
            "{presentation_mod} must be classified as 呈现，非生产, got: {role}"
        );
    }
}
