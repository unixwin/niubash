//! The machine installer writes to ProgramData and quotes the staged bash path.
//! Keep this in a child process so the test never changes the runner's environment.
#![cfg(windows)]

use std::{fs, process::Command};

#[test]
fn machine_fragment_uses_staged_bash() {
    let temp = tempfile::Builder::new()
        .prefix("niu wt 1347-")
        .tempdir()
        .unwrap();
    let root = temp.path();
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
        .current_dir(root)
        .args(["--install-wt-profile", "--scope", "machine", "--quiet"])
        .output()
        .unwrap();
    let fragment = fs::read(data.join("Microsoft/Windows Terminal/Fragments/Niubash/niubash.json"));

    assert!(output.status.success(), "{output:?}");
    let doc: serde_json::Value = serde_json::from_slice(&fragment.unwrap()).unwrap();
    assert_eq!(
        doc["profiles"][0]["commandline"],
        format!("\"{}\"", bash.to_string_lossy().replace('\\', "/"))
    );
}
