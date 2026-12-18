//! niubash#149 — exported POSIX-style path values across the child-process
//! boundary.
//!
//! GNU oracle (WSL GNU Bash 5.3.0, `variables.c` make_env_array_from_var_list):
//! every exported variable's bytes are copied verbatim into the child
//! environment; the shell never rewrites, re-renders, or substitutes
//! path-looking values at exec time.
//!
//! Measured boundary behavior of the niubash session shell (niubash a616bc4 +
//! rubash master, 2026-09-28):
//!
//! - Arbitrary exported variables (`NVM_DIR`, ...): path-shaped dialect
//!   values fold to native form for native children (niubash#1001,
//!   rubash#4064) — a deliberate divergence from the GNU verbatim rule
//!   above, recorded in the Windows Path Contract. Variables named in
//!   `__RUBASH_ENV_CONV_EXCL` stay verbatim (rubash#4154). The two tests
//!   below pin both sides of that boundary.
//! - The HOME family: NOT verbatim. rubash
//!   `src/executor/path.rs` `apply_required_windows_child_environment()`
//!   unconditionally overwrites the child's HOME/USERPROFILE/HOMEDRIVE/
//!   HOMEPATH/APPDATA/LOCALAPPDATA with the USERPROFILE-derived native home,
//!   discarding an explicitly exported `HOME=/d/...` (verified with
//!   cmd/python/child-sh observers; every historical binary back to 1.1.3
//!   does the same). That clobber lives in the embedded rubash engine, not
//!   in niubash host code, so the fix belongs upstream in unixwin/rubash
//!   (rubash#329 decomposition source (a)); the ignored test below is the
//!   gate that flips green when the upstream fix lands in the pinned
//!   rubash revision.

#[cfg(windows)]
use std::fs;
#[cfg(windows)]
use std::path::PathBuf;
#[cfg(windows)]
use std::process::{Command, Stdio};

// The boundary tests below are Windows-gated; on unix the helpers would be
// dead weight, so they follow the same gate.
#[cfg(windows)]
fn niu_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_niu"))
}

/// Runs a script body through the built niu binary and returns trimmed
/// stdout. The body is written to a unique LF-terminated file so no host-shell
/// quoting can perturb the bytes under test and parallel nextest runs cannot
/// race on one script path.
#[cfg(windows)]
fn run_script(body: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join("niubash-issue149");
    fs::create_dir_all(&dir).unwrap();
    let script = dir.join(format!("probe-{}-{seq}.sh", std::process::id()));
    fs::write(&script, format!("{body}\n")).unwrap();
    let output = Command::new(niu_binary())
        .arg(&script)
        .stdin(Stdio::null())
        .output()
        .expect("spawn niu");
    let _ = fs::remove_file(&script);
    assert!(
        output.status.success(),
        "niu failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// Windows boundary contract (niubash#1001, rubash#4154): an exported
/// path-shaped dialect value folds to native form when the child is a
/// native Windows program, so cmd.exe observes `D:\some\nvm-149`. GNU
/// copies exported bytes verbatim (see the file header); the fold is
/// niubash's documented Windows adaptation for native children, not a
/// GNU behavior. cmd.exe is the observer so the test needs no winuxcmd
/// command links.
#[test]
#[cfg(windows)]
fn exported_posix_path_variables_fold_for_native_children() {
    let out = run_script(
        "export NVM_DIR=/d/some/nvm-149\n\
         cmd /c \"echo %NVM_DIR%\"",
    );
    assert_eq!(out, r"D:\some\nvm-149");
}

/// The verbatim side of the same boundary: a variable named in
/// `__RUBASH_ENV_CONV_EXCL` (a `;`-separated prefix list) is exempt from
/// the fold and reaches the native child byte-for-byte (rubash#4154).
/// The MSYS2 conversion variable names are not honored.
#[test]
#[cfg(windows)]
fn exported_posix_path_variables_stay_verbatim_under_rubash_env_conv_excl() {
    let out = run_script(
        "export NVM_DIR=/d/some/nvm-149\n\
         export __RUBASH_ENV_CONV_EXCL=NVM_DIR\n\
         cmd /c \"echo %NVM_DIR%\"",
    );
    assert_eq!(out, "/d/some/nvm-149");
}

/// GNU contract for the HOME family: `export HOME=/d/...` must reach Windows
/// children verbatim (GNU variables.c copies the value cell bytes; an
/// explicitly exported HOME is the caller's choice). Currently RED because
/// rubash's `apply_required_windows_child_environment` overrides the child's
/// HOME with the USERPROFILE-derived native home; run with `--ignored` to
/// check the upstream gate. Owner: unixwin/rubash (niubash#149 / rubash#329
/// decomposition source (a)). Delete the ignore attribute when the pinned
/// rubash revision carries the fix.
#[test]
#[cfg(windows)]
#[ignore = "red until rubash seeds the required-Windows HOME family only when missing (niubash#149)"]
fn exported_home_reaches_children_verbatim() {
    let out = run_script(
        "export HOME=/d/some/niu-home-149\n\
         cmd /c \"echo %HOME%\"",
    );
    assert_eq!(
        out, "/d/some/niu-home-149",
        "exported POSIX HOME must cross the child boundary byte-for-byte (GNU verbatim export)"
    );
}

/// Corollary of the HOME contract: the nvm-class sed splice stays colon-free
/// only while the child sees the POSIX form. A drive-letter HOME (either
/// `D:/x` or `D:\\x`) puts a colon inside `s:^$HOME:` patterns and produces
/// `NVM_DIR=""` (nvm install.sh) or bootstrap deaths (webinstall.dev).
#[test]
#[cfg(windows)]
#[ignore = "red until rubash seeds the required-Windows HOME family only when missing (niubash#149)"]
fn child_home_form_keeps_sed_splices_colon_free() {
    let out = run_script(
        "export HOME=/d/some/niu-home-149\n\
         \"${THIS_SH}\" -c 'case \"$HOME\" in *:*) echo COLON_FORM ;; *) echo POSIX_FORM ;; esac'",
    );
    assert_eq!(out, "POSIX_FORM");
}
