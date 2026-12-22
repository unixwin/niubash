/// The rc's line ending: a CRLF rc stays CRLF (niubash#176 — the whole-file
/// rewrite used to flatten every line to LF, corrupting a mixed/rc-editors'
/// file). `str::lines()` strips the `\r`, so rejoining with the detected
/// terminator restores the file's own convention.
#[allow(dead_code)]
fn detect_eol(text: &str) -> &'static str {
    if text.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

/// Backups live where the setup wizard already puts them, so one retention
/// policy covers both writers.
fn rc_backup_dir() -> Option<PathBuf> {
    Some(shell_home_dir()?.join(".niubash").join("backups"))
}

const RC_BACKUP_KEEP: usize = 10;

/// Back the rc up before a plugin verb rewrites it (niubash#176: every verb
/// that writes the rc backs up, not only the setup wizard) and prune the
/// backup set to the most recent [`RC_BACKUP_KEEP`] files — the wizard's
/// era never cleaned them, so `~/.niubash/backups` grew without bound.
#[allow(dead_code)]
fn backup_rc() {
    let Some(dir) = rc_backup_dir() else {
        return;
    };
    let Ok(raw) = fs::read(rc_file()) else {
        return; // nothing on disk yet; the first write creates the rc
    };
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let _ = fs::write(dir.join(format!(".niubashrc.{nanos}.bak")), raw);
    prune_rc_backups(RC_BACKUP_KEEP);
}

/// Keep the newest `keep` `.niubashrc.*.bak` files (mtime, name as the
/// tiebreak); older ones are deleted.
#[allow(dead_code)]
fn prune_rc_backups(keep: usize) {
    let Some(dir) = rc_backup_dir() else {
        return;
    };
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    let mut backups: Vec<(std::time::SystemTime, PathBuf)> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(".niubashrc.") && name.ends_with(".bak"))
        })
        .map(|path| {
            let modified = fs::metadata(&path)
                .and_then(|meta| meta.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            (modified, path)
        })
        .collect();
    if backups.len() <= keep {
        return;
    }
    backups.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    for (_, path) in backups.into_iter().skip(keep) {
        let _ = fs::remove_file(path);
    }
}

/// The id token of a marker-ish comment line (`# >>> niu source <id> …`):
/// the whitespace word right after `niu source`, whatever the bracket
/// decorations around it look like.
fn marker_id(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    if !trimmed.starts_with('#') {
        return None;
    }
    let index = trimmed.find("niu source")? + "niu source".len();
    trimmed[index..]
        .split_whitespace()
        .next()
        .filter(|token| !token.is_empty())
}

/// A begin-marker-shaped comment whose text drifted from the exact managed
/// form (a hand edit, an older wording): `#` comment, `>>` decoration, the
/// right id — but not the exact marker (exact pairs are the normal path).
fn is_near_begin_marker(line: &str, id: &str, begin: &str) -> bool {
    let trimmed = line.trim();
    trimmed != begin
        && trimmed.starts_with('#')
        && trimmed
            .trim_start_matches('#')
            .trim_start()
            .starts_with(">>")
        && marker_id(trimmed) == Some(id)
}

/// Same for end markers (`<<<` decoration).
fn is_near_end_marker(line: &str, id: &str, end: &str) -> bool {
    let trimmed = line.trim();
    trimmed != end
        && trimmed.starts_with('#')
        && trimmed
            .trim_start_matches('#')
            .trim_start()
            .starts_with("<<<")
        && marker_id(trimmed) == Some(id)
}

/// Marker pairs whose text is *near* the managed form (niubash#176): a
/// begin marker missing its `>>>` tail or a stray indentation-aware edit.
/// Bash still sees the block's loader line (comments and all), so the stale
/// block EXECUTES — and a fresh exact block appended beside it made a
/// second, unmanaged, same-id activation. Near pairs are therefore spans
/// like any other (the write path repairs them); a near begin with no near
/// end is an error, the same policy as an exact begin with no end.
fn near_marker_spans(
    lines: &[String],
    id: &str,
    begin: &str,
    end: &str,
) -> anyhow::Result<Vec<(usize, usize)>> {
    let mut spans = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        if is_near_begin_marker(&lines[index], id, begin) {
            let stop = lines[index + 1..]
                .iter()
                .position(|line| line.trim() == end || is_near_end_marker(line, id, end))
                .map(|offset| index + 1 + offset)
                .ok_or_else(|| {
                    anyhow!(
                        "a hand-edited managed marker for '{id}' has no end marker — fix it to \
                         '{begin}' / '{end}' or remove the stale block"
                    )
                })?;
            spans.push((index, stop));
            index = stop + 1;
        } else {
            index += 1;
        }
    }
    Ok(spans)
}

/// The record (and its adapter's selection model) a marker pair belongs to,
/// for the managed-line classification below.
fn record_for_marker(
    marker: &str,
    registry: &[SourceRecord],
) -> Option<(SourceRecord, SelectionModel)> {
    let id = marker_id(marker)?;
    let record = registry.iter().find(|record| record.id == id)?;
    let model = adapter_for(&record.adapter)?.selection_model();
    Some((record.clone(), model))
}

/// Lines inside existing managed block(s) that the canonical rendering does
/// not carry AND that are not managed syntax: comments and blanks are
/// skipped, theme/array/loader lines are niu's to add or drop with the
/// spec (a dropped `plugins=('git')` line must NOT migrate out — the spec
/// dropped it), and anything else is a USER line that the naive replace
/// would silently drop (niubash#176).
fn foreign_body_lines(
    lines: &[String],
    spans: &[(usize, usize)],
    new_block: &str,
    managed: Option<&(SourceRecord, SelectionModel)>,
) -> Vec<String> {
    let canonical: std::collections::BTreeSet<String> = new_block
        .lines()
        .map(|line| line.trim().to_string())
        .collect();
    let (loader_lines, managed_prefixes): (std::collections::BTreeSet<String>, Vec<String>) =
        match managed {
            Some((record, model)) => {
                let adapter = adapter_for(&record.adapter);
                let loader = adapter
                    .map(|adapter| adapter.loader_snippet(record))
                    .unwrap_or_default();
                let loader_lines: std::collections::BTreeSet<String> =
                    loader.lines().map(|line| line.trim().to_string()).collect();
                let theme_var = match model {
                    SelectionModel::LoaderArrays { theme_var, .. }
                    | SelectionModel::EnabledDir { theme_var } => Some(*theme_var),
                    SelectionModel::WholeSource | SelectionModel::DirectFiles => None,
                };
                let mut prefixes = Vec::new();
                if let Some(var) = theme_var {
                    prefixes.push(format!("{var}="));
                }
                if let SelectionModel::LoaderArrays { arrays, .. } = model {
                    for (var, _) in arrays.iter() {
                        prefixes.push(format!("{var}="));
                    }
                }
                (loader_lines, prefixes)
            }
            None => (std::collections::BTreeSet::new(), Vec::new()),
        };
    let mut out = Vec::new();
    for (start, stop) in spans {
        for line in &lines[start + 1..*stop] {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if canonical.contains(trimmed) || loader_lines.contains(trimmed) {
                continue;
            }
            if managed_prefixes
                .iter()
                .any(|prefix| trimmed.starts_with(prefix.as_str()))
            {
                continue;
            }
            if let Some((_, SelectionModel::DirectFiles)) = managed {
                // The guarded per-file source lines are rendered structure:
                // guarded source lines rendered by this manager.
                if trimmed == "fi"
                    || trimmed.starts_with(". \"")
                    || trimmed.starts_with("if [ -f \"")
                {
                    continue;
                }
            }
            out.push(line.clone());
        }
    }
    out
}

const MIGRATED_USER_LINES_HEADER: &str =
    "# user lines moved out of a managed block by `niu plugin` (niu #176) — review and keep";

/// Any wording of the migration header niu ever wrote (niubash#324): the
/// stable prefix outlived the suffix edits, and section detection must
/// recognize the older spellings a corrupt rc still carries.
fn is_migrated_section_header(line: &str) -> bool {
    line.trim()
        .starts_with("# user lines moved out of a managed block by")
}

/// A line that always terminates a migrated-user-lines section: any managed
/// marker shape (exact or near, any id — niu's own block vocabulary never
/// appears inside a section body).
fn is_managed_marker_boundary(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with('#')
        && (trimmed
            .trim_start_matches('#')
            .trim_start()
            .starts_with(">>>")
            || trimmed
                .trim_start_matches('#')
                .trim_start()
                .starts_with("<<<"))
}

/// One drift-guard line (niubash#297's retired static snippet, id embedded
/// in the echo): the exact shapes older niu builds wrote inside managed
/// blocks. The guard itself is gone (niubash#647) and current sections
/// never carry it; a moved-out copy of these lines in the user area is
/// niu-authored debris that only this detector still recognizes — kept so
/// the migration below and the doctor can clean up after the retired
/// feature.
fn is_drift_guard_debris(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed == "fi"
        || trimmed
            == r#"_niu_drift="${NIU_PLUGIN_SOURCES_ROOT:-$HOME/.niubash/sources}/drifted-sources.txt""#
        || trimmed.starts_with("if [ -s \"$_niu_drift\" ]")
        || trimmed.starts_with("echo \"niubash plugin: source ")
        || trimmed == "unset _niu_drift"
        || trimmed.starts_with("# drift guard (static): `niu plugin sync` lists drifted ids")
}

/// Inclusive `(start, stop)` spans of the rc's migrated-user-lines sections:
/// a [`MIGRATED_USER_LINES_HEADER`] line plus the body up to (not
/// including) the next section header, any managed marker line, or EOF.
fn migrated_section_spans(lines: &[String]) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        if is_migrated_section_header(&lines[index]) {
            let mut stop = index;
            while stop + 1 < lines.len()
                && !is_migrated_section_header(&lines[stop + 1])
                && !is_managed_marker_boundary(&lines[stop + 1])
            {
                stop += 1;
            }
            // Trailing blank lines are separators, not section content.
            while stop > index && lines[stop].trim().is_empty() {
                stop -= 1;
            }
            spans.push((index, stop));
            index = stop + 1;
        } else {
            index += 1;
        }
    }
    spans
}

/// Strip niu-authored drift-guard debris out of the rc's migrated sections
/// (niubash#324): older builds' managed-block rewrites copied previously
/// moved-out content as fresh user lines, and the copy boundary recognized
/// the guard's closing `fi` as managed structure while migrating its
/// openers — leaving N dangling `if` fragments in the user area, a syntax
/// error on every startup. The debris is dead text by construction (the
/// guard is retired, niubash#647, and nothing renders it any more),
/// so a section whose every non-comment line is guard-shaped goes
/// entirely. A section mixing genuine user lines with debris is kept
/// VERBATIM — the user area is only ever edited whole-section here, never
/// line-wise (niubash#176: user lines are sacrosanct, and surgical edits
/// could orphan a user's own if/fi pair).
///
/// Returns the rewritten lines and how many sections disappeared.
fn normalize_migrated_sections(lines: Vec<String>) -> (Vec<String>, usize) {
    let spans = migrated_section_spans(&lines);
    if spans.is_empty() {
        return (lines, 0);
    }
    let mut dropped = Vec::new();
    for (start, stop) in spans {
        let mut has_debris = false;
        let mut all_debris = true;
        let mut index = start + 1;
        while index <= stop {
            let trimmed = lines[index].trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                index += 1;
                continue;
            }
            if is_drift_guard_debris(trimmed) {
                has_debris = true;
            } else {
                all_debris = false;
            }
            index += 1;
        }
        if has_debris && all_debris {
            dropped.push((start, stop));
        }
        // A section mixing user lines with debris is left verbatim: the
        // user area is only ever edited whole-section here, never line-wise
        // (niubash#176 — user lines are sacrosanct; the debris alongside
        // them is inert once the section keeps its user lines).
    }
    if dropped.is_empty() {
        return (lines, 0);
    }
    let mut out = Vec::with_capacity(lines.len());
    let mut cursor = 0;
    let mut removed = 0;
    for (start, stop) in dropped {
        out.extend(lines[cursor..start].iter().cloned());
        cursor = stop + 1;
        removed += 1;
        // Consume the section's own trailing separator blanks so a dropped
        // run of sections leaves no stacked blank lines behind (and no
        // user blank elsewhere is ever touched).
        while cursor < lines.len() && lines[cursor].trim().is_empty() {
            cursor += 1;
        }
    }
    out.extend(lines[cursor..].iter().cloned());
    (out, removed)
}

/// True when the rc on disk still carries moved-out drift-guard debris
/// (niubash#324) — reported read-only by the doctor (the write-era repair
/// paths are retired; the evidence is the product's job now, the fix is
/// the user's).
pub fn rc_has_migrated_debris() -> bool {
    let Ok(text) = fs::read_to_string(rc_file()) else {
        return false;
    };
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    let (_, removed) = normalize_migrated_sections(lines);
    removed > 0
}

/// Insert or replace a managed block in the rc file, creating the rc when
/// absent. Returns the rc path (for the outcome message) plus how many
/// existing marker pairs (exact or near-marker, see
/// [`near_marker_spans`]) were consumed: 0 = fresh append, 1 = in-place
/// replace, >1 = duplicate blocks collapsed into the one canonical block
/// (wt83 #175 — duplicates are an error state, and write repairs them).
///
/// niubash#176 guards on every rewrite: the rc is backed up first
/// ([`backup_rc`]), the file's own line endings are preserved, user lines
/// found inside the replaced block(s) are migrated out (with a stderr
/// warning) instead of silently dropped, and hand-edited near-marker blocks
/// are repaired rather than duplicated. niubash#324 adds: previously
/// migrated sections are normalized first (stale guard debris removed, the
/// owner-corrupt rc converges) and a newly migrated line that an existing
/// section already carries is merged into it, never copied again.
///
/// niubash#359: RETIRED from every verb path (rollback zone — see the
/// module-level note on [`apply_block`]).
#[allow(dead_code)]
fn write_managed_block(begin: &str, end: &str, block: &str) -> anyhow::Result<(PathBuf, usize)> {
    let path = rc_file();
    let raw = fs::read_to_string(&path).ok();
    let eol = raw.as_deref().map(detect_eol).unwrap_or("\n");
    let lines: Vec<String> = raw
        .as_deref()
        .map(|text| text.lines().map(str::to_string).collect())
        .unwrap_or_else(|| {
            vec!["# Niubash interactive rc - edited by you and `niu plugin`.".to_string()]
        });
    // niubash#324: normalize BEFORE the span scan (dropped sections shift
    // indices), and remember the surviving sections' lines — a migrated
    // line they already carry must not be appended a second time.
    let (mut lines, debris_removed) = normalize_migrated_sections(lines);
    if debris_removed > 0 {
        eprintln!(
            "warning: removed {debris_removed} stale moved-out drift-guard remnant(s) left by \
             an older niu (niu #324) — the drift guard itself is retired (niubash#647); nothing reads these lines"
        );
    }
    let pile_lines: std::collections::BTreeSet<String> = migrated_section_spans(&lines)
        .iter()
        .flat_map(|(start, stop)| lines[*start + 1..=*stop].iter().cloned())
        .map(|line| line.trim().to_string())
        .collect();
    let block_lines: Vec<String> = block.lines().map(str::to_string).collect();
    let id = marker_id(begin).unwrap_or_default().to_string();
    let mut spans = managed_block_spans(&lines, begin, end)?;
    let near = near_marker_spans(&lines, &id, begin, end)?;
    let mut repaired_near = false;
    for span in near {
        if !spans.contains(&span) {
            spans.push(span);
            repaired_near = true;
        }
    }
    spans.sort_unstable();
    if repaired_near {
        eprintln!(
            "warning: repaired a hand-edited managed marker block for '{id}' (its marker text \
             was not the exact managed form)"
        );
    }
    let managed = record_for_marker(begin, &read_source_registry());
    // niubash#324 (move, not copy): a line an existing migrated section
    // already carries is NOT migrated again — the pile keeps one copy under
    // its header and the in-block copy leaves with this rewrite, so the
    // user area never grows a duplicate section per verb.
    let mut foreign = foreign_body_lines(&lines, &spans, block, managed.as_ref());
    foreign.retain(|line| !pile_lines.contains(line.trim()));
    let consumed = spans.len();
    let mut insert_after_block = lines.len();
    match spans.as_slice() {
        [] => {
            if !lines.is_empty() && !lines.last().is_some_and(|line| line.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.extend(block_lines);
        }
        [(start, stop)] => {
            insert_after_block = start + block_lines.len();
            lines.splice(*start..=*stop, block_lines);
        }
        many => {
            // Repair: drop every pair after the first (descending, so the
            // first span's indices hold), then splice the canonical block
            // into the first span.
            for (start, stop) in many.iter().skip(1).rev() {
                lines.drain(*start..=*stop);
            }
            let (first_start, first_stop) = many[0];
            insert_after_block = first_start + block_lines.len();
            lines.splice(first_start..=first_stop, block_lines);
        }
    }
    if !foreign.is_empty() {
        eprintln!(
            "warning: moved {} user line(s) out of the managed '{id}' block — they are now \
             right below it; review and keep what you need",
            foreign.len()
        );
        let mut migrated = vec![MIGRATED_USER_LINES_HEADER.to_string()];
        migrated.extend(foreign);
        let at = insert_after_block.min(lines.len());
        lines.splice(at..at, migrated);
    }
    let mut text = lines.join(eol);
    text.push_str(eol);
    if Some(text.as_str()) != raw.as_deref() {
        backup_rc();
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // niubash#304: the rewrite swaps in through a same-dir temp + replace
    // rename, so a concurrent reader (a `sed`/pipe run against the rc)
    // never observes the truncate-in-place window a bare fs::write opens.
    crate::path_utils::write_file_atomic(&path, text.as_bytes())?;
    Ok((path, consumed))
}

/// Remove EVERY managed marker pair (exact or near-marker, see
/// [`near_marker_spans`]) for (begin, end); returns how many pairs were
/// removed (wt83 #175 — disable must leave zero residue, not drop the
/// first block and strand the duplicates). User lines inside the removed
/// block(s) are migrated out with a warning, never silently dropped
/// (niubash#176); the rc is backed up before the rewrite.
///
/// niubash#359: RETIRED from every verb path (rollback zone — see the
/// module-level note on [`apply_block`]).
#[allow(dead_code)]
fn remove_managed_block(begin: &str, end: &str) -> anyhow::Result<usize> {
    let path = rc_file();
    let Ok(text) = fs::read_to_string(&path) else {
        return Ok(0);
    };
    let eol = detect_eol(&text);
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    // niubash#324: normalize the migrated sections BEFORE the span scan
    // (dropped debris shifts indices) — an already-corrupt rc converges on
    // the removal path too, even when this verb has no block to remove.
    let (lines, debris_removed) = normalize_migrated_sections(lines);
    if debris_removed > 0 {
        eprintln!(
            "warning: removed {debris_removed} stale moved-out drift-guard remnant(s) left by \
             an older niu (niu #324) — the drift guard itself is retired (niubash#647); nothing reads these lines"
        );
    }
    // Same move-not-copy dedupe as the write path (niubash#324): lines an
    // existing migrated section carries are never re-inserted.
    let pile_lines: std::collections::BTreeSet<String> = migrated_section_spans(&lines)
        .iter()
        .flat_map(|(start, stop)| lines[*start + 1..=*stop].iter().cloned())
        .map(|line| line.trim().to_string())
        .collect();
    let id = marker_id(begin).unwrap_or_default().to_string();
    let mut spans = managed_block_spans(&lines, begin, end)?;
    for span in near_marker_spans(&lines, &id, begin, end)? {
        if !spans.contains(&span) {
            spans.push(span);
        }
    }
    spans.sort_unstable();
    if spans.is_empty() {
        if debris_removed > 0 {
            // No block to remove, but the normalization repaired the rc:
            // persist it through the same backup + atomic swap.
            backup_rc();
            let mut joined = lines.join(eol);
            joined.push_str(eol);
            crate::path_utils::write_file_atomic(&path, joined.as_bytes())?;
        }
        return Ok(0);
    }
    // Recognized managed lines for the removal path: the canonical
    // rendering of the block's own parsed state, plus managed-syntax
    // classification. Without it, every body line (loader lines included)
    // would look "foreign" — removal must migrate USER lines only, and an
    // unresolvable record conservatively migrates nothing.
    let registry = read_source_registry();
    let managed = record_for_marker(begin, &registry);
    let mut foreign = match &managed {
        Some((record, model)) => {
            let rendered = adapter_for(&record.adapter).map(|_adapter| {
                let state = managed_state(&record.id, model, &record.id);
                render_block(record, model, &state)
            });
            match &rendered {
                Some(rendered) => {
                    foreign_body_lines(&lines, &spans, rendered, Some(managed.as_ref().unwrap()))
                }
                None => Vec::new(),
            }
        }
        None => Vec::new(),
    };
    foreign.retain(|line| !pile_lines.contains(line.trim()));
    let first_start = spans[0].0;
    let mut rewritten: Vec<String> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if spans
            .iter()
            .any(|(start, stop)| index >= *start && index <= *stop)
        {
            continue;
        }
        if index == first_start && !foreign.is_empty() {
            eprintln!(
                "warning: moved {} user line(s) out of the managed '{id}' block being removed — \
                 they are kept above this spot; review and delete what you no longer need",
                foreign.len()
            );
            rewritten.push(MIGRATED_USER_LINES_HEADER.to_string());
            rewritten.extend(foreign.iter().cloned());
        }
        rewritten.push(line.clone());
    }
    let mut joined = rewritten.join(eol);
    joined.push_str(eol);
    backup_rc();
    // niubash#304: same atomic swap as the insert path — no truncate window.
    crate::path_utils::write_file_atomic(&path, joined.as_bytes())?;
    Ok(spans.len())
}
