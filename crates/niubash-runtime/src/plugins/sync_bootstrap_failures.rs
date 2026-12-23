//! Legacy plugin bootstrap-failure JSON ledger and one-shot TOML migration
//! extracted from `plugins/sync.rs` (Refs #894).

use anyhow::Context;

use super::super::sources;

const BOOTSTRAP_FAILURE_SCHEMA: &str = "niubash:plugin-bootstrap-failures@1";

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct BootstrapFailure {
    /// Resolved install origin of the spec entry.
    pub(super) target: String,
    /// The entry's `ref`, when it declared one.
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub(super) ref_name: Option<String>,
}

/// The on-disk ledger document (one shape for both eras: the TOML form
/// the bridge reads and the JSON form the runtime reads/writes carry the
/// same fields — the record shape did not change, only the syntax).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct BootstrapFailureLedger {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    schema: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    failure: Vec<BootstrapFailure>,
}

pub(super) fn bootstrap_failure_path() -> std::path::PathBuf {
    sources::sources_root().join("bootstrap-failures.json")
}

/// Where the pre-1.5.0 TOML ledger lived: the sibling of
/// [`bootstrap_failure_path`] under its retired name (migrate-only).
pub(super) fn legacy_bootstrap_failure_path() -> std::path::PathBuf {
    sources::sources_root().join("bootstrap-failures.toml")
}

pub(super) fn read_bootstrap_failures() -> Vec<BootstrapFailure> {
    let Ok(text) = std::fs::read_to_string(bootstrap_failure_path()) else {
        return Vec::new();
    };
    serde_json::from_str::<BootstrapFailureLedger>(&text)
        .map(|ledger| ledger.failure)
        .unwrap_or_default()
}

/// Parse an existing JSON ledger for the migrate bridge: blank
/// (zero-byte or whitespace-only) text is an empty ledger, not a ledger
/// niu "cannot read" — the same tolerance [`read_bootstrap_failures`]
/// applies (its parse failure falls back to empty). Non-blank garbage
/// still fails here, so the bridge keeps its whole-file refusal for
/// content it genuinely cannot read.
fn parse_bootstrap_failure_ledger_json(text: &str) -> serde_json::Result<BootstrapFailureLedger> {
    if text.trim().is_empty() {
        return Ok(BootstrapFailureLedger::default());
    }
    serde_json::from_str(text)
}

pub(super) fn write_bootstrap_failures(failures: &[BootstrapFailure]) {
    let path = bootstrap_failure_path();
    let Some(parent) = path.parent() else {
        return;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let ledger = BootstrapFailureLedger {
        schema: Some(BOOTSTRAP_FAILURE_SCHEMA.to_string()),
        failure: failures.to_vec(),
    };
    let Ok(mut body) = serde_json::to_string_pretty(&ledger) else {
        return;
    };
    body.push('\n');
    let _ = std::fs::write(path, body);
}

/// Outcome of [`migrate_legacy_bootstrap_failures`]: what the one-shot
/// bridge moved.
#[derive(Debug, Clone)]
pub struct BootstrapFailureMigrationReport {
    /// The legacy ledger file, renamed aside (present iff one was
    /// converted).
    pub backup: Option<std::path::PathBuf>,
    /// Targets carried over from the legacy ledger that the JSON ledger
    /// did not already carry (merged in by (target, ref) key).
    pub carried: Vec<String>,
}

/// One-time migration from the pre-1.5.0 TOML failure ledger
/// (`bootstrap-failures.toml`) to the JSON ledger
/// (`bootstrap-failures.json`). This is the ONLY code that still reads
/// the TOML form — the runtime never does (the same one-shot pattern as
/// [`super::super::sources::migrate_legacy_source_registry`]). The legacy file
/// is renamed to `<name>.migrated-<UTC timestamp>`, never deleted. When
/// there is no legacy ledger this returns `Ok(None)`. The ledger is
/// lock-grade state (prune decisions read it), so it follows the
/// registry discipline, not the spec's named skip: a legacy ledger that
/// does not parse — or an existing JSON ledger niu cannot read —
/// refuses the conversion whole, before anything on disk changes. A
/// blank existing JSON ledger is not unreadable content: it reads as an
/// empty ledger (the runtime read's rule).
pub fn migrate_legacy_bootstrap_failures() -> anyhow::Result<Option<BootstrapFailureMigrationReport>>
{
    let legacy_path = legacy_bootstrap_failure_path();
    let text = match std::fs::read_to_string(&legacy_path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(err).with_context(|| format!("could not read {}", legacy_path.display()))
        }
    };
    let legacy_ledger: BootstrapFailureLedger = toml::from_str(&text).with_context(|| {
        format!(
            "could not parse {} — fix or remove the file by hand; \
             niu never rewrites a failure ledger it cannot read",
            legacy_path.display()
        )
    })?;
    let json_path = bootstrap_failure_path();
    let mut merged = BootstrapFailureLedger::default();
    if json_path.is_file() {
        let existing_text = std::fs::read_to_string(&json_path)?;
        merged = parse_bootstrap_failure_ledger_json(&existing_text).with_context(|| {
            format!(
                "could not parse {} — fix or remove the file by hand; \
                 niu never rewrites a failure ledger it cannot read",
                json_path.display()
            )
        })?;
    }
    let mut carried = Vec::new();
    for failure in legacy_ledger.failure {
        let key = failure_key(&failure.target, &failure.ref_name);
        if !merged
            .failure
            .iter()
            .any(|entry| failure_key(&entry.target, &entry.ref_name) == key)
        {
            carried.push(failure.target.clone());
            merged.failure.push(failure);
        }
    }
    write_bootstrap_failures(&merged.failure);
    let backup = super::super::distros::rename_legacy_file(&legacy_path)?;
    Ok(Some(BootstrapFailureMigrationReport {
        backup: Some(backup),
        carried,
    }))
}

fn failure_key(target: &str, ref_name: &Option<String>) -> (String, Option<String>) {
    (target.trim().to_string(), ref_name.clone())
}

/// True when a legacy startup attempt for this (target, ref) is memoized
/// as failed.
pub(super) fn bootstrap_failure_recorded(target: &str, ref_name: &Option<String>) -> bool {
    let key = failure_key(target, ref_name);
    read_bootstrap_failures()
        .iter()
        .any(|failure| failure_key(&failure.target, &failure.ref_name) == key)
}

/// Clear the memo for one (target, ref): the explicit retry is happening.
pub(super) fn clear_bootstrap_failure(target: &str, ref_name: &Option<String>) {
    let key = failure_key(target, ref_name);
    let mut failures = read_bootstrap_failures();
    let before = failures.len();
    failures.retain(|failure| failure_key(&failure.target, &failure.ref_name) != key);
    if failures.len() != before {
        write_bootstrap_failures(&failures);
    }
}
