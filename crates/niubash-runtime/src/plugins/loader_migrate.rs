/// One legacy managed block found in the user rc (read-only diagnosis).
#[derive(Debug, Clone, serde::Serialize)]
pub struct LegacyBlock {
    pub id: String,
    /// 1-based inclusive line range in the rc.
    pub start_line: usize,
    pub end_line: usize,
    /// False when the marker text drifted from the exact managed form
    /// (a hand edit) — the block still executes either way.
    pub exact: bool,
    /// Whether the spec (`plugins.json`) declares this source: a declared
    /// source's activation is carried by the loader generation; an
    /// undeclared one keeps living in the rc block alone until the user
    /// declares it.
    pub spec_declared: bool,
    pub end_missing: bool,
}

/// One line the startup double-execution guard trips on (CR F2: reported
/// with the SAME predicate the guard runs, so the diagnostics can never
/// call a held-off loader "clean").
#[derive(Debug, Clone, serde::Serialize)]
pub struct GuardTrip {
    /// 1-based rc line number of the tripping BEGIN marker.
    pub line: usize,
    pub text: String,
}

/// The result of `niu plugin migrate-rc` (design §4.1): what the rc
/// carries, what the loader now carries, and where the suggested
/// post-migration rc was written. The user rc itself is NEVER modified.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct MigrateReport {
    pub blocks: Vec<LegacyBlock>,
    /// Lines the startup guard trips on (marker pairs with executable
    /// content). Non-empty ⇒ the loader is held OFF regardless of `blocks`
    /// — the report must name these lines, never print "clean".
    pub guard_trips: Vec<GuardTrip>,
    /// Total rc line count scanned.
    pub rc_lines: usize,
    /// Whether a loader generation was published by this run (false when
    /// the on-disk generation already matched — idempotent).
    pub loader_published: bool,
    /// Ids the loader generation now carries.
    pub loader_ids: Vec<String>,
    /// Path of the suggested post-migration rc (`--diff`), when written.
    pub candidate_rc_path: Option<PathBuf>,
}

impl MigrateReport {
    /// True when the generated loader is (still) held off by the rc.
    pub fn loader_held_off(&self) -> bool {
        !self.guard_trips.is_empty()
    }
}

/// Scan for legacy managed blocks in the rc text: exact marker pairs per
/// id, plus the near-marker (hand-edited) shapes — everything bash would
/// still execute. Read-only and tolerant: a begin marker with no end
/// marker is REPORTED (`end_missing`), never an error — the diagnostic
/// must see the malformed state, not refuse to look at it.
pub fn scan_legacy_blocks(rc_text: &str) -> anyhow::Result<Vec<LegacyBlock>> {
    let lines: Vec<String> = rc_text.lines().map(str::to_string).collect();
    let ids = super::assets::legacy_marker_ids(&lines);
    let spec = super::spec::load_spec()?.unwrap_or_default();
    let mut out = Vec::new();
    for id in ids {
        let begin = super::assets::begin_marker_for(&id);
        let end = super::assets::end_marker_for(&id);
        // Tolerant: the exact/near span scanners error on a begin without
        // an end; the diagnostic degrades to the begin line instead.
        let exact =
            super::assets::managed_block_spans_public(&lines, &begin, &end).unwrap_or_default();
        let near =
            super::assets::near_marker_spans_public(&lines, &id, &begin, &end).unwrap_or_default();
        let mut spans = exact;
        for span in near {
            if !spans.contains(&span) {
                spans.push(span);
            }
        }
        spans.sort_unstable();
        if spans.is_empty() {
            // A begin marker id was seen but no pair resolved: a begin
            // without an end — the malformed state must be visible.
            if let Some(pos) = lines
                .iter()
                .position(|line| super::assets::is_legacy_marker_line(line, &id))
            {
                out.push(LegacyBlock {
                    id: id.clone(),
                    start_line: pos + 1,
                    end_line: pos + 1,
                    exact: lines[pos].trim() == begin,
                    spec_declared: spec_declared(&spec, &id),
                    end_missing: true,
                });
            }
            continue;
        }
        for (start, stop) in spans {
            out.push(LegacyBlock {
                id: id.clone(),
                start_line: start + 1,
                end_line: stop + 1,
                exact: lines.get(start).is_some_and(|line| line.trim() == begin),
                spec_declared: spec_declared(&spec, &id),
                end_missing: false,
            });
        }
    }
    out.sort_by_key(|a| a.start_line);
    Ok(out)
}

fn spec_declared(spec: &super::spec::PluginSpec, id: &str) -> bool {
    spec.entry_for_id(id).is_some()
}

/// `niu plugin migrate-rc` (design §4.1): the read-only migration
/// diagnostic. Scans the rc for legacy managed blocks, publishes the
/// candidate loader generation from the current manifest (validate-then-
/// atomic; the rc is NEVER written), optionally writes the suggested
/// post-migration rc under `~/.niubash/candidates/`, and records the
/// superseded markers so the double-execution guard is precise. The
/// removal of the old blocks stays the user's own edit — forever.
pub fn migrate_rc(
    rc_path: &std::path::Path,
    want_candidate: bool,
) -> anyhow::Result<MigrateReport> {
    let rc_text = match fs::read_to_string(rc_path) {
        Ok(text) => Some(text),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => {
            return Err(anyhow!(err)).with_context(|| format!("cannot read {}", rc_path.display()))
        }
    };
    let blocks = match &rc_text {
        Some(text) => scan_legacy_blocks(text)?,
        None => Vec::new(),
    };
    // CR F2: the "clean" verdict and the startup guard share ONE predicate.
    // A trip the id-anchored scan does not attribute (a near-shape pair for
    // an unknown id, say) is still reported — the guard's evidence IS the
    // report's evidence.
    let guard_trips: Vec<GuardTrip> = match &rc_text {
        Some(text) => guard_trip_lines(text)
            .into_iter()
            .map(|(line, trip_text)| GuardTrip {
                line,
                text: trip_text,
            })
            .collect(),
        None => Vec::new(),
    };
    let rc_lines = rc_text.as_ref().map(|t| t.lines().count()).unwrap_or(0);

    // Candidate loader generation from the current manifest (the same
    // generator the verbs run; failure keeps the last good generation).
    let loader_published = super::assets::regenerate_loader_generation()?;

    // Record every marker pair found as superseded (plus the canonical
    // pairs of every id the loader manages) so the guard knows exactly
    // what this generation replaced.
    let mut superseded: BTreeSet<String> = BTreeSet::new();
    for block in &blocks {
        superseded.insert(super::assets::begin_marker_for(&block.id));
        superseded.insert(super::assets::end_marker_for(&block.id));
    }
    // niubash#852: a loader that exists but cannot be read as text
    // is a corrupt managed state — fail the diagnostic honestly
    // (the same shape as an unreadable rc above) instead of folding
    // it into "no loader" and reporting `loader_ids: []` below as
    // if nothing were managed.
    let loader_text = match read_loader_text_diagnosed() {
        LoaderTextRead::Loaded(text) => text,
        LoaderTextRead::Missing => String::new(),
        LoaderTextRead::Unreadable(err) => {
            return Err(anyhow!(err)).with_context(|| {
                format!(
                    "the generated plugin loader exists but could not be read as text: {}",
                    loader_path().display()
                )
            })
        }
    };
    for section in parse_sections(&loader_text) {
        superseded.insert(super::assets::begin_marker_for(&section.id));
        superseded.insert(super::assets::end_marker_for(&section.id));
    }
    if !superseded.is_empty() {
        // Republish with the recorded markers folded into the header.
        let sections = parse_sections(&loader_text);
        let rendered = render_document(&sections, &superseded);
        publish(&rendered)?;
    }

    // Suggested post-migration rc: the user's bytes with the managed
    // blocks removed — written to the candidates directory, never to the
    // rc itself. The user reviews and applies it BY HAND.
    let candidate_rc_path = if want_candidate {
        if let Some(text) = &rc_text {
            if !blocks.is_empty() {
                let lines: Vec<&str> = text.lines().collect();
                let mut keep: Vec<usize> = Vec::new();
                for (index, _) in lines.iter().enumerate() {
                    let inside = blocks
                        .iter()
                        .any(|b| !b.end_missing && index + 1 >= b.start_line && index < b.end_line);
                    if !inside {
                        keep.push(index);
                    }
                }
                let mut suggested = String::new();
                let mut last = None;
                for index in keep {
                    // Collapse runs of blanks left behind by removals.
                    if lines[index].trim().is_empty() && last == Some(index - 1) {
                        continue;
                    }
                    suggested.push_str(lines[index]);
                    suggested.push('\n');
                    last = Some(index);
                }
                let dir = candidates_dir();
                fs::create_dir_all(&dir)?;
                let path = dir.join("rc-after-plugin-migration.niu");
                crate::path_utils::write_file_atomic(&path, suggested.as_bytes())?;
                Some(path)
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    // Reuse the diagnosed read above (niubash#852): re-reading here
    // through the folding `read_loader_text` could still turn a
    // loader that went unreadable mid-run into a silent empty list.
    let loader_ids: Vec<String> = parse_sections(&loader_text)
        .into_iter()
        .map(|s| s.id)
        .collect();
    if !blocks.is_empty() || !guard_trips.is_empty() {
        mark_legacy_hint_shown();
    }
    Ok(MigrateReport {
        blocks,
        guard_trips,
        rc_lines,
        loader_published,
        loader_ids,
        candidate_rc_path,
    })
}
