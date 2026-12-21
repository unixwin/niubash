use super::{forwarded_invocation_name, locate_shell_with, resolve_launch_path, SHELL_EXE_NAMES};
use std::fs;

#[test]
fn sh_and_ash_names_forward_the_invocation_name() {
    assert_eq!(
        forwarded_invocation_name(Some("sh".as_ref())),
        Some("sh".to_string())
    );
    assert_eq!(
        forwarded_invocation_name(Some("ash".as_ref())),
        Some("ash".to_string())
    );
    // Windows spellings: the installed shims are sh.exe under both
    // winuxcmd\bin and winuxcmd\usr\bin.
    assert_eq!(
        forwarded_invocation_name(Some("C:/x/winuxcmd/bin/sh.exe".as_ref())),
        Some("sh".to_string())
    );
    assert_eq!(
        forwarded_invocation_name(Some("\\usr\\bin\\ASH.EXE".as_ref())),
        Some("ASH".to_string())
    );
}

#[test]
fn login_marker_is_preserved_in_the_forwarded_name() {
    // GNU shell.c set_shell_name: a leading `-' marks a login shell
    // and must survive the forward so the host can honor it.
    assert_eq!(
        forwarded_invocation_name(Some("-sh".as_ref())),
        Some("-sh".to_string())
    );
    assert_eq!(
        forwarded_invocation_name(Some("-SH.exe".as_ref())),
        Some("-SH".to_string())
    );
}

#[test]
fn other_names_forward_nothing() {
    // Non-shell names stay scrubbed: they carry no GNU contract the
    // host could reproduce (the shim's own dev name included).
    assert_eq!(forwarded_invocation_name(Some("shd".as_ref())), None);
    assert_eq!(forwarded_invocation_name(Some("niu".as_ref())), None);
    assert_eq!(forwarded_invocation_name(Some("bashsh".as_ref())), None);
    assert_eq!(forwarded_invocation_name(None), None);
}

#[test]
fn bash_and_rbash_faces_forward_the_invocation_name() {
    // rubash#590: `$0` must read the invocation face — GNU
    // set_shell_name (shell.c:1797-1799) binds dollar_vars[0] to
    // argv[0], which this forward erases, so the bash/rbash faces
    // travel in NIU_INVOKED_AS the same way sh/ash already do.
    assert_eq!(
        forwarded_invocation_name(Some("bash".as_ref())),
        Some("bash".to_string())
    );
    assert_eq!(
        forwarded_invocation_name(Some("C:/x/winuxcmd/usr/bin/bash.exe".as_ref())),
        Some("bash".to_string())
    );
    assert_eq!(
        forwarded_invocation_name(Some("rbash".as_ref())),
        Some("rbash".to_string())
    );
    // GNU shell.c:1258-1299 (shell_is_restricted /
    // maybe_make_restricted) keys the restricted shell off the same
    // basename, and shell.c:1787 keeps a leading `-' (login marker)
    // on the name.
    assert_eq!(
        forwarded_invocation_name(Some("-rbash.exe".as_ref())),
        Some("-rbash".to_string())
    );
    assert_eq!(
        forwarded_invocation_name(Some("\\usr\\bin\\BASH.EXE".as_ref())),
        Some("BASH".to_string())
    );
}

#[test]
fn locate_shell_rejects_cross_installation_niu_shell_and_keeps_same_installation() {
    let shell_name = SHELL_EXE_NAMES[0];
    let base = std::env::temp_dir().join(format!(
        "niubash-bash-shim-locate-test-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();

    // Installation A
    let root_a = base.join("install_a");
    let niu_a = root_a.join(shell_name);
    let shim_a = root_a.join("winuxcmd").join("bin").join("bash.exe");
    fs::create_dir_all(shim_a.parent().unwrap()).unwrap();
    fs::write(&niu_a, b"").unwrap();
    fs::write(&shim_a, b"").unwrap();

    // Installation B
    let root_b = base.join("install_b");
    let niu_b = root_b.join(shell_name);
    let shim_b = root_b.join("winuxcmd").join("bin").join("bash.exe");
    fs::create_dir_all(shim_b.parent().unwrap()).unwrap();
    fs::write(&niu_b, b"").unwrap();
    fs::write(&shim_b, b"").unwrap();

    // Inherited NIU_SHELL from installation A must not hijack installation B's shim.
    let resolved = locate_shell_with(Some(&niu_a), Some(&shim_b), None, None);
    assert_eq!(resolved, Some(niu_b.clone()));

    // Same-installation NIU_SHELL stays honored for nested shells.
    // Use a distinct filename inside installation B so the assertion proves
    // NIU_SHELL itself was accepted rather than falling back to root_b/niu (#1353).
    let custom_niu_b = root_b.join("niu-nested-custom");
    fs::write(&custom_niu_b, b"").unwrap();
    let resolved_same = locate_shell_with(Some(&custom_niu_b), Some(&shim_b), None, None);
    assert_eq!(resolved_same, Some(custom_niu_b));

    // Relative NIU_SHELL pointing into the same installation must not be
    // rejected just because its lexical parent is empty/relative (#1353).
    let rel_base = std::env::current_dir()
        .unwrap()
        .join(format!("target/.tmp-bash-shim-rel-{}", std::process::id()));
    let _ = fs::remove_dir_all(&rel_base);
    let rel_niu = rel_base.join(shell_name);
    let rel_custom = rel_base.join("niu-rel-custom");
    let rel_shim = rel_base.join("winuxcmd").join("bin").join("bash.exe");
    fs::create_dir_all(rel_shim.parent().unwrap()).unwrap();
    fs::write(&rel_niu, b"").unwrap();
    fs::write(&rel_custom, b"").unwrap();
    fs::write(&rel_shim, b"").unwrap();
    let rel_arg = std::path::PathBuf::from(format!(
        "target/.tmp-bash-shim-rel-{}/niu-rel-custom",
        std::process::id()
    ));
    let resolved_rel = locate_shell_with(Some(&rel_arg), Some(&rel_shim), None, None);
    let _ = fs::remove_dir_all(&rel_base);
    assert_eq!(resolved_rel, Some(rel_arg));

    // Unpackaged dev layout without a sibling winuxcmd/ tree still honors NIU_SHELL.
    let dev_root = base.join("dev_target");
    let dev_shim = dev_root.join("bash");
    fs::create_dir_all(&dev_root).unwrap();
    fs::write(&dev_shim, b"").unwrap();
    let resolved_dev = locate_shell_with(Some(&niu_a), Some(&dev_shim), None, None);
    assert_eq!(resolved_dev, Some(niu_a));
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn resolve_launch_path_qualifies_bare_name_against_cwd() {
    let cwd = std::env::current_dir().unwrap();
    let bare = std::path::Path::new("niu-bare-custom");
    assert_eq!(resolve_launch_path(bare), cwd.join(bare));

    let rel_with_dir = std::path::Path::new("./niu-bare-custom");
    assert_eq!(resolve_launch_path(rel_with_dir), rel_with_dir);

    let abs = cwd.join("niu-bare-custom");
    assert_eq!(resolve_launch_path(&abs), abs);
}
