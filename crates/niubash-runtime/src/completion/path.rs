// Path completion for WinSH
// Provides Tab completion for files and directories

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};

use crate::completion::file_colors::FileColors;
use crate::completion::CandidateKind;
use crate::completion::{CompletionContext, CompletionResult};
use anyhow::Result;

#[cfg(test)]
use crate::completion::CompletionBehavior;
#[cfg(test)]
use std::sync::{Arc, Mutex};

#[path = "path_cache.rs"]
mod path_cache;

pub(crate) use path_cache::{entry_is_executable, uncached_listing, ListedKind, EXEC_REFINE_LIMIT};
pub use path_cache::{DirCacheHandle, DirListing, DirListingCache, SessionKey};

/// niubash#747: the virtual filesystem roots. Entries under them are
/// served name + dirent type only — no per-entry metadata, no
/// per-entry style resolution — because their metadata is synthetic
/// and expensive to materialize (on Windows /proc and /dev never
/// reach the walk at all: the simulated-namespace tier answers from
/// the engine registry; on Unix these are the real procfs/sysfs/dev
/// trees the walk would otherwise stat entry by entry).
fn is_virtual_tree(word: &str, base_dir: &Path) -> bool {
    if let Some(dir) = logical_dir_of(word) {
        if is_virtual_root_spelling(&dir) {
            return true;
        }
    }
    is_virtual_host_path(base_dir)
}

fn is_virtual_root_spelling(dir: &str) -> bool {
    matches!(dir, "/proc" | "/sys" | "/dev")
        || dir.starts_with("/proc/")
        || dir.starts_with("/sys/")
        || dir.starts_with("/dev/")
}

#[cfg(unix)]
fn is_virtual_host_path(path: &Path) -> bool {
    ["/proc", "/sys", "/dev"]
        .iter()
        .any(|root| path.starts_with(root))
}

#[cfg(not(unix))]
fn is_virtual_host_path(_path: &Path) -> bool {
    false
}

fn bare_tilde_candidates(word: &str, context: &CompletionContext) -> Option<CompletionResult> {
    let rest = word.strip_prefix('~')?;
    if rest.contains(['/', '\\']) {
        return None;
    }
    let file_colors = context.file_colors.as_ref();
    if rest.is_empty() {
        let candidate = PathCandidate::new(
            ListedKind::Directory,
            "",
            "~",
            None,
            kind_style(file_colors, true, "~"),
        );
        return Some(candidates_result(vec![candidate]));
    }
    let mut candidates: Vec<PathCandidate> = super::sources::default_usernames()
        .into_iter()
        .filter(|user| user.starts_with(rest))
        .map(|user| {
            let name = format!("~{user}");
            let style = kind_style(file_colors, true, &name);
            PathCandidate::new(ListedKind::Directory, "", &name, None, style)
        })
        .collect();
    if candidates.is_empty() {
        return None;
    }
    candidates.sort();
    Some(candidates_result(candidates))
}

/// Path completer
pub struct PathCompleter;

impl PathCompleter {
    /// Complete a path
    pub fn complete(context: &CompletionContext) -> Result<Option<CompletionResult>> {
        let shell_word = context.get_current_shell_word();
        let word = shell_word
            .as_ref()
            .map(|word| word.value.as_str())
            .unwrap_or_default();
        let quote = shell_word.as_ref().and_then(|word| word.quote);
        let directories_only = context
            .get_command_name()
            .as_deref()
            .is_some_and(is_directory_only_command);
        // niubash#1449: handle bare `~` and `~name` (no path separator) before
        // PathQuery treats them as literal entries in the current directory.
        // The token value has lost a leading escape. Keep a literal \~
        // on the ordinary directory walk, even when it names a user.
        let escaped_tilde = shell_word
            .as_ref()
            .is_some_and(|w| w.raw.starts_with(r"\~"));
        if quote.is_none() && !escaped_tilde {
            if let Some(result) = bare_tilde_candidates(word, context) {
                return Ok(Some(result));
            }
        }

        // A bare drive-root word (`/c`, the compatibility spelling of the
        // `C:/` root, or `C:` itself) names no entry of `/` or of the
        // current directory for the walk below: answer the drive root itself
        // with its trailing slash, like any directory word.
        #[cfg(windows)]
        if let Some(completed) = bare_drive_root_completion(word, quote) {
            return Ok(Some(CompletionResult::new(vec![completed])));
        }
        let query = PathQuery::from_word(
            &context.current_dir,
            word,
            quote,
            &context.tmp_base,
            escaped_tilde,
        );

        // niubash#627: the /dev and /proc namespaces are simulated by
        // the engine — there is no real directory to walk. Their
        // candidates come from the engine's special-path registry,
        // the same table the open points classify through.
        if let Some(mut candidates) =
            simulated_namespace_candidates(&query, word, context, directories_only)
        {
            if candidates.is_empty() {
                return Ok(None);
            }
            candidates.sort();
            return Ok(Some(candidates_result(candidates)));
        }

        let base_dir = Self::normalize_path(&query.base_dir);

        // Check if base directory exists — one metadata call on the
        // directory itself replaces the old exists()+is_dir() pair.
        match fs::metadata(&base_dir) {
            Ok(md) if md.is_dir() => {}
            _ => return Ok(None),
        }

        let virtual_tree = is_virtual_tree(word, &base_dir);
        Self::complete_directory(
            &base_dir,
            &query,
            directories_only,
            context,
            virtual_tree,
            escaped_tilde,
        )
    }

    /// Complete entries in a directory, from the session's cached
    /// stat-free listing (niubash#747).
    fn complete_directory(
        base_dir: &Path,
        query: &PathQuery,
        directories_only: bool,
        context: &CompletionContext,
        virtual_tree: bool,
        escaped_tilde: bool,
    ) -> Result<Option<CompletionResult>> {
        let listing = match &context.dir_cache {
            Some(handle) => handle.listing(base_dir),
            None => uncached_listing(base_dir),
        };
        let Some(listing) = listing else {
            return Ok(None);
        };
        let behavior = context.behavior;
        let file_colors = context.file_colors.as_ref();

        let mut completions: Vec<PathCandidate> = Vec::new();

        for entry in listing.entries() {
            // The old walk skipped entries whose dirent type could
            // not be read; the listing records them as Unknown.
            if entry.kind == ListedKind::Unknown {
                continue;
            }
            if !name_matches(&query.prefix, &entry.name, behavior) {
                continue;
            }
            if entry.name.starts_with('.') && !query.prefix.starts_with('.') {
                continue;
            }
            // A dirent reports a symlink as a symlink, never as a
            // directory; `cd` must still offer links that point at one.
            // Only stat the link when the command needs directories.
            let is_dir = entry.kind == ListedKind::Directory
                || (directories_only
                    && entry.kind == ListedKind::Symlink
                    && fs::metadata(base_dir.join(&entry.name)).is_ok_and(|md| md.is_dir()));
            if directories_only && !is_dir {
                continue;
            }

            // niubash#747: styling from the dirent kind alone —
            // directory, symlink and suffix/`fi` colors never needed
            // a stat. Virtual trees skip style resolution entirely.
            let style = if virtual_tree {
                None
            } else {
                file_colors
                    .and_then(|colors| colors.style_for(entry.kind.candidate_kind(), &entry.name))
            };
            let mut candidate = PathCandidate::new(
                entry.kind,
                &query.display_prefix,
                &entry.name,
                query.quote,
                style,
            );
            if is_dir && entry.kind == ListedKind::Symlink {
                candidate.mark_directory(&query.display_prefix, query.quote);
            }
            // The editor replaces the whole word. Preserve the escape so
            // accepting a file named ~root cannot expand it on Enter.
            if escaped_tilde && candidate.completion.starts_with('~') {
                candidate.completion.insert(0, '\\');
            }
            completions.push(candidate);
        }

        if completions.is_empty() {
            return Ok(None);
        }
        completions.sort();

        // niubash#747: the exec-bit refinement — the only per-entry
        // stat left — runs after the sort, over the head of the
        // list, and only when a color table is in play.
        if !virtual_tree && file_colors.is_some() {
            refine_exec_styles(&mut completions, base_dir, context);
        }
        Ok(Some(candidates_result(completions)))
    }

    /// Normalize path for Windows/Unix compatibility
    fn normalize_path(path: &Path) -> PathBuf {
        let path_str = path.to_string_lossy().to_string();

        // Convert Unix paths to Windows paths
        #[cfg(windows)]
        let normalized = path_str.replace('/', "\\");
        #[cfg(not(windows))]
        let normalized = path_str;

        PathBuf::from(normalized)
    }
}

#[derive(Debug)]
struct PathQuery {
    base_dir: PathBuf,
    prefix: String,
    display_prefix: String,
    quote: Option<char>,
}

impl PathQuery {
    fn from_word(
        current_dir: &Path,
        word: &str,
        quote: Option<char>,
        tmp_base: &Path,
        escaped_tilde: bool,
    ) -> Self {
        if word.is_empty() {
            return Self {
                base_dir: current_dir.to_path_buf(),
                prefix: String::new(),
                display_prefix: String::new(),
                quote,
            };
        }

        if word == "." {
            return Self {
                base_dir: current_dir.to_path_buf(),
                prefix: ".".to_string(),
                display_prefix: String::new(),
                quote,
            };
        }

        if word == "./" || word == ".\\" {
            return Self {
                base_dir: current_dir.to_path_buf(),
                prefix: String::new(),
                display_prefix: word.to_string(),
                quote,
            };
        }

        if let Some(last_sep) = word.rfind(['/', '\\']) {
            let display_prefix = word[..=last_sep].to_string();
            let dir_part = &word[..last_sep];
            let prefix = word[last_sep + 1..].to_string();
            let base_dir = if dir_part.is_empty() {
                resolve_base_dir(current_dir, "/", tmp_base)
            } else if (escaped_tilde || quote.is_some()) && dir_part.starts_with('~') {
                current_dir.join(dir_part)
            } else {
                resolve_base_dir(current_dir, dir_part, tmp_base)
            };
            return Self {
                base_dir,
                prefix,
                display_prefix,
                quote,
            };
        }

        Self {
            base_dir: current_dir.to_path_buf(),
            prefix: word.to_string(),
            display_prefix: String::new(),
            quote,
        }
    }
}

/// niubash#747: deferred exec-bit refinement. At most the first
/// [`EXEC_REFINE_LIMIT`] regular-file candidates (in display order)
/// get their kind upgraded from the dirent `File` to `Executable`
/// when the entry actually carries an exec bit — the only verdict
/// that needs metadata. Beyond the limit the candidate keeps its
/// suffix/`fi` style: in a directory that large the unrefined tail
/// is never on the grid's first screen, and the per-entry stat it
/// would cost is exactly what this issue removes. Verdicts flow
/// through the session cache (memoized, counted); contexts without
/// one compute them directly.
fn refine_exec_styles(
    completions: &mut [PathCandidate],
    base_dir: &Path,
    context: &CompletionContext,
) {
    let Some(colors) = context.file_colors.as_ref() else {
        return;
    };
    let mut refined = 0usize;
    for candidate in completions.iter_mut() {
        if refined >= EXEC_REFINE_LIMIT {
            break;
        }
        if candidate.kind != ListedKind::Other {
            continue;
        }
        refined += 1;
        let is_exec = match &context.dir_cache {
            Some(handle) => handle.exec_verdict(base_dir, &candidate.name),
            None => entry_is_executable(base_dir, &candidate.name),
        };
        if is_exec {
            candidate.style = colors.style_for(CandidateKind::Executable, &candidate.name);
        }
    }
}

#[derive(Debug)]
struct PathCandidate {
    is_dir: bool,
    /// The dirent kind the candidate was enumerated with
    /// (niubash#747); not part of ordering.
    kind: ListedKind,
    /// The raw entry name (before prefix/escaping); not part of
    /// ordering. The exec refinement stats by this name.
    name: String,
    sort_key: String,
    completion: String,
    /// The menu label: the last path component (plus `/` for a
    /// directory), without the typed directory prefix; not part of
    /// ordering.
    label: String,
    /// The LS_COLORS style this candidate paints with (niubash#743);
    /// None when no table is in play or it has no rule for the kind.
    style: Option<nu_ansi_term::Style>,
}

impl PathCandidate {
    /// A symlink that resolves to a directory completes like one: sorted
    /// among directories, with a trailing `/`. Its dirent kind (and so
    /// its symlink styling) is unchanged.
    fn mark_directory(&mut self, display_prefix: &str, quote: Option<char>) {
        self.is_dir = true;
        self.label.push('/');
        self.completion = format_shell_path(&format!("{display_prefix}{}/", self.name), quote);
    }

    fn new(
        kind: ListedKind,
        display_prefix: &str,
        file_name: &str,
        quote: Option<char>,
        style: Option<nu_ansi_term::Style>,
    ) -> Self {
        let is_dir = kind == ListedKind::Directory;
        let mut path = format!("{}{}", display_prefix, file_name);
        if is_dir {
            path.push('/');
        }
        let completion = format_shell_path(&path, quote);
        Self {
            is_dir,
            kind,
            name: file_name.to_string(),
            sort_key: file_name.to_lowercase(),
            completion,
            label: if is_dir {
                format!("{file_name}/")
            } else {
                file_name.to_string()
            },
            style,
        }
    }
}

/// Fold a sorted candidate list into the completion result, carrying
/// each candidate's display style (niubash#743).
fn candidates_result(candidates: Vec<PathCandidate>) -> CompletionResult {
    let mut result = CompletionResult::with_styles(
        candidates
            .iter()
            .map(|candidate| candidate.completion.clone())
            .collect(),
        candidates.iter().map(|candidate| candidate.style).collect(),
    );
    result.displays = candidates
        .into_iter()
        .map(|candidate| Some(candidate.label))
        .collect();
    result
}

/// Windows executable-name check: the extension appears in PATHEXT —
/// the same list the command completer's command-slot gate uses (both
/// go through `entry_is_executable` since niubash#747).
#[cfg(windows)]
fn is_pathext_executable(file_name: &str) -> bool {
    let Some(ext) = file_name
        .rsplit('.')
        .next()
        .filter(|_| file_name.contains('.'))
    else {
        return false;
    };
    let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string());
    pathext
        .split(';')
        .filter(|item| !item.is_empty())
        .any(|item| item.trim_start_matches('.').eq_ignore_ascii_case(ext))
}

impl PartialEq for PathCandidate {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for PathCandidate {}

impl Ord for PathCandidate {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self.is_dir, other.is_dir) {
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            _ => self
                .sort_key
                .cmp(&other.sort_key)
                .then_with(|| self.completion.cmp(&other.completion)),
        }
    }
}

impl PartialOrd for PathCandidate {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

include!("path_simulated.rs");

#[path = "path_glob.rs"]
mod path_glob;

#[path = "path_format.rs"]
mod path_format;
#[cfg(windows)]
use path_format::bare_drive_root_completion;
#[cfg(all(test, unix))]
use path_format::expand_tilde_path;
pub(super) use path_format::format_shell_path;
#[cfg(test)]
use path_format::shell_escape_path;
pub(crate) use path_format::unescape_shell_path;
use path_format::{is_directory_only_command, name_matches, resolve_base_dir};
#[cfg(test)]
use path_glob::glob_completion_matches;

#[cfg(test)]
#[path = "path_tests.rs"]
mod tests;
