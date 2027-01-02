/// Why the host does or does not load the generated loader this startup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartupDecision {
    /// Loader absent — nothing to load (no plugins have ever been managed).
    Missing,
    /// The rollback switch (`NIU_PLUGIN_LOADER=off`) disabled loading.
    OptedOut,
    /// The user rc still carries a superseded managed-block marker: the old
    /// block is the live activation path, and loading the loader too would
    /// execute the plugin set twice (gate case 359.8 — rather skip than
    /// double-execute).
    SupersededBlockPresent,
    /// Source the loader (before the user rc).
    Load,
    /// The loader text failed structural validation (niubash#586): a
    /// truncated or foreign file. It is NOT sourced — the host warns
    /// with the reason instead of executing unverified bytes.
    Invalid(String),
}

/// The pure startup decision (gate cases 359.8/359.9): opt-out switch
/// first, then the double-execution scan of the rc text, then structural
/// validation of the loader text (niubash#586), then plain loading.
/// `rc_text` is the file about to be sourced (the only file whose
/// execution could double with the loader); `None` = no rc file exists, so
/// there is nothing to scan and nothing to double with.
pub fn startup_decision(rc_text: Option<&str>, loader_text: Option<&str>) -> StartupDecision {
    let Some(text) = loader_text else {
        return StartupDecision::Missing;
    };
    if !loader_enabled_by_switch() {
        return StartupDecision::OptedOut;
    }
    if rc_text.is_some_and(rc_carries_superseded_markers) {
        return StartupDecision::SupersededBlockPresent;
    }
    // niubash#586: the loading contract at the top of this module
    // promises a truncated or foreign file is never sourced on the
    // strength of its filename alone. The publish path has always
    // gated on validate() (validate-then-atomic); the load path gates
    // on the same validate() here, in the one decision every surface
    // shares, so startup can never execute what publish would refuse
    // to write.
    match validate(text) {
        Ok(_) => StartupDecision::Load,
        Err(err) => StartupDecision::Invalid(err.to_string()),
    }
}

/// The double-execution guard's verdict and evidence, in ONE predicate that
/// every surface shares (gate case 359.8 + CR F2: the guard, migrate-rc and
/// the doctor must never disagree about whether the loader is held off).
///
/// The rc "trips" the guard — the loader stays OFF — in exactly two
/// situations, both "content that executes under a marker this product
/// wrote" (gate case 359.8, fail-safe direction):
///
/// 1. a managed-marker PAIR wraps executable content: a begin-shaped
///    comment line (`# >>> niu source …`, exact or near, any id — plus any
///    exact line the current loader generation recorded as superseded)
///    followed by a later end-shaped line, with a non-blank, non-comment
///    line between the two;
/// 2. an UNPAIRED begin (the write era's `end_missing` state) with ANY
///    executable line below it: both markers are bash comments, so the
///    block body below executes unconditionally — a missing end marker
///    cannot make the content inert, and niu cannot attribute the
///    following lines, so rather off than double-execute (CR F2-prime).
///
/// Everything that cannot execute stays inert: the single-line remark
/// (`# >>> niu source blocks were removed by hand … <<<`), a lone marker
/// followed only by comments and blanks, and comment-only pairs. Returns
/// the 1-based line number and text of each tripping BEGIN line (empty =
/// the loader may load).
///
/// Read-only by definition: this only looks at bytes the caller already
/// read. The direction is deliberately fail-safe (rather off than
/// double-execute, gate 359.8); the shared predicate is what keeps the
/// remedy visible — migrate-rc and the doctor report the very lines the
/// guard tripped on, never a "clean" verdict over a held-off loader.
pub fn guard_trip_lines(rc_text: &str) -> Vec<(usize, String)> {
    // A line participates in pairing when it is marker-shaped in ONE
    // direction: begin-shaped starts with `>>>` (after the comment strip),
    // end-shaped with `<<<`. A line carrying both decorations is
    // self-contained commentary (it cannot wrap content) and is ignored,
    // as is anything without the product's `niu source` vocabulary. Exact
    // lines the loader generation recorded as superseded participate too
    // (future-proofing: a wording a later generation superseded need not
    // match today's shape).
    let recorded: BTreeSet<String> = read_loader_text()
        .map(|text| recorded_superseded_markers(&text).into_iter().collect())
        .unwrap_or_default();
    let classify = |line: &str| -> Option<bool> {
        let trimmed = line.trim();
        if recorded.contains(trimmed) {
            let body = trimmed.trim_start_matches('#').trim_start();
            return Some(!body.starts_with("<<<"));
        }
        if !trimmed.starts_with('#') || !trimmed.contains("niu source") {
            return None;
        }
        // Begin shapes: `>>>` exact or the `>>` near form (the write era's
        // is_near_begin_marker); end shapes are always `<<<`.
        let body = trimmed.trim_start_matches('#').trim_start();
        if body.starts_with(">>") && !body.contains("<<<") {
            return Some(true);
        }
        if body.starts_with("<<<") && !body.contains(">>>") {
            return Some(false);
        }
        None
    };
    let executes = |line: &str| {
        let trimmed = line.trim();
        !trimmed.is_empty() && !trimmed.starts_with('#')
    };
    let lines: Vec<&str> = rc_text.lines().collect();
    let mut trips: Vec<(usize, String)> = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        if classify(lines[index]) == Some(true) {
            if let Some(stop) =
                (index + 1..lines.len()).find(|&i| classify(lines[i]) == Some(false))
            {
                let body_executes = lines[index + 1..stop].iter().any(|line| executes(line));
                if body_executes {
                    trips.push((index + 1, lines[index].trim().to_string()));
                }
                index = stop + 1;
                continue;
            }
            // CR F2-prime: an unpaired begin (the write era's `end_missing`
            // state) is still just a comment — but the block body BELOW it
            // executes unconditionally, and niu cannot attribute those
            // lines. Any executable line after it holds the loader off
            // (fail-safe, gate 359.8); only comments and blanks below keep
            // it inert. The id-anchored scan (migrate-rc/doctor) reports
            // the same line as an `end_missing` block for hand cleanup.
            if lines[index + 1..].iter().any(|line| executes(line)) {
                trips.push((index + 1, lines[index].trim().to_string()));
            }
        }
        index += 1;
    }
    trips
}

/// True when the double-execution guard holds the loader off for this rc
/// text (the shared [`guard_trip_lines`] predicate).
pub fn rc_carries_superseded_markers(rc_text: &str) -> bool {
    !guard_trip_lines(rc_text).is_empty()
}

/// Whether the one-time legacy-block migration hint should show right now
/// (design §4 mitigation): show once per marker situation, then record the
/// marker best-effort. Fails open (a failed marker write means the hint
/// may show again) and never writes anything outside `~/.niubash/`.
pub fn should_show_legacy_hint() -> bool {
    let path = hint_marker_path();
    if path.exists() {
        return false;
    }
    if fs::create_dir_all(generated_root()).is_ok() {
        let _ = fs::write(&path, "shown\n");
    }
    true
}

/// Record that the hint has been served (an explicit `niu plugin
/// migrate-rc` run also sets this — the user has been shown the way).
pub fn mark_legacy_hint_shown() {
    if fs::create_dir_all(generated_root()).is_ok() {
        let _ = fs::write(hint_marker_path(), "shown\n");
    }
}

/// The one-line migration notice for verb output: present when the user rc
/// still carries a superseded managed block (the loader generation the
/// verbs just updated is not the live path until the user removes the old
/// block). Read-only scan; `None` when the rc is clean.
pub fn migration_notice_if_needed() -> Option<String> {
    let rc = fs::read_to_string(super::assets::rc_file()).ok()?;
    if !rc_carries_superseded_markers(&rc) {
        return None;
    }
    Some(
        "note: your ~/.niubashrc still carries an old managed plugin block; the generated \
         loader stays OFF until you remove it — see: niu plugin migrate-rc"
            .to_string(),
    )
}
