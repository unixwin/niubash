/// Install an external plugin-manager source. The fetched tree is
/// promoted to `sources/<adapter-id>/` and registered; its assets
/// activate through the ordinary enable/loader flow.
/// A source whose install identity is already registered is refused: this
/// is the imperative verb (`niu plugin source add`); the declarative path
/// ([`install_or_adopt`]) adopts the existing install instead.
pub fn add_source(request: SourceInstallRequest) -> anyhow::Result<SourceRecord> {
    let (record, adopted) = install_or_adopt(request)?;
    if adopted {
        anyhow::bail!(
            "source '{id}' is already registered; remove it first with niu plugin source remove {id}",
            id = record.id
        );
    }
    Ok(record)
}

/// A pinned checksum must never be silently ignored (wt83 #173): when the
/// request pins one and the install identity is already registered, verify
/// the pin against the installed tree — no fetch needed. The registry
/// records no digest (niubash#647), so the tree digest is computed fresh
/// ([`tree_pin_digest`], with the EnabledDir `enabled/` copies validated
/// by [`enabled_copies_intact`]). The fetch path enforces the same rule in
/// `fetch_source_to_staging`.
fn verify_pin_on_adopt(
    record: &SourceRecord,
    request: &SourceInstallRequest,
) -> anyhow::Result<()> {
    if let Some(expected) = request
        .expected_checksum
        .as_deref()
        .map(str::trim)
        .filter(|expected| !expected.is_empty())
    {
        let actual = tree_pin_digest(record)?;
        if !actual.eq_ignore_ascii_case(expected) || !enabled_copies_intact(record)? {
            anyhow::bail!(
                "checksum mismatch for source '{}': expected {}, got {}",
                record.id,
                expected,
                actual
            );
        }
    }
    Ok(())
}

/// Install a source, or **adopt** the existing install when its identity is
/// already registered — the declarative path's answer to "already
/// registered" (§14.6.3): `niu plugin add <target>` on an installed source
/// must declare it in the spec, never dead-end on the imperative refusal
/// above. Identity is, in order: the install id derivable without fetching
/// (explicit id, manager id, or the origin tail for a kind-pinned entry),
/// the recorded origin, and finally the id the fetched tree derives — a
/// duplicate detected only after fetch adopts without a second fetch ever
/// promoting. Returns the record plus `true` when an existing install was
/// adopted (nothing fetched into place, nothing written).
pub fn install_or_adopt(request: SourceInstallRequest) -> anyhow::Result<(SourceRecord, bool)> {
    // niubash#178: refuse BEFORE any fetch/promotion — an install whose
    // registry write would be refused must not leave a half-installed tree
    // (or a misleading "directory already exists" on the later retry).
    if let Some(corruption) = registry_corruption() {
        preserve_and_warn_corrupt_registry(&corruption);
        anyhow::bail!(
            "cannot install: plugin source registry {} fails to parse ({}) and the \
             install would not be registrable; fix or remove the file (original \
             preserved at {}) and retry",
            registry_path().display(),
            corruption.error,
            corrupt_registry_backup_path().display()
        );
    }
    // niubash#889: same refuse-before-fetch shape — a registry already
    // carrying a duplicate id cannot be written back (the uniqueness
    // gate in write_source_registry), so an install into it would
    // promote a tree it can never register. `remove` is the resolution
    // path: it drops every record carrying the id.
    if let Some(duplicate) = duplicate_source_id(&read_source_registry()) {
        anyhow::bail!(
            "cannot install: plugin source registry {} carries duplicate \
             source id '{duplicate}' and the install would not be registrable; \
             remove the duplicate with niu plugin source remove {duplicate} \
             and retry",
            registry_path().display()
        );
    }
    // Cheap pre-checks (no fetch): derived id, then recorded origin.
    if let Some(kind) = request.adapter.as_deref() {
        if let Some(adapter) = super::descriptors::adapter_for(kind) {
            if let Ok(id) = super::descriptors::derive_install_id(
                adapter,
                &request.origin,
                request.id.as_deref(),
            ) {
                if let Some(record) = registered_by_id(&id) {
                    verify_pin_on_adopt(&record, &request)?;
                    return Ok((record, true));
                }
            }
        }
    }
    if let Some(record) = read_source_registry()
        .into_iter()
        .find(|record| record.url.trim() == request.origin.trim())
    {
        verify_pin_on_adopt(&record, &request)?;
        return Ok((record, true));
    }

    let fetched = fetch_source_to_staging(&request)?;
    let id = fetched.id.clone();
    // The fetch detected/derived an identity that is already registered:
    // drop the staging tree and adopt the existing install. The fetched
    // tree passed the pin; the registered tree did not come from this
    // fetch, so the pin is checked against the installed tree too —
    // adopting a different tree under a matching pin would be the same
    // silent-ignore lie.
    if let Some(record) = registered_by_id(&id) {
        verify_pin_on_adopt(&record, &request)?;
        let _ = remove_tree_if_present(&fetched.staging);
        return Ok((record, true));
    }
    let dest = sources_root().join(&id);
    if dest.exists() {
        anyhow::bail!("directory {} already exists", dest.display());
    }
    promote_staging(&fetched.staging, &dest)?;

    let record = SourceRecord {
        id: id.clone(),
        adapter: fetched.adapter.id().to_string(),
        url: request.origin.trim().to_string(),
        ref_name: request
            .ref_name
            .clone()
            .unwrap_or_else(|| LOCAL_ORIGIN_REF.to_string()),
        version: fetched.version,
        path: dest,
        license: fetched.adapter.license().to_string(),
        installed_at: now_timestamp(),
        commit_sha: fetched.commit_sha,
        previous: None,
        spec_enabled: None,
        spec_theme: None,
    };
    let mut registry = read_source_registry();
    registry.push(record.clone());
    write_source_registry(&registry)?;
    Ok((record, false))
}
