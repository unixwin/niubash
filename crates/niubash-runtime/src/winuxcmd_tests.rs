use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn override_can_point_to_exe_file() {
    let dir = unique_temp_dir("winuxcmd-file-override");
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("winuxcmd.exe");
    std::fs::write(&exe, b"").unwrap();

    assert_eq!(resolve_winuxcmd_override(&exe), Some(exe.clone()));

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn override_can_point_to_containing_dir() {
    let dir = unique_temp_dir("winuxcmd-dir-override");
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("winuxcmd.exe");
    std::fs::write(&exe, b"").unwrap();

    assert_eq!(resolve_winuxcmd_override(&dir), Some(exe));

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn invalid_override_is_ignored_by_resolver() {
    let dir = unique_temp_dir("winuxcmd-invalid-override");
    std::fs::create_dir_all(&dir).unwrap();
    let other = dir.join("other.exe");
    std::fs::write(&other, b"").unwrap();

    assert_eq!(resolve_winuxcmd_override(&other), None);
    assert_eq!(resolve_winuxcmd_override(&dir), None);

    let _ = std::fs::remove_dir_all(dir);
}

/// RAII guard restoring the process-global PATH when the test ends.
struct SavedPath(Option<std::ffi::OsString>);
impl SavedPath {
    fn set(dirs: &[PathBuf]) -> Self {
        let saved = std::env::var_os("PATH");
        let joined = std::env::join_paths(dirs).unwrap();
        // `set_var` is process-global; the repo pins libtest to one
        // thread (`RUST_TEST_THREADS=1`), so no test races this.
        std::env::set_var("PATH", &joined);
        SavedPath(saved)
    }
}
impl Drop for SavedPath {
    fn drop(&mut self) {
        if let Some(ref value) = self.0 {
            std::env::set_var("PATH", value);
        } else {
            std::env::remove_var("PATH");
        }
    }
}

#[test]
fn path_walk_finds_first_path_entry_in_order() {
    // In-process replacement for `where.exe <name>`: no child process,
    // so a console-less startup never claims a hidden session console
    // (niubash#451/#462 gate). Unique probe names keep the process
    // working directory out of the equation.
    let probe = "niu-path-walk-probe-a.exe";
    let empty_dir = unique_temp_dir("winuxcmd-walk-empty");
    let full_dir = unique_temp_dir("winuxcmd-walk-full");
    std::fs::create_dir_all(&empty_dir).unwrap();
    std::fs::create_dir_all(&full_dir).unwrap();
    std::fs::write(full_dir.join(probe), b"").unwrap();

    let missing = unique_temp_dir("winuxcmd-walk-missing");
    let _saved = SavedPath::set(&[missing.clone(), empty_dir.clone(), full_dir.clone()]);
    assert_eq!(
        find_file_in_path_dirs(probe),
        Some(full_dir.join(probe)),
        "first PATH entry holding the file must win"
    );

    let _ = std::fs::remove_dir_all(empty_dir);
    let _ = std::fs::remove_dir_all(full_dir);
}

#[test]
fn path_walk_returns_none_when_absent() {
    let missing = unique_temp_dir("winuxcmd-walk-absent");
    let _saved = SavedPath::set(&[missing]);
    assert_eq!(
        find_file_in_path_dirs("niu-path-walk-probe-absent-xyz.exe"),
        None
    );
}

#[test]
fn bundled_candidates_check_sibling_exe_first() {
    let exe_dir = PathBuf::from("bundle");
    let candidates = bundled_winuxcmd_candidates(&exe_dir);

    assert_eq!(candidates[0].path, exe_dir.join("usr/bin/winuxcmd.exe"));
    assert_eq!(candidates[1].path, exe_dir.join("winuxcmd.exe"));
    assert_eq!(candidates[2].path, exe_dir.join("bin/winuxcmd.exe"));
    assert_eq!(
        candidates[3].path,
        exe_dir.join("winuxcmd/usr/bin/winuxcmd.exe")
    );
    assert_eq!(candidates[0].root, exe_dir);
    assert_eq!(candidates[3].root, exe_dir.join("winuxcmd"));
}

#[test]
fn bundled_candidates_climb_to_ancestor_installations() {
    // A shell hardlinked into the PATH entry directory finds the tree one
    // level up, and the shared root is what gets injected - not `bin`.
    let from_entry_bin = bundled_winuxcmd_candidates(Path::new(r"C:\tools\winuxcmd\bin"));
    let found = from_entry_bin
        .iter()
        .find(|candidate| candidate.path == *r"C:\tools\winuxcmd\usr\bin\winuxcmd.exe")
        .expect("the installation one level up must be a candidate");
    assert_eq!(found.root, PathBuf::from(r"C:\tools\winuxcmd"));

    // A package payload deep in the tree still reaches the bundled tree.
    let from_payload = bundled_winuxcmd_candidates(Path::new(r"C:\tools\winuxcmd\opt\niugit\bin"));
    assert!(from_payload
        .iter()
        .any(|candidate| candidate.path == *r"C:\tools\winuxcmd\usr\bin\winuxcmd.exe"));

    // The niubash layout: `<x>\bin\bash.exe` finds `<x>\winuxcmd\...`.
    let from_niubash_bin = bundled_winuxcmd_candidates(Path::new(r"C:\apps\Niubash\bin"));
    let bundled = from_niubash_bin
        .iter()
        .find(|candidate| candidate.path == *r"C:\apps\Niubash\winuxcmd\usr\bin\winuxcmd.exe")
        .expect("the bundled tree must be a candidate");
    assert_eq!(bundled.root, PathBuf::from(r"C:\apps\Niubash\winuxcmd"));
}

#[test]
fn injected_path_dirs_cover_the_installation_root() {
    let root = Path::new(r"C:\tools\winuxcmd");
    let expected = vec![
        PathBuf::from(r"C:\tools\winuxcmd\usr/local/bin"),
        PathBuf::from(r"C:\tools\winuxcmd\usr/bin"),
        PathBuf::from(r"C:\tools\winuxcmd\bin"),
        PathBuf::from(r"C:\tools\winuxcmd"),
    ];
    // The canonical location, the PATH entry link (whose parent is `bin`),
    // and a copy that a package placed elsewhere in the tree all inject the
    // same four directories.
    for exe in [
        r"C:\tools\winuxcmd\usr\bin\winuxcmd.exe",
        r"C:\tools\winuxcmd\bin\winuxcmd.exe",
        r"C:\tools\winuxcmd\opt\pkg\bin\winuxcmd.exe",
    ] {
        assert_eq!(injected_path_dirs(root, Path::new(exe)), expected, "{exe}");
    }
    // A portable layout keeps the executable beside its tools: only that
    // directory is injected.
    assert_eq!(
        injected_path_dirs(
            Path::new(r"C:\portable"),
            Path::new(r"C:\portable\winuxcmd.exe")
        ),
        vec![PathBuf::from(r"C:\portable")]
    );
}

#[test]
fn override_error_reports_concrete_checked_path() {
    let dir = unique_temp_dir("winuxcmd-empty-override");
    std::fs::create_dir_all(&dir).unwrap();

    let error = ensure_on_path_with_override(Some(&dir)).unwrap_err();
    let text = error.to_string();

    assert!(text.contains("checked:"), "{text}");
    assert!(
        text.contains(&dir.join("winuxcmd.exe").display().to_string()),
        "{text}"
    );

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn search_order_prefers_winuxcmd_path_override() {
    let override_dir = unique_temp_dir("winuxcmd-search-override");
    let bundle_dir = unique_temp_dir("winuxcmd-search-override-bundle");
    std::fs::create_dir_all(&override_dir).unwrap();
    std::fs::create_dir_all(&bundle_dir).unwrap();
    let override_exe = override_dir.join("winuxcmd.exe");
    let bundle_exe = bundle_dir.join("winuxcmd.exe");
    std::fs::write(&override_exe, b"").unwrap();
    std::fs::write(&bundle_exe, b"").unwrap();

    let report = find_winuxcmd_with_report_from_sources(
        Some(&override_dir),
        Some(&bundle_dir),
        |_checked| None,
    );

    assert_eq!(report.found, Some(override_exe));
    let _ = std::fs::remove_dir_all(override_dir);
    let _ = std::fs::remove_dir_all(bundle_dir);
}

#[test]
fn search_order_finds_direct_sibling_bundle() {
    let exe_dir = unique_temp_dir("winuxcmd-search-sibling");
    std::fs::create_dir_all(&exe_dir).unwrap();
    let sibling = exe_dir.join("winuxcmd.exe");
    std::fs::write(&sibling, b"").unwrap();

    let report = find_winuxcmd_with_report_from_sources(None, Some(&exe_dir), |_checked| None);

    assert_eq!(report.found, Some(sibling));
    let _ = std::fs::remove_dir_all(exe_dir);
}

#[test]
fn search_order_finds_nested_bundle_when_sibling_missing() {
    let exe_dir = unique_temp_dir("winuxcmd-search-nested");
    let nested_dir = exe_dir.join("winuxcmd");
    std::fs::create_dir_all(&nested_dir).unwrap();
    let nested = nested_dir.join("winuxcmd.exe");
    std::fs::write(&nested, b"").unwrap();

    let report = find_winuxcmd_with_report_from_sources(None, Some(&exe_dir), |_checked| None);

    assert_eq!(report.found, Some(nested));
    let _ = std::fs::remove_dir_all(exe_dir);
}

#[test]
fn search_order_uses_path_fallback_after_bundle_locations() {
    let exe_dir = unique_temp_dir("winuxcmd-search-path");
    let path_dir = unique_temp_dir("winuxcmd-search-path-fallback");
    std::fs::create_dir_all(&exe_dir).unwrap();
    std::fs::create_dir_all(&path_dir).unwrap();
    let path_exe = path_dir.join("winuxcmd.exe");
    std::fs::write(&path_exe, b"").unwrap();

    let report = find_winuxcmd_with_report_from_sources(None, Some(&exe_dir), |checked| {
        checked.push(path_exe.display().to_string());
        Some(path_exe.clone())
    });

    assert_eq!(report.found, Some(path_exe));
    assert!(
        report
            .checked
            .iter()
            .any(|path| path.contains("utils") && path.ends_with("winuxcmd.exe")),
        "{:?}",
        report.checked
    );
    let _ = std::fs::remove_dir_all(exe_dir);
    let _ = std::fs::remove_dir_all(path_dir);
}

#[test]
fn path_front_check_compares_complete_entries() {
    let sep = path_list_separator();
    let current = format!("C:/Tools/WinuxCmdExtra{sep}C:/Other");

    assert!(!path_starts_with_dir(&current, "C:/Tools/WinuxCmd"));
}

#[test]
fn path_front_check_does_not_skip_leading_empty_entry() {
    let sep = path_list_separator();
    let current = format!("{sep}C:/Tools/WinuxCmd{sep}C:/Other");

    assert!(!path_starts_with_dir(&current, "C:/Tools/WinuxCmd"));
    assert_eq!(
        path_with_dir_prepended(&current, "C:/Tools/WinuxCmd"),
        format!("C:/Tools/WinuxCmd{sep}C:/Other")
    );
}

#[test]
fn path_prepend_removes_duplicate_entries() {
    let sep = path_list_separator();
    let current = format!("C:/Other{sep}C:/Tools/WinuxCmd{sep}D:/Bin");
    let expected = format!("C:/Tools/WinuxCmd{sep}C:/Other{sep}D:/Bin");

    assert_eq!(
        path_with_dir_prepended(&current, "C:/Tools/WinuxCmd"),
        expected
    );
}

#[cfg(windows)]
#[test]
fn path_prepend_deduplicates_windows_equivalent_entries() {
    let current = "C:/Other;c:\\tools\\winuxcmd\\;D:/Bin";

    assert_eq!(
        path_with_dir_prepended(current, "C:/Tools/WinuxCmd"),
        "C:/Tools/WinuxCmd;C:/Other;D:/Bin"
    );
    assert!(path_starts_with_dir(
        "c:\\tools\\winuxcmd\\;C:/Other",
        "C:/Tools/WinuxCmd"
    ));
}

#[test]
fn path_prepend_handles_empty_path() {
    assert_eq!(
        path_with_dir_prepended("", "C:/Tools/WinuxCmd"),
        "C:/Tools/WinuxCmd"
    );
}

#[test]
fn bundled_activation_script_is_detected_next_to_winuxcmd() {
    let dir = unique_temp_dir("winuxcmd-activation-script");
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("winuxcmd.exe");
    let script = dir.join("activate-winuxcmd.sh");
    std::fs::write(&exe, b"").unwrap();
    std::fs::write(&script, b"").unwrap();

    assert_eq!(bundled_activation_script(&exe), Some(script));

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn command_links_are_required_before_skipping_activation() {
    let dir = unique_temp_dir("winuxcmd-required-links");
    std::fs::create_dir_all(&dir).unwrap();
    let engine = dir.join("winuxcmd.exe");

    assert!(!has_required_command_links(&dir, &engine));

    // Names that are not links to this winuxcmd.exe do not count: an
    // update that left them on the previous image must trigger the rebuild.
    for name in ["ls.exe", "cat.exe", "grep.exe", "ln.exe", "env.exe"] {
        std::fs::write(dir.join(name), b"a different image").unwrap();
    }
    assert!(!has_required_command_links(&dir, &engine));

    std::fs::write(dir.join("winuxcmd.exe"), b"the installed engine").unwrap();
    for name in ["ls.exe", "cat.exe", "grep.exe", "ln.exe", "env.exe"] {
        let _ = std::fs::remove_file(dir.join(name));
        std::fs::hard_link(dir.join("winuxcmd.exe"), dir.join(name)).unwrap();
    }
    assert!(has_required_command_links(&dir, &engine));

    // One stale name is enough to ask for a rebuild.
    let stale = dir.join("cat.exe");
    let _ = std::fs::remove_file(&stale);
    std::fs::write(&stale, b"previous image").unwrap();
    assert!(!has_required_command_links(&dir, &engine));

    // Missing env.exe in usr/bin also triggers activation.
    let _ = std::fs::remove_file(&stale);
    std::fs::hard_link(dir.join("winuxcmd.exe"), &stale).unwrap();
    assert!(has_required_command_links(&dir, &engine));
    std::fs::remove_file(dir.join("env.exe")).unwrap();
    assert!(!has_required_command_links(&dir, &engine));

    let _ = std::fs::remove_dir_all(dir);
}

/// A `<root>\usr\bin` layout with a fake engine image and, on request,
/// the gawk payload the bundled shim set forwards to (niubash#468).
fn fake_winuxcmd_root(tag: &str, with_gawk_payload: bool) -> PathBuf {
    let root = unique_temp_dir(tag);
    let bin = root.join("usr").join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("winuxcmd.exe"), b"the installed engine").unwrap();
    for name in ["ls.exe", "cat.exe", "grep.exe", "ln.exe", "env.exe"] {
        std::fs::hard_link(bin.join("winuxcmd.exe"), bin.join(name)).unwrap();
    }
    if with_gawk_payload {
        let opt = root.join("opt").join("gawk");
        std::fs::create_dir_all(&opt).unwrap();
        std::fs::write(opt.join("gawk.exe"), b"gnu awk payload").unwrap();
        std::fs::write(opt.join("awk.exe"), b"gnu awk payload").unwrap();
    }
    root
}

#[test]
fn reconcile_materializes_missing_bundled_shims() {
    let root = fake_winuxcmd_root("winuxcmd-shim-create", true);
    let bin = root.join("usr").join("bin");

    let report = reconcile_bundled_shims(&root, true);
    assert_eq!(report.created.len(), 2, "{report:?}");
    assert!(report.failed.is_empty(), "{report:?}");
    for name in ["gawk.exe", "awk.exe"] {
        assert!(
            crate::shell_links::same_file(&bin.join("winuxcmd.exe"), &bin.join(name)),
            "{} is not the engine image",
            bin.join(name).display()
        );
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn reconcile_relinks_stale_copies_only_with_force() {
    let root = fake_winuxcmd_root("winuxcmd-shim-stale", true);
    let bin = root.join("usr").join("bin");
    // The 1.4.1 shape: a detached copy of the PREVIOUS winuxcmd.exe.
    let stale = bin.join("awk.exe");
    std::fs::write(&stale, b"the previous engine image").unwrap();
    let gawk = bin.join("gawk.exe");
    std::fs::write(&gawk, b"the previous engine image").unwrap();

    let kept = reconcile_bundled_shims(&root, false);
    assert_eq!(kept.skipped.len(), 2, "{kept:?}");
    assert!(kept.created.is_empty(), "{kept:?}");
    assert_eq!(std::fs::read(&stale).unwrap(), b"the previous engine image");

    let healed = reconcile_bundled_shims(&root, true);
    assert_eq!(healed.created.len(), 2, "{healed:?}");
    assert!(healed.failed.is_empty(), "{healed:?}");
    assert!(crate::shell_links::same_file(
        &bin.join("winuxcmd.exe"),
        &stale
    ));
    // The parking step must not leave `.niu-old-*` shapes behind.
    let leftovers: Vec<_> = std::fs::read_dir(&bin)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".niu-old-"))
        .collect();
    assert!(leftovers.is_empty(), "parked names left: {leftovers:?}");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn reconcile_upgrades_byte_equal_copies_to_links() {
    let root = fake_winuxcmd_root("winuxcmd-shim-copy", true);
    let bin = root.join("usr").join("bin");
    // The Inno/zip extraction shape: correct bytes, independent inode.
    std::fs::copy(bin.join("winuxcmd.exe"), bin.join("gawk.exe")).unwrap();
    std::fs::copy(bin.join("winuxcmd.exe"), bin.join("awk.exe")).unwrap();

    let report = reconcile_bundled_shims(&root, true);
    assert!(report.failed.is_empty(), "{report:?}");
    assert_eq!(
        report.created.len() + report.already_current.len(),
        2,
        "{report:?}"
    );
    for name in ["gawk.exe", "awk.exe"] {
        let target = bin.join(name);
        assert!(
            crate::shell_links::same_file(&bin.join("winuxcmd.exe"), &target)
                || std::fs::read(&target).unwrap() == b"the installed engine",
            "{} carries neither the link nor the bytes",
            target.display()
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn reconcile_replaces_wpm_flat_standalone_with_backup() {
    // niubash#810: the observed real-machine shape — a flat `wpm install
    // awk` receipt owning `usr\bin\awk.exe` (Jul 9 bytes) — was a dead
    // zone under #468: niu skipped every `.wpm`-declared name and wpm
    // never links flat payloads, so the standalone binary sat at the
    // shim name forever, bypassing the forwarder's `-v BINMODE=3` argv
    // adapter. On a leg that carries the bundled payload the reconcile
    // now owns the name: replace with the shim image, keep the bytes.
    let root = fake_winuxcmd_root("winuxcmd-shim-wpm-flat", true);
    let bin = root.join("usr").join("bin");
    let installed = root.join(".wpm").join("installed");
    std::fs::create_dir_all(&installed).unwrap();
    std::fs::write(
        installed.join("awk.json"),
        format!(
            "{{\"destinations\":[\"{}\"],\"layout\":\"flat\",\"name\":\"awk\"}}",
            bin.join("awk.exe")
                .display()
                .to_string()
                .replace('\\', "\\\\")
        ),
    )
    .unwrap();
    // gawk stays wpm shim-managed: forwarder-linked + shims.map entry.
    std::fs::write(bin.join("winuxcmd-shim.exe"), b"the forwarder").unwrap();
    std::fs::hard_link(bin.join("winuxcmd-shim.exe"), bin.join("gawk.exe")).unwrap();
    std::fs::write(
        root.join(".wpm").join("shims.map"),
        "gawk=opt\\gawk\\gawk.exe\n",
    )
    .unwrap();
    let real_awk = bin.join("awk.exe");
    std::fs::write(&real_awk, b"the real gnu awk binary").unwrap();
    let engine = bin.join("winuxcmd.exe");

    // The activation gate must see the standalone as "needs healing"
    // even though a .wpm receipt claims the name (#810: the skip made
    // this shape invisible to every heal path).
    assert!(
        !has_required_command_links(&bin, &engine),
        "a standalone at a bundled-shim name must trigger activation"
    );

    // Without --force the standalone is reported, not replaced.
    let kept = reconcile_bundled_shims(&root, false);
    assert!(kept.created.is_empty(), "{kept:?}");
    assert_eq!(kept.skipped.len(), 1, "{kept:?}");
    assert!(kept.skipped[0].1.contains("--force"), "{kept:?}");
    assert_eq!(
        std::fs::read(&real_awk).unwrap(),
        b"the real gnu awk binary"
    );

    // With --force it becomes an ENGINE link — the fresh-install
    // contract: the engine dispatches by the invoked name into
    // opt\gawk\awk.exe with no .wpm state, while a forwarder link
    // would error for a name shims.map does not list. The old bytes
    // survive under a durable .bak sibling, and the shim-managed
    // gawk stays untouched.
    let healed = reconcile_bundled_shims(&root, true);
    assert_eq!(healed.created.len(), 1, "{healed:?}");
    assert!(healed.failed.is_empty(), "{healed:?}");
    assert_eq!(healed.already_current.len(), 1, "{healed:?}");
    assert!(crate::shell_links::same_file(&engine, &real_awk));
    assert!(!crate::shell_links::same_file(
        &bin.join("winuxcmd-shim.exe"),
        &real_awk
    ));
    assert!(healed.backed_up.len() == 1, "{healed:?}");
    let backup = &healed.backed_up[0];
    assert!(
        backup
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("awk.exe.bak-"),
        "{backup:?}"
    );
    assert_eq!(std::fs::read(backup).unwrap(), b"the real gnu awk binary");

    // Idempotent: a second forced run replaces and backs up nothing.
    let again = reconcile_bundled_shims(&root, true);
    assert!(again.created.is_empty(), "{again:?}");
    assert!(again.backed_up.is_empty(), "{again:?}");
    assert_eq!(again.already_current.len(), 2, "{again:?}");
    assert!(has_required_command_links(&bin, &engine));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn bundled_shim_shape_violations_name_standalone_entries() {
    // The doctor probe (#810): a standalone at a bundled-shim name is a
    // violation; a current link, a missing name on a payload-less leg,
    // and byte-identical copies are not.
    let root = fake_winuxcmd_root("winuxcmd-shim-shape", true);
    let bin = root.join("usr").join("bin");
    std::fs::write(bin.join("winuxcmd-shim.exe"), b"the forwarder").unwrap();
    std::fs::hard_link(bin.join("winuxcmd-shim.exe"), bin.join("gawk.exe")).unwrap();
    std::fs::write(bin.join("awk.exe"), b"standalone gnu awk").unwrap();

    let violations = bundled_shim_shape_violations(&root);
    assert_eq!(violations.len(), 1, "{violations:?}");
    assert_eq!(violations[0].0, bin.join("awk.exe"));
    assert!(violations[0].1.contains("standalone"), "{violations:?}");
    assert!(violations[0].1.contains("gawk"), "{violations:?}");

    // Healed, nothing to report.
    let _ = std::fs::remove_file(bin.join("awk.exe"));
    std::fs::hard_link(bin.join("winuxcmd-shim.exe"), bin.join("awk.exe")).unwrap();
    assert!(bundled_shim_shape_violations(&root).is_empty());

    // A payload-less leg (arm64 ships no gawk) declares nothing.
    let bare = fake_winuxcmd_root("winuxcmd-shim-shape-bare", false);
    assert!(bundled_shim_shape_violations(&bare).is_empty());

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&bare);
}

#[test]
fn backup_paths_are_dated_and_never_clobber() {
    // niubash#810: `<name>.bak-<yyyymmdd>` with a numeric suffix when
    // several swaps land on one date.
    let dir = unique_temp_dir("winuxcmd-backup-name");
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("awk.exe");

    let first = next_backup_path(&target);
    let first_name = first.file_name().unwrap().to_string_lossy().into_owned();
    assert!(first_name.starts_with("awk.exe.bak-"), "{first:?}");
    assert!(
        first_name["awk.exe.bak-".len()..]
            .chars()
            .all(|c| c.is_ascii_digit()),
        "{first:?}"
    ); // date digits, nothing else

    std::fs::write(&first, b"first").unwrap();
    let second = next_backup_path(&target);
    assert_eq!(
        second
            .file_name()
            .unwrap()
            .to_string_lossy()
            .split('-')
            .next_back()
            .unwrap(),
        "2",
        "{second:?}"
    );
    assert_ne!(first, second);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn civil_from_days_matches_known_dates() {
    assert_eq!(civil_from_days(0), (1970, 1, 1));
    // 2026-11-01 (day 20758 since epoch, checked against Python).
    assert_eq!(civil_from_days(20_758), (2026, 11, 1));
    assert_eq!(civil_from_days(-1), (1969, 12, 31));
}

#[test]
fn reconcile_declares_nothing_without_the_payload() {
    // A leg without opt\gawk (arm64 ships no gawk): no shim is created,
    // and a foreign file at the name is left alone.
    let root = fake_winuxcmd_root("winuxcmd-shim-noleg", false);
    let bin = root.join("usr").join("bin");
    let foreign = bin.join("awk.exe");
    std::fs::write(&foreign, b"someone else's awk").unwrap();

    let report = reconcile_bundled_shims(&root, true);
    assert!(report.created.is_empty(), "{report:?}");
    assert!(report.failed.is_empty(), "{report:?}");
    assert_eq!(std::fs::read(&foreign).unwrap(), b"someone else's awk");

    let _ = std::fs::remove_dir_all(&root);
}

/// niubash#497: under MSIX the link family binds to the engine copy
/// materialized beside the links — a different file identity carrying
/// the package's bytes — not to the resolved package exe itself.
/// Comparing links against the package path would reopen activation
/// on every session.
#[test]
fn materialized_engine_copy_is_the_link_identity() {
    let base = unique_temp_dir("winuxcmd-msix-engine-copy");
    let pkg_bin = base.join("pkg").join("usr").join("bin");
    let links_bin = base.join("links").join("usr").join("bin");
    std::fs::create_dir_all(&pkg_bin).unwrap();
    std::fs::create_dir_all(&links_bin).unwrap();
    let package_engine = pkg_bin.join("winuxcmd.exe");
    std::fs::write(&package_engine, b"the packaged engine").unwrap();
    // Activation's copy fallback: same bytes, different file identity.
    let copy = links_bin.join("winuxcmd.exe");
    std::fs::copy(&package_engine, &copy).unwrap();
    for name in ["ls.exe", "cat.exe", "grep.exe", "ln.exe", "env.exe"] {
        std::fs::hard_link(&copy, links_bin.join(name)).unwrap();
    }

    assert!(has_required_command_links(&links_bin, &package_engine));

    // A package upgrade that changes the engine's bytes reopens
    // activation: the stale copy's own link family must not pass on
    // itself.
    std::fs::write(&package_engine, b"the upgraded engine").unwrap();
    assert!(!has_required_command_links(&links_bin, &package_engine));

    let _ = std::fs::remove_dir_all(&base);
}

/// niubash#497: the writable `opt` view carries forwarded
/// (`layout: shim`) payloads as real copies — a CreateProcess through
/// a junction into the package is denied inside a real app-container —
/// and every other package as a per-package junction.
#[cfg(windows)]
#[test]
fn packaged_opt_view_copies_shim_payloads_and_junctions_the_rest() {
    let base = unique_temp_dir("winuxcmd-msix-opt-view");
    let install = base.join("install");
    let install_opt = install.join("opt");
    let links_root = base.join("links");
    std::fs::create_dir_all(install_opt.join("gawk")).unwrap();
    std::fs::create_dir_all(install_opt.join("other")).unwrap();
    std::fs::write(install_opt.join("gawk").join("gawk.exe"), b"gnu awk").unwrap();
    std::fs::write(install_opt.join("gawk").join("awk.exe"), b"gnu awk").unwrap();
    std::fs::write(install_opt.join("other").join("tool.exe"), b"tool").unwrap();

    prepare_packaged_opt_view(&links_root, &install);

    let opt = links_root.join("opt");
    assert!(opt.is_dir());
    assert!(!is_reparse_point(&opt), "opt itself must be a real dir");

    let gawk = opt.join("gawk");
    assert!(gawk.is_dir());
    assert!(
        !is_reparse_point(&gawk),
        "forwarded payloads are real copies"
    );
    assert_eq!(std::fs::read(gawk.join("gawk.exe")).unwrap(), b"gnu awk");

    let other = opt.join("other");
    assert!(is_reparse_point(&other), "other packages stay junctions");
    assert!(other.join("tool.exe").is_file(), "junction resolves");

    // A second pass is a no-op, not a recopy; drifted bytes recopy.
    prepare_packaged_opt_view(&links_root, &install);
    std::fs::write(install_opt.join("gawk").join("gawk.exe"), b"new awk").unwrap();
    prepare_packaged_opt_view(&links_root, &install);
    assert_eq!(std::fs::read(gawk.join("gawk.exe")).unwrap(), b"new awk");

    // A junction left dangling by a moved install root recreates.
    let gone = base.join("gone");
    std::fs::create_dir_all(&gone).unwrap();
    std::fs::remove_dir(&other).unwrap();
    crate::msix::create_junction(&other, &gone).unwrap();
    std::fs::remove_dir_all(&gone).unwrap();
    prepare_packaged_opt_view(&links_root, &install);
    assert!(other.join("tool.exe").is_file());

    // A forwarded payload that somehow stayed a *live* junction — even
    // one whose bytes match — converts to a real copy: the junction is
    // the shape the app container denies at CreateProcess time.
    std::fs::remove_dir_all(&gawk).unwrap();
    crate::msix::create_junction(&gawk, &install_opt.join("gawk")).unwrap();
    prepare_packaged_opt_view(&links_root, &install);
    assert!(!is_reparse_point(&gawk));
    assert_eq!(std::fs::read(gawk.join("gawk.exe")).unwrap(), b"new awk");

    let _ = std::fs::remove_dir_all(&base);
}

/// The first packaged builds wrote `links_root\opt` as a single
/// junction to the package tree; the per-package view replaces it.
#[cfg(windows)]
#[test]
fn packaged_opt_view_replaces_the_legacy_single_junction() {
    let base = unique_temp_dir("winuxcmd-msix-opt-migrate");
    let install = base.join("install");
    let install_opt = install.join("opt");
    let links_root = base.join("links");
    std::fs::create_dir_all(install_opt.join("gawk")).unwrap();
    std::fs::write(install_opt.join("gawk").join("gawk.exe"), b"awk").unwrap();
    std::fs::write(install_opt.join("gawk").join("awk.exe"), b"awk").unwrap();
    crate::msix::create_junction(&links_root.join("opt"), &install_opt).unwrap();
    assert!(is_reparse_point(&links_root.join("opt")));

    prepare_packaged_opt_view(&links_root, &install);

    let opt = links_root.join("opt");
    assert!(opt.is_dir());
    assert!(!is_reparse_point(&opt));
    assert_eq!(
        std::fs::read(opt.join("gawk").join("gawk.exe")).unwrap(),
        b"awk"
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn stale_bundled_shim_counts_as_activation_needed() {
    let root = fake_winuxcmd_root("winuxcmd-shim-gate", true);
    let bin = root.join("usr").join("bin");
    let engine = bin.join("winuxcmd.exe");
    std::fs::hard_link(&engine, bin.join("gawk.exe")).unwrap();
    std::fs::hard_link(&engine, bin.join("awk.exe")).unwrap();
    assert!(has_required_command_links(&bin, &engine));

    // A shim left on the previous image reopens activation.
    let stale = bin.join("awk.exe");
    std::fs::remove_file(&stale).unwrap();
    std::fs::write(&stale, b"the previous engine image").unwrap();
    assert!(!has_required_command_links(&bin, &engine));

    // ... and a missing name does too.
    std::fs::remove_file(&stale).unwrap();
    assert!(!has_required_command_links(&bin, &engine));

    let _ = std::fs::remove_dir_all(&root);
}

fn unique_temp_dir(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("{}-{}-{}", prefix, std::process::id(), nanos))
}
