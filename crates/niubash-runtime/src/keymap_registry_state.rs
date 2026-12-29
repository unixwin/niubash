// Runtime state persistence and global registry publish helpers.
// Included from `keymap_registry.rs` (niubash#894 split).

/// Where the runtime state file lives: `~/.niubash/state.json`.
///
/// `None` when no home directory resolves at all (niubash#843):
/// the old fallback fabricated `./.niubash/state.json` under the
/// process cwd, leaking runtime state into whatever directory the
/// user happened to launch from. Callers skip persistence in that
/// case — the registry still lives in-process.
pub fn state_path() -> Option<PathBuf> {
    state_path_for(crate::path_utils::shell_home_dir())
}

/// [`state_path`] against an explicit home resolution (the test seam).
fn state_path_for(home: Option<PathBuf>) -> Option<PathBuf> {
    home.map(|home| home.join(".niubash").join("state.json"))
}

/// Load the persisted state; a missing or corrupt file is simply
/// "no state" (it is rebuilt at the next editor build).
pub fn load_state_from(path: &std::path::Path) -> Option<KeymapState> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// Persist the state (best effort: state is a cache, never a reason
/// to fail a build).
pub fn save_state_to(path: &std::path::Path, state: &KeymapState) {
    let Ok(text) = serde_json::to_string_pretty(state) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

static CURRENT: Mutex<Option<KeymapRegistry>> = Mutex::new(None);

/// The registry of the most recent editor build in this process.
pub fn current_registry() -> Option<KeymapRegistry> {
    CURRENT.lock().ok().and_then(|slot| slot.clone())
}

/// Publish a freshly built registry: keep it in-process, fold the
/// persisted reminded set in, persist the new snapshot (with every
/// current record marked reminded — its problem has now been
/// surfaced), and return the reminder lines for the problems that are
/// new in this build. Records that vanish from the build vanish from
/// the state with them; if the same triple reappears later it is new
/// again and reminds again.
pub fn publish(registry: KeymapRegistry) -> Vec<String> {
    match state_path() {
        Some(path) => publish_at(&path, registry),
        None => {
            // niubash#843: no home directory — keep the registry
            // in-process only and skip persistence entirely (never
            // ./state.json in the process cwd). Every dropped record
            // is new in this build, so the notices are the full set.
            if let Ok(mut slot) = CURRENT.lock() {
                *slot = Some(registry.clone());
            }
            static WARNED: std::sync::atomic::AtomicBool =
                std::sync::atomic::AtomicBool::new(false);
            if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                eprintln!(
                    "niubash: no home directory resolved; keymap state will not be persisted"
                );
            }
            startup_notices(&registry.dropped)
        }
    }
}

/// [`publish`] against an explicit state path (the test seam).
pub fn publish_at(path: &std::path::Path, registry: KeymapRegistry) -> Vec<String> {
    if let Ok(mut slot) = CURRENT.lock() {
        *slot = Some(registry.clone());
    }
    let previous = load_state_from(path);
    let reminded: HashSet<(String, DroppedReason, Option<String>)> = previous
        .as_ref()
        .map(|state| {
            state
                .dropped
                .iter()
                .filter(|bind| bind.reminded)
                .map(|bind| bind.triple())
                .collect()
        })
        .unwrap_or_default();
    let mut dropped = registry.dropped.clone();
    for bind in &mut dropped {
        bind.reminded = reminded.contains(&bind.triple());
    }
    let new_dropped: Vec<DroppedBind> = dropped
        .iter()
        .filter(|bind| !bind.reminded)
        .cloned()
        .collect();
    let notices = startup_notices(&new_dropped);
    for bind in &mut dropped {
        bind.reminded = true;
    }
    let mut state = KeymapState::from(&registry);
    state.dropped = dropped;
    save_state_to(path, &state);
    notices
}
