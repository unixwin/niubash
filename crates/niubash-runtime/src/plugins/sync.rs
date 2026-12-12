//! `niu plugin sync` — reconcile the declarative spec against the machine
//! (design §14.6.3; lazy.nvim `:Lazy sync` semantics).
//!
//! The spec (`plugins::spec`, `~/.niubash/plugins.json`) declares *what
//! should exist*; the registry (`plugins::sources`) locks *what exists*
//! (commit pins). Sync is the only thing that moves the two
//! towards each other:
//!
//! 1. **declared, not installed** → fetch through the add pipeline;
//!    an install identity that is already registered is adopted, not
//!    refused;
//! 2. **declared, installed** → materialize the generated loader
//!    section *from the spec*, idempotently (`plugins::assets::
//!    compute_spec_selection`, hand-added entries preserved) and publish
//!    ONE `generated/plugins.niu` generation for the whole pass
//!    (validate-then-atomic; niubash#359 — the user rc is never written);
//!    immediately before this pass, theme claims are reconciled to a
//!    single owner toward the live state (niubash#168): a theme pick
//!    recorded in the spec + loader is the user's latest expressed choice,
//!    so a stale same-name claim is cleared — never re-routed over a
//!    working theme — and sync prints what it reconciled;
//! 3. **installed, not declared** → suggest cleanup, never auto-delete
//!    (`--prune` removes them explicitly);
//! 4. **spec absent** → legacy imperative mode: nothing to reconcile; sync
//!    reports and suggests either `--adopt` (declare everything installed,
//!    snapshotting the live selection so the spec round-trips) or a
//!    hand-written starter spec.
//!
//! `niu plugin sync --bootstrap` (the legacy rc bootstrap line) is a
//! silent compatibility no-op in the binary: startup never reconciles —
//! sync runs only as an explicit verb. The startup form that once
//! memoized failed installs and deferred their retry is gone with its
//! trigger surface; a failure ledger an old version left behind is still
//! read here, so `--prune` can clean the declarations it stranded and an
//! explicit retry clears its entry.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use anyhow::Context;

use super::assets;
use super::sources::{
    self, normalize_origin, read_source_registry, SourceInstallRequest, SourceRecord,
};
use super::spec::{self, PluginSpec, SpecSource};

#[derive(Debug, Clone, Default)]
pub struct SyncOptions {
    /// Remove installed-but-undeclared sources (the explicit confirmation
    /// for the cleanup suggestion; never the default).
    pub prune: bool,
    /// Declare installed-but-undeclared sources into the spec (the
    /// imperative → declarative migration): each entry snapshots the live
    /// selection (`enable`/`theme`) so the adopted spec round-trips.
    pub adopt: bool,
    /// A checksum pin handed in by `niu plugin add --checksum` (wt83 #173):
    /// `(target, sha256)` applied to the declared entry whose target (or
    /// resolved origin) matches — the fetch is refused on mismatch, exactly
    /// like `niu plugin source add --checksum`. Every other entry
    /// reconciles unpinned. The pin rides the options (not the spec): the
    /// spec declares WHAT to install; a one-shot supply-chain pin belongs
    /// to the invocation that made it.
    pub checksum_pin: Option<(String, String)>,
    /// Explicit-verb fetch budget override (`niu plugin sync --timeout
    /// <seconds>` / `niu plugin add --timeout <seconds>`, niubash#293):
    /// bounds each declared entry's git transport so one bad origin costs
    /// its own budget instead of hanging the verb. `None` runs the default
    /// verb budget (`sources::verb_fetch_budget`).
    pub timeout: Option<Duration>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct SyncRow {
    pub id: String,
    /// installed | activated | unchanged | deactivated |
    /// missing | failed | removed | unsupported | merged
    pub action: String,
    pub detail: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct SyncReport {
    /// True when a spec file exists (false = legacy imperative mode).
    pub spec_present: bool,
    pub rows: Vec<SyncRow>,
    /// Installed sources the spec does not declare (cleanup suggestions).
    pub undeclared: Vec<String>,
    /// Sources this run declared into the spec: `--adopt` snapshots and
    /// `add`-time adoptions of already-installed sources.
    pub adopted: Vec<String>,
    /// True when nothing needed doing.
    pub clean: bool,
}

impl SyncReport {
    /// True when the reconciler did (or would do) nothing: no installs, no
    /// materialization changes, no changes, no undeclared sources.
    fn compute_clean(&self) -> bool {
        self.rows.iter().all(|row| row.action == "unchanged") && self.undeclared.is_empty()
    }
}

/// Resolve a spec target the same way `niu plugin add` does: catalog ids
/// expand to their official origin, shorthand/URLs/paths normalize.
fn resolve_spec_origin(target: &str) -> anyhow::Result<(Option<String>, String)> {
    let target = target.trim();
    if target.is_empty() {
        anyhow::bail!("spec entry has an empty target");
    }
    // Catalog id (bare word naming a manager)?
    if !target.contains('/')
        && !target.contains('\\')
        && !target.contains("://")
        && !target.starts_with("./")
        && !target.starts_with("../")
        && !std::path::Path::new(target).is_absolute()
    {
        if let Some(entry) = super::catalog::catalog_entry(target) {
            return Ok((Some(entry.id.to_string()), entry.origin.to_string()));
        }
    }
    Ok((None, normalize_origin(target)))
}

/// The registry record a spec entry owns: explicit id, catalog id, or the
/// recorded origin — in that order. Shared with the loader generation's
/// regenerate path (`assets::regenerate_loader_generation`), which must
/// resolve entries exactly like sync does.
pub fn record_for_entry<'a>(
    entry: &SpecSource,
    registry: &'a [SourceRecord],
) -> Option<&'a SourceRecord> {
    if let Some(id) = &entry.id {
        return registry.iter().find(|record| &record.id == id);
    }
    let resolved = resolve_spec_origin(&entry.target).ok();
    // Catalog targets resolve to the manager id.
    if let Some((Some(adapter_id), _)) = &resolved {
        if let Some(record) = registry.iter().find(|record| record.id == *adapter_id) {
            return Some(record);
        }
    }
    // Origin match (covers forks whose derived id differs from the manager
    // id the detection assigned).
    let (_, origin) = resolved?;
    registry
        .iter()
        .find(|record| record.url.trim() == origin.trim())
        .or_else(|| {
            registry
                .iter()
                .find(|record| record.url.trim() == entry.target.trim())
        })
}

/// Would this (target, id, origin) triple already be declared? Returns
/// the existing entry's identifying id/target for the duplicate message.
pub fn declared_entry(
    spec: &PluginSpec,
    target: &str,
    id: Option<&str>,
    origin: &str,
) -> Option<String> {
    declared_entry_state(spec, target, id, origin).map(|(label, _)| label)
}

/// The duplicate check plus the existing entry's install state (niubash#176):
/// the label for the message, and whether a matching source is actually
/// installed. `false` marks a stranded declaration — the spec carries it but
/// no install ever landed, so `niu plugin source remove <label>` fails and
/// `niu plugin sync --prune` is the honest way out.
pub fn declared_entry_state(
    spec: &PluginSpec,
    target: &str,
    id: Option<&str>,
    origin: &str,
) -> Option<(String, bool)> {
    find_declared_entry(spec, target, id, origin).map(|entry| {
        let label = entry.id.clone().unwrap_or_else(|| entry.target.clone());
        let installed = record_for_entry(entry, &read_source_registry()).is_some();
        (label, installed)
    })
}

/// The spec entry a duplicate (target, id, origin) would collide with,
/// matching [`declared_entry`]'s semantics: explicit id first, then the
/// target spelling, then the resolved origin.
fn find_declared_entry<'a>(
    spec: &'a PluginSpec,
    target: &str,
    id: Option<&str>,
    origin: &str,
) -> Option<&'a SpecSource> {
    if let Some(id) = id {
        if let Some(entry) = spec.entry_for_id(id) {
            return Some(entry);
        }
    }
    for entry in &spec.sources {
        if entry.target == target {
            return Some(entry);
        }
        if let Ok((_, entry_origin)) = resolve_spec_origin(&entry.target) {
            if entry_origin == origin || entry_origin == target {
                return Some(entry);
            }
        }
    }
    None
}

/// Remove the declaration(s) matching exactly (target, id) — the `niu
/// plugin add` failure rollback (wt83 #174): a failed add must not leave a
/// spec entry behind that no verb can remove. The add path guarantees the
/// (target, id) pair is undeclared before it appends, so the match is the
/// entry it just added. Returns true when anything was removed.
pub fn remove_declared_entry(target: &str, id: Option<&str>) -> anyhow::Result<bool> {
    let mut spec = spec::load_spec()?.unwrap_or_default();
    let before = spec.sources.len();
    spec.sources
        .retain(|entry| !(entry.target == target && entry.id.as_deref() == id));
    let removed = spec.sources.len() != before;
    if removed {
        spec::save_spec(&spec)?;
    }
    Ok(removed)
}

/// Run the reconciliation. Never prompts (the CLI layer prints; `--prune`
/// is the explicit confirm). See the module docs for the algorithm.
pub fn sync_spec(options: SyncOptions) -> anyhow::Result<SyncReport> {
    // `--adopt` first declares every installed-but-undeclared source (a
    // defensive merge — never clobbers existing entries), then the normal
    // reconciliation runs over the completed spec, so one `sync --adopt`
    // ends in the exact state a plain sync would keep.
    let adopted = if options.adopt {
        adopt_installed_sources()?
    } else {
        Vec::new()
    };
    if let Some(spec) = spec::load_spec()? {
        sync_with_spec(spec, options, adopted)
    } else {
        Ok(SyncReport {
            spec_present: false,
            rows: Vec::new(),
            undeclared: read_source_registry()
                .into_iter()
                .map(|record| record.id)
                .collect(),
            adopted,
            clean: false,
        })
    }
}

/// The imperative → declarative migration (§14.6.3): declare every
/// installed-but-undeclared source into the spec, snapshotting the live
/// selection into `enable` and the active theme into `theme` so the
/// adopted spec round-trips — a plain sync after this changes nothing
/// (byte-stable rc blocks, unchanged registry `spec_enabled`/`spec_theme`).
/// Existing entries are never touched. Returns the ids declared.
pub fn adopt_installed_sources() -> anyhow::Result<Vec<String>> {
    let mut spec = spec::load_spec()?.unwrap_or_default();
    let mut adopted = Vec::new();
    for record in read_source_registry() {
        // Declared already (explicit id, catalog id, or the recorded
        // origin)? Defensive merge: keep the user's entry as written.
        if declared_entry(&spec, &record.url, Some(&record.id), &record.url).is_some() {
            continue;
        }
        let (enable, theme) = assets::live_selection(&record);
        // Kind pin mirrors `niu plugin add`: only per-install managers
        // whose reinstall must not fall back to wild-file detection (bpkg
        // trees) carry one; catalog/manager ids and wild file sources
        // resolve their adapter from the pinned id or detection.
        let kind = sources::adapter_for(&record.adapter)
            .filter(|adapter| adapter.per_install_id() && adapter.id() != "file")
            .map(|_| record.adapter.clone());
        spec.sources.push(SpecSource {
            target: record.url.clone(),
            id: Some(record.id.clone()),
            kind,
            ref_name: None,
            theme,
            enable,
        });
        adopted.push(record.id.clone());
    }
    if !adopted.is_empty() {
        spec::save_spec(&spec)?;
    }
    Ok(adopted)
}

/// A declared-but-never-installed entry whose install failure an old
/// startup form memoized (wt83 #174): the memo is what marks it stranded
/// rather than merely not-yet-synced — without it, no verb could tell it
/// apart from a fresh declaration. `--prune` is its way out.
struct StrandedEntry {
    label: String,
    target: String,
    id: Option<String>,
    ref_name: Option<String>,
    origin: String,
}

fn sync_with_spec(
    mut spec: PluginSpec,
    options: SyncOptions,
    adopted: Vec<String>,
) -> anyhow::Result<SyncReport> {
    let mut registry = read_source_registry();
    let mut rows: Vec<SyncRow> = Vec::new();
    let mut spec_changed = false;
    let mut adopted = adopted;
    let mut declared_ids: Vec<String> = Vec::new();
    // Entries that resolved to a source an earlier entry already claimed
    // (the same tree declared under two spellings); dropped after the pass.
    let mut merged: Vec<usize> = Vec::new();
    // Snapshot the stranded declarations BEFORE the pass — the pass's own
    // retry clears the failure memo on the way in, and the memo is what
    // marks the entry as stranded rather than merely not-yet-synced.
    let mut stranded: Vec<StrandedEntry> = Vec::new();
    for entry in spec.sources.iter() {
        if record_for_entry(entry, &registry).is_some() {
            continue;
        }
        let Ok((_, origin)) = resolve_spec_origin(&entry.target) else {
            continue;
        };
        if bootstrap_failure_recorded(&origin, &entry.ref_name) {
            stranded.push(StrandedEntry {
                label: entry.id.clone().unwrap_or_else(|| entry.target.clone()),
                target: entry.target.clone(),
                id: entry.id.clone(),
                ref_name: entry.ref_name.clone(),
                origin,
            });
        }
    }

    // Theme-claim reconciliation (niubash#168) runs BEFORE materialization:
    // a theme pick written to the rc + spec is the user's latest expressed
    // choice, so a stale same-name claim must never re-materialize the old
    // framework's block over it. Reconciliation happens here, toward the
    // rc's live state — never by flipping a working theme block.
    for reconciliation in reconcile_theme_claims(&mut spec, &registry) {
        spec_changed = true;
        rows.push(SyncRow {
            id: reconciliation.id,
            action: "reconciled".to_string(),
            detail: reconciliation.detail,
        });
    }

    // The niubash#168 floor-yield input, per entry: does any OTHER entry
    // claim a theme? A selection-less source then leaves its framework
    // floor dormant instead of loading it on top of the claimed theme.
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

    // niubash#359: the pass COMPUTES every declared source's selection and
    // publishes ONE generated-loader generation at the end
    // (validate-then-atomic; the user rc is never written). Ids the pass
    // skipped (missing trees, failures) keep their
    // current section verbatim — a skip never deactivates anything.
    let mut computed: Vec<(String, assets::ComputedSelection)> = Vec::new();
    let mut keep_current: BTreeSet<String> = BTreeSet::new();
    let mut drop_silent: BTreeSet<String> = BTreeSet::new();

    for (entry_index, entry) in spec.sources.iter_mut().enumerate() {
        let (catalog_hint, origin) = match resolve_spec_origin(&entry.target) {
            Ok(resolved) => resolved,
            Err(err) => {
                rows.push(SyncRow {
                    id: entry.id.clone().unwrap_or_else(|| entry.target.clone()),
                    action: "failed".to_string(),
                    detail: err.to_string(),
                });
                continue;
            }
        };
        // An explicit `kind` pin (e.g. a tree adopted as `bpkg`) wins over
        // catalog resolution and over auto-detection: later syncs reinstall
        // through that adapter and refuse when the fingerprint stops
        // matching, instead of silently degrading to wild-file loading.
        let adapter_hint = entry.kind.clone().or(catalog_hint);
        let existing = record_for_entry(entry, &registry);
        let record = match existing {
            Some(record) => record.clone(),
            None => {
                // Declared but not installed: fetch it. An install identity
                // that is already registered is ADOPTED, not refused — the
                // spec declares what exists. A legacy failure memo for this
                // entry (written by the retired startup form) is cleared on
                // the way in: this explicit pass IS the retry.
                clear_bootstrap_failure(&origin, &entry.ref_name);
                // The `niu plugin add --checksum` hand-off (wt83 #173): the
                // pin applies to the entry whose target (or resolved
                // origin) it names — a one-entry scope, so other pending
                // declarations are never pinned by someone else's flag.
                let expected_checksum = options
                    .checksum_pin
                    .as_ref()
                    .filter(|(target, _)| target == &entry.target || target == &origin)
                    .map(|(_, checksum)| checksum.clone());
                let request = SourceInstallRequest {
                    adapter: adapter_hint.clone(),
                    origin: origin.clone(),
                    ref_name: entry.ref_name.clone(),
                    commit: None,
                    expected_checksum,
                    id: entry.id.clone(),
                    entry: None,
                    // Every sync fetch is budgeted (niubash#293): the
                    // verb budget (`--timeout`-overridable) bounds each
                    // attempt — a bad network day (TLS resets, blackholes,
                    // dead origins) costs one bounded attempt per source,
                    // not an unbounded hang the user can only escape by
                    // killing niu. Per-entry (niubash#296): each source's
                    // fetch gets its own fresh budget, so one stalled
                    // origin never consumes the others' window.
                    fetch_budget: Some(options.timeout.unwrap_or_else(sources::verb_fetch_budget)),
                    // Sync never guards credentials: an auth-demanding
                    // origin keeps git's prompting behavior, as on every
                    // other explicit verb.
                    credential_guard: false,
                };
                match sources::install_or_adopt(request) {
                    Ok((record, already_installed)) => {
                        // Persist the derived id into the spec so later
                        // syncs match directly instead of re-deriving.
                        if entry.id.is_none() {
                            entry.id = Some(record.id.clone());
                            spec_changed = true;
                        }
                        if already_installed {
                            adopted.push(record.id.clone());
                        }
                        registry = read_source_registry();
                        record
                    }
                    Err(err) => {
                        // niubash#295: an entry that just failed to install
                        // (explicit verb, bounded fetch) is stranded the
                        // moment the run ends — declared, never installed,
                        // and no verb could remove it (`source remove`
                        // needs an install; the prune snapshot used to see
                        // only startup-memoized strands). Join this run's
                        // stranded population so `sync --prune` removes it
                        // in the SAME run (and the add verb's own rollback
                        // covers the `niu plugin add` shape).
                        stranded.push(StrandedEntry {
                            label: entry.id.clone().unwrap_or_else(|| entry.target.clone()),
                            target: entry.target.clone(),
                            id: entry.id.clone(),
                            ref_name: entry.ref_name.clone(),
                            origin: origin.clone(),
                        });
                        rows.push(SyncRow {
                            id: entry.id.clone().unwrap_or_else(|| entry.target.clone()),
                            action: "failed".to_string(),
                            detail: err.to_string(),
                        });
                        continue;
                    }
                }
            }
        };
        // One source, two declarations (the same tree added under two
        // spellings, e.g. the catalog id and a path): keep the FIRST
        // declaration, drop the rest — diverging `enable` lists on one
        // source would otherwise fight and flip the rc on every sync.
        if declared_ids.contains(&record.id) {
            rows.push(SyncRow {
                id: record.id.clone(),
                action: "merged".to_string(),
                detail: "duplicate declaration dropped (this source is already \
                         declared above)"
                    .to_string(),
            });
            merged.push(entry_index);
            continue;
        }
        declared_ids.push(record.id.clone());

        if !record.path.is_dir() {
            keep_current.insert(record.id.clone());
            rows.push(SyncRow {
                id: record.id.clone(),
                action: "missing".to_string(),
                detail: format!(
                    "tree missing — repair with `niu plugin restore {}` (native fallback active)",
                    record.id
                ),
            });
            continue;
        }

        // Compute the spec selection (idempotent; hand-added entries
        // preserved) and persist the materialized state into the lock. The
        // section itself lands in the generated loader when the pass
        // publishes its single generation at the end (niubash#359: the
        // user rc is never written).
        match assets::compute_spec_selection(
            &record,
            entry,
            theme_claimed_elsewhere
                .get(entry_index)
                .copied()
                .unwrap_or(false),
        ) {
            Ok(selection) => {
                let mut updated = record.clone();
                updated.spec_enabled = selection.spec_enabled.clone();
                updated.spec_theme = selection.spec_theme.clone();
                if updated.spec_enabled != record.spec_enabled
                    || updated.spec_theme != record.spec_theme
                {
                    write_record(&mut registry, updated);
                }
                computed.push((record.id.clone(), selection));
            }
            Err(err) => {
                keep_current.insert(record.id.clone());
                rows.push(SyncRow {
                    id: record.id.clone(),
                    action: "failed".to_string(),
                    detail: err.to_string(),
                });
            }
        }
    }
    if spec_changed || !merged.is_empty() {
        for index in merged.into_iter().rev() {
            spec.sources.remove(index);
        }
        spec::save_spec(&spec)?;
    }

    // Installed but not declared: suggest (or, with --prune, remove).
    let mut undeclared: Vec<String> = Vec::new();
    for record in read_source_registry() {
        if declared_ids.contains(&record.id) {
            continue;
        }
        undeclared.push(record.id.clone());
        if record.spec_enabled.is_some() {
            // The spec owned this source and no longer declares it: drop
            // its tree-side activation and its loader section (spec is the
            // truth) but keep the tree — and NEVER touch the user rc
            // (niubash#359; the rc's legacy managed block, if any, stays
            // until the user removes it). A failed tree half is a failed
            // row, never a "deactivated" print over a section that still
            // loads (wt83 #175).
            match assets::deactivate_tree(&record) {
                Ok(()) => {
                    let mut registry_now = read_source_registry();
                    if let Some(stored) = registry_now
                        .iter_mut()
                        .find(|candidate| candidate.id == record.id)
                    {
                        stored.spec_enabled = None;
                        stored.spec_theme = None;
                        sources::write_source_registry(&registry_now)?;
                    }
                    drop_silent.insert(record.id.clone());
                    rows.push(SyncRow {
                        id: record.id.clone(),
                        action: "deactivated".to_string(),
                        detail: format!(
                            "no longer declared — activation dropped; tree kept \
                             (`niu plugin source remove {id}` to delete)",
                            id = record.id
                        ),
                    });
                }
                Err(err) => {
                    keep_current.insert(record.id.clone());
                    rows.push(SyncRow {
                        id: record.id.clone(),
                        action: "failed".to_string(),
                        detail: err.to_string(),
                    });
                }
            }
        }
    }

    // Publish the pass's single loader generation (niubash#359; gate case
    // 359.7): validate-then-atomic, byte-stable when nothing changed. The
    // per-id rows join the report in spec order.
    match assets::publish_loader_generation(&computed, &keep_current, &drop_silent) {
        Ok((generation_rows, _)) => {
            for row in generation_rows {
                rows.push(SyncRow {
                    id: row.id,
                    action: row.action,
                    detail: row.detail,
                });
            }
        }
        Err(err) => rows.push(SyncRow {
            id: "(loader generation)".to_string(),
            action: "failed".to_string(),
            detail: format!("the generated loader could not be published: {err}"),
        }),
    }
    let mut pruned: Vec<SyncRow> = Vec::new();
    if options.prune {
        for id in &undeclared {
            match sources::remove_source(id) {
                Ok(path) => pruned.push(SyncRow {
                    id: id.clone(),
                    action: "removed".to_string(),
                    detail: format!("pruned (tree {} deleted)", path.display()),
                }),
                Err(err) => pruned.push(SyncRow {
                    id: id.clone(),
                    action: "failed".to_string(),
                    detail: err.to_string(),
                }),
            }
        }
        undeclared.clear();

        // Stranded-declaration cleanup (--prune is the explicit confirm;
        // wt83 #174): the snapshotted entries that are STILL not installed
        // after this pass come out of the spec with a printed row. One
        // that this pass installed is a healthy declaration again — kept.
        for entry in stranded {
            let probe = SpecSource {
                target: entry.target.clone(),
                id: entry.id.clone(),
                kind: None,
                ref_name: entry.ref_name.clone(),
                theme: None,
                enable: Vec::new(),
            };
            let fresh = read_source_registry();
            if record_for_entry(&probe, &fresh).is_some() {
                continue;
            }
            match remove_declared_entry(&entry.target, entry.id.as_deref()) {
                Ok(true) => {
                    clear_bootstrap_failure(&entry.origin, &entry.ref_name);
                    pruned.push(SyncRow {
                        id: entry.label,
                        action: "removed".to_string(),
                        detail: "stranded declaration pruned — never installed \
                                 and its install kept failing"
                            .to_string(),
                    });
                }
                Ok(false) => {}
                Err(err) => pruned.push(SyncRow {
                    id: entry.label,
                    action: "failed".to_string(),
                    detail: err.to_string(),
                }),
            }
        }
    }
    rows.extend(pruned);

    let mut report = SyncReport {
        spec_present: true,
        rows,
        undeclared,
        adopted,
        clean: false,
    };
    report.clean = report.compute_clean();
    Ok(report)
}

// ── Theme-claim reconciliation (niubash#168) ─────────────────────────────────
//
// The same theme name can exist in several frameworks (powerbash10k ships
// in oh-my-bash AND bash-it). When the spec disagrees about WHICH source
// owns a theme — two entries claiming it, or one entry claiming it while
// another source's rc block already displays it — the claim is resolved to
// exactly one owner and every loser is reconciled toward the rc's live
// state: the winner keeps (or is) the working block, a loser's claim is
// cleared, and a loser that declared the theme and nothing else has its
// declaration removed so the next pass drops its activation. Sync never
// re-routes a working theme block; it reports what it reconciled.

struct ThemeReconciliation {
    id: String,
    detail: String,
}

/// One spec entry's standing in the theme-ownership picture.
struct ThemeClaimMember {
    /// Index into `spec.sources`.
    index: usize,
    /// The entry's identifying id/target (for the reconciliation row).
    id: String,
    /// The registry record id (for the framework priority ranking).
    record_id: String,
    /// The theme the record's managed rc block currently carries.
    live_theme: Option<String>,
    /// The entry's non-empty spec claim, if any (`"theme": ""` is an
    /// explicit "no theme here" and never joins a group).
    claim: Option<String>,
}

fn reconcile_theme_claims(
    spec: &mut PluginSpec,
    registry: &[SourceRecord],
) -> Vec<ThemeReconciliation> {
    let mut members: Vec<ThemeClaimMember> = Vec::new();
    for (index, entry) in spec.sources.iter().enumerate() {
        let Some(record) = record_for_entry(entry, registry) else {
            continue;
        };
        // The same gate materialization applies: only a source whose tree
        // is present has a meaningful live state.
        if !record.path.is_dir() {
            continue;
        }
        let live_theme = assets::live_managed_theme(record);
        members.push(ThemeClaimMember {
            index,
            id: entry.id.clone().unwrap_or_else(|| entry.target.clone()),
            record_id: record.id.clone(),
            live_theme,
            claim: entry.theme.clone().filter(|theme| !theme.is_empty()),
        });
    }
    // Group the members by theme name: every claimant, plus entries with no
    // claim whose live block already displays the name (the rc's live
    // expression of a pick — e.g. the wizard's write — joins the group it
    // contradicts).
    let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (member_index, member) in members.iter().enumerate() {
        if let Some(theme) = &member.claim {
            groups.entry(theme.clone()).or_default().push(member_index);
        } else if member.claim.is_none() {
            if let Some(live) = &member.live_theme {
                groups.entry(live.clone()).or_default().push(member_index);
            }
        }
    }
    let mut out = Vec::new();
    let mut dropped: Vec<usize> = Vec::new();
    for (theme, group) in groups {
        if group.len() < 2 {
            continue;
        }
        // The owner: rc live evidence first, then an explicit spec claim
        // over a bare live block, then the framework priority
        // (`sources::primary_theme_source_rank` — oh-my-bash, the primary
        // external framework, matching the wt61 G2 gallery rank), then the
        // spec's declaration order.
        let mut ranked = group;
        ranked.sort_by(|&a, &b| {
            let key = |m: usize| (members[m].live_theme.is_some(), members[m].claim.is_some());
            key(b)
                .cmp(&key(a))
                .then_with(|| {
                    sources::primary_theme_source_rank(&members[a].record_id)
                        .cmp(&sources::primary_theme_source_rank(&members[b].record_id))
                })
                .then_with(|| a.cmp(&b))
        });
        let winner = &members[ranked[0]];
        for &member_index in &ranked[1..] {
            let member = &members[member_index];
            // Live-joiners claim nothing — there is nothing to reconcile.
            let Some(_claim) = &member.claim else {
                continue;
            };
            let entry = &mut spec.sources[member.index];
            entry.theme = Some(String::new());
            let removed = entry.enable.is_empty();
            let mut detail = format!(
                "theme '{theme}' is owned by {} — stale claim cleared (the rc's live \
                 state and the latest user pick win)",
                winner.record_id
            );
            if removed {
                dropped.push(member.index);
                detail.push_str("; declaration removed (it carried the theme only)");
            }
            out.push(ThemeReconciliation {
                id: member.id.clone(),
                detail,
            });
        }
    }
    for index in dropped.into_iter().rev() {
        spec.sources.remove(index);
    }
    out
}

fn write_record(registry: &mut Vec<SourceRecord>, updated: SourceRecord) {
    match registry.iter_mut().find(|record| record.id == updated.id) {
        Some(slot) => *slot = updated,
        None => registry.push(updated),
    }
    if let Err(err) = sources::write_source_registry(registry) {
        log::warn!("failed to persist spec state: {err}");
    }
}

/// `niu plugin update` (no id): the vim-plug `:PlugUpdate` move — refetch
/// every git-origin source at its recorded ref's tip (the pre-14.6
/// meaning of bare `niu plugin sync`). `fetch_budget` carries the verb's
/// `--timeout` (niubash#809 F5); `None` = the verb default.
pub fn update_all_to_ref_tip(
    fetch_budget: Option<std::time::Duration>,
) -> Vec<sources::SourceSyncOutcome> {
    sources::sync_sources(fetch_budget)
}

// ── Legacy startup install-failure memo (1.3.1; writer retired) ─────────────
//
// Old versions ran a startup form of this reconciler from the rc's
// bootstrap line on every terminal; when a declared source could not
// install, the failure was memoized here so later startups deferred the
// retry instead of re-fetching. The startup form is gone (startup never
// syncs), so nothing writes this ledger anymore. It is still READ: the
// memo marks the declarations an old version stranded (the `--prune`
// snapshot above), and an explicit retry or a prune clears the entry it
// resolves.
//
// The ledger is JSON (`bootstrap-failures.json`) since the 1.5.0
// product-TOML deletion; the pre-1.5.0 TOML form is converted exactly
// once by [`migrate_legacy_bootstrap_failures`] (`niu plugin migrate`) —
// no runtime path reads it.

const BOOTSTRAP_FAILURE_SCHEMA: &str = "niubash:plugin-bootstrap-failures@1";

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct BootstrapFailure {
    /// Resolved install origin of the spec entry.
    target: String,
    /// The entry's `ref`, when it declared one.
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    ref_name: Option<String>,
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

fn bootstrap_failure_path() -> std::path::PathBuf {
    sources::sources_root().join("bootstrap-failures.json")
}

/// Where the pre-1.5.0 TOML ledger lived: the sibling of
/// [`bootstrap_failure_path`] under its retired name (migrate-only).
fn legacy_bootstrap_failure_path() -> std::path::PathBuf {
    sources::sources_root().join("bootstrap-failures.toml")
}

fn read_bootstrap_failures() -> Vec<BootstrapFailure> {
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

fn write_bootstrap_failures(failures: &[BootstrapFailure]) {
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
/// [`super::sources::migrate_legacy_source_registry`]). The legacy file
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
    let backup = super::distros::rename_legacy_file(&legacy_path)?;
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
fn bootstrap_failure_recorded(target: &str, ref_name: &Option<String>) -> bool {
    let key = failure_key(target, ref_name);
    read_bootstrap_failures()
        .iter()
        .any(|failure| failure_key(&failure.target, &failure.ref_name) == key)
}

/// Clear the memo for one (target, ref): the explicit retry is happening.
fn clear_bootstrap_failure(target: &str, ref_name: &Option<String>) {
    let key = failure_key(target, ref_name);
    let mut failures = read_bootstrap_failures();
    let before = failures.len();
    failures.retain(|failure| failure_key(&failure.target, &failure.ref_name) != key);
    if failures.len() != before {
        write_bootstrap_failures(&failures);
    }
}

#[cfg(test)]
#[path = "sync_tests.rs"]
mod tests;
