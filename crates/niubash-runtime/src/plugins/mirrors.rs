//! Git-transport mirroring — the China-network comfort layer (design
//! §14.8; download retraction 2026-10-04: git-only). The former HTTPS
//! prefix-rewrite channel (ghproxy-class download proxies) and the
//! reachability probe retired with the download driver: niu carries zero
//! network/HTTP responsibility, so the only traffic left to mirror is
//! `git clone` / `git fetch`, rewritten through git's own `insteadOf`
//! mechanism at transport time.
//!
//! Model: one user-editable config file `~/.niubash/mirrors.json` holding
//! at most a `custom` mirror (a git insteadOf base) or `"active": "none"`
//! for direct connection. `niu plugin mirror set <url>` writes it in one
//! command; community mirror examples live in the plugin guide, not in
//! the file — they may die at any moment and are the user's to verify.
//!
//! Iron invariant (§14.8): **rewrites happen at the transport layer only.**
//! The spec (`plugins.json`), the lock (`registry.json`) and recipe URLs
//! keep canonical GitHub origins, so a tree installed through a mirror
//! stays identical to a direct install and the lockfile remains portable
//! across machines and networks. No auto-select, no
//! probing: the user pastes their own mirror URL.
//!
//! Degrade discipline: a missing file, unknown `active` name, or malformed
//! JSON degrades to direct connection in the transport (a mirror config
//! problem must never break a fetch); `niu plugin mirror list` and `niu
//! doctor` surface the condition instead. The config is JSON since the
//! 1.5.0 product-TOML deletion; the pre-1.5.0 TOML form (`mirrors.toml`,
//! same directory) is converted exactly once by
//! [`migrate_legacy_mirrors`] (`niu plugin migrate`) — no runtime path
//! reads it. Legacy `[github] prefix` / `[github.releases]` download
//! channels in a TOML-era file are dropped by that conversion — niu no
//! longer has a download transport for them to affect.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};

use crate::path_utils::shell_home_dir;

pub const MIRRORS_SCHEMA: &str = "niubash:mirrors@0.1.0";

/// The canonical GitHub HTTPS origin eligible for rewriting. Everything
/// else (company GitLab, local paths, other hosts) passes through — a
/// mirror base must never silently capture traffic it does not proxy.
const GITHUB_HOST: &str = "https://github.com/";

/// Pre-1.5.0 TOML mirror config name. Read exactly once, by
/// [`migrate_legacy_mirrors`]; no runtime path looks for it.
const LEGACY_MIRRORS_FILE: &str = "mirrors.toml";

/// Where mirrors.json lives: `$NIU_MIRRORS` overrides (tests, portable
/// setups); default `~/.niubash/mirrors.json` (the spec.rs convention).
pub fn mirrors_path() -> PathBuf {
    if let Some(value) = std::env::var_os("NIU_MIRRORS") {
        let path = PathBuf::from(value);
        if !path.as_os_str().is_empty() {
            return path;
        }
    }
    shell_home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".niubash")
        .join("mirrors.json")
}

/// Where the pre-1.5.0 TOML mirror config lived: the sibling of
/// [`mirrors_path`] under its retired name (migrate-only).
fn legacy_mirrors_path() -> PathBuf {
    mirrors_path().with_file_name(LEGACY_MIRRORS_FILE)
}

/// The parsed mirrors.json. `Ok(None)` = no file yet (direct connection).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MirrorConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// `"none"` (direct, the default) or `"custom"` (use the `[github]`
    /// section). Any other value degrades to direct in the transport and is
    /// surfaced by `mirror list` / `niu doctor`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<String>,
    /// The custom mirror definition, consulted only when
    /// `active = "custom"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github: Option<GithubMirror>,
}

/// The user-editable custom mirror (the `github` object in mirrors.json).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GithubMirror {
    /// git insteadOf base (gitclone class):
    /// `git -c url.<base>.insteadOf=https://github.com/`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_instead_of: Option<String>,
}

/// Parse mirrors.json text: blank (zero-byte or whitespace-only) yields
/// the default config, not a parse error — the tolerance the TOML reader
/// had for an empty `mirrors.toml` (an empty TOML document is a valid
/// all-default config; an empty JSON document is a serde EOF error),
/// restored for the JSON form. Non-blank garbage goes to serde_json
/// unchanged and keeps erroring. (Same rule as
/// `super::spec::parse_spec_json`.)
fn parse_mirror_config_json(text: &str) -> anyhow::Result<MirrorConfig> {
    if text.trim().is_empty() {
        return Ok(MirrorConfig::default());
    }
    Ok(serde_json::from_str(text)?)
}

pub fn load_mirror_config() -> anyhow::Result<Option<MirrorConfig>> {
    let path = mirrors_path();
    if !path.is_file() {
        return Ok(None);
    }
    let text = fs::read_to_string(&path)?;
    Ok(Some(parse_mirror_config_json(&text)?))
}

/// Render the config as the file users edit: pretty JSON with the schema
/// marker and the active channel always stamped (the roles the TOML
/// header lines used to play). JSON carries no comments, so the
/// "community mirror, may die anytime" caveat that used to ship as
/// comments in the file now lives in the plugin guide.
fn render_config(config: &MirrorConfig) -> anyhow::Result<String> {
    let mut rendered = config.clone();
    if rendered.schema.is_none() {
        rendered.schema = Some(MIRRORS_SCHEMA.to_string());
    }
    if rendered.active.is_none() {
        rendered.active = Some("none".to_string());
    }
    // An empty insteadOf base carries no section (the TOML renderer's
    // rule): the channel exists only once a base is set.
    if rendered
        .github
        .as_ref()
        .is_some_and(|github| github.git_instead_of.as_deref().is_none_or(str::is_empty))
    {
        rendered.github = None;
    }
    let mut body = serde_json::to_string_pretty(&rendered)?;
    body.push('\n');
    Ok(body)
}

fn write_mirror_config_to(path: &Path, config: &MirrorConfig) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, render_config(config)?)?;
    Ok(())
}

fn write_mirror_config(config: &MirrorConfig) -> anyhow::Result<()> {
    write_mirror_config_to(&mirrors_path(), config)
}

/// Outcome of [`migrate_legacy_mirrors`]: what the one-shot bridge moved.
#[derive(Debug, Clone)]
pub struct MirrorMigrationReport {
    /// The legacy config file, renamed aside (present iff one was found).
    pub backup: Option<PathBuf>,
    /// An existing mirrors.json was kept as-is (the config is a single
    /// indivisible document, so there is no field-wise merge: the JSON
    /// form wins wholesale and the legacy file is only renamed aside).
    pub kept_existing: bool,
    /// The legacy config, left in place because it could not be
    /// converted (named, with the reason — never guessed at).
    pub skipped: Vec<String>,
}

/// One-time migration from the pre-1.5.0 TOML mirror config
/// (`mirrors.toml`) to the JSON config (`mirrors.json`). This is the
/// ONLY code that still reads the TOML form — the runtime never does
/// (the same one-shot pattern as [`super::spec::migrate_legacy_spec`]).
/// The legacy file is renamed to `<name>.migrated-<UTC timestamp>`,
/// never deleted. When there is no legacy config this returns
/// `Ok(None)`; a config that does not parse as the legacy shape is
/// skipped and named in the report (left in place, fixable by hand,
/// re-runnable) while the rest of `niu plugin migrate` still proceeds.
/// The legacy `[github] prefix` / `[github.releases]` download channels
/// are not carried over — the serde model never had them (the transport
/// they fed retired in 2026-10). An existing JSON config wins wholesale;
/// one niu cannot read refuses the conversion before anything on disk
/// changes.
pub fn migrate_legacy_mirrors() -> anyhow::Result<Option<MirrorMigrationReport>> {
    let legacy_path = legacy_mirrors_path();
    let json_path = if legacy_path == mirrors_path() {
        // An override still naming the retired file itself: the JSON
        // form takes the same stem with the new extension.
        legacy_path.with_extension("json")
    } else {
        mirrors_path()
    };
    let text = match fs::read_to_string(&legacy_path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(err).with_context(|| format!("could not read {}", legacy_path.display()))
        }
    };
    let legacy_config: MirrorConfig = match toml::from_str(&text) {
        Ok(config) => config,
        Err(err) => {
            return Ok(Some(MirrorMigrationReport {
                backup: None,
                kept_existing: false,
                skipped: vec![format!(
                    "{}: could not parse the legacy TOML mirror config ({err})",
                    legacy_path.display()
                )],
            }));
        }
    };
    if json_path.is_file() {
        let existing_text = fs::read_to_string(&json_path)?;
        let _: MirrorConfig = parse_mirror_config_json(&existing_text).with_context(|| {
            format!(
                "could not parse {} — fix or remove the file by hand; \
                 niu never rewrites a mirror config it cannot read",
                json_path.display()
            )
        })?;
        let backup = super::distros::rename_legacy_file(&legacy_path)?;
        return Ok(Some(MirrorMigrationReport {
            backup: Some(backup),
            kept_existing: true,
            skipped: Vec::new(),
        }));
    }
    write_mirror_config_to(&json_path, &legacy_config)?;
    let backup = super::distros::rename_legacy_file(&legacy_path)?;
    Ok(Some(MirrorMigrationReport {
        backup: Some(backup),
        kept_existing: false,
        skipped: Vec::new(),
    }))
}

/// Normalize a pasted mirror URL into an insteadOf base: keep a trailing
/// `/` so `git` replaces the full `https://github.com/` prefix cleanly
/// (the "paste it and it works" bar, §14.8).
fn normalize_git_base(url: &str) -> anyhow::Result<String> {
    let trimmed = url.trim();
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        anyhow::bail!(
            "mirror url must start with https:// (or http:// for a local proxy): '{trimmed}'"
        );
    };
    if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
        anyhow::bail!(
            "mirror url must start with https:// (or http:// for a local proxy): '{trimmed}'"
        );
    }
    let rest = rest.trim_end_matches('/');
    // A scheme with no authority (`https://`, `https:///path`) names no
    // host. The old check compared against "https://" after the trailing
    // slashes had already been stripped, so it could never fire: the bare
    // scheme fell into the "must start with https://" arm and the error
    // echoed the mangled `'https:'`.
    if rest.is_empty() || rest.starts_with('/') {
        anyhow::bail!("mirror url has no host: '{trimmed}'");
    }
    Ok(format!("{}://{rest}/", scheme.to_ascii_lowercase()))
}

/// Switch to direct connection (`niu plugin mirror set none`). Preserves
/// the `[github]` section so re-enabling is a one-line `active` flip.
pub fn set_direct() -> anyhow::Result<()> {
    let mut config = load_mirror_config()?.unwrap_or_default();
    config.schema = Some(MIRRORS_SCHEMA.to_string());
    config.active = Some("none".to_string());
    write_mirror_config(&config)
}

/// Configure a git-only mirror in one command (`niu plugin mirror set
/// <url>`): validates the URL, normalizes the trailing slash, sets
/// `"active": "custom"` and the `github` object's `git_instead_of`. The
/// value is returned for the confirmation message.
pub fn set_custom_git_mirror(url: &str) -> anyhow::Result<String> {
    let base = normalize_git_base(url)?;
    let mut config = load_mirror_config()?.unwrap_or_default();
    config.schema = Some(MIRRORS_SCHEMA.to_string());
    config.active = Some("custom".to_string());
    let github = config.github.get_or_insert_with(Default::default);
    github.git_instead_of = Some(base.clone());
    write_mirror_config(&config)?;
    Ok(base)
}

/// The mirror the git transport should use right now. Infallible by
/// design: missing file, malformed JSON, and unknown names all degrade to
/// the `none` mirror (list/doctor report the condition; fetches never
/// break).
pub fn resolve_active_mirror() -> ResolvedMirror {
    let Ok(Some(config)) = load_mirror_config() else {
        return ResolvedMirror::none();
    };
    match config.active.as_deref() {
        Some("custom") => {
            let github = config.github.unwrap_or_default();
            ResolvedMirror {
                name: "custom".to_string(),
                git_instead_of_base: github.git_instead_of,
            }
        }
        _ => ResolvedMirror::none(),
    }
}

/// The fully-resolved mirror the git transport consults.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ResolvedMirror {
    pub name: String,
    pub git_instead_of_base: Option<String>,
}

impl ResolvedMirror {
    pub fn none() -> Self {
        Self {
            name: "none".to_string(),
            git_instead_of_base: None,
        }
    }

    pub fn is_none(&self) -> bool {
        self.name == "none"
    }
}

/// Extra git arguments implementing insteadOf rewriting for `origin`
/// (pure; returns complete `-c` argument pairs to splice before the git
/// subcommand). Non-GitHub origins get nothing.
pub fn git_clone_args_with(mirror: &ResolvedMirror, origin: &str) -> Vec<String> {
    let Some(base) = mirror
        .git_instead_of_base
        .as_deref()
        .filter(|base| !base.is_empty())
    else {
        return Vec::new();
    };
    if !origin.starts_with(GITHUB_HOST) {
        return Vec::new();
    }
    vec![
        "-c".to_string(),
        format!("url.{base}.insteadOf={GITHUB_HOST}"),
    ]
}

/// git insteadOf arguments for the active mirror.
pub fn git_clone_args(origin: &str) -> Vec<String> {
    let mirror = resolve_active_mirror();
    git_clone_args_with(&mirror, origin)
}

#[cfg(test)]
#[path = "mirrors_tests.rs"]
mod mirrors_tests;
