/// The registered record for an install id, when present.
fn registered_by_id(id: &str) -> Option<SourceRecord> {
    read_source_registry()
        .into_iter()
        .find(|record| record.id == id)
}

/// Update a registered source to a new ref/tree. The previous state is
/// recorded for `rollback_source` (§12.4).
pub fn update_source(
    id: &str,
    request: SourceInstallRequest,
) -> anyhow::Result<SourceUpdateSummary> {
    let mut registry = read_source_registry();
    let index = registry
        .iter()
        .position(|record| record.id == id)
        .ok_or_else(|| anyhow!("unknown source '{id}'"))?;
    let record = registry[index].clone();
    // An update without an explicit origin re-fetches the registered origin.
    let mut request = request;
    if request.origin.trim().is_empty() {
        request.origin = record.url.clone();
    }
    let fetched = fetch_source_to_staging(&request)?;

    let previous = SourcePreviousState {
        ref_name: record.ref_name.clone(),
        version: record.version.clone(),
        commit_sha: record.commit_sha.clone(),
    };
    remove_tree_if_present(&record.path)
        .with_context(|| format!("failed to remove old tree {}", record.path.display()))?;
    promote_staging(&fetched.staging, &record.path)?;

    let updated = SourceRecord {
        id: record.id.clone(),
        adapter: record.adapter.clone(),
        url: request.origin.trim().to_string(),
        ref_name: request.ref_name.clone().unwrap_or(record.ref_name.clone()),
        version: fetched.version,
        path: record.path.clone(),
        license: fetched.adapter.license().to_string(),
        installed_at: now_timestamp(),
        commit_sha: fetched.commit_sha,
        previous: Some(previous),
        spec_enabled: record.spec_enabled,
        spec_theme: record.spec_theme,
    };
    let summary = SourceUpdateSummary {
        id: updated.id.clone(),
        version: updated.version.clone(),
        previous: updated.previous.clone(),
    };
    registry[index] = updated;
    write_source_registry(&registry)?;
    Ok(summary)
}

/// Roll back to the recorded previous state (§12.4): re-fetch the previous
/// ref (the exact previous commit for git origins — git's own object
/// integrity pins the tree, niubash#647), restore the record.
pub fn rollback_source(id: &str) -> anyhow::Result<SourceUpdateSummary> {
    let mut registry = read_source_registry();
    let index = registry
        .iter()
        .position(|record| record.id == id)
        .ok_or_else(|| anyhow!("unknown source '{id}'"))?;
    let record = registry[index].clone();
    let previous = record
        .previous
        .clone()
        .ok_or_else(|| anyhow!("no previous state recorded for '{id}'"))?;

    // Prefer the exact commit pin; fall back to the recorded ref (and to a
    // plain snapshot for local origins).
    let ref_fallback = if previous.commit_sha.is_some() || previous.ref_name == LOCAL_ORIGIN_REF {
        None
    } else {
        Some(previous.ref_name.clone())
    };
    let fetched = fetch_source_to_staging(&SourceInstallRequest {
        adapter: Some(record.adapter.clone()),
        origin: record.url.clone(),
        commit: previous.commit_sha.clone(),
        ref_name: ref_fallback,
        expected_checksum: None,
        id: None,
        entry: None,
        fetch_budget: None,
        credential_guard: false,
    })?;

    remove_tree_if_present(&record.path)
        .with_context(|| format!("failed to remove tree {}", record.path.display()))?;
    promote_staging(&fetched.staging, &record.path)?;

    let restored = SourceRecord {
        ref_name: previous.ref_name.clone(),
        version: previous.version.clone(),
        commit_sha: previous.commit_sha.clone().or(fetched.commit_sha.clone()),
        previous: None,
        installed_at: now_timestamp(),
        ..record
    };
    let summary = SourceUpdateSummary {
        id: restored.id.clone(),
        version: restored.version.clone(),
        previous: Some(previous),
    };
    registry[index] = restored;
    write_source_registry(&registry)?;
    Ok(summary)
}

/// Priority tier of a theme source for same-name theme resolution (lower
/// wins): 0 = oh-my-bash — niu's primary external framework (the base of
/// every built-in collection, the rc template's default theme channel) —
/// 1 = everything else. The single authority for the ranking: the setup
/// wizard's gallery dedupe (the wt61 G2 fix) and the spec-layer theme-claim
/// reconciliation (niubash#168) must never disagree about who owns a shared
/// theme name.
pub fn primary_theme_source_rank(source_id: &str) -> u8 {
    if source_id == "oh-my-bash" {
        0
    } else {
        1
    }
}

/// Uninstall: delete the tree (only directories we placed under the sources
/// root) and the registry entry, plus the spec declaration naming it — the
/// spec is the truth, so an uninstall that left the entry would have the
/// next sync resurrect the source (the wizard's undo receipts name this
/// verb).
pub fn remove_source(id: &str) -> anyhow::Result<PathBuf> {
    let registry = read_source_registry();
    // niubash#889: remove EVERY record carrying the id, not just the
    // first match. A registry file that already carries duplicates
    // (written before the uniqueness gate, or edited by hand) must be
    // cleanable by this verb — deleting one record and writing the
    // rest back left a phantom record whose tree stayed installed and
    // whose id every lookup kept finding. Removal is also what makes
    // the filtered list writable again under the gate.
    let removed: Vec<SourceRecord> = registry
        .iter()
        .filter(|record| record.id == id)
        .cloned()
        .collect();
    if removed.is_empty() {
        anyhow::bail!("unknown source '{id}'");
    }
    let record = removed[0].clone();
    let registry: Vec<SourceRecord> = registry
        .into_iter()
        .filter(|record| record.id != id)
        .collect();
    write_source_registry(&registry)?;
    if let Some(mut spec) = super::spec::load_spec()? {
        let before = spec.sources.len();
        spec.sources.retain(|entry| {
            super::spec::resolve_entry_id(entry).as_deref() != Some(id)
                && entry.id.as_deref() != Some(id)
                && !removed
                    .iter()
                    .any(|record| entry.target.trim() == record.url.trim())
        });
        if spec.sources.len() != before {
            super::spec::save_spec(&spec)?;
        }
    }

    let root = sources_root();
    for record in &removed {
        if record.path.starts_with(&root)
            && record.path != root
            && record.path.is_dir()
            // Only remove directories that still match the registered layout.
            && adapter_for(&record.adapter).is_some_and(|a| a.detect(&record.path))
        {
            fs::remove_dir_all(&record.path)
                .with_context(|| format!("failed to remove {}", record.path.display()))?;
        }
    }
    // niubash#809 F4: the removal is not done until the generated loader
    // stops sourcing the tree — dropping only the registry/spec/tree left
    // the source's active loader section in place until the NEXT sync
    // dropped it. Republish the generation now with exactly this id gone
    // (every other current section carried over; a full regeneration is
    // wrong here — it would also drop the sections of imperative,
    // spec-less installs).
    let current = crate::plugins::loader::read_loader_text().unwrap_or_default();
    let mut keep_current: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for section in super::loader::parse_sections(&current) {
        if section.id != record.id {
            keep_current.insert(section.id);
        }
    }
    let drop_silent = std::collections::BTreeSet::from([record.id.clone()]);
    if let Err(err) = super::assets::publish_loader_generation(&[], &keep_current, &drop_silent) {
        return Err(err.context(format!(
            "removed '{}' and its tree, but the generated loader could not be updated — \
             `niu plugin sync` finishes the job",
            record.id
        )));
    }
    Ok(record.path)
}

/// `niu plugin source list` rows (§11.4 state machine): a source whose
/// tree directory is gone reads "missing" (native fallback active); every
/// installed tree reads "ready" and contributes its assets.
pub fn list_sources() -> Vec<SourceStatus> {
    let mut out = Vec::new();
    for record in read_source_registry() {
        let adapter = adapter_for(&record.adapter);
        let missing = !record.path.is_dir();
        let (assets, adapter_display) = match adapter {
            Some(adapter) if !missing => (
                adapter.list_assets(&record.path),
                adapter.display_name().to_string(),
            ),
            Some(adapter) => (Vec::new(), adapter.display_name().to_string()),
            None => (Vec::new(), record.adapter.clone()),
        };
        let state = if missing {
            "missing".to_string()
        } else {
            "ready".to_string()
        };
        let mut kinds: Vec<String> = assets
            .iter()
            .map(|asset| asset.kind.as_str().to_string())
            .collect();
        kinds.dedup();
        out.push(SourceStatus {
            missing,
            state,
            asset_count: (!missing).then_some(assets.len()),
            asset_kinds: kinds,
            adapter_display,
            record,
        });
    }
    out.sort_by(|left, right| left.record.id.cmp(&right.record.id));
    out
}

/// Result row of `restore_source` / `sync_sources`.
#[derive(Debug, Clone, Serialize)]
pub struct SourceSyncOutcome {
    pub id: String,
    pub outcome: String,
    pub detail: String,
}

/// Restore a source to the exact state pinned in the registry lockfile
/// (lazy.nvim `:Lazy restore` semantics): re-fetch the recorded commit (or
/// ref) — git's own object integrity pins the fetched tree (niubash#647) —
/// and replace the tree in place.
/// Local-path origins cannot rebuild a tree; those restore attempts explain
/// and fail (reinstall from the origin instead).
pub fn restore_source(id: &str) -> anyhow::Result<SourceSyncOutcome> {
    let mut registry = read_source_registry();
    let index = registry
        .iter()
        .position(|record| record.id == id)
        .ok_or_else(|| anyhow!("unknown source '{id}'"))?;
    let record = registry[index].clone();
    if record.ref_name == LOCAL_ORIGIN_REF && record.commit_sha.is_none() {
        anyhow::bail!(
            "source '{id}' was installed from a local directory snapshot; \
             there is no upstream to restore from — reinstall it from the tree"
        );
    }
    let fetched = fetch_source_to_staging(&SourceInstallRequest {
        adapter: Some(record.adapter.clone()),
        origin: record.url.clone(),
        commit: record.commit_sha.clone(),
        ref_name: if record.commit_sha.is_some() {
            None
        } else {
            Some(record.ref_name.clone())
        },
        expected_checksum: None,
        id: None,
        entry: None,
        fetch_budget: None,
        credential_guard: false,
    })?;
    remove_tree_if_present(&record.path)
        .with_context(|| format!("failed to remove tree {}", record.path.display()))?;
    promote_staging(&fetched.staging, &record.path)?;
    registry[index].installed_at = now_timestamp();
    write_source_registry(&registry)?;
    Ok(SourceSyncOutcome {
        id: record.id.clone(),
        outcome: "restored".to_string(),
        // Honest wording: restore REBUILDS the tree from the lockfile pin —
        // it does not find a tree that "matches" in place.
        detail: format!(
            "rebuilt from the lockfile pin ({})",
            record
                .commit_sha
                .as_deref()
                .map(|sha| format!("commit {sha}"))
                .unwrap_or_else(|| record.ref_name.clone()),
        ),
    })
}

/// `niu plugin sync` (vim-plug `:PlugUpdate` semantics): update every
/// git-origin source to its recorded ref's current tip. Local snapshots are
/// reported as skipped. Returns one row per source.
/// Update every registered source to its ref's tip (the pre-14.6 meaning
/// of bare `niu plugin sync`; `niu plugin update` with no id).
/// `fetch_budget` is the caller's `--timeout` override (niubash#809 F5):
/// absent, each update gets the verb default.
pub fn sync_sources(fetch_budget: Option<Duration>) -> Vec<SourceSyncOutcome> {
    let mut out = Vec::new();
    for record in read_source_registry() {
        if record.ref_name == LOCAL_ORIGIN_REF && record.commit_sha.is_none() {
            out.push(SourceSyncOutcome {
                id: record.id.clone(),
                outcome: "skipped".to_string(),
                detail: "local snapshot — update by reinstalling from the tree".to_string(),
            });
            continue;
        }
        let ref_name = if record.ref_name == LOCAL_ORIGIN_REF {
            "HEAD".to_string()
        } else {
            record.ref_name.clone()
        };
        match update_source(
            &record.id,
            SourceInstallRequest {
                adapter: Some(record.adapter.clone()),
                origin: record.url.clone(),
                ref_name: Some(ref_name),
                fetch_budget,
                ..SourceInstallRequest::default()
            },
        ) {
            Ok(summary) => out.push(SourceSyncOutcome {
                id: record.id.clone(),
                outcome: "updated".to_string(),
                detail: format!("now at {}", summary.version),
            }),
            Err(err) => out.push(SourceSyncOutcome {
                id: record.id.clone(),
                outcome: "failed".to_string(),
                detail: err.to_string(),
            }),
        }
    }
    out
}

/// `niu plugin clean` (vim-plug `:PlugClean` semantics): remove leftover
/// `.staging-*` directories from interrupted installs, and handle orphaned
/// trees under the sources root that no registry record claims
/// (niubash#299). With `delete_orphans = false` every orphan directory is
/// only LISTED (`outcome = "orphan"`); `--orphans` is the explicit confirm
/// that deletes them. Registered sources are never touched.
pub fn clean_sources(delete_orphans: bool) -> Vec<SourceSyncOutcome> {
    let mut out = Vec::new();
    let root = sources_root();
    let registered: Vec<PathBuf> = read_source_registry()
        .into_iter()
        .map(|record| record.path.clone())
        .collect();
    let Ok(entries) = fs::read_dir(&root) else {
        return out;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let Some(name) = entry.file_name().into_string().ok() else {
            continue;
        };
        if !path.is_dir() {
            continue;
        }
        if name.starts_with(".staging-") {
            match fs::remove_dir_all(&path) {
                Ok(()) => out.push(SourceSyncOutcome {
                    id: name.clone(),
                    outcome: "removed".to_string(),
                    detail: "interrupted-install staging directory".to_string(),
                }),
                Err(err) => out.push(SourceSyncOutcome {
                    id: name.clone(),
                    outcome: "failed".to_string(),
                    detail: err.to_string(),
                }),
            }
            continue;
        }
        if registered.contains(&path) {
            continue;
        }
        // Orphan (niubash#299): ANY directory no registry record claims —
        // manager-shaped trees, wild trees, hand-copied dirs. The plain
        // clean only reports it; deletion is `--orphans`' explicit job, so
        // a directory niu never placed here is never silently destroyed.
        if delete_orphans {
            match fs::remove_dir_all(&path) {
                Ok(()) => out.push(SourceSyncOutcome {
                    id: name.clone(),
                    outcome: "removed".to_string(),
                    detail: "orphaned directory (no registry record)".to_string(),
                }),
                Err(err) => out.push(SourceSyncOutcome {
                    id: name.clone(),
                    outcome: "failed".to_string(),
                    detail: err.to_string(),
                }),
            }
        } else {
            out.push(SourceSyncOutcome {
                id: name,
                outcome: "orphan".to_string(),
                detail: "not claimed by the registry — `niu plugin clean --orphans` \
                         deletes it"
                    .to_string(),
            });
        }
    }
    out
}

/// A theme asset exposed by an installed source.
#[derive(Debug, Clone, Serialize)]
pub struct SourceThemeEntry {
    pub name: String,
    pub source_id: String,
    pub adapter_display: String,
}

/// Theme entries contributed by installed sources whose tree is present
/// (§11.3: external-first layer between user TOML themes and bundle-native
/// themes).
pub fn source_theme_entries() -> Vec<SourceThemeEntry> {
    let mut out = Vec::new();
    for status in list_sources() {
        if status.missing {
            continue;
        }
        let Some(adapter) = adapter_for(&status.record.adapter) else {
            continue;
        };
        for asset in adapter.list_assets(&status.record.path) {
            if asset.kind == SourceAssetKind::Theme {
                out.push(SourceThemeEntry {
                    name: asset.name,
                    source_id: status.record.id.clone(),
                    adapter_display: adapter.display_name().to_string(),
                });
            }
        }
    }
    out
}

/// Strip the `native:` override prefix (§11.3 rule 2): `native:<name>` skips
/// the external-source layer and reaches the built-in assets directly.
pub fn strip_native_override(name: &str) -> &str {
    name.strip_prefix("native:").unwrap_or(name)
}
