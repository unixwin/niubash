/// Directories one installation contributes to PATH, in POSIX order. A tree
/// whose executable sits below the root injects all four; a portable layout
/// that keeps `winuxcmd.exe` next to its tools injects only that directory.
fn injected_path_dirs(root: &Path, exe: &Path) -> Vec<PathBuf> {
    let exe_dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    if root.as_os_str().is_empty() || root == exe_dir {
        return vec![exe_dir];
    }
    vec![
        root.join("usr/local/bin"),
        root.join("usr/bin"),
        root.join("bin"),
        root.to_path_buf(),
    ]
}

fn prepend_root_dirs_to_path(root: &Path, exe: &Path) -> Result<PathBuf> {
    let exe_dir = exe
        .parent()
        .ok_or_else(|| anyhow!("winuxcmd.exe has no parent directory"))?
        .to_path_buf();

    // niubash#1144 §4.3: a per-machine install injects BOTH layers, user
    // block first (machine block first under
    // `WPM_SCOPE_PRIORITY=machine`); the pair sits before the inherited
    // PATH, or after it under `NIU_USER_PATH_FIRST=1`, with its internal
    // order preserved either way. Invalid priority values are ignored
    // here and flagged by `niu doctor`.
    #[cfg(windows)]
    if let Some(app_root) = root.parent() {
        if crate::install_scope::InstallScope::of(app_root)
            == crate::install_scope::InstallScope::AllUsers
        {
            if let Some(user_root) = crate::dual_layer::user_root() {
                let priority = crate::dual_layer::ScopePriority::parse(
                    std::env::var("WPM_SCOPE_PRIORITY").ok().as_deref(),
                )
                .unwrap_or(crate::dual_layer::ScopePriority::User);
                let blocks =
                    crate::dual_layer::session_path_blocks(&user_root, root, app_root, priority);
                let current_path = std::env::var("PATH").unwrap_or_default();
                let new_path = if user_path_first() {
                    path_with_dirs_appended(&current_path, &blocks)
                } else {
                    path_with_dirs_prepended(&current_path, &blocks)
                };
                if new_path != current_path {
                    std::env::set_var("PATH", &new_path);
                }
                log::debug!(
                    "dual-layer PATH injected (user root {}, machine root {})",
                    user_root.display(),
                    root.display()
                );
                return Ok(exe_dir);
            }
        }
    }

    let dirs = injected_path_dirs(root, exe);

    let current_path = std::env::var("PATH").unwrap_or_default();
    // Default: the bundled dirs prepend, so bundled commands win every
    // name (niubash#1050 ruling, 2026-11-24 — the #1054 directory
    // promotion is deleted). `NIU_USER_PATH_FIRST=1` is the single
    // escape hatch: the bundled dirs append behind the inherited PATH
    // instead, so the user's own PATH order wins wholesale while the
    // bundled commands stay reachable as a fallback.
    let new_path = if user_path_first() {
        path_with_dirs_appended(&current_path, &dirs)
    } else {
        path_with_dirs_prepended(&current_path, &dirs)
    };
    if new_path == current_path {
        return Ok(exe_dir);
    }
    // On Windows, `std::env::set_var` normalizes "PATH" to "Path".
    // Rubash internally uses `env_vars.get("PATH")` (all caps), which
    // is case-sensitive in the HashMap. Force the all-caps entry so rubash
    // can find it.
    #[cfg(windows)]
    std::env::set_var("PATH", &new_path);
    #[cfg(not(windows))]
    std::env::set_var("PATH", &new_path);
    log::debug!("winuxcmd PATH injected from: {}", root.display());
    Ok(exe_dir)
}

/// Under MSIX the link family sits in the writable per-package root, not
/// the read-only install tree. Its PATH dirs go ahead of the package's —
/// session-resolved applets and wpm-managed shims win — without stripping
/// the package dirs the flat payloads (git.exe, rg.exe, …) still ride in
/// (niubash#495). Non-packaged installs are a no-op here.
fn prepend_session_link_dirs(exe: &Path) {
    let Some(links_root) = crate::msix::session_writable_root() else {
        return;
    };
    let dirs = injected_path_dirs(&links_root, exe);
    let current_path = std::env::var("PATH").unwrap_or_default();
    let new_path = path_with_dirs_prepended_impl(&current_path, &dirs, false);
    if new_path == current_path {
        return;
    }
    std::env::set_var("PATH", &new_path);
    log::debug!("msix session PATH injected from: {}", links_root.display());
}

/// The `NIU_USER_PATH_FIRST` escape hatch (niubash#1050): only the
/// exact value `1` flips PATH priority; unset, `0`, or anything else
/// keeps the bundled-first default.
fn user_path_first() -> bool {
    std::env::var("NIU_USER_PATH_FIRST")
        .map(|value| value.trim() == "1")
        .unwrap_or(false)
}
