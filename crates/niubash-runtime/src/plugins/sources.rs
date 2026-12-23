//! External plugin-manager sources (oh-my-bash, bash-it, bash-completion)
//! as first-class plugin origins.
//!
//! Design: `docs/planning/oh-my-niu-ecosystem.md` §11 (source adapters) and
//! §12 (download protocol), plus the owner calibrations of
//! 2026-10-02: no vendoring (fetch-on-demand over git clone, license stays
//! between user and upstream), a curated catalog of well-known origins, and
//! vim-plug/lazy.nvim-style ergonomics (GitHub shorthand `owner/repo`,
//! commit pinning in the registry lockfile, `restore`/`sync`/`clean`).
//!
//! A *source* is a plugin manager's native tree (no `bundle.toml`); it
//! installs under `~/.niubash/sources/<id>/`, registers in
//! `~/.niubash/sources/registry.json`, and contributes assets once enabled.
//! Asset-level activation (the managed rc block, `niu plugin
//! enable/disable`) lives in `plugins::assets`; the
//! declarative spec and its reconciler live in `plugins::spec` and
//! `plugins::sync`.
//!
//! Which adapters exist is *data*: the manager table lives in
//! `plugins::descriptors` (§14.6.2 — one interpreter, one row per manager;
//! the wild file-source fallback keeps the set open to any sourceable
//! bash).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

#[cfg(windows)]
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};

use anyhow::{anyhow, Context};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

// Manager adapters (including the bpkg row and the wild file-source
// fallback) are defined as data in `descriptors`; re-exported here so the
// historical `plugins::sources::adapter_for` call sites keep working.
use super::descriptors::detect_adapter_for_install as detect_for_install;
pub use super::descriptors::{
    adapter_for, builtin_source_adapters, derive_install_id, detect_adapter_for_install,
    detect_source_adapter,
};

/// Schema marker for the source registry file. `@0.1.0` records carry no
/// trust policy (implicit checksum lock); `@0.2.0` added
/// `trust_policy`/`signature`; `@0.3.0` added the declarative-spec
/// materialization state (`spec_enabled`/`spec_theme`). `@0.4.0` removed
/// the trust protocol outright (niubash#647): the `trusted`,
/// `checksum_sha256`, `trust_policy`, `signature` and
/// `first_fetch_verified` record fields are gone. All older versions stay
/// readable (dropped fields are ignored on parse), writes use the current
/// one (§12.1 bump discipline). The file itself is JSON since the 1.5.0
/// product-TOML deletion; the pre-1.5.0 TOML form (`registry.toml`) is
/// read exactly once — by [`migrate_legacy_source_registry`], through
/// this same record shape — and no runtime path reads it.
pub const SOURCE_REGISTRY_SCHEMA: &str = "niubash:plugin-source-registry@0.4.0";
/// Ref recorded for local-directory installs (no git ref exists).
pub const LOCAL_ORIGIN_REF: &str = "local";

/// Wall-clock budget for ONE verb-invoked git transport phase (`niu plugin
/// add` / `sync` / `update` / `restore` / `distro import`; niubash#293):
/// before this cap an explicit verb cloned without any deadline — a bad
/// origin (dead host, blackholed SYN, stalled TLS) hung the verb for
/// minutes, the user killed niu, and the killing left orphan `git.exe`
/// helpers plus (for `add`) a spec declaration no verb could remove.
/// 120s covers a full framework clone on a bad day; `--timeout <seconds>`
/// (`niu plugin sync` / `niu plugin add`) and `NIU_PLUGIN_FETCH_TIMEOUT_MS`
/// override it per run.
pub const VERB_FETCH_BUDGET: Duration = Duration::from_secs(120);

/// The effective verb fetch budget: `NIU_PLUGIN_FETCH_TIMEOUT_MS` overrides
/// the default (milliseconds; tests and peculiar networks). An invalid or
/// zero value falls back to the default.
pub fn verb_fetch_budget() -> Duration {
    match std::env::var("NIU_PLUGIN_FETCH_TIMEOUT_MS") {
        Ok(raw) => raw
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|ms| *ms > 0)
            .map(Duration::from_millis)
            .unwrap_or(VERB_FETCH_BUDGET),
        Err(_) => VERB_FETCH_BUDGET,
    }
}

/// Proxy environment variables a spawned `git` must see (niubash#294): a
/// manual `git clone` in the user's shell honors `HTTP(S)_PROXY`, and the
/// verb's clone must too. The child inherits the parent environment by
/// default, but that inheritance is implicit — launcher/wrapper layers are
/// in the wild that rewrite the block and drop case-variants (Windows env
/// names are case-insensitive, POSIX curl's is not: `HTTP_PROXY` alone is
/// invisible to git's http:// transport), so every git spawn forwards the
/// known proxy variables explicitly and mirrors each spelling to its
/// case-variant.
pub const PROXY_ENV_VARS: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceAssetKind {
    Theme,
    Plugin,
    Alias,
    Completion,
}

impl SourceAssetKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Theme => "theme",
            Self::Plugin => "plugin",
            Self::Alias => "alias",
            Self::Completion => "completion",
        }
    }
}

/// One loadable asset inside a source tree (a theme script, a plugin, an
/// alias bundle, a completion). Names are flat so they can collide-resolve
/// per §11.3 (external wins, `native:` escapes the external layer).
/// File-source assets are named by their POSIX-relative tree path.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceAsset {
    pub kind: SourceAssetKind,
    pub name: String,
    pub path: PathBuf,
    /// Presentation-only annotation (§14.6.1 honest candidates): e.g. a
    /// wild `install.sh` is tagged installer/test-like instead of being
    /// silently hidden. Never gates admission.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
}

/// How an adapter's assets are activated and deactivated (`niu plugin
/// enable/disable`). The models keep each manager's *own* selection
/// mechanism (§11: preserve the manager's native layout) instead of
/// inventing a niubash-only switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionModel {
    /// The manager's loader consumes rc arrays plus a theme variable
    /// (oh-my-bash: `plugins=(…)`/`aliases=(…)`/`completions=(…)` read by
    /// `oh-my-bash.sh`, theme via `OSH_THEME`).
    LoaderArrays {
        arrays: &'static [(&'static str, SourceAssetKind)],
        theme_var: &'static str,
    },
    /// The manager keeps its own `enabled/` directory (bash-it): enabling
    /// links/copies `available/<file>` to `enabled/<prio>---<file>`; the
    /// theme still comes from an rc variable.
    EnabledDir { theme_var: &'static str },
    /// Activation is whole-source only (bash-completion): the guarded
    /// loader snippet is the unit; enumerated assets are informational.
    WholeSource,
    /// Files are sourced individually (wild file sources, bpkg packages):
    /// enabling an asset adds one guarded `. <path>` line to the managed rc
    /// block. Sourcing is byte-faithful to manually sourcing the file under
    /// GNU bash — no shim, no missing-function masking (§14.4).
    DirectFiles,
}

/// Rollback state recorded by `update_source` (§12.4).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourcePreviousState {
    #[serde(rename = "ref")]
    pub ref_name: String,
    pub version: String,
    /// Pinned commit (git origins) so `rollback` refetches the exact tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_sha: Option<String>,
}

/// One registered external source. Lives in `~/.niubash/sources/registry.json`.
/// The registry doubles as the lockfile (lazy.nvim's lazy-lock.json): each
/// git-origin record pins `commit_sha`, and `niu plugin restore` refetches
/// exactly that state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceRecord {
    /// Source id; equals the adapter id (one tree per manager per machine).
    pub id: String,
    /// Adapter kind that owns detection/listing/loading.
    pub adapter: String,
    /// Origin: git URL or local directory path (snapshot-copied at install).
    pub url: String,
    #[serde(rename = "ref")]
    pub ref_name: String,
    pub version: String,
    pub path: PathBuf,
    pub license: String,
    pub installed_at: String,
    /// Exact upstream commit this tree was fetched from (git origins; the
    /// lockfile pin behind `niu plugin restore`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<SourcePreviousState>,
    /// Last selection materialized from the declarative spec by
    /// `niu plugin sync` (§14.6.3): the asset names whose presence in the
    /// rc block / enabled tree the spec owns. `None` = never spec-synced
    /// (imperative/legacy install). Diffing the live block against this set
    /// is how hand-added entries survive syncs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_enabled: Option<Vec<String>>,
    /// Last theme materialized from the spec, when the spec declared one
    /// (kept separately from `spec_enabled`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_theme: Option<String>,
}

/// `niu plugin source list` row.
#[derive(Debug, Clone, Serialize)]
pub struct SourceStatus {
    #[serde(flatten)]
    pub record: SourceRecord,
    pub adapter_display: String,
    /// True when the registered directory is gone (native fallback
    /// active): the record remains, the tree does not.
    pub missing: bool,
    /// "ready" | "missing" (§11.4 state machine).
    pub state: String,
    pub asset_count: Option<usize>,
    pub asset_kinds: Vec<String>,
}

/// True when the record's adapter uses the EnabledDir selection model
/// (bash-it): its `enabled/` tree is written by `niu plugin enable` INTO
/// the source tree, so a whole-tree digest of an installed tree can never
/// reproduce the digest its staging tree had at fetch time.
fn is_enabled_dir_model(record: &SourceRecord) -> bool {
    adapter_for(&record.adapter).is_some_and(|adapter| {
        matches!(adapter.selection_model(), SelectionModel::EnabledDir { .. })
    })
}

/// The effective on-disk tree digest for the install-time `--checksum`
/// pin check (wt83 #173): EnabledDir managers normalize away their
/// `enabled/` tree, every other manager hashes the whole tree. The
/// registry records no tree digest of its own (niubash#647), so a pin
/// supplied with an adopt is checked against this fresh computation.
pub fn tree_pin_digest(record: &SourceRecord) -> anyhow::Result<String> {
    if is_enabled_dir_model(record) {
        tree_sha256_excluding(&record.path, &record.path.join("enabled"))
    } else {
        tree_sha256(&record.path)
    }
}

/// The second half of the pin check for EnabledDir managers: every file
/// under `enabled/` must be a byte-faithful copy of some other file in the
/// tree (the exact thing `niu plugin enable` writes), so the `enabled/`
/// normalization in [`tree_pin_digest`] is not a blind spot for the pin.
pub(crate) fn enabled_copies_intact(record: &SourceRecord) -> anyhow::Result<bool> {
    if is_enabled_dir_model(record) {
        enabled_entries_are_pinned_copies(&record.path)
    } else {
        Ok(true)
    }
}

/// `update_source` result.
#[derive(Debug, Clone, Serialize)]
pub struct SourceUpdateSummary {
    pub id: String,
    pub version: String,
    pub previous: Option<SourcePreviousState>,
}

/// Adapter for one external plugin manager (§11.2). The trait covers the
/// manager-specific surface (detect / version / list / loader / selection
/// model); the generic install/update/uninstall protocol in this module is
/// shared by all adapters.
pub trait PluginSourceAdapter: Sync + Send {
    /// Stable adapter id, also the source id and directory name.
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
    /// License of the manager's tree (recorded in the registry and shown
    /// when the source is installed; §11.5).
    fn license(&self) -> &'static str;
    /// Canonical git origin, shown by `niu plugin discover` so the user can
    /// compose the `add` command themselves. `None` for managers that only
    /// install from local paths.
    fn default_origin(&self) -> Option<&'static str> {
        None
    }
    /// One-line summary for the curated catalog / discover listing.
    fn summary(&self) -> &'static str;
    /// How the user obtains a tree when `default_origin` is `None`
    /// (local-install managers, e.g. bpkg: download happens through the
    /// manager's own CLI; niu only adopts and loads).
    fn install_note(&self) -> Option<&'static str> {
        None
    }
    /// Id scope (§14.6.2): `false` = one install per machine (the manager
    /// id is the source id); `true` = one install per package/plugin (the
    /// id derives from the origin tail, like wild file sources — adopted
    /// bpkg trees). Decides [`super::descriptors::derive_install_id`].
    fn per_install_id(&self) -> bool {
        false
    }
    /// Layout fingerprint: does this tree belong to this plugin manager?
    fn detect(&self, root: &Path) -> bool;
    /// Human-readable version of the installed tree (git HEAD, marker file).
    fn installed_version(&self, root: &Path) -> String;
    /// Enumerate loadable assets (themes, plugins, aliases, completions).
    fn list_assets(&self, root: &Path) -> Vec<SourceAsset>;
    /// Guarded rc snippet that activates the source. Must keep the
    /// existence guard so a missing tree silently falls back to the native
    /// layers (§11.4).
    fn loader_snippet(&self, record: &SourceRecord) -> String;
    /// How `niu plugin enable/disable` operates on this manager's assets
    /// (§11 first-class management; see [`SelectionModel`]).
    fn selection_model(&self) -> SelectionModel;
}

/// Full commit sha from a `.git` directory (shallow or not), if it resolves
/// to a concrete commit. This is the lockfile pin (`niu plugin restore`).
fn git_head_full_sha(root: &Path) -> Option<String> {
    let head = fs::read_to_string(root.join(".git").join("HEAD")).ok()?;
    let head = head.trim();
    let sha = if let Some(reference) = head.strip_prefix("ref:") {
        let reference = reference.trim();
        if let Ok(direct) = fs::read_to_string(root.join(".git").join(reference)) {
            direct.trim().to_string()
        } else {
            let packed = fs::read_to_string(root.join(".git").join("packed-refs")).ok()?;
            packed
                .lines()
                .find_map(|line| {
                    let (hash, name) = line.split_once(' ')?;
                    (name.trim() == reference).then(|| hash.to_string())
                })
                .unwrap_or_default()
        }
    } else {
        head.to_string()
    };
    (!sha.is_empty()).then(|| sha.to_string())
}

/// Best-effort `<sha>` (12 hex chars) from a `.git` directory, shallow or
/// not. Used only for display/versioning.
pub(crate) fn git_head_short_sha(root: &Path) -> Option<String> {
    git_head_full_sha(root).map(|sha| {
        let short: String = sha.chars().take(12).collect();
        format!("git-{short}")
    })
}

/// Normalize an install target the way vim-plug/lazy.nvim users expect:
/// `owner/repo` expands to the GitHub origin (`https://github.com/owner/repo.git`)
/// unless it names an existing local directory. Full URLs, absolute paths,
/// and relative paths (`./x`, `../x`) pass through untouched.
pub fn normalize_origin(target: &str) -> String {
    let target = target.trim();
    if target.is_empty() {
        return String::new();
    }
    let path = Path::new(target);
    if path.is_dir()
        || path.is_absolute()
        || target.starts_with("./")
        || target.starts_with("../")
        || target.contains("://")
        || target.starts_with("git@")
    {
        return target.to_string();
    }
    // GitHub shorthand: exactly `owner/repo` with sane characters.
    let looks_like_shorthand = target
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
        && target.matches('/').count() == 1
        && !target.starts_with('.')
        && !target.ends_with('/');
    if looks_like_shorthand {
        return format!("https://github.com/{target}.git");
    }
    target.to_string()
}

fn supported_adapters_hint() -> String {
    let ids: Vec<&str> = builtin_source_adapters().iter().map(|a| a.id()).collect();
    format!("supported plugin-manager sources: {}", ids.join(", "))
}

#[path = "sources_registry.rs"]
mod sources_registry;

#[cfg(test)]
use sources_registry::SourceRegistry;
use sources_registry::{
    corrupt_registry_backup_path, duplicate_source_id, preserve_and_warn_corrupt_registry,
    registry_path,
};
pub(crate) use sources_registry::{corrupt_registry_sidecar_path, write_source_registry};
pub use sources_registry::{
    migrate_legacy_source_registry, read_source_registry, registry_corruption, sources_root,
    RegistryCorruption, SourceRegistryMigrationReport,
};

pub(crate) fn now_timestamp() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs().to_string())
        .unwrap_or_default()
}

/// Deterministic tree checksum (§12.3): recursively enumerate files, skip
/// `.git`, sort by POSIX relative path, hash `path \0 len \0 content` per
/// file. Stable across checkouts of the same tree and across Windows/POSIX
/// path separators. Computed fresh wherever an install-time `--checksum`
/// pin must be checked; never recorded (niubash#647).
pub fn tree_sha256(root: &Path) -> anyhow::Result<String> {
    let mut files = Vec::new();
    collect_relative_files(root, root, &mut files, None)?;
    files.sort();
    let mut hasher = Sha256::new();
    for relative in files {
        let full = root.join(&relative);
        let content =
            fs::read(&full).with_context(|| format!("failed to read {}", full.display()))?;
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
        let content =
            fs::read(&full).with_context(|| format!("failed to read {}", full.display()))?;
        hasher.update(relative.as_bytes());
        hasher.update([0]);
        hasher.update(content.len().to_le_bytes());
        hasher.update([0]);
        hasher.update(&content);
    }
    Ok(format!("{:x}", hasher.finalize()))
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
        if path.is_dir() {
            collect_relative_files(root, &path, out, skip)?;
        } else if path.is_file() {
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
    if !enabled.is_dir() {
        return Ok(true);
    }
    // Content digests of the pinned tree (everything except enabled/).
    let mut files = Vec::new();
    collect_relative_files(root, root, &mut files, Some(&enabled))?;
    let mut pinned_contents = std::collections::HashSet::new();
    for relative in files {
        let content = fs::read(root.join(&relative))
            .with_context(|| format!("failed to read {}", root.join(&relative).display()))?;
        pinned_contents.insert(Sha256::digest(&content).to_vec());
    }
    let mut enabled_files = Vec::new();
    collect_relative_files(root, &enabled, &mut enabled_files, None)?;
    for relative in enabled_files {
        // Walk-relative paths are relative to the tree root (the collector
        // strips `root`), so read through the root, not through enabled/.
        let content = fs::read(root.join(&relative))
            .with_context(|| format!("failed to read {}", root.join(&relative).display()))?;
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
        if path.is_dir() {
            if entry.file_name() == ".git" {
                continue;
            }
            copy_tree(&path, &target)?;
        } else if path.is_file() {
            fs::copy(&path, &target)?;
        }
    }
    Ok(())
}

include!("sources_fetch.rs");

/// Install an external plugin-manager source. The fetched tree is
/// promoted to `sources/<adapter-id>/` and registered; its assets
/// activate through the ordinary enable/loader flow.
/// A source whose install identity is already registered is refused: this
/// is the imperative verb (`niu plugin source add`); the declarative path
/// ([`install_or_adopt`]) adopts the existing install instead.
pub fn add_source(request: SourceInstallRequest) -> anyhow::Result<SourceRecord> {
    let (record, adopted) = install_or_adopt(request)?;
    if adopted {
        anyhow::bail!(
            "source '{id}' is already registered; remove it first with niu plugin source remove {id}",
            id = record.id
        );
    }
    Ok(record)
}

/// A pinned checksum must never be silently ignored (wt83 #173): when the
/// request pins one and the install identity is already registered, verify
/// the pin against the installed tree — no fetch needed. The registry
/// records no digest (niubash#647), so the tree digest is computed fresh
/// ([`tree_pin_digest`], with the EnabledDir `enabled/` copies validated
/// by [`enabled_copies_intact`]). The fetch path enforces the same rule in
/// `fetch_source_to_staging`.
fn verify_pin_on_adopt(
    record: &SourceRecord,
    request: &SourceInstallRequest,
) -> anyhow::Result<()> {
    if let Some(expected) = request
        .expected_checksum
        .as_deref()
        .map(str::trim)
        .filter(|expected| !expected.is_empty())
    {
        let actual = tree_pin_digest(record)?;
        if !actual.eq_ignore_ascii_case(expected) || !enabled_copies_intact(record)? {
            anyhow::bail!(
                "checksum mismatch for source '{}': expected {}, got {}",
                record.id,
                expected,
                actual
            );
        }
    }
    Ok(())
}

/// Install a source, or **adopt** the existing install when its identity is
/// already registered — the declarative path's answer to "already
/// registered" (§14.6.3): `niu plugin add <target>` on an installed source
/// must declare it in the spec, never dead-end on the imperative refusal
/// above. Identity is, in order: the install id derivable without fetching
/// (explicit id, manager id, or the origin tail for a kind-pinned entry),
/// the recorded origin, and finally the id the fetched tree derives — a
/// duplicate detected only after fetch adopts without a second fetch ever
/// promoting. Returns the record plus `true` when an existing install was
/// adopted (nothing fetched into place, nothing written).
pub fn install_or_adopt(request: SourceInstallRequest) -> anyhow::Result<(SourceRecord, bool)> {
    // niubash#178: refuse BEFORE any fetch/promotion — an install whose
    // registry write would be refused must not leave a half-installed tree
    // (or a misleading "directory already exists" on the later retry).
    if let Some(corruption) = registry_corruption() {
        preserve_and_warn_corrupt_registry(&corruption);
        anyhow::bail!(
            "cannot install: plugin source registry {} fails to parse ({}) and the \
             install would not be registrable; fix or remove the file (original \
             preserved at {}) and retry",
            registry_path().display(),
            corruption.error,
            corrupt_registry_backup_path().display()
        );
    }
    // niubash#889: same refuse-before-fetch shape — a registry already
    // carrying a duplicate id cannot be written back (the uniqueness
    // gate in write_source_registry), so an install into it would
    // promote a tree it can never register. `remove` is the resolution
    // path: it drops every record carrying the id.
    if let Some(duplicate) = duplicate_source_id(&read_source_registry()) {
        anyhow::bail!(
            "cannot install: plugin source registry {} carries duplicate \
             source id '{duplicate}' and the install would not be registrable; \
             remove the duplicate with niu plugin source remove {duplicate} \
             and retry",
            registry_path().display()
        );
    }
    // Cheap pre-checks (no fetch): derived id, then recorded origin.
    if let Some(kind) = request.adapter.as_deref() {
        if let Some(adapter) = super::descriptors::adapter_for(kind) {
            if let Ok(id) = super::descriptors::derive_install_id(
                adapter,
                &request.origin,
                request.id.as_deref(),
            ) {
                if let Some(record) = registered_by_id(&id) {
                    verify_pin_on_adopt(&record, &request)?;
                    return Ok((record, true));
                }
            }
        }
    }
    if let Some(record) = read_source_registry()
        .into_iter()
        .find(|record| record.url.trim() == request.origin.trim())
    {
        verify_pin_on_adopt(&record, &request)?;
        return Ok((record, true));
    }

    let fetched = fetch_source_to_staging(&request)?;
    let id = fetched.id.clone();
    // The fetch detected/derived an identity that is already registered:
    // drop the staging tree and adopt the existing install. The fetched
    // tree passed the pin; the registered tree did not come from this
    // fetch, so the pin is checked against the installed tree too —
    // adopting a different tree under a matching pin would be the same
    // silent-ignore lie.
    if let Some(record) = registered_by_id(&id) {
        verify_pin_on_adopt(&record, &request)?;
        let _ = remove_tree_if_present(&fetched.staging);
        return Ok((record, true));
    }
    let dest = sources_root().join(&id);
    if dest.exists() {
        anyhow::bail!("directory {} already exists", dest.display());
    }
    promote_staging(&fetched.staging, &dest)?;

    let record = SourceRecord {
        id: id.clone(),
        adapter: fetched.adapter.id().to_string(),
        url: request.origin.trim().to_string(),
        ref_name: request
            .ref_name
            .clone()
            .unwrap_or_else(|| LOCAL_ORIGIN_REF.to_string()),
        version: fetched.version,
        path: dest,
        license: fetched.adapter.license().to_string(),
        installed_at: now_timestamp(),
        commit_sha: fetched.commit_sha,
        previous: None,
        spec_enabled: None,
        spec_theme: None,
    };
    let mut registry = read_source_registry();
    registry.push(record.clone());
    write_source_registry(&registry)?;
    Ok((record, false))
}

/// The registered record for an install id, when present.
fn registered_by_id(id: &str) -> Option<SourceRecord> {
    read_source_registry()
        .into_iter()
        .find(|record| record.id == id)
}

/// Update a registered source to a new ref/tree. The previous state is
/// recorded for `rollback_source` (§12.4).
pub fn update_source(
    id: &str,
    request: SourceInstallRequest,
) -> anyhow::Result<SourceUpdateSummary> {
    let mut registry = read_source_registry();
    let index = registry
        .iter()
        .position(|record| record.id == id)
        .ok_or_else(|| anyhow!("unknown source '{id}'"))?;
    let record = registry[index].clone();
    // An update without an explicit origin re-fetches the registered origin.
    let mut request = request;
    if request.origin.trim().is_empty() {
        request.origin = record.url.clone();
    }
    let fetched = fetch_source_to_staging(&request)?;

    let previous = SourcePreviousState {
        ref_name: record.ref_name.clone(),
        version: record.version.clone(),
        commit_sha: record.commit_sha.clone(),
    };
    remove_tree_if_present(&record.path)
        .with_context(|| format!("failed to remove old tree {}", record.path.display()))?;
    promote_staging(&fetched.staging, &record.path)?;

    let updated = SourceRecord {
        id: record.id.clone(),
        adapter: record.adapter.clone(),
        url: request.origin.trim().to_string(),
        ref_name: request.ref_name.clone().unwrap_or(record.ref_name.clone()),
        version: fetched.version,
        path: record.path.clone(),
        license: fetched.adapter.license().to_string(),
        installed_at: now_timestamp(),
        commit_sha: fetched.commit_sha,
        previous: Some(previous),
        spec_enabled: record.spec_enabled,
        spec_theme: record.spec_theme,
    };
    let summary = SourceUpdateSummary {
        id: updated.id.clone(),
        version: updated.version.clone(),
        previous: updated.previous.clone(),
    };
    registry[index] = updated;
    write_source_registry(&registry)?;
    Ok(summary)
}

/// Roll back to the recorded previous state (§12.4): re-fetch the previous
/// ref (the exact previous commit for git origins — git's own object
/// integrity pins the tree, niubash#647), restore the record.
pub fn rollback_source(id: &str) -> anyhow::Result<SourceUpdateSummary> {
    let mut registry = read_source_registry();
    let index = registry
        .iter()
        .position(|record| record.id == id)
        .ok_or_else(|| anyhow!("unknown source '{id}'"))?;
    let record = registry[index].clone();
    let previous = record
        .previous
        .clone()
        .ok_or_else(|| anyhow!("no previous state recorded for '{id}'"))?;

    // Prefer the exact commit pin; fall back to the recorded ref (and to a
    // plain snapshot for local origins).
    let ref_fallback = if previous.commit_sha.is_some() || previous.ref_name == LOCAL_ORIGIN_REF {
        None
    } else {
        Some(previous.ref_name.clone())
    };
    let fetched = fetch_source_to_staging(&SourceInstallRequest {
        adapter: Some(record.adapter.clone()),
        origin: record.url.clone(),
        commit: previous.commit_sha.clone(),
        ref_name: ref_fallback,
        expected_checksum: None,
        id: None,
        entry: None,
        fetch_budget: None,
        credential_guard: false,
    })?;

    remove_tree_if_present(&record.path)
        .with_context(|| format!("failed to remove tree {}", record.path.display()))?;
    promote_staging(&fetched.staging, &record.path)?;

    let restored = SourceRecord {
        ref_name: previous.ref_name.clone(),
        version: previous.version.clone(),
        commit_sha: previous.commit_sha.clone().or(fetched.commit_sha.clone()),
        previous: None,
        installed_at: now_timestamp(),
        ..record
    };
    let summary = SourceUpdateSummary {
        id: restored.id.clone(),
        version: restored.version.clone(),
        previous: Some(previous),
    };
    registry[index] = restored;
    write_source_registry(&registry)?;
    Ok(summary)
}

/// Priority tier of a theme source for same-name theme resolution (lower
/// wins): 0 = oh-my-bash — niu's primary external framework (the base of
/// every built-in collection, the rc template's default theme channel) —
/// 1 = everything else. The single authority for the ranking: the setup
/// wizard's gallery dedupe (the wt61 G2 fix) and the spec-layer theme-claim
/// reconciliation (niubash#168) must never disagree about who owns a shared
/// theme name.
pub fn primary_theme_source_rank(source_id: &str) -> u8 {
    if source_id == "oh-my-bash" {
        0
    } else {
        1
    }
}

/// Uninstall: delete the tree (only directories we placed under the sources
/// root) and the registry entry, plus the spec declaration naming it — the
/// spec is the truth, so an uninstall that left the entry would have the
/// next sync resurrect the source (the wizard's undo receipts name this
/// verb).
pub fn remove_source(id: &str) -> anyhow::Result<PathBuf> {
    let registry = read_source_registry();
    // niubash#889: remove EVERY record carrying the id, not just the
    // first match. A registry file that already carries duplicates
    // (written before the uniqueness gate, or edited by hand) must be
    // cleanable by this verb — deleting one record and writing the
    // rest back left a phantom record whose tree stayed installed and
    // whose id every lookup kept finding. Removal is also what makes
    // the filtered list writable again under the gate.
    let removed: Vec<SourceRecord> = registry
        .iter()
        .filter(|record| record.id == id)
        .cloned()
        .collect();
    if removed.is_empty() {
        anyhow::bail!("unknown source '{id}'");
    }
    let record = removed[0].clone();
    let registry: Vec<SourceRecord> = registry
        .into_iter()
        .filter(|record| record.id != id)
        .collect();
    write_source_registry(&registry)?;
    if let Some(mut spec) = super::spec::load_spec()? {
        let before = spec.sources.len();
        spec.sources.retain(|entry| {
            super::spec::resolve_entry_id(entry).as_deref() != Some(id)
                && entry.id.as_deref() != Some(id)
                && !removed
                    .iter()
                    .any(|record| entry.target.trim() == record.url.trim())
        });
        if spec.sources.len() != before {
            super::spec::save_spec(&spec)?;
        }
    }

    let root = sources_root();
    for record in &removed {
        if record.path.starts_with(&root)
            && record.path != root
            && record.path.is_dir()
            // Only remove directories that still match the registered layout.
            && adapter_for(&record.adapter).is_some_and(|a| a.detect(&record.path))
        {
            fs::remove_dir_all(&record.path)
                .with_context(|| format!("failed to remove {}", record.path.display()))?;
        }
    }
    // niubash#809 F4: the removal is not done until the generated loader
    // stops sourcing the tree — dropping only the registry/spec/tree left
    // the source's active loader section in place until the NEXT sync
    // dropped it. Republish the generation now with exactly this id gone
    // (every other current section carried over; a full regeneration is
    // wrong here — it would also drop the sections of imperative,
    // spec-less installs).
    let current = crate::plugins::loader::read_loader_text().unwrap_or_default();
    let mut keep_current: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for section in super::loader::parse_sections(&current) {
        if section.id != record.id {
            keep_current.insert(section.id);
        }
    }
    let drop_silent = std::collections::BTreeSet::from([record.id.clone()]);
    if let Err(err) = super::assets::publish_loader_generation(&[], &keep_current, &drop_silent) {
        return Err(err.context(format!(
            "removed '{}' and its tree, but the generated loader could not be updated — \
             `niu plugin sync` finishes the job",
            record.id
        )));
    }
    Ok(record.path)
}

/// `niu plugin source list` rows (§11.4 state machine): a source whose
/// tree directory is gone reads "missing" (native fallback active); every
/// installed tree reads "ready" and contributes its assets.
pub fn list_sources() -> Vec<SourceStatus> {
    let mut out = Vec::new();
    for record in read_source_registry() {
        let adapter = adapter_for(&record.adapter);
        let missing = !record.path.is_dir();
        let (assets, adapter_display) = match adapter {
            Some(adapter) if !missing => (
                adapter.list_assets(&record.path),
                adapter.display_name().to_string(),
            ),
            Some(adapter) => (Vec::new(), adapter.display_name().to_string()),
            None => (Vec::new(), record.adapter.clone()),
        };
        let state = if missing {
            "missing".to_string()
        } else {
            "ready".to_string()
        };
        let mut kinds: Vec<String> = assets
            .iter()
            .map(|asset| asset.kind.as_str().to_string())
            .collect();
        kinds.dedup();
        out.push(SourceStatus {
            missing,
            state,
            asset_count: (!missing).then_some(assets.len()),
            asset_kinds: kinds,
            adapter_display,
            record,
        });
    }
    out.sort_by(|left, right| left.record.id.cmp(&right.record.id));
    out
}

/// Result row of `restore_source` / `sync_sources`.
#[derive(Debug, Clone, Serialize)]
pub struct SourceSyncOutcome {
    pub id: String,
    pub outcome: String,
    pub detail: String,
}

/// Restore a source to the exact state pinned in the registry lockfile
/// (lazy.nvim `:Lazy restore` semantics): re-fetch the recorded commit (or
/// ref) — git's own object integrity pins the fetched tree (niubash#647) —
/// and replace the tree in place.
/// Local-path origins cannot rebuild a tree; those restore attempts explain
/// and fail (reinstall from the origin instead).
pub fn restore_source(id: &str) -> anyhow::Result<SourceSyncOutcome> {
    let mut registry = read_source_registry();
    let index = registry
        .iter()
        .position(|record| record.id == id)
        .ok_or_else(|| anyhow!("unknown source '{id}'"))?;
    let record = registry[index].clone();
    if record.ref_name == LOCAL_ORIGIN_REF && record.commit_sha.is_none() {
        anyhow::bail!(
            "source '{id}' was installed from a local directory snapshot; \
             there is no upstream to restore from — reinstall it from the tree"
        );
    }
    let fetched = fetch_source_to_staging(&SourceInstallRequest {
        adapter: Some(record.adapter.clone()),
        origin: record.url.clone(),
        commit: record.commit_sha.clone(),
        ref_name: if record.commit_sha.is_some() {
            None
        } else {
            Some(record.ref_name.clone())
        },
        expected_checksum: None,
        id: None,
        entry: None,
        fetch_budget: None,
        credential_guard: false,
    })?;
    remove_tree_if_present(&record.path)
        .with_context(|| format!("failed to remove tree {}", record.path.display()))?;
    promote_staging(&fetched.staging, &record.path)?;
    registry[index].installed_at = now_timestamp();
    write_source_registry(&registry)?;
    Ok(SourceSyncOutcome {
        id: record.id.clone(),
        outcome: "restored".to_string(),
        // Honest wording: restore REBUILDS the tree from the lockfile pin —
        // it does not find a tree that "matches" in place.
        detail: format!(
            "rebuilt from the lockfile pin ({})",
            record
                .commit_sha
                .as_deref()
                .map(|sha| format!("commit {sha}"))
                .unwrap_or_else(|| record.ref_name.clone()),
        ),
    })
}

/// `niu plugin sync` (vim-plug `:PlugUpdate` semantics): update every
/// git-origin source to its recorded ref's current tip. Local snapshots are
/// reported as skipped. Returns one row per source.
/// Update every registered source to its ref's tip (the pre-14.6 meaning
/// of bare `niu plugin sync`; `niu plugin update` with no id).
/// `fetch_budget` is the caller's `--timeout` override (niubash#809 F5):
/// absent, each update gets the verb default.
pub fn sync_sources(fetch_budget: Option<Duration>) -> Vec<SourceSyncOutcome> {
    let mut out = Vec::new();
    for record in read_source_registry() {
        if record.ref_name == LOCAL_ORIGIN_REF && record.commit_sha.is_none() {
            out.push(SourceSyncOutcome {
                id: record.id.clone(),
                outcome: "skipped".to_string(),
                detail: "local snapshot — update by reinstalling from the tree".to_string(),
            });
            continue;
        }
        let ref_name = if record.ref_name == LOCAL_ORIGIN_REF {
            "HEAD".to_string()
        } else {
            record.ref_name.clone()
        };
        match update_source(
            &record.id,
            SourceInstallRequest {
                adapter: Some(record.adapter.clone()),
                origin: record.url.clone(),
                ref_name: Some(ref_name),
                fetch_budget,
                ..SourceInstallRequest::default()
            },
        ) {
            Ok(summary) => out.push(SourceSyncOutcome {
                id: record.id.clone(),
                outcome: "updated".to_string(),
                detail: format!("now at {}", summary.version),
            }),
            Err(err) => out.push(SourceSyncOutcome {
                id: record.id.clone(),
                outcome: "failed".to_string(),
                detail: err.to_string(),
            }),
        }
    }
    out
}

/// `niu plugin clean` (vim-plug `:PlugClean` semantics): remove leftover
/// `.staging-*` directories from interrupted installs, and handle orphaned
/// trees under the sources root that no registry record claims
/// (niubash#299). With `delete_orphans = false` every orphan directory is
/// only LISTED (`outcome = "orphan"`); `--orphans` is the explicit confirm
/// that deletes them. Registered sources are never touched.
pub fn clean_sources(delete_orphans: bool) -> Vec<SourceSyncOutcome> {
    let mut out = Vec::new();
    let root = sources_root();
    let registered: Vec<PathBuf> = read_source_registry()
        .into_iter()
        .map(|record| record.path.clone())
        .collect();
    let Ok(entries) = fs::read_dir(&root) else {
        return out;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let Some(name) = entry.file_name().into_string().ok() else {
            continue;
        };
        if !path.is_dir() {
            continue;
        }
        if name.starts_with(".staging-") {
            match fs::remove_dir_all(&path) {
                Ok(()) => out.push(SourceSyncOutcome {
                    id: name.clone(),
                    outcome: "removed".to_string(),
                    detail: "interrupted-install staging directory".to_string(),
                }),
                Err(err) => out.push(SourceSyncOutcome {
                    id: name.clone(),
                    outcome: "failed".to_string(),
                    detail: err.to_string(),
                }),
            }
            continue;
        }
        if registered.contains(&path) {
            continue;
        }
        // Orphan (niubash#299): ANY directory no registry record claims —
        // manager-shaped trees, wild trees, hand-copied dirs. The plain
        // clean only reports it; deletion is `--orphans`' explicit job, so
        // a directory niu never placed here is never silently destroyed.
        if delete_orphans {
            match fs::remove_dir_all(&path) {
                Ok(()) => out.push(SourceSyncOutcome {
                    id: name.clone(),
                    outcome: "removed".to_string(),
                    detail: "orphaned directory (no registry record)".to_string(),
                }),
                Err(err) => out.push(SourceSyncOutcome {
                    id: name.clone(),
                    outcome: "failed".to_string(),
                    detail: err.to_string(),
                }),
            }
        } else {
            out.push(SourceSyncOutcome {
                id: name,
                outcome: "orphan".to_string(),
                detail: "not claimed by the registry — `niu plugin clean --orphans` \
                         deletes it"
                    .to_string(),
            });
        }
    }
    out
}

/// A theme asset exposed by an installed source.
#[derive(Debug, Clone, Serialize)]
pub struct SourceThemeEntry {
    pub name: String,
    pub source_id: String,
    pub adapter_display: String,
}

/// Theme entries contributed by installed sources whose tree is present
/// (§11.3: external-first layer between user TOML themes and bundle-native
/// themes).
pub fn source_theme_entries() -> Vec<SourceThemeEntry> {
    let mut out = Vec::new();
    for status in list_sources() {
        if status.missing {
            continue;
        }
        let Some(adapter) = adapter_for(&status.record.adapter) else {
            continue;
        };
        for asset in adapter.list_assets(&status.record.path) {
            if asset.kind == SourceAssetKind::Theme {
                out.push(SourceThemeEntry {
                    name: asset.name,
                    source_id: status.record.id.clone(),
                    adapter_display: adapter.display_name().to_string(),
                });
            }
        }
    }
    out
}

/// Strip the `native:` override prefix (§11.3 rule 2): `native:<name>` skips
/// the external-source layer and reaches the built-in assets directly.
pub fn strip_native_override(name: &str) -> &str {
    name.strip_prefix("native:").unwrap_or(name)
}

#[cfg(test)]
#[path = "sources_tests.rs"]
mod tests;
