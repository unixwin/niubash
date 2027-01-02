use std::path::{Path, PathBuf};

use super::path_glob::{glob_completion_matches, prefix_is_glob_pattern};
use crate::completion::CompletionBehavior;
use crate::path_utils::{resolve_logical_shell_path, shell_home_dir, shell_path_to_host_path};

/// A bare drive-root word completes to the drive root with its trailing
/// slash: `/c` (the compatibility slash-drive spelling) and `C:` (the native
/// drive spec) both name `C:/`, and neither is an entry of `/` or of the
/// current directory for the directory walk to find.
#[cfg(windows)]
pub(super) fn bare_drive_root_completion(word: &str, quote: Option<char>) -> Option<String> {
    let bytes = word.as_bytes();
    let slash_drive = bytes.len() == 2 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic();
    if slash_drive || is_windows_drive_only(word) {
        return Some(format_shell_path(&format!("{word}/"), quote));
    }
    None
}

/// A compatibility slash-drive directory (`/c`, `/c/Users`) names the same
/// directory as its native form (`C:/`, `C:/Users`): the host's command
/// normalizer translates `/c/...` operands the same way
/// (`shell_path_to_host_path`), so completion must walk the directory the
/// command would actually open.
#[cfg(windows)]
pub(super) fn resolve_slash_drive_dir(dir_part: &str) -> Option<PathBuf> {
    let normalized = dir_part.replace('\\', "/");
    let bytes = normalized.as_bytes();
    let drive_only = bytes.len() == 2 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic();
    let drive_rooted =
        bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b'/';
    if drive_only || drive_rooted {
        Some(PathBuf::from(shell_path_to_host_path(&normalized)))
    } else {
        None
    }
}

pub(super) fn resolve_base_dir(current_dir: &Path, dir_part: &str, tmp_base: &Path) -> PathBuf {
    if let Some(path) = resolve_logical_shell_path(dir_part, tmp_base) {
        return path;
    }
    #[cfg(windows)]
    if let Some(path) = resolve_slash_drive_dir(dir_part) {
        return path;
    }
    if let Some(path) = expand_tilde_path(dir_part) {
        return path;
    }

    if is_windows_drive_only(dir_part) {
        return PathBuf::from(format!("{}/", dir_part));
    }

    let path = PathBuf::from(dir_part);
    if path.is_absolute() || has_windows_drive_prefix(dir_part) {
        path
    } else {
        current_dir.join(path)
    }
}

pub(super) fn expand_tilde_path(value: &str) -> Option<PathBuf> {
    if value == "~" {
        return shell_home_dir();
    }
    let rest = value.strip_prefix('~')?;
    if let Some(tail) = rest.strip_prefix(['/', '\\']) {
        return shell_home_dir().map(|home| home.join(shell_path_to_host_path(tail)));
    }
    // A second Tab below ~user/ must walk the home used by the engine.
    let env = ["__RUBASH_SHELL_ROOT", "RUBASH_ROOT"]
        .into_iter()
        .filter_map(|key| Some((key.to_owned(), std::env::var(key).ok()?)))
        .collect::<std::collections::HashMap<_, _>>();
    let normalized = value.replace('\\', "/");
    if let Some(path) = rubash::expand::tilde::tilde::expand_word_prefix(&normalized, &env) {
        return Some(PathBuf::from(shell_path_to_host_path(&path)));
    }
    // Windows also offers the current account's aliases without a passwd file.
    #[cfg(windows)]
    {
        let (user, tail) = normalized[1..]
            .split_once('/')
            .unwrap_or((&normalized[1..], ""));
        if crate::completion::sources::default_usernames()
            .iter()
            .any(|name| name == user)
        {
            return shell_home_dir().map(|home| home.join(tail));
        }
    }
    None
}

pub(super) fn shell_escape_path(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        if should_escape_path_char(ch) {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

pub(crate) fn format_shell_path(value: &str, quote: Option<char>) -> String {
    match quote {
        Some('\'') => format!("'{}'", value.replace('\'', "'\\''")),
        Some('"') => format!("\"{}\"", escape_double_quoted_path(value)),
        _ => shell_escape_path(value),
    }
}

/// Undo [`format_shell_path`], recovering the raw filename from a
/// suggestion. `complete-into-braces` needs the raw names: GNU's
/// `bracecomp.c` disables readline's filename quoting and applies its own
/// `sh_backslash_quote` to the unquoted match list.
pub(crate) fn unescape_shell_path(value: &str) -> String {
    if let Some(inner) = value
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''))
    {
        return inner.replace("'\\''", "'");
    }
    if let Some(inner) = value
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    {
        return unescape_backslashes(inner);
    }
    unescape_backslashes(value)
}

pub(super) fn unescape_backslashes(value: &str) -> String {
    let mut unescaped = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(next) = chars.next() {
                unescaped.push(next);
            } else {
                unescaped.push(ch);
            }
        } else {
            unescaped.push(ch);
        }
    }
    unescaped
}

pub(super) fn escape_double_quoted_path(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        if matches!(ch, '\\' | '"' | '$' | '`') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

pub(super) fn should_escape_path_char(ch: char) -> bool {
    matches!(
        ch,
        ' ' | '\t'
            | '\\'
            | '\''
            | '"'
            | '$'
            | '`'
            | '!'
            | '&'
            | ';'
            | '('
            | ')'
            | '<'
            | '>'
            | '|'
            | '*'
            | '?'
            | '['
            | ']'
            | '{'
            | '}'
    )
}

pub(super) fn has_windows_drive_prefix(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

pub(super) fn is_windows_drive_only(value: &str) -> bool {
    value.len() == 2 && has_windows_drive_prefix(value)
}

pub(super) fn is_directory_only_command(command: &str) -> bool {
    matches!(command, "cd" | "pushd")
}

/// Whether a candidate `name` matches the typed `prefix`, under the
/// same rules the filesystem walk uses.
pub(super) fn name_matches(prefix: &str, name: &str, behavior: CompletionBehavior) -> bool {
    // niubash#530: a word containing glob metacharacters (`*`, `@(a|b)`)
    // is a pattern, not a literal prefix — GNU completes it against the
    // directory entries the pattern matches. The plain prefix matcher
    // could never match such a word, so Tab dead-ended at
    // NO RECORDS FOUND even though plain filename completion worked.
    if prefix_is_glob_pattern(prefix) {
        glob_completion_matches(prefix, name, behavior)
    } else {
        behavior.matches(name, prefix)
    }
}
