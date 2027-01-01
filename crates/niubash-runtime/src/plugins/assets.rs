//! Asset-level activation for external sources — `niu plugin
//! list/enable/disable` operating on the *real* manager assets
//! (oh-my-bash themes/plugins/aliases/completions, bash-it components,
//! bash-completion as a whole, and per-file sources for wild plugins and
//! bpkg packages), each through the manager's own selection mechanism
//! (§11: preserve the native layout; owner ruling 2026-10-02: the external
//! ecosystem is the first-class content).
//!
//! Since §14.6.3 the CLI verbs are *sugar over the declarative spec*
//! (`~/.niubash/plugins.json`): `enable`/`disable` edit the spec and run
//! the reconciler (`plugins::sync`), which materializes the managed blocks
//! idempotently. The spec is the source of truth; the rc block is derived.
//!
//! Activation state lives where the manager itself looks for it:
//!
//! * oh-my-bash — a managed block in `~/.niubashrc` defining
//!   `OSH_THEME`/`plugins=(…)`/`aliases=(…)`/`completions=(…)` right before
//!   the guarded loader snippet (exactly the arrays `oh-my-bash.sh`
//!   consumes; declarative, lazy.nvim-spec-style).
//! * bash-it — `enabled/<priority>---<file>` entries in the source tree
//!   (the mechanism `scripts/reloader.bash` reads); the theme variable and
//!   the guarded loader live in the managed rc block.
//! * bash-completion — one managed loader block; activation is
//!   whole-source.
//! * wild file sources / bpkg packages — one guarded `. <path>` line per
//!   enabled file inside the managed block (§14.4: byte-faithful to
//!   manually sourcing the file under GNU bash, missing functions and
//!   all).
//!
//! Every block keeps the adapter's existence guard, so a missing tree is a
//! silent no-op at startup (iron law 2: the fallback chain never breaks).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context as _};

use super::sources::{
    adapter_for, list_sources, read_source_registry, SelectionModel, SourceAsset, SourceAssetKind,
    SourceRecord, SourceStatus,
};
use super::spec::{self, PluginSpec, SpecSource};
use crate::path_utils::shell_home_dir;

#[path = "assets_markers.rs"]
mod markers;
#[path = "assets_resolve.rs"]
mod resolve;

use markers::{begin_marker, end_marker};
pub use markers::{
    begin_marker_for, end_marker_for, is_legacy_marker_line, legacy_marker_ids,
    managed_block_spans_public, near_marker_spans_public, rc_file, stray_theme_assignment_lines,
};
pub use resolve::{claim_theme, live_managed_theme, live_selection};
use resolve::{
    current_selection, current_theme, move_theme_claim, resolve_target, upsert_spec_entry, Target,
};

/// One asset row in the overview, with its activation state.
#[derive(Debug, Clone, serde::Serialize)]
pub struct AssetRow {
    pub asset: SourceAsset,
    pub enabled: bool,
}

/// Per-source section of `niu plugin list`.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SourceReport {
    pub status: SourceStatus,
    /// Assets with activation state (empty for rows whose tree is missing).
    pub assets: Vec<AssetRow>,
    /// True when the managed rc block (or bash-it enabled/ entries) is in
    /// place, i.e. the source participates in startup.
    pub activated: bool,
}

/// Result of an enable/disable call: what happened and the exact undo.
#[derive(Debug, Clone)]
pub struct ActivationOutcome {
    pub summary: String,
    pub undo: String,
}

include!("assets_block_state.rs");
include!("assets_rc_blocks.rs");

/// Render a source's managed-theme BLOCK as a string — a pure renderer with
/// no write path. niubash#359: the setup wizard no longer embeds this in
/// the rc and verbs publish loader sections instead; the live consumers are
/// the theme previewer (it sources the rendering in a child process) and
/// the tests that seed write-era rc fixtures. Kept pub: the preview must
/// render byte-identically to what a write-era rc carried.
pub fn build_theme_block(source_id: &str, theme: &str) -> Option<String> {
    let record = read_source_registry()
        .into_iter()
        .find(|record| record.id == source_id)?;
    let adapter = adapter_for(&record.adapter)?;
    let model = adapter.selection_model();
    let state = BlockState {
        theme: Some(theme.to_string()),
        arrays: BTreeSet::new(),
        array_items: Vec::new(),
        files: Vec::new(),
    };
    Some(render_block(&record, &model, &state))
}

// ── bash-it enabled/ directory (tree-side state) ─────────────────────────────

const BASH_IT_LOAD_PRIORITY_SEPARATOR: &str = "---";
const DEFAULT_LOAD_PRIORITY: u32 = 500;

/// Load priority declared by a bash-it component header
/// (`# BASH_IT_LOAD_PRIORITY: 350`), defaulting to bash-it's own 500.
fn load_priority(file: &Path) -> u32 {
    fs::read_to_string(file)
        .ok()
        .and_then(|text| {
            text.lines().find_map(|line| {
                let rest = line.trim().strip_prefix("# BASH_IT_LOAD_PRIORITY:")?;
                rest.trim().parse::<u32>().ok()
            })
        })
        .unwrap_or(DEFAULT_LOAD_PRIORITY)
}

fn enabled_entries(record: &SourceRecord, asset: &SourceAsset) -> Vec<PathBuf> {
    let enabled_dir = record.path.join("enabled");
    let file_name = asset
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let suffix = format!("{BASH_IT_LOAD_PRIORITY_SEPARATOR}{file_name}");
    let Ok(entries) = fs::read_dir(&enabled_dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(&suffix))
        })
        .collect()
}

fn tree_enable(record: &SourceRecord, asset: &SourceAsset) -> anyhow::Result<()> {
    let enabled_dir = record.path.join("enabled");
    fs::create_dir_all(&enabled_dir)?;
    if !enabled_entries(record, asset).is_empty() {
        return Ok(()); // already enabled
    }
    let file_name = asset
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| anyhow!("asset path has no file name"))?;
    let target = enabled_dir.join(format!(
        "{}{}{}",
        load_priority(&asset.path),
        BASH_IT_LOAD_PRIORITY_SEPARATOR,
        file_name
    ));
    // Copy (not symlink): Windows symlinks need privileges, and the
    // reloader only globs `enabled/*.bash` either way.
    fs::copy(&asset.path, &target)
        .with_context(|| format!("failed to enable {}", asset.path.display()))?;
    Ok(())
}

fn tree_disable(record: &SourceRecord, asset: &SourceAsset) -> anyhow::Result<()> {
    for entry in enabled_entries(record, asset) {
        fs::remove_file(&entry)
            .with_context(|| format!("failed to disable {}", entry.display()))?;
    }
    Ok(())
}

/// Deactivate a source's TREE-side activation (bash-it `enabled/` entries)
/// without touching the rest of the tree — and without touching the user
/// rc (niubash#359: the loader generation drops the section instead; the
/// sync caller omits the id from the computed set). Used when the spec
/// stops declaring a source it owned (§14.6.3: spec is the truth; the tree
/// itself is only ever removed by `niu plugin source remove`). Errors
/// surface: a disable that could not do its tree half must not print
/// success (wt83 #175).
pub fn deactivate_tree(record: &SourceRecord) -> anyhow::Result<()> {
    if let Some(adapter) = adapter_for(&record.adapter) {
        if let SelectionModel::EnabledDir { .. } = adapter.selection_model() {
            for asset in adapter.list_assets(&record.path) {
                tree_disable(record, &asset)?;
            }
        }
    }
    Ok(())
}

/// Fully deactivate a source: the managed rc block goes (ALL matching
/// blocks — wt83 #175) and the `enabled/` tree entries go too.
///
/// niubash#359: RETIRED from every verb path — the rc half violated the
/// zero-write contract. Kept unwired in the rollback zone (design §4.3);
/// the live path is [`deactivate_tree`] + loader generation omission.
/// Private on purpose: a pub re-export was a compile-passing path from any
/// module straight into `remove_managed_block` (CR F1 mutation). Restoring
/// `pub` is part of the rollback itself.
#[allow(dead_code)]
fn deactivate_block(record: &SourceRecord) -> anyhow::Result<()> {
    remove_managed_block(&begin_marker(&record.id), &end_marker(&record.id))?;
    deactivate_tree(record)
}

// ── Overview ─────────────────────────────────────────────────────────────────

/// Compute `niu plugin list` rows: every registered source with its assets
/// and activation state (sources whose tree is missing list with state
/// only).
pub fn asset_overview() -> Vec<SourceReport> {
    let mut out = Vec::new();
    for status in list_sources() {
        let Some(adapter) = adapter_for(&status.record.adapter) else {
            out.push(SourceReport {
                status,
                assets: Vec::new(),
                activated: false,
            });
            continue;
        };
        if status.missing {
            out.push(SourceReport {
                status,
                assets: Vec::new(),
                activated: false,
            });
            continue;
        }
        let record = &status.record;
        let model = adapter.selection_model();
        let bodies = live_block_bodies(&record.id);
        let state = merged_block_state(&bodies, &model, &record.id);
        let assets = adapter
            .list_assets(&record.path)
            .into_iter()
            .map(|asset| AssetRow {
                enabled: asset_enabled(&model, record, &state, &asset),
                asset,
            })
            .collect();
        out.push(SourceReport {
            status,
            assets,
            activated: !bodies.is_empty(),
        });
    }
    out
}

fn asset_enabled(
    model: &SelectionModel,
    record: &SourceRecord,
    state: &BlockState,
    asset: &SourceAsset,
) -> bool {
    match (model, asset.kind) {
        (SelectionModel::WholeSource, _) => false, // informational; whole-source activation
        (SelectionModel::DirectFiles, _) => state.files.iter().any(|f| f == &asset.name),
        (_, SourceAssetKind::Theme) => state.theme.as_deref() == Some(asset.name.as_str()),
        (SelectionModel::EnabledDir { .. }, _) => !enabled_entries(record, asset).is_empty(),
        (SelectionModel::LoaderArrays { arrays, .. }, kind) => {
            arrays.iter().any(|(var, array_kind)| {
                *array_kind == kind
                    && state
                        .array_items
                        .iter()
                        .find(|(existing, _)| existing == var)
                        .is_some_and(|(_, items)| items.iter().any(|item| item == &asset.name))
            })
        }
    }
}

/// `niu plugin enable <target>` — spec sugar (§14.6.3): declare the source
/// and/or asset in `~/.niubash/plugins.json`, then sync, which materializes
/// the manager's own selection mechanism (rc arrays, enabled/ entries, or
/// guarded per-file source lines).
pub fn enable(name: &str) -> anyhow::Result<ActivationOutcome> {
    let target = resolve_target(name)?;
    let mut spec = spec::load_spec()?.unwrap_or_default();
    let (record, summary) = match target {
        Target::Source(record) => {
            let adapter = adapter_for(&record.adapter)
                .ok_or_else(|| anyhow!("unknown adapter '{}'", record.adapter))?;
            let model = adapter.selection_model();
            if let SelectionModel::DirectFiles = model {
                // Honest presentation (§14.6.1): no guessed "unique entry"
                // for wild file sources — list the candidates.
                let candidates: Vec<String> = adapter
                    .list_assets(&record.path)
                    .into_iter()
                    .map(|a| a.name)
                    .collect();
                bail!(
                    "source '{}' sources files individually — no guessed entry; pick one (`niu plugin list`): {}",
                    record.id,
                    candidates.join(", ")
                );
            }
            let entry = upsert_spec_entry(&mut spec, &record);
            if !matches!(model, SelectionModel::WholeSource) {
                // Adopt the live selection so the spec describes reality.
                let selection = current_selection(&record, &model);
                for item in selection {
                    if !entry.enable.contains(&item) {
                        entry.enable.push(item);
                    }
                }
                if entry.theme.is_none() {
                    entry.theme = current_theme(&record, &model);
                }
            }
            (
                record.clone(),
                format!(
                    "source '{}' declared in the spec and activated through its own loader",
                    record.id
                ),
            )
        }
        Target::Asset { record, asset } => {
            let adapter = adapter_for(&record.adapter)
                .ok_or_else(|| anyhow!("unknown adapter '{}'", record.adapter))?;
            let model = adapter.selection_model();
            if let SelectionModel::WholeSource = model {
                bail!(
                    "'{}' activates as a whole source; run `niu plugin enable {}` instead",
                    record.id,
                    record.id
                );
            }
            let entry = upsert_spec_entry(&mut spec, &record);
            let theme_pick = if asset.kind == SourceAssetKind::Theme {
                Some(asset.name.clone())
            } else {
                if !entry.enable.contains(&asset.name) {
                    entry.enable.push(asset.name.clone());
                }
                None
            };
            let summary = if let Some(theme) = &theme_pick {
                format!(
                    "theme '{}' ({}) declared in the spec; synced to the manager's theme variable",
                    theme, record.id
                )
            } else {
                format!(
                    "'{}' ({}) declared in the spec; synced through the manager's own selection",
                    asset.name, record.id
                )
            };
            // The pick MOVES the claim (niubash#168): the previous owner's
            // entry loses it, so no later sync re-materializes the old
            // framework's theme block over this choice.
            if let Some(theme) = &theme_pick {
                move_theme_claim(&mut spec, &record.id, theme)?;
            }
            (record.clone(), summary)
        }
    };
    spec::save_spec(&spec)?;
    let report = super::sync::sync_spec(super::sync::SyncOptions::default())?;
    // The loader generation is the visible half of enable: a failed row
    // for this source must fail the verb — printing success while the
    // generation was never published is the fake success wt83 #175
    // records. (The user rc is never written, niubash#359: when the rc
    // still carries the legacy managed block, the CLI prints the
    // migrate-rc note so the transition state is visible.)
    let summary = finish_activation_summary(&record.id, summary, &report)?;
    Ok(ActivationOutcome {
        summary,
        undo: format!("niu plugin disable {name}"),
    })
}

/// Fold the reconciler's rows for `record_id` into an activation outcome:
/// a failed row turns into an error (the verb exits nonzero with the
/// reason); a merged row (duplicate managed blocks collapsed) is appended
/// to the summary text. Returns the (possibly annotated) summary.
fn finish_activation_summary(
    record_id: &str,
    summary: String,
    report: &super::sync::SyncReport,
) -> anyhow::Result<String> {
    let mut summary = summary;
    for row in &report.rows {
        if row.id != record_id {
            continue;
        }
        if row.action == "failed" {
            bail!("rc update for '{record_id}' failed: {}", row.detail);
        }
        if row.action == "merged" {
            summary.push_str(&format!("; {}", row.detail));
        }
    }
    Ok(summary)
}

/// `niu plugin disable <target>` — spec sugar: drop the asset (or the whole
/// declaration) from the spec and sync; the managed rc block follows.
pub fn disable(name: &str) -> anyhow::Result<ActivationOutcome> {
    let target = resolve_target(name)?;
    let mut spec = spec::load_spec()?.unwrap_or_default();
    let (record, removed_entry, summary) = match target {
        Target::Source(record) => {
            let index = spec.entry_index_for_id(&record.id);
            (
                record.clone(),
                index.is_some(),
                format!(
                    "source '{}' deactivated — spec entry removed, loader section dropped \
                     (tree kept; delete fully with `niu plugin source remove {}`)",
                    record.id, record.id
                ),
            )
        }
        Target::Asset { record, asset } => {
            // Edit (or create) the entry so the spec describes the new
            // state. Adopting the live selection first keeps everything the
            // user already had; a theme disable pins `"theme": ""` — the
            // explicit "no theme" marker (absent would mean "unmanaged").
            let entry = upsert_spec_entry(&mut spec, &record);
            if asset.kind == SourceAssetKind::Theme {
                entry.theme = Some(String::new());
            } else {
                let model = adapter_for(&record.adapter)
                    .ok_or_else(|| anyhow!("unknown adapter '{}'", record.adapter))?
                    .selection_model();
                for item in current_selection(&record, &model) {
                    if !entry.enable.contains(&item) {
                        entry.enable.push(item);
                    }
                }
                entry.enable.retain(|item| item != &asset.name);
            }
            (
                record.clone(),
                false,
                format!(
                    "'{}' ({}) removed from the spec and the selection",
                    asset.name, record.id
                ),
            )
        }
    };
    if let Some(index) = spec.entry_index_for_id(&record.id) {
        if removed_entry {
            spec.sources.remove(index);
        }
    }
    spec::save_spec(&spec)?;
    let report = super::sync::sync_spec(super::sync::SyncOptions::default())?;
    // Same honesty contract as enable (wt83 #175): a disable whose
    // generation publish failed must fail loudly, not print "loader
    // section dropped" over a section that still loads at every startup.
    let summary = finish_activation_summary(&record.id, summary, &report)?;
    Ok(ActivationOutcome {
        summary,
        undo: format!("niu plugin enable {name}"),
    })
}

// ── Spec materialization (compute + loader generation publish) ───────────────

include!("assets_generation.rs");

/// Filter a name list against the known asset names; returns (known, unknown).
fn filter_known(names: &[String], known: &[&str]) -> (Vec<String>, Vec<String>) {
    let mut kept = Vec::new();
    let mut unknown = Vec::new();
    for name in names {
        if known.contains(&name.as_str()) {
            kept.push(name.clone());
        } else {
            unknown.push(name.clone());
        }
    }
    (kept, unknown)
}

/// `source − remove`, keeping source order.
fn diff_keep_order(source: &[String], remove: &[String]) -> Vec<String> {
    source
        .iter()
        .filter(|item| !remove.contains(item))
        .cloned()
        .collect()
}

fn detail_with_unknown(detail: String, unknown: &[String]) -> String {
    if unknown.is_empty() {
        detail
    } else {
        format!(
            "{detail}; unknown spec asset(s) skipped: {}",
            unknown.join(", ")
        )
    }
}

// ── Retired rc writers (code-level rollback zone, design §4.3) ───────────────
//
// niubash#359 case A retired every verb's right to rewrite the user rc.
// The functions below are the retired managed-block write machinery:
// UNWIRED (no verb path reaches them — gate case 359.12's structure
// ratchet pins that) but kept so a code-level rollback is a small diff:
// restore the call sites and the managed-block behavior returns. They
// must never be called from a verb; new code touches the generated
// loader (`plugins::loader`) instead.

/// Write (or drop) the managed block for a state; reports what happened.
/// `active` says whether anything is activated at all (selection non-empty
/// or a theme set) — a loader-only block still counts as active for
/// models whose selection lives outside the rc (bash-it enabled/ entries).
#[allow(dead_code)]
fn apply_block(
    record: &SourceRecord,
    model: &SelectionModel,
    state: &BlockState,
    active: bool,
) -> anyhow::Result<(String, String)> {
    if !active {
        let removed = remove_managed_block(&begin_marker(&record.id), &end_marker(&record.id))?;
        return Ok((
            if removed > 0 {
                "deactivated"
            } else {
                "unchanged"
            }
            .to_string(),
            "nothing enabled — managed block dropped".to_string(),
        ));
    }
    let rendered = render_block(record, model, state);
    write_block_report(
        record,
        &rendered,
        "selection materialized into the managed rc block",
    )
}

/// The shared write path behind materialization: replace the id's managed
/// block(s) with the canonical rendering unless the single existing block
/// is already byte-identical. Duplicate pairs are always collapsed and
/// reported as a `merged` row — byte-stability of the FIRST block must not
/// let sync call a duplicated-block rc "in sync" (wt83 #175). The
/// byte-identical fast path also falls through when the rc still carries
/// moved-out guard debris (niubash#324): the block is in sync but the file
/// around it is not, and the rewrite normalizes it.
#[allow(dead_code)]
fn write_block_report(
    record: &SourceRecord,
    rendered: &str,
    detail: &str,
) -> anyhow::Result<(String, String)> {
    let pair_count = managed_block_pair_count(&record.id)?;
    let unchanged = pair_count == 1
        && managed_block_text(&record.id).as_deref() == Some(rendered.to_string()).as_deref()
        && !rc_has_migrated_debris();
    if unchanged {
        return Ok(("unchanged".to_string(), detail.to_string()));
    }
    let (_, consumed) =
        write_managed_block(&begin_marker(&record.id), &end_marker(&record.id), rendered)?;
    if consumed > 1 {
        return Ok((
            "merged".to_string(),
            format!("collapsed {consumed} duplicate managed blocks into one canonical block"),
        ));
    }
    Ok(("activated".to_string(), detail.to_string()))
}

#[cfg(test)]
#[path = "assets_tests.rs"]
mod tests;
