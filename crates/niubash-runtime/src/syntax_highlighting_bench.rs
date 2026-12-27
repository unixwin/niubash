//! Micro-benchmarks for the highlighter hot paths (perf dossier).
//! Ignored by default; run in release:
//!   cargo test -p niubash-runtime --release --lib -- --ignored --nocapture bench_
//! The file uses only items that exist on the unpatched tree too, so the
//! same file measures base and patch.

use super::*;
use std::time::Instant;

fn fixture_dir(tag: &str, entries: usize) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("niu-bench-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for i in 0..entries {
        let path = dir.join(format!("tool{i:05}"));
        std::fs::write(&path, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    // Settle the directory mtime (see DIR_LISTING_RACY_WINDOW).
    #[cfg(unix)]
    std::fs::File::open(&dir)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600))
        .unwrap();
    dir
}

fn live(
    path: &str,
) -> (
    std::rc::Rc<std::cell::RefCell<crate::shell::Shell>>,
    NiubashSyntaxHighlighter,
    Arc<Mutex<CompletionState>>,
) {
    let mut shell = crate::shell::Shell::new().unwrap();
    shell.session_mut().variables().set("PATH", path);
    // A realistic variable table: ~120 exported variables.
    for i in 0..120 {
        shell
            .session_mut()
            .variables()
            .set(&format!("BENCH_VAR_{i}"), &"x".repeat(40));
    }
    let shell = std::rc::Rc::new(std::cell::RefCell::new(shell));
    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from("."))));
    let highlighter = NiubashSyntaxHighlighter::new_with_commands_and_state(
        &SyntaxHighlightConfig::default(),
        std::iter::empty::<String>(),
        state.clone(),
    )
    .with_shell(shell.clone());
    (shell, highlighter, state)
}

fn report(name: &str, iterations: usize, started: Instant) {
    let micros = started.elapsed().as_secs_f64() * 1e6 / iterations as f64;
    println!("BENCH {name}: {micros:.2} us/iter ({iterations} iters)");
}

/// Typing a PATH command: one paint per keystroke, command word outside
/// the static seed (B1).
#[test]
#[ignore]
fn bench_paint_path_command_word() {
    let dir = fixture_dir("paint", 2000);
    let path = format!("{}:/usr/bin:/bin", dir.display());
    let (_shell, highlighter, _state) = live(&path);
    let line = "tool01999 --flag value";
    highlighter.highlight(line, 0); // build the PATH image once
    let n = 5000;
    let started = Instant::now();
    for _ in 0..n {
        std::hint::black_box(highlighter.highlight(line, 0));
    }
    report("paint_path_command_word", n, started);
    let _ = std::fs::remove_dir_all(dir);
}

/// First paint after a command line ran: the engine re-serialized the
/// hash table (hit bump + new map order) (B2).
#[test]
#[ignore]
fn bench_first_paint_after_hash_churn() {
    let dir = fixture_dir("churn", 2000);
    let path = format!("{}:/usr/bin:/bin", dir.display());
    let (shell, highlighter, state) = live(&path);
    let line = "tool01999 --flag value";
    let n = 300;
    let started = Instant::now();
    for i in 0..n {
        let table = format!(
            "ls=/usr/bin/ls\u{1e}{i}\u{1e}1\u{1e}0\u{1f}git=/usr/bin/git\u{1e}{}\u{1e}2\u{1e}0",
            i + 1
        );
        shell
            .borrow_mut()
            .session_mut()
            .variables()
            .set("__RUBASH_HASH_TABLE", &table);
        std::hint::black_box(highlighter.highlight(line, 0));
    }
    report("first_paint_after_hash_churn", n, started);
    println!(
        "BENCH first_paint_after_hash_churn: PATH image builds = {}",
        state.lock().unwrap().command_probe.probe_count()
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// Argument words that are not paths, in a large directory (B3).
#[test]
#[ignore]
fn bench_paint_argument_words_large_dir() {
    let dir = fixture_dir("args", 20000);
    let line = format!("cat {d}/zz-a {d}/zz-b {d}/zz-c", d = dir.display());
    let highlighter = NiubashSyntaxHighlighter::new(&SyntaxHighlightConfig::default());
    highlighter.highlight(&line, 0);
    let n = 300;
    let started = Instant::now();
    for _ in 0..n {
        std::hint::black_box(highlighter.highlight(&line, 0));
    }
    report("paint_argument_words_20k_dir", n, started);
    let _ = std::fs::remove_dir_all(dir);
}

/// Editor build: highlighter construction with a cold command cache and
/// a 4000-entry PATH directory in the process PATH (B4).
#[test]
#[ignore]
fn bench_highlighter_construction_cold_path() {
    let _env_lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH"]);
    let dir = fixture_dir("ctor", 4000);
    std::env::set_var("PATH", format!("{}:/usr/bin:/bin", dir.display()));
    let state = Arc::new(Mutex::new(CompletionState::new(PathBuf::from("."))));
    let n = 50;
    let started = Instant::now();
    for _ in 0..n {
        crate::completion::command::CommandCompleter::invalidate_command_caches();
        std::hint::black_box(NiubashSyntaxHighlighter::new_with_commands_and_state(
            &SyntaxHighlightConfig::default(),
            std::iter::empty::<String>(),
            state.clone(),
        ));
    }
    report("highlighter_construction_cold_path_4k", n, started);
    let n = 200;
    let started = Instant::now();
    for _ in 0..n {
        std::hint::black_box(NiubashSyntaxHighlighter::new_with_commands_and_state(
            &SyntaxHighlightConfig::default(),
            std::iter::empty::<String>(),
            state.clone(),
        ));
    }
    report("highlighter_construction_warm_cache_4k", n, started);
    let _ = std::fs::remove_dir_all(dir);
}
