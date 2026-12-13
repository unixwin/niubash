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

/// Outcome of [`migrate_legacy_distros`]: what the one-shot bridge moved.
#[derive(Debug, Clone)]
pub struct DistroMigrationReport {
    /// The legacy registry file, renamed aside (present iff one existed).
    pub registry_backup: Option<PathBuf>,
    /// Names of imported collections whose manifest was converted.
    pub collections: Vec<String>,
    /// Legacy manifest files renamed aside after conversion.
    pub manifest_backups: Vec<PathBuf>,
    /// Legacy manifests left in place, with the reason (never guessed at).
    pub skipped: Vec<String>,
}

/// One-time migration from the pre-1.5.0 TOML distro data: the registry
/// (`registry.toml` → `registry.json`) and every imported collection's
/// manifest (`niu-collection.toml` → `niu-collection.json`). This is the
/// ONLY code that still reads the TOML forms — the runtime never does
/// (the same one-shot pattern as `niu config migrate` on the config
/// face). Converted legacy files are renamed to
/// `<name>.migrated-<UTC timestamp>`, never deleted. When there is no
/// legacy data this returns `Ok(None)`; a legacy registry that does not
/// parse refuses the whole migration before anything on disk changes;
/// a single unconvertible manifest is skipped and named in the report
/// while the rest still migrate.
pub fn migrate_legacy_distros() -> anyhow::Result<Option<DistroMigrationReport>> {
    let root = distros_root();
    let legacy_registry_path = root.join(LEGACY_DISTRO_REGISTRY);

    // Parse the legacy registry first: a registry niu cannot read
    // refuses the whole migration with everything left untouched.
    let legacy_registry_text = match fs::read_to_string(&legacy_registry_path) {
        Ok(text) => Some(text),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => {
            return Err(err)
                .with_context(|| format!("could not read {}", legacy_registry_path.display()))
        }
    };
    let mut records: Vec<DistroRecord> = Vec::new();
    if let Some(text) = &legacy_registry_text {
        #[derive(Deserialize)]
        struct LegacyRegistry {
            #[serde(default)]
            distro: Vec<DistroRecord>,
        }
        records = toml::from_str::<LegacyRegistry>(text)
            .with_context(|| {
                format!(
                    "could not parse {} — fix or remove the file by hand; \
                     niu never rewrites a registry it cannot read",
                    legacy_registry_path.display()
                )
            })?
            .distro;
    }

    // Candidate trees: the registry's records, plus any stray imported
    // tree still carrying a legacy manifest (a tree whose record was
    // lost must not strand its manifest either).
    let mut trees: Vec<PathBuf> = records.iter().map(|record| record.path.clone()).collect();
    if let Ok(entries) = fs::read_dir(&root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir()
                && path.join(LEGACY_COLLECTION_MANIFEST).is_file()
                && !trees.contains(&path)
            {
                trees.push(path);
            }
        }
    }
    if legacy_registry_text.is_none() && trees.is_empty() {
        return Ok(None);
    }

    // Merge into the JSON registry: records already there win by name,
    // legacy records they do not know are carried over.
    if !records.is_empty() {
        let mut merged = read_distro_registry();
        for record in records {
            if !merged.iter().any(|existing| existing.name == record.name) {
                merged.push(record);
            }
        }
        write_distro_registry(&merged)?;
    }

    let mut report = DistroMigrationReport {
        registry_backup: None,
        collections: Vec::new(),
        manifest_backups: Vec::new(),
        skipped: Vec::new(),
    };
    for tree in &trees {
        let legacy_manifest = tree.join(LEGACY_COLLECTION_MANIFEST);
        let Ok(text) = fs::read_to_string(&legacy_manifest) else {
            continue;
        };
        match convert_legacy_manifest(&text) {
            Ok((name, json)) => {
                fs::write(tree.join(COLLECTION_MANIFEST), json)?;
                report
                    .manifest_backups
                    .push(rename_legacy_file(&legacy_manifest)?);
                report.collections.push(name);
            }
            Err(err) => {
                report
                    .skipped
                    .push(format!("{}: {err:#}", legacy_manifest.display()));
            }
        }
    }
    if legacy_registry_text.is_some() {
        report.registry_backup = Some(rename_legacy_file(&legacy_registry_path)?);
    }
    Ok(Some(report))
}

/// Convert one legacy TOML collection manifest to its JSON form,
/// validated through the same rules as a live manifest. The conversion
/// goes through `toml::Value` so fields this build does not model
/// survive the move untouched.
fn convert_legacy_manifest(text: &str) -> anyhow::Result<(String, String)> {
    let collection: Collection =
        toml::from_str(text).context("parsing the legacy collection manifest")?;
    let collection = validate_manifest(collection)?;
    let value: toml::Value =
        toml::from_str(text).context("parsing the legacy collection manifest")?;
    let mut json =
        serde_json::to_string_pretty(&value).context("serializing the collection manifest")?;
    json.push('\n');
    Ok((collection.name, json))
}

/// Rename a converted legacy file aside: `<name>.migrated-<UTC stamp>`
/// (the same backup shape as `config::migrate_legacy_config`). Shared by
/// the sibling one-shot migrations (`spec::migrate_legacy_spec`,
/// `sources::migrate_legacy_source_registry`) so every pre-1.5.0 TOML
/// face is set aside under the one backup shape.
pub(super) fn rename_legacy_file(path: &Path) -> anyhow::Result<PathBuf> {
    let stamp = legacy_stamp();
    let mut candidate = PathBuf::from(format!("{}.migrated-{stamp}", path.display()));
    let mut suffix = 1u32;
    while candidate.exists() {
        candidate = PathBuf::from(format!("{}.migrated-{stamp}-{suffix}", path.display()));
        suffix += 1;
    }
    fs::rename(path, &candidate).with_context(|| {
        format!(
            "could not rename {} to {}",
            path.display(),
            candidate.display()
        )
    })?;
    Ok(candidate)
}

/// UTC timestamp shaped for a filename: `YYYYMMDD-HHMMSSZ`
/// (same shape as the config migrate's stamp).
fn legacy_stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Howard Hinnant's days-from-civil inverse (proleptic Gregorian).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + i64::from(m <= 2);
    (year, m as u32, d as u32)
}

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
