/// Read a tree's README (first candidate that exists), capped so a huge
/// file cannot flood the pane model; the pane wraps/clips at render.
pub fn readme_lines(tree: &Path) -> Option<Vec<String>> {
    for name in README_NAMES {
        let path = tree.join(name);
        if let Ok(text) = std::fs::read_to_string(&path) {
            return Some(
                text.lines()
                    .take(200)
                    .map(|line| line.trim_end().to_string())
                    .collect(),
            );
        }
    }
    None
}

/// Static preview for a source row: the registry facts, then the tree's
/// README when one is on disk (the M2 static mode). Falls back to the
/// facts alone for missing trees and README-less trees.
pub fn source_card_lines(
    record: &sources::SourceRecord,
    readme: Option<Vec<String>>,
) -> Vec<String> {
    let mut lines = vec![
        format!("source: {}", record.id),
        format!("origin: {}", record.url),
        format!(
            "version: {} \u{00b7} ref: {}",
            record.version, record.ref_name
        ),
        format!("license: {}", record.license),
        format!("installed: {}", record.installed_at),
        String::new(),
    ];
    match readme {
        Some(readme) if !readme.is_empty() => {
            lines.push("\u{2500}\u{2500} README \u{2500}\u{2500}".into());
            lines.extend(readme);
        }
        _ => lines.push("(no README in the installed tree)".into()),
    }
    lines
}

/// Static preview for a recipe row: its index card, with the curated
/// catalog origin when the id is one of the curated managers.
pub fn recipe_card_lines(
    recipe: &recipes::Recipe,
    curated: Option<&catalog::CatalogEntry>,
) -> Vec<String> {
    let mut lines = vec![
        format!("recipe: {}", recipe.id),
        format!("category: {}", recipe.category.as_str()),
        recipe.summary.clone(),
        String::new(),
        format!("license: {}", recipe.license),
        format!("info: {}", recipe.url),
    ];
    if let Some(entry) = curated {
        lines.push(format!("curated origin: {}", entry.origin));
    }
    match &recipe.driver {
        Some(_) => lines.push("driver: git clone on `i` / Enter".into()),
        None => lines
            .push("driver: none \u{2014} `niu plugin add` prints the package-manager route".into()),
    }
    if let Some(manager) = &recipe.manager {
        lines.push(format!("rides on source: {manager}"));
    }
    lines
}

/// Static preview for a collection row: description plus its members.
pub fn collection_card_lines(collection: &distros::Collection, origin_label: &str) -> Vec<String> {
    let mut lines = vec![
        format!("collection: {} ({origin_label})", collection.name),
        collection.description.clone(),
        String::new(),
        format!("{} recipes:", collection.entry.len()),
    ];
    for entry in collection.entry.iter().take(16) {
        lines.push(format!("  - {}", entry.recipe));
    }
    if collection.entry.len() > 16 {
        lines.push(format!(
            "  \u{2026} and {} more",
            collection.entry.len() - 16
        ));
    }
    lines
}

/// Compute the preview for the model's current selection. Called by the
/// driver when the selection changes (and after inventory rebuilds);
/// live rows start from whatever the shared cache already holds.
fn compute_preview(model: &TuiModel, previews: &GalleryPreviews) -> Option<PreviewData> {
    let row = model.selected_row()?;
    if model.selected_is_global() {
        return Some(PreviewData {
            title: row.id.clone(),
            kind: PreviewKind::Static,
            lines: vec![
                format!("global verb: {}", row.id),
                row.hint.clone(),
                String::new(),
                "u or Enter runs it across every installed source.".into(),
            ],
        });
    }
    match &row.kind {
        UiRowKind::Theme { source_id } => Some(PreviewData {
            title: row.id.clone(),
            kind: PreviewKind::LivePs1 {
                source_id: source_id.clone(),
                name: row.id.clone(),
            },
            lines: previews.lines_for(source_id, &row.id, Duration::ZERO),
        }),
        UiRowKind::Source { .. } => {
            let record = sources::read_source_registry()
                .into_iter()
                .find(|record| record.id == row.id);
            let lines = match &record {
                Some(record) => {
                    let readme = if record.path.is_dir() {
                        readme_lines(&record.path)
                    } else {
                        None
                    };
                    source_card_lines(record, readme)
                }
                None => vec![format!("source '{}' is not in the registry", row.id)],
            };
            Some(PreviewData {
                title: row.id.clone(),
                kind: PreviewKind::Static,
                lines,
            })
        }
        UiRowKind::Recipe { .. } => {
            let lines = match recipes::recipes().iter().find(|recipe| recipe.id == row.id) {
                Some(recipe) => {
                    let curated = catalog::catalog_entry(&row.id);
                    recipe_card_lines(recipe, curated.as_ref())
                }
                None => vec![format!("recipe '{}' is not in the index", row.id)],
            };
            Some(PreviewData {
                title: row.id.clone(),
                kind: PreviewKind::Static,
                lines,
            })
        }
        UiRowKind::Collection { .. } => {
            let listing = distros::collections()
                .into_iter()
                .find(|listing| listing.collection.name == row.id);
            let lines = match &listing {
                Some(listing) => collection_card_lines(
                    &listing.collection,
                    match listing.origin {
                        distros::CollectionOrigin::Builtin => "built-in",
                        distros::CollectionOrigin::Imported { .. } => "imported",
                    },
                ),
                None => vec![format!("collection '{}' is not listed", row.id)],
            };
            Some(PreviewData {
                title: row.id.clone(),
                kind: PreviewKind::Static,
                lines,
            })
        }
    }
}

/// Prefetch live previews for the selected theme and the next theme row
/// after it, so arrow-key browsing finds renders already warm (the
/// wizard's neighbor-prefetch discipline, niubash#170).
fn prefetch_neighbors(model: &TuiModel, previews: &GalleryPreviews) {
    let Some(row) = model.selected_row() else {
        return;
    };
    let UiRowKind::Theme { source_id } = &row.kind else {
        return;
    };
    previews.prefetch(source_id, &row.id);
    // The next theme row in inventory order: browsing down finds it warm.
    let themes: Vec<(&str, &str)> = model
        .sections
        .iter()
        .flat_map(|section| &section.rows)
        .filter_map(|row| match &row.kind {
            UiRowKind::Theme { source_id } => Some((source_id.as_str(), row.id.as_str())),
            _ => None,
        })
        .collect();
    if let Some(index) = themes.iter().position(|(_, name)| *name == row.id) {
        if let Some((next_source, next_name)) = themes.get(index + 1) {
            previews.prefetch(next_source, next_name);
        }
    }
}

// ---------------------------------------------------------------------------
// Terminal guard + frame writer (the driver's terminal surface)
// ---------------------------------------------------------------------------

/// One terminal-mode step of entering or leaving the TUI. The sequences
/// are data so a test can prove every enter step has its inverse in the
/// exit sequence, in reverse order — the restoration contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TermStep {
    EnableRawMode,
    DisableRawMode,
    EnterAlternateScreen,
    LeaveAlternateScreen,
    HideCursor,
    ShowCursor,
}

pub fn enter_steps() -> Vec<TermStep> {
    vec![
        TermStep::EnableRawMode,
        TermStep::EnterAlternateScreen,
        TermStep::HideCursor,
    ]
}

pub fn exit_steps() -> Vec<TermStep> {
    vec![
        TermStep::ShowCursor,
        TermStep::LeaveAlternateScreen,
        TermStep::DisableRawMode,
    ]
}

fn apply_step(stdout: &mut impl Write, step: TermStep) -> std::io::Result<()> {
    match step {
        TermStep::EnableRawMode => terminal::enable_raw_mode(),
        TermStep::DisableRawMode => terminal::disable_raw_mode(),
        TermStep::EnterAlternateScreen => execute!(stdout, terminal::EnterAlternateScreen),
        TermStep::LeaveAlternateScreen => execute!(stdout, terminal::LeaveAlternateScreen),
        TermStep::HideCursor => execute!(stdout, cursor::Hide),
        TermStep::ShowCursor => execute!(stdout, cursor::Show),
    }
}

/// RAII terminal restoration: entering the TUI applies [`enter_steps`];
/// dropping the guard (quit, error return, or panic unwind) applies
/// [`exit_steps`], so the alternate screen and raw mode can never leak
/// into the shell session that resumes underneath.
pub struct TerminalGuard {
    stdout: std::io::Stdout,
}

impl TerminalGuard {
    pub fn enter() -> std::io::Result<Self> {
        let mut guard = TerminalGuard {
            stdout: std::io::stdout(),
        };
        for step in enter_steps() {
            apply_step(&mut guard.stdout, step)?;
        }
        guard.stdout.flush()?;
        Ok(guard)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        for step in exit_steps() {
            let _ = apply_step(&mut self.stdout, step);
        }
        let _ = self.stdout.flush();
    }
}

fn sgr_open(style: Style) -> &'static str {
    match style {
        Style::Plain => "\u{1b}[0m",
        Style::Dim => "\u{1b}[2m",
        Style::Bold => "\u{1b}[1m",
        Style::Accent => "\u{1b}[1;36m",
        Style::Good => "\u{1b}[32m",
        Style::Bad => "\u{1b}[31m",
        Style::Warn => "\u{1b}[33m",
        Style::Border => "\u{1b}[36m",
        Style::CursorRow => "\u{1b}[7;1m",
        Style::RawAnsi => "",
    }
}

/// Paint one frame: cursor home, then each line's spans with their SGR,
/// clearing whatever a longer previous frame left behind.
fn paint(stdout: &mut impl Write, frame: &Frame) -> std::io::Result<()> {
    let mut out = String::new();
    out.push_str("\u{1b}[H");
    for (index, line) in frame.iter().enumerate() {
        if index > 0 {
            out.push_str("\r\n");
        }
        out.push_str("\u{1b}[2K");
        let mut current = Style::Plain;
        for span in line {
            if span.style != current {
                if span.style == Style::RawAnsi {
                    out.push_str("\u{1b}[0m");
                } else {
                    out.push_str(sgr_open(span.style));
                }
                current = span.style;
            }
            out.push_str(&span.text);
            if span.style == Style::RawAnsi {
                current = Style::Plain;
            }
        }
        out.push_str("\u{1b}[0m");
    }
    stdout.write_all(out.as_bytes())?;
    stdout.flush()
}

// ---------------------------------------------------------------------------
// Driver: `niu plugin tui`
// ---------------------------------------------------------------------------

/// Full-screen plugin manager entry. Refuses non-terminal stdio the same
/// way [`ui::run_ui`] does (health-style: name the object and the
/// alternative), then runs the render loop until the quit key.
pub fn run_tui() -> anyhow::Result<()> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        let forms: Vec<&str> = ui::UI_VERBS.iter().map(|entry| entry.cli).collect();
        anyhow::bail!(
            "niu plugin tui needs an interactive terminal; \
             the menu form is `niu plugin ui`, and the same verbs exist on the CLI: {}",
            forms.join(" · ")
        );
    }
    let guard = TerminalGuard::enter()?;
    let result = event_loop();
    drop(guard);
    result
}

fn event_loop() -> anyhow::Result<()> {
    let mut model = TuiModel::new(ui::inventory());
    let previews = GalleryPreviews::new();
    model.preview = compute_preview(&model, &previews);
    prefetch_neighbors(&model, &previews);
    let (job_tx, job_rx) = mpsc::channel::<Result<String, String>>();
    let mut stdout = std::io::stdout();
    // niubash#852: a queried 0 dimension is not a size — resolve it
    // through the guarded fallback instead of `unwrap_or`, which
    // only covered a failed query.
    let (mut width, mut height) = crate::terminal::sane_terminal_size(terminal::size().ok());
    let mut dirty = true;

    loop {
        // Jobs land between ticks: record the outcome, rebuild the
        // inventory (live state), refresh the preview.
        while let Ok(result) = job_rx.try_recv() {
            model.job_finished(result);
            model.set_sections(ui::inventory());
            model.preview = compute_preview(&model, &previews);
            prefetch_neighbors(&model, &previews);
            dirty = true;
        }
        // A live preview still rendering repaints when its render lands.
        if let Some(preview) = &model.preview {
            if let PreviewKind::LivePs1 { source_id, name } = &preview.kind {
                let lines = previews.lines_for(source_id, name, Duration::ZERO);
                if lines != preview.lines {
                    model.preview = Some(PreviewData {
                        title: preview.title.clone(),
                        kind: preview.kind.clone(),
                        lines,
                    });
                    dirty = true;
                }
            }
        }
        if dirty {
            model.ensure_visible(body_height(height));
            let frame = render(&model, width, height);
            paint(&mut stdout, &frame)?;
            dirty = false;
        }
        if event::poll(TICK)? {
            match event::read()? {
                Event::Key(key) => {
                    let viewport = body_height(height);
                    match model.handle_key(key, viewport) {
                        TuiEffect::Quit => return Ok(()),
                        TuiEffect::SelectionChanged => {
                            model.preview = compute_preview(&model, &previews);
                            prefetch_neighbors(&model, &previews);
                            dirty = true;
                        }
                        TuiEffect::RunVerb { verb, target } => {
                            let tx = job_tx.clone();
                            std::thread::spawn(move || {
                                let result = ui::apply_verb(verb, &target)
                                    .map_err(|error| error.to_string());
                                let _ = tx.send(result);
                            });
                            dirty = true;
                        }
                        TuiEffect::None => {
                            dirty = true;
                        }
                    }
                }
                Event::Resize(new_width, new_height) => {
                    // niubash#852: a resize may also report a zero
                    // dimension mid-reconfigure; guard it the same way.
                    (width, height) =
                        crate::terminal::sane_terminal_size(Some((new_width, new_height)));
                    dirty = true;
                }
                _ => {}
            }
        }
        model.tick = model.tick.wrapping_add(1);
        if model.busy.is_some() {
            dirty = true; // spinner animation while a verb runs
        }
    }
}

// ---------------------------------------------------------------------------
// Pins (niubash#186): the model, key table, dispatch and renderer are pure,
// so M1/M2 behavior is pinned headlessly here. The ConPTY golden faces
// (real alternate-buffer entry/exit on Windows Terminal/conhost) are
// CI-verified — this module's terminal surface is the guard step pairs
// pinned below plus the driver's terminal check in run_tui.
// ---------------------------------------------------------------------------
