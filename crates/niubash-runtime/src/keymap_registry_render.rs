// Keymap display formatting, startup notice builders, and `niu help keys`
// rendering extracted from `keymap_registry.rs` (Refs #894).

/// Display form of a key combination for listings: GNU spellings for
/// the chord forms (`"\C-t"`, `"\M-c"`), angle form for named keys
/// (`"<Tab>"`, `"<Ctrl-Up>"`).
pub fn key_display(modifiers: KeyModifiers, code: KeyCode) -> String {
    let ctrl = modifiers.contains(KeyModifiers::CONTROL);
    let alt = modifiers.contains(KeyModifiers::ALT);
    let shift = modifiers.contains(KeyModifiers::SHIFT);
    if let KeyCode::Char(c) = code {
        match (ctrl, alt, shift) {
            (false, false, false) => {
                return if c == ' ' {
                    "\"<Space>\"".to_string()
                } else {
                    format!("\"{c}\"")
                };
            }
            (true, false, false) => {
                return format!("\"\\C-{}\"", c.to_ascii_lowercase());
            }
            (false, true, false) => return format!("\"\\M-{c}\""),
            (true, true, false) => {
                return format!("\"\\M-\\C-{}\"", c.to_ascii_lowercase());
            }
            (false, false, true) if c.is_alphabetic() => return format!("\"{c}\""),
            _ => {}
        }
    }
    let name = match code {
        KeyCode::Char(c) => c.to_string(),
        KeyCode::BackTab => "Tab".to_string(),
        KeyCode::Tab => "Tab".to_string(),
        KeyCode::Enter => "Enter".to_string(),
        KeyCode::Esc => "Esc".to_string(),
        KeyCode::Backspace => "Backspace".to_string(),
        KeyCode::Delete => "Delete".to_string(),
        KeyCode::Insert => "Insert".to_string(),
        KeyCode::Home => "Home".to_string(),
        KeyCode::End => "End".to_string(),
        KeyCode::PageUp => "PageUp".to_string(),
        KeyCode::PageDown => "PageDown".to_string(),
        KeyCode::Up => "Up".to_string(),
        KeyCode::Down => "Down".to_string(),
        KeyCode::Left => "Left".to_string(),
        KeyCode::Right => "Right".to_string(),
        KeyCode::F(n) => format!("F{n}"),
        KeyCode::Null => "Null".to_string(),
        _ => "Unknown".to_string(),
    };
    let shift = shift || matches!(code, KeyCode::BackTab);
    format!(
        "<{}{}{}{name}>",
        if ctrl { "Ctrl-" } else { "" },
        if alt { "Alt-" } else { "" },
        if shift { "Shift-" } else { "" },
    )
}

/// A human-readable summary of what a reedline event does, for the
/// listing's action column. `bind -x` host commands resolve through
/// the engine snapshot to the command they run.
pub fn action_summary(
    event: &ReedlineEvent,
    engine_bindings: &[rubash::api::BindEntryView],
) -> String {
    match event {
        ReedlineEvent::ExecuteHostCommand(payload) => {
            if let Some(index) = payload
                .strip_prefix(crate::repl::BINDX_HOST_COMMAND_PREFIX)
                .and_then(|rest| rest.parse::<usize>().ok())
            {
                match engine_bindings.get(index) {
                    Some(entry) => match &entry.kind {
                        rubash::api::BindKindView::Execute { command } => {
                            format!("host command: {command}")
                        }
                        _ => format!("host command (bind #{index})"),
                    },
                    None => format!("host command (bind #{index})"),
                }
            } else if let Some(name) = payload.strip_prefix(crate::repl::WIDGET_HOST_COMMAND_PREFIX)
            {
                format!("widget: {name}")
            } else if let Some(name) =
                payload.strip_prefix(crate::repl::READLINE_HOST_COMMAND_PREFIX)
            {
                format!("readline: {name}")
            } else {
                format!("host command: {payload}")
            }
        }
        ReedlineEvent::Edit(commands) => edit_summary(commands),
        ReedlineEvent::Menu(name) => format!("menu: {name}"),
        ReedlineEvent::MenuAccept => "accept menu item".to_string(),
        ReedlineEvent::MenuNext => "menu next".to_string(),
        ReedlineEvent::MenuPrevious => "menu previous".to_string(),
        ReedlineEvent::MenuUp => "menu up".to_string(),
        ReedlineEvent::MenuDown => "menu down".to_string(),
        ReedlineEvent::MenuLeft => "menu left".to_string(),
        ReedlineEvent::MenuRight => "menu right".to_string(),
        ReedlineEvent::MenuPageNext => "menu page next".to_string(),
        ReedlineEvent::MenuPagePrevious => "menu page previous".to_string(),
        ReedlineEvent::UntilFound(events) => events
            .iter()
            .take(2)
            .map(|event| action_summary(event, engine_bindings))
            .collect::<Vec<_>>()
            .join(" / "),
        ReedlineEvent::Multiple(events) => events
            .iter()
            .take(2)
            .map(|event| action_summary(event, engine_bindings))
            .collect::<Vec<_>>()
            .join(" then "),
        ReedlineEvent::Enter => "accept line".to_string(),
        ReedlineEvent::Submit => "submit".to_string(),
        ReedlineEvent::SubmitOrNewline => "submit or newline".to_string(),
        ReedlineEvent::Esc => "escape".to_string(),
        ReedlineEvent::CtrlC => "interrupt".to_string(),
        ReedlineEvent::CtrlD => "end of input".to_string(),
        ReedlineEvent::Up => "up".to_string(),
        ReedlineEvent::Down => "down".to_string(),
        ReedlineEvent::Left => "left".to_string(),
        ReedlineEvent::Right => "right".to_string(),
        ReedlineEvent::ClearScreen => "clear screen".to_string(),
        ReedlineEvent::ClearScrollback => "clear scrollback".to_string(),
        ReedlineEvent::Repaint => "redraw".to_string(),
        ReedlineEvent::SearchHistory => "search history".to_string(),
        ReedlineEvent::HistoryHintComplete => "accept history hint".to_string(),
        ReedlineEvent::HistoryHintWordComplete => "accept history hint word".to_string(),
        ReedlineEvent::OpenEditor => "open editor".to_string(),
        ReedlineEvent::None => "no-op".to_string(),
        ReedlineEvent::KeySequence(keys) => {
            format!("key-script macro ({} keys)", keys.len())
        }
        other => {
            let debug = format!("{other:?}");
            debug
                .split([' ', '{', '('])
                .next()
                .unwrap_or("event")
                .to_string()
        }
    }
}

fn edit_summary(commands: &[EditCommand]) -> String {
    match commands {
        [] => "edit".to_string(),
        [only] => match only {
            EditCommand::InsertString(text) => {
                let shown: String = text.chars().take(24).collect();
                if text.chars().count() > 24 {
                    format!("insert text \"{shown}…\"")
                } else {
                    format!("insert text \"{shown}\"")
                }
            }
            EditCommand::InsertChar(c) => format!("insert '{c}'"),
            other => format!("edit: {}", edit_command_name(other)),
        },
        [first, rest @ ..] => {
            format!("edit: {} +{} more", edit_command_name(first), rest.len())
        }
    }
}

fn edit_command_name(command: &EditCommand) -> String {
    let debug = format!("{command:?}");
    debug
        .split([' ', '{', '('])
        .next()
        .unwrap_or("edit")
        .to_string()
}

/// One keymap's provenance stacks: for each `(modifiers, key code)`
/// slot, the layers that wrote it, in build order (the last write is
/// the effective one). Keyed by the pair because reedline 0.52 does
/// not export its combination type name.
pub type KeymapStacks = Vec<((KeyModifiers, KeyCode), Vec<(KeymapSource, ReedlineEvent)>)>;

/// The startup reminder lines for the *new* dropped records of one
/// build (DESIGN §8.3): a one-line summary when new true drops exist,
/// then a per-item block (which + why + exact fixes + topic pointer)
/// for each new non-structural record. Structural classes ride the
/// summary count only — they are listed in full, with fixes, in the
/// help topic and doctor.
pub fn startup_notices(new_dropped: &[DroppedBind]) -> Vec<String> {
    let mut lines = Vec::new();
    let true_drops = new_dropped
        .iter()
        .filter(|bind| bind.reason != DroppedReason::ScriptMacro)
        .count();
    if true_drops > 0 {
        lines.push(format!(
            "niubash: {true_drops} key binding{} from startup files were not applied \
             — fixes: {}",
            if true_drops == 1 { "" } else { "s" },
            keymap_help_command()
        ));
    }
    for bind in new_dropped
        .iter()
        .filter(|bind| !bind.reason.is_structural())
    {
        let target = match (&bind.kind, &bind.target_name) {
            (DroppedKind::Function, Some(name)) => format!(" ({name})"),
            (DroppedKind::Execute, Some(command)) => format!(" ({command})"),
            (DroppedKind::Macro, _) => " (macro)".to_string(),
            _ => String::new(),
        };
        // A key-script macro is *mirrored with loss*, not unapplied —
        // the wording must not claim otherwise.
        let headline = if bind.reason == DroppedReason::ScriptMacro {
            "mirrored with loss"
        } else {
            "not applied"
        };
        lines.push(format!(
            "niubash: bind: '{}'{target} {headline} — {}",
            bind.keyseq,
            bind.reason.why()
        ));
        lines.push(format!("  fix (session): {}", bind.session_fix()));
        lines.push(format!("  fix (persist): {}", bind.persist_fix()));
        lines.push(format!(
            "  full dropped list and fixes: {}",
            keymap_help_command()
        ));
    }
    lines
}

/// Render the `niu help keys` topic from a persisted snapshot
/// (DESIGN §6.2). `None` renders the "no snapshot yet" form, which
/// still carries the how-to-change guide.
pub fn render_keymap_help(state: Option<&KeymapState>) -> String {
    let mut out = String::new();
    match state {
        Some(state) => {
            out.push_str(&format!(
                "Key bindings — effective table (editor mode {}, registry generation {}, \
                 from the last interactive session)\n\n",
                state.editor_mode, state.registry_generation
            ));
            for mode in [
                KeymapMode::Emacs,
                KeymapMode::ViInsert,
                KeymapMode::ViNormal,
            ] {
                let rows: Vec<&KeymapEntry> =
                    state.entries.iter().filter(|e| e.mode == mode).collect();
                if rows.is_empty() {
                    continue;
                }
                out.push_str(mode.label());
                out.push('\n');
                let width = rows
                    .iter()
                    .map(|e| e.key_display.chars().count())
                    .max()
                    .unwrap_or(0);
                for entry in rows {
                    let shadow = match &entry.shadowed {
                        Some(lower) => format!(" (shadows {})", lower.label()),
                        None => String::new(),
                    };
                    out.push_str(&format!(
                        "  {:<width$}  {}  [{}]{}\n",
                        entry.key_display,
                        entry.action,
                        entry.source.label(),
                        shadow,
                        width = width + 2
                    ));
                }
                out.push('\n');
            }
            let true_drops: Vec<&DroppedBind> = state
                .dropped
                .iter()
                .filter(|b| b.reason != DroppedReason::ScriptMacro)
                .collect();
            if !true_drops.is_empty() {
                out.push_str(&format!("Not applied ({})\n", true_drops.len()));
                for bind in &true_drops {
                    out.push_str(&dropped_listing_line(bind));
                }
                out.push('\n');
            }
            let lossy: Vec<&DroppedBind> = state
                .dropped
                .iter()
                .filter(|b| b.reason == DroppedReason::ScriptMacro)
                .collect();
            if !lossy.is_empty() {
                out.push_str(&format!("Mirrored with loss ({})\n", lossy.len()));
                for bind in &lossy {
                    out.push_str(&dropped_listing_line(bind));
                }
                out.push('\n');
            }
        }
        None => {
            out.push_str(
                "Key bindings — no registry snapshot yet\n\n\
                 No interactive session has built a keymap on this machine yet, \
                 so there is no effective table to show. Start niu interactively \
                 once, then re-run this topic.\n\n",
            );
        }
    }
    out.push_str(&how_to_change_block());
    out
}

/// One dropped record as a listing block (keyseq + target + why +
/// both fix forms), shared by the help topic.
fn dropped_listing_line(bind: &DroppedBind) -> String {
    let target = bind.target_name.as_deref().unwrap_or("");
    format!(
        "  \"{}\"  {}   {}\n            fix (session):  {}\n            fix (persist):  {}\n",
        bind.keyseq,
        target,
        bind.reason.why(),
        bind.session_fix(),
        bind.persist_fix()
    )
}

/// The "How to change bindings" guide block. One definition: the
/// help topic prints it and the doctor's key face points at the
/// topic that carries it.
pub fn how_to_change_block() -> String {
    let (style, source) = crate::config::resolve_completion_style();
    let style_origin = match source {
        crate::config::SettingSource::Env => "NIU_COMPLETION_STYLE",
        crate::config::SettingSource::Inputrc => "inputrc",
        crate::config::SettingSource::Default => "default",
    };
    // The interaction axis rides beside the style axis (niubash#631,
    // design §7.5): the guide names both, each with its own origin and
    // its own change command.
    let (interaction, interaction_source) = crate::config::resolve_completion_interaction();
    let interaction_origin = match interaction_source {
        crate::config::SettingSource::Env => "NIU_COMPLETION_INTERACTION",
        crate::config::SettingSource::Inputrc => "inputrc",
        crate::config::SettingSource::Default => "default",
    };
    format!(
        "How to change bindings\n  \
         session only : bind '\"\\C-x\": <function>'  ·  bind -x '\"\\C-x\": <command>'\n  \
         persistent   : put the same bind line in ~/.niubashrc (or ~/.inputrc)\n                 \
         remove a key  : bind -r '\"\\C-t\"' in ~/.niubashrc (or ~/.inputrc)\n                 \
         shell-function widgets can also ride NIU_BINDKEYS in ~/.niubashrc\n  \
         completion   : completion.style = {} ({}) — set NIU_COMPLETION_STYLE in the environment or ~/.niubashrc (an interactive export takes effect from the next prompt)\n                 \
         interaction  : completion.interaction = {} ({}) — set NIU_COMPLETION_INTERACTION in the environment or ~/.niubashrc (an interactive export takes effect from the next prompt)\n",
        style.as_str(),
        style_origin,
        interaction.as_str(),
        interaction_origin
    )
}
