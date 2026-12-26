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

/// Marker pair wrapping one managed block in `~/.niubashrc`. Managed lines
/// are rewritten by niu; everything outside the markers is the user's.
/// Source blocks and tool PATH blocks each carry their own marker kind —
/// `niu source` vs `niu tool` — so a tool id can never collide with a
/// source id's block and every managed block is surgically removable.
///
/// niubash#359: no verb WRITES these markers anymore (the generated
/// loader replaced the managed block), but the recognition stays: the
/// startup double-execution guard scans the user rc for them read-only,
/// `niu plugin migrate-rc` reports them, and the doctor names them.
fn begin_marker(id: &str) -> String {
    format!("# >>> niu source {id} (managed by `niu plugin enable/disable`) >>>")
}

fn end_marker(id: &str) -> String {
    format!("# <<< niu source {id} <<<")
}

/// Read-only recognition primitives for the migrate-rc/doctor surfaces
/// (`plugins::loader` scans the user rc with these). They expose what the
/// private spellings above render, with no write path anywhere.
pub fn begin_marker_for(id: &str) -> String {
    begin_marker(id)
}

pub fn end_marker_for(id: &str) -> String {
    end_marker(id)
}

/// True when the line is marker-shaped for `id`: an exact managed marker
/// or the near (hand-edited) decoration — anything bash would recognize
/// as this product's block vocabulary. Read-only classification.
pub fn is_legacy_marker_line(line: &str, id: &str) -> bool {
    let begin = begin_marker(id);
    let end = end_marker(id);
    line.trim() == begin || line.trim() == end
}

/// The distinct source ids whose marker-shaped lines the rc carries, in
/// first-appearance order.
pub fn legacy_marker_ids(lines: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in lines {
        if let Some(id) = marker_id(line) {
            if !out.iter().any(|existing| existing == id) {
                out.push(id.to_string());
            }
        }
    }
    out
}

/// Inclusive (start, stop) spans of exact marker pairs — the read-only
/// recognition primitive [`managed_block_spans`] exposes for the
/// migrate-rc/doctor surfaces.
pub fn managed_block_spans_public(
    lines: &[String],
    begin: &str,
    end: &str,
) -> anyhow::Result<Vec<(usize, usize)>> {
    managed_block_spans(lines, begin, end)
}

/// The same for near-marker (hand-edited) pairs.
pub fn near_marker_spans_public(
    lines: &[String],
    id: &str,
    begin: &str,
    end: &str,
) -> anyhow::Result<Vec<(usize, usize)>> {
    near_marker_spans(lines, id, begin, end)
}

/// The primary interactive rc file asset activation edits.
pub fn rc_file() -> PathBuf {
    shell_home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".niubashrc")
}

/// Theme assignments (`OSH_THEME=`/`BASH_IT_THEME=`, with or without
/// `export`) hand-written OUTSIDE any managed block (niubash#196). The
/// supported channel is the `theme` field of a `sources` entry in
/// `~/.niubash/plugins.json`; a hand-written rc line is rewritten away
/// when the managed block materializes, so callers can warn about it.
pub fn stray_theme_assignment_lines() -> Vec<String> {
    const THEME_VARS: [&str; 2] = ["OSH_THEME", "BASH_IT_THEME"];
    let Ok(text) = fs::read_to_string(rc_file()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut in_managed = false;
    for raw in text.lines() {
        let trimmed = raw.trim_start();
        if trimmed.starts_with("# >>> niu source ") {
            in_managed = true;
            continue;
        }
        if trimmed.starts_with("# <<< niu source ") {
            in_managed = false;
            continue;
        }
        if in_managed {
            continue;
        }
        let bare = trimmed.strip_prefix("export ").unwrap_or(trimmed);
        if THEME_VARS
            .iter()
            .any(|var| bare.starts_with(var) && bare.as_bytes().get(var.len()) == Some(&b'='))
        {
            out.push(trimmed.to_string());
        }
    }
    out
}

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

// ── Enable / disable (spec sugar; §14.6.3) ───────────────────────────────────

/// Resolve an enable/disable target: a source id (`oh-my-bash`), a
/// qualified asset (`oh-my-bash/git`), or a bare asset name that must be
/// unambiguous across installed sources.
enum Target {
    Source(SourceRecord),
    Asset {
        record: SourceRecord,
        asset: SourceAsset,
    },
}

fn resolve_target(name: &str) -> anyhow::Result<Target> {
    let records = read_source_registry();
    // Qualified form: <source-id>/<asset-name>. Asset names of file sources
    // are tree-relative paths, so only the FIRST '/' splits the pair.
    if let Some((source_id, asset_name)) = name.split_once('/') {
        if let Some(record) = records.iter().find(|record| record.id == source_id) {
            if let Some(asset) = find_asset(record, asset_name) {
                let target = Target::Asset {
                    record: record.clone(),
                    asset,
                };
                return check_gate(target, record);
            }
        }
    }
    // Source id.
    if let Some(record) = records.iter().find(|record| record.id == name) {
        return check_gate(Target::Source(record.clone()), record);
    }
    // Bare asset name across installed sources whose tree is present.
    let mut matches = Vec::new();
    for record in &records {
        if let Some(asset) = find_asset(record, name) {
            matches.push((record.clone(), asset));
        }
    }
    match matches.len() {
        0 => {
            let installed: Vec<String> = records.iter().map(|r| r.id.clone()).collect();
            bail!(
                "no source or asset named '{name}'; installed sources: {}",
                if installed.is_empty() {
                    "(none — start with `niu plugin discover`)".to_string()
                } else {
                    installed.join(", ")
                }
            )
        }
        1 => check_gate(
            Target::Asset {
                record: matches[0].0.clone(),
                asset: matches[0].1.clone(),
            },
            &matches[0].0,
        ),
        _ => {
            // A bare name shipping from several installed sources is
            // ambiguous — UNLESS the spec's own theme claim names exactly
            // one of the matches. The wizard's finish screen and the setup
            // journal print the bare name in the undo receipt
            // (`niu plugin disable powerline-multiline`), so the undo
            // contract needs the ACTIVE theme's owning source to win the
            // resolution instead of a refusal
            // (wt80-undo-receipt-ambiguous-theme, release run 38404767765
            // P4-S3): the ambiguity exists precisely because that claim's
            // pick installed the same name from two frameworks (niu#168's
            // same-name family). The claim is recorded intent, not a
            // guess; with no claim, or a claim matching several
            // candidates, the honest ambiguity error stands.
            if let Ok(Some(spec)) = spec::load_spec() {
                let claims: Vec<(&str, &str)> = spec
                    .sources
                    .iter()
                    .filter_map(|entry| {
                        let id = entry.id.as_deref()?;
                        let theme = entry.theme.as_deref()?;
                        if theme.is_empty() {
                            None
                        } else {
                            Some((id, theme))
                        }
                    })
                    .collect();
                let owned: Vec<&(SourceRecord, SourceAsset)> = matches
                    .iter()
                    .filter(|(record, asset)| {
                        asset.kind == SourceAssetKind::Theme
                            && claims
                                .iter()
                                .any(|(id, theme)| *id == record.id && *theme == asset.name)
                    })
                    .collect();
                if owned.len() == 1 {
                    let (record, asset) = owned[0];
                    return check_gate(
                        Target::Asset {
                            record: record.clone(),
                            asset: asset.clone(),
                        },
                        record,
                    );
                }
            }
            let options: Vec<String> = matches
                .iter()
                .map(|(record, asset)| format!("{}/{}", record.id, asset.name))
                .collect();
            bail!(
                "'{name}' exists in multiple sources — pick one: {}",
                options.join(", ")
            )
        }
    }
}

fn find_asset(record: &SourceRecord, name: &str) -> Option<SourceAsset> {
    let adapter = adapter_for(&record.adapter)?;
    adapter
        .list_assets(&record.path)
        .into_iter()
        .find(|asset| asset.name == name)
}

/// Activation requires the tree to be there: a source whose directory is
/// gone contributes nothing until restored (§11.4).
fn check_gate(target: Target, record: &SourceRecord) -> anyhow::Result<Target> {
    if !record.path.is_dir() {
        bail!(
            "source '{}' cannot activate (tree missing); restore it first: `niu plugin restore {}`",
            record.id,
            record.id
        );
    }
    Ok(target)
}

/// The spec target a record is declared by (its recorded origin).
fn spec_target_for_record(record: &SourceRecord) -> String {
    record.url.clone()
}

/// Find or create the spec entry owning a record (matched by explicit id,
/// catalog id, or recorded origin).
fn upsert_spec_entry<'a>(spec: &'a mut PluginSpec, record: &SourceRecord) -> &'a mut SpecSource {
    let id = record.id.clone();
    if let Some(index) = spec.entry_index_for_id(&id) {
        return &mut spec.sources[index];
    }
    if let Some(index) = spec
        .sources
        .iter()
        .position(|source| source.target == record.url)
    {
        // Bind the derived id explicitly so future syncs match directly.
        spec.sources[index].id = Some(id);
        return &mut spec.sources[index];
    }
    spec.sources.push(SpecSource {
        target: spec_target_for_record(record),
        id: Some(id),
        kind: None,
        ref_name: None,
        theme: None,
        enable: Vec::new(),
    });
    let last = spec.sources.len() - 1;
    &mut spec.sources[last]
}

/// Names currently enabled for a record (its live selection: rc block
/// arrays / files, or bash-it enabled/ entries), used when adopting an
/// existing imperative install into the spec.
fn current_selection(record: &SourceRecord, model: &SelectionModel) -> Vec<String> {
    let Some(adapter) = adapter_for(&record.adapter) else {
        return Vec::new();
    };
    match model {
        SelectionModel::WholeSource => Vec::new(),
        SelectionModel::EnabledDir { .. } => adapter
            .list_assets(&record.path)
            .into_iter()
            .filter(|asset| !enabled_entries(record, asset).is_empty())
            .map(|asset| asset.name)
            .collect(),
        SelectionModel::LoaderArrays { .. } | SelectionModel::DirectFiles => {
            let state = managed_state(&record.id, model, &record.id);
            let mut names: Vec<String> = state
                .array_items
                .iter()
                .flat_map(|(_, items)| items.iter().cloned())
                .collect();
            names.extend(state.files);
            names
        }
    }
}

fn current_theme(record: &SourceRecord, model: &SelectionModel) -> Option<String> {
    managed_state(&record.id, model, &record.id)
        .theme
        .filter(|theme| !theme.is_empty())
}

/// The theme the source's managed rc block currently carries — the rc's
/// live state (None = no block, or no theme line). This is what the
/// theme-claim reconciliation (niubash#168) treats as the user's latest
/// expressed choice when the spec disagrees about theme ownership.
pub fn live_managed_theme(record: &SourceRecord) -> Option<String> {
    let adapter = adapter_for(&record.adapter)?;
    let model = adapter.selection_model();
    current_theme(record, &model).filter(|theme| !theme.is_empty())
}

/// The user's latest theme pick — a wizard/gallery pick or
/// `niu plugin enable <theme>` — recorded in the spec so the rc block and
/// the spec entry cannot disagree (niubash#168).
///
/// The pick claims `theme` for `source_id`'s entry (with its id pin, so an
/// ambiguous name is owned unambiguously) and MOVES the claim away from
/// every other entry: any other non-empty theme claim is cleared, and a
/// claimant left with no selection at all (it declared the theme and
/// nothing else) has its declaration removed — the next sync then drops
/// that source's activation block, so the losing framework never loads on
/// top of the picked theme. The prior shape (rc written, spec untouched)
/// let every sync re-materialize the stale claim and revert the pick.
pub fn claim_theme(source_id: &str, theme: &str) -> anyhow::Result<()> {
    if theme.is_empty() {
        bail!("an empty theme name cannot be claimed; use `niu plugin disable <theme>`");
    }
    let mut spec = spec::load_spec()?.unwrap_or_default();
    move_theme_claim(&mut spec, source_id, theme)?;
    spec::save_spec(&spec)?;
    Ok(())
}

/// The claim move itself, on an already-loaded spec: the shared half of
/// [`claim_theme`] and the theme branch of [`enable`].
fn move_theme_claim(spec: &mut PluginSpec, source_id: &str, theme: &str) -> anyhow::Result<()> {
    let record = read_source_registry()
        .into_iter()
        .find(|record| record.id == source_id)
        .ok_or_else(|| anyhow!("source '{source_id}' is not installed"))?;
    {
        let entry = upsert_spec_entry(spec, &record);
        entry.theme = Some(theme.to_string());
    }
    let picked_index = spec
        .entry_index_for_id(&record.id)
        .ok_or_else(|| anyhow!("spec entry for '{source_id}' vanished while claiming"))?;
    let mut dropped: Vec<usize> = Vec::new();
    for (index, other) in spec.sources.iter_mut().enumerate() {
        if index == picked_index {
            continue;
        }
        let was_claimed = other
            .theme
            .as_deref()
            .is_some_and(|existing| !existing.is_empty());
        if !was_claimed {
            continue;
        }
        other.theme = Some(String::new());
        // A claimant that declared the theme and nothing else existed only
        // to carry the claim that just moved: remove the declaration so its
        // activation follows (the sync's undeclared pass drops the block
        // and says so). Entries with their own selection stay declared —
        // only their theme line goes.
        if other.enable.is_empty() {
            dropped.push(index);
        }
    }
    for index in dropped.into_iter().rev() {
        spec.sources.remove(index);
    }
    Ok(())
}

/// The live activation snapshot of a record — (enabled asset names, active
/// theme) as the manager's own selection mechanism currently has it. This
/// is what spec adoption (`niu plugin sync --adopt`, the wizard's
/// collection apply, `niu plugin enable <source>`) snapshots into a spec
/// entry so the adopted spec round-trips: a plain sync afterwards
/// re-materializes exactly this state (byte-stable rc block, unchanged
/// registry `spec_enabled`/`spec_theme`).
pub fn live_selection(record: &SourceRecord) -> (Vec<String>, Option<String>) {
    let Some(adapter) = adapter_for(&record.adapter) else {
        return (Vec::new(), None);
    };
    let model = adapter.selection_model();
    (
        current_selection(record, &model),
        current_theme(record, &model).filter(|theme| !theme.is_empty()),
    )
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

/// What one spec computation pass decided for a source — WITHOUT touching
/// the user rc (niubash#359: the rc is never written; the decision lands
/// in the generated loader through [`publish_loader_generation`]).
#[derive(Debug, Clone)]
pub struct ComputedSelection {
    /// The source's rendered section body (theme/arrays/files + loader
    /// snippet) when it participates in the generation;
    /// `None` = the generation drops the section (nothing enabled).
    pub section: Option<String>,
    pub detail: String,
    /// New `spec_enabled` to persist (None = leave as-is).
    pub spec_enabled: Option<Vec<String>>,
    /// New `spec_theme` to persist.
    pub spec_theme: Option<String>,
    /// The record's adapter is unknown — the row reports `unsupported`
    /// (nothing can be computed, the section is dropped, never silently).
    pub unsupported: bool,
}

/// One row of a loader generation publish: the same action vocabulary the
/// rc materialization used (activated | unchanged | deactivated), derived
/// by diffing the desired sections against the current generation.
#[derive(Debug, Clone)]
pub struct GenerationRow {
    pub id: String,
    pub action: String,
    pub detail: String,
}

/// Compute one spec entry's selection against an installed record whose
/// tree is present (§14.6.3 merge semantics): the spec's selection plus any
/// hand-added entries wins; entries the spec dropped (in `prev` but not
/// `next`) are removed; a hand-set theme survives a spec that does not
/// declare one.
///
/// `theme_claimed_elsewhere` is the niubash#168 floor-yield input: true
/// when another spec entry claims a (non-empty) theme. A source with no
/// selection of its own then does NOT (re)create its loader-only floor
/// section — the framework would load on top of the claimed theme. A
/// section that already exists is left byte-stable (never silently
/// flipped); removal is an explicit verb or a reconciled claim move.
///
/// Side effects are confined to the control plane and the source's own
/// tree (bash-it `enabled/` entries): the user rc is never touched
/// (niubash#359).
pub fn compute_spec_selection(
    record: &SourceRecord,
    entry: &SpecSource,
    theme_claimed_elsewhere: bool,
) -> anyhow::Result<ComputedSelection> {
    let Some(adapter) = adapter_for(&record.adapter) else {
        return Ok(ComputedSelection {
            section: None,
            detail: format!("unknown adapter '{}'", record.adapter),
            spec_enabled: None,
            spec_theme: None,
            unsupported: true,
        });
    };
    let model = adapter.selection_model();
    let computed = match model {
        SelectionModel::WholeSource => {
            // Declared = active; the guarded loader section is the unit.
            ComputedSelection {
                section: Some(render_block_body(record, &model, &BlockState::default())),
                detail: "whole-source guarded loader".to_string(),
                spec_enabled: Some(Vec::new()),
                spec_theme: None,
                unsupported: false,
            }
        }
        SelectionModel::DirectFiles => {
            let assets = adapter.list_assets(&record.path);
            let known: Vec<&str> = assets.iter().map(|a| a.name.as_str()).collect();
            let (next, unknown) = filter_known(&entry.enable, &known);
            let current = current_selection(record, &model);
            let prev = record.spec_enabled.clone().unwrap_or_default();
            let hand_added = diff_keep_order(&current, &prev);
            let mut final_names = next.clone();
            for hand in hand_added {
                if !final_names.contains(&hand) {
                    final_names.push(hand);
                }
            }
            let state = BlockState {
                theme: None,
                arrays: BTreeSet::new(),
                array_items: Vec::new(),
                files: final_names.clone(),
            };
            let active = !final_names.is_empty();
            ComputedSelection {
                section: active.then(|| render_block_body(record, &model, &state)),
                detail: detail_with_unknown("per-file guarded source lines".to_string(), &unknown),
                // Persist the SPEC-OWNED selection only (`next`), not the
                // union with hand-added entries: `prev` must stay "what the
                // spec last materialized" so hand additions remain
                // hand-added on every later sync. Absorbing them into prev
                // would let the next spec-side removal kill them one sync
                // after the user typed them.
                spec_enabled: Some(next),
                spec_theme: None,
                unsupported: false,
            }
        }
        SelectionModel::LoaderArrays { .. } | SelectionModel::EnabledDir { .. } => {
            let assets = adapter.list_assets(&record.path);
            let known: Vec<&str> = assets.iter().map(|a| a.name.as_str()).collect();
            let (next, unknown) = filter_known(&entry.enable, &known);
            let current = current_selection(record, &model);
            let prev = record.spec_enabled.clone().unwrap_or_default();
            let hand_added = diff_keep_order(&current, &prev);
            let mut final_names = next.clone();
            for hand in hand_added {
                if !final_names.contains(&hand) {
                    final_names.push(hand);
                }
            }
            // Theme: the spec's pick wins (`"theme": ""` explicitly clears
            // it); a spec that declares none keeps the current one (manual
            // choice preserved).
            let theme = match entry.theme.as_deref() {
                Some("") => None,
                Some(theme) => Some(theme.to_string()),
                None => current_theme(record, &model),
            };
            let (tree_changed, state) = match model {
                SelectionModel::EnabledDir { .. } => {
                    // Reconcile the tree-side enabled/ entries first.
                    let mut tree_changed = false;
                    for asset in &assets {
                        let wanted = final_names.contains(&asset.name);
                        let is_on = !enabled_entries(record, asset).is_empty();
                        if wanted && !is_on {
                            tree_enable(record, asset)?;
                            tree_changed = true;
                        } else if !wanted && is_on {
                            tree_disable(record, asset)?;
                            tree_changed = true;
                        }
                    }
                    (
                        tree_changed,
                        BlockState {
                            theme: theme.clone(),
                            arrays: BTreeSet::new(),
                            array_items: Vec::new(),
                            files: Vec::new(),
                        },
                    )
                }
                _ => {
                    // Start from the live parsed section so hand-added
                    // entries (even ones niu cannot enumerate — the
                    // manager may still know them) keep their exact
                    // placement; then apply the spec's delta: drop what the
                    // spec dropped, add what it declares. The live state is
                    // the generated loader's section (falling back to the
                    // legacy rc blocks on pre-migration machines).
                    let mut state = managed_state(&record.id, &model, &record.id);
                    let dropped: Vec<String> = prev
                        .iter()
                        .filter(|name| !next.contains(name))
                        .cloned()
                        .collect();
                    for (_, items) in state.array_items.iter_mut() {
                        items.retain(|item| !dropped.contains(item));
                    }
                    if let SelectionModel::LoaderArrays { arrays, .. } = model {
                        for name in &next {
                            let already = state
                                .array_items
                                .iter()
                                .any(|(_, items)| items.contains(name));
                            if already {
                                continue;
                            }
                            let kind = assets
                                .iter()
                                .find(|asset| &asset.name == name)
                                .map(|asset| asset.kind);
                            let var = arrays.iter().find_map(|(var, array_kind)| {
                                (Some(*array_kind) == kind).then_some(*var)
                            });
                            if let Some(var) = var {
                                match state
                                    .array_items
                                    .iter_mut()
                                    .find(|(existing, _)| existing == var)
                                {
                                    Some((_, items)) => items.push(name.clone()),
                                    None => {
                                        state.arrays.insert(var);
                                        state
                                            .array_items
                                            .push((var.to_string(), vec![name.clone()]));
                                    }
                                }
                            }
                        }
                    }
                    state.theme = theme.clone();
                    (false, state)
                }
            };
            // Same loader-fidelity invariant as before (defaults-as-floor
            // §14.5/§14.6): a DECLARED loader-manager source is active —
            // OMB with no OSH_THEME renders its own default theme, bash-it
            // with an empty enabled/ set still sources its framework.
            // Disable removes the declaration (and with it the section).
            // EXCEPT (niubash#168): the floor yields to a claimed theme —
            // a selection-less source never wins over a theme claimed by
            // another declared source; a present section stays (never
            // silently flipped).
            let has_selection = theme.is_some()
                || !final_names.is_empty()
                || state.array_items.iter().any(|(_, items)| !items.is_empty());
            let active =
                has_selection || !theme_claimed_elsewhere || live_block_present(&record.id);
            let detail = if tree_changed {
                "enabled/ entries reconciled; loader section from the manager's own selection"
                    .to_string()
            } else {
                "selection materialized into the generated loader".to_string()
            };
            ComputedSelection {
                section: active.then(|| render_block_body(record, &model, &state)),
                detail: detail_with_unknown(detail, &unknown),
                // `prev` = the spec-owned selection only (see the
                // DirectFiles branch): hand-added entries must stay
                // hand-added across syncs, not become spec-removable one
                // sync after they were written.
                spec_enabled: Some(next),
                spec_theme: entry.theme.clone().filter(|theme| !theme.is_empty()),
                unsupported: false,
            }
        }
    };
    Ok(computed)
}

/// Render + publish the loader generation from the computed selections
/// (niubash#359; gate case 359.7): sections are keyed and sorted by id so
/// identical manifest state renders byte-identical output; the previous
/// generation survives a failed validation/publish unchanged
/// (validate-then-atomic), and a byte-identical regeneration is a no-op.
///
/// `keep_current` names ids this pass SKIPPED (missing tree,
/// install failure): their current sections carry over verbatim,
/// exactly as the rc materialization era left their blocks untouched on a
/// skip. `drop_silent` names ids another pass already reported
/// (sync's undeclared-source deactivation): their sections go without a
/// duplicate row. Returns the per-id diff rows and whether a new
/// generation was published.
pub fn publish_loader_generation(
    computed: &[(String, ComputedSelection)],
    keep_current: &BTreeSet<String>,
    drop_silent: &BTreeSet<String>,
) -> anyhow::Result<(Vec<GenerationRow>, bool)> {
    let current_text = super::loader::read_loader_text().unwrap_or_default();
    let current: BTreeMap<String, String> = super::loader::parse_sections(&current_text)
        .into_iter()
        .map(|section| (section.id, section.body))
        .collect();
    let mut desired: BTreeMap<String, String> = BTreeMap::new();
    for (id, selection) in computed {
        if let Some(body) = &selection.section {
            // Normalize the trailing newline: the renderer's body ends with
            // one (the wrapper supplies the line break), the parser's
            // section body does not — identical content must compare equal
            // so an unchanged manifest stays byte-stable.
            desired.insert(id.clone(), body.trim_end_matches('\n').to_string());
        }
    }
    for id in keep_current {
        if !desired.contains_key(id) {
            if let Some(body) = current.get(id) {
                desired.insert(id.clone(), body.clone());
            }
        }
    }
    let mut rows = Vec::new();
    for (id, selection) in computed {
        if selection.unsupported {
            rows.push(GenerationRow {
                id: id.clone(),
                action: "unsupported".to_string(),
                detail: selection.detail.clone(),
            });
            continue;
        }
        let action = match (desired.get(id), current.get(id)) {
            (Some(body), Some(current_body)) if body == current_body => "unchanged",
            (Some(_), _) => "activated",
            (None, Some(_)) => "deactivated",
            (None, None) => "unchanged",
        };
        rows.push(GenerationRow {
            id: id.clone(),
            action: action.to_string(),
            detail: selection.detail.clone(),
        });
    }
    // Sections the current generation carries but neither this pass
    // computed nor kept are stale (the source left the manifest entirely):
    // the generation drops them, with a visible row — unless another pass
    // already reported the drop (`drop_silent`).
    for id in current.keys() {
        if !desired.contains_key(id)
            && !computed.iter().any(|(existing, _)| existing == id)
            && !keep_current.contains(id)
            && !drop_silent.contains(id)
        {
            rows.push(GenerationRow {
                id: id.clone(),
                action: "deactivated".to_string(),
                detail: "source left the manifest — loader section dropped".to_string(),
            });
        }
    }
    let sections: Vec<super::loader::LoaderSection> = desired
        .into_iter()
        .map(|(id, body)| super::loader::LoaderSection { id, body })
        .collect();
    // The double-execution record (design §2.3.3): this generation
    // supersedes the managed marker pairs of every id it manages, plus
    // everything a previous generation recorded (migrate-rc additions —
    // the record must survive regeneration).
    let mut superseded: BTreeSet<String> = BTreeSet::new();
    for section in &sections {
        superseded.insert(begin_marker(&section.id));
        superseded.insert(end_marker(&section.id));
    }
    for marker in super::loader::recorded_superseded_markers(&current_text) {
        superseded.insert(marker);
    }
    let rendered = super::loader::render_document(&sections, &superseded);
    let published = super::loader::publish(&rendered)?;
    Ok((rows, published))
}

/// Regenerate the loader generation from the manifest alone — no installs,
/// no registry or spec writes (the migrate-rc half of the generator;
/// design §4.1 step 2). Sources the spec declares but that cannot safely
/// materialize keep their current section exactly as a sync skip would:
/// missing trees, compute failures — AND entries that still
/// resolve to an id but have no registry record yet (their activation,
/// if any was ever published, carries over instead of being silently
/// dropped: a regeneration on the migrate-rc verb must never de-activate).
/// Only entries that resolve to NO id at all (never installed, never
/// published — no section can exist) are omitted, which is a no-op.
pub fn regenerate_loader_generation() -> anyhow::Result<bool> {
    let Some(spec) = spec::load_spec()? else {
        // No spec: nothing is declared, the generation is empty (the rc's
        // legacy blocks keep executing until the user migrates).
        return publish_loader_generation(&[], &BTreeSet::new(), &BTreeSet::new())
            .map(|(_, published)| published);
    };
    let registry = read_source_registry();
    let theme_claimed_elsewhere: Vec<bool> = spec
        .sources
        .iter()
        .enumerate()
        .map(|(index, _)| {
            spec.sources.iter().enumerate().any(|(other, other_entry)| {
                other != index
                    && other_entry
                        .theme
                        .as_deref()
                        .is_some_and(|theme| !theme.is_empty())
            })
        })
        .collect();
    let mut computed: Vec<(String, ComputedSelection)> = Vec::new();
    let mut keep_current: BTreeSet<String> = BTreeSet::new();
    for (index, entry) in spec.sources.iter().enumerate() {
        let Some(record) = super::sync::record_for_entry(entry, &registry) else {
            // No install record — but if the entry resolves to an id, a
            // stale section from an earlier machine state must carry over
            // (a skip never de-activates; CR F3).
            if let Some(id) = spec::resolve_entry_id(entry) {
                keep_current.insert(id);
            }
            continue;
        };
        let claimed = theme_claimed_elsewhere.get(index).copied().unwrap_or(false);
        let eligible = record.path.is_dir();
        if !eligible {
            keep_current.insert(record.id.clone());
            continue;
        }
        match compute_spec_selection(record, entry, claimed) {
            Ok(selection) => computed.push((record.id.clone(), selection)),
            Err(_) => {
                keep_current.insert(record.id.clone());
            }
        }
    }
    publish_loader_generation(&computed, &keep_current, &BTreeSet::new())
        .map(|(_, published)| published)
}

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
