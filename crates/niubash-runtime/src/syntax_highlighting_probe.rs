//! Path probing, directory listing cache, and word unquoting helpers for
//! [`super::NiubashSyntaxHighlighter`].

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime};

use rubash::api::Session;

use super::SyntaxKind;
use crate::completion::completer::path_index_name;
use crate::path_utils::{
    resolve_logical_shell_path, shell_home_dir, shell_path_to_host_path, split_shell_path_list,
};

/// A name that could resolve through PATH: bare words only — anything with
/// a path separator or drive colon is a path the `path_kind` arm handles.
/// A name the PATH probes may look up: never one with a `/` (that is a
/// path, not a command name). `\\` and `:` are path syntax only on
/// Windows; on POSIX hosts they are ordinary filename bytes, and a PATH
/// executable such as `acme:task` must stay a known command now that the
/// editor build no longer seeds every PATH name.
pub(super) fn probe_eligible(command: &str) -> bool {
    !command.is_empty()
        && !command
            .chars()
            .any(|ch| ch == '/' || (cfg!(windows) && matches!(ch, '\\' | ':')))
}

pub(super) fn process_env_fingerprint() -> String {
    let mut fingerprint = String::new();
    for key in ["PATH", "PATHEXT"] {
        if let Ok(value) = std::env::var(key) {
            fingerprint.push_str(&value);
        }
        fingerprint.push('\u{1e}');
    }
    fingerprint
}

/// Native directories a shell PATH resolves to. On Windows each entry goes
/// through the engine's translator so root-mapped logical directories
/// (`/usr/bin` under the shell root) reach their real backing directory.
pub(super) fn env_path_dirs(env_vars: &HashMap<String, String>) -> Vec<PathBuf> {
    let Some(path) = env_vars.get("PATH") else {
        return Vec::new();
    };
    split_shell_path_list(path)
        .iter()
        .flat_map(|entry| {
            if cfg!(windows) {
                Session::resolve_shell_path_process_entries_from_env(entry, env_vars)
            } else {
                vec![PathBuf::from(entry)]
            }
        })
        .collect()
}

/// Candidate suffixes appended to a bare command name: every PATHEXT entry
/// plus the extensionless name itself. Unix resolves only the bare name.
pub(super) fn probe_extensions(pathext: Option<&str>) -> Vec<String> {
    if !cfg!(windows) {
        return vec![String::new()];
    }
    let mut extensions: Vec<String> = pathext
        .unwrap_or(".COM;.EXE;.BAT;.CMD")
        .split(';')
        .filter(|ext| !ext.is_empty())
        .map(str::to_string)
        .collect();
    extensions.push(String::new());
    extensions
}

/// The PATH-image key: exactly the inputs the probe's resolution
/// depends on — PATH, PATHEXT, and the engine's serialized `hash`
/// table (its mutation is the signal that resolution moved while PATH
/// stood still, niubash#574). Any of them moving rebuilds the image;
/// unrelated environment churn does not (niubash#1208).
#[cfg(test)]
pub(super) fn path_index_key(env_vars: &HashMap<String, String>) -> String {
    path_index_key_from(
        env_vars.get("PATH").map(String::as_str),
        env_vars.get("PATHEXT").map(String::as_str),
        env_vars.get("__RUBASH_HASH_TABLE").map(String::as_str),
    )
}

/// [`path_index_key`] from its three inputs. The hash table enters only
/// through [`hash_table_locations`]: the remembered name -> location
/// pairs, which are what a `hash -p` / `-d` / `-r` moves.
pub(super) fn path_index_key_from(
    path: Option<&str>,
    pathext: Option<&str>,
    hash_table: Option<&str>,
) -> String {
    let mut key = String::new();
    for value in [path, pathext] {
        if let Some(value) = value {
            key.push_str(value);
        }
        key.push('\u{1e}');
    }
    if let Some(table) = hash_table {
        key.push_str(&hash_table_locations(table));
    }
    key.push('\u{1e}');
    key
}

/// The engine's serialized `hash` table reduced to its sorted
/// `name=location` pairs. Each entry also carries a hit count, an
/// insertion sequence and a check-dot flag, and every execution of a
/// hashed command bumps its hit count (GNU hashlib.c hash_search:
/// `times_found++`); the entries are also emitted in a `HashMap`'s
/// per-instance iteration order. Keyed on the raw value, the PATH image
/// was therefore rebuilt — one read_dir per PATH directory — on the first
/// command-position keystroke after nearly every command line, although
/// a hit count can never change which file a name resolves to. An entry
/// without the field separator (an unknown future encoding) is kept
/// whole, so the key degrades to the old rebuild-happy behavior instead
/// of going stale.
pub(super) fn hash_table_locations(table: &str) -> String {
    // rubash executor/markers.rs: DATA_DOLLAR joins entries,
    // HASH_ENV_FIELD_SEP (SUBSCRIPT_CARRIER) splits an entry's fields.
    const ENTRY_SEP: char = '\u{1f}';
    const FIELD_SEP: char = '\u{1e}';
    let mut entries: Vec<&str> = table
        .split(ENTRY_SEP)
        .filter(|entry| !entry.is_empty())
        .map(|entry| entry.split(FIELD_SEP).next().unwrap_or(entry))
        .collect();
    entries.sort_unstable();
    entries.join("\u{1f}")
}

/// Name-matching form for the static command seed. Windows resolves
/// command names case-insensitively; POSIX hosts, like GNU bash's
/// `find_user_command` over a case-sensitive file system, do not.
pub(super) fn fold_command_name(name: &str) -> String {
    if cfg!(windows) {
        name.to_ascii_lowercase()
    } else {
        name.to_string()
    }
}

/// [`fold_command_name`] equality without allocating.
pub(super) fn command_names_match(left: &str, right: &str) -> bool {
    if cfg!(windows) {
        left.eq_ignore_ascii_case(right)
    } else {
        left == right
    }
}

/// Scan `dirs` once and collect the name of every regular file — the
/// image [`CommandProbe::lookup_index`] answers from. The file test
/// mirrors the walked probe it replaces (a regular file, symlinks
/// followed), so the indexed answer equals the walked answer for
/// every name; only the cost changes, from one directory walk per
/// unmemoized name to one scan per PATH (niubash#1208).
pub(super) fn build_path_index(dirs: &[PathBuf]) -> HashSet<String> {
    let mut names = HashSet::new();
    let mut seen: HashSet<&PathBuf> = HashSet::new();
    for dir in dirs {
        if !seen.insert(dir) {
            continue;
        }
        // An empty PATH entry means the current directory, as in the
        // walked probe (an empty dir joins to the bare name).
        let dir = if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            dir.as_path()
        };
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let is_file = match entry.file_type() {
                Ok(kind) if kind.is_file() => true,
                // `DirEntry::metadata` does not follow symlinks (it is
                // `symlink_metadata`); resolve the target through
                // `fs::metadata` instead. A dangling link errors and
                // stays out of the index (niubash#1331).
                Ok(kind) if kind.is_symlink() => std::fs::metadata(entry.path())
                    .map(|meta| meta.is_file())
                    .unwrap_or(false),
                _ => false,
            };
            if is_file {
                if let Some(name) = entry.file_name().to_str() {
                    names.insert(path_index_name(name));
                }
            }
        }
    }
    names
}

pub(super) fn contains_variable(word: &str) -> bool {
    let mut chars = word.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '$' {
            match chars.peek() {
                Some('{') | Some('_') => return true,
                Some(next) if next.is_ascii_alphabetic() => return true,
                _ => {}
            }
        }
    }
    false
}

pub(super) fn path_kind(word: &str, tmp_base: &Path) -> Option<SyntaxKind> {
    // niubash#628: ask the engine's special-path registry before the
    // existence check. Simulated paths have no filesystem presence
    // (the enclave's physical /dev is an empty dir, /proc has no
    // physical counterpart at all), so the existence check can only
    // ever miss them — at command position they fell through to
    // UnknownToken and rendered red. A registry hit settles the word
    // as a path directly; a miss falls through to the existence
    // check unchanged, so genuinely nonexistent ordinary paths are
    // still marked (the registry only prevents false reds, it does
    // not disarm the check).
    if is_simulated_path(word) {
        return Some(SyntaxKind::Path);
    }
    let path = resolve_path(word, tmp_base);
    if path.exists() {
        return Some(SyntaxKind::Path);
    }
    if path_prefix_exists(&path) {
        return Some(SyntaxKind::PathPrefix);
    }
    None
}

/// Whether `word` spells a path the engine serves from simulation
/// rather than the filesystem, per the special-path registry
/// (rubash::special_paths) — the same classification the open points
/// use. Covers the classified spellings themselves (`/dev/null`,
/// `/dev/fd/3`, `/dev/tcp/host/port`, `/proc/self/status`, ...) plus
/// the simulated namespaces' directory spellings (`/proc`,
/// `/proc/self`, `/dev/fd`, ...), which the registry's enumeration
/// faces answer for.
pub(super) fn is_simulated_path(word: &str) -> bool {
    let word = shell_unescape_word(word.trim_matches(|ch| matches!(ch, '\'' | '"' | ')' | '(')));
    let normalized = word.replace('\\', "/");
    if rubash::special_paths::classify_special_path(&normalized)
        != rubash::special_paths::SpecialPathClass::Filesystem
    {
        return true;
    }
    let trimmed = normalized.trim_end_matches('/');
    if rubash::special_paths::synthetic_proc_dir_entries(trimmed).is_some() {
        return true;
    }
    if trimmed == "/dev" {
        return true;
    }
    if let Some(name) = trimmed.strip_prefix("/dev/") {
        return rubash::special_paths::special_dev_entries()
            .iter()
            .any(|(entry, is_dir)| *is_dir && *entry == name);
    }
    false
}

pub(super) fn resolve_path(word: &str, tmp_base: &Path) -> PathBuf {
    let word = shell_unescape_word(word.trim_matches(|ch| matches!(ch, '\'' | '"' | ')' | '(')));
    let expanded = if word == "~" {
        shell_home_dir()
    } else if let Some(rest) = word.strip_prefix("~/").or_else(|| word.strip_prefix("~\\")) {
        shell_home_dir().map(|home| home.join(shell_path_to_host_path(rest)))
    } else {
        None
    };

    let path = expanded
        .or_else(|| resolve_logical_shell_path(&word, tmp_base))
        .unwrap_or_else(|| PathBuf::from(word));
    if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    }
}

pub(super) fn path_prefix_exists(path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if file_name.is_empty() {
        return false;
    }

    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let Some(names) = dir_entry_names(parent) else {
        return false;
    };
    // `names` is sorted bytewise, so every name with this prefix sits at
    // or after the first name not less than it: one binary search
    // instead of a walk over the whole directory.
    let first = names.partition_point(|candidate| candidate.as_str() < file_name);
    names
        .get(first)
        .is_some_and(|candidate| candidate.starts_with(file_name))
}

/// Cached directory listings behind [`path_prefix_exists`]. Every paint
/// re-classifies every argument word, and a word that is not an existing
/// path (`commit` in `git commit`) used to cost one full `read_dir` of its
/// parent per word per keystroke — tens of thousands of entries per key in
/// a large checkout. A listing is reused while the directory's mtime is
/// unchanged (entry creation, removal and rename all move it on ext4,
/// APFS, NTFS, ...).
pub(super) struct DirListing {
    modified: SystemTime,
    names: Arc<Vec<String>>,
}

pub(super) static DIR_LISTINGS: LazyLock<Mutex<HashMap<PathBuf, DirListing>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Real directory scans [`dir_entry_names`] performed, per directory —
/// caching evidence for the tests. Per directory, so a test that counts
/// its own fixture is not disturbed by tests scanning in parallel.
#[cfg(all(test, unix))]
static DIR_LISTING_SCANS: LazyLock<Mutex<HashMap<PathBuf, usize>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Listings kept at most; past it the cache starts over.
const DIR_LISTING_CAP: usize = 64;

/// A directory modified this recently may be modified again inside the
/// same timestamp tick on a coarse-mtime file system (FAT: 2 s, HFS+ and
/// some network mounts: 1 s), which a cached listing could not notice;
/// such a listing serves its own paint and is not kept (git's
/// "racy clean" rule).
const DIR_LISTING_RACY_WINDOW: Duration = Duration::from_secs(2);

#[cfg(all(test, unix))]
pub(crate) fn dir_listing_scan_count(dir: &Path) -> usize {
    DIR_LISTING_SCANS
        .lock()
        .map(|scans| scans.get(dir).copied().unwrap_or(0))
        .unwrap_or(0)
}

pub(super) fn dir_entry_names(dir: &Path) -> Option<Arc<Vec<String>>> {
    let modified = std::fs::metadata(dir).and_then(|meta| meta.modified()).ok();
    if let Some(modified) = modified {
        if let Ok(cache) = DIR_LISTINGS.lock() {
            if let Some(listing) = cache.get(dir) {
                if listing.modified == modified {
                    return Some(Arc::clone(&listing.names));
                }
            }
        }
    }
    let entries = std::fs::read_dir(dir).ok()?;
    #[cfg(all(test, unix))]
    if let Ok(mut scans) = DIR_LISTING_SCANS.lock() {
        *scans.entry(dir.to_path_buf()).or_insert(0) += 1;
    }
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
        .collect();
    names.sort_unstable();
    let names = Arc::new(names);
    if let Some(modified) = modified {
        let settled = SystemTime::now()
            .duration_since(modified)
            .map(|age| age >= DIR_LISTING_RACY_WINDOW)
            .unwrap_or(false);
        if settled {
            if let Ok(mut cache) = DIR_LISTINGS.lock() {
                if cache.len() >= DIR_LISTING_CAP && !cache.contains_key(dir) {
                    cache.clear();
                }
                cache.insert(
                    dir.to_path_buf(),
                    DirListing {
                        modified,
                        names: Arc::clone(&names),
                    },
                );
            }
        }
    }
    Some(names)
}

pub(super) fn unquote_word(word: &str) -> String {
    if word.len() >= 2 {
        let bytes = word.as_bytes();
        if (bytes[0] == b'\'' && bytes[word.len() - 1] == b'\'')
            || (bytes[0] == b'"' && bytes[word.len() - 1] == b'"')
        {
            return shell_unescape_word(&word[1..word.len() - 1]);
        }
    }
    shell_unescape_word(word)
}

pub(super) fn shell_unescape_word(word: &str) -> String {
    let mut value = String::new();
    let mut escaped = false;
    let mut chars = word.chars().peekable();
    while let Some(ch) = chars.next() {
        if escaped {
            value.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' {
            if cfg!(windows) {
                match chars.peek().copied() {
                    Some(next) if !is_shell_escape_target(next) => {
                        value.push(ch);
                        continue;
                    }
                    Some(_) => {}
                    None => {
                        value.push(ch);
                        continue;
                    }
                }
            }
            escaped = true;
            continue;
        }
        value.push(ch);
    }
    if escaped {
        value.push('\\');
    }
    value
}

pub(super) fn is_shell_escape_target(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '\\' | '\''
                | '"'
                | '$'
                | '`'
                | '!'
                | '&'
                | '|'
                | ';'
                | '<'
                | '>'
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '*'
                | '?'
                | '#'
        )
}
