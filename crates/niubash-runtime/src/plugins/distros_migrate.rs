/// Outcome of [`migrate_legacy_distros`]: what the one-shot bridge moved.
#[derive(Debug, Clone)]
pub struct DistroMigrationReport {
    /// The legacy registry file, renamed aside (present iff one existed).
    pub registry_backup: Option<PathBuf>,
    /// Names of imported collections whose manifest was converted.
    pub collections: Vec<String>,
    /// Legacy manifest files renamed aside after conversion.
    pub manifest_backups: Vec<PathBuf>,
    /// Legacy manifests left in place, with the reason (never guessed at).
    pub skipped: Vec<String>,
}

/// One-time migration from the pre-1.5.0 TOML distro data: the registry
/// (`registry.toml` → `registry.json`) and every imported collection's
/// manifest (`niu-collection.toml` → `niu-collection.json`). This is the
/// ONLY code that still reads the TOML forms — the runtime never does
/// (the same one-shot pattern as `niu config migrate` on the config
/// face). Converted legacy files are renamed to
/// `<name>.migrated-<UTC timestamp>`, never deleted. When there is no
/// legacy data this returns `Ok(None)`; a legacy registry that does not
/// parse refuses the whole migration before anything on disk changes;
/// a single unconvertible manifest is skipped and named in the report
/// while the rest still migrate.
pub fn migrate_legacy_distros() -> anyhow::Result<Option<DistroMigrationReport>> {
    let root = distros_root();
    let legacy_registry_path = root.join(LEGACY_DISTRO_REGISTRY);

    // Parse the legacy registry first: a registry niu cannot read
    // refuses the whole migration with everything left untouched.
    let legacy_registry_text = match fs::read_to_string(&legacy_registry_path) {
        Ok(text) => Some(text),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => {
            return Err(err)
                .with_context(|| format!("could not read {}", legacy_registry_path.display()))
        }
    };
    let mut records: Vec<DistroRecord> = Vec::new();
    if let Some(text) = &legacy_registry_text {
        #[derive(Deserialize)]
        struct LegacyRegistry {
            #[serde(default)]
            distro: Vec<DistroRecord>,
        }
        records = toml::from_str::<LegacyRegistry>(text)
            .with_context(|| {
                format!(
                    "could not parse {} — fix or remove the file by hand; \
                     niu never rewrites a registry it cannot read",
                    legacy_registry_path.display()
                )
            })?
            .distro;
    }

    // Candidate trees: the registry's records, plus any stray imported
    // tree still carrying a legacy manifest (a tree whose record was
    // lost must not strand its manifest either).
    let mut trees: Vec<PathBuf> = records.iter().map(|record| record.path.clone()).collect();
    if let Ok(entries) = fs::read_dir(&root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir()
                && path.join(LEGACY_COLLECTION_MANIFEST).is_file()
                && !trees.contains(&path)
            {
                trees.push(path);
            }
        }
    }
    if legacy_registry_text.is_none() && trees.is_empty() {
        return Ok(None);
    }

    // Merge into the JSON registry: records already there win by name,
    // legacy records they do not know are carried over.
    if !records.is_empty() {
        let mut merged = read_distro_registry();
        for record in records {
            if !merged.iter().any(|existing| existing.name == record.name) {
                merged.push(record);
            }
        }
        write_distro_registry(&merged)?;
    }

    let mut report = DistroMigrationReport {
        registry_backup: None,
        collections: Vec::new(),
        manifest_backups: Vec::new(),
        skipped: Vec::new(),
    };
    for tree in &trees {
        let legacy_manifest = tree.join(LEGACY_COLLECTION_MANIFEST);
        let Ok(text) = fs::read_to_string(&legacy_manifest) else {
            continue;
        };
        match convert_legacy_manifest(&text) {
            Ok((name, json)) => {
                fs::write(tree.join(COLLECTION_MANIFEST), json)?;
                report
                    .manifest_backups
                    .push(rename_legacy_file(&legacy_manifest)?);
                report.collections.push(name);
            }
            Err(err) => {
                report
                    .skipped
                    .push(format!("{}: {err:#}", legacy_manifest.display()));
            }
        }
    }
    if legacy_registry_text.is_some() {
        report.registry_backup = Some(rename_legacy_file(&legacy_registry_path)?);
    }
    Ok(Some(report))
}

/// Convert one legacy TOML collection manifest to its JSON form,
/// validated through the same rules as a live manifest. The conversion
/// goes through `toml::Value` so fields this build does not model
/// survive the move untouched.
fn convert_legacy_manifest(text: &str) -> anyhow::Result<(String, String)> {
    let collection: Collection =
        toml::from_str(text).context("parsing the legacy collection manifest")?;
    let collection = validate_manifest(collection)?;
    let value: toml::Value =
        toml::from_str(text).context("parsing the legacy collection manifest")?;
    let mut json =
        serde_json::to_string_pretty(&value).context("serializing the collection manifest")?;
    json.push('\n');
    Ok((collection.name, json))
}

/// Rename a converted legacy file aside: `<name>.migrated-<UTC stamp>`
/// (the same backup shape as `config::migrate_legacy_config`). Shared by
/// the sibling one-shot migrations (`spec::migrate_legacy_spec`,
/// `sources::migrate_legacy_source_registry`) so every pre-1.5.0 TOML
/// face is set aside under the one backup shape.
pub(super) fn rename_legacy_file(path: &Path) -> anyhow::Result<PathBuf> {
    let stamp = legacy_stamp();
    let mut candidate = PathBuf::from(format!("{}.migrated-{stamp}", path.display()));
    let mut suffix = 1u32;
    while candidate.exists() {
        candidate = PathBuf::from(format!("{}.migrated-{stamp}-{suffix}", path.display()));
        suffix += 1;
    }
    fs::rename(path, &candidate).with_context(|| {
        format!(
            "could not rename {} to {}",
            path.display(),
            candidate.display()
        )
    })?;
    Ok(candidate)
}

/// UTC timestamp shaped for a filename: `YYYYMMDD-HHMMSSZ`
/// (same shape as the config migrate's stamp).
fn legacy_stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Howard Hinnant's days-from-civil inverse (proleptic Gregorian).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + i64::from(m <= 2);
    (year, m as u32, d as u32)
}
