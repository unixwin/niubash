// Persistent source registry (`registry.json`), corruption sidecar guard,
// and one-shot pre-1.5.0 TOML migration extracted from `plugins/sources.rs`
// (niubash#894).

use std::fs;
use std::path::PathBuf;

use anyhow::Context;
use serde::{Deserialize, Serialize};

use super::{SourceRecord, SOURCE_REGISTRY_SCHEMA};
use crate::path_utils::shell_home_dir;

/// Root directory for external plugin-manager sources: `~/.niubash/sources`.
/// `NIU_PLUGIN_SOURCES_ROOT` overrides the location (tests, portable setup).
pub fn sources_root() -> PathBuf {
    if let Some(value) = std::env::var_os("NIU_PLUGIN_SOURCES_ROOT") {
        let path = PathBuf::from(value);
        if !path.as_os_str().is_empty() {
            return path;
        }
    }
    shell_home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".niubash")
        .join("sources")
}

/// Pre-1.5.0 TOML registry name. Read exactly once, by
/// [`migrate_legacy_source_registry`]; no runtime path looks for it.
const LEGACY_SOURCE_REGISTRY: &str = "registry.toml";

pub(super) fn registry_path() -> PathBuf {
    sources_root().join("registry.json")
}

/// Where the pre-1.5.0 TOML registry lived (migrate-only).
fn legacy_registry_path() -> PathBuf {
    sources_root().join(LEGACY_SOURCE_REGISTRY)
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct SourceRegistry {
    pub(super) schema: Option<String>,
    #[serde(default)]
    pub(super) sources: Vec<SourceRecord>,
}

/// The registry file exists but does not parse (niubash#178). The raw bytes
/// carry persisted records the parse cannot see, so they are
/// never rewritten away: reads surface this state, writes refuse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryCorruption {
    /// The file's text, byte-for-byte as found on disk.
    pub raw_text: String,
    /// The JSON parse error.
    pub error: String,
}

/// Read the registry plus its corruption state, if any. A missing or
/// blank file is `(empty, None)` — only an existing, unparsable file is
/// corruption.
fn read_registry_state() -> (Vec<SourceRecord>, Option<RegistryCorruption>) {
    let Ok(text) = fs::read_to_string(registry_path()) else {
        return (Vec::new(), None);
    };
    // A blank registry is an empty registry, not corruption: the TOML
    // parser this replaced read an empty file as a valid empty registry,
    // and a zero-byte file carries no persisted records for the #178
    // consent gate to protect.
    if text.trim().is_empty() {
        return (Vec::new(), None);
    }
    match serde_json::from_str::<SourceRegistry>(&text) {
        Ok(registry) => (registry.sources, None),
        Err(err) => (
            Vec::new(),
            Some(RegistryCorruption {
                raw_text: text,
                error: err.to_string(),
            }),
        ),
    }
}

/// The corruption state of the on-disk registry, when it fails to parse.
pub fn registry_corruption() -> Option<RegistryCorruption> {
    read_registry_state().1
}

/// Sidecar holding the byte-for-byte snapshot of an unparsable registry
/// (`registry.json.corrupt`, next to the registry).
pub(crate) fn corrupt_registry_sidecar_path() -> PathBuf {
    corrupt_registry_backup_path()
}

pub(super) fn corrupt_registry_backup_path() -> PathBuf {
    registry_path().with_extension("json.corrupt")
}

/// Warn-once ledger for corrupt-registry content: one warning per distinct
/// raw file text per process, so repeated reads within one run (and the
/// write path's refusal) never spam the same diagnosis.
fn corrupt_registry_warned_keys() -> &'static std::sync::Mutex<std::collections::HashSet<u64>> {
    static KEYS: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<u64>>> =
        std::sync::OnceLock::new();
    KEYS.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
}

fn corruption_key(corruption: &RegistryCorruption) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    corruption.raw_text.hash(&mut hasher);
    hasher.finish()
}

/// Preserve unparsable registry content and warn exactly once per distinct
/// content: the raw text is snapshotted byte-for-byte to the `.corrupt`
/// sidecar (so the records inside it survive any later repair),
/// and one visible warning names the file and the sidecar. Returns true
/// when THIS call was the one that warned.
pub(super) fn preserve_and_warn_corrupt_registry(corruption: &RegistryCorruption) -> bool {
    let warned_fresh = corrupt_registry_warned_keys()
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .insert(corruption_key(corruption));
    let backup = corrupt_registry_backup_path();
    let needs_snapshot = fs::read_to_string(&backup)
        .map(|previous| previous != corruption.raw_text)
        .unwrap_or(true);
    if needs_snapshot {
        if let Some(parent) = backup.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(&backup, &corruption.raw_text);
    }
    if warned_fresh {
        let message = format!(
            "plugin source registry {} failed to parse ({}); the original file is \
             preserved byte-for-byte at {} — fix or remove the file; its records \
             are NOT loaded until then",
            registry_path().display(),
            corruption.error,
            backup.display()
        );
        log::warn!("{message}");
        eprintln!("warning: {message}");
    }
    warned_fresh
}

/// Read all registered sources. An unparsable registry yields an empty list
/// plus a one-time warning and a byte-for-byte `.corrupt` sidecar — never a
/// silent rewrite (niubash#178).
pub fn read_source_registry() -> Vec<SourceRecord> {
    let (sources, corruption) = read_registry_state();
    if let Some(corruption) = corruption {
        preserve_and_warn_corrupt_registry(&corruption);
    }
    sources
}

/// The first id carried by more than one record, if any (niubash#889).
/// Ids are the registry's primary key — `registered_by_id`, update,
/// rollback, restore and removal all address a record by id — so a
/// list with a duplicate id has records no verb can reach.
pub(super) fn duplicate_source_id(sources: &[SourceRecord]) -> Option<&str> {
    let mut seen = std::collections::HashSet::new();
    sources
        .iter()
        .map(|source| source.id.as_str())
        .find(|id| !seen.insert(*id))
}

pub(crate) fn write_source_registry(sources: &[SourceRecord]) -> anyhow::Result<()> {
    let path = registry_path();
    // niubash#178 consent gate: an unparsable registry carries persisted
    // records this process's parse cannot see. Rewriting it from
    // the parsed view would drop those records silently, so the write is
    // REFUSED until a human fixes (or explicitly removes) the file — the
    // corrupt bytes stay on disk untouched, snapshotted to the sidecar.
    if let Some(corruption) = read_registry_state().1 {
        preserve_and_warn_corrupt_registry(&corruption);
        anyhow::bail!(
            "refusing to rewrite {}: the current file fails to parse ({}) and a \
             rewrite would drop its persisted records; fix or remove the \
             file (original preserved at {}) and retry",
            path.display(),
            corruption.error,
            corrupt_registry_backup_path().display()
        );
    }
    // niubash#889 uniqueness gate: every registry write flows through
    // here, and ids are the primary key (see duplicate_source_id), so a
    // list carrying an id twice is refused at this choke point instead
    // of being persisted into a registry whose later records are
    // unreachable phantoms — `remove` deleted the first match and left
    // the rest behind, still installed on disk.
    if let Some(duplicate) = duplicate_source_id(sources) {
        anyhow::bail!(
            "refusing to write {}: duplicate source id '{duplicate}' — ids are \
             unique keys in the registry; resolve the duplicate (remove the \
             source and reinstall it) and retry",
            path.display()
        );
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut text = serde_json::to_string_pretty(&SourceRegistry {
        schema: Some(SOURCE_REGISTRY_SCHEMA.to_string()),
        sources: sources.to_vec(),
    })?;
    text.push('\n');
    // niubash#359 (design SS4.4): the registry is control-plane state, so
    // it gets the same #304 atomic swap the rc writers had - a concurrent
    // reader (the doctor, a sync in another terminal) sees the old or the
    // new full file, never a truncate window.
    crate::path_utils::write_file_atomic(&path, text.as_bytes())?;
    Ok(())
}

/// Outcome of [`migrate_legacy_source_registry`]: what the one-shot
/// bridge moved.
#[derive(Debug, Clone)]
pub struct SourceRegistryMigrationReport {
    /// The legacy registry file, renamed aside (present iff one existed).
    pub registry_backup: Option<PathBuf>,
    /// Ids of records the legacy registry carried that the JSON registry
    /// did not already have (merged in by id).
    pub sources: Vec<String>,
}

/// One-time migration from the pre-1.5.0 TOML source registry
/// (`sources/registry.toml`) to the JSON registry (`registry.json`).
/// This is the ONLY code that still reads the TOML form — the runtime
/// never does (the same one-shot pattern as `niu config migrate` on the
/// config face and `distros::migrate_legacy_distros` on the distro
/// face). The legacy file is parsed through the very same record shape
/// (serde ignores fields this build no longer models — the removed
/// #647 trust fields ride along and drop, exactly as they did when the
/// runtime still parsed the file directly). Records already in the JSON
/// registry win by `id`; legacy records it does not know are carried
/// over. The converted legacy file is renamed to
/// `<name>.migrated-<UTC timestamp>`, never deleted. When there is no
/// legacy registry this returns `Ok(None)`; a legacy registry that does
/// not parse refuses the whole migration before anything on disk
/// changes (the #178 consent posture: niu never rewrites a registry it
/// cannot read — the write below also refuses over a corrupt JSON
/// registry, leaving the legacy file in place for the retry).
pub fn migrate_legacy_source_registry() -> anyhow::Result<Option<SourceRegistryMigrationReport>> {
    let legacy_path = legacy_registry_path();
    let text = match fs::read_to_string(&legacy_path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(err).with_context(|| format!("could not read {}", legacy_path.display()))
        }
    };
    let legacy: SourceRegistry = toml::from_str(&text).with_context(|| {
        format!(
            "could not parse {} — fix or remove the file by hand; \
             niu never rewrites a registry it cannot read",
            legacy_path.display()
        )
    })?;
    let mut merged = read_source_registry();
    let mut carried = Vec::new();
    for record in legacy.sources {
        if !merged.iter().any(|existing| existing.id == record.id) {
            carried.push(record.id.clone());
            merged.push(record);
        }
    }
    write_source_registry(&merged)?;
    let backup = super::super::distros::rename_legacy_file(&legacy_path)?;
    Ok(Some(SourceRegistryMigrationReport {
        registry_backup: Some(backup),
        sources: carried,
    }))
}
