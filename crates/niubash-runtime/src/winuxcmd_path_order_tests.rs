use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

fn unique_temp_dir(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("{}-{}-{}", prefix, std::process::id(), nanos))
}

/// RAII guard restoring the process-global PATH when the test ends
/// (mirrors the Windows-only `tests::SavedPath`: libtest is pinned
/// to one thread repo-wide, so no test races this).
struct SavedPath(Option<std::ffi::OsString>);
impl SavedPath {
    fn set(dirs: &[PathBuf]) -> Self {
        let saved = std::env::var_os("PATH");
        let joined = std::env::join_paths(dirs).unwrap();
        std::env::set_var("PATH", &joined);
        SavedPath(saved)
    }
}
impl Drop for SavedPath {
    fn drop(&mut self) {
        if let Some(ref value) = self.0 {
            std::env::set_var("PATH", value);
        } else {
            std::env::remove_var("PATH");
        }
    }
}

fn git_file_name() -> &'static str {
    if cfg!(windows) {
        "git.exe"
    } else {
        "git"
    }
}

/// RAII guard for one environment variable (the switch under test,
/// and the activation skip the injection entry requires).
struct SavedEnv {
    name: &'static str,
    saved: Option<std::ffi::OsString>,
}

impl SavedEnv {
    fn set(name: &'static str, value: Option<&str>) -> Self {
        let saved = std::env::var_os(name);
        match value {
            Some(value) => std::env::set_var(name, value),
            None => std::env::remove_var(name),
        }
        SavedEnv { name, saved }
    }
}

impl Drop for SavedEnv {
    fn drop(&mut self) {
        match &self.saved {
            Some(value) => std::env::set_var(self.name, value),
            None => std::env::remove_var(self.name),
        }
    }
}

/// A name only the bundled tree carries, so its first hit proves
/// the bundled dirs stay reachable in every switch state.
const BUNDLED_ONLY_NAME: &str = "niu-bundled-only-probe";

/// Stage for the #1050 PATH-priority pins: a fake bundled root
/// whose `usr/bin` carries git + bash + sh + one bundled-only name,
/// and a user directory holding the user's own git AND bash — the
/// whq12520 shape (one shared shim directory), where promoting the
/// directory for git's sake used to drag its bash/sh ahead of the
/// bundled ones too.
struct PriorityStage {
    root: PathBuf,
    bundled_bin: PathBuf,
    user_dir: PathBuf,
    other_dir: PathBuf,
}

fn priority_stage(tag: &str, user_has_git: bool) -> PriorityStage {
    let root = unique_temp_dir(tag);
    let bundled_bin = root.join("usr").join("bin");
    std::fs::create_dir_all(&bundled_bin).unwrap();
    std::fs::write(bundled_bin.join("winuxcmd.exe"), b"").unwrap();
    for name in [git_file_name(), "bash", "sh", BUNDLED_ONLY_NAME] {
        std::fs::write(bundled_bin.join(name), b"bundled").unwrap();
    }
    let user_dir = unique_temp_dir(&format!("{tag}-user"));
    std::fs::create_dir_all(&user_dir).unwrap();
    if user_has_git {
        std::fs::write(user_dir.join(git_file_name()), b"user").unwrap();
    }
    std::fs::write(user_dir.join("bash"), b"user").unwrap();
    let other_dir = unique_temp_dir(&format!("{tag}-other"));
    std::fs::create_dir_all(&other_dir).unwrap();
    PriorityStage {
        root,
        bundled_bin,
        user_dir,
        other_dir,
    }
}

impl Drop for PriorityStage {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(&self.user_dir);
        let _ = std::fs::remove_dir_all(&self.other_dir);
    }
}

/// Run the real injection entry with the stage's user dirs as the
/// inherited PATH and the given `NIU_USER_PATH_FIRST` state
/// (`None` = unset); returns the resulting PATH string.
fn injected_path(stage: &PriorityStage, switch: Option<&str>) -> String {
    let _saved_path = SavedPath::set(&[stage.user_dir.clone(), stage.other_dir.clone()]);
    let _saved_skip = SavedEnv::set("NIU_SKIP_WINUXCMD_ACTIVATION", Some("1"));
    let _saved_switch = SavedEnv::set("NIU_USER_PATH_FIRST", switch);
    ensure_on_path_with_override(Some(&stage.root)).unwrap();
    std::env::var("PATH").unwrap()
}

fn first_hit(path: &str, name: &str) -> Option<PathBuf> {
    std::env::split_paths(path).find(|dir| dir.join(name).is_file())
}

/// niubash#1050, captain ruling 2026-11-24: the bundled dirs are
/// first BY DEFAULT (the #1054 directory promotion is gone), so a
/// user directory that happens to hold both git and bash — scoop
/// shims — shadows nothing: git, bash and sh all first-hit the
/// bundled tree.
#[test]
fn issue1050_default_bundled_dirs_win_first_hit() {
    let stage = priority_stage("winuxcmd-1050-default", true);
    let path = injected_path(&stage, None);
    for name in [git_file_name(), "bash", "sh", BUNDLED_ONLY_NAME] {
        assert_eq!(
            first_hit(&path, name),
            Some(stage.bundled_bin.clone()),
            "{name} must first-hit the bundled dir by default; PATH={path}"
        );
    }
    // The bundled dirs stay ahead of the rest of the user's PATH.
    let parts: Vec<PathBuf> = std::env::split_paths(&path).collect();
    let bundled_pos = parts
        .iter()
        .position(|dir| *dir == stage.bundled_bin)
        .expect("bundled usr/bin injected");
    let other_pos = parts
        .iter()
        .position(|dir| *dir == stage.other_dir)
        .expect("other user dir kept");
    assert!(
        bundled_pos < other_pos,
        "bundled dirs stay ahead of user PATH; PATH={path}"
    );
}

/// Shared staging for the PATH first-hit pins: a fake bundled root
/// (with a git in `usr/bin`, as niugit ships) and two plain
/// directories, one holding a user git.
struct PromotionStage {
    root: PathBuf,
    bundled_bin: PathBuf,
    user_git_dir: PathBuf,
    other_dir: PathBuf,
}

fn promotion_stage(tag: &str) -> PromotionStage {
    let root = unique_temp_dir(tag);
    let bundled_bin = root.join("usr").join("bin");
    std::fs::create_dir_all(&bundled_bin).unwrap();
    std::fs::write(bundled_bin.join("winuxcmd.exe"), b"").unwrap();
    std::fs::write(bundled_bin.join(git_file_name()), b"bundled").unwrap();
    let user_git_dir = unique_temp_dir(&format!("{tag}-user-git"));
    std::fs::create_dir_all(&user_git_dir).unwrap();
    std::fs::write(user_git_dir.join(git_file_name()), b"user").unwrap();
    let other_dir = unique_temp_dir(&format!("{tag}-other"));
    std::fs::create_dir_all(&other_dir).unwrap();
    PromotionStage {
        root,
        bundled_bin,
        user_git_dir,
        other_dir,
    }
}

impl Drop for PromotionStage {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(&self.user_git_dir);
        let _ = std::fs::remove_dir_all(&self.other_dir);
    }
}

fn injected_dirs(stage: &PromotionStage) -> Vec<PathBuf> {
    injected_path_dirs(&stage.root, &stage.bundled_bin.join("winuxcmd.exe"))
}

/// niubash#1067 × #1050 adjudication: the credential seed's gate is
/// the first-git-on-PATH verdict, not the promotion mechanism — the
/// same staging must answer `true` for the bundled-first order and
/// `false` for the user-first order (today produced by the #1050
/// promotion; after the adjudication deletes it, by
/// `NIU_USER_PATH_FIRST`), and `false` when no git resolves at all.
#[test]
fn issue1067_first_git_verdict_follows_first_hit() {
    let stage = promotion_stage("winuxcmd-1067-first-hit");
    let bundled = injected_dirs(&stage);
    let sep = path_list_separator();
    let bundled_first = format!(
        "{}{}{}{}{}",
        stage.bundled_bin.display(),
        sep,
        stage.other_dir.display(),
        sep,
        stage.user_git_dir.display()
    );
    let entries: Vec<&str> = bundled_first.split(sep).collect();
    assert!(
        first_git_dir_is_bundled(&entries, &bundled),
        "bundled git leads PATH={bundled_first}"
    );
    let user_first = format!(
        "{}{}{}{}{}",
        stage.user_git_dir.display(),
        sep,
        stage.bundled_bin.display(),
        sep,
        stage.other_dir.display()
    );
    let entries: Vec<&str> = user_first.split(sep).collect();
    assert!(
        !first_git_dir_is_bundled(&entries, &bundled),
        "user git leads PATH={user_first}"
    );
    let _ = std::fs::remove_file(stage.bundled_bin.join(git_file_name()));
    let _ = std::fs::remove_file(stage.user_git_dir.join(git_file_name()));
    let entries: Vec<&str> = bundled_first.split(sep).collect();
    assert!(
        !first_git_dir_is_bundled(&entries, &bundled),
        "no git on PATH={bundled_first}"
    );
}

/// niubash#1110 (captain ruling re-scoping the #1100 pin): the
/// credential seed's gate judges the session's *effective* PATH —
/// the inherited PATH with the injection applied — not the
/// inherited PATH alone. The #1100 host-failing shape (an
/// inherited PATH whose only git is the user's) must now ALLOW
/// the seed in the default mode, because the bundled dirs prepend
/// and the bundled git leads the session; the veto survives only
/// where the user's git really does lead the session, i.e.
/// `NIU_USER_PATH_FIRST=1` with the foreign git ahead of the
/// appended bundled dirs.
#[test]
fn issue1110_seed_gate_judges_the_effective_path() {
    let stage = promotion_stage("winuxcmd-1110-seed-gate");
    let bundled = injected_dirs(&stage);
    let user_only = stage.user_git_dir.display().to_string();
    assert!(
        credential_seed_allowed_on_effective_path(&user_only, &bundled, false),
        "default mode: the bundled git leads the effective PATH built from \
         inherited PATH={user_only}, so the seed must be planted (niubash#1110)"
    );
    assert!(
        !credential_seed_allowed_on_effective_path(&user_only, &bundled, true),
        "user-first mode: the user git leads the effective PATH built from \
         inherited PATH={user_only}, so the seed must be vetoed (niubash#1100)"
    );
    let sep = path_list_separator();
    let bundled_first = format!(
        "{}{}{}",
        stage.bundled_bin.display(),
        sep,
        stage.user_git_dir.display()
    );
    assert!(
        credential_seed_allowed_on_effective_path(&bundled_first, &bundled, false),
        "bundled git first on inherited PATH={bundled_first} must allow the seed"
    );
    assert!(
        !credential_seed_allowed_on_effective_path(&bundled_first, &bundled, true),
        "user-first mode re-appends the bundled dirs behind the inherited \
         order, so the user git leads PATH={bundled_first} and must veto the seed"
    );
    let no_git = stage.other_dir.display().to_string();
    assert!(
        credential_seed_allowed_on_effective_path(&no_git, &bundled, false),
        "no git on inherited PATH={no_git} must allow the seed (default mode)"
    );
    assert!(
        credential_seed_allowed_on_effective_path(&no_git, &bundled, true),
        "no git on inherited PATH={no_git} must allow the seed (user-first mode)"
    );
}

/// `NIU_USER_PATH_FIRST=0` is the default spelled out: bundled wins.
#[test]
fn issue1050_switch_zero_behaves_like_default() {
    let stage = priority_stage("winuxcmd-1050-switch0", true);
    let path = injected_path(&stage, Some("0"));
    for name in [git_file_name(), "bash"] {
        assert_eq!(
            first_hit(&path, name),
            Some(stage.bundled_bin.clone()),
            "{name} must first-hit the bundled dir with switch=0; PATH={path}"
        );
    }
}

/// `NIU_USER_PATH_FIRST=1`: the user's inherited PATH order wins
/// wholesale — the user's git and bash first-hit the user dir —
/// while the bundled dirs append behind it, so a bundled-only
/// command still resolves as a fallback.
#[test]
fn issue1050_switch_one_user_path_wins_bundled_stays_reachable() {
    let stage = priority_stage("winuxcmd-1050-switch1", true);
    let path = injected_path(&stage, Some("1"));
    for name in [git_file_name(), "bash"] {
        assert_eq!(
            first_hit(&path, name),
            Some(stage.user_dir.clone()),
            "{name} must first-hit the user dir with switch=1; PATH={path}"
        );
    }
    assert_eq!(
        first_hit(&path, BUNDLED_ONLY_NAME),
        Some(stage.bundled_bin.clone()),
        "bundled-only command must stay reachable with switch=1; PATH={path}"
    );
    // User order is preserved whole, bundled dirs behind all of it.
    let parts: Vec<PathBuf> = std::env::split_paths(&path).collect();
    let user_pos = parts
        .iter()
        .position(|dir| *dir == stage.user_dir)
        .expect("user dir kept");
    let other_pos = parts
        .iter()
        .position(|dir| *dir == stage.other_dir)
        .expect("other user dir kept");
    let bundled_pos = parts
        .iter()
        .position(|dir| *dir == stage.bundled_bin)
        .expect("bundled usr/bin injected");
    assert!(
        user_pos < other_pos && other_pos < bundled_pos,
        "user PATH order first, bundled appended; PATH={path}"
    );
}

/// With no user git anywhere, injection changes PATH by exactly
/// the bundled prepend and nothing else (the deleted promotion had
/// no observable effect in this shape either — invariance guard).
#[test]
fn issue1050_without_user_git_injection_is_pure_prepend() {
    let stage = priority_stage("winuxcmd-1050-no-user-git", false);
    let original = std::env::join_paths([stage.user_dir.clone(), stage.other_dir.clone()])
        .unwrap()
        .to_string_lossy()
        .to_string();
    let exe = stage.bundled_bin.join("winuxcmd.exe");
    let expected = path_with_dirs_prepended(&original, &injected_path_dirs(&stage.root, &exe));
    let path = injected_path(&stage, None);
    assert_eq!(
        std::env::split_paths(&path).collect::<Vec<_>>(),
        std::env::split_paths(&expected).collect::<Vec<_>>(),
        "PATH={path}"
    );
}

#[test]
fn issue1002_reconcile_env_faces_provisions_and_heals_env_exe() {
    let root = unique_temp_dir("winuxcmd-1002-env-faces");
    let usr_bin = root.join("usr").join("bin");
    let entry_bin = root.join("bin");
    std::fs::create_dir_all(&usr_bin).unwrap();
    std::fs::create_dir_all(&entry_bin).unwrap();
    let engine = usr_bin.join("winuxcmd.exe");
    std::fs::write(&engine, b"the installed engine").unwrap();

    // Creates missing env.exe in both usr/bin and bin.
    let created = reconcile_env_faces(&root, false);
    assert_eq!(created.created.len(), 2, "{created:?}");
    assert!(created.failed.is_empty(), "{created:?}");
    assert!(crate::shell_links::same_file(
        &engine,
        &usr_bin.join("env.exe")
    ));
    assert!(crate::shell_links::same_file(
        &engine,
        &entry_bin.join("env.exe")
    ));

    // Stale env.exe is skipped without --force and healed+backed up with --force.
    let stale = entry_bin.join("env.exe");
    std::fs::remove_file(&stale).unwrap();
    std::fs::write(&stale, b"stale env binary").unwrap();
    let skipped = reconcile_env_faces(&root, false);
    assert_eq!(skipped.already_current.len(), 1, "{skipped:?}");
    assert_eq!(skipped.skipped.len(), 1, "{skipped:?}");

    let healed = reconcile_env_faces(&root, true);
    assert_eq!(healed.created.len(), 1, "{healed:?}");
    assert_eq!(healed.backed_up.len(), 1, "{healed:?}");
    assert!(crate::shell_links::same_file(&engine, &stale));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn issue1067_gitconfig_detects_unscoped_credential_helper_only() {
    assert!(gitconfig_has_unscoped_credential_helper(
        "[credential]\n\thelper = manager\n"
    ));
    assert!(gitconfig_has_unscoped_credential_helper(
        "[credential]\n\thelper =\n"
    ));
    assert!(gitconfig_has_unscoped_credential_helper(
        "[Credential]\n  HELPER = store\n[user]\n  name = Alice\n"
    ));
    assert!(!gitconfig_has_unscoped_credential_helper(
        "[credential \"https://github.com\"]\n\thelper = !gh auth git-credential\n"
    ));
    assert!(!gitconfig_has_unscoped_credential_helper(
        "[user]\n\tname = Alice\n# [credential]\n# helper = store\n"
    ));
}

#[test]
fn issue1067_format_credential_helper_command_handles_spaces_and_quotes() {
    assert_eq!(
        format_git_credential_helper_command(Path::new(
            r"C:\Program Files\Git\mingw64\bin\git-credential-manager.exe"
        )),
        "!'C:/Program Files/Git/mingw64/bin/git-credential-manager.exe'"
    );
    assert_eq!(
        format_git_credential_helper_command(Path::new(
            r"C:\Users\O'Brien\gcm\git-credential-manager.exe"
        )),
        "!'C:/Users/O'\\''Brien/gcm/git-credential-manager.exe'"
    );
}

#[test]
fn issue1067_host_gcm_candidates_include_standard_locations() {
    use std::ffi::OsStr;
    let candidates = host_gcm_candidates_from_env(
        Some(OsStr::new(r"C:/Program Files")),
        Some(OsStr::new(r"C:/Program Files (x86)")),
        Some(OsStr::new(r"C:/Users/alice/AppData/Local")),
        Some(OsStr::new(r"C:/Users/alice")),
    );
    assert!(candidates.contains(&PathBuf::from(
        r"C:/Program Files/Git/mingw64/bin/git-credential-manager.exe"
    )));
    assert!(candidates.contains(&PathBuf::from(
        r"C:/Program Files/Git Credential Manager/git-credential-manager.exe"
    )));
    assert!(candidates.contains(&PathBuf::from(
        r"C:/Users/alice/AppData/Local/Programs/Git/mingw64/bin/git-credential-manager.exe"
    )));
    assert!(candidates.contains(&PathBuf::from(
        r"C:/Users/alice/scoop/apps/git/current/mingw64/bin/git-credential-manager.exe"
    )));
    assert!(candidates.contains(&PathBuf::from(
        r"C:/Program Files/Git/mingw64/libexec/git-core/git-credential-manager-core.exe"
    )));
}

#[test]
fn issue1109_host_gcm_candidates_include_ucrt64_locations() {
    use std::ffi::OsStr;
    let candidates = host_gcm_candidates_from_env(
        Some(OsStr::new(r"C:/Program Files")),
        Some(OsStr::new(r"C:/Program Files (x86)")),
        Some(OsStr::new(r"C:/Users/alice/AppData/Local")),
        Some(OsStr::new(r"C:/Users/alice")),
    );
    // Git for Windows 2.56+ installs GCM under the ucrt64 prefix
    // (niubash#1109); the mingw64 locations stay probed for
    // pre-2.56 installs (see the #1067 pin above).
    assert!(candidates.contains(&PathBuf::from(
        r"C:/Program Files/Git/ucrt64/bin/git-credential-manager.exe"
    )));
    assert!(candidates.contains(&PathBuf::from(
        r"C:/Program Files/Git/ucrt64/libexec/git-core/git-credential-manager.exe"
    )));
    assert!(candidates.contains(&PathBuf::from(
        r"C:/Users/alice/AppData/Local/Programs/Git/ucrt64/bin/git-credential-manager.exe"
    )));
    assert!(candidates.contains(&PathBuf::from(
        r"C:/Users/alice/scoop/apps/git/current/ucrt64/bin/git-credential-manager.exe"
    )));
    assert!(candidates.contains(&PathBuf::from(
        r"C:/Program Files/Git/ucrt64/libexec/git-core/git-credential-manager-core.exe"
    )));
    assert!(candidates.contains(&PathBuf::from(
        r"C:/Program Files/Git/ucrt64/bin/git-credential-manager-core.exe"
    )));
}

/// led by the *user* layer's block, so a git living in the user
/// layer is the session's first git even though it is not the
/// bundled (machine) git. The gate must judge the session blocks
/// against the machine bundled set: the user-layer git vetoes the
/// seed; with no user-layer git, the bundled git leads and the
/// seed is allowed.
#[test]
fn issue1144_seed_gate_judges_the_dual_layer_session_path() {
    use crate::dual_layer::{session_path_blocks, ScopePriority};
    let stage = promotion_stage("winuxcmd-1144-seed-gate");
    let bundled = injected_dirs(&stage);
    // A user layer whose usr/local/bin holds the user's own git.
    let user_root = unique_temp_dir("winuxcmd-1144-user-layer");
    let user_bin = user_root.join("usr").join("local").join("bin");
    std::fs::create_dir_all(&user_bin).unwrap();
    std::fs::write(user_bin.join(git_file_name()), b"user").unwrap();
    let app_root = stage.root.parent().unwrap().to_path_buf();
    let session_dirs = session_path_blocks(&user_root, &stage.root, &app_root, ScopePriority::User);
    let inherited = stage.other_dir.display().to_string();
    assert!(
        !credential_seed_allowed_on_session_path(&inherited, &session_dirs, &bundled, false),
        "the user-layer git leads the dual-layer session PATH and must veto the seed"
    );
    // Control: no git in the user layer — the bundled git is the
    // session's first git and the seed is allowed.
    std::fs::remove_file(user_bin.join(git_file_name())).unwrap();
    assert!(
        credential_seed_allowed_on_session_path(&inherited, &session_dirs, &bundled, false),
        "with no user-layer git, the bundled git leads the session and allows the seed"
    );
    let _ = std::fs::remove_dir_all(&user_root);
}

#[cfg(unix)]
#[test]
fn backup_claim_preserves_a_dangling_symlink() {
    let dir = unique_temp_dir("occupied-backup");
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("awk.exe");
    let image = dir.join("engine.exe");
    std::fs::write(&target, b"original").unwrap();
    std::fs::write(&image, b"engine").unwrap();
    let occupied = winuxcmd_shims::move_to_backup(&target).unwrap();
    std::fs::rename(&occupied, &target).unwrap();
    std::os::unix::fs::symlink("missing", &occupied).unwrap();

    let backup = winuxcmd_shims::replace_with_link_keeping_backup(&image, &target)
        .unwrap()
        .unwrap();
    assert_ne!(backup, occupied);
    assert_eq!(std::fs::read_link(occupied).unwrap(), Path::new("missing"));
    assert_eq!(std::fs::read(backup).unwrap(), b"original");
    assert_eq!(std::fs::read(target).unwrap(), b"engine");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn backup_claim_has_exactly_one_winner() {
    let dir = unique_temp_dir("competing-backups");
    std::fs::create_dir_all(&dir).unwrap();
    let backup = dir.join("same.bak");
    let barrier = std::sync::Barrier::new(2);
    let compete = |name: &str| {
        let source = dir.join(name);
        std::fs::write(&source, name).unwrap();
        barrier.wait();
        match winuxcmd_shims::move_without_replace(&source, &backup) {
            Ok(()) => {
                assert!(!source.exists());
                assert_eq!(std::fs::read_to_string(&backup).unwrap(), name);
                true
            }
            Err(e) => {
                assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
                assert_eq!(std::fs::read_to_string(&source).unwrap(), name);
                false
            }
        }
    };
    std::thread::scope(|scope| {
        let first = scope.spawn(|| compete("first"));
        let second = scope.spawn(|| compete("second"));
        assert_ne!(first.join().unwrap(), second.join().unwrap());
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn backup_claim_keeps_an_intervening_file_during_install_and_restore() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("awk.exe");
    let image = dir.path().join("engine");
    std::fs::write(&image, b"image").unwrap();
    std::fs::write(&target, b"original").unwrap();
    let backup = winuxcmd_shims::move_to_backup(&target).unwrap();
    std::fs::write(&target, b"other").unwrap();
    assert!(winuxcmd_shims::materialize_link(&image, &target).is_err());
    assert!(winuxcmd_shims::move_without_replace(&backup, &target).is_err());
    assert_eq!(std::fs::read(target).unwrap(), b"other");
    assert_eq!(std::fs::read(backup).unwrap(), b"original");
}

#[test]
fn backup_claim_restores_original_when_install_fails() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("awk.exe");
    std::fs::write(&target, b"original").unwrap();
    let missing = dir.path().join("missing.exe");
    assert!(winuxcmd_shims::replace_with_link_keeping_backup(&missing, &target).is_err());
    assert_eq!(std::fs::read(target).unwrap(), b"original");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn backup_claim_copy_publishes_once_and_cleans_up_on_collision() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("awk.exe");
    let image = dir.path().join("engine.exe");
    std::fs::write(&image, b"first").unwrap();
    winuxcmd_shims::copy_without_replace(&image, &target).unwrap();
    std::fs::write(&image, b"second").unwrap();
    assert!(winuxcmd_shims::copy_without_replace(&image, &target).is_err());
    assert_eq!(std::fs::read(target).unwrap(), b"first");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
}
