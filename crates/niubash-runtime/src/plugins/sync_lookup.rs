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
