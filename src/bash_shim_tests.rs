use super::forwarded_invocation_name;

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
