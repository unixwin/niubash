//! Preset palettes, segment content rendering, and Dir/VCS helpers for
//! [`super::SegmentPrompt`] (extracted from `prompt_segments.rs`, Refs #894).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use nu_ansi_term::Color;

use crate::path_utils::shell_home_dir;
use crate::prompt::format_local_time;

use super::{SegmentId, SegmentPreset, SegmentPromptConfig, VcsPassStamp};

pub(super) type SegmentColour = (Option<Color>, Option<Color>); // (fg, bg)

pub(super) fn preset_colour(preset: SegmentPreset, segment: &SegmentId) -> SegmentColour {
    use Color::*;
    match preset {
        SegmentPreset::Lean => match segment {
            SegmentId::Dir => (Some(White), Some(Blue)),
            SegmentId::Status => (Some(White), None),
            SegmentId::Time => (Some(White), None),
            SegmentId::PromptChar => (Some(White), None),
            SegmentId::OsIcon => (Some(White), Some(Blue)),
            SegmentId::Context => (Some(Cyan), None),
            SegmentId::BackgroundJobs => (Some(Yellow), None),
            SegmentId::CommandExecutionTime => (Some(Yellow), None),
            _ => (None, None),
        },
        SegmentPreset::Classic => match segment {
            SegmentId::Dir => (Some(White), Some(Blue)),
            SegmentId::Status => (Some(Black), Some(Yellow)),
            SegmentId::Time => (Some(Black), Some(Yellow)),
            SegmentId::PromptChar => (Some(White), None),
            SegmentId::OsIcon => (Some(White), Some(Blue)),
            SegmentId::Context => (Some(Black), Some(Cyan)),
            SegmentId::BackgroundJobs => (Some(Yellow), None),
            SegmentId::CommandExecutionTime => (Some(Yellow), None),
            _ => (None, None),
        },
        SegmentPreset::Rainbow => match segment {
            SegmentId::Dir => (Some(Blue), None),
            SegmentId::Status => (Some(Red), None),
            SegmentId::Time => (Some(Yellow), None),
            SegmentId::PromptChar => (Some(White), None),
            SegmentId::OsIcon => (Some(Purple), None),
            SegmentId::Context => (Some(Cyan), None),
            SegmentId::BackgroundJobs => (Some(Yellow), None),
            SegmentId::CommandExecutionTime => (Some(Yellow), None),
            _ => (None, None),
        },
        SegmentPreset::Pure => match segment {
            SegmentId::Dir => (Some(Cyan), None),
            SegmentId::Status => (Some(Red), None),
            SegmentId::PromptChar => (Some(Magenta), None),
            SegmentId::Context => (Some(Black), Some(Cyan)),
            SegmentId::CommandExecutionTime => (Some(Yellow), None),
            _ => (None, None),
        },
        SegmentPreset::Robbyrussell => match segment {
            SegmentId::Dir => (Some(Green), None),
            SegmentId::Status => (Some(Red), None),
            SegmentId::PromptChar => (Some(Green), None),
            SegmentId::Context => (Some(Green), None),
            _ => (None, None),
        },
    }
}

// ---- Segment content rendering ----

/// Produce the raw text content (no ANSI styling) for a segment.
///
/// `vcs_stamp` is the calling prompt's per-pass Vcs stamp (niubash#592,
/// S2): a stamped prompt's Vcs segment re-reads the stamp, an unstamped
/// prompt falls back to computing at render time. `dir_memo` is the
/// calling prompt's Dir memo (audit item A2), the same per-pass shape
/// for the one other segment that touches the file system; `None`
/// (direct callers in tests) computes uncached. `jobs_stamp` is the
/// calling prompt's per-pass background-job count (rubash#2859),
/// stamped from the Session by `Shell::prompt_for_display`; `None`
/// (an unstamped prompt) renders no BackgroundJobs segment — the
/// count has no render-time source.
pub(super) fn render_content(
    segment: &SegmentId,
    config: &SegmentPromptConfig,
    vcs_stamp: Option<&VcsPassStamp>,
    dir_memo: Option<&DirMemoCell>,
    jobs_stamp: Option<usize>,
) -> Option<String> {
    match segment {
        SegmentId::Dir => {
            let cwd = std::env::current_dir().ok()?;
            Some(match dir_memo {
                Some(memo) => short_dir_memoized(&cwd, memo),
                None => short_dir(&cwd),
            })
        }
        SegmentId::Status => {
            let code = std::env::var("NIU_LAST_EXIT_CODE")
                .ok()
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(0);
            if code == 0 {
                None
            } else {
                Some(format!("\u{2718} {}", code))
            }
        }
        SegmentId::Time => Some(format_local_time()),
        SegmentId::PromptChar => Some(config.prompt_symbol.clone()),
        SegmentId::OsIcon => Some("\u{1f4bb}".to_string()),
        SegmentId::Context => {
            let user = std::env::var("USER")
                .or_else(|_| std::env::var("USERNAME"))
                .unwrap_or_else(|_| "?".to_string());
            let host = std::env::var("HOSTNAME")
                .or_else(|_| std::env::var("COMPUTERNAME"))
                .unwrap_or_else(|_| "winhost".to_string());
            Some(format!("{}@{}", user, host))
        }
        SegmentId::BackgroundJobs => {
            // rubash#2859 (the niubash#846 residual, closed): the
            // count is this pass's stamp — `Shell::prompt_for_display`
            // reads `Session::background_job_count()` (the engine's
            // job table, dead jobs cleaned up at read time) and
            // stamps the pass's clone with it. An unstamped prompt
            // has no honest value and renders nothing, and a stamped
            // zero renders nothing either (the segment means "jobs
            // are running"). The `NIU_BACKGROUND_JOBS` env read
            // #846 deleted stays deleted: a hand-set process value
            // is not shell data.
            match jobs_stamp {
                Some(count) if count > 0 => Some(format!("{count}&")),
                _ => None,
            }
        }
        SegmentId::CommandExecutionTime => {
            // niubash#846: `NIU_CMD_EXEC_TIME_MS` now has a real
            // producer — `Shell::run_precmd_hooks` publishes the
            // host-measured duration of the last executed line before
            // every prompt pass.
            let ms = std::env::var("NIU_CMD_EXEC_TIME_MS").ok();
            ms.filter(|m| !m.is_empty()).map(|m| format!("{}ms", m))
        }
        // niubash#592 (S2): a stamped prompt re-reads its pass's stamped
        // value — repaints never spawn. `None` in the stamp is the
        // pass's read result ("no segment this pass"), not a missing
        // value, so it is re-read too. The read-at-render fallback
        // remains only for unstamped prompts; in production the one
        // unstamped renderer is the --noediting loop's resident prompt,
        // which renders once per pass exactly as it did before S2.
        // Since niubash#685 the fallback reads the cross-pass segment
        // cache: it can launch a background refresh but never waits.
        SegmentId::Vcs => match vcs_stamp {
            Some(stamp) => stamp.value.clone(),
            None => vcs_segment_content(),
        },
        SegmentId::Newline => Some(String::new()),
        SegmentId::Custom(name) => {
            // niubash#846: fed honestly now — the value a user sets in
            // the session (`export NIU_SEGMENT_<NAME>=...`) lands in
            // the engine env, and `Shell::sync_niu_environment_from_
            // engine` mirrors the whole NIU_SEGMENT_* family into the
            // process env after every interactive line (startup values
            // were already inherited directly).
            let env_name = format!("NIU_SEGMENT_{}", name.to_ascii_uppercase());
            std::env::var(&env_name).ok()
        }
    }
}

/// The Dir segment's memo (audit item A2): the shortened cwd plus the
/// inputs it was computed from — the cwd itself and the raw `HOME` /
/// `USERPROFILE` values `shell_home_dir` resolves from (its
/// `dirs::home_dir()` fallback when both are unset is process-stable
/// and needs no key component). Keyed on all of them, a hit can never
/// serve a value computed under different inputs.
#[derive(Debug)]
pub(super) struct DirMemo {
    cwd: PathBuf,
    home: Option<OsString>,
    userprofile: Option<OsString>,
    text: String,
}

/// Shared Dir memo cell, cloned with the prompt (like the template
/// prompt's cwd memo): per-pass clones share it, and the key check is
/// what keeps a shared cell honest across passes.
pub(super) type DirMemoCell = Arc<Mutex<Option<DirMemo>>>;

/// `short_dir` through the prompt's Dir memo. Within a pass the cwd
/// cannot move — it changes only when a command runs, which ends the
/// pass — so repaints reuse the one `canonicalize(home)` result
/// instead of paying it per repaint.
fn short_dir_memoized(cwd: &Path, memo: &DirMemoCell) -> String {
    let home = std::env::var_os("HOME");
    let userprofile = std::env::var_os("USERPROFILE");
    if let Ok(guard) = memo.lock() {
        if let Some(memo) = guard.as_ref() {
            if memo.cwd == cwd && memo.home == home && memo.userprofile == userprofile {
                return memo.text.clone();
            }
        }
    }
    let text = short_dir(cwd);
    if let Ok(mut guard) = memo.lock() {
        *guard = Some(DirMemo {
            cwd: cwd.to_path_buf(),
            home,
            userprofile,
            text: text.clone(),
        });
    }
    text
}

/// Shorten a directory path by replacing `$HOME` with `~`.
pub(super) fn short_dir(path: &Path) -> String {
    let home = shell_home_dir();
    let path_str = path.to_string_lossy();
    if let Some(home) = home {
        let home_str = home.to_string_lossy();
        if let Some(rest) = strip_home_prefix(&path_str, &home_str) {
            if rest.is_empty() {
                return "~".to_string();
            }
            if home_str.ends_with(['/', '\\']) || rest.starts_with(['/', '\\']) {
                let rest = rest.trim_start_matches(['\\', '/']);
                if rest.is_empty() {
                    return "~".to_string();
                }
                return format!("~{}{}", std::path::MAIN_SEPARATOR, rest);
            }
        }
    }
    path_str.to_string()
}

/// Strip the home directory prefix from `path` under the platform's path
/// comparison rules. Windows compares paths case-insensitively and accepts
/// either separator, and `SetCurrentDirectory` keeps the spelling the user
/// typed (`cd c:/users/me` leaves `c:\users\me` as the process cwd), so the
/// old byte-exact prefix test missed the home directory there and the Dir
/// segment printed the full path instead of `~`. A match must end on a
/// component boundary, so `C:\Users\me` never swallows `C:\Users\me2`.
fn strip_home_prefix<'a>(path: &'a str, home: &str) -> Option<&'a str> {
    if let Some(rest) = path.strip_prefix(home) {
        return Some(rest);
    }
    if !cfg!(windows) {
        return None;
    }
    let fold = |value: &str| value.replace('/', "\\").to_ascii_lowercase();
    let folded_path = fold(path);
    let folded_home = fold(home);
    let folded_home = folded_home.trim_end_matches('\\');
    if folded_home.is_empty() {
        return None;
    }
    let rest = folded_path.strip_prefix(folded_home)?;
    if !(rest.is_empty() || rest.starts_with('\\')) {
        return None;
    }
    // ASCII case folding and `/`→`\` both preserve byte length, so the
    // folded prefix length indexes the original string.
    path.get(folded_home.len()..)
}

/// The Vcs segment body: `branch` / `branch*` (dirty) / short SHA (detached),
/// `None` (empty segment) outside a repository — the #292 renderer, backed
/// by the user's own git through git_prompt's cross-pass cache (see
/// git_prompt.rs for the isolation rules and the #145 relationship: the
/// one scoped child runs on a refresh thread no draw waits on, killed
/// past its timeout, and no spawn at all outside a repository).
#[cfg(windows)]
pub(super) fn vcs_segment_content() -> Option<String> {
    let cwd = std::env::current_dir().ok()?;
    crate::git_prompt::branch_segment(&cwd)
}

/// Off-Windows the git segment is not a surface (`git_prompt` is a
/// windows-only module, see lib.rs): the segment renders empty the same way
/// the gitbash prompt style falls back to the template floor there.
#[cfg(not(windows))]
fn vcs_segment_content() -> Option<String> {
    None
}

/// Vcs colouring, the oh-my-niu theme contract: `[git_clean]` cyan,
/// `[git_dirty]` yellow. The renderer marks dirtiness with the trailing `*`
/// (`branch*`), so the star alone decides the colour — a detached short SHA
/// renders clean-cyan exactly the way #292's gitbash segment does. Applied
/// regardless of preset (the compiled palettes carry no per-preset git
/// colours; the bundle themes speak with one voice here).
pub(super) fn vcs_colour(content: &str) -> SegmentColour {
    if content.ends_with('*') {
        (Some(Color::Yellow), None)
    } else {
        (Some(Color::Cyan), None)
    }
}
