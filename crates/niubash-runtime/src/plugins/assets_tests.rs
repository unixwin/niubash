use super::*;
use crate::test_support::PROCESS_STATE_LOCK;
use std::fs;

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
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        match &self.previous {
            Some(value) => std::env::set_var(self.name, value),
            None => std::env::remove_var(self.name),
        }
    }
}

fn unique_temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "niu-assets-{}-{}-{}",
        label,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_omb_fixture(root: &Path) {
    fs::create_dir_all(root.join("themes/agnoster")).unwrap();
    fs::create_dir_all(root.join("plugins/git")).unwrap();
    fs::create_dir_all(root.join("aliases")).unwrap();
    fs::write(
        root.join("oh-my-bash.sh"),
        "#!/usr/bin/env bash\ncase $- in *i*) ;; *) return;; esac\n",
    )
    .unwrap();
    fs::write(
        root.join("themes/agnoster/agnoster.theme.sh"),
        "PS1='agnoster> '\n",
    )
    .unwrap();
    fs::write(
        root.join("plugins/git/git.plugin.sh"),
        "alias gg='git status'\n",
    )
    .unwrap();
    fs::write(
        root.join("aliases/cargo.aliases.sh"),
        "alias cb='cargo build'\n",
    )
    .unwrap();
}

fn write_bash_it_fixture(root: &Path) {
    fs::create_dir_all(root.join("lib")).unwrap();
    fs::create_dir_all(root.join("plugins/available")).unwrap();
    fs::create_dir_all(root.join("completion/available")).unwrap();
    fs::create_dir_all(root.join("themes/demox")).unwrap();
    fs::write(
        root.join("bash_it.sh"),
        "#!/usr/bin/env bash\nfor _f in \"$BASH_IT/enabled\"/*.bash; do [ -r \"$_f\" ] && . \"$_f\"; done\nunset _f\n",
    )
    .unwrap();
    fs::write(root.join("lib/composure.bash"), "# composure\n").unwrap();
    fs::write(
        root.join("plugins/available/base.plugin.bash"),
        "# BASH_IT_LOAD_PRIORITY: 350\n_base_fn() { :; }\n",
    )
    .unwrap();
    fs::write(
        root.join("completion/available/docker.completion.bash"),
        "# docker completion\n",
    )
    .unwrap();
    fs::write(
        root.join("themes/demox/demox.theme.bash"),
        "PS1='demox> '\n",
    )
    .unwrap();
}

fn write_bash_completion_fixture(root: &Path) {
    fs::create_dir_all(root.join("completions")).unwrap();
    fs::write(
        root.join("bash_completion"),
        "# stub\nBASH_COMPLETION_STUB=1\n",
    )
    .unwrap();
    fs::write(root.join("completions/git.bash"), "# git completion\n").unwrap();
}

/// A wild single-file plugin tree (§14.6.1 base layer): a repo with one
/// sourceable file plus README/install noise.
fn write_wild_fixture(root: &Path) {
    fs::create_dir_all(root.join("tests")).unwrap();
    fs::write(
        root.join("spark.bash"),
        "#!/usr/bin/env bash\nspark() { echo 'spark!'; }\n",
    )
    .unwrap();
    fs::write(root.join("README.md"), "# spark\n").unwrap();
    fs::write(root.join("install.sh"), "echo installer\n").unwrap();
    fs::write(root.join("tests/spark.bats"), "@test 'x' { :; }\n").unwrap();
}

struct Sandbox {
    _home: EnvGuard,
    _userprofile: EnvGuard,
    _sources: EnvGuard,
    _spec: EnvGuard,
    temp: PathBuf,
}

/// Isolated HOME + sources root + spec path so enable/disable/sync
/// never touch the real `~/.niubashrc`, sources, or spec.
fn sandbox(label: &str) -> Sandbox {
    let temp = unique_temp_dir(label);
    let home = temp.join("home");
    fs::create_dir_all(&home).unwrap();
    Sandbox {
        _home: EnvGuard::set("HOME", &home.to_string_lossy()),
        _userprofile: EnvGuard::set("USERPROFILE", &home.to_string_lossy()),
        _sources: EnvGuard::set(
            "NIU_PLUGIN_SOURCES_ROOT",
            &temp.join("sources").to_string_lossy(),
        ),
        _spec: EnvGuard::set(
            "NIU_PLUGIN_SPEC",
            &home.join(".niubash/plugins.json").to_string_lossy(),
        ),
        temp,
    }
}

fn install(origin: &Path) {
    super::super::sources::add_source(super::super::sources::SourceInstallRequest {
        adapter: None,
        origin: origin.to_string_lossy().into_owned(),
        ref_name: None,
        commit: None,
        expected_checksum: None,
        id: None,
        entry: None,
        fetch_budget: None,
        credential_guard: false,
    })
    .expect("fixture add");
}

fn rc_text() -> String {
    fs::read_to_string(rc_file()).unwrap_or_default()
}

fn spec_text() -> String {
    fs::read_to_string(spec::spec_path()).unwrap_or_default()
}

/// The generated loader's text in the sandbox (the activation plane the
/// verbs publish since niubash#359).
fn loader_text() -> String {
    super::super::loader::read_loader_text().unwrap_or_default()
}

/// The loader section body for one id (wrapper lines excluded).
fn loader_section(id: &str) -> String {
    super::super::loader::parse_sections(&loader_text())
        .into_iter()
        .find(|section| section.id == id)
        .map(|section| section.body)
        .unwrap_or_default()
}

fn rc_bytes_snapshot() -> Option<Vec<u8>> {
    fs::read(rc_file()).ok()
}

fn assert_rc_bytes_unchanged(before: &Option<Vec<u8>>) {
    assert_eq!(
        before.as_deref(),
        fs::read(rc_file()).ok().as_deref(),
        "the user rc must be byte-identical (niubash#359: no verb writes the rc)"
    );
}

/// Seed a legacy managed block (the write-era shape) into the sandbox
/// rc — the only way a test creates one now, exactly as an old niu
/// version would have left it.
fn seed_legacy_block(id: &str, body: &str) {
    let mut text = rc_text();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&super::begin_marker_for(id));
    text.push('\n');
    text.push_str(body.trim_end_matches('\n'));
    text.push('\n');
    text.push_str(&super::end_marker_for(id));
    text.push('\n');
    fs::write(rc_file(), text).unwrap();
}

/// The write-era canonical body of an oh-my-bash managed block (what an
/// old niu rendered between the markers) for legacy-rc seeding.
const OMB_BLOCK: &str = "OSH_THEME='robbyrussell'\nplugins=('git')\n. \"$OSH/oh-my-bash.sh\"";

#[test]
fn stray_theme_scan_sees_only_lines_outside_managed_blocks() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _sandbox = sandbox("stray-theme-scan");
    fs::write(
        rc_file(),
        "export OSH_THEME=agnoster\n\
             # >>> niu source oh-my-bash >>>\n\
             OSH_THEME='robbyrussell'\n\
             # <<< niu source oh-my-bash <<<\n\
             BASH_IT_THEME='bobby'\n\
             export NOSH_THEME='nope'\n",
    )
    .unwrap();
    let stray = super::stray_theme_assignment_lines();
    assert_eq!(stray.len(), 2, "{stray:?}");
    assert!(stray[0].contains("OSH_THEME=agnoster"), "{stray:?}");
    assert!(stray[1].contains("BASH_IT_THEME='bobby'"), "{stray:?}");
}

#[test]
fn omb_enable_disable_round_trip_edits_rc_arrays() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let origin = unique_temp_dir("omb-origin");
    write_omb_fixture(&origin);
    let box_ = sandbox("omb-roundtrip");
    install(&origin);

    // niubash#647: no trust gate — enable works right after install.
    assert!(rc_text().is_empty(), "no rc written before any verb");

    // Asset-level sugar: each enable edits the spec entry, sync
    // publishes the generated loader (niubash#359: the rc is never
    // written).
    enable("git").expect("plugin enable");
    enable("cargo").expect("alias enable");
    enable("agnoster").expect("theme enable");
    let loader = loader_text();
    assert!(loader.contains("OSH_THEME='agnoster'"), "{loader}");
    assert!(loader.contains("plugins=('git')"), "{loader}");
    assert!(loader.contains("aliases=('cargo')"), "{loader}");
    assert!(
        !rc_text().contains("OSH_THEME"),
        "no rc was ever written: {}",
        rc_text()
    );
    let spec = spec_text();
    assert!(spec.contains("\"target\": \""), "{spec}");
    assert!(spec.contains("\"git\""), "{spec}");
    assert!(spec.contains("\"agnoster\""), "{spec}");

    // Overview reflects the state.
    let overview = asset_overview();
    let report = overview
        .iter()
        .find(|r| r.status.record.id == "oh-my-bash")
        .unwrap();
    assert!(report.activated);
    let is_on = |name: &str| {
        report
            .assets
            .iter()
            .find(|row| row.asset.name == name)
            .unwrap()
            .enabled
    };
    assert!(is_on("git"));
    assert!(is_on("cargo"));
    assert!(is_on("agnoster"));

    // Disables reverse each piece through the spec.
    disable("git").expect("plugin disable");
    let loader = loader_text();
    assert!(!loader.contains("plugins=('git')"), "{loader}");
    disable("agnoster").expect("theme disable");
    assert!(!loader_text().contains("OSH_THEME="), "{}", loader_text());

    let err = enable("nope").expect_err("unknown target");
    assert!(
        err.to_string().contains("no source or asset named 'nope'"),
        "{err}"
    );

    // Source disable removes the declaration and the loader section,
    // keeps the tree (and never touches the rc).
    enable("git").unwrap();
    disable("oh-my-bash").expect("source disable");
    let loader = loader_text();
    assert!(
        !loader.contains("niu plugin source: oh-my-bash"),
        "{loader}"
    );
    assert!(!spec_text().contains("\"target\""), "{}", spec_text());
    assert!(
        box_.temp.join("sources/oh-my-bash/oh-my-bash.sh").is_file(),
        "tree untouched"
    );
    let _ = fs::remove_dir_all(&origin);
    let _ = fs::remove_dir_all(&box_.temp);
}

#[test]
fn ambiguous_theme_disable_resolves_to_the_claim_owner() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Two frameworks ship the same theme name — niu#168's same-name
    // family (oh-my-bash AND bash-it carry e.g. powerline-multiline).
    // The wizard's undo receipt prints the bare name, so the bare-name
    // disable must reach the theme's OWNING source instead of refusing
    // (wt80-undo-receipt-ambiguous-theme, release run 38404767765
    // P4-S3).
    let omb_origin = unique_temp_dir("same-name-omb");
    write_omb_fixture(&omb_origin);
    let bashit_origin = unique_temp_dir("same-name-bashit");
    write_bash_it_fixture(&bashit_origin);
    fs::create_dir_all(bashit_origin.join("themes/agnoster")).unwrap();
    fs::write(
        bashit_origin.join("themes/agnoster/agnoster.theme.bash"),
        "PS1='agnoster-bashit> '\n",
    )
    .unwrap();
    let box_ = sandbox("same-name-undo");
    install(&omb_origin);
    install(&bashit_origin);

    // No claim yet: the bare name stays honestly ambiguous.
    let err = disable("agnoster").expect_err("ambiguous disable must fail");
    assert!(
        err.to_string().contains("exists in multiple sources"),
        "{err}"
    );

    // The wizard's path: the pick claims the theme for one framework
    // (the qualified enable), then the undo receipt runs the bare-name
    // disable from the finish screen.
    enable("oh-my-bash/agnoster").expect("qualified theme enable");
    assert!(
        loader_text().contains("OSH_THEME='agnoster'"),
        "{}",
        loader_text()
    );
    disable("agnoster").expect("bare-name disable resolves to the claim owner");
    assert!(!loader_text().contains("OSH_THEME="), "{}", loader_text());
    let spec = spec_text();
    assert!(
        spec.contains("\"theme\": \"\""),
        "theme pick explicitly cleared: {spec}"
    );

    // The claim is evidence, not a blanket pass: once cleared (theme
    // = ""), the bare name is ambiguous again.
    let err = disable("agnoster").expect_err("cleared claim restores ambiguity");
    assert!(
        err.to_string().contains("exists in multiple sources"),
        "{err}"
    );
    let _ = fs::remove_dir_all(&omb_origin);
    let _ = fs::remove_dir_all(&bashit_origin);
    let _ = fs::remove_dir_all(&box_.temp);
}

#[test]
fn rc_lines_survive_verbs_because_nothing_writes_the_rc() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let origin = unique_temp_dir("omb-user-rc");
    write_omb_fixture(&origin);
    let box_ = sandbox("omb-user-rc");
    install(&origin);

    // A user-written rc keeps its content through enable/disable --
    // byte-identically (niubash#359: no verb writes the rc; the
    // selection lands in the generated loader instead).
    fs::write(
        rc_file(),
        "# my stuff\nexport MY_VAR=1\nalias ll='ls -la'\n",
    )
    .unwrap();
    let before = rc_bytes_snapshot();
    enable("git").unwrap();
    assert_rc_bytes_unchanged(&before);
    assert!(
        loader_text().contains("plugins=('git')"),
        "{}",
        loader_text()
    );
    disable("git").unwrap();
    assert_rc_bytes_unchanged(&before);
    assert!(!loader_text().contains("plugins="), "{}", loader_text());
    let _ = fs::remove_dir_all(&origin);
    let _ = fs::remove_dir_all(&box_.temp);
}

#[test]
fn bash_it_enable_uses_enabled_dir_and_theme_var() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let origin = unique_temp_dir("bit-origin");
    write_bash_it_fixture(&origin);
    let box_ = sandbox("bash-it");
    install(&origin);

    enable("base").expect("plugin enable");
    let entry = box_
        .temp
        .join("sources/bash-it/enabled/350---base.plugin.bash");
    assert!(entry.is_file(), "enabled/ entry with declared priority");
    let loader = loader_section("bash-it");
    assert!(loader.contains("BASH_IT="), "{loader}");
    assert!(loader.contains(". \"$BASH_IT/bash_it.sh\""), "{loader}");

    enable("demox").expect("theme enable");
    assert!(
        loader_section("bash-it").contains("BASH_IT_THEME='demox'"),
        "{}",
        loader_text()
    );

    // Completion from the completion/available dir.
    enable("docker").expect("completion enable");
    assert!(
        box_.temp
            .join("sources/bash-it/enabled")
            .read_dir()
            .unwrap()
            .count()
            >= 2,
        "docker enabled entry exists"
    );

    disable("base").expect("plugin disable");
    assert!(!entry.exists(), "enabled/ entry removed");

    let _ = fs::remove_dir_all(&origin);
    let _ = fs::remove_dir_all(&box_.temp);
}

#[test]
fn bash_completion_is_whole_source_activation() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let origin = unique_temp_dir("bc-origin");
    write_bash_completion_fixture(&origin);
    let box_ = sandbox("bash-completion");
    install(&origin);

    enable("bash-completion").expect("whole-source enable");
    let loader = loader_section("bash-completion");
    assert!(loader.contains(". \"${NIU_PLUGIN_SOURCES_ROOT:-$HOME/.niubash/sources}/bash-completion/bash_completion\""), "{loader}");
    assert!(spec_text().contains("bash-completion"), "{}", spec_text());
    // Individual completions are informational only.
    let err = enable("git").expect_err("asset enable must explain");
    assert!(
        err.to_string().contains("activates as a whole source"),
        "{err}"
    );
    let _ = fs::remove_dir_all(&origin);
    let _ = fs::remove_dir_all(&box_.temp);
}

#[test]
fn wild_file_source_enables_files_directly_and_honestly() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let holder = unique_temp_dir("wild-holder");
    let origin = holder.join("sparkline");
    fs::create_dir_all(&origin).unwrap();
    write_wild_fixture(&origin);
    let box_ = sandbox("wild");
    install(&origin);
    // The wild install derives its id from the origin tail.
    let record = read_source_registry().into_iter().next().unwrap();
    assert_eq!(record.id, "sparkline", "{}", record.id);
    assert_eq!(record.adapter, "file");

    // Honest enumeration: every *.sh/*.bash is a candidate, tagged, in
    // depth order; nothing is hidden and nothing is auto-picked.
    let adapter = adapter_for("file").unwrap();
    let assets = adapter.list_assets(&record.path);
    let names: Vec<(String, Option<String>)> = assets
        .iter()
        .map(|a| (a.name.clone(), a.tag.clone()))
        .collect();
    assert!(
        names.contains(&("spark.bash".to_string(), Some("script".to_string()))),
        "{names:?}"
    );
    assert!(
        names.contains(&(
            "install.sh".to_string(),
            Some("installer/test-like — review before sourcing".to_string())
        )),
        "install.sh must be listed with its tag, not hidden: {names:?}"
    );
    // Non-shell files under tests/ are not candidates at all.
    assert!(
        !names.iter().any(|(name, _)| name.starts_with("tests/")),
        "only *.sh/*.bash are candidates: {names:?}"
    );
    // README never appears.
    assert!(
        !names.iter().any(|(name, _)| name.contains("README")),
        "{names:?}"
    );

    // Source-level enable refuses to guess: it lists the candidates.
    let err = enable(&record.id).expect_err("no unique entry for wild sources");
    assert!(err.to_string().contains("pick one"), "{err}");
    assert!(err.to_string().contains("spark.bash"), "{err}");
    assert!(loader_text().is_empty(), "nothing sourced yet");

    // Per-file enable publishes one guarded source line in the loader.
    enable("spark.bash").expect("file enable");
    let loader = loader_section(&record.id);
    assert!(
        loader.contains(&format!(
            "if [ -f \"${{NIU_PLUGIN_SOURCES_ROOT:-$HOME/.niubash/sources}}/{}/spark.bash\" ]; then",
            record.id
        )),
        "{loader}"
    );
    assert!(
        loader.contains(&format!(
            "  . \"${{NIU_PLUGIN_SOURCES_ROOT:-$HOME/.niubash/sources}}/{}/spark.bash\"",
            record.id
        )),
        "{loader}"
    );

    // Disable drops the line (and the section with it).
    disable("spark.bash").expect("file disable");
    assert!(!loader_text().contains("spark.bash"), "{}", loader_text());
    let _ = fs::remove_dir_all(&holder);
    let _ = fs::remove_dir_all(&box_.temp);
}

#[test]
fn ambiguous_bare_names_require_the_qualified_form() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let omb = unique_temp_dir("amb-omb");
    let bc = unique_temp_dir("amb-bc");
    write_omb_fixture(&omb);
    write_bash_completion_fixture(&bc);
    let box_ = sandbox("ambiguous");
    install(&omb);
    install(&bc);

    // "git" exists as an OMB plugin and a bash-completion completion.
    let err = enable("git").expect_err("ambiguity must be reported");
    assert!(err.to_string().contains("multiple sources"), "{err}");
    assert!(err.to_string().contains("oh-my-bash/git"), "{err}");

    enable("oh-my-bash/git").expect("qualified enable");
    assert!(
        loader_text().contains("plugins=('git')"),
        "{}",
        loader_text()
    );
    let _ = fs::remove_dir_all(&omb);
    let _ = fs::remove_dir_all(&bc);
    let _ = fs::remove_dir_all(&box_.temp);
}

/// niubash#168, `niu plugin enable <theme>` (the rc hint's own verb): a
/// theme pick MOVES the claim — the previous owner's spec entry loses
/// it (and its declaration entirely when it carried the theme only), so
/// the previous framework's theme block goes and no later sync flips
/// the pick back. Both directions must round-trip, byte-stably.
#[test]
fn theme_enable_moves_the_claim_across_sources() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let omb = unique_temp_dir("move-omb");
    let bit = unique_temp_dir("move-bit");
    write_omb_fixture(&omb);
    // The shared name (powerbash10k's shape): both fixtures ship `demox`.
    fs::create_dir_all(omb.join("themes/demox")).unwrap();
    fs::write(
        omb.join("themes/demox/demox.theme.sh"),
        "omb_theme_demox() { PS1='demox-omb> '; }\nomb_theme_demox\n",
    )
    .unwrap();
    write_bash_it_fixture(&bit);
    let box_ = sandbox("theme-claim-move");
    install(&omb);
    install(&bit);

    // Pick demox from oh-my-bash: the loader carries it, the spec
    // claims it, and the rc is untouched (niubash#359).
    enable("oh-my-bash/demox").expect("omb pick");
    let loader = loader_text();
    assert!(loader.contains("OSH_THEME='demox'"), "{loader}");
    assert!(
        spec_text().contains("\"id\": \"oh-my-bash\""),
        "{}",
        spec_text()
    );
    assert!(
        spec_text().contains("\"theme\": \"demox\""),
        "{}",
        spec_text()
    );
    let picked_loader = loader_text();

    // A plain sync is a no-op (byte-stable generation).
    super::super::sync::sync_spec(super::super::sync::SyncOptions::default()).unwrap();
    assert_eq!(
        loader_text(),
        picked_loader,
        "sync must keep the picked theme"
    );

    // Re-pick demox from bash-it: the claim MOVES -- the OSH theme line
    // goes (the theme-only omb declaration follows it), the bash-it
    // section carries the theme, and the spec names bash-it as owner.
    enable("bash-it/demox").expect("bash-it pick");
    let loader = loader_text();
    assert!(loader.contains("BASH_IT_THEME='demox'"), "{loader}");
    assert!(
        !loader.contains("OSH_THEME"),
        "the losing framework's theme section must go: {loader}"
    );
    let spec = spec_text();
    assert!(spec.contains("\"id\": \"bash-it\""), "{spec}");
    assert!(
        !spec.contains("\"id\": \"oh-my-bash\""),
        "the theme-only loser declaration is gone: {spec}"
    );
    let moved_loader = loader_text();
    super::super::sync::sync_spec(super::super::sync::SyncOptions::default()).unwrap();
    assert_eq!(
        loader_text(),
        moved_loader,
        "byte-stable across syncs after the move"
    );

    // And back again.
    enable("oh-my-bash/demox").expect("omb re-pick");
    let loader = loader_text();
    assert!(loader.contains("OSH_THEME='demox'"), "{loader}");
    assert!(!loader.contains("BASH_IT_THEME"), "{loader}");

    let _ = fs::remove_dir_all(&omb);
    let _ = fs::remove_dir_all(&bit);
    let _ = fs::remove_dir_all(&box_.temp);
}

#[test]
fn missing_source_refuses_activation_with_restore_hint() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let origin = unique_temp_dir("deg-origin");
    write_omb_fixture(&origin);
    let box_ = sandbox("missing");
    install(&origin);
    fs::remove_dir_all(box_.temp.join("sources/oh-my-bash")).unwrap();

    let err = enable("oh-my-bash").expect_err("missing-tree enable must fail");
    assert!(err.to_string().contains("tree missing"), "{err}");
    assert!(
        err.to_string().contains("niu plugin restore oh-my-bash"),
        "{err}"
    );
    let _ = fs::remove_dir_all(&origin);
    let _ = fs::remove_dir_all(&box_.temp);
}

#[test]
fn quoted_word_parser_handles_escaped_quotes() {
    assert_eq!(split_quoted_words("'a' 'b'"), vec!["a", "b"]);
    // An empty quoted word is one empty element (shell semantics).
    assert_eq!(split_quoted_words("''"), vec![""]);
    assert_eq!(split_quoted_words("'it'\\''s'"), vec!["it's"]);
    // Hand-edited junk tokens are skipped, not fatal.
    assert_eq!(split_quoted_words("'a' bare 'b'"), vec!["a", "b"]);
}

/// A managed block whose end marker was lost (hand edit, partial
/// restore) must fail enable/disable HONESTLY (wt83 #175): the verbs
/// exit with the writer's reason and the rc is left untouched — never
/// a success print over an rc that was not written.
/// A legacy rc whose managed block lost its end marker (hand edit,
/// partial restore) no longer BLOCKS anything (niubash#359: the verbs
/// never parse or rewrite the rc), and the scan reports the malformed
/// span so the doctor/migrate-rc can name it. The rc stays untouched.
#[test]
fn malformed_legacy_block_does_not_block_verbs_and_is_reported() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let origin = unique_temp_dir("malformed-origin");
    write_omb_fixture(&origin);
    let box_ = sandbox("malformed");
    install(&origin);

    enable("git").expect("clean enable first");
    // Seed the write-era block, then corrupt it: drop the end marker
    // line (a partial hand edit an old rc could carry).
    seed_legacy_block(
        "oh-my-bash",
        "OSH_THEME='robbyrussell'\n. \"$OSH/oh-my-bash.sh\"\n",
    );
    let rc = rc_text();
    let end = "# <<< niu source oh-my-bash <<<\n";
    assert!(rc.contains(end), "{rc}");
    let broken = rc.replace(end, "");
    fs::write(rc_file(), &broken).unwrap();
    let broken_bytes = fs::read(rc_file()).unwrap();

    // The verbs do not parse the rc: they publish the loader and leave
    // the malformed block exactly where the user left it.
    disable("git").expect("disable succeeds (the rc is not the write target)");
    enable("agnoster").expect("enable succeeds the same way");
    assert_eq!(
        fs::read(rc_file()).unwrap(),
        broken_bytes,
        "the rc is untouched by the verbs"
    );
    assert!(
        !loader_text().contains("plugins=('git')"),
        "the disable landed in the loader: {}",
        loader_text()
    );
    assert!(
        loader_text().contains("OSH_THEME='agnoster'"),
        "{}",
        loader_text()
    );

    // The scan reports the malformed span honestly.
    let blocks = super::super::loader::scan_legacy_blocks(&rc_text()).unwrap();
    assert!(
        blocks.iter().any(|b| b.id == "oh-my-bash" && b.end_missing),
        "{blocks:?}"
    );

    let _ = fs::remove_dir_all(&origin);
    let _ = fs::remove_dir_all(&box_.temp);
}

/// Duplicate managed blocks (whole-file backup-restore concatenation):
/// sync must not call the file "in sync" — it reports the anomaly and
/// collapses the duplicates into one canonical block — and a source
/// disable removes EVERY matching pair, leaving zero residue (wt83 #175).
/// Duplicate legacy blocks (whole-file backup-restore concatenation)
/// are the USER's file state: no verb collapses or removes them anymore
/// (niubash#359), the loader generation ignores them, and the scan
/// reports every span so migrate-rc can name them for hand removal.
#[test]
fn duplicate_legacy_blocks_are_reported_and_left_to_the_user() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let origin = unique_temp_dir("dup-origin");
    write_omb_fixture(&origin);
    let box_ = sandbox("duplicate");
    install(&origin);
    enable("git").expect("loader published first");
    let _ = loader_text();

    // Seed the write-era block, then duplicate the whole rc onto itself.
    seed_legacy_block("oh-my-bash", OMB_BLOCK);
    let one = rc_text();
    fs::write(rc_file(), format!("{one}{one}")).unwrap();
    let count = |needle: &str| rc_text().matches(needle).count();
    assert_eq!(count(">>> niu source oh-my-bash"), 2, "{}", rc_text());
    let duplicated = fs::read(rc_file()).unwrap();

    // Sync does not repair the file: the rc is untouched, the loader
    // generation is the (unchanged) activation plane.
    let report = super::super::sync::sync_spec(super::super::sync::SyncOptions::default())
        .expect("sync runs");
    assert!(
        !report.rows.iter().any(|row| row.action == "failed"),
        "{:?}",
        report.rows
    );
    assert_eq!(fs::read(rc_file()).unwrap(), duplicated, "no rc rewrite");
    assert!(
        loader_text().contains("plugins=('git')"),
        "{}",
        loader_text()
    );

    // The scan reports BOTH spans with their line ranges.
    let blocks = super::super::loader::scan_legacy_blocks(&rc_text()).unwrap();
    let spans: Vec<(usize, usize)> = blocks
        .iter()
        .filter(|b| b.id == "oh-my-bash")
        .map(|b| (b.start_line, b.end_line))
        .collect();
    assert_eq!(spans.len(), 2, "{blocks:?}");
    assert!(spans[0].1 < spans[1].0, "disjoint spans: {blocks:?}");

    // Disabling the source drops the LOADER section; the rc keeps its
    // duplicated blocks (removal stays the user's edit).
    disable("oh-my-bash").expect("source disable");
    assert!(
        !loader_text().contains("niu plugin source: oh-my-bash"),
        "{}",
        loader_text()
    );
    assert_eq!(fs::read(rc_file()).unwrap(), duplicated, "still no rewrite");

    let _ = fs::remove_dir_all(&origin);
    let _ = fs::remove_dir_all(&box_.temp);
}

/// niubash#176 (CRLF): a rc the user maintains with CRLF endings stays
/// CRLF through a managed-block rewrite — no whole-file flattening to
/// LF, and byte-identical rewrites do not churn the file at all.
/// niubash#176 (CRLF) under the read-only regime: a rc the user
/// maintains with CRLF endings is never rewritten at all, so its line
/// endings survive trivially -- and the loader carries the selection.
#[test]
fn crlf_rc_is_never_touched_by_verbs() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let holder = unique_temp_dir("crlf-holder");
    let origin = holder.join("oh-my-fixture");
    fs::create_dir_all(&origin).unwrap();
    write_omb_fixture(&origin);
    let box_ = sandbox("crlf");
    fs::write(rc_file(), "alias ll='ls -l'\r\nset -o vi\r\n").unwrap();

    install(&origin);
    enable("git").expect("enable publishes the loader");

    let text = rc_text();
    assert!(text.contains("alias ll='ls -l'"), "{text:?}");
    assert!(!text.contains("plugins="), "no rc write happened: {text:?}");
    let stray_lf = text.replace("\r\n", "").contains('\n');
    assert!(!stray_lf, "every line stays CRLF: {text:?}");
    assert!(
        loader_section("oh-my-bash").contains("plugins=('git')"),
        "{}",
        loader_text()
    );

    // A repeated enable is a no-op for the rc and byte-stable for the
    // loader.
    let before = fs::read(rc_file()).unwrap();
    let loader_before = fs::read(super::super::loader::loader_path()).unwrap();
    enable("git").expect("second enable");
    assert_eq!(fs::read(rc_file()).unwrap(), before, "no churn");
    assert_eq!(
        fs::read(super::super::loader::loader_path()).unwrap(),
        loader_before,
        "byte-stable generation"
    );

    let _ = fs::remove_dir_all(&holder);
    let _ = fs::remove_dir_all(&box_.temp);
}

/// niubash#176 (silent drop): a user line hand-written INSIDE a managed
/// block is migrated out (right below it, under a marker comment) when
/// the block is rewritten — never silently discarded.
/// niubash#176 (silent drop), read-only edition: a user line
/// hand-written INSIDE a legacy managed block stays exactly where the
/// user put it -- no verb rewrites the rc, so nothing can drop or move
/// it. The scan still sees the block; migrate-rc's guidance tells the
/// user what to keep when THEY remove it.
#[test]
fn user_lines_inside_a_legacy_block_stay_untouched() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let holder = unique_temp_dir("migrate-holder");
    let origin = holder.join("oh-my-fixture");
    fs::create_dir_all(&origin).unwrap();
    write_omb_fixture(&origin);
    let box_ = sandbox("migrate");
    install(&origin);
    enable("git").expect("loader published first");

    // The user hand-writes a line inside the legacy block.
    seed_legacy_block(
        "oh-my-bash",
        "plugins=('git')\nalias hh='history'\n. \"$OSH/oh-my-bash.sh\"",
    );
    let seeded = fs::read(rc_file()).unwrap();

    // A selection change touches the loader only; the alias survives
    // inside the block, byte for byte.
    enable("cargo").expect("enable publishes the loader");
    let text = rc_text();
    assert_eq!(fs::read(rc_file()).unwrap(), seeded, "rc untouched");
    assert!(text.contains("alias hh='history'"), "kept: {text}");
    assert!(
        loader_section("oh-my-bash").contains("aliases=('cargo')"),
        "{}",
        loader_text()
    );
    assert!(
        loader_section("oh-my-bash").contains("plugins=('git')"),
        "the enable is additive; the managed line stays managed: {}",
        loader_text()
    );

    let _ = fs::remove_dir_all(&holder);
    let _ = fs::remove_dir_all(&box_.temp);
}

/// niubash#176 (near markers): a hand-edited marker block (missing a
/// `>` / `<`) is repaired into the exact managed form — a fresh exact
/// block is appended BESIDE it, never duplicating the loader.
/// niubash#176 (near markers), read-only edition: a hand-edited marker
/// block (missing a `>`) is never repaired in place anymore -- the rc
/// keeps the user's bytes -- and the scan still recognizes the near
/// shape so the double-execution guard and migrate-rc see it.
#[test]
fn near_marker_legacy_block_is_reported_never_repaired() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let holder = unique_temp_dir("near-holder");
    let origin = holder.join("oh-my-fixture");
    fs::create_dir_all(&origin).unwrap();
    write_omb_fixture(&origin);
    let box_ = sandbox("near");
    install(&origin);
    enable("git").expect("loader published first");

    // Seed a block whose begin marker lost one bracket; the end stays
    // exact (the write-era near-marker shape).
    let mut text = rc_text();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str("# >> niu source oh-my-bash >>>\n");
    text.push_str(OMB_BLOCK);
    text.push('\n');
    text.push_str("# <<< niu source oh-my-bash <<<\n");
    fs::write(rc_file(), &text).unwrap();
    let seeded = fs::read(rc_file()).unwrap();
    let count = |needle: &str| rc_text().matches(needle).count();
    assert_eq!(count("# >> niu source oh-my-bash"), 1);

    // A rewrite consumes nothing: the near-marker span stays as-is.
    enable("cargo").expect("enable after the hand edit");
    assert_eq!(fs::read(rc_file()).unwrap(), seeded, "no rc rewrite");
    assert_eq!(count("# >> niu source oh-my-bash"), 1);
    assert_eq!(count("# >>> niu source oh-my-bash"), 0);
    assert!(
        loader_section("oh-my-bash").contains("aliases=('cargo')"),
        "{}",
        loader_text()
    );

    // The scan reports the near span (exact = false).
    let blocks = super::super::loader::scan_legacy_blocks(&rc_text()).unwrap();
    assert!(
        blocks
            .iter()
            .any(|b| b.id == "oh-my-bash" && !b.exact && !b.end_missing),
        "{blocks:?}"
    );

    let _ = fs::remove_dir_all(&holder);
    let _ = fs::remove_dir_all(&box_.temp);
}

/// niubash#176 (backups): every plugin-verb rc rewrite backs the rc up
/// into the wizard's backups dir, and the backup set is pruned to the
/// most recent RC_BACKUP_KEEP files (the wizard era never cleaned up).
/// niubash#176 (backups), read-only edition: plugin verbs no longer
/// rewrite the rc, so they no longer create backups either -- and they
/// leave an existing backup set (including stale ones) exactly as the
/// user kept it.
#[test]
fn plugin_verbs_never_touch_the_rc_or_its_backups() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let holder = unique_temp_dir("backup-holder");
    let origin = holder.join("oh-my-fixture");
    fs::create_dir_all(&origin).unwrap();
    write_omb_fixture(&origin);
    let box_ = sandbox("backup");
    fs::write(rc_file(), "alias ll='ls -l'\n").unwrap();
    let backup_dir = rc_backup_dir().unwrap();
    // A stale backup set from the write era.
    fs::create_dir_all(&backup_dir).unwrap();
    let stale = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    for index in 0..12 {
        let path = backup_dir.join(format!(".niubashrc.stale-{index}.bak"));
        fs::write(&path, "stale\n").unwrap();
        let file = fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(stale).unwrap();
    }
    let backup_names = || {
        let mut names: Vec<String> = fs::read_dir(&backup_dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.ends_with(".bak"))
            })
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };
    let before = backup_names();

    install(&origin);
    enable("git").expect("loader publish");
    enable("cargo").expect("second loader publish");
    disable("git").expect("disable");

    assert_eq!(
        backup_names(),
        before,
        "the backup set is untouched: no new backup, no pruning"
    );
    assert!(
        loader_text().contains("aliases=('cargo')"),
        "the verbs still worked: {}",
        loader_text()
    );

    let _ = fs::remove_dir_all(&holder);
    let _ = fs::remove_dir_all(&box_.temp);
}

/// niubash#304: while the managed-block writer rewrites the rc, a
/// concurrent reader must never observe an empty/missing window. The
/// rewrite swaps the file in whole (same-dir temp + replace rename;
/// Windows MoveFileExW REPLACE_EXISTING), so every read either fails
/// to race at all or lands on a complete old/new generation carrying
/// the sentinel body. A truncate-in-place writer would strand reads
/// with an empty/partial body; the wizard's former
/// remove-then-rename would strand them with NotFound.
#[test]
fn concurrent_reader_never_sees_an_empty_rc_window() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _sandbox = sandbox("atomic-rc-reader");
    let rc = rc_file();
    let filler = "# user filler line padding the rc body\n".repeat(4000);
    fs::write(&rc, format!("{filler}SENTINEL-RC-BODY-END\n")).unwrap();

    let stop = Arc::new(AtomicBool::new(false));
    let violations = Arc::new(Mutex::new(Vec::new()));
    let reader = {
        let stop = Arc::clone(&stop);
        let violations = Arc::clone(&violations);
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                match fs::read_to_string(&rc) {
                    Ok(text) => {
                        if text.is_empty() || !text.contains("SENTINEL-RC-BODY-END") {
                            violations.lock().unwrap().push(format!(
                                "window: len={} sentinel={} head={:?}",
                                text.len(),
                                text.contains("SENTINEL-RC-BODY-END"),
                                text.chars().take(40).collect::<String>(),
                            ));
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        violations
                            .lock()
                            .unwrap()
                            .push("window: rc momentarily absent".to_string());
                    }
                    Err(_) => {}
                }
            }
        })
    };

    for generation in 0..120 {
        let id = format!("gen{generation}");
        let block = format!(
            "{begin}\n. \"$HOME/.niubash/sources/{id}.sh\"\n{end}\n",
            begin = begin_marker(&id),
            end = end_marker(&id),
        );
        let (path, _) = write_managed_block(&begin_marker(&id), &end_marker(&id), &block)
            .expect("managed rewrite");
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("SENTINEL-RC-BODY-END"),
            "writer's own generation {generation} lost the user body"
        );
    }

    stop.store(true, Ordering::Relaxed);
    reader.join().unwrap();
    let violations = violations.lock().unwrap();
    assert!(
        violations.is_empty(),
        "concurrent readers observed an empty/missing rc window: {:#?}",
        *violations
    );
    let _ = fs::remove_dir_all(&_sandbox.temp);
}

// ── niubash#324: moved-out user lines are moved, never copied ───────────

/// The moved-out drift-guard fragment exactly as the corrupt rc of
/// niubash#324 carries it: the niubash#297 static guard whose closing
/// `fi` the old copy boundary recognized as managed structure and left
/// behind. `with_fi` restores the complete shape.
fn moved_out_guard(id: &str, with_fi: bool) -> String {
    format!(
        "# drift guard (static): `niu plugin sync` lists drifted ids in drifted-sources.txt\n\
         _niu_drift=\"${{NIU_PLUGIN_SOURCES_ROOT:-$HOME/.niubash/sources}}/drifted-sources.txt\"\n\
         if [ -s \"$_niu_drift\" ] && command -v grep >/dev/null 2>&1 && grep -qx '{id}' \
         \"$_niu_drift\" 2>/dev/null; then\n\
         \x20 echo \"niubash plugin: source {id} no longer matches its lockfile pin — run: \
         niu plugin source verify {id}; repair with: niu plugin restore {id}\" >&2\n\
         {}unset _niu_drift\n",
        if with_fi { "fi\n" } else { "" }
    )
}

fn if_fi_balance(text: &str) -> (usize, usize) {
    let opens = text
        .lines()
        .filter(|line| line.trim_start().starts_with("if "))
        .count();
    let closes = text.lines().filter(|line| line.trim() == "fi").count();
    (opens, closes)
}

/// THE niubash#324 repro (the owner's real-machine rc): after the legit
/// managed oh-my-bash block, SIX consecutive copies of the moved-out
/// header + guard fragment, only the last carrying its `fi` — five
/// dangling `if`s, a syntax error on every startup. Every plugin verb
/// (the startup `sync --bootstrap` among them) must CONVERGE the file:
/// exactly one complete guard, inside the managed block, zero
/// moved-out sections, if/fi balanced file-wide — and then hold that
/// state byte-stably across further verb rounds.
/// THE niubash#324 repro, read-only edition (gate case 359.6): after
/// the canonical oh-my-bash block, SIX consecutive copies of the
/// moved-out header + guard fragment, only the last carrying its `fi`
/// -- five dangling `if`s, a syntax error at every startup. The write
/// era CONVERGED this file on every verb; the read-only era PRESERVES
/// it: every plugin verb round leaves the corrupt bytes identical,
/// fixes nothing, worsens nothing -- the repair is the user's
/// (migrate-rc reports; the doctor names the debris).
#[test]
fn corrupt_owner_rc_is_preserved_byte_identically_through_plugin_ops() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let origin = unique_temp_dir("i324-origin");
    write_omb_fixture(&origin);
    let box_ = sandbox("i324-converge");
    install(&origin);
    enable("git").expect("loader generation first");

    // The corrupt fixture: write-era block + 5 fi-less fragments + the
    // final complete copy (issue #324's exact shape).
    seed_legacy_block("oh-my-bash", OMB_BLOCK);
    let base = rc_text().trim_end().to_string();
    let mut corrupt = base.clone();
    for with_fi in [false, false, false, false, false, true] {
        corrupt.push('\n');
        corrupt.push_str(MIGRATED_USER_LINES_HEADER);
        corrupt.push('\n');
        corrupt.push_str(&moved_out_guard("oh-my-bash", with_fi));
    }
    fs::write(rc_file(), &corrupt).unwrap();
    let corrupt_bytes = fs::read(rc_file()).unwrap();
    let count = |needle: &str| rc_text().matches(needle).count();
    assert_eq!(count("moved out of a managed block"), 6, "{}", rc_text());
    let (opens, closes) = if_fi_balance(&rc_text());
    assert_eq!(opens - closes, 5, "five dangling ifs seeded: {}", rc_text());

    // Six rounds of the plugin verbs, sync/enable/disable alternating:
    // the rc stays byte-identical through every round.
    for _round in 0..6 {
        super::super::sync::sync_spec(super::super::sync::SyncOptions::default())
            .expect("sync");
        disable("git").expect("asset disable");
        enable("git").expect("asset enable");
        disable("oh-my-bash").expect("source disable");
        enable("oh-my-bash").expect("source enable");
        assert_eq!(
            fs::read(rc_file()).unwrap(),
            corrupt_bytes,
            "the corrupt rc is preserved through the verb round"
        );
    }
    super::super::sync::sync_spec(super::super::sync::SyncOptions::default())
        .expect("final sync");
    assert_eq!(
        fs::read(rc_file()).unwrap(),
        corrupt_bytes,
        "the corrupt rc is preserved by sync"
    );

    // The loader is still the working activation plane (the
    // double-execution guard keeps it off while the legacy markers
    // remain -- that is the correct transitional state).
    assert!(
        loader_section("oh-my-bash").contains("plugins=('git')"),
        "the loader generation carries the selection: {}",
        loader_text()
    );
    assert_eq!(
        count("moved out of a managed block"),
        6,
        "nothing was cleaned: the file is the user's"
    );

    // Fixed point: a further identical verb round changes nothing.
    super::super::sync::sync_spec(super::super::sync::SyncOptions::default()).unwrap();
    disable("git").unwrap();
    enable("git").unwrap();
    disable("oh-my-bash").unwrap();
    enable("oh-my-bash").unwrap();
    super::super::sync::sync_spec(super::super::sync::SyncOptions::default()).unwrap();
    assert_eq!(fs::read(rc_file()).unwrap(), corrupt_bytes, "fixed point");

    let _ = fs::remove_dir_all(&origin);
    let _ = fs::remove_dir_all(&box_.temp);
}

/// The healthy #176 shape (managed block + ONE moved-out section) must
/// never GROW across a plugin-verb loop: the section's guard copy is
/// niu debris, so the first verb converges it away (the complete guard
/// is re-rendered inside the block), and from then on the whole file
/// is byte-stable with its `fi` intact — the loop regression the issue
/// asks for.
/// The healthy #176 shape (legacy block + ONE moved-out section) must
/// never GROW across a plugin-verb loop. In the write era the verb
/// converged the debris; in the read-only era the whole file is simply
/// byte-stable from the first round -- no verb touches it.
#[test]
fn moved_out_guard_region_stays_byte_stable_across_verb_loops() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let origin = unique_temp_dir("i324-healthy");
    write_omb_fixture(&origin);
    let box_ = sandbox("i324-stable");
    install(&origin);
    enable("git").expect("loader generation first");
    seed_legacy_block("oh-my-bash", OMB_BLOCK);
    let base = rc_text().trim_end().to_string();
    let healthy = format!(
        "{base}\n{}\n{}",
        MIGRATED_USER_LINES_HEADER,
        moved_out_guard("oh-my-bash", true)
    );
    fs::write(rc_file(), &healthy).unwrap();
    let seeded = fs::read(rc_file()).unwrap();

    for _round in 0..6 {
        super::super::sync::sync_spec(super::super::sync::SyncOptions::default()).unwrap();
        disable("git").unwrap();
        enable("git").unwrap();
        disable("oh-my-bash").unwrap();
        enable("oh-my-bash").unwrap();
        assert_eq!(
            fs::read(rc_file()).unwrap(),
            seeded,
            "user-lines region byte-stable across the loop"
        );
    }
    let (opens, closes) = if_fi_balance(&rc_text());
    assert_eq!(opens, closes, "fi intact: {}", rc_text());

    let _ = fs::remove_dir_all(&origin);
    let _ = fs::remove_dir_all(&box_.temp);
}

/// Move, not copy (niubash#324): a user line that comes back INSIDE the
/// block (restore-from-backup, an old installer, a hand edit) and is
/// migrated a second time merges into the existing migrated section —
/// the pile never grows a duplicate section per verb.
/// Move, not copy (niubash#324), read-only edition: a user line that
/// sits inside the block AND in an existing migrated section is never
/// duplicated by a verb -- because no verb rewrites the file at all.
/// The pile stays exactly as the user left it.
#[test]
fn re_migrated_user_line_region_is_never_touched_again() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let origin = unique_temp_dir("i324-dedupe");
    write_omb_fixture(&origin);
    let box_ = sandbox("i324-dedupe");
    install(&origin);
    enable("git").expect("loader generation first");

    // The alias was already migrated out once; the SAME line is back
    // inside the legacy block.
    seed_legacy_block(
        "oh-my-bash",
        &format!(
            "plugins=('git')\nalias hh='history'\n. \"$OSH/oh-my-bash.sh\"\n{}\nalias hh='history'",
            MIGRATED_USER_LINES_HEADER
        ),
    );
    let seeded = fs::read(rc_file()).unwrap();

    enable("cargo").expect("the enable that would once have re-migrated");
    assert_eq!(fs::read(rc_file()).unwrap(), seeded, "rc untouched");
    let text = rc_text();
    assert_eq!(
        text.matches("moved out of a managed block").count(),
        1,
        "one migrated section, not one per verb: {text}"
    );
    assert_eq!(
        text.matches("alias hh='history'").count(),
        2,
        "the user's own copies, untouched: {text}"
    );
    assert!(
        loader_section("oh-my-bash").contains("aliases=('cargo')"),
        "{}",
        loader_text()
    );

    let _ = fs::remove_dir_all(&origin);
    let _ = fs::remove_dir_all(&box_.temp);
}

/// The conservative edge (niubash#324): a migrated section mixing
/// genuine user lines with guard debris is kept VERBATIM — whole
/// sections are dropped, never line-wise edits that could orphan a
/// user's own if/fi pair. Pure debris sections (the owner's file) go
/// entirely; user lines are never touched by the convergence.
#[test]
fn mixed_user_and_debris_pile_section_is_kept_verbatim() {
    let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let origin = unique_temp_dir("i324-mixed");
    write_omb_fixture(&origin);
    let box_ = sandbox("i324-mixed");
    install(&origin);
    enable("git").expect("canonical block first");

    let mixed_section = format!(
        "{}\nalias uu='uptime'\n{}",
        MIGRATED_USER_LINES_HEADER,
        moved_out_guard("oh-my-bash", false)
    );
    let seeded = format!("{}\n{}\n", rc_text().trim_end(), mixed_section);
    fs::write(rc_file(), &seeded).unwrap();

    enable("cargo").expect("a rewrite runs the normalizer");
    let text = rc_text();
    assert!(
        text.contains("alias uu='uptime'"),
        "the user line survives verbatim: {text}"
    );
    assert_eq!(
        text.matches("moved out of a managed block").count(),
        1,
        "the mixed section is kept, not dropped: {text}"
    );
    assert_eq!(text.matches("alias uu='uptime'").count(), 1, "{text}");

    let _ = fs::remove_dir_all(&origin);
    let _ = fs::remove_dir_all(&box_.temp);
}
