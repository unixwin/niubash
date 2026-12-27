// PATH list normalization and directory insertion helpers for winuxcmd activation.
// Included from `winuxcmd.rs` (niubash#894 split).

/// `current_path` with `dirs` appended behind it, in order. Existing
/// occurrences of the appended dirs are dropped first, so re-injection
/// never duplicates them; every other entry keeps its place — in
/// user-first mode the inherited order is the user's decision, taken
/// whole.
fn path_with_dirs_appended(current_path: &str, dirs: &[PathBuf]) -> String {
    let desired = dirs
        .iter()
        .map(|dir| comparable_path_entry(&dir.to_string_lossy()))
        .collect::<Vec<_>>();
    let mut parts: Vec<String> = current_path
        .split(path_list_separator())
        .filter_map(|entry| {
            let entry = entry.trim();
            let comparable = comparable_path_entry(entry);
            (!entry.is_empty() && !desired.iter().any(|dir| dir == &comparable))
                .then(|| entry.to_string())
        })
        .collect();
    for dir in dirs {
        parts.push(dir.to_string_lossy().to_string());
    }
    parts.join(&path_list_separator().to_string())
}

fn path_with_dirs_prepended(current_path: &str, dirs: &[PathBuf]) -> String {
    path_with_dirs_prepended_impl(current_path, dirs, true)
}

fn path_with_dirs_prepended_impl(
    current_path: &str,
    dirs: &[PathBuf],
    strip_winuxcmd_entries: bool,
) -> String {
    let desired = dirs
        .iter()
        .map(|dir| comparable_path_entry(&dir.to_string_lossy()))
        .collect::<Vec<_>>();
    let mut parts: Vec<String> = current_path
        .split(path_list_separator())
        .filter_map(|entry| {
            let entry = entry.trim();
            let comparable = comparable_path_entry(entry);
            (!entry.is_empty()
                && !desired.iter().any(|dir| dir == &comparable)
                && !(strip_winuxcmd_entries && is_winuxcmd_installation_entry(entry)))
            .then(|| entry.to_string())
        })
        .collect();
    for dir in dirs.iter().rev() {
        parts.insert(0, dir.to_string_lossy().to_string());
    }
    parts.join(&path_list_separator().to_string())
}

#[cfg(all(test, windows))]
fn path_with_dir_prepended(current_path: &str, dir: &str) -> String {
    let mut parts: Vec<String> = current_path
        .split(path_list_separator())
        .filter_map(|entry| {
            let entry = entry.trim();
            (!entry.is_empty()
                && !path_entries_equal(entry, dir)
                && !is_winuxcmd_installation_entry(entry))
            .then(|| entry.to_string())
        })
        .collect();
    parts.insert(0, dir.to_string());
    parts.join(&path_list_separator().to_string())
}

fn is_winuxcmd_installation_entry(entry: &str) -> bool {
    #[cfg(windows)]
    {
        let path = PathBuf::from(entry.trim_matches('"'));
        path.join("winuxcmd.exe").is_file() || path.join("usr/bin/winuxcmd.exe").is_file()
    }

    #[cfg(not(windows))]
    {
        let _ = entry;
        false
    }
}

#[cfg(all(test, windows))]
fn path_starts_with_dir(current_path: &str, dir: &str) -> bool {
    current_path
        .split(path_list_separator())
        .next()
        .map(|entry| path_entries_equal(entry.trim(), dir))
        .unwrap_or(false)
}

#[cfg(all(test, windows))]
fn path_entries_equal(left: &str, right: &str) -> bool {
    comparable_path_entry(left) == comparable_path_entry(right)
}

fn comparable_path_entry(value: &str) -> String {
    let mut normalized = value.trim_matches('"').replace('\\', "/");
    while normalized.len() > 3 && normalized.ends_with('/') {
        normalized.pop();
    }
    if cfg!(windows) {
        normalized.to_ascii_lowercase()
    } else {
        normalized
    }
}

fn path_list_separator() -> char {
    if cfg!(windows) {
        ';'
    } else {
        ':'
    }
}
