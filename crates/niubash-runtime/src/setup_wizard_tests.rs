use super::*;
use crate::test_support::PROCESS_STATE_LOCK;

// ── Release-bundle detection (niubash#230 follow-up) ───────────────────

/// Stage a fake winuxcmd root: `opt/<pkg>/<exe>` payloads plus optional
/// `usr/bin` shims (winuxcmd.exe hardlinks in the real layout).
fn stage_bundle_root(temp: &std::path::Path, pkg: &str, exe: &str, shim: Option<&str>) {
    let opt = temp.join("opt").join(pkg);
    std::fs::create_dir_all(&opt).unwrap();
    std::fs::write(opt.join(exe), b"payload").unwrap();
    if let Some(shim) = shim {
        let usr_bin = temp.join("usr").join("bin");
        std::fs::create_dir_all(&usr_bin).unwrap();
        std::fs::write(usr_bin.join(shim), b"shim").unwrap();
    }
}

#[test]
fn bundled_payload_under_opt_counts_as_present() {
    let temp = unique_temp_dir("wizard-bundle-opt");
    stage_bundle_root(&temp, "ripgrep", "rg.exe", None);
    assert_eq!(bundled_components_at(Some(&temp)), vec!["ripgrep"]);
    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn bundled_shim_without_payload_counts_as_present() {
    // wpm's layout ships the payload in opt\ but a stripped install may
    // keep only the usr\bin hardlink shim — either alone means the
    // component is usable through the dispatcher.
    let temp = unique_temp_dir("wizard-bundle-shim");
    let usr_bin = temp.join("usr").join("bin");
    std::fs::create_dir_all(&usr_bin).unwrap();
    std::fs::write(usr_bin.join("git.exe"), b"shim").unwrap();
    assert_eq!(bundled_components_at(Some(&temp)), vec!["niugit"]);
    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn missing_bundle_and_missing_root_detect_nothing() {
    let temp = unique_temp_dir("wizard-bundle-empty");
    assert!(bundled_components_at(Some(&temp)).is_empty(), "empty root");
    assert!(bundled_components_at(None).is_empty(), "no root at all");
    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn bundled_tools_satisfy_probes_with_bundled_source() {
    let probe = EnvProbe::from_parts(BTreeSet::new(), vec!["niugit", "fd"]);
    assert!(
        probe.on_path("git"),
        "bundled niugit satisfies the git probe"
    );
    assert!(probe.on_path("fd"));
    assert!(!probe.on_path("rg"), "rg is not in this fake bundle");
    let names = probe.bundled_tool_names();
    assert!(names.contains("git") && names.contains("fd"));
    assert!(!names.contains("rg"));
}

#[test]
fn system_tools_are_not_shadowed_by_bundle_labels() {
    let mut tools = BTreeSet::new();
    tools.insert("rg".to_string());
    let probe = EnvProbe::from_parts(tools, vec!["ripgrep"]);
    // rg resolves on PATH (system): the bundled label must not duplicate
    // or reannotate it in the summary's tool list.
    assert!(probe.bundled_tool_names().is_empty());
    assert!(probe.on_path("rg"));
}

/// The niu-git question is skipped entirely when the release bundle
/// already ships niu-git — and the fact is recorded so re-runs stay
/// silent. No install recommendation may surface.
#[cfg(windows)]
#[test]
fn niu_git_question_skipped_when_niugit_is_bundled() {
    let _process_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("wizard-niugit-bundled");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();

    let probe = EnvProbe::from_parts(BTreeSet::new(), vec!["niugit"]);
    let mut io = WizardIo::new(false);
    let choice = ask_niu_git(&mut io, &Lang::En, &home, &probe);
    assert_eq!(choice, Some(NiuGitChoice::Skip));
    assert_eq!(read_niu_git_answer(&home).as_deref(), Some("installed"));
    let _ = std::fs::remove_dir_all(&temp);
}

/// Without the bundle the question stays offerable: no lasting answer is
/// written on a plain skip, so a later explicit `niu setup` can still
/// surface the (never auto-installed) choice.
#[cfg(windows)]
#[test]
fn niu_git_question_still_offered_without_the_bundle() {
    let _process_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("wizard-niugit-absent");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();

    let probe = EnvProbe::from_parts(BTreeSet::new(), Vec::new());
    let mut io = WizardIo::new(false);
    let choice = ask_niu_git(&mut io, &Lang::En, &home, &probe);
    assert_eq!(choice, Some(NiuGitChoice::Skip));
    assert_eq!(
        read_niu_git_answer(&home),
        None,
        "a bundle-less skip must not write a lasting answer"
    );
    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn display_welcome_side_by_side_renders_without_panic() {
    display_welcome_side_by_side(false, Lang::En);
    display_welcome_side_by_side(true, Lang::Zh);
}

#[test]
fn first_run_detection_ignores_other_rc_files_without_writing() {
    let _process_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("wizard-primary-only-first-run");
    std::fs::create_dir_all(&temp).unwrap();
    let _home = EnvGuard::set("HOME", &host_to_shell_style_path(&temp));
    let _userprofile = EnvGuard::unset("USERPROFILE");
    let ignored = "OSH_THEME='ignored'\n";
    for name in [".zshrc", ".kshrc", ".bashrc"] {
        std::fs::write(temp.join(name), ignored).unwrap();
    }
    assert!(is_first_run());
    assert!(!temp.join(PRIMARY_RC_FILE).exists());
    assert!(!temp.join(".niubash").exists());
    for name in [".zshrc", ".kshrc", ".bashrc"] {
        assert_eq!(std::fs::read_to_string(temp.join(name)).unwrap(), ignored);
    }
    std::fs::write(temp.join(PRIMARY_RC_FILE), "").unwrap();
    assert!(!is_first_run());
    std::fs::remove_file(temp.join(PRIMARY_RC_FILE)).unwrap();
    std::fs::create_dir_all(temp.join(".niubash")).unwrap();
    std::fs::write(temp.join(".niubash").join(SETUP_DONE_FILE), "").unwrap();
    assert!(!is_first_run());
    let _ = std::fs::remove_dir_all(temp);
}

#[test]
fn setup_home_dir_accepts_shell_style_home_env() {
    let _process_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let home = unique_temp_dir("niubash-setup-home").join("home");
    let _home = EnvGuard::set("HOME", &host_to_shell_style_path(&home));
    let _userprofile = EnvGuard::unset("USERPROFILE");

    let resolved = setup_home_dir();
    assert_eq!(display_path(&resolved), display_path(&home));
}

fn clean_cfg() -> WizardConfig {
    WizardConfig {
        cwd_style: "home".to_string(),
        completion_style: "column".to_string(),
        ..WizardConfig::default()
    }
}

/// niubash#180/#359: an rc CREATED by a run leaves the one-shot handoff
/// marker for the live session; the session consumes it exactly once,
/// and a stale marker from before a session started is cleared as its
/// baseline. An existing rc that stayed untouched leaves NO marker —
/// there is no new configuration for a live session to apply.
#[test]
fn rc_create_leaves_a_consumable_apply_pending_marker() {
    let temp = unique_temp_dir("wizard-apply-pending");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();

    assert!(!take_apply_pending_marker(&home), "no marker before a run");
    let outcome = write_rc_and_mark_done(&home, &clean_cfg(), Lang::En)
        .expect("the rc write must succeed");
    assert!(
        matches!(outcome, RcWrite::Created),
        "no previous rc means the run created it: {outcome:?}"
    );
    assert!(apply_pending_path(&home).is_file(), "marker written");
    assert!(take_apply_pending_marker(&home), "marker consumed once");
    assert!(
        !take_apply_pending_marker(&home),
        "second take must not fire — a failed apply can never loop the REPL"
    );

    // A pre-existing rc is never rewritten (create-only): no new
    // configuration, no apply-pending marker, rc bytes untouched.
    clear_stale_apply_pending_marker(&home);
    assert!(!apply_pending_path(&home).is_file());
    let existing = "# my own rc\nalias e='echo mine'\n";
    std::fs::write(home.join(PRIMARY_RC_FILE), existing).unwrap();
    let outcome = write_rc_and_mark_done(&home, &clean_cfg(), Lang::En)
        .expect("the occupied-slot write must succeed");
    assert!(
        matches!(outcome, RcWrite::ExistingKept(_)),
        "an existing rc must be kept, not rewritten: {outcome:?}"
    );
    assert_eq!(
        std::fs::read_to_string(home.join(PRIMARY_RC_FILE)).unwrap(),
        existing,
        "the existing rc must stay byte-identical"
    );
    assert!(
        !apply_pending_path(&home).is_file(),
        "an existing-kept run must not claim a live session needs to apply"
    );

    clear_stale_apply_pending_marker(&home);
    assert!(!apply_pending_path(&home).is_file());
    let _ = std::fs::remove_dir_all(&temp);
}

/// niubash#359 create-only, bytes AND metadata: an occupied primary slot
/// is user-owned — the rc keeps its exact bytes and its modification
/// time, and the generated proposal lands in the candidates sample with
/// the full proposed text (nothing truncated, nothing reflowed).
#[test]
fn existing_rc_is_untouched_bytes_and_metadata_and_sample_gets_proposal() {
    let temp = unique_temp_dir("wizard-create-only-bytes");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let existing = "# user's own rc — setup must not touch a byte\nexport MINE=1\n";
    let rc_path = home.join(PRIMARY_RC_FILE);
    std::fs::write(&rc_path, existing).unwrap();
    let mtime_before = std::fs::metadata(&rc_path).unwrap().modified().unwrap();

    let proposal = generate_rc(&clean_cfg());
    let outcome = write_primary_rc(&home, &proposal).expect("the occupied-slot run must succeed");
    let RcWrite::ExistingKept(sample) = &outcome else {
        panic!("an occupied slot must yield ExistingKept, got {outcome:?}");
    };
    assert_eq!(
        sample
            .parent()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_default(),
        home.join(".niubash").join("candidates"),
        "the sample parks in ~/.niubash/candidates/"
    );
    assert_eq!(
        std::fs::read_to_string(sample).unwrap(),
        proposal,
        "the sample must carry the full proposal"
    );
    assert_eq!(
        std::fs::read_to_string(&rc_path).unwrap(),
        existing,
        "the rc bytes must be identical"
    );
    assert_eq!(
        std::fs::metadata(&rc_path).unwrap().modified().unwrap(),
        mtime_before,
        "the rc metadata must be identical"
    );
    // No staging leftovers beside the rc: the temp sibling is always
    // cleaned up, whatever the publish did.
    let leftovers: Vec<_> = std::fs::read_dir(&home)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".tmp-"))
        .collect();
    assert!(leftovers.is_empty(), "staging leftovers: {leftovers:?}");
    let _ = std::fs::remove_dir_all(&temp);
}

/// niubash#359 create-only: a missing rc is created with the exact
/// proposed bytes, and no sample is parked for it.
#[test]
fn missing_rc_is_created_atomically_without_a_sample() {
    let temp = unique_temp_dir("wizard-create-only-created");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let proposal = generate_rc(&clean_cfg());
    let outcome = write_primary_rc(&home, &proposal).expect("the create must succeed");
    assert!(
        matches!(outcome, RcWrite::Created),
        "a missing rc must be Created, got {outcome:?}"
    );
    assert_eq!(
        std::fs::read_to_string(home.join(PRIMARY_RC_FILE)).unwrap(),
        proposal
    );
    assert!(
        !home.join(".niubash/candidates").exists(),
        "no sample is parked when the rc was created"
    );
    let leftovers: Vec<_> = std::fs::read_dir(&home)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".tmp-"))
        .collect();
    assert!(leftovers.is_empty(), "staging leftovers: {leftovers:?}");
    let _ = std::fs::remove_dir_all(&temp);
}

/// niubash#359 create-only race coverage: two concurrent create-only
/// writers racing for one empty slot — the exact shape of a concurrent
/// `niu setup` vs `niu setup --preset` run — must produce exactly ONE
/// Created (the create-only publish is exclusive: a hard link onto an
/// existing entry fails) and one ExistingKept, and the winner's bytes
/// land complete. The rc can therefore never end up torn or mixed,
/// whichever way the interleaving goes.
#[test]
fn concurrent_creation_never_clobbers_the_winner() {
    for round in 0..6 {
        let temp = unique_temp_dir("wizard-create-only-race");
        let home = temp.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let proposals = [
            format!("# writer A round {round}\nexport WHO=A\n"),
            format!("# writer B round {round}\nexport WHO=B\n"),
        ];
        let start = std::sync::Arc::new(std::sync::Barrier::new(2));
        let mut writers = Vec::new();
        for proposal in &proposals {
            let start = start.clone();
            let home = home.clone();
            let proposal = proposal.clone();
            writers.push(std::thread::spawn(move || {
                start.wait();
                write_primary_rc(&home, &proposal)
            }));
        }
        let mut created = 0usize;
        let mut kept = 0usize;
        for writer in writers {
            match writer.join().unwrap().expect("a lost race parks a sample") {
                RcWrite::Created => {
                    created += 1;
                }
                RcWrite::ExistingKept(_) => {
                    kept += 1;
                }
            }
        }
        assert_eq!(created, 1, "round {round}: exactly one exclusive create");
        assert_eq!(kept, 1, "round {round}: the loser parks a sample");
        let final_bytes = std::fs::read_to_string(home.join(PRIMARY_RC_FILE)).unwrap();
        assert!(
            proposals.iter().any(|p| p == &final_bytes),
            "round {round}: the rc must be one writer's COMPLETE bytes, never a mix: \
             {final_bytes:?} vs {proposals:?}"
        );
        let _ = std::fs::remove_dir_all(&temp);
    }
}

/// niubash#728: on a filesystem that refuses hard links as a class
/// (Android app-private storage denies `link(2)` outright — EPERM),
/// the create-only publish falls back to an exclusive create: the
/// first rc still lands with the exact proposed bytes, no sample is
/// parked, and no staging file is left behind. The injected linker
/// stands in for the link-denying filesystem, so the fallback path
/// is pinned on every platform, not just on Android.
#[test]
fn issue728_rc_is_created_via_exclusive_create_when_links_are_denied() {
    let temp = unique_temp_dir("wizard-issue728-link-denied");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let proposal = generate_rc(&clean_cfg());
    let denied = |_: &std::path::Path, _: &std::path::Path| {
        Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "hard links are denied on this filesystem",
        ))
    };
    let outcome = write_primary_rc_with_linker(&home, &proposal, &denied)
        .expect("the exclusive-create fallback must succeed");
    assert!(
        matches!(outcome, RcWrite::Created),
        "a link-denied publish must still create the rc, got {outcome:?}"
    );
    assert_eq!(
        std::fs::read_to_string(home.join(PRIMARY_RC_FILE)).unwrap(),
        proposal,
        "the fallback must land the exact proposed bytes"
    );
    assert!(
        !home.join(".niubash/candidates").exists(),
        "no sample is parked when the fallback created the rc"
    );
    let leftovers: Vec<_> = std::fs::read_dir(&home)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".tmp-"))
        .collect();
    assert!(leftovers.is_empty(), "staging leftovers: {leftovers:?}");
    let _ = std::fs::remove_dir_all(&temp);
}

/// niubash#728: the fallback trigger is the link-unavailable error
/// CLASS, not the EPERM code alone — an operation-not-supported
/// refusal (a filesystem without hard links at all) falls back too.
#[test]
fn issue728_unsupported_link_error_class_also_falls_back() {
    let temp = unique_temp_dir("wizard-issue728-link-unsupported");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let proposal = generate_rc(&clean_cfg());
    let unsupported = |_: &std::path::Path, _: &std::path::Path| {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "this filesystem has no hard links",
        ))
    };
    let outcome = write_primary_rc_with_linker(&home, &proposal, &unsupported)
        .expect("the exclusive-create fallback must succeed");
    assert!(matches!(outcome, RcWrite::Created), "got {outcome:?}");
    assert_eq!(
        std::fs::read_to_string(home.join(PRIMARY_RC_FILE)).unwrap(),
        proposal
    );
    let _ = std::fs::remove_dir_all(&temp);
}

/// niubash#728: EXDEV belongs to the same class (std surfaces it as
/// `ErrorKind::CrossesDevices`): a link that can never be created on
/// this target falls back instead of failing the whole setup.
#[cfg(unix)]
#[test]
fn issue728_exdev_link_failure_also_falls_back() {
    let temp = unique_temp_dir("wizard-issue728-link-exdev");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let proposal = generate_rc(&clean_cfg());
    let exdev = |_: &std::path::Path, _: &std::path::Path| {
        // EXDEV is 18 on Linux, Android, and the BSDs alike.
        Err(std::io::Error::from_raw_os_error(18))
    };
    let outcome = write_primary_rc_with_linker(&home, &proposal, &exdev)
        .expect("the exclusive-create fallback must succeed");
    assert!(matches!(outcome, RcWrite::Created), "got {outcome:?}");
    assert_eq!(
        std::fs::read_to_string(home.join(PRIMARY_RC_FILE)).unwrap(),
        proposal
    );
    let _ = std::fs::remove_dir_all(&temp);
}

/// niubash#728: the fallback stays create-only under race. If a
/// concurrent creator lands its rc while our link attempt is being
/// refused, the exclusive create reports AlreadyExists, the winner's
/// bytes stay byte-identical, and our proposal parks as the sample —
/// the same verdict the link path gives a lost race.
#[test]
fn issue728_fallback_never_clobbers_a_concurrent_winner() {
    let temp = unique_temp_dir("wizard-issue728-fallback-race");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let winner = "# winner rc\nexport WHO=winner\n";
    let race_home = home.clone();
    let sneaky = move |_: &std::path::Path, _: &std::path::Path| {
        // The concurrent creator lands between our occupied check
        // and the publish; the filesystem refuses our link anyway.
        std::fs::write(race_home.join(PRIMARY_RC_FILE), winner).unwrap();
        Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "hard links are denied on this filesystem",
        ))
    };
    let proposal = "# loser proposal\nexport WHO=loser\n";
    let outcome = write_primary_rc_with_linker(&home, proposal, &sneaky)
        .expect("a lost race parks a sample, it must not error");
    let RcWrite::ExistingKept(sample) = &outcome else {
        panic!("a lost fallback race must yield ExistingKept, got {outcome:?}");
    };
    assert_eq!(
        std::fs::read_to_string(home.join(PRIMARY_RC_FILE)).unwrap(),
        winner,
        "the winner's rc must stay byte-identical"
    );
    assert_eq!(
        std::fs::read_to_string(sample).unwrap(),
        proposal,
        "the losing proposal parks as the sample"
    );
    let _ = std::fs::remove_dir_all(&temp);
}

/// niubash#728: errors OUTSIDE the link-unavailable class are real
/// outcomes, not fallback triggers — they propagate, and neither an
/// rc nor a sample is left behind.
#[test]
fn issue728_unrelated_link_errors_still_propagate() {
    let temp = unique_temp_dir("wizard-issue728-link-other-error");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let proposal = generate_rc(&clean_cfg());
    let broken = |_: &std::path::Path, _: &std::path::Path| {
        Err(std::io::Error::other("transient storage failure"))
    };
    let outcome = write_primary_rc_with_linker(&home, &proposal, &broken);
    assert!(
        outcome.is_err(),
        "an unrelated link error must propagate, got {outcome:?}"
    );
    assert!(
        !home.join(PRIMARY_RC_FILE).exists(),
        "no rc may be created when the publish errored"
    );
    assert!(
        !home.join(".niubash/candidates").exists(),
        "no sample is parked for a publish that never resolved the slot"
    );
    let _ = std::fs::remove_dir_all(&temp);
}

/// niubash#359: the undo receipt for an existing-kept run removes the
/// parked sample (there is nothing to restore — the rc was never
/// touched), and the fresh-install receipt still covers the write
/// itself (niubash#179 L02-1).
#[test]
fn undo_receipt_covers_sample_removal_and_fresh_install() {
    let temp = unique_temp_dir("wizard-undo-sample");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();

    let outcome = write_primary_rc(&home, generate_rc(&clean_cfg()).as_str()).expect("create");
    assert!(matches!(outcome, RcWrite::Created));
    let fresh = SetupJournal {
        rc_sample: None,
        rc_created: true,
        ..SetupJournal::default()
    };
    let undo = setup_undo_lines(&home, &fresh);
    assert_eq!(undo.len(), 2, "{undo:?}");
    assert!(
        undo[0].starts_with("rm ") && undo[0].contains(".niubashrc"),
        "{undo:?}"
    );
    assert!(undo[1].contains(".setup-done"), "{undo:?}");

    let sample = setup_rc_sample_path(&home);
    std::fs::create_dir_all(sample.parent().unwrap()).unwrap();
    std::fs::write(&sample, "proposal").unwrap();
    let kept = SetupJournal {
        rc_sample: Some(sample.clone()),
        rc_created: false,
        ..SetupJournal::default()
    };
    let undo = setup_undo_lines(&home, &kept);
    assert_eq!(undo.len(), 1, "{undo:?}");
    assert!(
        undo[0].starts_with("rm ") && undo[0].contains("setup-proposed.niubashrc"),
        "the sample removal is the only receipt: {undo:?}"
    );
    // Executing the receipt actually removes the sample.
    let removal = undo[0].split_whitespace().nth(1).unwrap().to_string();
    let removal = removal.trim_matches('\'');
    std::fs::remove_file(removal).unwrap();
    assert!(!sample.exists());
    let _ = std::fs::remove_dir_all(&temp);
}

/// The completion style step (2026-10-12) pre-highlights the user's
/// current effective style, so Enter means "no change" and any other
/// pick is a deliberate move. The four alternatives are all offered
/// with descriptions.
#[test]
fn completion_style_step_preselects_the_effective_style() {
    use crate::config::CompletionStyle;
    // Current style gnu: the default highlight IS gnu; Enter keeps it.
    let mut io = WizardIo::scripted(&[0]);
    let pick = ask_completion_style(&mut io, &Lang::En, CompletionStyle::Gnu).unwrap();
    assert_eq!(pick, "gnu");
    // Current style ide: the highlight sits on ide; a scripted 0 is the
    // user explicitly choosing gnu (the first row).
    let mut io = WizardIo::scripted(&[0]);
    let pick = ask_completion_style(&mut io, &Lang::En, CompletionStyle::Ide).unwrap();
    assert_eq!(pick, "gnu");
    // Every one of the five shapes is reachable by index.
    for (index, expected) in [(1usize, "ide"), (2, "column"), (3, "list"), (4, "inline")] {
        let mut io = WizardIo::scripted(&[index]);
        let pick = ask_completion_style(&mut io, &Lang::En, CompletionStyle::Gnu).unwrap();
        assert_eq!(pick, expected, "option row {index}");
    }
    // Non-interactive io answers the default — the current style, so a
    // scripted/piped `niu setup` never changes the user's shape.
    let mut io = WizardIo::new(false);
    let pick = ask_completion_style(&mut io, &Lang::En, CompletionStyle::Column).unwrap();
    assert_eq!(pick, "column");
    // Ctrl-C cancels.
    let mut io = WizardIo::scripted(&[usize::MAX]);
    assert!(ask_completion_style(&mut io, &Lang::En, CompletionStyle::Gnu).is_none());
}

/// A pick that differs from what is already effective writes its rc
/// line; keeping the current shape writes nothing (the wizard must not
/// pin a value the runtime default could later improve).
#[test]
fn completion_style_pick_lands_in_the_rc_only_when_it_differs() {
    let mut cfg = build_config(&ThemePick::Keep);
    assert!(
        cfg.completion_style.is_empty(),
        "a fresh wizard config carries no completion override"
    );
    assert!(
        !generate_rc(&cfg).contains("NIU_COMPLETION_STYLE="),
        "no rc line without an override: {}",
        generate_rc(&cfg)
    );

    // The user moved off the effective style: the rc line appears.
    cfg.completion_style = "ide".into();
    let rc = generate_rc(&cfg);
    assert!(rc.contains("NIU_COMPLETION_STYLE='ide'"), "{rc}");
}

/// The interaction step (niubash#631, Q2.7) pre-highlights the
/// user's current effective interaction exactly like Q2.6 does for
/// the style: Enter means "no change", the other row is a
/// deliberate move, and a non-interactive run answers the current
/// value so a piped `niu setup` never flips the axis.
#[test]
fn issue631_completion_interaction_step_preselects_the_effective_interaction() {
    use crate::config::CompletionInteraction;
    // Row 0 is select (the default since niubash#742): with
    // current=select, row 0 keeps it.
    let mut io = WizardIo::scripted(&[0]);
    let pick =
        ask_completion_interaction(&mut io, &Lang::En, CompletionInteraction::Select).unwrap();
    assert_eq!(pick, "select");
    // With current=insert, row 0 is the user explicitly moving to select.
    let mut io = WizardIo::scripted(&[0]);
    let pick =
        ask_completion_interaction(&mut io, &Lang::En, CompletionInteraction::Insert).unwrap();
    assert_eq!(pick, "select");
    // Row 1 is cycle.
    let mut io = WizardIo::scripted(&[1]);
    let pick =
        ask_completion_interaction(&mut io, &Lang::En, CompletionInteraction::Select).unwrap();
    assert_eq!(pick, "cycle");
    // Row 2 is insert.
    let mut io = WizardIo::scripted(&[2]);
    let pick =
        ask_completion_interaction(&mut io, &Lang::En, CompletionInteraction::Cycle).unwrap();
    assert_eq!(pick, "insert");
    // Non-interactive io answers the default — the current value.
    let mut io = WizardIo::new(false);
    let pick =
        ask_completion_interaction(&mut io, &Lang::En, CompletionInteraction::Insert).unwrap();
    assert_eq!(pick, "insert");
    // Ctrl-C cancels.
    let mut io = WizardIo::scripted(&[usize::MAX]);
    assert!(
        ask_completion_interaction(&mut io, &Lang::En, CompletionInteraction::Cycle).is_none()
    );
}

/// The Q2.7 write path is the same rule as Q2.6's: a differing pick
/// lands in the rc as an `export NIU_COMPLETION_INTERACTION=...` line
/// (the one env-layer source); keeping the effective value writes
/// nothing.
#[test]
fn issue631_completion_interaction_pick_lands_in_the_rc_only_when_it_differs() {
    let mut cfg = build_config(&ThemePick::Keep);
    assert!(
        cfg.completion_interaction.is_empty(),
        "a fresh wizard config carries no interaction override"
    );
    assert!(
        !generate_rc(&cfg).contains("NIU_COMPLETION_INTERACTION="),
        "no rc line without an override: {}",
        generate_rc(&cfg)
    );

    // The user moved off the effective interaction: the rc line appears.
    cfg.completion_interaction = "insert".into();
    let rc = generate_rc(&cfg);
    assert!(rc.contains("NIU_COMPLETION_INTERACTION='insert'"), "{rc}");
}

/// The rc line the wizard writes is read back by the interaction
/// resolver as an env-layer value (DESIGN §9 K5's readback pin):
/// wizard write → rc → shell env → resolve, one chain.
#[test]
fn issue631_wizard_rc_line_reads_back_through_the_resolver_as_env() {
    use crate::config::{resolve_completion_interaction, CompletionInteraction, SettingSource};
    let _env_lock = crate::test_support::PROCESS_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let previous_config = std::env::var_os("NIU_CONFIG");
    let previous_interaction = std::env::var_os("NIU_COMPLETION_INTERACTION");
    // No config file in play: only the wizard's env line speaks.
    std::env::set_var(
        "NIU_CONFIG",
        std::env::temp_dir().join("niu-wizard-readback-absent-config.toml"),
    );
    std::env::set_var("NIU_COMPLETION_INTERACTION", "insert");
    let resolved = resolve_completion_interaction();
    match previous_config {
        Some(value) => std::env::set_var("NIU_CONFIG", value),
        None => std::env::remove_var("NIU_CONFIG"),
    }
    match previous_interaction {
        Some(value) => std::env::set_var("NIU_COMPLETION_INTERACTION", value),
        None => std::env::remove_var("NIU_COMPLETION_INTERACTION"),
    }
    assert_eq!(
        resolved,
        (CompletionInteraction::Insert, SettingSource::Env)
    );
}

#[test]
fn generated_rc_is_clean_of_the_retired_stack() {
    let rc = generate_rc(&clean_cfg());
    // niubash#145: no built-in plugin/theme machinery in the generated rc.
    assert!(!rc.contains("NIU_PLUGINS="), "{rc}");
    assert!(!rc.contains("NIU_DISABLE_DEFAULT_PLUGINS"), "{rc}");
    assert!(!rc.contains("NIU_THEME="), "{rc}");
    assert!(!rc.contains("NIU_THEME_PLUGIN="), "{rc}");
    assert!(!rc.contains("NIU_PROMPT_SYMBOL="), "{rc}");
    assert!(!rc.contains("oh-my-niu"), "{rc}");
    assert!(!rc.contains("niubash_prompt_use_template"), "{rc}");
    assert!(!rc.contains("NIUBASH="), "{rc}");
    // Display preferences and the HOME bootstrap survive.
    assert!(rc.contains("NIU_PROMPT_CWD_STYLE='home'"), "{rc}");
    assert!(rc.contains("NIU_COMPLETION_STYLE='column'"), "{rc}");
    assert!(rc.contains("USERPROFILE"), "{rc}");
    assert!(rc.contains("niu plugin discover"), "{rc}");
    assert!(rc.contains("niu plugin add <target>"), "{rc}");
    assert!(rc.contains("niu plugin sync"), "{rc}");
    assert!(!rc.contains("--bootstrap"), "{rc}");
    assert!(rc.contains("niu setup"), "{rc}");
}

#[test]
fn generated_rc_writes_aliases() {
    let mut cfg = clean_cfg();
    cfg.aliases = vec![("ll".to_string(), "ls -la".to_string())];
    let rc = generate_rc(&cfg);
    assert!(rc.contains("alias ll='ls -la'"));
}

/// The external-provider snippet is opt-in: the default rc carries no
/// carapace block at all (the shell core ships no provider), and the
/// opt-in block is the guarded standard integration with the install
/// requirement named in a comment.
#[test]
fn generated_rc_external_provider_snippet_is_opt_in() {
    let default_rc = generate_rc(&clean_cfg());
    assert!(!default_rc.contains("carapace"), "{default_rc}");

    let mut cfg = clean_cfg();
    cfg.external_completion_snippet = true;
    let rc = generate_rc(&cfg);
    // The guarded standard integration (data, not code).
    assert!(
        rc.contains("if command -v carapace >/dev/null 2>&1; then"),
        "{rc}"
    );
    assert!(rc.contains("source <(carapace _carapace)"), "{rc}");
    // The requirement comment names the install channel and states the
    // no-op fallback honestly.
    assert!(rc.contains("wpm install carapace-bin"), "{rc}");
    assert!(rc.contains("no-op"), "{rc}");
}

/// niubash#157: the HOME bootstrap's `*)` branch must emit the closed
/// backslash-to-slash substitution `${USERPROFILE//\\//}` (the form
/// `.niubashrc.example` carries). A single-backslash `${...//\}` uncloses
/// the parameter expansion — GNU parse.y:3877 parse_matched_pair() then
/// fails the whole file at parse time, silently disabling every alias in
/// the generated rc. The end-to-end parseability guard lives in
/// tests/startup_files.rs (setup_preset_rc_parses_clean_under_noexec).
#[test]
fn generated_rc_home_bootstrap_expansion_is_closed() {
    let rc = generate_rc(&clean_cfg());
    assert!(
        rc.contains(r#"HOME="${USERPROFILE//\\//}""#),
        "HOME bootstrap must rewrite backslashes to slashes, got:{rc}"
    );
    assert!(
        !rc.contains(r#"//\}""#),
        "rc must not contain an unclosed `${{...//}}` expansion:{rc}"
    );
}

#[test]
fn builtin_presets_expand_to_configs() {
    let probe = EnvProbe {
        windows_terminal: false,
        mintty_hint: false,
        nerd_font: false,
        command_links: true,
        tools: BTreeSet::new(),
        bundled: Vec::new(),
    };
    let presets = builtin_presets();
    assert!(presets.len() >= 3);
    assert!(presets.iter().any(|p| p.name == "recommended"));
    for preset in &presets {
        let mut notes = Vec::new();
        let cfg = preset.to_config(&probe, &mut notes, Lang::En);
        assert!(!cfg.completion_style.is_empty());
        assert!(!cfg.cwd_style.is_empty());
    }
    // The recommended preset contributes aliases on a bare install.
    let recommended = presets.iter().find(|p| p.name == "recommended").unwrap();
    let cfg = recommended.to_config(&probe, &mut Vec::new(), Lang::En);
    assert!(cfg.aliases.iter().any(|(name, _)| name == "ll"));
}

/// The minimal preset is the one non-interactive `niu setup` applies
/// (the scripted-install path), so its completion style is a behavior
/// commitment, not a preset detail: the #342 follow-up sweep
/// (2026-10-26) moved it from `gnu` — no menu, Enter always executes
/// the line — to `column`, the product default (owner ruling
/// 2026-10-14), which puts scripted installs in the menu family
/// (menu open + Enter commits the highlighted candidate, the
/// niubash#486 semantics). Pin the exact value on the preset itself
/// and on its expansion so the change cannot drift back silently.
#[test]
fn minimal_preset_completion_style_is_column() {
    let minimal = Preset::builtin("minimal");
    assert_eq!(minimal.completion_style, "column");
    let probe = EnvProbe {
        windows_terminal: false,
        mintty_hint: false,
        nerd_font: false,
        command_links: true,
        tools: BTreeSet::new(),
        bundled: Vec::new(),
    };
    let cfg = minimal.to_config(&probe, &mut Vec::new(), Lang::En);
    assert_eq!(cfg.completion_style, "column");
}

#[test]
fn zh_translations_cover_the_wizard_vocab() {
    // Every key here is asserted to translate so a renamed English literal
    // fails loudly instead of silently falling back to English.
    for key in [
        "Welcome to Niubash",
        "  \u{1f3a8}  Pick a theme",
        // niubash#179 L05-2: the test guards the *runtime* literals —
        // the gallery Skip row uses a plain hyphen, and the
        // empty-gallery note names the external layer.
        "Skip - keep my current theme",
        "No external themes installed yet - keeping the default look.",
        "Browse the ecosystem any time with `niu plugin discover` (read-only).",
        "niu installs nothing itself — run one of the commands above, then restart niu",
        "  \u{1f9f0}  Plugin collection?",
        "default — browse later with `niu plugin recipe list`",
        "plugin collection",
        "no themes appeared from {} — pick later with `niu plugin enable <theme>`",
        "Theme pick skipped — this run's summary follows",
        "installed — themes and assets are listed by `niu plugin list`",
        "  |  installs only — activation stays an explicit verb; Skip changes nothing",
        "installed; activation stays an explicit verb",
        "  │  external themes from your installed plugin sources; Skip changes nothing",
        "plugin spec written — {} source(s) declared; `niu plugin sync` keeps them in sync",
        "could not write the plugin spec",
        "Collection entries failed — retry with:",
        "  \u{1f9e9}  niu-git — Windows-native git experience?",
        "Apply",
        "Cancel",
        "Change things later:",
        // niubash#180: the finish-screen truth line and the live
        // session's apply notices.
        "New config takes effect in new terminals.",
        "A running niu session applies it at the next prompt; other shells: `source ~/.niubashrc`",
        "\u{21bb}  Applied the new configuration from ~/.niubashrc (`niu setup`).",
        "\u{26a0}\u{fe0f}  Could not apply the new configuration \u{2014} run \
         `source ~/.niubashrc` to see the error.",
    ] {
        assert!(zh(key).is_some(), "missing zh translation for {key:?}");
    }
    // Unknown keys fall back to English verbatim.
    assert_eq!(Lang::Zh.tr("untranslated literal"), "untranslated literal");
}

/// The vendored oh-my-bash fixture tree shipped with the repo tests.
fn omb_fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/sources/oh-my-bash")
}

fn install_omb_fixture_at(root: &std::path::Path) {
    crate::plugins::sources::add_source(crate::plugins::sources::SourceInstallRequest {
        adapter: None,
        origin: omb_fixture_path().to_string_lossy().into_owned(),
        ref_name: None,
        commit: None,
        expected_checksum: None,
        id: None,
        entry: None,
        fetch_budget: None,
        credential_guard: false,
    })
    .expect("fixture source add must succeed");
    let _ = root;
}

#[test]
fn theme_gallery_lists_installed_external_sources() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("wizard-gallery");
    let root = temp.join("sources");
    let _sources = EnvGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root.to_string_lossy());
    // niubash#809 F4: the trailing remove_source republishes the
    // generated loader — keep it off the real ~/.niubash.
    let _loader = EnvGuard::set(
        "NIU_PLUGIN_LOADER_PATH",
        &temp.join("generated/plugins.niu").to_string_lossy(),
    );
    install_omb_fixture_at(&root);

    let gallery = theme_gallery();
    assert!(!gallery.entries.is_empty(), "{gallery:?}");
    let position = |name: &str| {
        gallery
            .entries
            .iter()
            .position(|entry| entry.name == name)
            .unwrap_or_else(|| panic!("{name} missing from {gallery:?}"))
    };
    let agnoster = position("agnoster");
    let robbyrussell = position("robbyrussell");
    // Sorted by name, every entry is an external source theme.
    assert!(agnoster < robbyrussell, "{gallery:?}");
    for entry in &gallery.entries {
        assert_eq!(entry.source_id, "oh-my-bash", "{gallery:?}");
    }
    assert_eq!(
        gallery
            .entries
            .iter()
            .filter(|entry| entry.name == "agnoster")
            .count(),
        1,
        "same-name collision must resolve once: {gallery:?}"
    );

    crate::plugins::sources::remove_source("oh-my-bash").unwrap();
    let _ = std::fs::remove_dir_all(&temp);
}

/// The vendored bash-it fixture tree shipped with the repo tests.
fn bash_it_fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/sources/bash-it")
}

fn install_bash_it_fixture_at(root: &std::path::Path) {
    let _ = root;
    crate::plugins::sources::add_source(crate::plugins::sources::SourceInstallRequest {
        adapter: None,
        origin: bash_it_fixture_path().to_string_lossy().into_owned(),
        ref_name: None,
        commit: None,
        expected_checksum: None,
        id: None,
        entry: None,
        fetch_budget: None,
        credential_guard: false,
    })
    .expect("bash-it fixture source add must succeed");
}

/// J5 gap (journey run-13, 2026-10-04), both halves in one fixture pass
/// (a single install of both frameworks keeps the env-sensitive window
/// of the suite's Windows env race as short as possible):
///
/// 1. Gallery routing: both fixtures ship a theme named `demox`, and the
///    old plain-name sort kept whichever source the registry listed
///    first — the preview read "demox - bash-it theme", the rc got a
///    BASH_IT_THEME block while the wizard model said oh-my-bash, and
///    PS1 stayed the default. The collision must resolve exactly once,
///    deterministically, to the primary framework (oh-my-bash).
/// 2. Loader fidelity (§14.4), read-only edition (niubash#359): the rc
///    carries NO activation content anymore -- the pick lands in the
///    spec and the generated loader activates it through THAT
///    framework's own mechanism; the rc keeps only the note naming the
///    real source.
#[test]
fn theme_pick_routes_and_applies_through_the_owning_framework() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("wizard-routing");
    let root = temp.join("sources");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let _sources = EnvGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root.to_string_lossy());
    let _home = EnvGuard::set("HOME", &host_to_shell_style_path(&home));
    let _userprofile = EnvGuard::unset("USERPROFILE");
    // Register bash-it FIRST on purpose: the old bug kept whichever
    // source happened to list first, so the hostile order is the proof.
    install_bash_it_fixture_at(&root);
    install_omb_fixture_at(&root);

    // (1) The gallery resolves the shared name once, to oh-my-bash.
    let gallery = theme_gallery();
    let shared: Vec<&ThemeGalleryEntry> = gallery
        .entries
        .iter()
        .filter(|entry| entry.name == "demox")
        .collect();
    assert_eq!(shared.len(), 1, "collision must resolve once: {gallery:?}");
    assert_eq!(
        shared[0].source_id, "oh-my-bash",
        "shared names route to the primary framework: {gallery:?}"
    );
    // Both sources still contribute their unique names.
    assert!(
        gallery
            .entries
            .iter()
            .any(|e| e.name == "agnoster" && e.source_id == "oh-my-bash"),
        "{gallery:?}"
    );

    // (2) A pick from either source names that framework in the note
    // and embeds NO activation content (niubash#359: the generated
    // loader carries it, host-sourced before this rc).
    let omb_pick = build_config(&ThemePick::External {
        name: "demox".to_string(),
        source_id: "oh-my-bash".to_string(),
    });
    let rc = generate_rc(&omb_pick);
    assert!(!rc.contains("OSH_THEME='"), "{rc}");
    assert!(!rc.contains("niu source"), "{rc}");
    assert!(
        rc.contains("# Prompt owned by the oh-my-bash theme 'demox'"),
        "the note must name the pick's actual source: {rc}"
    );

    let bash_it_pick = build_config(&ThemePick::External {
        name: "demox".to_string(),
        source_id: "bash-it".to_string(),
    });
    let rc = generate_rc(&bash_it_pick);
    assert!(!rc.contains("BASH_IT_THEME='"), "{rc}");
    assert!(!rc.contains("niu source"), "{rc}");
    assert!(
        rc.contains("# Prompt owned by the bash-it theme 'demox'"),
        "the note must name the pick's actual source: {rc}"
    );

    let _ = crate::plugins::sources::remove_source("oh-my-bash");
    let _ = crate::plugins::sources::remove_source("bash-it");
    let _ = std::fs::remove_dir_all(&temp);
}

/// niubash#168 (P0), read-only edition: the theme pick writes the spec
/// claim through `record_theme_pick_in_spec` (the helper both the Q1
/// and the post-install pick paths call); the rc carries no block
/// (niubash#359), so the rc and the spec cannot disagree about theme
/// ownership. The era-1 stale claim on the shared name moves with the
/// pick, and every later sync VERIFIES the pick (byte-stable loader,
/// theme active) instead of re-routing it.
#[test]
fn wizard_theme_pick_writes_the_spec_and_survives_sync() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("wizard-pick-spec");
    let root = temp.join("sources");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let _sources = EnvGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root.to_string_lossy());
    let _home = EnvGuard::set("HOME", &host_to_shell_style_path(&home));
    let _userprofile = EnvGuard::unset("USERPROFILE");
    let _spec = EnvGuard::set(
        "NIU_PLUGIN_SPEC",
        &home.join(".niubash/plugins.json").to_string_lossy(),
    );
    // Register bash-it FIRST: the hostile order is the proof (the old
    // bug flipped the rc toward whichever source the spec favored).
    install_bash_it_fixture_at(&root);
    install_omb_fixture_at(&root);
    // One ranking authority for shared theme names — the gallery dedupe
    // and the spec-layer reconciliation must never disagree.
    assert_eq!(
        crate::plugins::sources::primary_theme_source_rank("oh-my-bash"),
        0
    );
    assert_eq!(
        crate::plugins::sources::primary_theme_source_rank("bash-it"),
        1
    );

    // Era 1: the full-collection era recorded the shared theme under
    // bash-it (registry order of that era).
    crate::plugins::spec::save_spec(&crate::plugins::spec::PluginSpec {
        schema: None,
        sources: vec![crate::plugins::spec::SpecSource {
            target: root.join("bash-it").to_string_lossy().into_owned(),
            id: Some("bash-it".to_string()),
            kind: None,
            ref_name: None,
            theme: Some("demox".to_string()),
            enable: vec![],
        }],
    })
    .unwrap();

    // The wizard pick: the spec claim (the rc gets only the note).
    let pick = ThemePick::External {
        name: "demox".to_string(),
        source_id: "oh-my-bash".to_string(),
    };
    let cfg = build_config(&pick);
    let rc = generate_rc(&cfg);
    std::fs::write(home.join(PRIMARY_RC_FILE), &rc).unwrap();
    let rc_bytes = std::fs::read(home.join(PRIMARY_RC_FILE)).unwrap();
    record_theme_pick_in_spec(&pick);

    // The spec names oh-my-bash (id pin — the ambiguous name is owned
    // unambiguously) and bash-it's theme-only era-1 claim moved away.
    let spec_text =
        std::fs::read_to_string(home.join(".niubash/plugins.json")).expect("spec written");
    assert!(spec_text.contains("\"id\": \"oh-my-bash\""), "{spec_text}");
    assert!(spec_text.contains("\"theme\": \"demox\""), "{spec_text}");
    assert!(
        !spec_text.contains("\"id\": \"bash-it\""),
        "the theme-only era-1 declaration moved with the pick: {spec_text}"
    );

    // Every later sync verifies the pick: byte-identical rc (never
    // written), theme active in the loader, no competing framework.
    crate::plugins::sync::sync_spec(crate::plugins::sync::SyncOptions::default())
        .expect("sync 1");
    let after = std::fs::read(home.join(PRIMARY_RC_FILE)).unwrap();
    assert_eq!(after, rc_bytes, "the rc is never rewritten");
    let loader_text = crate::plugins::loader::read_loader_text().unwrap_or_default();
    assert!(loader_text.contains("OSH_THEME='demox'"), "{loader_text}");
    assert!(!loader_text.contains("BASH_IT_THEME"), "{loader_text}");
    crate::plugins::sync::sync_spec(crate::plugins::sync::SyncOptions::default())
        .expect("sync 2");
    assert_eq!(
        std::fs::read(home.join(PRIMARY_RC_FILE)).unwrap(),
        rc_bytes,
        "byte-stable across sources"
    );

    let _ = crate::plugins::sources::remove_source("oh-my-bash");
    let _ = crate::plugins::sources::remove_source("bash-it");
    let _ = std::fs::remove_dir_all(&temp);
}

/// G3 (journey run-13 observation): a collection apply with failures —
/// or a totally failed apply — must journal what ACTUALLY installed and
/// feed the finish screen a retry line; a green-looking finish over a
/// red apply is dishonest. Offline: the collection imports from a local
/// directory and rides the fixture manager (one healthy asset-theme
/// entry, one compiled-in entry whose asset the fixture does not carry).
#[test]
fn failed_collection_apply_is_journaled_and_reported_honestly() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("wizard-g3-journal");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    // Full sandbox: apply → assets::enable writes the spec and the rc.
    let _home = EnvGuard::set("HOME", &host_to_shell_style_path(&home));
    let _userprofile = EnvGuard::set("USERPROFILE", &home.to_string_lossy());
    let _spec = EnvGuard::set(
        "NIU_PLUGIN_SPEC",
        &temp.join("plugins.json").to_string_lossy(),
    );
    let _sources = EnvGuard::set(
        "NIU_PLUGIN_SOURCES_ROOT",
        &temp.join("sources").to_string_lossy(),
    );
    let _distros = EnvGuard::set(
        "NIU_PLUGIN_DISTROS_ROOT",
        &temp.join("distros").to_string_lossy(),
    );
    install_omb_fixture_at(&temp.join("sources"));

    let source = temp.join("collection-src");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(
        source.join(crate::plugins::distros::COLLECTION_MANIFEST),
        "{\"schema\": \"niubash:plugin-collection@1\", \"name\": \"g3test\", \
         \"entry\": [{\"recipe\": \"omb-theme-agnoster\"}, \
         {\"recipe\": \"omb-theme-90210\"}]}",
    )
    .unwrap();
    crate::plugins::distros::import(source.to_string_lossy().as_ref()).expect("import g3test");

    // Partial failure: journal records the collection, no phantom
    // sources, and the failed entry by name.
    let journal = apply_plugin_collection("g3test", Lang::En)
        .expect("a picked collection always journals");
    assert_eq!(journal.name, "g3test");
    assert!(journal.sources.is_empty(), "{:?}", journal.sources);
    assert_eq!(journal.failed, ["omb-theme-90210"], "{:?}", journal.failed);
    let full = SetupJournal {
        collection: Some(journal),
        ..SetupJournal::default()
    };
    write_setup_journal(&home, &full);
    let text = std::fs::read_to_string(setup_journal_path(&home)).expect("journal written");
    assert!(text.contains("\"collection\": \"g3test\""), "{text}");
    assert!(
        !text.contains("collection_sources"),
        "no source landed; the journal must not invent any: {text}"
    );
    assert!(
        text.contains("\"collection_failed\"") && text.contains("\"omb-theme-90210\""),
        "{text}"
    );
    // The finish screen's retry block names the exact verb.
    let retry = setup_retry_lines(&full);
    assert_eq!(retry.len(), 1, "{retry:?}");
    assert!(
        retry[0].starts_with("niu plugin distro apply g3test"),
        "{}",
        retry[0]
    );
    // A healthy apply prints no retry line.
    let healthy = SetupJournal {
        collection: Some(CollectionJournal {
            name: "g3test".to_string(),
            sources: vec!["oh-my-bash".to_string()],
            failed: Vec::new(),
        }),
        ..SetupJournal::default()
    };
    assert!(setup_retry_lines(&healthy).is_empty());

    // Total failure (unknown collection): still journaled, still retried.
    let failed_apply = apply_plugin_collection("no-such-collection", Lang::En)
        .expect("even a failed apply journals itself");
    assert_eq!(failed_apply.name, "no-such-collection");
    assert!(failed_apply.sources.is_empty());
    assert_eq!(failed_apply.failed.len(), 1, "{:?}", failed_apply.failed);
    assert!(
        failed_apply.failed[0].starts_with("apply failed:"),
        "{}",
        failed_apply.failed[0]
    );
    let retry = setup_retry_lines(&SetupJournal {
        collection: Some(failed_apply),
        ..SetupJournal::default()
    });
    assert!(
        retry
            .iter()
            .any(|line| line.contains("niu plugin distro apply no-such-collection")),
        "{retry:?}"
    );

    let _ = crate::plugins::sources::remove_source("oh-my-bash");
    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn wizard_skip_answers_leave_zero_rc_overrides() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("wizard-skip");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let _home = EnvGuard::set("HOME", &host_to_shell_style_path(&home));
    let _userprofile = EnvGuard::unset("USERPROFILE");

    // Skipped every question, first run (no previous rc): the rc the
    // wizard writes must not override anything.
    let cfg = build_config(&ThemePick::Keep);
    let rc = generate_rc(&cfg);
    assert!(!rc.contains("NIU_PLUGINS="), "{rc}");
    assert!(!rc.contains("NIU_DISABLE_DEFAULT_PLUGINS=1"), "{rc}");
    assert!(!rc.contains("NIU_THEME="), "{rc}");
    assert!(!rc.contains("OSH_THEME="), "{rc}");
    assert!(!rc.contains("niubash_prompt_use_template"), "{rc}");
    assert!(!rc.contains("alias "), "{rc}");
    assert!(!rc.contains("wpm"), "{rc}");
    // The how-to-change-later hints are still there.
    assert!(rc.contains("niu plugin discover"), "{rc}");
    assert!(rc.contains("niu setup"), "{rc}");
    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn wizard_external_theme_pick_embeds_no_activation_content() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("wizard-omb-theme");
    let root = temp.join("sources");
    let _sources = EnvGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root.to_string_lossy());
    // niubash#809 F4: the trailing remove_source republishes the
    // generated loader — keep it off the real ~/.niubash.
    let _loader = EnvGuard::set(
        "NIU_PLUGIN_LOADER_PATH",
        &temp.join("generated/plugins.niu").to_string_lossy(),
    );
    install_omb_fixture_at(&root);

    let cfg = WizardConfig {
        theme: "robbyrussell".to_string(),
        theme_source_id: Some("oh-my-bash".to_string()),
        cwd_style: "home".to_string(),
        completion_style: "column".to_string(),
        ..WizardConfig::default()
    };
    let rc = generate_rc(&cfg);
    // niubash#359: the rc carries NO activation content -- no theme
    // variable, no guarded loader, no managed markers. The pick lands
    // in the spec and the generated loader carries the activation,
    // host-sourced BEFORE this rc so a hand edit here still wins.
    assert!(!rc.contains("OSH_THEME="), "{rc}");
    assert!(!rc.contains("NIU_THEME_SOURCE="), "{rc}");
    assert!(!rc.contains("niu source"), "{rc}");
    assert!(!rc.contains("oh-my-bash.sh"), "{rc}");
    assert!(!rc.contains("NIU_THEME="), "{rc}");
    assert!(!rc.contains("NIU_THEME_PLUGIN="), "{rc}");
    assert!(!rc.contains("niubash_prompt_use_template"), "{rc}");
    // The note names the pick's source, and the floor config lands.
    assert!(rc.contains("bash-compatible channel"), "{rc}");
    assert!(
        rc.contains("# Prompt owned by the oh-my-bash theme 'robbyrussell'"),
        "{rc}"
    );
    assert!(rc.contains("NIU_PROMPT_CWD_STYLE="), "{rc}");
    assert!(rc.contains("niu plugin migrate-rc"), "{rc}");

    crate::plugins::sources::remove_source("oh-my-bash").unwrap();
    let _ = std::fs::remove_dir_all(&temp);
}

/// The state `apply_plugin_collection` leaves behind, without any
/// network: the fixture source installed from a local path.
fn install_omb_fixture() {
    crate::plugins::sources::add_source(crate::plugins::sources::SourceInstallRequest {
        adapter: None,
        origin: omb_fixture_path().to_string_lossy().into_owned(),
        ref_name: None,
        commit: None,
        expected_checksum: None,
        id: None,
        entry: None,
        fetch_budget: None,
        credential_guard: false,
    })
    .expect("fixture source add must succeed");
}

/// (a) recommended + theme picked: the same run records the pick —
/// journal/undo cover it exactly like a Q1 pick; the rc keeps zero
/// activation content (niubash#359). niubash#647: there is no trust
/// question in front of the gallery any more.
#[test]
fn post_install_pick_records_the_theme_pick() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("wizard-post-install");
    let root = temp.join("sources");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let _sources = EnvGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root.to_string_lossy());
    let _home = EnvGuard::set("HOME", &host_to_shell_style_path(&home));
    let _userprofile = EnvGuard::unset("USERPROFILE");
    install_omb_fixture();

    // Post-apply wizard state: rc already written theme-less, cfg from
    // build_config(Keep), collection journal naming the fresh source.
    let mut cfg = build_config(&ThemePick::Keep);
    std::fs::write(home.join(PRIMARY_RC_FILE), generate_rc(&cfg)).unwrap();
    let rc_before = std::fs::read_to_string(home.join(PRIMARY_RC_FILE)).unwrap();
    let candidates = post_install_theme_candidates(Some(&CollectionJournal {
        name: "recommended".to_string(),
        sources: vec!["oh-my-bash".to_string()],
        failed: Vec::new(),
    }));
    assert_eq!(candidates, vec!["oh-my-bash".to_string()], "{candidates:?}");

    // Answers (0-based indices, like every choice_inner return): the
    // gallery's first theme — the fixture lists agnoster +
    // robbyrussell sorted, so Skip=0, agnoster=1.
    let mut io = WizardIo::scripted(&[1]);
    let picked = run_post_install_theme_pick(&mut io, Lang::En, &home, &candidates, &mut cfg);
    // niubash#1077: the pick's rewrite parks the theme-ful proposal
    // (the rc slot is occupied by the Apply write), and the pick
    // hands that parked sample back for the journal — before the
    // fix the outcome was discarded (`let _ =`) and the journal
    // never named the sample.
    let expected_sample = setup_rc_sample_path(&home);
    assert_eq!(
        picked,
        Some((
            "agnoster".to_string(),
            "oh-my-bash".to_string(),
            Some(expected_sample.clone())
        )),
        "{picked:?}"
    );
    let (picked_name, picked_source, parked_sample) = picked.unwrap();
    assert_eq!(cfg.theme, "agnoster");
    assert_eq!(cfg.theme_source_id.as_deref(), Some("oh-my-bash"));

    // The rc on disk stays EXACTLY the Apply-time bytes (niubash#359
    // create-only): the post-install pick must not rewrite an existing
    // rc — the pick went to the spec + config; the loader will carry
    // the block once a sync runs (adopt_installed_sources_into_spec
    // does, at the end of the run) and the theme-ful proposal is
    // parked as the candidates sample.
    let rc = std::fs::read_to_string(home.join(PRIMARY_RC_FILE)).unwrap();
    assert_eq!(
        rc, rc_before,
        "the post-install pick must not rewrite an existing rc"
    );
    assert!(!rc.contains("OSH_THEME="), "{rc}");
    assert!(!rc.contains(">>> niu source oh-my-bash"), "{rc}");
    assert!(!rc.contains("# Prompt owned by"), "{rc}");
    assert!(
        std::fs::read_to_string(home.join(".niubash/candidates/setup-proposed.niubashrc"))
            .unwrap()
            .contains("# Prompt owned by the oh-my-bash theme 'agnoster'"),
        "the parked sample carries the theme-ful proposal"
    );
    {
        let _spec_guard = EnvGuard::set(
            "NIU_PLUGIN_SPEC",
            &home.join(".niubash/plugins.json").to_string_lossy(),
        );
        record_theme_pick_in_spec(&ThemePick::External {
            name: "agnoster".to_string(),
            source_id: "oh-my-bash".to_string(),
        });
        crate::plugins::sync::sync_spec(crate::plugins::sync::SyncOptions::default())
            .expect("sync publishes the loader");
        let loader_text = crate::plugins::loader::read_loader_text().unwrap_or_default();
        assert!(
            loader_text.contains("OSH_THEME='agnoster'"),
            "{loader_text}"
        );
        assert!(
            loader_text.contains("fallback stays active when absent"),
            "{loader_text}"
        );
    }

    // One journal + undo lines for both the collection and the pick.
    // The journal folds the way run_wizard_inner does: the Apply
    // write created the rc (rc_created), so the journal's rc_sample
    // is the post-install pick's parked sample (niubash#1077).
    let journal = SetupJournal {
        rc_sample: parked_sample,
        rc_created: true,
        theme: Some((picked_name, picked_source)),
        preset: None,
        niu_git: None,
        git_credential_helper: None,
        collection: Some(CollectionJournal {
            name: "recommended".to_string(),
            sources: vec!["oh-my-bash".to_string()],
            failed: Vec::new(),
        }),
    };
    write_setup_journal(&home, &journal);
    let journal_text = std::fs::read_to_string(setup_journal_path(&home)).unwrap();
    assert!(
        journal_text.contains("\"rc_sample\":"),
        "the journal must name the parked sample: {journal_text}"
    );
    assert!(
        journal_text.contains("setup-proposed.niubashrc"),
        "the journal's rc_sample is the candidates sample: {journal_text}"
    );
    let undo = setup_undo_lines(&home, &journal);
    assert!(
        undo.iter()
            .any(|line| line.contains("setup-proposed.niubashrc")),
        "the undo receipt must cover the parked sample: {undo:?}"
    );
    assert!(
        undo.iter()
            .any(|line| line.contains("niu plugin disable agnoster")),
        "{undo:?}"
    );
    assert!(
        undo.iter()
            .any(|line| line.contains("niu plugin source remove oh-my-bash")),
        "{undo:?}"
    );

    crate::plugins::sources::remove_source("oh-my-bash").unwrap();
    let _ = std::fs::remove_dir_all(&temp);
}

/// (b) gallery Skip: the pick is declined at the gallery itself, and
/// the rc/registry stay exactly as the collection apply left them.
#[test]
fn post_install_gallery_skip_changes_nothing() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("wizard-post-decline");
    let root = temp.join("sources");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let _sources = EnvGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root.to_string_lossy());
    let _home = EnvGuard::set("HOME", &host_to_shell_style_path(&home));
    let _userprofile = EnvGuard::unset("USERPROFILE");
    install_omb_fixture();

    let mut cfg = build_config(&ThemePick::Keep);
    std::fs::write(home.join(PRIMARY_RC_FILE), generate_rc(&cfg)).unwrap();
    let rc_before = std::fs::read_to_string(home.join(PRIMARY_RC_FILE)).unwrap();
    let candidates = post_install_theme_candidates(Some(&CollectionJournal {
        name: "recommended".to_string(),
        sources: vec!["oh-my-bash".to_string()],
        failed: Vec::new(),
    }));

    // Skip (0): the default answer — the wizard convention that every
    // question defaults to "no change".
    let mut io = WizardIo::scripted(&[0]);
    let picked = run_post_install_theme_pick(&mut io, Lang::En, &home, &candidates, &mut cfg);
    assert!(picked.is_none(), "{picked:?}");
    assert!(cfg.theme.is_empty());
    assert!(cfg.theme_source_id.is_none());
    assert_eq!(
        std::fs::read_to_string(home.join(PRIMARY_RC_FILE)).unwrap(),
        rc_before,
        "the rc must stay byte-identical when the pick is skipped"
    );
    // Exactly one question was asked (the gallery).
    #[cfg(test)]
    assert!(
        io.script.is_empty(),
        "exactly the gallery question is asked"
    );

    // The non-interactive default is the same Skip.
    let mut io = WizardIo::new(false);
    assert!(
        run_post_install_theme_pick(&mut io, Lang::En, &home, &candidates, &mut cfg).is_none()
    );

    // Ctrl-C after Apply skips the pick too — state is already written,
    // so the flow must return (the finish screen follows), not cancel.
    let mut io = WizardIo::scripted(&[usize::MAX]);
    assert!(
        run_post_install_theme_pick(&mut io, Lang::En, &home, &candidates, &mut cfg).is_none()
    );
    assert_eq!(
        std::fs::read_to_string(home.join(PRIMARY_RC_FILE)).unwrap(),
        rc_before
    );

    crate::plugins::sources::remove_source("oh-my-bash").unwrap();
    let _ = std::fs::remove_dir_all(&temp);
}

/// F4 (1.3.1): a collection apply ends SPEC-MANAGED. The journey state
/// after the post-install theme pick — oh-my-bash with the
/// guarded theme block in the rc, no spec — is declared by the same
/// adoption `niu plugin sync --adopt` runs, so a fresh wizard user
/// never lands in the 1.3.0 nag state and no migration verb is needed.
#[test]
fn collection_apply_ends_spec_managed() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("wizard-spec-managed");
    let root = temp.join("sources");
    let home = temp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let _sources = EnvGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root.to_string_lossy());
    let _home = EnvGuard::set("HOME", &host_to_shell_style_path(&home));
    let _userprofile = EnvGuard::unset("USERPROFILE");
    let _spec = EnvGuard::set(
        "NIU_PLUGIN_SPEC",
        &home.join(".niubash/plugins.json").to_string_lossy(),
    );

    // The journey's end state: collection installed the fixture,
    // the theme pick was recorded (niubash#359: the pick lands in
    // the spec, the rc gets only the note).
    install_omb_fixture();
    let cfg = WizardConfig {
        theme: "agnoster".to_string(),
        theme_source_id: Some("oh-my-bash".to_string()),
        ..WizardConfig::default()
    };
    std::fs::write(home.join(PRIMARY_RC_FILE), generate_rc(&cfg)).unwrap();
    record_theme_pick_in_spec(&ThemePick::External {
        name: "agnoster".to_string(),
        source_id: "oh-my-bash".to_string(),
    });

    adopt_installed_sources_into_spec(Lang::En);

    let spec_text = std::fs::read_to_string(home.join(".niubash/plugins.json"))
        .expect("the wizard wrote the spec");
    assert!(spec_text.contains("\"id\": \"oh-my-bash\""), "{spec_text}");
    assert!(spec_text.contains("\"theme\": \"agnoster\""), "{spec_text}");
    // The pick already published the loader generation
    // (record_theme_pick_in_spec runs the sync — niubash#359), and the
    // settled state round-trips: a plain sync is a no-op for the rc AND
    // the generation.
    let rc_before = std::fs::read(home.join(PRIMARY_RC_FILE)).unwrap();
    let loader_before = crate::plugins::loader::read_loader_text().unwrap_or_default();
    assert!(
        loader_before.contains("OSH_THEME='agnoster'"),
        "the pick published the loader generation: {loader_before}"
    );
    let report =
        crate::plugins::sync::sync_spec(crate::plugins::sync::SyncOptions::default()).unwrap();
    assert!(report.clean, "{:?}", report);
    assert_eq!(
        std::fs::read(home.join(PRIMARY_RC_FILE)).unwrap(),
        rc_before,
        "sync after the wizard must not move the rc"
    );
    assert_eq!(
        crate::plugins::loader::read_loader_text().unwrap_or_default(),
        loader_before,
        "byte-stable generation"
    );

    crate::plugins::sources::remove_source("oh-my-bash").unwrap();
    let _ = std::fs::remove_dir_all(&temp);
}

/// (c) minimal / Skip collections ask nothing: no collection, a failed
/// apply, or an apply whose sources bear no themes all stay silent.
#[test]
fn post_install_candidates_stay_empty_for_minimal_or_skipped_runs() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = unique_temp_dir("wizard-post-minimal");
    let root = temp.join("sources");
    let _sources = EnvGuard::set("NIU_PLUGIN_SOURCES_ROOT", &root.to_string_lossy());
    // niubash#809 F4: the trailing remove_source republishes the
    // generated loader — keep it off the real ~/.niubash.
    let _loader = EnvGuard::set(
        "NIU_PLUGIN_LOADER_PATH",
        &temp.join("generated/plugins.niu").to_string_lossy(),
    );

    assert!(
        post_install_theme_candidates(None).is_empty(),
        "Skip (or a failed apply) must never trigger the question"
    );

    // A minimal-style apply lands bash-completion — no theme assets.
    crate::plugins::sources::add_source(crate::plugins::sources::SourceInstallRequest {
        adapter: None,
        origin: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/sources/bash-completion")
            .to_string_lossy()
            .into_owned(),
        ref_name: None,
        commit: None,
        expected_checksum: None,
        id: None,
        entry: None,
        fetch_budget: None,
        credential_guard: false,
    })
    .expect("bash-completion fixture add must succeed");
    let candidates = post_install_theme_candidates(Some(&CollectionJournal {
        name: "minimal".to_string(),
        sources: vec!["bash-completion".to_string()],
        failed: Vec::new(),
    }));
    assert!(candidates.is_empty(), "{candidates:?}");

    crate::plugins::sources::remove_source("bash-completion").unwrap();
    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn setup_journal_records_entries_and_undo_commands() {
    let temp = unique_temp_dir("setup-journal");
    // niubash#359 create-only: there is no rc backup anymore — the
    // journal records a PARKED SAMPLE (the proposal for an rc that
    // already existed) and its undo receipt removes the sample.
    let sample = temp.join(".niubash/candidates/setup-proposed.niubashrc");
    let journal = SetupJournal {
        rc_sample: Some(sample.clone()),
        rc_created: false,
        theme: Some(("robbyrussell".to_string(), "oh-my-bash".to_string())),
        preset: None,
        niu_git: None,
        git_credential_helper: None,
        collection: Some(CollectionJournal {
            name: "recommended".to_string(),
            sources: vec!["oh-my-bash".to_string()],
            failed: Vec::new(),
        }),
    };
    write_setup_journal(&temp, &journal);
    let text = std::fs::read_to_string(setup_journal_path(&temp)).unwrap();
    assert!(text.contains(SETUP_JOURNAL_SCHEMA), "{text}");
    assert!(text.contains("\"rc_sample\":"), "{text}");
    assert!(text.contains("\"theme\": \"robbyrussell\""), "{text}");
    assert!(text.contains("\"theme_source\": \"oh-my-bash\""), "{text}");
    assert!(text.contains("\"collection\": \"recommended\""), "{text}");
    assert!(
        text.contains("\"collection_sources\"") && text.contains("\"oh-my-bash\""),
        "{text}"
    );

    // One undo command per entry: sample removal (nothing to restore —
    // the rc was never touched, niubash#359), theme disable, and the
    // source-removal hint (deduplicated: the theme and the collection
    // name the same source, so it prints ONCE — niubash#179 L02-2;
    // executable-tool entries install nothing, so they have no undo).
    let undo = setup_undo_lines(&temp, &journal);
    assert!(undo.len() == 3, "{undo:?}");
    assert!(undo[0].starts_with("rm "), "{undo:?}");
    assert!(undo[0].contains("setup-proposed.niubashrc"), "{undo:?}");
    assert!(
        undo[1].contains("niu plugin disable robbyrussell"),
        "{undo:?}"
    );
    assert!(
        undo[2].contains("niu plugin source remove oh-my-bash"),
        "{undo:?}"
    );
    assert!(
        undo.iter()
            .filter(|line| line.contains("niu plugin source remove oh-my-bash"))
            .count()
            == 1,
        "duplicate source-removal receipt (L02-2): {undo:?}"
    );
    assert!(
        !undo.iter().any(|line| line.contains("niu plugin tool")),
        "retracted tool verbs must not appear in undo lines: {undo:?}"
    );

    // A skip run (no theme, no sample) undoes nothing.
    let empty = SetupJournal::default();
    assert!(setup_undo_lines(&temp, &empty).is_empty());

    // Fresh install (niubash#179 L02-1): no previous rc existed, so the
    // receipt covers the write itself — remove the generated rc and the
    // setup-done marker; the theme's undo lines still apply.
    let fresh = SetupJournal {
        rc_sample: None,
        rc_created: true,
        theme: Some(("robbyrussell".to_string(), "oh-my-bash".to_string())),
        preset: None,
        niu_git: None,
        git_credential_helper: None,
        collection: None,
    };
    let undo = setup_undo_lines(&temp, &fresh);
    assert!(undo.len() == 4, "{undo:?}");
    assert!(
        undo[0].starts_with("rm ") && undo[0].contains(".niubashrc"),
        "{undo:?}"
    );
    assert!(
        undo[1].starts_with("rm ") && undo[1].contains(".setup-done"),
        "{undo:?}"
    );
    assert!(
        undo[2].contains("niu plugin disable robbyrussell"),
        "{undo:?}"
    );
    assert!(
        undo[3].contains("niu plugin source remove oh-my-bash"),
        "{undo:?}"
    );
    write_setup_journal(&temp, &fresh);
    let text = std::fs::read_to_string(setup_journal_path(&temp)).unwrap();
    assert!(text.contains("\"rc_created\": true"), "{text}");
    assert!(!text.contains("\"rc_sample\""), "{text}");
    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
#[cfg(windows)]
fn niu_git_answer_round_trip_gates_the_question() {
    let temp = unique_temp_dir("niu-git-answer");
    assert!(
        read_niu_git_answer(&temp).is_none(),
        "no answer recorded yet — the wizard may offer the choice"
    );
    write_niu_git_answer(&temp, "never");
    assert_eq!(read_niu_git_answer(&temp).as_deref(), Some("never"));
    let text = std::fs::read_to_string(wizard_answers_path(&temp)).unwrap();
    assert!(text.contains("\"niu_git\": \"never\""), "{text}");
    assert!(text.contains(WIZARD_ANSWERS_SCHEMA), "{text}");
    let _ = std::fs::remove_dir_all(&temp);
}

/// Sorted file names inside `home/.niubash`, for the conversion
/// pins' before/after comparisons.
fn answers_dir_names(home: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(home.join(".niubash"))
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Seed the answers file exactly as the pre-1.5.0 hand renderer
/// wrote it (comment header, schema line, one answer).
fn seed_legacy_wizard_answers(home: &std::path::Path, body: &str) {
    let dir = home.join(".niubash");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("wizard-answers.toml"), body).unwrap();
}

const LEGACY_ANSWERS_NEVER: &str = "# Answers the user gave explicitly during `niu setup`.\n\
     schema = \"niubash:wizard-answers@0.1.0\"\n\
     niu_git = \"never\"\n";

#[test]
fn legacy_wizard_answers_toml_converts_on_first_load() {
    let temp = unique_temp_dir("wizard-answers-convert");
    seed_legacy_wizard_answers(&temp, LEGACY_ANSWERS_NEVER);
    // The doctor names the pending conversion until a load runs.
    assert!(matches!(
        wizard_answers_problem(&temp),
        Some(WizardAnswersProblem::LegacyPending(_))
    ));
    assert_eq!(read_niu_git_answer(&temp).as_deref(), Some("never"));
    let dir = temp.join(".niubash");
    let json_text = std::fs::read_to_string(dir.join("wizard-answers.json")).unwrap();
    assert!(json_text.contains("\"niu_git\": \"never\""), "{json_text}");
    assert!(json_text.contains(WIZARD_ANSWERS_SCHEMA), "{json_text}");
    assert!(
        !dir.join("wizard-answers.toml").exists(),
        "the converted legacy file is renamed aside"
    );
    let names = answers_dir_names(&temp);
    assert_eq!(
        names
            .iter()
            .filter(|name| name.starts_with("wizard-answers.toml.migrated-"))
            .count(),
        1,
        "converted file set aside, never deleted: {names:?}"
    );
    // Second load is a no-op: same answer, no new files, nothing
    // left for the doctor to name.
    assert_eq!(read_niu_git_answer(&temp).as_deref(), Some("never"));
    assert_eq!(answers_dir_names(&temp), names);
    assert_eq!(wizard_answers_problem(&temp), None);
    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn bad_legacy_wizard_answers_left_in_place_and_named() {
    let temp = unique_temp_dir("wizard-answers-bad-legacy");
    seed_legacy_wizard_answers(&temp, "niu_git = \n");
    assert_eq!(
        read_niu_git_answer(&temp),
        None,
        "an unconvertible legacy file reads as no answer given"
    );
    let dir = temp.join(".niubash");
    assert_eq!(
        std::fs::read_to_string(dir.join("wizard-answers.toml")).unwrap(),
        "niu_git = \n",
        "the bad legacy file is left exactly in place"
    );
    assert!(
        !dir.join("wizard-answers.json").exists(),
        "no JSON is written for a refused conversion"
    );
    match wizard_answers_problem(&temp) {
        Some(WizardAnswersProblem::LegacyUnreadable(path)) => {
            assert!(path.ends_with("wizard-answers.toml"), "{path:?}");
        }
        other => panic!("doctor must name the bad legacy file, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn wizard_answers_json_wins_over_legacy_toml() {
    let temp = unique_temp_dir("wizard-answers-json-wins");
    write_niu_git_answer(&temp, "installed");
    seed_legacy_wizard_answers(&temp, LEGACY_ANSWERS_NEVER);
    assert_eq!(read_niu_git_answer(&temp).as_deref(), Some("installed"));
    let dir = temp.join(".niubash");
    let json_text = std::fs::read_to_string(dir.join("wizard-answers.json")).unwrap();
    assert!(
        json_text.contains("\"niu_git\": \"installed\""),
        "the existing JSON is kept whole: {json_text}"
    );
    assert!(
        !dir.join("wizard-answers.toml").exists(),
        "the superseded legacy file is renamed aside"
    );
    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn wizard_answers_json_round_trip_field_for_field() {
    let temp = unique_temp_dir("wizard-answers-round-trip");
    for value in ["never", "recommended", "installed"] {
        write_niu_git_answer(&temp, value);
        let text =
            std::fs::read_to_string(temp.join(".niubash").join("wizard-answers.json")).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["schema"], WIZARD_ANSWERS_SCHEMA, "{text}");
        assert_eq!(parsed["niu_git"], value, "{text}");
        assert_eq!(read_niu_git_answer(&temp).as_deref(), Some(value));
    }
    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn wizard_answers_problem_names_a_corrupt_json() {
    let temp = unique_temp_dir("wizard-answers-corrupt-json");
    let dir = temp.join(".niubash");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("wizard-answers.json"), "{ not json").unwrap();
    assert_eq!(read_niu_git_answer(&temp), None);
    match wizard_answers_problem(&temp) {
        Some(problem @ WizardAnswersProblem::AnswersUnreadable(_)) => {
            assert!(problem.is_warning());
            assert!(
                problem.describe().contains("wizard-answers.json"),
                "{}",
                problem.describe()
            );
        }
        other => panic!("doctor must name the corrupt JSON, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn current_theme_pick_reads_loader_then_rc_in_load_order() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _theme_env = EnvGuard::unset("NIU_THEME");
    let temp = unique_temp_dir("wizard-current-theme");
    std::fs::create_dir_all(&temp).unwrap();
    // current_theme_pick reads the generated loader through the HOME
    // chain (generated_root), so pin the whole probe to the sandbox.
    let _home = EnvGuard::set("HOME", &host_to_shell_style_path(&temp));
    let _userprofile = EnvGuard::unset("USERPROFILE");
    assert_eq!(current_theme_pick(&temp), ThemePick::Keep);
    let ignored = "OSH_THEME='ignored'\n";
    for name in [".zshrc", ".kshrc", ".bashrc"] {
        std::fs::write(temp.join(name), ignored).unwrap();
    }
    assert_eq!(current_theme_pick(&temp), ThemePick::Keep);
    assert!(!temp.join(PRIMARY_RC_FILE).exists());
    for name in [".zshrc", ".kshrc", ".bashrc"] {
        assert_eq!(std::fs::read_to_string(temp.join(name)).unwrap(), ignored);
    }

    std::fs::write(temp.join(PRIMARY_RC_FILE), "NIU_THEME='classic'\n").unwrap();
    // The retired NIU_THEME channel is ignored (niubash#145).
    assert_eq!(current_theme_pick(&temp), ThemePick::Keep);

    std::fs::write(
        temp.join(PRIMARY_RC_FILE),
        "OSH_THEME='robbyrussell'\nNIU_THEME_SOURCE=omb\n",
    )
    .unwrap();
    assert_eq!(
        current_theme_pick(&temp),
        ThemePick::External {
            name: "robbyrussell".to_string(),
            source_id: "oh-my-bash".to_string()
        }
    );

    // niubash#359: the wizard-managed pick lives in the generated
    // loader, not the rc — the Skip option must name it.
    let generated = temp.join(".niubash").join("generated");
    std::fs::create_dir_all(&generated).unwrap();
    std::fs::write(
        generated.join("plugins.niu"),
        "# --- niu plugin source: oh-my-bash ---\nOSH_THEME='powerline-multiline'\n\
         # --- end niu plugin source: oh-my-bash ---\n",
    )
    .unwrap();
    // Retire the rc's pick (only the ignored NIU_THEME line stays), so
    // the loader's pick is the active one.
    std::fs::write(temp.join(PRIMARY_RC_FILE), "NIU_THEME='classic'\n").unwrap();
    assert_eq!(
        current_theme_pick(&temp),
        ThemePick::External {
            name: "powerline-multiline".to_string(),
            source_id: "oh-my-bash".to_string()
        }
    );

    // Load order: the host sources the loader BEFORE the user rc, so a
    // hand-set rc line overrides the loader's pick — the same pick the
    // next source run would activate.
    std::fs::write(temp.join(PRIMARY_RC_FILE), "OSH_THEME='robbyrussell'\n").unwrap();
    assert_eq!(
        current_theme_pick(&temp),
        ThemePick::External {
            name: "robbyrussell".to_string(),
            source_id: "oh-my-bash".to_string()
        }
    );
    let _ = std::fs::remove_dir_all(&temp);
}

// ── Scheme A: standalone niu-git credential.helper wizard & writer ────

#[test]
fn niugit_credential_question_respects_bundle_existing_and_opt_in() {
    let wincred = crate::winuxcmd::ResolvedNiugitCredentialHelper::BundledWincred;
    let gcm_path = PathBuf::from(r"C:\Program Files\Git\ucrt64\bin\git-credential-manager.exe");
    let gcm = crate::winuxcmd::ResolvedNiugitCredentialHelper::HostGcm {
        value: crate::winuxcmd::format_git_credential_helper_command(&gcm_path),
    };

    // Absent bundled niu-git -> NotApplicable without consuming scripted input.
    let mut io = WizardIo::scripted(&[1]);
    assert_eq!(
        ask_niugit_credential_helper_with(
            &mut io,
            &Lang::En,
            false,
            false,
            false,
            Some(wincred.clone())
        ),
        Some(NiugitCredentialChoice::NotApplicable)
    );
    assert_eq!(io.script.len(), 1);

    // Already configured global helper -> AlreadyConfigured without prompting.
    let mut io = WizardIo::scripted(&[1]);
    assert_eq!(
        ask_niugit_credential_helper_with(
            &mut io,
            &Lang::En,
            true,
            true,
            false,
            Some(wincred.clone())
        ),
        Some(NiugitCredentialChoice::AlreadyConfigured)
    );
    assert_eq!(io.script.len(), 1);

    // Default choice (0) is Skip.
    let mut io = WizardIo::scripted(&[0]);
    assert_eq!(
        ask_niugit_credential_helper_with(
            &mut io,
            &Lang::En,
            true,
            false,
            false,
            Some(wincred.clone())
        ),
        Some(NiugitCredentialChoice::Skip)
    );

    // Opt-in (1) selects the resolved helper (host GCM or bundled wincred).
    let mut io = WizardIo::scripted(&[1]);
    assert_eq!(
        ask_niugit_credential_helper_with(
            &mut io,
            &Lang::En,
            true,
            false,
            false,
            Some(gcm.clone())
        ),
        Some(NiugitCredentialChoice::Configure(gcm))
    );
    let mut io = WizardIo::scripted(&[1]);
    assert_eq!(
        ask_niugit_credential_helper_with(
            &mut io,
            &Lang::En,
            true,
            false,
            false,
            Some(wincred.clone())
        ),
        Some(NiugitCredentialChoice::Configure(wincred.clone()))
    );

    // Ctrl-C (usize::MAX) returns None so the wizard aborts cleanly.
    let mut io = WizardIo::scripted(&[usize::MAX]);
    assert_eq!(
        ask_niugit_credential_helper_with(
            &mut io,
            &Lang::En,
            true,
            false,
            false,
            Some(wincred)
        ),
        None
    );
}

#[test]
fn append_credential_helper_never_overwrites_existing_unscoped_helper() {
    let temp = unique_temp_dir("wizard-cred-helper");
    std::fs::create_dir_all(&temp).unwrap();

    // Missing file -> creates [credential]\n\thelper = wincred.
    let cfg_new = temp.join("new.gitconfig");
    assert_eq!(
        append_credential_helper_to_gitconfig_path(&cfg_new, "wincred").unwrap(),
        GitCredentialWriteOutcome::Configured("wincred".to_string())
    );
    let text = std::fs::read_to_string(&cfg_new).unwrap();
    assert!(
        text.contains("[credential]\n\thelper = wincred\n"),
        "{text}"
    );

    // Scoped helper present -> appends unscoped helper without clobbering scoped one.
    let cfg_scoped = temp.join("scoped.gitconfig");
    std::fs::write(
        &cfg_scoped,
        "[credential \"https://github.com\"]\n\thelper = !gh auth git-credential\n",
    )
    .unwrap();
    let gcm_val = "!'C:/Program Files/Git/ucrt64/bin/git-credential-manager.exe'";
    assert_eq!(
        append_credential_helper_to_gitconfig_path(&cfg_scoped, gcm_val).unwrap(),
        GitCredentialWriteOutcome::Configured(gcm_val.to_string())
    );
    let text = std::fs::read_to_string(&cfg_scoped).unwrap();
    assert!(
        text.contains("[credential \"https://github.com\"]"),
        "{text}"
    );
    assert!(
        text.contains(&format!("[credential]\n\thelper = {gcm_val}\n")),
        "{text}"
    );

    // Unscoped helper already present -> skips and preserves byte-identical contents.
    let cfg_existing = temp.join("existing.gitconfig");
    let original = "[user]\n\tname = Alice\n[credential]\n\thelper = store\n";
    std::fs::write(&cfg_existing, original).unwrap();
    assert_eq!(
        append_credential_helper_to_gitconfig_path(&cfg_existing, "wincred").unwrap(),
        GitCredentialWriteOutcome::SkippedExisting
    );
    assert_eq!(std::fs::read_to_string(&cfg_existing).unwrap(), original);

    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn setup_undo_lines_include_git_credential_unset_only_when_written() {
    let temp = unique_temp_dir("wizard-cred-undo");
    let without = SetupJournal::default();
    assert!(setup_undo_lines(&temp, &without)
        .iter()
        .all(|line| !line.contains("credential.helper")));

    let with = SetupJournal {
        git_credential_helper: Some("wincred".to_string()),
        ..SetupJournal::default()
    };
    let lines = setup_undo_lines(&temp, &with);
    assert!(
        lines
            .iter()
            .any(|line| line.contains("git config --global --unset credential.helper")),
        "{lines:?}"
    );
}

fn unique_temp_dir(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("{}-{}-{}", prefix, std::process::id(), nanos))
}

fn host_to_shell_style_path(path: &std::path::Path) -> String {
    let display = display_path(path);
    if cfg!(windows) && display.len() >= 3 && display.as_bytes()[1] == b':' {
        let drive = (display.as_bytes()[0] as char).to_ascii_lowercase();
        format!("/{drive}/{}", &display[3..])
    } else {
        display
    }
}

fn display_path(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

struct EnvGuard {
    name: &'static str,
    previous: Option<std::ffi::OsString>,
}

impl EnvGuard {
    fn set(name: &'static str, value: &str) -> Self {
        let previous = std::env::var_os(name);
        std::env::set_var(name, value);
        Self { name, previous }
    }

    fn unset(name: &'static str) -> Self {
        let previous = std::env::var_os(name);
        std::env::remove_var(name);
        Self { name, previous }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        if let Some(previous) = &self.previous {
            std::env::set_var(self.name, previous);
        } else {
            std::env::remove_var(self.name);
        }
    }
}
