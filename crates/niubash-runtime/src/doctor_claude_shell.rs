//! Claude Code shell-integration diagnostics for `niu doctor` (niubash#1031).

use std::path::{Path, PathBuf};

use super::{display, find_exe_on_path, same_executable, Platform, RowTone};

/// Where a `CLAUDE_CODE_GIT_BASH_PATH` value came from (niubash#1031):
/// the `env` table of `~/.claude/settings.json` wins over the process
/// environment, and the host ignores a value that names no file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClaudeShellValueSource {
    SettingsJson,
    ProcessEnv,
    Unset,
}

impl ClaudeShellValueSource {
    /// Short label for the row text, naming the exact place to fix.
    fn label(self) -> &'static str {
        match self {
            ClaudeShellValueSource::SettingsJson => "settings.json env",
            ClaudeShellValueSource::ProcessEnv => "the process environment",
            ClaudeShellValueSource::Unset => "unset",
        }
    }
}

/// Facts the `claude code shell` row classifies (niubash#1031). Gathered
/// from the filesystem in `run_doctor`; the classifier over them is pure
/// so the row wording is unit-testable without a Claude Code install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ClaudeShellFacts {
    /// Where the value came from.
    pub(super) source: ClaudeShellValueSource,
    /// The raw value of `CLAUDE_CODE_GIT_BASH_PATH`, if set anywhere.
    pub(super) value: Option<String>,
    /// The value names an existing file.
    pub(super) names_file: bool,
    /// The value's file name is one Claude Code accepts
    /// (`bash.exe`/`sh.exe`/`bash`/`sh`).
    pub(super) accepted_name: bool,
    /// The value names niu — the same file or a byte-identical copy of
    /// `niu.exe`, a byte copy of the staged forwarding-shim payload
    /// (which re-execs niu), or a value the behavior probe confirmed
    /// runs niu.
    pub(super) names_niu: bool,
    /// Git for Windows is installed, so Claude Code's Program Files
    /// probe (1) runs before the git on PATH.
    pub(super) git_for_windows_present: bool,
    /// The `git` on PATH resolves to a `bin\bash.exe` that is niu.
    pub(super) path_git_bash_is_niu: bool,
    /// The niu `bash.exe` to suggest when the value is missing or wrong
    /// (`winuxcmd\bin\bash.exe` beside this install).
    pub(super) niu_bash_path: Option<PathBuf>,
    /// The Git Bash path Claude Code falls back to, for the advice text.
    pub(super) git_bash_path: Option<PathBuf>,
}

/// An unrendered template/expansion token inside a
/// `CLAUDE_CODE_GIT_BASH_PATH` value (niubash#1031): the host reads the
/// value literally, so such a value names no file. Returns a short
/// description of the token shape, if any.
pub(super) fn claude_shell_unrendered_token(value: &str) -> Option<&'static str> {
    if value.contains("@@") {
        Some("an unrendered template token (`@@...@@`)")
    } else if value.contains("{{") {
        Some("an unrendered template token (`{{...}}`)")
    } else if value.starts_with('~') {
        Some("a leading `~`, never expanded by the host")
    } else if value.contains('$') {
        Some("a `$` expansion the host reads literally")
    } else if value.contains('%') {
        Some("a `%...%` expansion the host reads literally")
    } else {
        None
    }
}

/// What Claude Code runs when the explicit variable does not land on
/// niu (niubash#1031): Git Bash when probe (1) finds it, niu via the
/// git on PATH when that git's bash is niu, another bash or PowerShell
/// otherwise.
pub(super) fn claude_shell_fallback(facts: &ClaudeShellFacts) -> String {
    if facts.git_for_windows_present {
        match &facts.git_bash_path {
            Some(path) => format!(
                "Git Bash ({}; MSYS argv rules: `\\\\` collapses to `\\`, `/`, `/c/...` and /dev/* are path-converted)",
                display(path)
            ),
            None => "Git Bash (MSYS argv rules: `\\\\` collapses to `\\`, `/`, `/c/...` and /dev/* are path-converted)".to_string(),
        }
    } else if facts.path_git_bash_is_niu {
        "niu via the git on PATH".to_string()
    } else {
        "another bash, or PowerShell".to_string()
    }
}

/// Classify the bash Claude Code will run (niubash#1031). Pure over the
/// gathered facts so the row wording is unit-testable on any host.
/// Returns `None` off Windows: `CLAUDE_CODE_GIT_BASH_PATH` is a
/// Windows-only variable, so the row never prints there.
pub(super) fn claude_shell_row(
    facts: &ClaudeShellFacts,
    platform: Platform,
) -> Option<(RowTone, String)> {
    if !platform.checks_windows_command_layer() {
        return None;
    }
    let label = " claude code shell   ";
    // The suggested path is pasted into settings.json, so it stays in
    // native backslash form — never through `display()`, which renders
    // forward slashes.
    let suggest = facts
        .niu_bash_path
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| r"...\winuxcmd\bin\bash.exe".to_string());
    let fix = format!("set env.CLAUDE_CODE_GIT_BASH_PATH in ~/.claude/settings.json to {suggest}");
    let row = match (&facts.value, facts.source) {
        (Some(value), source) if !facts.names_file => {
            let token = claude_shell_unrendered_token(value)
                .map(|t| format!(" ({t}: the host reads it literally)"))
                .unwrap_or_default();
            (
                RowTone::Warn,
                format!(
                    "{label}CLAUDE_CODE_GIT_BASH_PATH from {} = {value} names no file{token} — Claude Code ignores it and runs {} — {fix}",
                    source.label(),
                    claude_shell_fallback(facts)
                ),
            )
        }
        (Some(value), source) if !facts.accepted_name => (
            RowTone::Warn,
            format!(
                "{label}CLAUDE_CODE_GIT_BASH_PATH from {} = {value} — Claude Code only accepts bash.exe/sh.exe/bash/sh, so it is ignored and runs {} — {fix}",
                source.label(),
                claude_shell_fallback(facts)
            ),
        ),
        (Some(value), source) if facts.names_niu => (
            RowTone::Ok,
            format!(
                "{label}niu ({value}, via CLAUDE_CODE_GIT_BASH_PATH from {})",
                source.label()
            ),
        ),
        (Some(value), source) => (
            RowTone::Info,
            format!(
                "{label}{value} (via CLAUDE_CODE_GIT_BASH_PATH from {}) — Claude Code runs that bash, not niu",
                source.label()
            ),
        ),
        (None, _) => {
            if facts.git_for_windows_present {
                (
                    RowTone::Warn,
                    format!(
                        "{label}CLAUDE_CODE_GIT_BASH_PATH is unset — Git for Windows is installed, so Claude Code's Program Files probe wins over the git on PATH and runs {} — {fix}",
                        claude_shell_fallback(facts)
                    ),
                )
            } else if facts.path_git_bash_is_niu {
                (
                    RowTone::Ok,
                    format!(
                        "{label}unset — the git on PATH resolves to niu ({suggest}), so Claude Code runs niu"
                    ),
                )
            } else {
                (
                    RowTone::Info,
                    format!(
                        "{label}unset and no Git for Windows detected — Claude Code falls back to the git on PATH or PowerShell; {fix} for explicit control"
                    ),
                )
            }
        }
    };
    Some(row)
}

/// Claude Code's config dir (niubash#1031): `CLAUDE_CONFIG_DIR` wins
/// over `~/.claude`. `None` when neither names an existing directory —
/// the row stays hidden where the host never runs.
pub(super) fn claude_config_dir(home: &Path) -> Option<PathBuf> {
    let override_dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    claude_config_dir_with_override(home, override_dir.as_deref())
}

pub(super) fn claude_config_dir_with_override(
    home: &Path,
    env_override: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(dir) = env_override {
        if dir.is_dir() {
            return Some(dir.to_path_buf());
        }
    }
    let dir = home.join(".claude");
    if dir.is_dir() {
        Some(dir)
    } else {
        None
    }
}

/// Read `CLAUDE_CODE_GIT_BASH_PATH` from `settings.json`'s `env` table
/// (niubash#1031). `None` when the file is missing, unparsable, or the
/// key is absent — the caller falls back to the process environment.
pub(super) fn claude_shell_value_from_settings(config_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(config_dir.join("settings.json")).ok()?;
    let parsed: serde_json::Value = serde_json::from_str(&text).ok()?;
    parsed
        .get("env")?
        .get("CLAUDE_CODE_GIT_BASH_PATH")?
        .as_str()
        .map(|s| s.to_string())
}

/// Whether `path` is niu (niubash#1031): the same file as a known niu
/// binary, or a byte-identical copy of one. The canonical-path compare
/// covers the same install; the byte compare covers hardlinked faces
/// (`winuxcmd\bin\bash.exe` is niu under another name) and copies.
pub(super) fn claude_shell_names_niu(path: &Path, niu_binaries: &[PathBuf]) -> bool {
    niu_binaries
        .iter()
        .any(|niu| same_executable(path, niu) || same_file_bytes(path, niu))
}

/// Byte-identical copy test (niubash#1031): same length and same bytes.
/// A size mismatch short-circuits, so a foreign bash is rejected
/// without reading either file.
pub(super) fn same_file_bytes(a: &Path, b: &Path) -> bool {
    let (Ok(ma), Ok(mb)) = (std::fs::metadata(a), std::fs::metadata(b)) else {
        return false;
    };
    if ma.len() != mb.len() {
        return false;
    }
    let (Ok(ba), Ok(bb)) = (std::fs::read(a), std::fs::read(b)) else {
        return false;
    };
    ba == bb
}

/// Git for Windows as Claude Code's probe (1) sees it (niubash#1031):
/// `bash.exe` under the hardcoded `C:\Program Files\Git` or
/// `C:\Program Files (x86)\Git`. Returns the bash path that exists.
pub(super) fn git_for_windows_bash() -> Option<PathBuf> {
    [
        PathBuf::from(r"C:\Program Files\Git\bin\bash.exe"),
        PathBuf::from(r"C:\Program Files (x86)\Git\bin\bash.exe"),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

/// The `bash.exe` the `git` on PATH resolves to (niubash#1031): beside
/// the git binary, or under `..\bin` when git lives in `cmd`. `None`
/// when no such bash exists.
pub(super) fn path_git_bash() -> Option<PathBuf> {
    let git = find_exe_on_path("git")?;
    let dir = git.parent()?;
    let beside = dir.join("bash.exe");
    if beside.is_file() {
        return Some(beside);
    }
    let up_bin = dir.parent()?.join("bin").join("bash.exe");
    if up_bin.is_file() {
        return Some(up_bin);
    }
    None
}

/// Whether `path` is a niu face via the forwarding shim (niubash#1031):
/// byte-identical to the staged shim payload of this installation. The
/// shim re-execs niu, so the session it starts IS niu even though its
/// bytes differ from niu.exe (niubash#464: faces fall back to a byte copy
/// of the payload where a hardlink cannot exist).
pub(super) fn claude_shell_is_shim_face(path: &Path, shim_payload: Option<&Path>) -> bool {
    shim_payload.is_some_and(|payload| same_file_bytes(path, payload))
}

/// Whether `path` runs niu (niubash#1031): execute it with `-c` printing
/// `$NIU_SHELL` and check for a tagged, existing niu path. Only used
/// when the static identity checks already failed, so a foreign bash is
/// probed at most once per doctor run — a shim face from another build
/// (bytes unlike both niu.exe and the staged payload) is still niu by
/// behavior. `NIU_SHELL` is scrubbed from the child's environment so an
/// inherited value cannot fake a niu answer; a hang is killed after the
/// timeout.
pub(super) fn probe_shell_reports_niu(path: &Path) -> bool {
    const PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
    const TAG: &str = "__NIU_DOCTOR_SHELL__=";
    let mut child = match std::process::Command::new(path)
        .arg("-c")
        // Start a fresh line even if the startup file left a partial banner.
        .arg(format!("printf '\\n{TAG}%s\\n' \"$NIU_SHELL\""))
        .env_remove("NIU_SHELL")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return false,
    };
    // Drain stdout on its own thread so a chatty value cannot fill the
    // pipe and stall the child; the caller keeps the handle so a hang
    // can be killed on timeout.
    let (tx, rx) = std::sync::mpsc::channel();
    let mut stdout = child.stdout.take();
    std::thread::spawn(move || {
        let mut sent = false;
        if let Some(out) = stdout.take() {
            use std::io::BufRead;
            let mut reader = std::io::BufReader::new(out);
            let mut line = Vec::new();
            // Ignore blank lines and other startup output from NIU_ENV.
            // Publish the tagged response before EOF, then drain trailing
            // output so the wrapper can finish writing without SIGPIPE.
            loop {
                line.clear();
                match reader.read_until(b'\n', &mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if line.starts_with(TAG.as_bytes()) {
                            let _ = tx.send(line.split_off(TAG.len()));
                            sent = true;
                            let _ = std::io::copy(&mut reader, &mut std::io::sink());
                            break;
                        }
                    }
                }
            }
        }
        if !sent {
            let _ = tx.send(Vec::new());
        }
    });
    let deadline = std::time::Instant::now() + PROBE_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    break None;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(_) => break None,
        }
    };
    if !status.is_some_and(|s| s.success()) {
        return false;
    }
    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
    let Ok(output) = rx.recv_timeout(remaining) else {
        return false;
    };
    let text = String::from_utf8_lossy(&output);
    let reported = Path::new(text.trim_end_matches(['\r', '\n']));
    reported
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("niu.exe") || n.eq_ignore_ascii_case("niu"))
        && reported.is_file()
}

/// The niu `bash.exe` to suggest (niubash#1031): `bin\bash.exe` beside
/// the winuxcmd tree of this install.
pub(super) fn niu_bash_path() -> Option<PathBuf> {
    let exe = crate::winuxcmd::find_winuxcmd()?;
    let root = crate::winuxcmd::installation_root(&exe);
    let bash = root.join("bin").join("bash.exe");
    if bash.is_file() {
        Some(bash)
    } else {
        None
    }
}

/// Gather the facts the `claude code shell` row classifies (niubash#1031).
/// `None` when there is no Claude Code config dir — the row stays hidden
/// where the host never runs.
pub(super) fn gather_claude_shell_facts(home: &Path) -> Option<ClaudeShellFacts> {
    let config_dir = claude_config_dir(home)?;
    let (source, value) = match claude_shell_value_from_settings(&config_dir) {
        Some(value) => (ClaudeShellValueSource::SettingsJson, Some(value)),
        None => match std::env::var("CLAUDE_CODE_GIT_BASH_PATH") {
            Ok(value) if !value.is_empty() => (ClaudeShellValueSource::ProcessEnv, Some(value)),
            _ => (ClaudeShellValueSource::Unset, None),
        },
    };
    let value_path = value.as_ref().map(PathBuf::from);
    let names_file = value_path.as_ref().is_some_and(|p| p.is_file());
    let accepted_name = value_path.as_ref().is_some_and(|p| {
        p.file_name().is_some_and(|n| {
            matches!(
                n.to_string_lossy().to_ascii_lowercase().as_str(),
                "bash.exe" | "sh.exe" | "bash" | "sh"
            )
        })
    });
    // Known niu binaries: this process, `niu` on PATH, and the installed
    // niu.exe beside the winuxcmd tree (the installed face — a release
    // install and a debug build of the same source are different bytes,
    // so the running binary alone cannot recognise the installed face).
    // Plus the staged forwarding-shim payload: where a hardlink cannot
    // exist the faces are byte copies of it, and the shim re-execs niu,
    // so a shim face IS niu even though its bytes differ from niu.exe.
    let mut niu_binaries: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        niu_binaries.push(exe);
    }
    if let Some(niu) = find_exe_on_path("niu") {
        niu_binaries.push(niu);
    }
    let mut shim_payload: Option<PathBuf> = None;
    if let Some(exe) = crate::winuxcmd::find_winuxcmd() {
        let install_root = crate::shell_links::find_installation_root(&exe);
        let installed = install_root.join("niu.exe");
        if installed.is_file() {
            niu_binaries.push(installed);
        }
        let payload = crate::shell_links::shim_payload_path(&install_root);
        if payload.is_file() {
            shim_payload = Some(payload);
        }
    }
    let niu_bash = niu_bash_path();
    let mut names_niu = names_file
        && value_path.as_ref().is_some_and(|p| {
            claude_shell_names_niu(p, &niu_binaries)
                || claude_shell_is_shim_face(p, shim_payload.as_deref())
        });
    // Last resort: a shim face from another build is byte-unlike both
    // niu.exe and the staged payload, so ask the value itself — run it
    // and see whether it reports niu. Only for an existing file under an
    // accepted name that the static checks did not recognise.
    if !names_niu && names_file && accepted_name {
        if let Some(p) = value_path.as_ref() {
            names_niu = probe_shell_reports_niu(p);
        }
    }
    let git_bash = git_for_windows_bash();
    let path_git_bash = path_git_bash();
    let path_git_bash_is_niu = path_git_bash
        .as_ref()
        .is_some_and(|p| claude_shell_names_niu(p, &niu_binaries));
    Some(ClaudeShellFacts {
        source,
        value,
        names_file,
        accepted_name,
        names_niu,
        git_for_windows_present: git_bash.is_some(),
        path_git_bash_is_niu,
        niu_bash_path: niu_bash,
        git_bash_path: git_bash,
    })
}
