//! niubash#1144 §7.1: round-trip proof for the single-form shortcuts.
//!
//! The shortcut behavior itself cannot be pinned by a real installer run in
//! CI, so these tests exercise the exact COM path double-clicking uses:
//! write a `.lnk` through [`niubash_runtime::shortcut::write_shortcut`],
//! then load it back through `read_shortcut` and assert the parameters —
//! the direct `niu.exe` target, empty arguments, the Niubash icon, the
//! working directory, and the update-only install semantics. A vtable
//! drift in the hand-declared shell-link interfaces fails loudly here.
//! (The WT-form tests of niubash#211 are deleted with the form itself.)

#![cfg(windows)]

use niubash_runtime::shortcut::{install_shortcuts, read_shortcut, write_shortcut, ShortcutPlan};
use std::path::{Path, PathBuf};

fn canonical(path: &Path) -> PathBuf {
    let c = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let s = c.as_os_str().to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(stripped) => PathBuf::from(stripped.to_string()),
        None => c,
    }
}

fn assert_same_path(left: &Path, right: &Path) {
    assert_eq!(canonical(left), canonical(right));
}

fn stage_targets(temp: &Path) -> (PathBuf, PathBuf) {
    let niu = temp.join("Niubash").join("niu.exe");
    let icon = temp.join("Niubash").join("assets").join("niubash-icon.ico");
    for file in [&niu, &icon] {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, b"staged").unwrap();
    }
    (niu, icon)
}

fn single_form_plan(temp: &Path, niu: &Path, icon: &Path) -> ShortcutPlan {
    ShortcutPlan {
        target: niu.to_path_buf(),
        arguments: String::new(),
        working_directory: temp.to_path_buf(),
        icon: Some(icon.to_path_buf()),
    }
}

#[test]
fn single_form_shortcut_round_trips_direct_exe() {
    let temp = tempfile::tempdir().unwrap();
    let (niu, icon) = stage_targets(temp.path());
    let lnk = temp.path().join("desktop").join("Niubash.lnk");

    write_shortcut(&single_form_plan(temp.path(), &niu, &icon), &lnk).unwrap();
    let readback = read_shortcut(&lnk).unwrap();

    assert_same_path(&readback.target, &niu);
    assert_eq!(readback.arguments, "");
    assert_same_path(readback.icon.as_deref().unwrap_or(Path::new("")), &icon);
    assert_same_path(&readback.working_directory, temp.path());
}

#[test]
fn install_shortcuts_updates_existing_and_skips_absent_links() {
    let temp = tempfile::tempdir().unwrap();
    let (niu, icon) = stage_targets(temp.path());
    let desktop = temp.path().join("Desktop").join("Niubash.lnk");
    let start_menu = temp
        .path()
        .join("Programs")
        .join("Niubash")
        .join("Niubash.lnk");

    std::fs::create_dir_all(desktop.parent().unwrap()).unwrap();
    write_shortcut(&single_form_plan(temp.path(), &niu, &icon), &desktop).unwrap();

    // update-only: the existing link is rewritten; the absent Start-menu
    // link is skipped, NOT created.
    let summary = install_shortcuts(
        &single_form_plan(temp.path(), &niu, &icon),
        &desktop,
        &start_menu,
        true,
    )
    .unwrap();
    assert_eq!(summary.written, vec![desktop.clone()]);
    assert_eq!(summary.skipped, vec![start_menu.clone()]);
    assert!(!start_menu.is_file());

    // Without update-only both links are created (standalone run).
    let summary = install_shortcuts(
        &single_form_plan(temp.path(), &niu, &icon),
        &desktop,
        &start_menu,
        false,
    )
    .unwrap();
    assert_eq!(summary.written, vec![desktop.clone(), start_menu.clone()]);
}
