use super::*;

/// The theme question's outcome. `Keep` writes no theme lines, mirroring
/// whatever is already active (product defaults on a fresh install).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ThemePick {
    Keep,
    External { name: String, source_id: String },
}

/// One theme in the wizard gallery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ThemeGalleryEntry {
    pub name: String,
    pub source_id: String,
    pub adapter: String,
}

/// The theme gallery: themes from installed external plugin-manager
/// sources (oh-my-bash), sorted by name. The built-in/user TOML theme
/// layers are retired with the plugin stack (niubash#145).
#[derive(Debug, Clone)]
pub(super) struct ThemeGallery {
    pub(super) entries: Vec<ThemeGalleryEntry>,
}

pub(super) fn theme_gallery() -> ThemeGallery {
    let mut external: Vec<ThemeGalleryEntry> = crate::plugins::sources::source_theme_entries()
        .into_iter()
        .map(|entry| ThemeGalleryEntry {
            name: entry.name,
            source_id: entry.source_id,
            adapter: entry.adapter_display,
        })
        .collect();
    // Sort by (name, source priority, source id), then keep the FIRST entry
    // per name. The priority tier is the fix for the journey's J5 gap
    // (run-13, 2026-10-04): with several frameworks installed, both may ship
    // a same-named theme (powerline-multiline exists in oh-my-bash AND
    // bash-it) and the old plain-name sort kept whichever the registry
    // happened to list first — silently routing the pick through the other
    // framework's adapter. Resolution now follows the product's framework
    // order: oh-my-bash is niu's primary external framework (the base of
    // every built-in collection, the rc template's default theme channel),
    // so a shared name activates through ITS native loader; every other
    // source follows alphabetical tie-break so the gallery stays
    // deterministic regardless of registry order.
    external.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| {
                crate::plugins::sources::primary_theme_source_rank(&a.source_id).cmp(
                    &crate::plugins::sources::primary_theme_source_rank(&b.source_id),
                )
            })
            .then_with(|| a.source_id.cmp(&b.source_id))
    });
    let mut seen = BTreeSet::new();
    external.retain(|entry| seen.insert(entry.name.to_ascii_lowercase()));
    ThemeGallery { entries: external }
}

/// The theme question itself: option 0 is Skip — described by whatever
/// `current` is — then one row per gallery entry with a live preview. Q1
/// and the post-install pick (owner ruling 2026-10-03) share this exact
/// presentation, so both land in the rc through the same ThemePick path.
/// `None` = Ctrl-C.
///
/// The live preview (niubash#170) renders the highlighted theme's real PS1
/// in the pane below the menu: a child `niu` sources the theme's managed
/// block in a sandboxed environment and the ready bytes are painted here —
/// the same [`crate::plugins::theme_preview::GalleryPreviews`] cache the
/// `niu plugin ui` theme section uses. The callback stays synchronous: the
/// Measure pass answers from constants (no renders), a Draw pass starts the
/// theme's render lazily and reads the cache (or the bounded placeholder).
pub(super) fn ask_theme_question(
    io: &mut WizardIo,
    t: &Lang,
    gallery: &ThemeGallery,
    current: &ThemePick,
) -> Option<ThemePick> {
    use crate::interactive_menu::PreviewPhase;
    use crate::plugins::theme_preview::{GalleryPreviews, PreviewState, RENDERING_PLACEHOLDER};

    let mut options = vec![match current {
        ThemePick::Keep => t.tr("Skip - keep my current theme").to_string(),
        pick @ ThemePick::External { .. } => format!(
            "{} ({})",
            t.tr("Skip - keep my current theme"),
            describe_theme_pick(pick, *t)
        ),
    }];
    for entry in &gallery.entries {
        options.push(entry.name.clone());
    }
    let theme_refs: Vec<&str> = options.iter().map(String::as_str).collect();
    let previews = GalleryPreviews::new();
    let preview = move |phase: PreviewPhase, i: usize| -> Vec<String> {
        match phase {
            // Layout sweep: constants only — never start a render per option.
            PreviewPhase::Measure => GalleryPreviews::measure_placeholder(),
            PreviewPhase::Draw if i == 0 => match current {
                ThemePick::Keep => vec![t.tr("current look unchanged").to_string()],
                pick => vec![format!(
                    "{} {}",
                    t.tr("keep"),
                    describe_theme_pick(pick, *t)
                )],
            },
            PreviewPhase::Draw => {
                let entry = &gallery.entries[i - 1];
                // Queue the next neighbor so arrow-key browsing finds its
                // preview already rendered (never waits, niubash#170).
                if let Some(next) = gallery.entries.get(i) {
                    previews.prefetch(&next.source_id, &next.name);
                }
                let mut lines = vec![format!("{} · {}", entry.name, entry.adapter)];
                // Zero grace: the callback must be instant — a fast arrow
                // walk pays this per key. The menu's async pane pickup
                // repaints when the render lands.
                lines.extend(
                    match previews.state_for(
                        &entry.source_id,
                        &entry.name,
                        std::time::Duration::ZERO,
                    ) {
                        PreviewState::Ready(prompt_lines) => prompt_lines,
                        PreviewState::Rendering => vec![t.tr(RENDERING_PLACEHOLDER).to_string()],
                        PreviewState::Unavailable(reason) => {
                            vec![format!("{}{reason})", t.tr("(preview unavailable: "))]
                        }
                    }
                    .into_iter()
                    .take(crate::plugins::theme_preview::MAX_PREVIEW_LINES),
                );
                lines
            }
        }
    };
    let hint =
        t.tr("  │  external themes from your installed plugin sources; Skip changes nothing");
    let idx = io.choice_preview(
        t.tr("  \u{1f3a8}  Pick a theme"),
        0,
        &theme_refs,
        hint,
        &preview,
    )?;
    if idx > 0 {
        let entry = &gallery.entries[idx - 1];
        return Some(ThemePick::External {
            name: entry.name.clone(),
            source_id: entry.source_id.clone(),
        });
    }
    Some(ThemePick::Keep)
}

/// The freshly installed sources that can bear themes: tree present, and
/// their adapter lists at least one theme asset (`asset_kinds` carries
/// `SourceAssetKind::as_str()` values — "theme"). Only these trigger the
/// post-install gallery offer; bash-completion and friends stay out of it.
pub(super) fn theme_bearing_installed_sources(installed: &[String]) -> Vec<String> {
    crate::plugins::sources::list_sources()
        .into_iter()
        .filter(|status| installed.contains(&status.record.id))
        .filter(|status| !status.missing)
        .filter(|status| status.asset_kinds.iter().any(|kind| kind == "theme"))
        .map(|status| status.record.id)
        .collect()
}

/// Whether the post-install theme question applies to a collection apply
/// (`None` = no collection, Skip, or an apply that failed — ask nothing).
pub(super) fn post_install_theme_candidates(collection: Option<&CollectionJournal>) -> Vec<String> {
    let Some(collection) = collection else {
        return Vec::new();
    };
    theme_bearing_installed_sources(&collection.sources)
}

/// Run the post-install flow: the theme gallery built from the freshly
/// installed sources. On a pick the rc is rewritten through the same
/// [`write_rc_and_mark_done`] path as a Q1 pick — under create-only the
/// slot is occupied by then (the Apply write just created the rc, or it
/// pre-existed), so the theme-ful proposal parks as the candidates
/// sample, and the caller folds the returned `(name, source_id, parked
/// sample)` into the journal so the undo receipt covers that sample
/// too (niubash#1077).
///
/// Returns `None` when nothing changed (skipped, no gallery). Ctrl-C
/// after Apply does NOT cancel the wizard: state was already written, so
/// the run still lands on the finish screen with its undo receipts — the
/// flow prints a skip note instead.
pub(super) fn run_post_install_theme_pick(
    io: &mut WizardIo,
    lang: Lang,
    home: &std::path::Path,
    fresh_ids: &[String],
    cfg: &mut WizardConfig,
) -> Option<(String, String, Option<PathBuf>)> {
    let t = lang;
    let gallery = theme_gallery();
    if gallery.entries.is_empty() {
        println!();
        println!(
            "  {}",
            fill(
                t.tr("no themes appeared from {} — pick later with `niu plugin enable <theme>`"),
                &[&fresh_ids.join(", ")]
            )
        );
        return None;
    }

    // The rc the wizard wrote at Apply time has no theme block, so the
    // "current" the Skip option describes is the default look.
    match ask_theme_question(io, &t, &gallery, &ThemePick::Keep) {
        Some(ThemePick::External { name, source_id }) => {
            cfg.theme = name.clone();
            cfg.theme_source_id = Some(source_id.clone());
            // Same write path as a Q1 pick: the guarded activation block
            // lands through generate_rc/write_rc_and_mark_done, so undo
            // (`niu plugin disable <theme>`) and rollback cover it. The
            // write's outcome is NOT discarded (niubash#1077): against
            // the now-occupied slot it parks the theme-ful proposal as
            // the candidates sample, and that sample is part of this
            // run's writes — the caller folds it into the journal.
            let parked_sample = match write_rc_and_mark_done(home, cfg, lang) {
                Ok(RcWrite::ExistingKept(sample)) => Some(sample),
                _ => None,
            };
            // And the spec claim moves with it (niubash#168) — same reason
            // as the Q1 path: rc and spec must not disagree about who owns
            // the theme.
            record_theme_pick_in_spec(&ThemePick::External {
                name: name.clone(),
                source_id: source_id.clone(),
            });
            Some((name, source_id, parked_sample))
        }
        Some(ThemePick::Keep) => None,
        None => {
            println!();
            println!(
                "  \u{23ed}\u{fe0f}  {}",
                t.tr("Theme pick skipped — this run's summary follows")
            );
            None
        }
    }
}

/// Short human description of a theme pick ("classic", "robbyrussell ·
/// oh-my-bash").
pub(super) fn describe_theme_pick(pick: &ThemePick, t: Lang) -> String {
    match pick {
        ThemePick::Keep => t.tr("default").to_string(),
        ThemePick::External { name, source_id } => format!("{name} · {source_id}"),
    }
}

/// The theme that is active right now: the assignment in the generated
/// plugin loader (the #359 activation plane — the wizard-managed pick
/// lives in `~/.niubash/generated/plugins.niu` since the rc stopped
/// carrying activation content) overridden by a hand-set theme line in
/// the existing rc (`OSH_THEME` marks an oh-my-bash pick, `BASH_IT_THEME`
/// a bash-it pick). The LAST assignment in load order wins, and the host
/// sources the loader BEFORE the user rc, so the scan runs loader-first
/// and an rc line lands last: a hand-set rc theme keeps naming the pick
/// the same way it wins at source time. Used so "Skip — keep my current
/// theme" is honest and side-effect free.
pub(super) fn current_theme_pick(home: &std::path::Path) -> ThemePick {
    let loader_text =
        std::fs::read_to_string(crate::plugins::loader::generated_root().join("plugins.niu")).ok();
    let rc_text = std::fs::read_to_string(home.join(PRIMARY_RC_FILE)).ok();
    // The native NIU_THEME channel is retired (niubash#145); only the
    // external theme variables identify an active pick — each through its
    // own framework's section (loader) or hand-set line (rc).
    let mut active: Option<(String, String)> = None;
    for text in [loader_text, rc_text] {
        let Some(text) = text else { continue };
        for raw in text.lines() {
            let line = raw.trim().strip_prefix("export ").unwrap_or(raw).trim();
            for (var, source_id) in [("OSH_THEME", "oh-my-bash"), ("BASH_IT_THEME", "bash-it")] {
                if let Some(rest) = line.strip_prefix(var).and_then(|r| r.strip_prefix('=')) {
                    let value = rest.trim().trim_matches('\'').trim_matches('"');
                    if !value.is_empty() {
                        active = Some((value.to_string(), source_id.to_string()));
                    }
                }
            }
        }
    }
    match active {
        Some((name, source_id)) => ThemePick::External { name, source_id },
        None => ThemePick::Keep,
    }
}

/// Record an external theme pick in the plugin spec (niubash#168) and
/// publish the loader generation for it (niubash#359): the spec entry must
/// carry the same ownership as the pick, or every later `niu plugin sync`
/// re-materializes the stale claim and reverts the pick — and since the rc
/// carries no activation content anymore, the pick only takes effect when
/// the generated loader is republished. Failures are printed, never fatal —
/// the reconciliation pre-pass can still heal a missed claim on the next
/// sync, and a failed publish keeps the last good generation.
pub(super) fn record_theme_pick_in_spec(pick: &ThemePick) {
    let ThemePick::External { name, source_id } = pick else {
        return;
    };
    if let Err(err) = crate::plugins::assets::claim_theme(source_id, name) {
        println!("  \u{26a0}\u{fe0f}  could not record the theme pick in the plugin spec: {err:#}");
        return;
    }
    if let Err(err) = crate::plugins::sync::sync_spec(crate::plugins::sync::SyncOptions::default())
    {
        println!("  \u{26a0}\u{fe0f}  could not publish the plugin loader generation: {err:#}");
    }
}
