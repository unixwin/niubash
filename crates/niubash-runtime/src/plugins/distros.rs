//! Plugin collections — the LazyVim extras pattern for niu (study §8,
//! §10.2): a collection ("distro") is a *data manifest* listing recipe ids;
//! built-in collections ship in the product, imported collections come
//! from a repo or directory with the same manifest shape (LazyVim's
//! user-extras rule: anything the distro can do, a user repo can do).
//! All manifests are JSON since the 1.5.0 product-TOML deletion; the
//! pre-1.5.0 TOML data on disk is converted exactly once by
//! [`migrate_legacy_distros`] (`niu plugin migrate`) — no runtime path
//! reads TOML.
//! `apply` walks the entries through [`super::recipes::install`]
//! — sources land installed; activation stays a separate explicit verb.
//!
//! Imported collections live under `~/.niubash/distros/<name>/` with a
//! `niu-collection.json` manifest at the root; the registry
//! (`~/.niubash/distros/registry.json`) records provenance.

use std::fs;
use std::path::{Path, PathBuf};
// The import clone goes through `sources::git_clone_bounded`; `Command`
// remains a test-only tool here (seeding offline mirrors).
#[cfg(test)]
use std::process::Command;

use anyhow::{anyhow, bail, Context};
use serde::{Deserialize, Serialize};

use super::recipes::{self, RecipeInstall};

/// Schema marker for collection manifests and the distro registry.
pub const COLLECTION_SCHEMA: &str = "niubash:plugin-collection@1";
/// Manifest file name inside a collection repo/directory.
pub const COLLECTION_MANIFEST: &str = "niu-collection.json";

/// Pre-1.5.0 TOML manifest name. Read exactly once, by
/// [`migrate_legacy_distros`]; no runtime path looks for it.
const LEGACY_COLLECTION_MANIFEST: &str = "niu-collection.toml";

/// Registry file name inside the distros root.
const DISTRO_REGISTRY: &str = "registry.json";

/// Pre-1.5.0 TOML registry name (migrate-only, like the manifest).
const LEGACY_DISTRO_REGISTRY: &str = "registry.toml";

/// Built-in official collections (compiled in). Built-in and imported
/// collections share the one JSON manifest shape
/// (`COLLECTION_MANIFEST` below).
const BUILTIN_COLLECTIONS: &[(&str, &str)] = &[
    (
        "minimal",
        include_str!("../../assets/plugins/collections/minimal.json"),
    ),
    (
        "recommended",
        include_str!("../../assets/plugins/collections/recommended.json"),
    ),
    (
        "full",
        include_str!("../../assets/plugins/collections/full.json"),
    ),
];

/// One collection manifest row.
#[derive(Debug, Clone, Deserialize)]
pub struct Collection {
    #[serde(default)]
    pub schema: Option<String>,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub entry: Vec<CollectionEntry>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CollectionEntry {
    pub recipe: String,
}

/// Where a collection came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollectionOrigin {
    Builtin,
    Imported { path: PathBuf, origin: String },
}

#[derive(Debug, Clone)]
pub struct CollectionListing {
    pub collection: Collection,
    pub origin: CollectionOrigin,
}

/// The one manifest parser: built-in and imported collections alike are
/// JSON (the 1.5.0 product-TOML deletion). The pre-1.5.0 TOML form is
/// parsed only inside [`migrate_legacy_distros`].
fn parse_manifest(text: &str) -> anyhow::Result<Collection> {
    let collection: Collection =
        serde_json::from_str(text).context("parsing the collection manifest")?;
    validate_manifest(collection)
}

fn validate_manifest(collection: Collection) -> anyhow::Result<Collection> {
    if let Some(schema) = &collection.schema {
        if schema != COLLECTION_SCHEMA {
            bail!("unsupported collection schema '{schema}' (expected '{COLLECTION_SCHEMA}')");
        }
    }
    if collection.name.trim().is_empty() {
        bail!("collection manifest has no name");
    }
    Ok(collection)
}

/// Validate that every entry resolves to a known recipe (health-style:
/// name every unknown id, study §10.1).
pub fn validate_collection(collection: &Collection) -> anyhow::Result<()> {
    let unknown: Vec<&str> = collection
        .entry
        .iter()
        .map(|entry| entry.recipe.as_str())
        .filter(|recipe| recipes::recipe(recipe).is_none())
        .collect();
    if !unknown.is_empty() {
        bail!(
            "collection '{}' references unknown recipes: {}",
            collection.name,
            unknown.join(", ")
        );
    }
    Ok(())
}

/// All collections: built-ins first (stable order), then imported.
pub fn collections() -> Vec<CollectionListing> {
    let mut out = Vec::new();
    for (_, text) in BUILTIN_COLLECTIONS {
        if let Ok(collection) = parse_manifest(text) {
            out.push(CollectionListing {
                collection,
                origin: CollectionOrigin::Builtin,
            });
        }
    }
    for record in read_distro_registry() {
        let manifest = record.path.join(COLLECTION_MANIFEST);
        if let Ok(text) = fs::read_to_string(&manifest) {
            if let Ok(collection) = parse_manifest(&text) {
                out.push(CollectionListing {
                    collection,
                    origin: CollectionOrigin::Imported {
                        path: record.path.clone(),
                        origin: record.origin.clone(),
                    },
                });
            }
        }
    }
    out
}

pub fn collection(name: &str) -> Option<CollectionListing> {
    collections()
        .into_iter()
        .find(|listing| listing.collection.name == name)
}

/// Record in `~/.niubash/distros/registry.json`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DistroRecord {
    pub name: String,
    /// Where the tree was imported from (git url or local path).
    pub origin: String,
    pub path: PathBuf,
}

/// The registry file shape (`registry.json`).
#[derive(Deserialize, Serialize)]
struct DistroRegistry {
    /// Forward compatibility: unread on load (a mismatched registry
    /// degrades to "no imported collections", never a crash).
    #[serde(default)]
    schema: Option<String>,
    #[serde(default)]
    distro: Vec<DistroRecord>,
}

pub fn distros_root() -> PathBuf {
    if let Some(value) = std::env::var_os("NIU_PLUGIN_DISTROS_ROOT") {
        let path = PathBuf::from(value);
        if !path.as_os_str().is_empty() {
            return path;
        }
    }
    crate::path_utils::shell_home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".niubash")
        .join("distros")
}

fn distro_registry_path() -> PathBuf {
    distros_root().join(DISTRO_REGISTRY)
}

fn read_distro_registry() -> Vec<DistroRecord> {
    let Ok(text) = fs::read_to_string(distro_registry_path()) else {
        return Vec::new();
    };
    serde_json::from_str::<DistroRegistry>(&text)
        .map(|file| file.distro)
        .unwrap_or_default()
}

/// Import a collection from a git URL/shorthand or a local directory.
/// The tree lands under `~/.niubash/distros/<name>/`; the manifest must
/// parse and every entry must resolve. Re-importing the same origin is the
/// refresh path (the destination is replaced); a *different* origin taking
/// an imported name is refused, as is any name colliding with a built-in
/// (built-ins are listed first and would shadow the import).
/// Best-effort removal of a temporary import staging directory.
///
/// On Windows, killing a timed-out `git clone` tree (`git_clone_bounded`) can
/// leave transient file/directory handles or read-only `.git` object files
/// held briefly after process termination, causing a single `remove_dir_all`
/// to fail and strand `.staging-*` leftovers. Clear read-only attributes and
/// retry briefly so failed imports leave no staging directory behind.
fn cleanup_staging_dir(path: &Path) {
    for attempt in 0..20 {
        if !path.exists() {
            return;
        }
        if fs::remove_dir_all(path).is_ok() {
            return;
        }
        clear_readonly_recursive(path);
        if fs::remove_dir_all(path).is_ok() {
            return;
        }
        if attempt + 1 < 20 {
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }
}

fn clear_readonly_recursive(path: &Path) {
    if let Ok(meta) = fs::symlink_metadata(path) {
        let mut perms = meta.permissions();
        if perms.readonly() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                perms.set_mode(perms.mode() | 0o200);
            }
            #[cfg(not(unix))]
            {
                // On Windows, `set_readonly(false)` only clears
                // `FILE_ATTRIBUTE_READONLY`; it does not make the entry
                // world-writable as on Unix.
                #[allow(clippy::permissions_set_readonly_false)]
                perms.set_readonly(false);
            }
            let _ = fs::set_permissions(path, perms);
        }
        if meta.is_dir() {
            if let Ok(entries) = fs::read_dir(path) {
                for entry in entries.flatten() {
                    clear_readonly_recursive(&entry.path());
                }
            }
        }
    }
}

pub fn import(origin: &str) -> anyhow::Result<Collection> {
    let normalized = super::sources::normalize_origin(origin);
    let staging = distros_root().join(format!(
        ".staging-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    fs::create_dir_all(&staging)?;
    let result = (|| -> anyhow::Result<()> {
        let path = Path::new(&normalized);
        if path.is_dir() {
            copy_tree(path, &staging)?;
        } else {
            // niubash#293/#294: the import clone is bounded by the verb
            // budget (the process tree dies at the deadline) and carries
            // the proxy environment, exactly like the source-install
            // transport — a dead origin used to hang `distro import`
            // indefinitely on a bare `git clone ... .status()`.
            super::sources::git_clone_bounded(&normalized, &staging)?;
        }
        Ok(())
    })();
    if result.is_err() {
        cleanup_staging_dir(&staging);
        result?;
    }

    let text = fs::read_to_string(staging.join(COLLECTION_MANIFEST)).map_err(|err| {
        cleanup_staging_dir(&staging);
        anyhow!("no {COLLECTION_MANIFEST} at the root of '{normalized}': {err}")
    })?;
    // `inspect_err` is 1.76; the crate MSRV is 1.70 — same cleanup, no
    // new API (the staging dir must not survive a failed import).
    let collection = match parse_manifest(&text) {
        Ok(collection) => collection,
        Err(err) => {
            cleanup_staging_dir(&staging);
            return Err(err);
        }
    };
    if let Err(err) = validate_collection(&collection) {
        cleanup_staging_dir(&staging);
        return Err(err);
    }

    // Name-collision policy (health-style: name the object and the repair
    // verb, study §10.1). Built-ins win every listing lookup, so importing
    // under a built-in name would silently shadow; an imported name may
    // only be refreshed from the origin that owns it.
    for listing in collections() {
        if listing.collection.name != collection.name {
            continue;
        }
        match listing.origin {
            CollectionOrigin::Builtin => {
                cleanup_staging_dir(&staging);
                bail!(
                    "collection name '{}' collides with a built-in collection; \
                     rename it in its {COLLECTION_MANIFEST}",
                    collection.name
                );
            }
            CollectionOrigin::Imported { origin, .. } if origin != normalized => {
                cleanup_staging_dir(&staging);
                bail!(
                    "collection '{}' is already imported from '{origin}'; \
                     remove it first: niu plugin distro remove {}",
                    collection.name,
                    collection.name
                );
            }
            CollectionOrigin::Imported { .. } => {} // same origin: refresh below
        }
    }

    let dest = distros_root().join(&collection.name);
    if dest.exists() {
        fs::remove_dir_all(&dest)?;
    }
    fs::rename(&staging, &dest)?;

    let mut registry = read_distro_registry();
    registry.retain(|record| record.name != collection.name);
    registry.push(DistroRecord {
        name: collection.name.clone(),
        origin: normalized.clone(),
        path: dest.clone(),
    });
    write_distro_registry(&registry)?;
    Ok(collection)
}

fn write_distro_registry(registry: &[DistroRecord]) -> anyhow::Result<()> {
    fs::create_dir_all(distros_root())?;
    let file = DistroRegistry {
        schema: Some(COLLECTION_SCHEMA.to_string()),
        distro: registry.to_vec(),
    };
    let mut body =
        serde_json::to_string_pretty(&file).context("serializing the distro registry")?;
    body.push('\n');
    fs::write(distro_registry_path(), body)?;
    Ok(())
}

include!("distros_migrate.rs");

/// Remove an imported collection (built-ins cannot be removed).
pub fn remove(name: &str) -> anyhow::Result<()> {
    let listing = collection(name).ok_or_else(|| anyhow!("unknown collection '{name}'"))?;
    match listing.origin {
        CollectionOrigin::Builtin => bail!("'{name}' is built in and cannot be removed"),
        CollectionOrigin::Imported { path, .. } => {
            let mut registry = read_distro_registry();
            registry.retain(|record| record.name != name);
            write_distro_registry(&registry)?;
            if path.is_dir() {
                fs::remove_dir_all(&path)?;
            }
            Ok(())
        }
    }
}

/// Outcome of applying a collection: per-entry install reports (failures
/// collected, not thrown — a bad entry never kills the rest, lazy.nvim
/// `Spec:log` pattern, study §10.1) plus the undo targets.
#[derive(Debug, Clone)]
pub struct CollectionApply {
    pub name: String,
    pub reports: Vec<RecipeInstall>,
    /// Entries that failed: (recipe id, error message).
    pub failures: Vec<(String, String)>,
    /// Source ids installed by this apply (undo: `niu plugin source remove`).
    pub installed_sources: Vec<String>,
}

/// Apply a collection: walk the entries through the recipe drivers.
/// Executable-tool entries recommend package managers (download retraction
/// 2026-10-04); they install nothing and fail nothing.
pub fn apply(name: &str) -> anyhow::Result<CollectionApply> {
    let listing = collection(name).ok_or_else(|| anyhow!("unknown collection '{name}'"))?;
    validate_collection(&listing.collection)?;
    let before_sources: Vec<String> = super::sources::read_source_registry()
        .into_iter()
        .map(|record| record.id)
        .collect();

    let mut reports = Vec::new();
    let mut failures = Vec::new();
    for entry in &listing.collection.entry {
        match recipes::install(&entry.recipe) {
            Ok(report) => reports.push(report),
            Err(err) => failures.push((entry.recipe.clone(), format!("{err:#}"))),
        }
    }

    let installed_sources: Vec<String> = super::sources::read_source_registry()
        .into_iter()
        .map(|record| record.id)
        .filter(|id| !before_sources.contains(id))
        .collect();
    Ok(CollectionApply {
        name: listing.collection.name,
        reports,
        failures,
        installed_sources,
    })
}

fn copy_tree(src: &Path, dest: &Path) -> anyhow::Result<()> {
    fs::create_dir_all(dest)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let path = entry.path();
        // Guard: never recurse into the destination itself (importing a
        // directory that contains the distros root would otherwise copy
        // the staging dir into itself without bound).
        if path.starts_with(dest) {
            continue;
        }
        let target = dest.join(entry.file_name());
        if path.is_dir() {
            copy_tree(&path, &target)?;
        } else if path.is_file() {
            fs::copy(&path, &target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "distros_tests.rs"]
mod tests;
