/// True when the resolved winuxcmd install already has its command links
/// (`ls.exe`, `cat.exe`, …) in place. Used by the setup wizard's preflight
/// check; activation itself runs automatically at shell startup.
pub fn command_links_ready() -> bool {
    find_winuxcmd()
        .map(|exe| has_required_command_links(&session_link_bin(&exe), &exe))
        .unwrap_or(false)
}

/// Run `winuxcmd.exe --version` and return the first line of stdout.
pub fn version() -> Option<String> {
    let exe = find_winuxcmd()?;
    let out = crate::console_guard::suppressed_command(&exe)
        .arg("--version")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines().next().map(|s| s.to_string())
}

/// List all commands provided by winuxcmd by scanning its directory for
/// sibling `*.exe` shims, or by invoking `winuxcmd.exe --list` if supported.
pub fn list_commands() -> Vec<String> {
    // Try `--list` first (forward-compat with future winuxcmd versions).
    if let Some(exe) = find_winuxcmd() {
        if let Ok(out) = crate::console_guard::suppressed_command(&exe)
            .arg("--list")
            .output()
        {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                let cmds: Vec<String> = text
                    .lines()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                if !cmds.is_empty() {
                    return cmds;
                }
            }
        }
    }

    // Fallback: scan the link directory for *.exe shims (under MSIX the
    // family lives in the writable root, not beside the package's
    // winuxcmd.exe — niubash#495).
    if let Some(exe) = find_winuxcmd() {
        let dir = session_link_bin(&exe);
        {
            if let Ok(entries) = std::fs::read_dir(&dir) {
                let mut cmds: Vec<String> = Vec::new();
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|s| s.eq_ignore_ascii_case("exe"))
                        .unwrap_or(false)
                    {
                        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                            if stem != "winuxcmd" {
                                cmds.push(stem.to_string());
                            }
                        }
                    }
                }
                cmds.sort();
                return cmds;
            }
        }
    }

    Vec::new()
}
