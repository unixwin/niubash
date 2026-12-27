//! The machine installer writes to ProgramData even without a user profile.
//! Keep this in a child process so the test never changes the runner's environment.
#![cfg(windows)]

use std::{fs, process::Command};

#[test]
fn machine_fragment_with_an_isolated_profile() {
    let root = std::env::temp_dir().join(format!("niu wt 1347-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let data = root.join("ProgramData");
    fs::create_dir(&data).unwrap();
    let niu = root.join("niu.exe");
    fs::copy(env!("CARGO_BIN_EXE_niu"), &niu).unwrap();
    let bash = root.join("winuxcmd/bin/bash.exe");
    fs::create_dir_all(bash.parent().unwrap()).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_bash"), &bash).unwrap();

    let output = Command::new(&niu)
        .env_clear()
        .env("SystemRoot", std::env::var_os("SystemRoot").unwrap())
        .env("ProgramData", &data)
        .env("USERPROFILE", &root)
        .env("LOCALAPPDATA", root.join("unavailable"))
        .current_dir(&root)
        .args(["--install-wt-profile", "--scope", "machine", "--quiet"])
        .output()
        .unwrap();
    let fragment = fs::read(data.join("Microsoft/Windows Terminal/Fragments/Niubash/niubash.json"));
    fs::remove_dir_all(&root).unwrap();

    assert!(output.status.success(), "{output:?}");
    let doc: serde_json::Value = serde_json::from_slice(&fragment.unwrap()).unwrap();
    assert_eq!(
        doc["profiles"][0]["commandline"],
        format!("\"{}\"", bash.to_string_lossy().replace('\\', "/"))
    );
}
