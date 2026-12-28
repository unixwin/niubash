// Command completion for WinSH
// Provides Tab completion for executable commands

use std::env;
use std::sync::Mutex;

use crate::completion::{CompletionContext, CompletionResult};
use anyhow::Result;

/// Fingerprint of the process environment the PATH caches below are
/// scanned under: PATH + PATHEXT, joined the way
/// `syntax_highlighting::process_env_fingerprint` builds it. The
/// completer's PATH universe is read from the process env, which the
/// host keeps synced with the executor's PATH, so a PATH assignment
/// retires the caches by key mismatch. Filesystem-only changes under
/// an unchanged PATH (a package install into an existing PATH dir)
/// are invisible to the fingerprint; those retire explicitly through
/// [`CommandCompleter::invalidate_command_caches`], the same hook the
/// #574 command probe uses after `hash` / `wpm` lines.
fn path_cache_fingerprint() -> String {
    let mut fingerprint = String::new();
    for key in ["PATH", "PATHEXT"] {
        if let Ok(value) = env::var(key) {
            fingerprint.push_str(&value);
        }
        fingerprint.push('\u{1e}');
    }
    fingerprint
}

/// PATH command scan, cached under the env fingerprint (audit item
/// C1). The previous shape scanned once and cached forever — a PATH
/// assignment mid-session never reached command completion — and its
/// tuple's second element was never read at all.
static PATH_CMD_CACHE: Mutex<Option<(String, Vec<String>)>> = Mutex::new(None);

/// The merged all-commands list (builtins + common + PATH, sorted and
/// deduped), cached under the same fingerprint (audit item C1): the
/// merge inputs other than the PATH scan are process-constant, so the
/// fingerprint fully determines the result. Callers used to re-run
/// the whole clone + sort + dedup on every TAB (and on every
/// highlighter repaint, which builds its command set from this list).
static ALL_COMMANDS_CACHE: Mutex<Option<(String, Vec<String>)>> = Mutex::new(None);

/// Command completer
pub struct CommandCompleter;

impl CommandCompleter {
    /// Get all available commands (built-in + common + PATH)
    pub fn get_all_commands() -> Vec<String> {
        // niubash#833: the command caches recover from lock poison
        // (unwrap_or_else(into_inner)) instead of degrading to a
        // full rescan on every call for the rest of the session.
        let fingerprint = path_cache_fingerprint();
        {
            let cache = ALL_COMMANDS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((cached_fingerprint, commands)) = &*cache {
                if *cached_fingerprint == fingerprint {
                    return commands.clone();
                }
            }
        }
        let mut commands = Self::get_builtin_commands();
        commands.extend(Self::get_common_commands());
        commands.extend(Self::get_path_commands_cached());
        commands.sort();
        commands.dedup();
        *ALL_COMMANDS_CACHE.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((fingerprint, commands.clone()));
        commands
    }

    /// Forget both PATH caches (audit item C1): called after submitted
    /// lines that can change command resolution without moving the env
    /// fingerprint — `hash` mutations and `wpm` install/remove — next
    /// to the #574 command probe's explicit clear, which exists for
    /// exactly the same blind spot.
    pub(crate) fn invalidate_command_caches() {
        // niubash#833: poison recovery, as in `get_all_commands` —
        // a skipped invalidation would serve a stale command list.
        *PATH_CMD_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *ALL_COMMANDS_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Get shell builtins owned by rubash.
    ///
    /// Reads the canonical builtin list straight from the contract
    /// (`rubash::api::builtin_command_names`, the rubash#4249 Phase-1
    /// export the niubash#1121 seam row retired behind) instead of
    /// keeping a hardcoded copy here, so the two never drift when
    /// builtins are added or removed upstream.
    pub fn get_builtin_commands() -> Vec<String> {
        rubash::api::builtin_command_names()
            .iter()
            .map(|s| s.to_string())
            .collect()
    }

    /// Get commonly-used commands (shown on empty Tab). Windows edition.
    #[cfg(not(unix))]
    pub fn get_common_commands() -> Vec<String> {
        vec![
            "ls".to_string(),
            "cd".to_string(),
            "pwd".to_string(),
            "echo".to_string(),
            "exit".to_string(),
            "clear".to_string(),
            "cat".to_string(),
            "grep".to_string(),
            "find".to_string(),
            "cp".to_string(),
            "mv".to_string(),
            "rm".to_string(),
            "mkdir".to_string(),
            "jobs".to_string(),
            "fg".to_string(),
            "bg".to_string(),
            "set".to_string(),
            // rubash#759 item 4 dropped the zsh setopt/unsetopt aliases;
            // option management is the bash-aligned `shopt` builtin now.
            "shopt".to_string(),
            "unset".to_string(),
            "export".to_string(),
            "env".to_string(),
            "help".to_string(),
            "history".to_string(),
            "alias".to_string(),
            "unalias".to_string(),
            "source".to_string(),
            "array".to_string(),
            "plugin".to_string(),
            "git".to_string(),
            "code".to_string(),
            "code-insiders".to_string(),
            "explorer".to_string(),
            "start".to_string(),
            "wt".to_string(),
            "codex".to_string(),
            "pwsh".to_string(),
            "powershell".to_string(),
            "cmd".to_string(),
            "where".to_string(),
            "which".to_string(),
            "touch".to_string(),
            "head".to_string(),
            "tail".to_string(),
            "sort".to_string(),
            "uniq".to_string(),
            "wc".to_string(),
            "tee".to_string(),
            "diff".to_string(),
            "less".to_string(),
            "more".to_string(),
            "xargs".to_string(),
            "basename".to_string(),
            "dirname".to_string(),
            "realpath".to_string(),
            "sleep".to_string(),
            "timeout".to_string(),
            "watch".to_string(),
            "nano".to_string(),
            "vim".to_string(),
            "nvim".to_string(),
            "node".to_string(),
            "npm".to_string(),
            "npx".to_string(),
            "python".to_string(),
            "pip".to_string(),
            "cargo".to_string(),
            "rustc".to_string(),
            "rustup".to_string(),
            "gh".to_string(),
            "docker".to_string(),
            "docker-compose".to_string(),
            "make".to_string(),
            "cmake".to_string(),
            "ninja".to_string(),
            "ssh".to_string(),
            "scp".to_string(),
            "curl".to_string(),
            "wget".to_string(),
            "ping".to_string(),
            "ipconfig".to_string(),
            "netstat".to_string(),
            "nslookup".to_string(),
            "tracert".to_string(),
            "choco".to_string(),
            "scoop".to_string(),
            "winget".to_string(),
            "reg".to_string(),
            "tasklist".to_string(),
            "taskkill".to_string(),
            "systeminfo".to_string(),
        ]
    }

    /// Get commonly-used commands (shown on empty Tab). Unix edition: real
    /// cross-platform CLI staples instead of the Windows-only management
    /// tools (scoop/winget/reg/tasklist/...). PATH executables are picked up
    /// separately by `get_path_commands`.
    #[cfg(unix)]
    pub fn get_common_commands() -> Vec<String> {
        vec![
            // Shell basics
            "ls".to_string(),
            "cd".to_string(),
            "pwd".to_string(),
            "echo".to_string(),
            "exit".to_string(),
            "clear".to_string(),
            "cat".to_string(),
            "grep".to_string(),
            "find".to_string(),
            "cp".to_string(),
            "mv".to_string(),
            "rm".to_string(),
            "mkdir".to_string(),
            "ln".to_string(),
            "jobs".to_string(),
            "fg".to_string(),
            "bg".to_string(),
            "set".to_string(),
            // rubash#759 item 4 dropped the zsh setopt/unsetopt aliases;
            // option management is the bash-aligned `shopt` builtin now.
            "shopt".to_string(),
            "unset".to_string(),
            "export".to_string(),
            "env".to_string(),
            "help".to_string(),
            "history".to_string(),
            "alias".to_string(),
            "unalias".to_string(),
            "source".to_string(),
            // Niubash UI
            "array".to_string(),
            "plugin".to_string(),
            // Text and file tools
            "sed".to_string(),
            "awk".to_string(),
            "touch".to_string(),
            "head".to_string(),
            "tail".to_string(),
            "sort".to_string(),
            "uniq".to_string(),
            "wc".to_string(),
            "tee".to_string(),
            "diff".to_string(),
            "less".to_string(),
            "more".to_string(),
            "xargs".to_string(),
            "basename".to_string(),
            "dirname".to_string(),
            "realpath".to_string(),
            "stat".to_string(),
            "file".to_string(),
            "date".to_string(),
            "man".to_string(),
            "which".to_string(),
            // Archives
            "tar".to_string(),
            "gzip".to_string(),
            "gunzip".to_string(),
            "zip".to_string(),
            "unzip".to_string(),
            // Process and system
            "ps".to_string(),
            "top".to_string(),
            "htop".to_string(),
            "kill".to_string(),
            "killall".to_string(),
            "df".to_string(),
            "du".to_string(),
            "free".to_string(),
            "uname".to_string(),
            "chmod".to_string(),
            "chown".to_string(),
            "sleep".to_string(),
            "timeout".to_string(),
            "watch".to_string(),
            // Editors
            "nano".to_string(),
            "vim".to_string(),
            "nvim".to_string(),
            // Network
            "ssh".to_string(),
            "scp".to_string(),
            "ssh-keygen".to_string(),
            "curl".to_string(),
            "wget".to_string(),
            "ping".to_string(),
            "dig".to_string(),
            // Dev tools
            "git".to_string(),
            "code".to_string(),
            "code-insiders".to_string(),
            "codex".to_string(),
            "node".to_string(),
            "npm".to_string(),
            "npx".to_string(),
            "python".to_string(),
            "python3".to_string(),
            "pip".to_string(),
            "pip3".to_string(),
            "cargo".to_string(),
            "rustc".to_string(),
            "rustup".to_string(),
            "go".to_string(),
            "gh".to_string(),
            "docker".to_string(),
            "docker-compose".to_string(),
            "make".to_string(),
            "cmake".to_string(),
            "ninja".to_string(),
        ]
    }

    /// Get cached PATH commands (one scan per env fingerprint)
    fn get_path_commands_cached() -> Vec<String> {
        // niubash#833: poison recovery, as in `get_all_commands`.
        let fingerprint = path_cache_fingerprint();
        {
            let cache = PATH_CMD_CACHE.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((cached_fingerprint, commands)) = &*cache {
                if *cached_fingerprint == fingerprint {
                    return commands.clone();
                }
            }
        }
        let cmds = Self::get_path_commands();
        *PATH_CMD_CACHE.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((fingerprint, cmds.clone()));
        cmds
    }

    /// Get commands from PATH environment variable
    pub fn get_path_commands() -> Vec<String> {
        let mut commands = Vec::new();

        if let Ok(path_env) = env::var("PATH") {
            for path in env::split_paths(&path_env) {
                if let Ok(entries) = std::fs::read_dir(path) {
                    for entry in entries.flatten() {
                        if let Some(name) = executable_command_name(&entry) {
                            commands.push(name);
                        }
                    }
                }
            }
        }

        commands
    }

    /// Complete a command name
    pub fn complete(context: &CompletionContext) -> Result<Option<CompletionResult>> {
        if !context.is_command_position() {
            return Ok(None);
        }

        let word = context.get_current_word().unwrap_or_default();

        // Empty input at command position → show common commands
        if word.is_empty() {
            let common = Self::get_common_commands();
            let mut matches: Vec<String> = common
                .into_iter()
                .filter(|cmd| context.behavior.matches(cmd, ""))
                .collect();
            if let Some(limit) = context.behavior.max_command_results {
                matches.truncate(limit);
            }
            if matches.is_empty() {
                return Ok(None);
            }
            return Ok(Some(CompletionResult::new(matches)));
        }

        // Normal prefix matching: built-in + cached PATH commands
        let all_commands = Self::get_all_commands();

        let mut matches: Vec<String> = all_commands
            .into_iter()
            .filter(|cmd| context.behavior.matches(cmd, &word))
            .collect();
        if let Some(limit) = context.behavior.max_command_results {
            matches.truncate(limit);
        }

        if matches.is_empty() {
            Ok(None)
        } else {
            Ok(Some(CompletionResult::new(matches)))
        }
    }

    /// Check if a command exists in PATH
    pub fn command_exists(command: &str) -> bool {
        Self::get_builtin_commands().contains(&command.to_string())
            || Self::get_path_commands().contains(&command.to_string())
    }
}

/// Completion name for one PATH directory entry, or `None` when the entry is
/// not an executable command on this platform. Windows edition.
#[cfg(not(unix))]
fn executable_command_name(entry: &std::fs::DirEntry) -> Option<String> {
    let file_type = entry.file_type().ok()?;
    if !file_type.is_file() {
        return None;
    }

    let file_name = entry.file_name().to_string_lossy().to_string();

    // Recognise Windows executables and shell scripts. Extension matching
    // is case-insensitive: Windows resolves `arp` to System32's `ARP.EXE`
    // regardless of case, so a case-sensitive suffix test dropped every
    // upper-case executable (ARP.EXE, HOSTNAME.EXE, ROUTE.EXE, PING.EXE, …)
    // from command completion.
    // Extensionless files in PATH are skipped because
    // Windows PATH dirs commonly contain LICENSE, README,
    // etc. Extensionless tools like dsh are covered by
    // the common-commands list.
    let lower_name = file_name.to_ascii_lowercase();
    let is_executable = lower_name.ends_with(".exe")
        || lower_name.ends_with(".bat")
        || lower_name.ends_with(".cmd")
        || lower_name.ends_with(".ps1")
        || lower_name.ends_with(".sh")
        || lower_name.ends_with(".bash")
        || lower_name.ends_with(".zsh")
        || lower_name.ends_with(".niubash");

    if !is_executable {
        return None;
    }

    // Remove extension for cleaner completion
    let name_without_ext = if let Some(pos) = file_name.rfind('.') {
        file_name[..pos].to_string()
    } else {
        file_name
    };
    Some(name_without_ext)
}

/// Completion name for one PATH directory entry, or `None` when the entry is
/// not an executable command on this platform. Unix edition: executables are
/// extensionless, so admit regular files carrying any executable bit
/// (`mode & 0o111`), following symlinks the way a shell PATH search does,
/// and keep the file name as-is — no extension stripping.
#[cfg(unix)]
fn executable_command_name(entry: &std::fs::DirEntry) -> Option<String> {
    use std::os::unix::fs::PermissionsExt;

    let metadata = std::fs::metadata(entry.path()).ok()?;
    if !metadata.is_file() {
        return None;
    }
    if metadata.permissions().mode() & 0o111 == 0 {
        return None;
    }

    Some(entry.file_name().to_string_lossy().to_string())
}

#[cfg(test)]
#[path = "command_tests.rs"]
mod command_tests;
