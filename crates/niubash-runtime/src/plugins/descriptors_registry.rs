/// Manager adapters only — the list `discover`/`clean`/catalog iterate.
/// The wild file-source fallback is deliberately excluded: `clean` must
/// never treat an arbitrary directory containing shell scripts as an
/// orphaned manager tree (§14.6.2).
static OMB_ADAPTER: DescriptorAdapter = DescriptorAdapter(&MANAGER_DESCRIPTORS[0]);
static BASH_IT_ADAPTER: DescriptorAdapter = DescriptorAdapter(&MANAGER_DESCRIPTORS[1]);
static BASH_COMPLETION_ADAPTER: DescriptorAdapter = DescriptorAdapter(&MANAGER_DESCRIPTORS[2]);
static BPKG_ADAPTER: DescriptorAdapter = DescriptorAdapter(&MANAGER_DESCRIPTORS[3]);
static FILE_SOURCE_ADAPTER: FileSourceAdapter = FileSourceAdapter;

static MANAGER_ADAPTERS: [&'static dyn PluginSourceAdapter; 4] = [
    &OMB_ADAPTER,
    &BASH_IT_ADAPTER,
    &BASH_COMPLETION_ADAPTER,
    &BPKG_ADAPTER,
];

pub fn builtin_source_adapters() -> &'static [&'static dyn PluginSourceAdapter] {
    &MANAGER_ADAPTERS
}

/// Look up an adapter by kind id (`"oh-my-bash"` … or `"file"`).
pub fn adapter_for(kind: &str) -> Option<&'static dyn PluginSourceAdapter> {
    if kind == "file" {
        return Some(&FILE_SOURCE_ADAPTER);
    }
    builtin_source_adapters()
        .iter()
        .copied()
        .find(|adapter| adapter.id() == kind)
}

/// Detect the owning manager by layout fingerprint (managers only — no
/// wild fallback; used by `clean` for orphan detection).
pub fn detect_source_adapter(root: &Path) -> Option<&'static dyn PluginSourceAdapter> {
    builtin_source_adapters()
        .iter()
        .copied()
        .find(|adapter| adapter.detect(root))
}

/// Detect the adapter for an *install*: any known manager first, then the
/// open file-source fallback (a tree with at least one sourceable
/// `*.sh`/`*.bash`). `None` means the tree offers nothing niubash could
/// honestly source.
pub fn detect_adapter_for_install(root: &Path) -> Option<&'static dyn PluginSourceAdapter> {
    if let Some(manager) = detect_source_adapter(root) {
        return Some(manager);
    }
    FILE_SOURCE_ADAPTER
        .detect(root)
        .then_some(&FILE_SOURCE_ADAPTER)
}

/// Derive the install id for a fetched source: an explicit id wins; a
/// one-per-machine manager uses the manager id; per-install shapes (wild
/// file sources, adopted bpkg trees — `per_install_id()`) derive the id
/// from the origin tail (repo / directory name) so each package is its own
/// source.
pub fn derive_install_id(
    adapter: &dyn PluginSourceAdapter,
    origin: &str,
    explicit: Option<&str>,
) -> anyhow::Result<String> {
    if let Some(explicit) = explicit {
        let id = sanitize_source_id(explicit)?;
        return Ok(id);
    }
    if !adapter.per_install_id() {
        return Ok(adapter.id().to_string());
    }
    let tail = origin_tail(origin);
    if tail.is_empty() {
        anyhow::bail!(
            "cannot derive a source id from origin '{origin}'; \
             pass an explicit one with --id <name>"
        );
    }
    sanitize_source_id(&tail)
}

/// Last meaningful path segment of an origin: URL tail (`.git` stripped)
/// or directory name.
fn origin_tail(origin: &str) -> String {
    let trimmed = origin.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    let tail = trimmed
        .rsplit('/')
        .next()
        .unwrap_or(trimmed)
        .trim_end_matches(".git")
        .to_string();
    // Windows path tail (`D:\x\y` or `D:/x/y`).
    let tail = tail.rsplit(['\\', '/']).next().unwrap_or(&tail).to_string();
    tail
}

fn sanitize_source_id(raw: &str) -> anyhow::Result<String> {
    let mut id = String::new();
    let mut last_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            id.push(ch);
            last_dash = false;
        } else if !last_dash {
            id.push('-');
            last_dash = true;
        }
    }
    let id = id.trim_matches(['-', '.']).to_string();
    if id.is_empty() {
        anyhow::bail!("source id '{raw}' has no usable characters");
    }
    Ok(id)
}
