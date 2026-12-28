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
