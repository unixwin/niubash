//! Pure frame layout and ANSI-aware rendering helpers for the plugin TUI.

use unicode_width::UnicodeWidthChar;

use super::*;

/// A rendered frame: exactly `height` lines, each a span list whose total
/// display width is at most `width`.
pub type Frame = Vec<Vec<Span>>;

/// Display width of a string, ignoring ANSI CSI sequences.
pub fn display_width(text: &str) -> usize {
    let mut width = 0;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // CSI: ESC [ … final byte in @..~ — the sequence is invisible.
            if chars.clone().next() == Some('[') {
                chars.next();
                for next in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&next) {
                        break;
                    }
                }
                continue;
            }
            continue;
        }
        width += UnicodeWidthChar::width(c).unwrap_or(0);
    }
    width
}

/// Remove ANSI CSI sequences (plain-text projection for tests/logs).
pub fn strip_ansi(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.clone().next() == Some('[') {
                chars.next();
                for next in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&next) {
                        break;
                    }
                }
                continue;
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// Clip a string to at most `width` display columns. ANSI sequences are
/// never split; when an ANSI-bearing string is clipped, a reset is
/// appended so the color cannot bleed into the next span.
pub fn clip_line(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if display_width(text) <= width {
        return text.to_string();
    }
    let budget = width.saturating_sub(1); // room for the ellipsis
    let mut out = String::new();
    let mut used = 0;
    let mut has_ansi = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            has_ansi = true;
            out.push(c);
            out.push(chars.next().expect("peeked"));
            for next in chars.by_ref() {
                out.push(next);
                if ('\u{40}'..='\u{7e}').contains(&next) {
                    break;
                }
            }
            continue;
        }
        let w = UnicodeWidthChar::width(c).unwrap_or(0);
        if used + w > budget {
            break;
        }
        used += w;
        out.push(c);
    }
    out.push('\u{2026}');
    if has_ansi {
        out.push_str("\u{1b}[0m");
    }
    out
}

/// Pad a string with spaces to exactly `width` display columns (clipping
/// first when it is longer).
pub fn pad_line(text: &str, width: usize) -> String {
    let clipped = clip_line(text, width);
    let missing = width.saturating_sub(display_width(&clipped));
    format!("{clipped}{}", " ".repeat(missing))
}

/// Split one logical line into frame lines of at most `width` columns
/// (preview bodies wrap; list rows clip instead).
fn wrap_line(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![String::new()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut used = 0;
    for word in text.split_inclusive(' ') {
        let word_width = display_width(word);
        if used + word_width > width && used > 0 {
            lines.push(std::mem::take(&mut current));
            used = 0;
        }
        if word_width > width {
            // A single word longer than the pane: hard-clip it.
            if !current.is_empty() {
                lines.push(std::mem::take(&mut current));
            }
            lines.push(clip_line(word.trim_end(), width));
            used = 0;
            continue;
        }
        current.push_str(word);
        used += word_width;
    }
    lines.push(current.trim_end().to_string());
    lines
}

const SPINNER: &[char] = &[
    '\u{280b}', '\u{2819}', '\u{2839}', '\u{2838}', '\u{283c}', '\u{2834}', '\u{2826}', '\u{2827}',
    '\u{2807}', '\u{280f}',
];

/// Body height in lines for a terminal of `height` rows (title + status +
/// help take three).
pub(super) fn body_height(height: u16) -> usize {
    (height as usize).saturating_sub(3).max(1)
}

/// Render the whole frame for a terminal of `width`x`height`.
pub fn render(model: &TuiModel, width: u16, height: u16) -> Frame {
    let width = width as usize;
    let height = height as usize;
    if width < 40 || height < 10 {
        let mut frame = vec![Vec::new(); height];
        if height > 0 && width > 0 {
            frame[0] = vec![Span::new(
                pad_line("terminal too small for the plugin TUI (need 40x10)", width),
                Style::Warn,
            )];
        }
        return frame;
    }
    let mut frame: Frame = Vec::with_capacity(height);
    frame.push(title_line(model, width));
    let body = body_height(height as u16);
    let list_lines = render_list(model, width, body);
    if model.preview_visible && model.preview.is_some() {
        if width as u16 >= SIDE_PANE_MIN_WIDTH {
            let list_width = (width * 55 / 100).max(40);
            let pane_width = width - list_width - 1;
            let pane = render_pane(model.preview.as_ref(), pane_width, body);
            for (index, list_line) in list_lines.into_iter().enumerate() {
                let mut composed = spans_to_width(list_line, list_width, Style::Plain);
                composed.push(Span::new(" ", Style::Plain));
                composed.extend(pane[index].clone());
                frame.push(composed);
            }
        } else {
            // Narrow terminal: the list renders full-width and the preview
            // floats over its center.
            let mut lines = list_lines;
            let pane_width = (width * 86 / 100).max(30);
            let pane_height = (body * 70 / 100).max(5).min(body);
            let pane = render_pane(model.preview.as_ref(), pane_width, pane_height);
            let top = (body - pane_height) / 2;
            let left = (width - pane_width) / 2;
            for (offset, pane_line) in pane.into_iter().enumerate() {
                let target = &mut lines[top + offset];
                let mut composed = spans_to_width(target.clone(), left, Style::Plain);
                composed.extend(pane_line);
                *target = composed;
            }
            frame.extend(lines);
        }
    } else {
        frame.extend(list_lines);
    }
    frame.push(status_line_render(model, width));
    frame.push(help_line(width));
    frame.truncate(height);
    while frame.len() < height {
        frame.push(Vec::new());
    }
    frame
}

/// Clip/pad a span list to exactly `width` display columns, preserving
/// styles span by span (the text of each span is clipped ANSI-aware).
/// Padding takes `fill`'s style — the cursor row pads in reverse video
/// so the selection band runs the full row width.
fn spans_to_width(spans: Vec<Span>, width: usize, fill: Style) -> Vec<Span> {
    let mut out = Vec::new();
    let mut used = 0;
    for span in spans {
        if used >= width {
            break;
        }
        let span_width = display_width(&span.text);
        if used + span_width <= width {
            used += span_width;
            out.push(span);
        } else {
            let clipped = clip_line(&span.text, width - used);
            used += display_width(&clipped);
            out.push(Span {
                text: clipped,
                style: span.style,
            });
        }
    }
    if used < width {
        out.push(Span::new(" ".repeat(width - used), fill));
    }
    out
}

fn title_line(model: &TuiModel, width: usize) -> Vec<Span> {
    let installed = model
        .sections
        .iter()
        .flat_map(|section| &section.rows)
        .filter(|row| matches!(row.kind, UiRowKind::Source { .. }))
        .count();
    let total: usize = model
        .sections
        .iter()
        .map(|section| section.rows.len())
        .sum();
    let mut text = format!(
        " niu plugin tui \u{2014} {} rows, {} sources installed ",
        total, installed
    );
    if let Some(busy) = &model.busy {
        let spinner = SPINNER[(model.tick as usize / 4) % SPINNER.len()];
        text.push_str(&format!(" \u{00b7} {spinner} {busy}"));
    }
    vec![Span::new(pad_line(&text, width), Style::Bold)]
}

fn render_list(model: &TuiModel, width: usize, body: usize) -> Vec<Vec<Span>> {
    let mut lines = Vec::with_capacity(body);
    let start = model.scroll.min(model.flat.len());
    for flat_index in start..(start + body).min(model.flat.len()) {
        match model.flat[flat_index] {
            FlatRef::Header(section) => {
                let section_ref = &model.sections[section];
                let text = format!(
                    "\u{25b8} {} ({})",
                    section_ref.title,
                    section_ref.rows.len()
                );
                lines.push(vec![Span::new(
                    pad_line(&text, width),
                    if section_ref.global {
                        Style::Dim
                    } else {
                        Style::Accent
                    },
                )]);
            }
            FlatRef::Row(section, row) => {
                let row_ref = &model.sections[section].rows[row];
                let selected = flat_index == model.cursor;
                let marker = if selected { "\u{276f}" } else { " " };
                let mark_style = match row_ref.state.as_str() {
                    "ready" | "active" => Style::Good,
                    "missing" => Style::Bad,
                    _ => Style::Dim,
                };
                let text_style = if selected {
                    Style::CursorRow
                } else {
                    Style::Plain
                };
                let mut spans = vec![
                    Span::new(format!("{marker} "), text_style),
                    Span::new(
                        format!("[{}] ", row_ref.state),
                        if selected {
                            Style::CursorRow
                        } else {
                            mark_style
                        },
                    ),
                    Span::new(format!("{} \u{2014} ", row_ref.id), text_style),
                    Span::new(
                        row_ref.hint.clone(),
                        if selected {
                            Style::CursorRow
                        } else {
                            Style::Dim
                        },
                    ),
                ];
                if selected {
                    // One style for the whole row keeps reverse video whole.
                    for span in &mut spans {
                        span.style = Style::CursorRow;
                    }
                }
                let fill = if selected {
                    Style::CursorRow
                } else {
                    Style::Plain
                };
                lines.push(spans_to_width(spans, width, fill));
            }
        }
    }
    while lines.len() < body {
        lines.push(Vec::new());
    }
    lines
}

/// The preview pane: rounded border, mode in the top border, body wrapped
/// to the inner width. Exactly `height` lines of `width` columns.
fn render_pane(preview: Option<&PreviewData>, width: usize, height: usize) -> Vec<Vec<Span>> {
    let mut lines = Vec::with_capacity(height);
    if width < 8 || height < 3 {
        return vec![Vec::new(); height];
    }
    let (title, body_lines): (String, Vec<String>) = match preview {
        Some(data) => {
            let mode = match &data.kind {
                PreviewKind::Static => "README",
                PreviewKind::LivePs1 { .. } => "LIVE PS1",
            };
            (
                format!(" Preview \u{2014} {} \u{00b7} {} ", mode, data.title),
                data.lines.clone(),
            )
        }
        None => (" Preview ".to_string(), vec!["(no selection)".into()]),
    };
    let inner = width - 2;
    let title_text = clip_line(&title, inner.saturating_sub(1));
    let dashes = inner.saturating_sub(display_width(&title_text) + 1);
    lines.push(vec![
        Span::new("\u{256d}\u{2500}", Style::Border),
        Span::new(title_text, Style::Border),
        Span::new("\u{2500}".repeat(dashes), Style::Border),
        Span::new("\u{256e}", Style::Border),
    ]);
    let inner_height = height - 2;
    let mut wrapped: Vec<String> = Vec::new();
    for line in &body_lines {
        if line.is_empty() {
            wrapped.push(String::new());
        } else {
            wrapped.extend(wrap_line(line, inner - 1));
        }
    }
    for index in 0..inner_height {
        let text = wrapped.get(index).cloned().unwrap_or_default();
        let is_live = matches!(
            preview.map(|data| &data.kind),
            Some(PreviewKind::LivePs1 { .. })
        );
        // Only lines actually carrying escape bytes go verbatim; plain
        // and blank lines of a live pane render as ordinary spans.
        let span_style = if is_live && text.contains('\u{1b}') {
            Style::RawAnsi
        } else {
            Style::Plain
        };
        lines.push(vec![
            Span::new("\u{2502} ", Style::Border),
            Span::new(pad_line(&text, inner - 1), span_style),
            Span::new("\u{2502}", Style::Border),
        ]);
    }
    lines.push(vec![Span::new(
        format!("\u{2570}{}\u{256f}", "\u{2500}".repeat(inner)),
        Style::Border,
    )]);
    lines
}

fn status_line_render(model: &TuiModel, width: usize) -> Vec<Span> {
    match model.status_line() {
        Some(text) => {
            let style = if model.confirm_remove.is_some() {
                Style::Warn
            } else if model.busy.is_some() {
                Style::Accent
            } else {
                Style::Dim
            };
            vec![Span::new(pad_line(&format!(" {text}"), width), style)]
        }
        None => vec![Span::new(" ".repeat(width), Style::Plain)],
    }
}

fn help_line(width: usize) -> Vec<Span> {
    vec![Span::new(
        pad_line(&format!(" {}", help_bar()), width),
        Style::Dim,
    )]
}

/// Plain-text projection of a frame (what snapshot tests compare and what
/// a log of the screen would show): styles dropped, ANSI stripped.
pub fn frame_plain_text(frame: &Frame) -> Vec<String> {
    frame
        .iter()
        .map(|line| {
            line.iter()
                .map(|span| strip_ansi(&span.text))
                .collect::<String>()
        })
        .collect()
}
