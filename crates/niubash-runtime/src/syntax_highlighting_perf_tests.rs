//! Fail-first pins for the highlighter cost fixes (niubash perf dossier):
//! the I/O-free static seed, the hash-hit-stable PATH image key, the
//! narrowed live reads, the cached prefix listings and POSIX
//! case-sensitive command names. Each pin names the base behavior it
//! fails on.

use super::*;
use std::time::UNIX_EPOCH;

fn unique_temp_dir(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("{}-{}-{}", prefix, std::process::id(), nanos));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(unix)]
fn probe_command_file_name(base: &str) -> String {
    base.to_string()
}

#[cfg(not(unix))]
fn probe_command_file_name(base: &str) -> String {
    format!("{base}.exe")
}

/// A runnable fixture command: a POSIX script on unix (the engine
/// executes it in the hash pin below), opaque bytes elsewhere.
fn write_command(path: &Path) {
    std::fs::write(path, "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn shell_with_path(path: &str) -> std::rc::Rc<std::cell::RefCell<crate::shell::Shell>> {
    let mut shell = crate::shell::Shell::new().unwrap();
    shell.session_mut().variables().set("PATH", path);
    std::rc::Rc::new(std::cell::RefCell::new(shell))
}

fn live_highlighter(
    shell: &std::rc::Rc<std::cell::RefCell<crate::shell::Shell>>,
) -> (NiubashSyntaxHighlighter, Arc<Mutex<CompletionState>>) {
    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from("."))));
    let highlighter = NiubashSyntaxHighlighter::new_with_commands_and_state(
        &SyntaxHighlightConfig::default(),
        std::iter::empty::<String>(),
        state.clone(),
    )
    .with_shell(shell.clone());
    (highlighter, state)
}

fn style_of(styled: &StyledText, fragment: &str) -> Style {
    styled
        .buffer
        .iter()
        .find(|(_, text)| text == fragment)
        .map(|(style, _)| *style)
        .unwrap_or_else(|| {
            let parts: Vec<&str> = styled.buffer.iter().map(|(_, t)| t.as_str()).collect();
            panic!("missing fragment {fragment:?} in {parts:?}")
        })
}

fn probes(state: &Arc<Mutex<CompletionState>>) -> usize {
    state.lock().unwrap().command_probe.probe_count()
}

// ---------------------------------------------------------------
// PATH image key: hash-table bookkeeping must not rebuild the image
// ---------------------------------------------------------------

/// Base: the key embedded the raw `__RUBASH_HASH_TABLE` value, whose
/// hit counts and entry order move on nearly every command line, so
/// the same table re-serialized rebuilt the PATH image (probe count 2).
#[test]
fn path_image_survives_hash_table_hit_and_order_churn() {
    let _env_lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("niubash-perf-hashkey");
    let shell = shell_with_path(&temp.display().to_string());
    let (highlighter, state) = live_highlighter(&shell);

    let first = "pa=/x/pa\u{1e}1\u{1e}1\u{1e}0\u{1f}pb=/x/pb\u{1e}1\u{1e}2\u{1e}0";
    let churned = "pb=/x/pb\u{1e}7\u{1e}2\u{1e}0\u{1f}pa=/x/pa\u{1e}4\u{1e}1\u{1e}0";
    shell
        .borrow_mut()
        .session_mut()
        .variables()
        .set("__RUBASH_HASH_TABLE", first);
    highlighter.highlight("perfhash1350nope --x", 0);
    assert_eq!(probes(&state), 1);

    shell
        .borrow_mut()
        .session_mut()
        .variables()
        .set("__RUBASH_HASH_TABLE", churned);
    highlighter.highlight("perfhash1350other --x", 0);
    assert_eq!(
        probes(&state),
        1,
        "hit counts and entry order must not rebuild the PATH image"
    );
    let _ = std::fs::remove_dir_all(temp);
}

/// Guard (passes on base too): a moved location is a resolution move,
/// so the image rebuilds — the niubash#574 contract stays.
#[test]
fn path_image_rebuilds_when_a_hashed_location_moves() {
    let _env_lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("niubash-perf-hashmove");
    let shell = shell_with_path(&temp.display().to_string());
    let (highlighter, state) = live_highlighter(&shell);

    let set = |value: &str| {
        shell
            .borrow_mut()
            .session_mut()
            .variables()
            .set("__RUBASH_HASH_TABLE", value)
    };
    set("pa=/x/pa\u{1e}1\u{1e}1\u{1e}0");
    highlighter.highlight("perfmove1350 --x", 0);
    assert_eq!(probes(&state), 1);
    set("pa=/y/pa\u{1e}1\u{1e}1\u{1e}0");
    highlighter.highlight("perfmove1350 --x", 0);
    assert_eq!(probes(&state), 2, "a moved location must rebuild the image");
    let _ = std::fs::remove_dir_all(temp);
}

/// The real-session form of the first pin: running the same external
/// command again only bumps its hit count. Base: every run rebuilt the
/// image on the next paint.
#[cfg(unix)]
#[test]
fn rerunning_a_hashed_command_keeps_the_path_image() {
    let _env_lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("niubash-perf-rerun");
    write_command(&temp.join("perfrun1350"));
    let shell = shell_with_path(&temp.display().to_string());
    let (highlighter, state) = live_highlighter(&shell);

    shell.borrow_mut().execute_script("perfrun1350").unwrap();
    highlighter.highlight("perfrun1350 --x", 0);
    let after_first = probes(&state);
    assert!(after_first >= 1);
    for _ in 0..3 {
        shell.borrow_mut().execute_script("perfrun1350").unwrap();
        highlighter.highlight("perfrun1350 --x", 0);
    }
    assert_eq!(
        probes(&state),
        after_first,
        "re-running a hashed command must not rebuild the PATH image"
    );
    let table = shell
        .borrow()
        .session()
        .variable_value("__RUBASH_HASH_TABLE")
        .unwrap_or_default();
    assert!(
        table.contains("perfrun1350="),
        "fixture precondition: the engine hashed the command ({table:?})"
    );
    let _ = std::fs::remove_dir_all(temp);
}

#[test]
fn hash_table_locations_drop_bookkeeping_and_order() {
    let a = hash_table_locations("b=/q\u{1e}9\u{1e}2\u{1e}1\u{1f}a=/p\u{1e}1\u{1e}1\u{1e}0");
    let b = hash_table_locations("a=/p\u{1e}3\u{1e}1\u{1e}0\u{1f}b=/q\u{1e}1\u{1e}2\u{1e}1");
    assert_eq!(a, b);
    assert_eq!(a, "a=/p\u{1f}b=/q");
    assert_ne!(
        a,
        hash_table_locations("a=/p\u{1e}3\u{1e}1\u{1e}0\u{1f}b=/r\u{1e}1\u{1e}2\u{1e}1")
    );
    // Unknown encodings pass through whole: the key can only get
    // more sensitive, never stale.
    assert_eq!(hash_table_locations("probe=D:/x$1$1"), "probe=D:/x$1$1");
    assert_eq!(hash_table_locations(""), "");
}

// ---------------------------------------------------------------
// Editor build: no PATH snapshot in the static seed
// ---------------------------------------------------------------

/// Base: the seed copied every PATH name at construction, so a name
/// from the old PATH stayed "known" after PATH moved away from it
/// (GNU: `PATH=...` flushes the hash table and the next lookup misses).
#[test]
fn path_names_do_not_outlive_a_path_change() {
    let _env_lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT"]);
    let old_dir = unique_temp_dir("niubash-perf-stale-old");
    let new_dir = unique_temp_dir("niubash-perf-stale-new");
    write_command(&old_dir.join(probe_command_file_name("perfstale1350")));
    std::env::set_var("PATH", &old_dir);
    crate::completion::command::CommandCompleter::invalidate_command_caches();

    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from("."))));
    let highlighter = NiubashSyntaxHighlighter::new_with_commands_and_state(
        &SyntaxHighlightConfig::default(),
        std::iter::empty::<String>(),
        state,
    );
    let styled = highlighter.highlight("perfstale1350", 0);
    assert_eq!(
        style_of(&styled, "perfstale1350"),
        highlighter.style(SyntaxKind::Command)
    );

    std::env::set_var("PATH", &new_dir);
    let styled = highlighter.highlight("perfstale1350", 0);
    assert_eq!(
        style_of(&styled, "perfstale1350"),
        highlighter.style(SyntaxKind::UnknownToken),
        "a name from the previous PATH must not stay known"
    );
    let _ = std::fs::remove_dir_all(old_dir);
    let _ = std::fs::remove_dir_all(new_dir);
}

/// Base: the PATH seed listed every executable, so a POSIX name with a
/// `:` (or `\\`) was known. Without the seed the lazy probe must still
/// answer it; only `/` makes a word a path on POSIX hosts.
#[cfg(unix)]
#[test]
fn posix_path_names_with_colon_stay_known_without_the_seed() {
    let _env_lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH", "PATHEXT"]);
    let dir = unique_temp_dir("niubash-perf-colon");
    write_command(&dir.join("perfacme:task"));
    std::env::set_var("PATH", &dir);
    crate::completion::command::CommandCompleter::invalidate_command_caches();

    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from("."))));
    let highlighter = NiubashSyntaxHighlighter::new_with_commands_and_state(
        &SyntaxHighlightConfig::default(),
        std::iter::empty::<String>(),
        state,
    );
    let styled = highlighter.highlight("perfacme:task", 0);
    assert_eq!(
        style_of(&styled, "perfacme:task"),
        highlighter.style(SyntaxKind::Command),
        "a PATH executable named with a colon must paint as a command"
    );
    let _ = std::fs::remove_dir_all(dir);
}

// ---------------------------------------------------------------
// POSIX command names are case-sensitive (GNU findcmd.c)
// ---------------------------------------------------------------

/// Base: names were lowercased before every lookup, so `LS` painted as
/// a known command and a mixed-case PATH executable painted unknown.
#[cfg(unix)]
#[test]
fn posix_command_names_match_case_exactly() {
    let _env_lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("niubash-perf-case");
    write_command(&temp.join("PerfMixed1350"));
    let shell = shell_with_path(&temp.display().to_string());
    let (highlighter, _state) = live_highlighter(&shell);

    let styled = highlighter.highlight("PerfMixed1350", 0);
    assert_eq!(
        style_of(&styled, "PerfMixed1350"),
        highlighter.style(SyntaxKind::Command),
        "the exact spelling of a PATH executable is a known command"
    );
    let styled = highlighter.highlight("perfmixed1350", 0);
    assert_eq!(
        style_of(&styled, "perfmixed1350"),
        highlighter.style(SyntaxKind::UnknownToken),
        "another case of the name does not resolve on a POSIX host"
    );
    let styled = highlighter.highlight("LS", 0);
    assert_eq!(
        style_of(&styled, "LS"),
        highlighter.style(SyntaxKind::UnknownToken),
        "`LS` is not `ls` (bash: LS: command not found)"
    );
    let _ = std::fs::remove_dir_all(temp);
}

/// Guard: a function still paints known through the narrowed read,
/// with its exact name only (GNU function names are case-sensitive).
#[test]
fn functions_resolve_through_the_narrowed_live_read() {
    let _env_lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("niubash-perf-fn");
    let shell = shell_with_path(&temp.display().to_string());
    shell
        .borrow_mut()
        .execute_script("perf_fn1350() { :; }")
        .unwrap();
    let (highlighter, state) = live_highlighter(&shell);
    let styled = highlighter.highlight("perf_fn1350 x", 0);
    assert_eq!(
        style_of(&styled, "perf_fn1350"),
        highlighter.style(SyntaxKind::Command)
    );
    assert_eq!(probes(&state), 0, "a function answer needs no PATH image");
    let _ = std::fs::remove_dir_all(temp);
}

// ---------------------------------------------------------------
// Plugin names: allocation-free lookup, same answers
// ---------------------------------------------------------------

#[test]
fn has_plugin_command_agrees_with_plugin_command_names() {
    let mut state = CompletionState::new(PathBuf::from("."));
    state.load_completion_dirs(&[]);
    let names = state.plugin_command_names();
    assert!(!names.is_empty(), "the embedded definitions load");
    for name in &names {
        assert!(state.has_plugin_command(name, false), "{name}");
        assert!(
            state.has_plugin_command(&name.to_ascii_uppercase(), true),
            "{name}"
        );
    }
    assert!(!state.has_plugin_command("definitely-not-a-plugin-1350", true));
}

// ---------------------------------------------------------------
// Argument prefix check: one listing per settled directory
// ---------------------------------------------------------------

#[cfg(unix)]
fn age_directory(dir: &Path, by: Duration) {
    let file = std::fs::File::open(dir).unwrap();
    file.set_modified(SystemTime::now() - by).unwrap();
}

/// Base had no listing cache: every paint re-read the parent of every
/// non-existent argument word. (The scan counter is new with the fix,
/// so on base this pin fails to build.)
#[cfg(unix)]
#[test]
fn settled_directory_listing_serves_repeat_paints() {
    let temp = unique_temp_dir("niubash-perf-listing");
    for i in 0..50 {
        std::fs::write(temp.join(format!("entry{i:03}")), "").unwrap();
    }
    age_directory(&temp, Duration::from_secs(3600));
    let highlighter = NiubashSyntaxHighlighter::new(&SyntaxHighlightConfig::default());
    let word = temp.join("zz-no-such-entry").display().to_string();
    let line = format!("cat {word}");

    highlighter.highlight(&line, 0);
    let after_first = dir_listing_scan_count(&temp);
    for _ in 0..10 {
        highlighter.highlight(&line, 0);
    }
    // Counted for this fixture directory only, so tests scanning other
    // directories in parallel cannot disturb it.
    let reads_of_this_dir = dir_listing_scan_count(&temp) - after_first;
    assert_eq!(
        reads_of_this_dir, 0,
        "a settled listing must serve repeat paints (saw {reads_of_this_dir} rescans)"
    );
    let _ = std::fs::remove_dir_all(temp);
}

/// Guard: a new entry moves the directory mtime, so the prefix answer
/// follows the filesystem on the very next paint.
#[cfg(unix)]
#[test]
fn listing_cache_follows_a_new_entry() {
    let temp = unique_temp_dir("niubash-perf-listing-new");
    std::fs::write(temp.join("alpha"), "").unwrap();
    age_directory(&temp, Duration::from_secs(3600));
    let highlighter = NiubashSyntaxHighlighter::new(&SyntaxHighlightConfig::default());
    let word = temp.join("zulu").display().to_string();
    let line = format!("cat {word}");
    let styled = highlighter.highlight(&line, 0);
    assert_eq!(
        style_of(&styled, &word),
        highlighter.style(SyntaxKind::Default)
    );

    std::fs::write(temp.join("zulu-later.txt"), "").unwrap();
    let styled = highlighter.highlight(&line, 0);
    assert_eq!(
        style_of(&styled, &word),
        highlighter.style(SyntaxKind::PathPrefix),
        "the new entry must be visible to the prefix check at once"
    );
    let _ = std::fs::remove_dir_all(temp);
}

/// Guard: a directory modified inside the racy window is never cached.
#[cfg(unix)]
#[test]
fn fresh_directory_listing_is_not_cached() {
    let temp = unique_temp_dir("niubash-perf-listing-racy");
    std::fs::write(temp.join("one"), "").unwrap();
    let highlighter = NiubashSyntaxHighlighter::new(&SyntaxHighlightConfig::default());
    let line = format!("cat {}", temp.join("zz").display());
    highlighter.highlight(&line, 0);
    let cached = DIR_LISTINGS.lock().unwrap().contains_key(&temp);
    assert!(!cached, "a just-modified directory must not be cached");
    let _ = std::fs::remove_dir_all(temp);
}
