mod tests {
    use super::super::*;
    use std::process::{Command, Stdio};
    use std::time::Duration;

    /// Fixtures are real repositories: the segment now reads the user's git,
    /// so the tests drive the same path production does. A `false` means git
    /// is not on PATH; the fixture then aborts quietly instead of failing a
    /// machine that has no git.
    fn git(dir: &Path, args: &[&str]) -> bool {
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }

    fn init_repo(dir: &Path) -> bool {
        git(dir, &["init", "--quiet", "--initial-branch=main", "."])
    }

    fn repo_with_commit(dir: &Path) -> bool {
        init_repo(dir)
            && git(dir, &["add", "-A"])
            && git(dir, &["commit", "--quiet", "--allow-empty", "-m", "init"])
    }

    /// Drive one segment read to its settled value under the #685
    /// cache: the first call only triggers the background refresh, so
    /// wait for the landing (event-driven, never a poll), then read
    /// again.
    fn settled_segment(dir: &Path) -> Option<String> {
        let _ = branch_segment(dir);
        assert!(
            wait_for_segment_cache_idle(Duration::from_secs(30)),
            "the segment refresh must land"
        );
        branch_segment(dir)
    }

    /// `render` over a settled cache (see `settled_segment`).
    fn settled_render(dir: &Path) -> String {
        let _ = settled_segment(dir);
        render(dir)
    }

    fn git_stdout(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        match output {
            Ok(output) if output.status.success() => {
                String::from_utf8_lossy(&output.stdout).trim().to_string()
            }
            _ => String::new(),
        }
    }

    #[test]
    fn non_repository_renders_without_branch() {
        let tmp = tempfile::tempdir().unwrap();
        let left = render(tmp.path());
        assert!(left.contains("$ "), "{left:?}");
        assert!(
            !left.contains("\u{1b}[36m"),
            "no cyan outside a repo: {left:?}"
        );
        assert!(left.contains(&user_name()), "{left:?}");
    }

    #[test]
    fn clean_repo_shows_branch_without_dirty_mark() {
        let tmp = tempfile::tempdir().unwrap();
        if !repo_with_commit(tmp.path()) {
            return;
        }
        let left = settled_render(tmp.path());
        assert!(left.contains("(main)"), "{left:?}");
        assert!(!left.contains("(main*)"), "{left:?}");
    }

    #[test]
    fn dirty_worktree_appends_the_star() {
        let tmp = tempfile::tempdir().unwrap();
        if !repo_with_commit(tmp.path()) {
            return;
        }
        std::fs::write(tmp.path().join("tracked.txt"), b"v1").unwrap();
        if !git(tmp.path(), &["add", "tracked.txt"])
            || !git(tmp.path(), &["commit", "--quiet", "-m", "add"])
        {
            return;
        }
        std::fs::write(tmp.path().join("tracked.txt"), b"v2").unwrap();
        let left = settled_render(tmp.path());
        assert!(left.contains("(main*)"), "{left:?}");
    }

    #[test]
    fn untracked_file_marks_dirty() {
        let tmp = tempfile::tempdir().unwrap();
        if !repo_with_commit(tmp.path()) {
            return;
        }
        std::fs::write(tmp.path().join("brand-new.txt"), b"x").unwrap();
        let left = settled_render(tmp.path());
        assert!(left.contains("(main*)"), "{left:?}");
    }

    #[test]
    fn unborn_head_shows_the_branch() {
        // A fresh `git init` has no commit yet; the previous libgit2 read
        // errored here and the segment vanished, which is not what Git Bash
        // does (owner-visible: a brand-new repository showed no branch).
        let tmp = tempfile::tempdir().unwrap();
        if !init_repo(tmp.path()) {
            return;
        }
        let left = settled_render(tmp.path());
        assert!(left.contains("(main)"), "{left:?}");
    }

    #[test]
    fn detached_head_shows_the_short_sha() {
        let tmp = tempfile::tempdir().unwrap();
        if !repo_with_commit(tmp.path()) || !git(tmp.path(), &["switch", "--detach", "HEAD"]) {
            return;
        }
        let full = git_stdout(tmp.path(), &["rev-parse", "HEAD"]);
        if full.len() < 7 {
            return;
        }
        let left = settled_render(tmp.path());
        assert!(left.contains(&full[..7]), "{left:?}");
    }

    #[test]
    fn linked_worktree_reads_its_own_branch() {
        // Linked worktrees mark the repository with a `.git` *file*; the walk
        // has to accept that form and read the worktree's own HEAD.
        let main = tempfile::tempdir().unwrap();
        if !repo_with_commit(main.path()) {
            return;
        }
        let linked = tempfile::tempdir().unwrap();
        let linked_path = linked.path().join("wt");
        if !git(
            main.path(),
            &[
                "worktree",
                "add",
                "--quiet",
                linked_path.to_str().unwrap(),
                "-b",
                "side",
            ],
        ) {
            return;
        }
        assert!(crate::git_prompt_cache::find_worktree(&linked_path).is_some());
        let left = settled_render(&linked_path);
        assert!(left.contains("(side)"), "{left:?}");
    }

    #[test]
    fn home_directory_abbreviates_to_tilde() {
        let home = std::env::var("USERPROFILE").unwrap();
        let sub = Path::new(&home).join("Docs");
        let shown = display_cwd(&sub);
        assert_eq!(shown, "~/Docs");
    }

    #[test]
    fn drive_path_renders_in_posix_persona_form() {
        let cwd = Path::new("D:\\repo\\niubash");
        assert_eq!(display_cwd(cwd), "/d/repo/niubash");
    }

    #[test]
    fn prompt_is_within_the_render_budget() {
        // 120ms budget (owner red line). Since #685 a render only reads
        // the segment cache, so this catches a regression that puts a
        // spawn or a wait back on the draw path.
        let tmp = tempfile::tempdir().unwrap();
        if !repo_with_commit(tmp.path()) {
            return;
        }
        let _ = settled_segment(tmp.path());
        let start = std::time::Instant::now();
        for _ in 0..10 {
            let _ = render(tmp.path());
        }
        let per_call = start.elapsed() / 10;
        assert!(
            per_call.as_millis() < 120,
            "per-prompt render took {per_call:?}, budget is 120ms"
        );
    }
}
