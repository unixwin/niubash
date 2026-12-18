//! niubash#313 — Retired payload names must be swept on upgrade AND
//! on uninstall.
//!
//! Inno Setup's [Files] overwrites but never removes: a file an
//! earlier build shipped and the current payload retired survives
//! every upgrade, and — sitting in {app} after uninstall — keeps the
//! directory alive. The fix sweeps the known retired shapes through
//! [InstallDelete] (before extraction, on upgrade) and
//! [UninstallDelete] (after the uninstall log replay), and removes
//! both install dirs from the user PATH in the post-uninstall step
//! (since niubash#1144 also from the system PATH when the uninstaller
//! is elevated — the routine is scope-aware).
//! These static guards pin that surface in installer/niubash.iss so
//! a future edit cannot silently drop a sweep.

use std::path::PathBuf;

fn iss() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("installer")
        .join("niubash.iss");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

/// The body of one `[Section]` (up to the next section header).
fn section<'a>(text: &'a str, name: &str) -> &'a str {
    let header = format!("[{name}]");
    let start = text
        .find(&header)
        .unwrap_or_else(|| panic!("section {header} missing from niubash.iss"));
    let body = &text[start + header.len()..];
    match body.find("\n[") {
        Some(end) => &body[..end],
        None => body,
    }
}

const RETIRED_SHAPES: &[&str] = &[
    "{app}\\niubash.exe",
    "{app}\\niu.exe.old-*",
    "{app}\\winuxcmd\\bin\\*.bak-*",
    "{app}\\winuxcmd\\bin\\*.old-*",
    "{app}\\winuxcmd\\bin\\*.niu-old-*",
    "{app}\\winuxcmd\\usr\\bin\\*.bak-*",
    "{app}\\winuxcmd\\usr\\bin\\*.old-*",
    "{app}\\winuxcmd\\usr\\bin\\*.niu-old-*",
];

#[test]
fn install_delete_sweeps_retired_shapes() {
    let text = iss();
    let body = section(&text, "InstallDelete");
    for shape in RETIRED_SHAPES {
        assert!(
            body.contains(&format!("Name: \"{shape}\"")),
            "[InstallDelete] must sweep {shape}"
        );
    }
}

#[test]
fn uninstall_delete_sweeps_retired_shapes() {
    let text = iss();
    let body = section(&text, "UninstallDelete");
    for shape in RETIRED_SHAPES {
        assert!(
            body.contains(&format!("Name: \"{shape}\"")),
            "[UninstallDelete] must sweep {shape}"
        );
    }
}

/// The `[Code]` routine starting at `header`, through its closing
/// column-0 `end;` (nested blocks close indented).
fn routine<'a>(text: &'a str, header: &str) -> &'a str {
    let start = text
        .find(header)
        .unwrap_or_else(|| panic!("`{header}` missing from niubash.iss"));
    let body = &text[start..];
    match body.find("\nend;") {
        Some(end) => &body[..end + "\nend;".len()],
        None => body,
    }
}

#[test]
fn post_uninstall_removes_app_dirs_from_user_path() {
    let text = iss();
    // niubash#1144 made the sweep scope-aware: one routine serves the user
    // PATH (MachineScope = False) and the system PATH (True).
    let sweep = routine(&text, "procedure RemoveInstallDirsFromPath(");
    assert!(
        sweep.contains("'\\winuxcmd\\bin'"),
        "the winuxcmd bin dir must be part of the PATH sweep:\n{sweep}"
    );
    let handler = routine(&text, "procedure CurUninstallStepChanged(");
    let post_uninstall = handler
        .find("usPostUninstall")
        .map(|at| &handler[at..])
        .expect("the cleanup must be wired to the post-uninstall step");
    assert!(
        handler.contains("CapturedUninstallMachineScope := ThisInstallIsMachineScope();")
            && post_uninstall.contains("RemoveInstallDirsFromPath(CapturedUninstallMachineScope);"),
        "the scoped PATH cleanup must capture scope before uninstall and run after uninstall:\n{handler}"
    );
}
