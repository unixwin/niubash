//! Scheme A integration tests: `niu doctor` diagnostic and `niu setup`
//! opt-in global `credential.helper` guidance for standalone external
//! `winuxcmd\bin\git.exe` (`niu-git`) usage on Windows.

#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

fn niu_binary() -> PathBuf {
    let p = PathBuf::from(env!("CARGO_BIN_EXE_niu"));
    if p.exists() {
        return p;
    }
    let mut fallback = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    fallback.push("target");
    fallback.push("debug");
    fallback.push("niu.exe");
    fallback
}

struct Sandbox {
    root: PathBuf,
    home: PathBuf,
    winuxcmd_root: PathBuf,
    program_files: PathBuf,
    local_app_data: PathBuf,
    xdg_config_home: PathBuf,
    path_dir: PathBuf,
}

impl Sandbox {
    fn new(tag: &str, with_wincred: bool, with_host_gcm: bool) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("niu-scheme-a-{tag}-{}-{nanos}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);

        let home = root.join("home");
        let winuxcmd_root = root.join("Niubash").join("winuxcmd");
        let program_files = root.join("Program Files");
        let local_app_data = root.join("LocalAppData");
        let xdg_config_home = root.join("xdg");
        let path_dir = root.join("empty-path");

        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(winuxcmd_root.join("usr").join("bin")).unwrap();
        std::fs::create_dir_all(winuxcmd_root.join("bin")).unwrap();
        std::fs::create_dir_all(&program_files).unwrap();
        std::fs::create_dir_all(&local_app_data).unwrap();
        std::fs::create_dir_all(&xdg_config_home).unwrap();
        std::fs::create_dir_all(&path_dir).unwrap();

        // Stage a fake winuxcmd root with bundled winuxcmd\bin\git.exe.
        std::fs::write(
            winuxcmd_root.join("usr").join("bin").join("winuxcmd.exe"),
            b"fake-winuxcmd",
        )
        .unwrap();
        std::fs::write(winuxcmd_root.join("bin").join("git.exe"), b"fake-niugit").unwrap();

        if with_wincred {
            let wincred_dir = winuxcmd_root
                .join("opt")
                .join("niugit")
                .join("mingw64")
                .join("libexec")
                .join("git-core");
            std::fs::create_dir_all(&wincred_dir).unwrap();
            std::fs::write(
                wincred_dir.join("git-credential-wincred.exe"),
                b"fake-wincred",
            )
            .unwrap();
        }

        if with_host_gcm {
            let gcm_dir = program_files.join("Git").join("ucrt64").join("bin");
            std::fs::create_dir_all(&gcm_dir).unwrap();
            std::fs::write(gcm_dir.join("git-credential-manager.exe"), b"fake-gcm").unwrap();
        }

        Self {
            root,
            home,
            winuxcmd_root,
            program_files,
            local_app_data,
            xdg_config_home,
            path_dir,
        }
    }

    fn host_gcm_path(&self) -> PathBuf {
        self.program_files
            .join("Git")
            .join("ucrt64")
            .join("bin")
            .join("git-credential-manager.exe")
    }

    fn run(&self, args: &[&str], extra_env: &[(&str, &str)]) -> Output {
        let mut cmd = Command::new(niu_binary());
        cmd.args(args)
            .env_clear()
            .env("PATH", &self.path_dir)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("LOCALAPPDATA", &self.local_app_data)
            .env("ProgramFiles", &self.program_files)
            .env("ProgramFiles(x86)", &self.program_files)
            .env("XDG_CONFIG_HOME", &self.xdg_config_home)
            .env(
                "WINUXCMD_PATH",
                self.winuxcmd_root
                    .join("usr")
                    .join("bin")
                    .join("winuxcmd.exe"),
            )
            .env("NIU_SKIP_WINUXCMD_ACTIVATION", "1")
            .env("NIU_PLUGIN_SOURCES_ROOT", self.root.join("sources"))
            .env("NIU_LANG", "en");
        if let Some(sysroot) = std::env::var_os("SystemRoot") {
            cmd.env("SystemRoot", sysroot);
        }
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        cmd.output().expect("spawn niu")
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn stdout_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn format_helper_cmd(path: &Path) -> String {
    let forward = path.to_string_lossy().replace('\\', "/");
    let escaped = forward.replace('\'', "'\\''");
    format!("!'{escaped}'")
}

#[test]
fn doctor_warns_with_host_gcm_command_when_global_helper_absent() {
    let sb = Sandbox::new("doctor-gcm", true, true);
    let out = sb.run(&["doctor"], &[]);
    assert!(
        out.status.success(),
        "doctor failed:\n{}",
        stdout_text(&out)
    );
    let stdout = stdout_text(&out);
    let expected_helper = format_helper_cmd(&sb.host_gcm_path());
    assert!(
        stdout.contains("ADVICE niu-git credentials"),
        "expected ADVICE row:\n{stdout}"
    );
    assert!(stdout.contains("#1069/#1112"), "{stdout}");
    assert!(stdout.contains(r"winuxcmd\bin\git.exe"), "{stdout}");
    assert!(stdout.contains("PowerShell/cmd/IDE"), "{stdout}");
    assert!(
        stdout.contains(&format!(
            "git config --global credential.helper \"{expected_helper}\""
        )),
        "expected host GCM command `{expected_helper}`:\n{stdout}"
    );
}

#[test]
fn doctor_warns_with_wincred_when_no_host_gcm_and_global_helper_absent() {
    let sb = Sandbox::new("doctor-wincred", true, false);
    let out = sb.run(&["doctor"], &[]);
    assert!(
        out.status.success(),
        "doctor failed:\n{}",
        stdout_text(&out)
    );
    let stdout = stdout_text(&out);
    assert!(
        stdout.contains("ADVICE niu-git credentials"),
        "expected ADVICE row:\n{stdout}"
    );
    assert!(stdout.contains("#1069/#1112"), "{stdout}");
    assert!(stdout.contains(r"winuxcmd\bin\git.exe"), "{stdout}");
    assert!(
        stdout.contains("git config --global credential.helper wincred"),
        "expected wincred fallback command:\n{stdout}"
    );
}

#[test]
fn doctor_reports_ok_when_unscoped_global_helper_already_configured() {
    let sb = Sandbox::new("doctor-ok", true, true);
    std::fs::write(
        sb.home.join(".gitconfig"),
        "[credential]\n\thelper = manager\n",
    )
    .unwrap();
    let out = sb.run(&["doctor"], &[]);
    assert!(
        out.status.success(),
        "doctor failed:\n{}",
        stdout_text(&out)
    );
    let stdout = stdout_text(&out);
    assert!(
        stdout.contains("OK niu-git credentials"),
        "expected OK row:\n{stdout}"
    );
    assert!(
        !stdout.contains("git config --global credential.helper"),
        "OK row must not suggest changes:\n{stdout}"
    );
}

#[test]
fn doctor_still_warns_when_only_scoped_credential_helper_exists() {
    let sb = Sandbox::new("doctor-scoped", true, false);
    let global_cfg = sb.root.join("custom-global.gitconfig");
    std::fs::write(
        &global_cfg,
        "[credential \"https://github.com\"]\n\thelper = !gh auth git-credential\n",
    )
    .unwrap();
    let cfg_str = global_cfg.to_string_lossy().into_owned();
    let out = sb.run(
        &["doctor"],
        &[
            ("GIT_CONFIG_GLOBAL", &cfg_str),
            // Simulate running inside an already-seeded niu session:
            // disk config is what matters for standalone winuxcmd\bin\git.exe.
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", "credential.helper"),
            ("GIT_CONFIG_VALUE_0", "wincred"),
        ],
    );
    assert!(
        out.status.success(),
        "doctor failed:\n{}",
        stdout_text(&out)
    );
    let stdout = stdout_text(&out);
    assert!(
        stdout.contains("ADVICE niu-git credentials"),
        "scoped helper and session GIT_CONFIG_COUNT must not suppress advice:\n{stdout}"
    );
    assert!(
        stdout.contains("git config --global credential.helper wincred"),
        "{stdout}"
    );
}

#[test]
fn setup_noninteractive_default_and_preset_do_not_touch_gitconfig() {
    let sb = Sandbox::new("setup-noop", true, true);
    let out_headless = sb.run(&["setup"], &[]);
    assert!(
        out_headless.status.success(),
        "headless setup failed:\n{}",
        stdout_text(&out_headless)
    );
    assert!(
        !sb.home.join(".gitconfig").exists(),
        "non-interactive `niu setup` without opt-in must not create ~/.gitconfig"
    );

    let out_preset = sb.run(&["setup", "--preset", "minimal"], &[]);
    assert!(
        out_preset.status.success(),
        "preset setup failed:\n{}",
        stdout_text(&out_preset)
    );
    assert!(
        !sb.home.join(".gitconfig").exists(),
        "`niu setup --preset minimal` without opt-in must not create ~/.gitconfig"
    );
}

#[test]
fn setup_opt_in_writes_host_gcm_or_wincred_when_missing_and_never_overwrites() {
    // 1. Host GCM detected -> writes escaped host GCM helper.
    let sb_gcm = Sandbox::new("setup-gcm", true, true);
    let out = sb_gcm.run(&["setup", "--git-credential-helper"], &[]);
    assert!(out.status.success(), "setup failed:\n{}", stdout_text(&out));
    let stdout = stdout_text(&out);
    let expected_helper = format_helper_cmd(&sb_gcm.host_gcm_path());
    assert!(
        stdout.contains(&format!(
            "Configured global git credential.helper = {expected_helper}"
        )),
        "{stdout}"
    );
    let written = std::fs::read_to_string(sb_gcm.home.join(".gitconfig")).unwrap();
    assert!(
        written.contains(&format!("helper = {expected_helper}")),
        "{written}"
    );

    // Doctor now reports OK.
    let doc = sb_gcm.run(&["doctor"], &[]);
    assert!(doc.status.success());
    assert!(stdout_text(&doc).contains("OK niu-git credentials"));

    // 2. Re-running setup when global helper already exists -> never overwrites.
    let custom_cfg = sb_gcm.home.join(".gitconfig");
    let custom_content = "[user]\n\tname = Alice\n[credential]\n\thelper = store\n";
    std::fs::write(&custom_cfg, custom_content).unwrap();
    let out_skip = sb_gcm.run(&["setup", "--git-credential-helper"], &[]);
    assert!(out_skip.status.success());
    let skip_stdout = stdout_text(&out_skip);
    assert!(
        skip_stdout.contains("Skipped global git credential.helper"),
        "{skip_stdout}"
    );
    assert_eq!(
        std::fs::read_to_string(&custom_cfg).unwrap(),
        custom_content,
        "existing unscoped global credential.helper must never be overwritten"
    );

    // 3. No host GCM -> writes `wincred`, ignoring parent-session GIT_CONFIG_COUNT.
    let sb_wincred = Sandbox::new("setup-wincred", true, false);
    let out_wc = sb_wincred.run(
        &["setup", "--git-credential-helper"],
        &[
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", "credential.helper"),
            ("GIT_CONFIG_VALUE_0", "wincred"),
        ],
    );
    assert!(
        out_wc.status.success(),
        "setup wincred failed:\n{}",
        stdout_text(&out_wc)
    );
    let wc_stdout = stdout_text(&out_wc);
    assert!(
        wc_stdout.contains("Configured global git credential.helper = wincred"),
        "{wc_stdout}"
    );
    let wc_written = std::fs::read_to_string(sb_wincred.home.join(".gitconfig")).unwrap();
    assert!(wc_written.contains("helper = wincred"), "{wc_written}");
}

#[test]
fn setup_preset_with_git_credential_helper_opt_in_and_rc_policy_conflict() {
    let sb = Sandbox::new("setup-preset-combo", true, false);
    let out = sb.run(
        &["setup", "--preset", "minimal", "--git-credential-helper"],
        &[],
    );
    assert!(
        out.status.success(),
        "preset + --git-credential-helper failed:\n{}",
        stdout_text(&out)
    );
    assert!(sb.home.join(".niubashrc").is_file());
    let cfg = std::fs::read_to_string(sb.home.join(".gitconfig")).unwrap();
    assert!(cfg.contains("helper = wincred"), "{cfg}");

    let conflict = sb.run(
        &[
            "setup",
            "--rc-policy",
            "primary-only",
            "--git-credential-helper",
        ],
        &[],
    );
    assert!(
        !conflict.status.success(),
        "--rc-policy + --git-credential-helper must error"
    );
}

#[test]
fn setup_opt_in_executes_real_git_config_when_available() {
    let host_git = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .map(|dir| dir.join("git.exe"))
        .find(|p| p.is_file());
    let Some(real_git) = host_git else {
        eprintln!("skipping real git.exe check: no git.exe on PATH");
        return;
    };

    let sb = Sandbox::new("setup-real-git", true, true);
    // Keep winuxcmd\bin\git.exe as a non-executable stub (do NOT copy Git for
    // Windows' `cmd\git.exe` wrapper out of its tree, which triggers
    // `BUG (fork bomb)`) and put the real git's directory on PATH so
    // `write_global_git_credential_helper` falls through to the real `git.exe`.
    let git_dir = real_git.parent().unwrap().to_string_lossy().into_owned();
    let out = sb.run(&["setup", "--git-credential-helper"], &[("PATH", &git_dir)]);
    assert!(
        out.status.success(),
        "setup with real git.exe failed:\n{}\n{}",
        stdout_text(&out),
        String::from_utf8_lossy(&out.stderr)
    );
    let expected_helper = format_helper_cmd(&sb.host_gcm_path());
    let written = std::fs::read_to_string(sb.home.join(".gitconfig")).unwrap();
    assert!(
        written.contains(&format!("helper = {expected_helper}")),
        "{written}"
    );
}
