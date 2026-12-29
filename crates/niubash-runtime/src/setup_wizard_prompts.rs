/// Q4 — external completion providers (opt-in, default off). The shell core
/// carries no completion provider (the #243 embedded carapace source was
/// removed before release): providers integrate as rc data through the
/// standard bash completion protocol. Accepting appends the standard
/// carapace-bin rc snippet — the same block a bash user writes by hand —
/// with the install requirement in a comment; niu installs nothing
/// (download retraction 2026-10-04) and the guarded snippet stays a no-op
/// until carapace-bin is on PATH. `None` = cancelled the wizard.
fn ask_external_completion_provider(io: &mut WizardIo, t: &Lang) -> Option<bool> {
    let options = [
        format!(
            "{}  {}",
            pad_display(t.tr("Skip"), 14),
            t.tr("default — add a provider later by editing the rc")
        ),
        format!(
            "{}  {}",
            pad_display(t.tr("carapace"), 14),
            t.tr("append the standard carapace-bin snippet (requires carapace-bin)")
        ),
    ];
    let option_refs: Vec<&str> = options.iter().map(String::as_str).collect();
    let idx = io.choice(
        t.tr("  \u{1f50c}  External completion providers (carapace-bin)?"),
        0,
        &option_refs,
        t.tr("  \u{2502}  writes an rc snippet only — any tool speaking the bash completion protocol integrates the same way"),
    )?;
    Some(idx == 1)
}

/// Q2.5 — one bundled starting point for a fresh install (study §10.2:
/// progressive disclosure). Offered only when no plugin sources are
/// installed yet; Skip is the default and the ecosystem stays one command
/// away. `None` = cancelled the wizard; `Some(None)` = skip; `Some(name)`
/// = picked a collection to apply after the Apply gate.
fn ask_plugin_collection(io: &mut WizardIo, t: &Lang) -> Option<Option<String>> {
    if !crate::plugins::sources::read_source_registry().is_empty() {
        return Some(None);
    }
    let options = [
        format!(
            "{}  {}",
            pad_display(t.tr("Skip"), 14),
            t.tr("default — browse later with `niu plugin recipe list`")
        ),
        format!(
            "{}  {}",
            pad_display("minimal", 14),
            t.tr("bash-completion only, no frameworks")
        ),
        format!(
            "{}  {}",
            pad_display("recommended", 14),
            t.tr("oh-my-bash + its default theme + completions")
        ),
        format!(
            "{}  {}",
            pad_display("full", 14),
            t.tr(
                "both frameworks + hooks + curated bash plugins; fzf/starship \
                 are suggested installs (niu downloads nothing)"
            )
        ),
    ];
    let option_refs: Vec<&str> = options.iter().map(String::as_str).collect();
    let idx = io.choice(
        t.tr("  \u{1f9f0}  Plugin collection?"),
        0,
        &option_refs,
        t.tr("  |  installs only — activation stays an explicit verb; Skip changes nothing"),
    )?; // cancelled
    let name = match idx {
        1 => Some("minimal"),
        2 => Some("recommended"),
        3 => Some("full"),
        _ => None,
    };
    Some(name.map(str::to_string))
}

/// The TAB completion shape question (2026-10-12 discovery surface). The
/// user's current effective style is pre-highlighted — on a re-run that
/// means "press Enter, change nothing". The four alternatives are each
/// described by their upstream shell identity, so the choice is legible
/// even to someone who never knew `NIU_COMPLETION_STYLE` existed. `None` =
/// Ctrl-C.
fn ask_completion_style(
    io: &mut WizardIo,
    t: &Lang,
    current: crate::config::CompletionStyle,
) -> Option<String> {
    use crate::config::CompletionStyle;
    let entries = [
        (
            CompletionStyle::Gnu,
            "gnu",
            t.tr("literal GNU readline: TAB completes the prefix; TAB again lists"),
        ),
        (
            CompletionStyle::Ide,
            "ide",
            t.tr("VS Code-style popup with descriptions"),
        ),
        (
            CompletionStyle::Column,
            "column",
            t.tr("default — the candidates at once, several per row (GNU listing look)"),
        ),
        (
            CompletionStyle::List,
            "list",
            t.tr("fish-style vertical list with descriptions"),
        ),
        (
            CompletionStyle::Inline,
            "inline",
            t.tr("bash menu-complete: TAB inserts and cycles candidates"),
        ),
    ];
    let default_idx = entries
        .iter()
        .position(|(style, _, _)| *style == current)
        .unwrap_or(0);
    let options: Vec<String> = entries
        .iter()
        .map(|(_, name, description)| format!("{}  {}", pad_display(name, 10), description))
        .collect();
    let option_refs: Vec<&str> = options.iter().map(String::as_str).collect();
    let idx = io.choice(
        t.tr("  \u{2328}\u{fe0f}  TAB completion style?"),
        default_idx,
        &option_refs,
        t.tr("  |  change any time with `export NIU_COMPLETION_STYLE=<name>` (environment or ~/.niubashrc)"),
    )?; // cancelled
    Some(entries[idx].1.to_string())
}

/// The TAB completion interaction question (niubash#631, Q2.7 — asked
/// immediately after Q2.6). Where Q2.6 asks how the candidates *look*,
/// this asks what TAB *does* with the line; each entry is described by
/// the observable TAB/Enter/Esc behavior so the axis is legible in one
/// line, distinct from the style question. The user's current
/// effective interaction is pre-highlighted, exactly like Q2.6.
/// `None` = Ctrl-C.
fn ask_completion_interaction(
    io: &mut WizardIo,
    t: &Lang,
    current: crate::config::CompletionInteraction,
) -> Option<String> {
    use crate::config::CompletionInteraction;
    let entries = [
        (
            CompletionInteraction::Select,
            "select",
            t.tr("default — TAB opens the grid unselected, the next TAB picks and cycles, Esc rolls back"),
        ),
        (
            CompletionInteraction::Cycle,
            "cycle",
            t.tr("TAB cycles candidates into the line, Enter accepts the pick, Esc rolls back"),
        ),
        (
            CompletionInteraction::Insert,
            "insert",
            t.tr("TAB completes the prefix and opens the menu, Enter confirms the pick, Esc keeps the text"),
        ),
    ];
    let default_idx = entries
        .iter()
        .position(|(interaction, _, _)| *interaction == current)
        .unwrap_or(0);
    let options: Vec<String> = entries
        .iter()
        .map(|(_, name, description)| format!("{}  {}", pad_display(name, 10), description))
        .collect();
    let option_refs: Vec<&str> = options.iter().map(String::as_str).collect();
    let idx = io.choice(
        t.tr("  \u{2328}\u{fe0f}  TAB completion interaction?"),
        default_idx,
        &option_refs,
        t.tr("  |  change any time with `export NIU_COMPLETION_INTERACTION=<name>` (environment or ~/.niubashrc)"),
    )?; // cancelled
    Some(entries[idx].1.to_string())
}

/// Print the niu-git install recommendation the user explicitly picked
/// (download retraction, owner ruling 2026-10-04): niu itself installs
/// nothing — the pick prints the recipe's package-manager commands (wpm
/// first: niu-git ships in the wpm index; plus the upstream releases
/// page) and records the answer so the question does not nag again.
#[cfg(windows)]
fn recommend_niu_git(home: &std::path::Path, lang: Lang) {
    println!("  \u{1f4e6}  {NIUGIT_WPM_COMMAND}");
    match crate::plugins::recipes::install(NIUGIT_RECIPE_ID) {
        Ok(report) => {
            println!("    - {}", report.summary);
            for step in &report.next {
                println!("    {step}");
            }
        }
        Err(err) => println!("    {err:#}"),
    }
    println!(
        "  {}",
        lang.tr("niu installs nothing itself — run one of the commands above, then restart niu")
    );
    write_niu_git_answer(home, "recommended");
}

/// The final "how to change things later" block — one compact screen, in the
/// spirit of oh-my-zsh's post-install hints. Nothing here installs anything.
/// `failed` carries the retry lines for collection entries that did not
/// install, so a red apply cannot hide behind a green-looking finish
/// (journey run-13 observation: 1 entry failed, the finish screen silent).
/// There is no backup line anymore (niubash#359 create-only: an existing rc
/// is never touched, so there is never a backup — the parked proposal sample
/// is named again by its undo receipt below).
fn print_finish_screen(undo: &[String], failed: &[String], lang: Lang) {
    let t = lang;
    println!();
    // niubash#180 bottom line (mandatory minimum): the finish screen must
    // state the truth about the current session. The wizard process cannot
    // know what its parent is, so the line names both ways the new config
    // reaches a live prompt: a running niu applies the handoff marker at
    // its next prompt; anything else (PowerShell, cmd, an older niu) gets
    // it in new terminals or through an explicit `source ~/.niubashrc`.
    println!();
    println!(
        "  \u{26a1}  {}",
        t.tr("New config takes effect in new terminals.")
    );
    println!(
        "  \u{2502}    {}",
        t.tr("A running niu session applies it at the next prompt; other shells: `source ~/.niubashrc`")
    );
    if !failed.is_empty() {
        println!();
        println!(
            "  \u{26a0}\u{fe0f}  {}",
            t.tr("Collection entries failed — retry with:")
        );
        for line in failed {
            println!("  \u{2502}    {line}");
        }
    }
    if !undo.is_empty() {
        println!();
        println!("  \u{21a9}\u{fe0f}  {}", t.tr("Undo this run:"));
        for line in undo {
            println!("  \u{2502}    {line}");
        }
    }
    println!();
    println!("  \u{1f504}  {}", t.tr("Change things later:"));
    println!(
        "  \u{2502}    {}",
        t.tr("theme      `niu plugin list`  →  `niu plugin enable <name>`")
    );
    println!(
        "  \u{2502}    {}",
        t.tr("plugins    `niu plugin list`  ·  `niu plugin enable <name>`")
    );
    println!(
        "  \u{2502}    {}",
        t.tr("ecosystem  `niu plugin discover`  (sources & themes, read-only)")
    );
    println!(
        "  \u{2502}    {}",
        t.tr("font / WT  `niu font`  ·  `niu --install-wt-profile`")
    );
    println!("  \u{2502}    {}", t.tr("this guide `niu setup`"));
    println!();
}
