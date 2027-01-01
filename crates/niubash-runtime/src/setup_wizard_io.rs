use super::*;

/// Interactive question driver with fast-forward and abort handling.
///
/// Esc on any question fast-forwards: every remaining question silently takes
/// its default and the flow lands on the summary. Ctrl-C aborts the wizard.
pub(super) struct WizardIo {
    pub(super) interactive: bool,
    pub(super) fast_forward: bool,
    /// Tests only: queued answers consumed by [`WizardIo::choice_inner`]
    /// before any console interaction — the wizard's test IO seam, so unit
    /// tests drive question flows (including the post-install theme pick)
    /// without a terminal.
    #[cfg(test)]
    pub(super) script: std::collections::VecDeque<usize>,
}

impl WizardIo {
    pub(super) fn new(interactive: bool) -> Self {
        WizardIo {
            interactive,
            fast_forward: false,
            #[cfg(test)]
            script: std::collections::VecDeque::new(),
        }
    }

    /// Tests only: an "interactive" io whose answers come from `answers`
    /// (one per question, in order).
    #[cfg(test)]
    pub(super) fn scripted(answers: &[usize]) -> Self {
        WizardIo {
            interactive: true,
            fast_forward: false,
            script: answers.iter().copied().collect(),
        }
    }

    pub(super) fn choice(
        &mut self,
        label: &str,
        default_idx: usize,
        options: &[&str],
        help: &str,
    ) -> Option<usize> {
        self.choice_inner(label, default_idx, options, help, None)
    }

    pub(super) fn choice_preview(
        &mut self,
        label: &str,
        default_idx: usize,
        options: &[&str],
        help: &str,
        preview: &dyn Fn(crate::interactive_menu::PreviewPhase, usize) -> Vec<String>,
    ) -> Option<usize> {
        self.choice_inner(label, default_idx, options, help, Some(preview))
    }

    pub(super) fn choice_inner(
        &mut self,
        label: &str,
        default_idx: usize,
        options: &[&str],
        help: &str,
        preview: Option<&dyn Fn(crate::interactive_menu::PreviewPhase, usize) -> Vec<String>>,
    ) -> Option<usize> {
        // Test seam: a queued answer wins before any console interaction.
        // `usize::MAX` scripts a Ctrl-C (None).
        #[cfg(test)]
        if let Some(idx) = self.script.pop_front() {
            return if idx == usize::MAX {
                None
            } else {
                Some(idx.min(options.len().saturating_sub(1)))
            };
        }
        if !self.interactive || self.fast_forward || options.is_empty() {
            return Some(default_idx.min(options.len().saturating_sub(1)));
        }
        let selection = match preview {
            Some(pv) => {
                interactive_menu::interactive_choice_ex(label, options, default_idx, help, Some(pv))
            }
            None => interactive_menu::interactive_choice(label, options, default_idx, help),
        };
        match selection {
            Selection::Confirmed(idx) => Some(idx),
            Selection::UseDefault => {
                self.fast_forward = true;
                println!(
                    "  \x1b[2m{} → {}\x1b[0m",
                    label.trim(),
                    options[default_idx]
                );
                Some(default_idx.min(options.len().saturating_sub(1)))
            }
            Selection::Abort => None,
        }
    }

    /// The final Apply/Cancel gate. Unlike ordinary questions this never
    /// honours fast-forward: Esc fast-forward still stops here for an
    /// explicit answer, and Esc *on* this prompt means Cancel.
    pub(super) fn confirm(&mut self, label: &str, options: &[&str]) -> Option<usize> {
        if !self.interactive || options.is_empty() {
            return Some(0);
        }
        match interactive_menu::interactive_choice(label, options, 0, "") {
            Selection::Confirmed(idx) => Some(idx),
            Selection::UseDefault => Some(options.len() - 1),
            Selection::Abort => None,
        }
    }
}

/// Localized Ctrl-C abort note for the wizard. A free function (not a
/// method) because the `ask!` macro's hygiene rules hide caller locals.
pub(super) fn print_cancelled_note() {
    println!();
    println!(
        "  \u{1f6d1}  {}",
        Lang::detect().tr("Setup cancelled \u{2014} nothing was written.")
    );
}

/// `format!` for translated templates: substitutes `{}` placeholders left to
/// right. `format!` requires a literal format string, so dynamic translated
/// templates go through this helper instead.
pub(super) fn fill(template: &str, args: &[&dyn std::fmt::Display]) -> String {
    let mut out = template.to_string();
    for arg in args {
        match out.find("{}") {
            Some(pos) => out.replace_range(pos..pos + 2, &arg.to_string()),
            None => break,
        }
    }
    out
}

/// Render the logo to lines and print it alongside welcome text.
pub(super) fn display_welcome_side_by_side(reconfigure: bool, lang: Lang) {
    let width = crate::interactive_menu::term_width();
    let logo_cols = if width >= 100 { 48 } else { 32 };
    // niubash#195: when stdout is not a terminal (pipe, redirect, CI) the
    // ANSI pixel-art logo degrades to plain text — same content, no escapes.
    let plain = !crate::terminal::stdout_is_terminal();
    let logo_lines: Vec<String> = if plain {
        Vec::new()
    } else {
        crate::logo::render_logo_to_string(logo_cols)
            .lines()
            .map(String::from)
            .collect()
    };

    let mut content = Vec::new();
    content.push(String::new());
    content.push(format!(
        " {}  {} v{}!",
        "\u{1f389}",
        lang.tr("Welcome to Niubash"),
        env!("CARGO_PKG_VERSION")
    ));
    content.push(format!(
        " {}  {}",
        "\u{2728}",
        lang.tr("A native Rust implementation of bash for Windows \u{2014} \
             no WSL, no MSYS2, no emulation layer.")
    ));
    content.push(String::new());
    if reconfigure {
        content.push(
            // niubash#359 create-only: a rerun never touches an existing rc.
            lang.tr(
                "Reconfigure your interactive prompt/plugins. Your existing rc stays untouched.",
            )
            .to_string(),
        );
    } else {
        content.push(lang.tr("Let\u{2019}s get you set up.").to_string());
    }
    content.push(String::new());

    crate::interactive_menu::print_side_by_side(&logo_lines, &content, 100);
}

/// Render the final confirmation table before anything is written. Only the
/// explicitly picked rows appear; everything else is called out as untouched.
pub(super) fn print_config_summary(
    cfg: &WizardConfig,
    theme_pick: &ThemePick,
    niu_git: NiuGitChoice,
    niugit_credential: &NiugitCredentialChoice,
    collection_pick: Option<&str>,
    lang: Lang,
) {
    let t = lang;
    let row = |en: &str, value: String| {
        println!("  \u{2502}  {} {}", pad_display(t.tr(en), 13), value);
    };
    println!();
    println!("  \u{1f4cb}  {}", t.tr("Summary"));
    row(
        "theme",
        match theme_pick {
            ThemePick::Keep => t.tr("unchanged").to_string(),
            ThemePick::External { name, .. } => format!("{} ({})", name, t.tr("oh-my-bash source")),
        },
    );
    row(
        "plugins",
        match collection_pick {
            Some(name) => format!(
                "{} ({})",
                name,
                t.tr("installed; activation stays an explicit verb")
            ),
            None => t.tr("unchanged").to_string(),
        },
    );
    row(
        "aliases",
        if cfg.aliases.is_empty() {
            t.tr("unchanged").to_string()
        } else {
            format!("{} {}", t.tr("add"), cfg.aliases.len())
        },
    );
    row(
        "niu-git",
        match niu_git {
            // The recommendation text is Windows-only (the question exists
            // only there); on other platforms the summary shows the same
            // "skipped" the wizard actually did (ask_niu_git always returns
            // Skip there).
            #[cfg(windows)]
            NiuGitChoice::Install => format!("{NIUGIT_WPM_COMMAND} ({})", t.tr("recommended")),
            NiuGitChoice::NeverShow => t.tr("don't ask again").to_string(),
            NiuGitChoice::Skip => t.tr("skipped").to_string(),
        },
    );
    match niugit_credential {
        NiugitCredentialChoice::NotApplicable => {}
        NiugitCredentialChoice::AlreadyConfigured => {
            row(
                "git creds",
                t.tr("already configured (kept untouched)").to_string(),
            );
        }
        NiugitCredentialChoice::Skip => {
            row("git creds", t.tr("skipped").to_string());
        }
        NiugitCredentialChoice::Configure(resolved) => {
            row(
                "git creds",
                format!(
                    "git config --global credential.helper {}",
                    resolved.config_value()
                ),
            );
        }
    }
    row(
        "completions",
        if cfg.external_completion_snippet {
            t.tr("carapace rc snippet").to_string()
        } else {
            t.tr("unchanged").to_string()
        },
    );
    println!("  \u{2502}  {}", t.tr("everything else stays untouched"));
    println!();
}
