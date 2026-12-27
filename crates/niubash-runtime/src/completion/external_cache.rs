// Dynamic and parsed bash-completion cache types and path helpers extracted
// from `completion/external.rs` (niubash#894).

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use super::DynamicCommand;
use crate::path_utils::shell_home_dir;

/// On-disk representation of a single cached dynamic query.
/// File path: `<cache_dir>/<hashed_cache_key>.toml` (see [`CacheKey`]).
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct DiskCache {
    /// The sub-process command + args that produced these values (for reference).
    pub(super) source_cmd: String,
    /// niubash#845: the full [`CacheKey`] identity that produced this
    /// entry. A read whose identity differs is a miss, never a serve:
    /// before this field existed the file name was the only key, and
    /// it omitted the args, so colliding specs shared one entry.
    /// Entries written before #845 carry the empty string and are
    /// regenerated once.
    #[serde(default)]
    pub(super) cache_identity: String,
    /// niubash#845: the resolved tool path that produced this entry.
    /// A different resolved path (the session PATH moved, a shadowing
    /// install appeared) is a different tool identity — stale, even
    /// when the mtimes happen to agree.
    #[serde(default)]
    pub(super) tool_path: Option<String>,
    /// Seconds since Unix epoch when this file was written.
    pub(super) written_secs: u64,
    /// Optional TTL in seconds; 0 means "use mtime only".
    #[serde(default)]
    pub(super) ttl_secs: u64,
    /// Unix epoch seconds of the tool binary's mtime at write time.
    /// `None` when the binary could not be located.
    #[serde(default)]
    pub(super) tool_mtime_secs: Option<u64>,
    /// The candidate values.
    pub(super) values: Vec<String>,
}

impl DiskCache {
    /// Returns true when the on-disk entry is stale and should be regenerated.
    pub(super) fn is_stale(&self, tool_path: Option<&Path>) -> bool {
        // niubash#845: tool identity first — the entry answers for
        // exactly the resolved path recorded at write time.
        if self.tool_path.as_deref()
            != tool_path
                .map(|path| path.to_string_lossy().into_owned())
                .as_deref()
        {
            return true;
        }
        // TTL check (only when ttl_secs > 0)
        if self.ttl_secs > 0 {
            let now = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            if now.saturating_sub(self.written_secs) > self.ttl_secs {
                return true;
            }
        }
        // mtime check
        if let Some(tool_path) = tool_path {
            if let Ok(meta) = std::fs::metadata(tool_path) {
                if let Ok(mtime) = meta.modified() {
                    let mtime_secs = mtime
                        .duration_since(SystemTime::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    return self.tool_mtime_secs != Some(mtime_secs);
                }
            }
        }
        false
    }
}

/// niubash#845: the ONE key every dynamic-completion cache layer
/// (memory, disk file name, disk entry validation) keys on. Before
/// this type existed the key was `format!("{command}::{cmd}")` — it
/// omitted the args (two `takes_value` flags sharing a tool with
/// different args collided for the whole session), the TTL, and the
/// tool identity (a ttl-less entry survived binary upgrades forever
/// whenever `which_tool` missed). Every input that can change the
/// answer is in this struct; nothing else is consulted.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct CacheKey {
    /// The command whose definition declared the dynamic source.
    pub(super) owner_command: String,
    /// The tool to run.
    pub(super) cmd: String,
    /// The tool's args, verbatim and in order.
    pub(super) args: Vec<String>,
    /// The declared TTL (`None` = mtime-only freshness).
    pub(super) ttl_secs: Option<u64>,
    /// The resolved tool path under the session PATH (identity, not
    /// just fingerprint: the same name resolved elsewhere is a
    /// different tool).
    pub(super) tool_path: Option<PathBuf>,
}

impl CacheKey {
    pub(super) fn new(
        owner_command: &str,
        spec: &DynamicCommand,
        tool_path: Option<PathBuf>,
    ) -> Self {
        Self {
            owner_command: owner_command.to_string(),
            cmd: spec.cmd.clone(),
            args: spec.args.clone(),
            ttl_secs: spec.cache_ttl_secs,
            tool_path,
        }
    }

    /// Canonical identity string: the mem-cache key and the value
    /// stored in (and required of) every disk entry.
    pub(super) fn identity(&self) -> String {
        format!(
            "{}::{}::{}::{}::{}",
            self.owner_command,
            self.cmd,
            self.args.join("\u{1f}"),
            self.ttl_secs
                .map(|ttl| ttl.to_string())
                .unwrap_or_else(|| "-".to_string()),
            self.tool_path
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default(),
        )
    }

    /// Disk file name for this key: a hash of the identity, so two
    /// identities can never collide through filename sanitisation.
    pub(super) fn filename(&self) -> String {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.identity().hash(&mut hasher);
        format!("dyn-{:016x}.toml", hasher.finish())
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// In-memory cache (warm after first hit per session)
// ─────────────────────────────────────────────────────────────────────────────

pub(super) struct MemEntry {
    pub(super) values: Vec<String>,
    /// mtime secs of tool binary when loaded (mirrors DiskCache)
    pub(super) tool_mtime_secs: Option<u64>,
    /// niubash#845: absolute expiry (epoch secs) from the declared
    /// TTL, `None` for mtime-only entries. Before this field existed
    /// the mem cache ignored `cache_ttl_secs` entirely — the disk
    /// layer honored it, the warm layer served the values for the
    /// whole session.
    pub(super) expires_at_secs: Option<u64>,
}

impl MemEntry {
    /// Fresh at `now_secs` against the tool's current mtime: the TTL
    /// must not have run out AND the tool must not have changed.
    pub(super) fn is_fresh(&self, now_secs: u64, current_tool_mtime_secs: Option<u64>) -> bool {
        if let Some(expires_at) = self.expires_at_secs {
            if now_secs >= expires_at {
                return false;
            }
        }
        match (current_tool_mtime_secs, self.tool_mtime_secs) {
            (Some(current), Some(cached)) => current == cached,
            _ => true,
        }
    }
}

/// Resolve the directory used to store dynamic completion caches.
///
/// Priority:
///   1. `NIU_COMPLETION_CACHE_DIR` environment variable
///   2. `~/.niubash/completions/cache`
///
/// niubash#841: the pre-rename location is never written anymore;
/// it stays readable through [`legacy_cache_dir`] so caches written
/// by older builds keep working.
pub(crate) fn resolve_cache_dir() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("NIU_COMPLETION_CACHE_DIR") {
        let p = PathBuf::from(dir);
        if !p.exists() {
            let _ = std::fs::create_dir_all(&p);
        }
        return Some(p);
    }
    let base = shell_home_dir()?
        .join(".niubash")
        .join("completions")
        .join("cache");
    if !base.exists() {
        let _ = std::fs::create_dir_all(&base);
    }
    Some(base)
}

/// The pre-rename cache directory (niubash#841): read-only fallback
/// for entries the primary directory does not have. Consulted on
/// reads, never written to, and never created.
///
/// Priority:
///   1. `WINSH_COMPLETION_CACHE_DIR` environment variable
///   2. `~/.winsh/completions/cache`
pub(super) fn legacy_cache_dir() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("WINSH_COMPLETION_CACHE_DIR") {
        return Some(PathBuf::from(dir));
    }
    shell_home_dir().map(|home| home.join(".winsh").join("completions").join("cache"))
}

/// niubash#845: the `.parsed.toml` cache file for a bash completion
/// source, keyed on the FULL source path (hashed), not the stem:
/// `_foo.bash` in directory A and directory B used to share one
/// `<stem>.parsed.toml`, so whichever directory parsed first served
/// its definition for both.
pub(super) fn parsed_cache_file(cache_dir: &Path, bash_path: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let stem = bash_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown")
        .trim_start_matches('_');
    let canonical = std::fs::canonicalize(bash_path).unwrap_or_else(|_| bash_path.to_path_buf());
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    canonical.to_string_lossy().hash(&mut hasher);
    cache_dir.join(format!("{}-{:016x}.parsed.toml", stem, hasher.finish()))
}

/// The source-mtime header a parsed cache file carries (a TOML
/// comment, so the file still parses as a bare `CommandDef`).
pub(super) fn parsed_cache_mtime_header(bash_mtime_secs: u64) -> String {
    format!("# niu-bash-source-mtime: {}", bash_mtime_secs)
}

/// The stored source mtime a parsed cache file records, if any.
pub(super) fn parsed_cache_stored_mtime(contents: &str) -> Option<u64> {
    contents
        .lines()
        .next()?
        .strip_prefix("# niu-bash-source-mtime: ")?
        .trim()
        .parse()
        .ok()
}

/// niubash#845: a parsed cache is fresh only when the stored source
/// mtime EQUALS the source's current mtime. The pre-fix comparison
/// was `cache_file_mtime >= bash_mtime` — a source re-materialized
/// with an OLDER mtime (git checkout of an older revision, `cp -p`)
/// kept the stale parse trusted indefinitely, because the cache file
/// (written later) always compared newer.
pub(super) fn parsed_cache_fresh(stored_mtime: Option<u64>, bash_mtime: Option<u64>) -> bool {
    matches!((stored_mtime, bash_mtime), (Some(stored), Some(current)) if stored == current)
}
