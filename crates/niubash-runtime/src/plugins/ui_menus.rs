/// One section submenu: rows, then per-row verbs, then back. Returns on
/// Esc/back; actions re-enter the loop with fresh state. The theme section
/// paints a live preview of the highlighted theme below the menu
/// (niubash#170) through the shared [`theme_preview::GalleryPreviews`] cache.
fn open_section(section: &UiSection) -> anyhow::Result<()> {
    use crate::interactive_menu::PreviewPhase;
    use crate::plugins::theme_preview::GalleryPreviews;

    if section.global {
        // The global section is a verb list, not a row list.
        return run_global_verbs();
    }
    loop {
        let rows = &section.rows;
        if rows.is_empty() {
            println!();
            println!("  (nothing here — this section is empty)");
            println!("  install something: niu plugin add <id>, or niu plugin discover");
            return Ok(());
        }
        let options: Vec<String> = rows.iter().map(UiRow::line).collect();
        let option_refs: Vec<&str> = options.iter().map(String::as_str).collect();
        let is_theme_section = !rows.is_empty()
            && rows
                .iter()
                .all(|row| matches!(row.kind, UiRowKind::Theme { .. }));
        let pick = if is_theme_section {
            let previews = GalleryPreviews::new();
            interactive_choice_ex(
                &section.title,
                &option_refs,
                0,
                "Enter opens the verb menu for the highlighted row · Esc goes back",
                Some(&|phase, index| match phase {
                    // Layout sweep: constants only, no renders.
                    PreviewPhase::Measure => GalleryPreviews::measure_placeholder(),
                    PreviewPhase::Draw => {
                        let row = &rows[index];
                        let UiRowKind::Theme { source_id } = &row.kind else {
                            return vec![row.hint.clone()];
                        };
                        // Queue the neighbor so arrow-key browsing finds its
                        // preview already rendered (never waits, niubash#170).
                        if let Some(next) = rows.get(index + 1) {
                            if let UiRowKind::Theme {
                                source_id: next_source,
                            } = &next.kind
                            {
                                previews.prefetch(next_source, &next.id);
                            }
                        }
                        let mut lines = vec![format!("{} · {}", row.id, row.hint)];
                        // Zero grace: instant callback; the menu's async pane
                        // pickup repaints when the render lands.
                        lines.extend(
                            previews
                                .lines_for(source_id, &row.id, std::time::Duration::ZERO)
                                .into_iter()
                                .take(crate::plugins::theme_preview::MAX_PREVIEW_LINES),
                        );
                        lines
                    }
                }),
            )
        } else {
            interactive_choice(
                &section.title,
                &option_refs,
                0,
                "Enter opens the verb menu for the highlighted row · Esc goes back",
            )
        };
        let index = match pick {
            Selection::Confirmed(index) => index,
            Selection::UseDefault | Selection::Abort => return Ok(()),
        };
        run_row_verbs(&rows[index])?;
    }
}

/// The verb menu for one row: per-item verbs from the command table,
/// filtered by the row kind (lazy `key_plugin`), plus Back.
fn run_row_verbs(row: &UiRow) -> anyhow::Result<()> {
    let mut options: Vec<String> = row
        .kind
        .verbs()
        .iter()
        .map(|entry| entry.label.to_string())
        .collect();
    if options.is_empty() {
        println!();
        println!(
            "  '{}' is info-only — see `niu plugin recipe show {}`",
            row.id, row.id
        );
        return Ok(());
    }
    options.push("Back".into());
    let option_refs: Vec<&str> = options.iter().map(String::as_str).collect();
    let preview = format!("[{}] {} — {}", row.state, row.id, row.hint);
    let pick = interactive_choice(&preview, &option_refs, 0, &help_footer());
    let index = match pick {
        Selection::Confirmed(index) => index,
        Selection::UseDefault | Selection::Abort => return Ok(()),
    };
    if index >= row.kind.verbs().len() {
        return Ok(());
    }
    let entry = row.kind.verbs()[index];
    print!("\r  {label} … ", label = entry.label);
    match apply_verb(entry.verb, &row.id) {
        Ok(detail) => println!("{}", text_style::green(&detail)),
        Err(err) => println!("{} {err:#}", text_style::red("failed:")),
    }
    println!(
        "  {}",
        text_style::dim("state refreshed below (Esc backs out one level)")
    );
    // Return to the section level so the re-render shows live state.
    Ok(())
}

/// The global section: verbs that act on everything (lazy `key` split).
fn run_global_verbs() -> anyhow::Result<()> {
    let verbs: Vec<&UiVerb> = UI_VERBS.iter().collect();
    let mut options: Vec<String> = verbs.iter().map(|v| v.label.to_string()).collect();
    options.push("Back".into());
    let option_refs: Vec<&str> = options.iter().map(String::as_str).collect();
    let pick = interactive_choice(
        "Global verbs — act on every installed source",
        &option_refs,
        0,
        &help_footer(),
    );
    let index = match pick {
        Selection::Confirmed(index) => index,
        Selection::UseDefault | Selection::Abort => return Ok(()),
    };
    if index >= verbs.len() {
        return Ok(());
    }
    // Every global verb today is `sync`; dispatch through the same table.
    let entry = verbs[index];
    match apply_verb(entry.verb, "") {
        Ok(detail) => println!("{}", text_style::green(&detail)),
        Err(err) => println!("{} {err:#}", text_style::red("failed:")),
    }
    Ok(())
}
