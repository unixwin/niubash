//! Structural ratchet for `niubash#894` (completion/ ownership ledger).
//!
//! Ensures every non-test `.rs` source file under
//! `crates/niubash-runtime/src/completion/` (including nested subdirectories)
//! is explicitly registered in `docs/audit/completion-ownership.md`, no deleted
//! file lingers in the ledger, and the menu/presentation modules stay
//! explicitly marked as `呈现，非生产`.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

fn workspace_root() -> PathBuf {
    // CARGO_MANIFEST_DIR is `<repo>/crates/niubash-runtime`.
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

fn collect_completion_sources(
    base: &Path,
    dir: &Path,
    out: &mut BTreeSet<String>,
) -> io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        if file_type.is_dir() {
            collect_completion_sources(base, &path, out)?;
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
            continue;
        }
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if file_name.ends_with("_tests.rs") {
            continue;
        }
        let rel = path.strip_prefix(base).map_err(io::Error::other)?;
        let normalized = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        out.insert(normalized);
    }
    Ok(())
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

    let mut actual_files = BTreeSet::new();
    collect_completion_sources(&completion_dir, &completion_dir, &mut actual_files)
        .expect("walk crates/niubash-runtime/src/completion/");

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
