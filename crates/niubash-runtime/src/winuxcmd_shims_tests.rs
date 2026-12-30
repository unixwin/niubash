use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique_test_dir(prefix: &str) -> PathBuf {
    let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("{prefix}-{}-{id}", std::process::id()))
}

#[cfg(not(windows))]
#[test]
fn unsupported_atomic_rename_preserves_source_and_leaves_destination_absent() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("awk.exe");
    let dst = next_backup_path(&src);
    std::fs::write(&src, b"standalone").unwrap();

    let err = require_atomic_rename(&src, &dst, |_, _| Ok(false)).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::Unsupported);
    assert!(err.to_string().contains("atomic rename"));
    assert!(err.to_string().contains("awk.exe"));
    assert_eq!(std::fs::read(&src).unwrap(), b"standalone");
    assert_eq!(
        dst.symlink_metadata().unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
}

#[cfg(unix)]
#[test]
fn metadata_failure_must_not_start_a_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("not-a-directory");
    std::fs::write(&file, b"original").unwrap();
    let target = file.join("awk.exe");
    let err = replace_keeping_backup(&target, |_| panic!("unexpected write")).unwrap_err();
    assert_eq!(
        err.downcast_ref::<std::io::Error>().unwrap().kind(),
        std::io::ErrorKind::NotADirectory
    );
    assert_eq!(std::fs::read(file).unwrap(), b"original");
}

#[test]
fn backup_copy_creates_once_and_preserves_an_occupied_name() {
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("winuxcmd.exe");
    let target = dir.path().join("awk.exe");
    std::fs::write(&image, b"image").unwrap();
    copy_new_shim(&image, &target).unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"image");
    std::fs::write(&image, b"newer").unwrap();
    let err = copy_new_shim(&image, &target).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read(target).unwrap(), b"image");
}

#[test]
fn partial_copy_failure_leaves_room_for_rollback() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("awk.exe");
    if HAS_ATOMIC_RENAME {
        std::fs::write(&target, b"original").unwrap();
    }
    let err = replace_keeping_backup(&target, |path| {
        stage_new_shim(path, |staged| {
            std::fs::write(staged, b"partial")?;
            Err(std::io::Error::other("copy interrupted"))
        })?;
        Ok(())
    })
    .unwrap_err();
    assert_eq!(err.to_string(), "copy interrupted");
    if HAS_ATOMIC_RENAME {
        assert_eq!(std::fs::read(target).unwrap(), b"original");
    }
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        usize::from(HAS_ATOMIC_RENAME)
    );
}

#[test]
fn missing_target_needs_no_backup() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("awk.exe");
    let image = dir.path().join("winuxcmd.exe");
    std::fs::write(&image, b"image").unwrap();
    assert_eq!(
        replace_with_link_keeping_backup(&image, &target).unwrap(),
        None
    );
    assert_eq!(std::fs::read(target).unwrap(), b"image");
}

#[test]
fn failed_restore_keeps_the_backup_and_reports_both_paths() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("awk.exe");
    std::fs::write(&target, b"standalone").unwrap();
    let err = replace_keeping_backup(&target, |path| {
        std::fs::write(path, b"occupied")?;
        Err(anyhow!("replacement failed"))
    })
    .unwrap_err();
    if !HAS_ATOMIC_RENAME {
        assert_eq!(
            err.downcast_ref::<std::io::Error>().unwrap().kind(),
            std::io::ErrorKind::Unsupported
        );
        assert_eq!(std::fs::read(target).unwrap(), b"standalone");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        return;
    }
    let backup = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path != &target)
        .unwrap();
    let message = err.to_string();
    assert!(message.contains("replacement failed"), "{message}");
    assert!(message.contains("failed to restore"), "{message}");
    assert!(message.contains(&target.display().to_string()), "{message}");
    assert!(message.contains(&backup.display().to_string()), "{message}");
    assert_eq!(std::fs::read(target).unwrap(), b"occupied");
    assert_eq!(std::fs::read(backup).unwrap(), b"standalone");
}

const HAS_ATOMIC_RENAME: bool = cfg!(any(
    windows,
    target_os = "linux",
    target_os = "android",
    target_os = "macos"
));

const OCCUPIED_DESTINATION: std::io::ErrorKind = if HAS_ATOMIC_RENAME {
    std::io::ErrorKind::AlreadyExists
} else {
    std::io::ErrorKind::Unsupported
};

#[test]
fn rename_without_overwrite_refuses_to_clobber_existing_file() {
    // niubash#1394: claiming a backup name must fail with AlreadyExists
    // rather than silently overwriting a pre-existing backup file.
    let dir = unique_test_dir("winuxcmd-rename-no-clobber");
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("awk.exe");
    let dst = dir.join("awk.exe.bak-20261101");
    std::fs::write(&src, b"displaced-bytes").unwrap();
    std::fs::write(&dst, b"precious-existing-backup").unwrap();

    let err = rename_without_overwrite(&src, &dst)
        .expect_err("must refuse to overwrite existing destination");
    assert_eq!(err.kind(), OCCUPIED_DESTINATION, "{err:?}");
    assert_eq!(std::fs::read(&dst).unwrap(), b"precious-existing-backup");
    assert_eq!(std::fs::read(&src).unwrap(), b"displaced-bytes");

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn backup_skips_dangling_symlink_without_overwriting() {
    // niubash#1394: a dangling symlink occupies the slot and must not be
    // treated as free or overwritten by a backup swap.
    use std::os::unix::fs::symlink;

    let dir = unique_test_dir("winuxcmd-backup-dangling-symlink");
    std::fs::create_dir_all(&dir).unwrap();
    let image = dir.join("winuxcmd.exe");
    let target = dir.join("awk.exe");
    std::fs::write(&image, b"new-shim-image").unwrap();
    std::fs::write(&target, b"original-standalone-awk").unwrap();

    let first = next_backup_path(&target);
    symlink(dir.join("nonexistent-target"), &first).unwrap();

    // next_backup_path must skip the dangling symlink.
    let second = next_backup_path(&target);
    assert_ne!(first, second);

    // rename_without_overwrite must also refuse to overwrite the dangling symlink.
    let err =
        rename_without_overwrite(&target, &first).expect_err("must not overwrite dangling symlink");
    assert_eq!(err.kind(), OCCUPIED_DESTINATION, "{err:?}");
    assert!(first.symlink_metadata().unwrap().file_type().is_symlink());

    if !HAS_ATOMIC_RENAME {
        assert_eq!(std::fs::read(&target).unwrap(), b"original-standalone-awk");
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }

    // Full swap advances to `second` and leaves the dangling symlink intact.
    let backup = replace_with_link_keeping_backup(&image, &target)
        .unwrap()
        .expect("should produce a backup");
    assert_eq!(backup, second);
    assert_eq!(std::fs::read(&backup).unwrap(), b"original-standalone-awk");
    assert_eq!(std::fs::read(&target).unwrap(), b"new-shim-image");
    assert!(first.symlink_metadata().unwrap().file_type().is_symlink());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn replace_with_link_keeping_backup_advances_suffix_and_restores_on_failure() {
    // niubash#1394: pre-existing backups are preserved when advancing suffixes,
    // and a failed link materialization restores the original file.
    let dir = unique_test_dir("winuxcmd-backup-swap-restore");
    std::fs::create_dir_all(&dir).unwrap();
    let image = dir.join("winuxcmd.exe");
    let target = dir.join("awk.exe");
    std::fs::write(&image, b"engine-image").unwrap();
    std::fs::write(&target, b"standalone-v1").unwrap();

    let first = next_backup_path(&target);
    std::fs::write(&first, b"older-backup").unwrap();

    let result = replace_with_link_keeping_backup(&image, &target);
    if !HAS_ATOMIC_RENAME {
        let err = result.unwrap_err();
        assert_eq!(
            err.downcast_ref::<std::io::Error>().unwrap().kind(),
            std::io::ErrorKind::Unsupported
        );
        assert_eq!(std::fs::read(&first).unwrap(), b"older-backup");
        assert_eq!(std::fs::read(&target).unwrap(), b"standalone-v1");
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    let backup = result.unwrap().expect("should return claimed backup path");
    assert_ne!(backup, first);
    assert_eq!(std::fs::read(&first).unwrap(), b"older-backup");
    assert_eq!(std::fs::read(&backup).unwrap(), b"standalone-v1");
    assert_eq!(std::fs::read(&target).unwrap(), b"engine-image");

    // Failing materialize_link (missing image) must restore `target` cleanly.
    std::fs::write(&target, b"standalone-v2").unwrap();
    let missing_image = dir.join("does-not-exist.exe");
    let err = replace_with_link_keeping_backup(&missing_image, &target)
        .expect_err("missing image should fail");
    assert!(!err.to_string().is_empty());
    assert_eq!(std::fs::read(&target).unwrap(), b"standalone-v2");

    let _ = std::fs::remove_dir_all(&dir);
}
