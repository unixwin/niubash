// `FileSourceAdapter` and wild/directory/bpkg asset enumeration extracted from
// `plugins/descriptors.rs` (Refs #894).

/// The open fallback: any tree with sourceable bash files. Adapter id
/// `"file"` — records carry a per-install id instead (one source per
/// plugin, not per machine).
pub struct FileSourceAdapter;

impl super::sources::PluginSourceAdapter for FileSourceAdapter {
    fn id(&self) -> &'static str {
        "file"
    }
    fn display_name(&self) -> &'static str {
        "standalone bash files"
    }
    fn license(&self) -> &'static str {
        "unknown (depends on the file's own project)"
    }
    fn default_origin(&self) -> Option<&'static str> {
        None
    }
    fn summary(&self) -> &'static str {
        "any sourceable bash files (candidates listed, you pick)"
    }
    fn install_note(&self) -> Option<&'static str> {
        Some("candidates are listed honestly — pick files with `niu plugin enable`")
    }
    fn per_install_id(&self) -> bool {
        true
    }
    fn detect(&self, root: &Path) -> bool {
        !enumerate_wild_candidates(root).is_empty()
    }
    fn installed_version(&self, root: &Path) -> String {
        super::sources::git_head_short_sha(root).unwrap_or_else(|| "snapshot".to_string())
    }
    fn list_assets(&self, root: &Path) -> Vec<SourceAsset> {
        enumerate_wild_candidates(root)
    }
    fn loader_snippet(&self, _record: &SourceRecord) -> String {
        String::new() // per-file guarded source lines (DirectFiles)
    }
    fn selection_model(&self) -> SelectionModel {
        SelectionModel::DirectFiles
    }
}

/// Maximum wild candidates enumerated per tree (honest cap, far above any
/// sane plugin repo; keeps pathological trees bounded).
const WILD_CANDIDATE_CAP: usize = 256;

/// Enumerate every `*.sh` / `*.bash` file under `root` (skipping `.git`),
/// plus extension-less entry files (a regular file with no suffix whose
/// first bytes are a shebang — niubash#968: upstream entry files such as
/// `complete_alias` carry no suffix, and the shebang is what marks them
/// as executable script entries rather than data/README files; the Unix
/// executable bit is deliberately NOT consulted, it is meaningless on
/// Windows and the fixture itself is mode 644), shallowest paths first,
/// each tagged for honest presentation. Nothing is filtered out —
/// `install.sh` and test scripts are *listed with a tag*, never silently
/// hidden and never guessed to be "the" entry (§14.6.1).
pub fn enumerate_wild_candidates(root: &Path) -> Vec<SourceAsset> {
    let mut files: Vec<(usize, String)> = Vec::new(); // (depth, posix rel path)
    collect_shell_files(root, root, 0, &mut files);
    files.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    files
        .into_iter()
        .take(WILD_CANDIDATE_CAP)
        .map(|(_, relative)| {
            let path = root.join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
            let kind = classify_wild_file(&path);
            let tag = wild_tag(&name_for_tag(&path), &path);
            SourceAsset {
                kind,
                name: relative,
                path,
                tag: Some(tag),
            }
        })
        .collect()
}

fn name_for_tag(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_string()
}

fn wild_tag(file_name: &str, path: &Path) -> String {
    let installer_like = matches!(
        file_name.to_ascii_lowercase().as_str(),
        "install.sh" | "setup.sh" | "uninstall.sh" | "bootstrap.sh"
    ) || path.components().any(|component| {
        matches!(
            component.as_os_str().to_str(),
            Some("tests") | Some("test") | Some("spec")
        )
    });
    if installer_like {
        "installer/test-like — review before sourcing".to_string()
    } else if has_shebang(path) {
        "script".to_string()
    } else {
        "fragment".to_string()
    }
}

/// Cheap semantic classification (not entry-guessing): a file that
/// registers completions is surfaced as a completion asset.
fn classify_wild_file(path: &Path) -> SourceAssetKind {
    if fs::read_to_string(path)
        .map(|text| text.contains("complete ") && text.contains(" -F"))
        .unwrap_or(false)
    {
        SourceAssetKind::Completion
    } else {
        SourceAssetKind::Plugin
    }
}

fn has_shebang(path: &Path) -> bool {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| text.lines().next().map(|line| line.starts_with("#!")))
        .unwrap_or(false)
}

fn collect_shell_files(root: &Path, dir: &Path, depth: usize, out: &mut Vec<(usize, String)>) {
    if out.len() >= WILD_CANDIDATE_CAP {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        if out.len() >= WILD_CANDIDATE_CAP {
            return;
        }
        let path = entry.path();
        let Some(name) = entry.file_name().into_string().ok() else {
            continue;
        };
        if name == ".git" {
            continue;
        }
        if path.is_dir() {
            collect_shell_files(root, &path, depth + 1, out);
        } else if path.is_file() {
            let extension = path.extension().and_then(|e| e.to_str());
            let shell_suffix = extension == Some("sh") || extension == Some("bash");
            if shell_suffix || is_extensionless_entry(&path, &name) {
                if let Ok(relative) = path.strip_prefix(root) {
                    out.push((depth, relative.to_string_lossy().replace('\\', "/")));
                }
            }
        }
    }
}

/// An extension-less entry file (niubash#968): a visible regular file
/// with no suffix whose first two bytes are a shebang (`#!`). The shebang
/// is the mechanism — it is what distinguishes a script entry from a
/// data file, a README, or a test script that merely happens to have no
/// suffix. Only the first two bytes are read, so a large suffix-less
/// data file costs nothing to reject. Dotfiles are never entries.
fn is_extensionless_entry(path: &Path, name: &str) -> bool {
    if name.starts_with('.') {
        return false;
    }
    if path.extension().is_some_and(|ext| !ext.is_empty()) {
        return false;
    }
    use std::io::Read;
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; 2];
    matches!(file.read_exact(&mut head), Ok(())) && head == *b"#!"
}

/// Enumerate `<dir>/<name>/<name><suffix>` (directory-shaped assets).
fn enumerate_dir_named(
    root: &Path,
    dir: &'static str,
    suffix: &'static str,
    kind: SourceAssetKind,
    out: &mut Vec<SourceAsset>,
) {
    let Ok(entries) = fs::read_dir(root.join(dir)) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let script = path.join(format!("{name}{suffix}"));
        if script.is_file() {
            out.push(SourceAsset {
                kind,
                name: name.to_string(),
                path: script,
                tag: None,
            });
        }
    }
}

/// Enumerate flat `<name><suffix>` files in one directory.
fn enumerate_flat(
    dir: &Path,
    suffixes: &'static [&'static str],
    kind: SourceAssetKind,
    out: &mut Vec<SourceAsset>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(file) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(name) = suffixes.iter().find_map(|suffix| file.strip_suffix(suffix)) else {
            continue;
        };
        if !name.is_empty() {
            out.push(SourceAsset {
                kind,
                name: name.to_string(),
                path: path.clone(),
                tag: None,
            });
        }
    }
}

/// Read the bpkg manifest's `scripts` array (`bpkg.json`, or a
/// `package.json` whose `scripts` is an array — npm's object shape is
/// rejected). Returns the declared script paths.
fn bpkg_manifest_scripts(root: &Path) -> Option<Vec<String>> {
    for manifest in ["bpkg.json", "package.json"] {
        let path = root.join(manifest);
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        if let Some(scripts) = value.get("scripts").and_then(|s| s.as_array()) {
            let files: Vec<String> = scripts
                .iter()
                .filter_map(|script| script.as_str().map(str::to_string))
                .collect();
            if files.len() == scripts.len() && !files.is_empty() {
                return Some(files);
            }
        }
    }
    None
}

/// The rc-facing base path of a source tree (`$HOME/.niubash/sources/<id>`
/// with the standard override chain).
pub fn sources_base(record: &SourceRecord) -> String {
    format!(
        "${{NIU_PLUGIN_SOURCES_ROOT:-$HOME/.niubash/sources}}/{}",
        record.id
    )
}
