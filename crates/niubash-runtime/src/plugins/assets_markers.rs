use super::*;

/// Marker pair wrapping one managed block in `~/.niubashrc`. Managed lines
/// are rewritten by niu; everything outside the markers is the user's.
/// Source blocks and tool PATH blocks each carry their own marker kind —
/// `niu source` vs `niu tool` — so a tool id can never collide with a
/// source id's block and every managed block is surgically removable.
///
/// niubash#359: no verb WRITES these markers anymore (the generated
/// loader replaced the managed block), but the recognition stays: the
/// startup double-execution guard scans the user rc for them read-only,
/// `niu plugin migrate-rc` reports them, and the doctor names them.
pub(super) fn begin_marker(id: &str) -> String {
    format!("# >>> niu source {id} (managed by `niu plugin enable/disable`) >>>")
}

pub(super) fn end_marker(id: &str) -> String {
    format!("# <<< niu source {id} <<<")
}

/// Read-only recognition primitives for the migrate-rc/doctor surfaces
/// (`plugins::loader` scans the user rc with these). They expose what the
/// private spellings above render, with no write path anywhere.
pub fn begin_marker_for(id: &str) -> String {
    begin_marker(id)
}

pub fn end_marker_for(id: &str) -> String {
    end_marker(id)
}

/// True when the line is marker-shaped for `id`: an exact managed marker
/// or the near (hand-edited) decoration — anything bash would recognize
/// as this product's block vocabulary. Read-only classification.
pub fn is_legacy_marker_line(line: &str, id: &str) -> bool {
    let begin = begin_marker(id);
    let end = end_marker(id);
    line.trim() == begin || line.trim() == end
}

/// The distinct source ids whose marker-shaped lines the rc carries, in
/// first-appearance order.
pub fn legacy_marker_ids(lines: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in lines {
        if let Some(id) = marker_id(line) {
            if !out.iter().any(|existing| existing == id) {
                out.push(id.to_string());
            }
        }
    }
    out
}

/// Inclusive (start, stop) spans of exact marker pairs — the read-only
/// recognition primitive [`managed_block_spans`] exposes for the
/// migrate-rc/doctor surfaces.
pub fn managed_block_spans_public(
    lines: &[String],
    begin: &str,
    end: &str,
) -> anyhow::Result<Vec<(usize, usize)>> {
    managed_block_spans(lines, begin, end)
}

/// The same for near-marker (hand-edited) pairs.
pub fn near_marker_spans_public(
    lines: &[String],
    id: &str,
    begin: &str,
    end: &str,
) -> anyhow::Result<Vec<(usize, usize)>> {
    near_marker_spans(lines, id, begin, end)
}

/// The primary interactive rc file asset activation edits.
pub fn rc_file() -> PathBuf {
    shell_home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".niubashrc")
}

/// Theme assignments (`OSH_THEME=`/`BASH_IT_THEME=`, with or without
/// `export`) hand-written OUTSIDE any managed block (niubash#196). The
/// supported channel is the `theme` field of a `sources` entry in
/// `~/.niubash/plugins.json`; a hand-written rc line is rewritten away
/// when the managed block materializes, so callers can warn about it.
pub fn stray_theme_assignment_lines() -> Vec<String> {
    const THEME_VARS: [&str; 2] = ["OSH_THEME", "BASH_IT_THEME"];
    let Ok(text) = fs::read_to_string(rc_file()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut in_managed = false;
    for raw in text.lines() {
        let trimmed = raw.trim_start();
        if trimmed.starts_with("# >>> niu source ") {
            in_managed = true;
            continue;
        }
        if trimmed.starts_with("# <<< niu source ") {
            in_managed = false;
            continue;
        }
        if in_managed {
            continue;
        }
        let bare = trimmed.strip_prefix("export ").unwrap_or(trimmed);
        if THEME_VARS
            .iter()
            .any(|var| bare.starts_with(var) && bare.as_bytes().get(var.len()) == Some(&b'='))
        {
            out.push(trimmed.to_string());
        }
    }
    out
}
