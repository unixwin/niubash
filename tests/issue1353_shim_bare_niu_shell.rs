//! Regression tests for #1353: bare relative `NIU_SHELL` (empty lexical parent)
//! inside a packaged installation root must be accepted by the forwarding shim
//! and launched directly even when `PATH` omits the installation root.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

#[test]
fn bare_niu_shell_launches_from_install_root_without_path() {
    let exe_suffix = std::env::consts::EXE_SUFFIX;
    let base = std::env::temp_dir().join(format!(
        "niubash-issue1353-bare-niu-shell-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&base);
    let root = base.join("install_root");
    let shim_dir = root.join("winuxcmd").join("bin");
    fs::create_dir_all(&shim_dir).unwrap();

    // Dummy standard `niu` binary marks `root` as a packaged installation, and
    // is intentionally non-executable/empty so a silent fallback to `root/niu`
    // would fail rather than masking a rejected `NIU_SHELL`.
    let dummy_niu = root.join(format!("niu{exe_suffix}"));
    fs::write(&dummy_niu, b"").unwrap();

    // Real `niu` copy under a distinct bare name inside the same install root.
    let bare_name = format!("niu-bare-custom{exe_suffix}");
    let custom_niu = root.join(&bare_name);
    fs::copy(PathBuf::from(env!("CARGO_BIN_EXE_niu")), &custom_niu).unwrap();

    // Real `bash` forwarding shim under `winuxcmd/bin`.
    let shim_path = shim_dir.join(format!("bash{exe_suffix}"));
    fs::copy(PathBuf::from(env!("CARGO_BIN_EXE_bash")), &shim_path).unwrap();

    let output = Command::new(&shim_path)
        .current_dir(&root)
        .env("NIU_SHELL", &bare_name)
        .env("PATH", "")
        .args(["-c", "echo bare-niu-shell-ok"])
        .output()
        .expect("spawn forwarding shim");

    let _ = fs::remove_dir_all(&base);

    assert!(
        output.status.success(),
        "shim failed with status {:?}\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "bare-niu-shell-ok"
    );
}
