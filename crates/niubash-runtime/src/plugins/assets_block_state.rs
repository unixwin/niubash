// Managed rc block parsing, rendering, and span/state helpers.
// Included from `plugins/assets.rs` (niubash#894 split).

// ── Managed rc block ─────────────────────────────────────────────────────────

/// Parsed activation state inside one managed block.
#[derive(Debug, Clone, Default)]
struct BlockState {
    theme: Option<String>,
    arrays: BTreeSet<&'static str>,
    array_items: Vec<(String, Vec<String>)>,
    /// DirectFiles: tree-relative paths of enabled files.
    files: Vec<String>,
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r#"'\''"#))
}

/// Parse a block body back into state. Only understands the lines this
/// module writes (single-quoted words); anything unrecognized is ignored
/// and will be re-rendered canonically on the next write.
fn parse_block(body: &str, model: &SelectionModel, record_id: &str) -> BlockState {
    const NO_ARRAYS: &[(&str, SourceAssetKind)] = &[];
    let (theme_var, arrays) = match model {
        SelectionModel::LoaderArrays { arrays, theme_var } => (Some(*theme_var), *arrays),
        SelectionModel::EnabledDir { theme_var } => (Some(*theme_var), NO_ARRAYS),
        SelectionModel::WholeSource | SelectionModel::DirectFiles => (None, NO_ARRAYS),
    };
    let mut state = BlockState::default();
    if let SelectionModel::DirectFiles = model {
        let prefix =
            format!(". \"${{NIU_PLUGIN_SOURCES_ROOT:-$HOME/.niubash/sources}}/{record_id}/");
        for raw in body.lines() {
            let line = raw.trim();
            if let Some(rest) = line.strip_prefix(&prefix) {
                if let Some(relative) = rest.strip_suffix('"') {
                    if !relative.is_empty() && !state.files.iter().any(|f| f == relative) {
                        state.files.push(relative.to_string());
                    }
                }
            }
        }
        return state;
    }
    for raw in body.lines() {
        let line = raw.trim();
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        if let Some(inner) = value
            .strip_prefix('(')
            .and_then(|v| v.strip_suffix(')'))
            .map(str::trim)
        {
            // Array assignment: plugins=('a' 'b')
            let items = split_quoted_words(inner);
            if let Some((var, _)) = arrays.iter().find(|(var, _)| *var == name) {
                match state
                    .array_items
                    .iter_mut()
                    .find(|(existing, _)| existing == var)
                {
                    Some((_, list)) => list.extend(items),
                    None => {
                        state.arrays.insert(var);
                        state.array_items.push((var.to_string(), items));
                    }
                }
            }
        } else if Some(name) == theme_var {
            // Theme assignment: OSH_THEME='name'
            let trimmed = value.trim_matches('\'').trim_matches('"');
            state.theme = (!trimmed.is_empty()).then(|| trimmed.to_string());
        }
    }
    state
}

/// Split `'a' 'b' 'c'` into words (the exact form this module writes,
/// including `'\''`-escaped quotes inside a word).
fn split_quoted_words(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut words = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        // Skip separators between words.
        while index < chars.len() && chars[index].is_whitespace() {
            index += 1;
        }
        if index >= chars.len() {
            break;
        }
        if chars[index] != '\'' {
            // Not a form we write (hand-edited); skip the token entirely.
            while index < chars.len() && !chars[index].is_whitespace() {
                index += 1;
            }
            continue;
        }
        index += 1; // opening quote
        let mut word = String::new();
        let mut closed = false;
        while index < chars.len() {
            let ch = chars[index];
            if ch == '\'' {
                // `'\''` keeps a literal quote inside the word.
                if index + 2 < chars.len()
                    && chars[index + 1] == '\\'
                    && chars[index + 2] == '\''
                    && index + 3 < chars.len()
                    && chars[index + 3] == '\''
                {
                    word.push('\'');
                    index += 4;
                    continue;
                }
                index += 1; // closing quote
                closed = true;
                break;
            }
            word.push(ch);
            index += 1;
        }
        if closed {
            words.push(word);
        } else {
            break; // unterminated word (hand-edited); stop parsing
        }
    }
    words
}

/// Render a managed block: theme line, selection arrays (or per-file
/// guarded source lines for DirectFiles), then the adapter's guarded
/// loader snippet, wrapped in markers.
///
/// niubash#359: this writer shape is RETIRED from every verb path (the
/// generated loader replaces the managed block; see
/// [`render_block_body`] + `plugins::loader`). The function stays as the
/// code-level rollback shape (design §4.3) and for the read-side helpers
/// that recognize what old rcs still carry. The 359.12 structure ratchet
/// pins that no verb can reach it.
fn render_block(record: &SourceRecord, model: &SelectionModel, state: &BlockState) -> String {
    format!(
        "{}\n{}{}\n",
        begin_marker(&record.id),
        render_block_body(record, model, state),
        end_marker(&record.id)
    )
}

/// The body of one source's activation block — theme line, selection
/// arrays (or per-file guarded source lines for DirectFiles), then the
/// adapter's guarded loader snippet. This exact
/// byte stream used to sit between a managed block's markers in the user
/// rc; since niubash#359 it is the body of a section in the generated
/// loader (`plugins::loader`), unchanged in content, changed in position.
fn render_block_body(record: &SourceRecord, model: &SelectionModel, state: &BlockState) -> String {
    let adapter = adapter_for(&record.adapter).expect("adapter for a rendered block");
    let mut body = String::new();
    let theme_var = match model {
        SelectionModel::LoaderArrays { theme_var, .. } => Some(*theme_var),
        SelectionModel::EnabledDir { theme_var } => Some(*theme_var),
        SelectionModel::WholeSource | SelectionModel::DirectFiles => None,
    };
    if let (Some(var), Some(theme)) = (theme_var, &state.theme) {
        body.push_str(&format!("{}={}\n", var, shell_quote(theme)));
    }
    if let SelectionModel::LoaderArrays { arrays, .. } = model {
        for (var, _) in arrays.iter() {
            if let Some((_, items)) = state
                .array_items
                .iter()
                .find(|(existing, _)| existing == var)
            {
                if !items.is_empty() {
                    let quoted: Vec<String> = items.iter().map(|i| shell_quote(i)).collect();
                    body.push_str(&format!("{}=({})\n", var, quoted.join(" ")));
                }
            }
        }
    }
    if let SelectionModel::DirectFiles = model {
        let base = format!(
            "${{NIU_PLUGIN_SOURCES_ROOT:-$HOME/.niubash/sources}}/{}",
            record.id
        );
        let mut files = state.files.clone();
        files.sort();
        files.dedup();
        for file in files {
            let path = format!("{base}/{file}");
            body.push_str(&format!("if [ -f \"{path}\" ]; then\n  . \"{path}\"\nfi\n"));
        }
    }
    let loader = adapter.loader_snippet(record);
    if !loader.is_empty() {
        body.push_str(&loader);
    }
    body
}

/// Every inclusive `(start, stop)` line span of a managed marker pair, in
/// file order (wt83 #175: every block operation scans ALL pairs — the
/// first-pair-only scan is what let a duplicate block keep loading after a
/// "successful" disable). A begin marker with no end marker is an error,
/// never a silent skip: the malformed block keeps executing at every
/// startup, so the caller must see the failure.
fn managed_block_spans(
    lines: &[String],
    begin: &str,
    end: &str,
) -> anyhow::Result<Vec<(usize, usize)>> {
    let mut spans = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        if lines[index].trim() == begin {
            let stop = lines[index + 1..]
                .iter()
                .position(|line| line.trim() == end)
                .map(|offset| index + 1 + offset)
                .ok_or_else(|| {
                    anyhow!("rc block starting at '{begin}' has no end marker '{end}'")
                })?;
            spans.push((index, stop));
            index = stop + 1;
        } else {
            index += 1;
        }
    }
    Ok(spans)
}

fn rc_block_lines() -> anyhow::Result<Vec<String>> {
    let text = fs::read_to_string(rc_file())?;
    Ok(text.lines().map(str::to_string).collect())
}

/// Read one managed block *including* markers (for change detection).
fn managed_block_text(id: &str) -> Option<String> {
    let lines = rc_block_lines().ok()?;
    let begin = begin_marker(id);
    let end = end_marker(id);
    let (start, stop) = *managed_block_spans(&lines, &begin, &end).ok()?.first()?;
    let block: Vec<&str> = lines[start..=stop].iter().map(String::as_str).collect();
    Some(block.join("\n") + "\n")
}

/// All managed block bodies for an id (markers excluded), in file order —
/// the text bash actually executes when duplicate blocks exist (wt83 #175).
/// Read errors and a begin-without-end marker degrade to what was found,
/// the same tolerance the reads always had; writers never degrade.
///
/// niubash#359: no writer remains; the migrate-rc verb reports what this
/// finds instead of rewriting it.
fn read_managed_block_bodies(id: &str) -> Vec<String> {
    let Ok(lines) = rc_block_lines() else {
        return Vec::new();
    };
    let begin = begin_marker(id);
    let end = end_marker(id);
    managed_block_spans(&lines, &begin, &end)
        .map(|spans| {
            spans
                .iter()
                .map(|(start, stop)| lines[start + 1..*stop].join("\n"))
                .collect()
        })
        .unwrap_or_default()
}

/// The live activation state of an id, wherever the loader can see it
/// (niubash#359): the generated loader's section first — it is what the
/// host will actually source once the migration completes — then the
/// legacy rc managed blocks (pre-migration rcs keep working read-only;
/// verbs read their selection to merge it into the loader generation).
fn live_block_bodies(id: &str) -> Vec<String> {
    if let Some(text) = super::loader::read_loader_text() {
        if let Some(section) = super::loader::parse_sections(&text)
            .into_iter()
            .find(|section| section.id == id)
        {
            // An empty body still counts as the live materialization (a
            // declared whole-source framework floors on its own loader).
            return vec![section.body];
        }
    }
    read_managed_block_bodies(id)
}

/// True when `id` has live activation state (loader section or legacy rc
/// block) — the floor-yield check and the listing surfaces.
fn live_block_present(id: &str) -> bool {
    !live_block_bodies(id).is_empty()
}

/// Number of managed marker pairs for an id; errors on a begin marker with
/// no end marker (the malformed state must gate the write path).
fn managed_block_pair_count(id: &str) -> anyhow::Result<usize> {
    let lines = match rc_block_lines() {
        Ok(lines) => lines,
        Err(_) => return Ok(0),
    };
    Ok(managed_block_spans(&lines, &begin_marker(id), &end_marker(id))?.len())
}

/// The merged activation state across ALL of an id's managed blocks — what
/// a duplicate-block rc contributes beyond its first block. Arrays
/// accumulate and the last theme wins (the union is a superset, so a
/// duplicate repair never silently drops a hand line it could have kept).
fn merged_block_state(bodies: &[String], model: &SelectionModel, record_id: &str) -> BlockState {
    let mut merged = BlockState::default();
    for body in bodies {
        let state = parse_block(body, model, record_id);
        if state.theme.is_some() {
            merged.theme = state.theme;
        }
        for (var, items) in state.array_items {
            match merged
                .array_items
                .iter_mut()
                .find(|(existing, _)| *existing == var)
            {
                Some((_, list)) => {
                    for item in items {
                        if !list.contains(&item) {
                            list.push(item);
                        }
                    }
                }
                None => merged.array_items.push((var, items)),
            }
        }
        merged.files.extend(state.files);
    }
    merged.files.sort();
    merged.files.dedup();
    merged
}

/// The parsed state of the rc's managed blocks for an id (all of them).
fn managed_state(id: &str, model: &SelectionModel, record_id: &str) -> BlockState {
    let bodies = live_block_bodies(id);
    merged_block_state(&bodies, model, record_id)
}
