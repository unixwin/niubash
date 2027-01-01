use super::*;

// ── Enable / disable (spec sugar; §14.6.3) ───────────────────────────────────

/// Resolve an enable/disable target: a source id (`oh-my-bash`), a
/// qualified asset (`oh-my-bash/git`), or a bare asset name that must be
/// unambiguous across installed sources.
pub(super) enum Target {
    Source(SourceRecord),
    Asset {
        record: SourceRecord,
        asset: SourceAsset,
    },
}

pub(super) fn resolve_target(name: &str) -> anyhow::Result<Target> {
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

pub(super) fn find_asset(record: &SourceRecord, name: &str) -> Option<SourceAsset> {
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
pub(super) fn spec_target_for_record(record: &SourceRecord) -> String {
    record.url.clone()
}

/// Find or create the spec entry owning a record (matched by explicit id,
/// catalog id, or recorded origin).
pub(super) fn upsert_spec_entry<'a>(
    spec: &'a mut PluginSpec,
    record: &SourceRecord,
) -> &'a mut SpecSource {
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
pub(super) fn current_selection(record: &SourceRecord, model: &SelectionModel) -> Vec<String> {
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

pub(super) fn current_theme(record: &SourceRecord, model: &SelectionModel) -> Option<String> {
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
pub(super) fn move_theme_claim(
    spec: &mut PluginSpec,
    source_id: &str,
    theme: &str,
) -> anyhow::Result<()> {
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
