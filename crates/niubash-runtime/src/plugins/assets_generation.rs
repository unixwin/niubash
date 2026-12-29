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
