mod tests {
    use super::super::*;

    fn unique_temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "niubash-shell-links-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn fake_install(tag: &str) -> (PathBuf, PathBuf) {
        let root = unique_temp_dir(tag);
        let niu = root.join(SHELL_BIN_NAME);
        std::fs::write(&niu, b"niu payload").unwrap();
        for dir in PATH_DIRECTORIES {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        (root, niu)
    }

    /// A "links work" injector for the report/upgrade logic tests. It uses
    /// the real hardlink where the host filesystem supports one; Android's
    /// app-data filesystems refuse hardlinks even inside one directory
    /// (EPERM from SELinux), so there a symlink is the equivalent
    /// same-inode face (`same_file` follows it). The product's hardlink
    /// failure path is not hidden by this: `always_fail_link` drives the
    /// shim-copy fallback tests explicitly, and Windows still requires a
    /// real hardlink.
    fn test_link(source: &Path, link: &Path) -> std::io::Result<()> {
        match std::fs::hard_link(source, link) {
            Ok(()) => Ok(()),
            Err(_hardlink_error) => {
                #[cfg(unix)]
                {
                    std::os::unix::fs::symlink(source, link)
                }
                #[cfg(not(unix))]
                {
                    Err(_hardlink_error)
                }
            }
        }
    }

    #[test]
    fn installation_root_is_found_from_a_hardlinked_entry_name() {
        let root = unique_temp_dir("root-from-link");
        std::fs::create_dir_all(root.join("winuxcmd").join("usr").join("bin")).unwrap();
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join(SHELL_BIN_NAME), b"niu payload").unwrap();
        std::fs::write(root.join("winuxcmd/usr/bin/winuxcmd.exe"), b"dispatcher").unwrap();

        // Reached as the real binary, from the PATH entry directory, and from
        // inside the winuxcmd tree: all three report the installation root.
        for exe in [
            root.join(SHELL_BIN_NAME),
            root.join("bin").join(SHELL_FACES[0]),
            root.join("winuxcmd/bin").join(SHELL_FACES[1]),
        ] {
            assert_eq!(find_installation_root(&exe), root, "{}", exe.display());
        }

        // A tree without a bundled winuxcmd reports the executable's directory.
        let portable = unique_temp_dir("root-portable");
        let portable_niu = portable.join(SHELL_BIN_NAME);
        std::fs::write(&portable_niu, b"niu payload").unwrap();
        assert_eq!(find_installation_root(&portable_niu), portable);

        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(portable);
    }

    #[test]
    fn resolved_shell_path_names_the_real_shell_not_the_face() {
        let root = unique_temp_dir("resolved-shell-path");
        std::fs::create_dir_all(root.join("winuxcmd").join("usr").join("bin")).unwrap();
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join(SHELL_BIN_NAME), b"niu payload").unwrap();
        std::fs::write(root.join("winuxcmd/usr/bin/winuxcmd.exe"), b"dispatcher").unwrap();
        std::fs::write(root.join("bin").join(SHELL_FACES[0]), b"niu payload").unwrap();

        // Invoked through the face, the contract still names the shell.
        assert_eq!(
            resolved_shell_path(&root.join("bin").join(SHELL_FACES[0])),
            root.join(SHELL_BIN_NAME)
        );
        assert_eq!(
            resolved_shell_path(&root.join(SHELL_BIN_NAME)),
            root.join(SHELL_BIN_NAME)
        );

        // No installation: the invoked path is what we have.
        let bare = unique_temp_dir("resolved-shell-path-bare");
        let bare_exe = bare.join(SHELL_FACES[0]);
        std::fs::write(&bare_exe, b"standalone").unwrap();
        assert_eq!(resolved_shell_path(&bare_exe), bare_exe);

        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(bare);
    }

    #[test]
    fn planned_links_cover_every_path_directory() {
        // Built with `join` so the expectations hold whatever the platform
        // separator is; the cross-target jobs compile these on unix hosts too.
        let root = PathBuf::from("apps").join("Niubash");
        let links = planned_shell_links(&root, &root.join(SHELL_BIN_NAME));
        assert_eq!(links.len(), 6);
        let cases: &[&[&str]] = &[
            &["bin", SHELL_FACES[0]],
            &["bin", SHELL_FACES[1]],
            &["winuxcmd", "bin", SHELL_FACES[0]],
            &["winuxcmd", "usr", "bin", SHELL_FACES[1]],
        ];
        for relative in cases {
            let expected = relative
                .iter()
                .fold(root.clone(), |path, part| path.join(*part));
            assert!(links.contains(&expected), "{expected:?} not in {links:?}");
        }
    }

    #[test]
    fn linking_is_idempotent_and_refreshes_stale_names() {
        let (root, niu) = fake_install("refresh");

        let first = link_shell_faces_with_linker(&root, &niu, false, &test_link);
        assert_eq!(first.created.len(), 6, "{first:?}");
        assert!(first.failed.is_empty(), "{first:?}");
        for link in planned_shell_links(&root, &niu) {
            assert!(
                same_file(&link, &niu),
                "{} is not the shell",
                link.display()
            );
        }

        // A second run has nothing to do.
        let second = link_shell_faces_with_linker(&root, &niu, false, &test_link);
        assert!(second.created.is_empty(), "{second:?}");
        assert_eq!(second.already_current.len(), 6, "{second:?}");

        // A stale name (the shipped shim, or a link left on the previous inode
        // after an update replaced the shell) is kept without --force ...
        let stale = root.join("bin").join(SHELL_FACES[0]);
        std::fs::remove_file(&stale).unwrap();
        std::fs::write(&stale, b"stale shim").unwrap();
        let kept = link_shell_faces_with_linker(&root, &niu, false, &test_link);
        assert!(kept.created.is_empty(), "{kept:?}");
        assert_eq!(kept.skipped.len(), 1, "{kept:?}");
        assert_eq!(std::fs::read(&stale).unwrap(), b"stale shim");

        // ... and replaced with --force, without leaving anything behind.
        let forced = link_shell_faces_with_linker(&root, &niu, true, &test_link);
        assert_eq!(forced.created.len(), 1, "{forced:?}");
        assert!(forced.failed.is_empty(), "{forced:?}");
        assert!(same_file(&stale, &niu));
        let leftovers: Vec<_> = std::fs::read_dir(root.join("bin"))
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".niu-old-"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "parked names left behind: {leftovers:?}"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn directories_that_do_not_exist_are_skipped() {
        let root = unique_temp_dir("portable");
        let niu = root.join(SHELL_BIN_NAME);
        std::fs::write(&niu, b"niu payload").unwrap();
        std::fs::create_dir_all(root.join("bin")).unwrap();

        let report = link_shell_faces_with_linker(&root, &niu, false, &test_link);
        assert_eq!(report.created.len(), 2, "{report:?}");
        assert_eq!(report.skipped.len(), 4, "{report:?}");
        assert!(report
            .skipped
            .iter()
            .all(|(_, reason)| reason.contains("not present")));

        let _ = std::fs::remove_dir_all(&root);
    }

    fn fake_install_with_payload(tag: &str) -> (PathBuf, PathBuf) {
        let (root, niu) = fake_install(tag);
        std::fs::write(shim_payload_path(&root), b"shim payload").unwrap();
        (root, niu)
    }

    /// A volume that refuses every hardlink (the exFAT / network-share
    /// shape niubash#464 is about).
    fn always_fail_link(_source: &Path, _link: &Path) -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "hardlinks are not available on this volume",
        ))
    }

    #[test]
    fn faces_fall_back_to_shim_copies_where_hardlinks_fail() {
        let (root, niu) = fake_install_with_payload("shim-fallback");

        let report = link_shell_faces_with_linker(&root, &niu, false, &always_fail_link);
        assert_eq!(report.shimmed.len(), 6, "{report:?}");
        assert!(report.created.is_empty(), "{report:?}");
        assert!(report.failed.is_empty(), "{report:?}");
        for link in planned_shell_links(&root, &niu) {
            assert_eq!(std::fs::read(&link).unwrap(), b"shim payload");
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn faces_fail_honestly_where_links_fail_and_no_payload_is_staged() {
        let (root, niu) = fake_install("shim-no-payload");

        let report = link_shell_faces_with_linker(&root, &niu, false, &always_fail_link);
        assert_eq!(report.failed.len(), 6, "{report:?}");
        assert!(report.shimmed.is_empty(), "{report:?}");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn existing_shim_faces_stay_shimmed_where_links_fail() {
        let (root, niu) = fake_install_with_payload("shim-stays");
        for link in planned_shell_links(&root, &niu) {
            std::fs::write(&link, b"shim payload").unwrap();
        }

        let report = link_shell_faces_with_linker(&root, &niu, false, &always_fail_link);
        assert_eq!(report.shimmed.len(), 6, "{report:?}");
        assert!(report.failed.is_empty(), "{report:?}");
        for link in planned_shell_links(&root, &niu) {
            assert_eq!(std::fs::read(&link).unwrap(), b"shim payload");
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn existing_shim_faces_upgrade_to_hardlinks_where_links_work() {
        let (root, niu) = fake_install_with_payload("shim-upgrade");
        for link in planned_shell_links(&root, &niu) {
            std::fs::write(&link, b"shim payload").unwrap();
        }

        let report = link_shell_faces_with_linker(&root, &niu, false, &test_link);
        assert_eq!(report.created.len(), 6, "{report:?}");
        assert!(report.shimmed.is_empty(), "{report:?}");
        for link in planned_shell_links(&root, &niu) {
            assert!(
                same_file(&link, &niu),
                "{} is not the shell",
                link.display()
            );
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_directory_face_is_refused_not_replaced() {
        let (root, niu) = fake_install("directory-face");
        let face = root.join("bin").join(SHELL_FACES[0]);
        std::fs::create_dir_all(&face).unwrap();

        let report = link_shell_faces_with_linker(&root, &niu, true, &test_link);
        assert!(face.is_dir(), "the directory face must survive relink");
        assert_eq!(report.failed.len(), 1, "{report:?}");
        assert!(report.failed[0].1.contains("directory"), "{report:?}");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn orphaned_parked_face_is_healed_when_face_is_missing() {
        // niubash#1355: a hard kill in the park-then-publish window leaves
        // `<face>` missing and `<face>.niu-old-<pid>` stranded. Both direct
        // healing and a subsequent relink pass must restore the face and sweep
        // any leftover `.niu-new-*` staging file.
        let (root, niu) = fake_install("orphan-parked-heal");
        let face = root.join("winuxcmd").join("bin").join(SHELL_FACES[0]);
        let parked = face.with_file_name(format!("{}.niu-old-99999", SHELL_FACES[0]));
        let staged = face.with_file_name(format!("{}.niu-new-99999", SHELL_FACES[0]));
        std::fs::write(&parked, b"recovered-face-bytes").unwrap();
        std::fs::write(&staged, b"partial-stage").unwrap();
        assert!(!face.exists());

        let healed = heal_orphaned_shell_links(&root, &niu);
        assert_eq!(healed, 1);
        assert_eq!(std::fs::read(&face).unwrap(), b"recovered-face-bytes");
        assert!(!parked.exists(), "parked file should be moved back to face");
        assert!(
            !staged.exists(),
            "stale .niu-new-* staging file should be swept"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn relink_sweeps_stale_parked_sibling_when_face_already_exists() {
        // niubash#1355: if the face is already present, stale `.niu-old-*`
        // leftovers from an earlier run are cleaned up on relink.
        let (root, niu) = fake_install("stale-parked-sweep");
        let face = root.join("bin").join(SHELL_FACES[0]);
        std::fs::write(&face, b"stale-old-face").unwrap();
        let leftover = face.with_file_name(format!("{}.niu-old-42424", SHELL_FACES[0]));
        std::fs::write(&leftover, b"leftover").unwrap();

        let _ = link_shell_faces_with_linker(&root, &niu, true, &test_link);
        assert!(same_file(&face, &niu));
        assert!(!leftover.exists(), "stale .niu-old-* should be removed");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn relink_lock_serializes_concurrent_callers() {
        use std::sync::mpsc;
        use std::time::Duration;

        let root = unique_temp_dir("relink-lock-serializes");
        std::fs::create_dir_all(root.join("bin")).expect("create bin");

        let guard = acquire_relink_lock(&root).expect("acquire initial lock");

        // Non-blocking try_lock on a second handle must fail with WouldBlock.
        let probe = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(root.join(RELINK_LOCK_NAME))
            .expect("open lock file");
        assert!(
            matches!(probe.try_lock(), Err(std::fs::TryLockError::WouldBlock)),
            "expected lock to be held exclusively"
        );

        // A blocking caller on another thread must wait until `guard` is dropped.
        let (tx, rx) = mpsc::channel();
        let root_bg = root.clone();
        let handle = std::thread::spawn(move || {
            let _bg_guard = acquire_relink_lock(&root_bg).expect("acquire lock after release");
            tx.send(()).expect("notify acquired");
        });

        assert!(
            rx.recv_timeout(Duration::from_millis(80)).is_err(),
            "second caller must not enter while lock is held"
        );

        drop(guard);
        rx.recv_timeout(Duration::from_secs(5))
            .expect("second caller should proceed after release");
        handle.join().expect("join waiter thread");

        let _ = std::fs::remove_dir_all(&root);
    }
}

/// Guards for the streaming `same_file_bytes` (perf dossier): identical
/// answers to the whole-file comparison on every shape, multi-chunk
/// files included.
mod same_file_bytes_streaming {
    use super::super::same_file_bytes;
    use std::path::PathBuf;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "niu-same-bytes-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn image(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 31 % 251) as u8).collect()
    }

    #[test]
    fn equal_multi_chunk_images_compare_equal() {
        let dir = scratch("equal");
        let bytes = image(200 * 1024 + 7);
        std::fs::write(dir.join("a"), &bytes).unwrap();
        std::fs::write(dir.join("b"), &bytes).unwrap();
        assert!(same_file_bytes(&dir.join("a"), &dir.join("b")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_difference_in_the_last_byte_is_seen() {
        let dir = scratch("last");
        let bytes = image(200 * 1024 + 7);
        let mut other = bytes.clone();
        *other.last_mut().unwrap() ^= 0xff;
        std::fs::write(dir.join("a"), &bytes).unwrap();
        std::fs::write(dir.join("b"), &other).unwrap();
        assert!(!same_file_bytes(&dir.join("a"), &dir.join("b")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_difference_at_a_chunk_boundary_is_seen() {
        let dir = scratch("boundary");
        let bytes = image(128 * 1024);
        let mut other = bytes.clone();
        other[64 * 1024] ^= 1;
        std::fs::write(dir.join("a"), &bytes).unwrap();
        std::fs::write(dir.join("b"), &other).unwrap();
        assert!(!same_file_bytes(&dir.join("a"), &dir.join("b")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn sizes_empty_files_and_missing_files() {
        let dir = scratch("shapes");
        std::fs::write(dir.join("empty1"), b"").unwrap();
        std::fs::write(dir.join("empty2"), b"").unwrap();
        std::fs::write(dir.join("short"), b"abc").unwrap();
        std::fs::write(dir.join("long"), b"abcd").unwrap();
        assert!(same_file_bytes(&dir.join("empty1"), &dir.join("empty2")));
        assert!(!same_file_bytes(&dir.join("short"), &dir.join("long")));
        assert!(!same_file_bytes(&dir.join("short"), &dir.join("missing")));
        let _ = std::fs::remove_dir_all(dir);
    }
}
