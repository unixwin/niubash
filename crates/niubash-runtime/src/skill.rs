//! Agent skill bundle installation (`niu skill install` / `niu skill status`,
//! niubash#188).
//!
//! The bundle itself lives in `skills/niubash/` at the repo root and is
//! embedded by the launcher (src/skill.rs, packaging-correct: the files are
//! inside the root package, not this crate's). This module owns the
//! target-directory contract and the install/diff mechanics so they are
//! unit-testable without the embedded content:
//!
//! - Named targets mirror the WinuxCmd-skill precedent: one directory per
//!   agent host, each carrying `<skills-root>/niubash/SKILL.md` plus the
//!   bundle's `references/` and `agents/` files (same structure as the
//!   released `niubash-skill-v*.zip`, so agents can consume either).
//! - `--target <dir>` installs into `<dir>/niubash/` — the generic escape
//!   hatch for hosts this product does not name. Only path-shaped values
//!   (or the explicit `dir:<path>` form) are directories; an unknown bare
//!   word is an error, never a silent relative directory (niubash#579).
//!   A directory value spelled as a POSIX path (leading `/`) is resolved
//!   through the shell's own path classifier before it is used, so the
//!   spelling means what `cd` would mean by it from any cwd
//!   (niubash#1084).
//! - "Outdated" means drifted bytes, decided per file; there is no manifest
//!   file to get out of sync with the tree.

use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// Directory name the bundle installs under, for every target.
pub const SKILL_DIR_NAME: &str = "niubash";

/// Named agent skill roots, in install/check order. Paths are relative to
/// the user home (the `dirs` home, consistent with path_utils).
pub const NAMED_TARGETS: &[(&str, &str)] = &[
    ("codex", ".codex/skills"),
    ("claude", ".claude/skills"),
    ("zcode", ".zcode/skills"),
    ("cursor", ".cursor/skills"),
];

/// One file of the bundle as the launcher embeds it.
pub struct SkillFile {
    /// Path relative to the bundle root (`SKILL.md`, `references/wpm.md`).
    pub rel: &'static str,
    /// Exact file content (LF endings; installs write it verbatim).
    pub content: &'static str,
}

/// Parsed `--target` value.
pub enum TargetSpec {
    /// A named host root from [`NAMED_TARGETS`].
    Named(&'static str),
    /// Every named host root.
    All,
    /// A generic skills root; installs `<dir>/niubash/`.
    Dir(PathBuf),
}

/// Parse a `--target` value: a named host, `all`, or a filesystem path.
///
/// The classification is by shape, not by per-word exceptions
/// (niubash#579): a bare word is a *name* and must be one of the named
/// hosts — an unknown bare word is an error that lists the legal names,
/// never a silent relative directory (a typo used to "install" the
/// bundle into `./<typo>/niubash/` under the current directory and
/// report success). A value is a directory when it is path-shaped —
/// it carries a path separator, is absolute, or starts with `./`,
/// `../` or `~` — or when it uses the explicit `dir:<path>` form,
/// which also covers bare directory names like `dir:skills`.
pub fn resolve_target(spec: &str) -> anyhow::Result<TargetSpec> {
    if spec == "all" {
        return Ok(TargetSpec::All);
    }
    if let Some((name, _)) = NAMED_TARGETS.iter().find(|(n, _)| *n == spec) {
        return Ok(TargetSpec::Named(name));
    }
    if spec.is_empty() {
        anyhow::bail!(
            "--target requires a name ({}, all) or a directory",
            named_list()
        );
    }
    if let Some(path) = spec.strip_prefix("dir:") {
        if path.is_empty() {
            anyhow::bail!("--target dir: requires a directory path after 'dir:'");
        }
        return Ok(TargetSpec::Dir(resolve_dir_path(path)?));
    }
    if is_path_shaped(spec) {
        return Ok(TargetSpec::Dir(resolve_dir_path(spec)?));
    }
    anyhow::bail!(
        "unknown --target '{spec}': not a named target ({}, all); \
         pass a directory path (one containing a path separator) or dir:<path> \
         for a custom skills root",
        named_list()
    )
}

/// Whether a `--target` value is shaped like a filesystem path rather
/// than a bare name: it contains a path separator (`/` or `\`), is
/// absolute, or opens with a `.`/`~` path component (`./`, `../`, `~`).
fn is_path_shaped(spec: &str) -> bool {
    spec.contains('/')
        || spec.contains('\\')
        || spec.starts_with('.')
        || spec.starts_with('~')
        || Path::new(spec).is_absolute()
}

/// Resolve a `--target` directory value to the host path it names.
///
/// Native Windows spellings (`C:/...`, `C:\...`, UNC) and relative
/// spellings keep the meaning they have always had here. A POSIX
/// spelling — one leading with `/` — is a shell dialect spelling, so
/// on Windows it goes through the shell's own path classifier
/// ([`Session::resolve_shell_path_from_env`], the one resolver the
/// engine's sessions resolve with), fed this process's environment
/// with the shell root configured the way the host publishes it.
/// The verbatim pass-through this replaces let Win32 read the leading
/// `/` as "root of the current drive": `dir:/tmp/x` landed on
/// whichever drive the process happened to sit on, and install and
/// status disagreed across drives (niubash#1084).
///
/// A leading-`/` spelling the classifier has no ruling for comes back
/// rooted-relative (rooted, but no drive — not absolute); that
/// residue is rejected outright instead of being silently
/// reinterpreted against the current drive.
fn resolve_dir_path(value: &str) -> anyhow::Result<PathBuf> {
    #[cfg(windows)]
    if value.starts_with('/') {
        let resolved =
            rubash::api::Session::resolve_shell_path_from_env(value, &target_env_snapshot());
        if resolved.is_absolute() {
            return Ok(resolved);
        }
        anyhow::bail!(
            "--target '{value}' leads with '/' but is not a shell path dialect \
             (drive form /c/..., /tmp, /var/tmp, /home, or a path under the \
             shell root); pass a native Windows path (e.g. C:/...) instead"
        );
    }
    Ok(PathBuf::from(value))
}

/// The process environment as the env map the shell path classifier
/// reads, with the shell root configured under a name the engine's
/// root lookup reads. The host publishes the root as `NIU_ROOT`
/// (`prepare_shell_root` takes it as the root, and
/// `publish_process_shell_root` writes it back, both in shell.rs);
/// the engine looks up `__RUBASH_SHELL_ROOT`, then `RUBASH_ROOT`, so
/// the published value is mirrored into the second name when neither
/// lookup name is already set. With no published root, the bundled
/// WinuxCmd installation root is the same fallback
/// `prepare_shell_root` itself uses. A rootless snapshot still
/// resolves every root-free dialect (the drive forms, /tmp, /var/tmp,
/// /home); only the install-tree spellings need the root.
#[cfg(windows)]
fn target_env_snapshot() -> std::collections::HashMap<String, String> {
    let mut env: std::collections::HashMap<String, String> = std::env::vars_os()
        .filter_map(|(name, value)| {
            Some((
                name.into_string().ok()?,
                value.to_string_lossy().into_owned(),
            ))
        })
        .collect();
    let root_configured = ["__RUBASH_SHELL_ROOT", "RUBASH_ROOT"]
        .iter()
        .any(|name| env.get(*name).is_some_and(|value| !value.is_empty()));
    if !root_configured {
        let root = env
            .get("NIU_ROOT")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                crate::winuxcmd::find_winuxcmd().map(|exe| crate::winuxcmd::installation_root(&exe))
            });
        if let Some(root) = root {
            env.insert(
                "RUBASH_ROOT".to_string(),
                root.to_string_lossy().into_owned(),
            );
        }
    }
    env
}

/// Comma-separated named targets for usage text.
pub fn named_list() -> String {
    NAMED_TARGETS
        .iter()
        .map(|(name, _)| *name)
        .collect::<Vec<_>>()
        .join("|")
}

/// The install directory for a named host: `<home>/<skills-root>/niubash/`.
/// `None` when the home directory cannot be resolved.
pub fn named_target_dir(name: &str) -> Option<PathBuf> {
    let (_, rel) = NAMED_TARGETS.iter().find(|(n, _)| *n == name)?;
    Some(
        crate::path_utils::shell_home_dir()?
            .join(rel)
            .join(SKILL_DIR_NAME),
    )
}

/// Write every bundle file under `target_dir`, creating parent directories.
/// Existing files are overwritten (the bundle is the source of truth).
/// Returns the number of files written.
pub fn install_files(files: &[SkillFile], target_dir: &Path) -> anyhow::Result<usize> {
    for file in files {
        let path = target_dir.join(file.rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, file.content)?;
    }
    Ok(files.len())
}

/// Per-target install state, decided by byte comparison per file.
pub struct TargetStatus {
    /// The `.../niubash` directory this status describes.
    pub dir: PathBuf,
    /// All bundle files exist.
    pub installed: bool,
    /// Installed and every file matches the embedded content byte-for-byte.
    pub up_to_date: bool,
    /// Bundle files absent from the target.
    pub missing: Vec<&'static str>,
    /// Present but differing files (drifted or hand-edited).
    pub differing: Vec<&'static str>,
}

/// Compare a target directory against the bundle content.
pub fn check_target(files: &[SkillFile], dir: &Path) -> TargetStatus {
    let mut missing = Vec::new();
    let mut differing = Vec::new();
    for file in files {
        match fs::read(dir.join(file.rel)) {
            Ok(bytes) => {
                if bytes.as_slice() != file.content.as_bytes() {
                    differing.push(file.rel);
                }
            }
            Err(_) => missing.push(file.rel),
        }
    }
    TargetStatus {
        dir: dir.to_path_buf(),
        installed: missing.is_empty(),
        up_to_date: missing.is_empty() && differing.is_empty(),
        missing,
        differing,
    }
}

/// sha256 of the bundle's SKILL.md content, for `skill status` display —
/// lets a script tell two bundles apart without byte-comparing trees.
pub fn skill_digest(files: &[SkillFile]) -> Option<String> {
    let content = files
        .iter()
        .find(|file| file.rel == "SKILL.md")
        .map(|file| file.content)?;
    let digest = Sha256::digest(content.as_bytes());
    Some(
        digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>(),
    )
}

/// The bundle's own version, read from the generated `Bundle version`
/// line in SKILL.md (scripts/generate-skill.py stamps it from the root
/// package version). `skill status` prints it beside the digest so a
/// reader can tell *which* release a bundle is, not only *that* two
/// bundles differ (niubash#1083). Read from the bundle itself rather
/// than the binary's version: if the two ever disagree, the bundle's
/// own stamp is the one describing the bytes being installed.
pub fn bundle_version(files: &[SkillFile]) -> Option<String> {
    let content = files
        .iter()
        .find(|file| file.rel == "SKILL.md")
        .map(|file| file.content)?;
    const MARKER: &str = "**Bundle version**: niubash ";
    let start = content.find(MARKER)? + MARKER.len();
    let rest = &content[start..];
    let end = rest
        .find(|c: char| c.is_whitespace() || c == '(' || c == ')')
        .unwrap_or(rest.len());
    let version = &rest[..end];
    if version.is_empty() {
        None
    } else {
        Some(version.to_string())
    }
}

#[cfg(test)]
#[path = "skill_tests.rs"]
mod skill_tests;
