pub(crate) fn now_timestamp() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs().to_string())
        .unwrap_or_default()
}

/// Deterministic tree checksum (§12.3): recursively enumerate files, skip
/// `.git`, sort by POSIX relative path, hash `path \0 len \0 content` per
/// file. Stable across checkouts of the same tree and across Windows/POSIX
/// path separators. A symbolic-link entry contributes its target text as
/// its content (the git mode-120000 blob), so the digest is also stable
/// across symlink materialization modes (niubash#1514). Computed fresh
/// wherever an install-time `--checksum` pin must be checked; never
/// recorded (niubash#647).
pub fn tree_sha256(root: &Path) -> anyhow::Result<String> {
    let mut files = Vec::new();
    collect_relative_files(root, root, &mut files, None)?;
    files.sort();
    let mut hasher = Sha256::new();
    for relative in files {
        let full = root.join(&relative);
        let content = entry_content(&full)?;
        hasher.update(relative.as_bytes());
        hasher.update([0]);
        hasher.update(content.len().to_le_bytes());
        hasher.update([0]);
        hasher.update(&content);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// [`tree_sha256`] over the tree with one subtree excluded — the pin check's
/// view of an EnabledDir manager's tree (bash-it), where `niu plugin
/// enable/disable` legitimately writes `enabled/` entries INTO the source
/// tree. Those entries are validated separately (byte-faithful copies, see
/// [`enabled_entries_are_pinned_copies`]) so an injection there still trips.
pub(crate) fn tree_sha256_excluding(root: &Path, skip: &Path) -> anyhow::Result<String> {
    let mut files = Vec::new();
    collect_relative_files(root, root, &mut files, Some(skip))?;
    files.sort();
    let mut hasher = Sha256::new();
    for relative in files {
        let full = root.join(&relative);
        let content = entry_content(&full)?;
        hasher.update(relative.as_bytes());
        hasher.update([0]);
        hasher.update(content.len().to_le_bytes());
        hasher.update([0]);
        hasher.update(&content);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

// Keep the checksum and staging walks on the same tree, and never follow
// a link: following could include files outside the origin or recurse
// back into an ancestor. A symbolic link is therefore handled the way git
// models it — a leaf entry whose content is its target text (the
// mode-120000 blob). That keeps one walk valid for both checkouts of the
// same source: core.symlinks=true materializes the entry as a real
// symlink, the Windows-default core.symlinks=false as a plain file
// holding exactly that text, and both hash identically (niubash#1514).
fn source_entry_type(entry: &fs::DirEntry) -> anyhow::Result<fs::FileType> {
    Ok(entry.file_type()?)
}

/// The bytes the checksum assigns to one collected entry. A regular file
/// hashes its content; a symbolic link hashes its target text and the
/// target is never opened, so a link pointing outside the tree
/// contributes only its target text — never the outside content.
fn entry_content(full: &Path) -> anyhow::Result<Vec<u8>> {
    let metadata =
        fs::symlink_metadata(full).with_context(|| format!("failed to stat {}", full.display()))?;
    if metadata.file_type().is_symlink() {
        let target = fs::read_link(full)
            .with_context(|| format!("failed to read link {}", full.display()))?;
        Ok(os_str_bytes(target.as_os_str()))
    } else {
        fs::read(full).with_context(|| format!("failed to read {}", full.display()))
    }
}

#[cfg(unix)]
fn os_str_bytes(value: &std::ffi::OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    value.as_bytes().to_vec()
}

#[cfg(not(unix))]
fn os_str_bytes(value: &std::ffi::OsStr) -> Vec<u8> {
    normalize_link_target_separators(&value.to_string_lossy()).into_bytes()
}

/// Windows materializes a relative link target with `\` separators (a
/// `/` target does not resolve there), while the git blob — and the
/// core.symlinks=false checkout file — holds the `/` form. Normalize
/// the target text back to the blob form before it is hashed or
/// staged, so both checkout modes of the same tree agree
/// (niubash#1514). Only link target text passes through here; regular
/// file content never does.
#[cfg(any(not(unix), test))]
fn normalize_link_target_separators(text: &str) -> String {
    text.replace('\\', "/")
}

fn collect_relative_files(
    root: &Path,
    dir: &Path,
    out: &mut Vec<String>,
    skip: Option<&Path>,
) -> anyhow::Result<()> {
    let entries = fs::read_dir(dir).with_context(|| format!("failed to read {}", dir.display()))?;
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let Some(name) = entry.file_name().into_string().ok() else {
            continue;
        };
        if name == ".git" {
            continue;
        }
        if let Some(skip) = skip {
            if path == skip || path.starts_with(skip) {
                continue;
            }
        }
        let kind = source_entry_type(&entry)?;
        if kind.is_dir() {
            collect_relative_files(root, &path, out, skip)?;
        } else if kind.is_file() || kind.is_symlink() {
            // A symlink is a leaf entry (its target text is the content);
            // it is never recursed into, even when it names a directory.
            let relative = path
                .strip_prefix(root)
                .with_context(|| format!("path {} escaped root", path.display()))?;
            out.push(relative.to_string_lossy().replace('\\', "/"));
        }
    }
    Ok(())
}

/// True when every file under `root/enabled/` is a byte-faithful copy of
/// some other file in the pinned tree (the exact thing `niu plugin enable`
/// writes for EnabledDir managers). A rogue file injected into `enabled/` —
/// the one directory bash-it executes at startup — has no pinned source and
/// fails here, so the enabled-dir transparency is not a tamper blind spot.
fn enabled_entries_are_pinned_copies(root: &Path) -> anyhow::Result<bool> {
    let enabled = root.join("enabled");
    if enabled.is_symlink() {
        return Ok(false);
    }
    if !enabled.is_dir() {
        return Ok(true);
    }
    // Content digests of the pinned tree (everything except enabled/).
    let mut files = Vec::new();
    collect_relative_files(root, root, &mut files, Some(&enabled))?;
    let mut pinned_contents = std::collections::HashSet::new();
    for relative in files {
        let content = entry_content(&root.join(&relative))?;
        pinned_contents.insert(Sha256::digest(&content).to_vec());
    }
    let mut enabled_files = Vec::new();
    collect_relative_files(root, &enabled, &mut enabled_files, None)?;
    for relative in enabled_files {
        // Walk-relative paths are relative to the tree root (the collector
        // strips `root`), so read through the root, not through enabled/.
        let full = root.join(&relative);
        // A link under enabled/ is not a copy of anything: its content
        // here would be the target TEXT, but at startup the loader
        // follows the link and executes whatever it resolves to —
        // possibly outside the pinned tree. Only regular files can be
        // byte-faithful copies.
        let metadata = fs::symlink_metadata(&full)
            .with_context(|| format!("failed to stat {}", full.display()))?;
        if metadata.file_type().is_symlink() {
            return Ok(false);
        }
        let content = entry_content(&full)?;
        if !pinned_contents.contains(&Sha256::digest(&content).to_vec()) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn copy_tree(src: &Path, dest: &Path) -> anyhow::Result<()> {
    fs::create_dir_all(dest)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let path = entry.path();
        let target = dest.join(entry.file_name());
        let kind = source_entry_type(&entry)?;
        if kind.is_dir() {
            if entry.file_name() == ".git" {
                continue;
            }
            copy_tree(&path, &target)?;
        } else if kind.is_symlink() {
            // Materialize the link as a plain file holding its target
            // text — the core.symlinks=false checkout form. The target
            // is never followed, so nothing outside the source tree is
            // read or linked into the staged tree.
            let link_target = fs::read_link(&path)?;
            fs::write(&target, os_str_bytes(link_target.as_os_str()))?;
        } else if kind.is_file() {
            fs::copy(&path, &target)?;
        }
    }
    Ok(())
}

/// Rewrite every symbolic-link entry under `root` in place as a plain
/// file holding its target text — the core.symlinks=false checkout
/// form. Git fetches land in staging exactly as the clone made them,
/// bypassing copy_tree's materialization: on a core.symlinks=true
/// host the clone carries real links, and promotion is a rename, so
/// the links would survive live into the installed tree, where asset
/// enumeration follows them and reads (and the loader can source)
/// content outside the tree. Normalizing here — after every git
/// fetch, before adapter detection and the checksum walk — gives the
/// git paths the closed shape the local snapshot path already gets
/// from copy_tree (niubash#1514). The checksum is unaffected: a link
/// already hashes as exactly this target text, so a tree's digest is
/// the same before and after materialization.
fn materialize_symlinks(root: &Path) -> anyhow::Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_name() == ".git" {
            continue;
        }
        let path = entry.path();
        let kind = source_entry_type(&entry)?;
        if kind.is_dir() {
            materialize_symlinks(&path)?;
        } else if kind.is_symlink() {
            // Same materialization as copy_tree's link branch: the
            // target text as a plain file; the target is never
            // followed, so nothing outside the tree is read.
            let link_target = fs::read_link(&path)?;
            let bytes = os_str_bytes(link_target.as_os_str());
            remove_link(&path)?;
            fs::write(&path, bytes)?;
        }
    }
    Ok(())
}

/// Remove a symbolic link itself (never its target). `remove_file`
/// covers file links on every platform and all links on Unix; a
/// Windows directory link needs `remove_dir` on the link instead.
fn remove_link(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) => fs::remove_dir(path).map_err(|_| err),
    }
}

include!("sources_fetch.rs");
