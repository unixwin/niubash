//! Native Niubash line highlighter.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
#[cfg(all(test, not(windows)))]
use std::time::Duration;
#[cfg(test)]
use std::time::SystemTime;

use nu_ansi_term::{Color, Style};
use ruline::{Highlighter, StyledText};

use crate::autosuggest::parse_style;
use crate::completion::completer::path_index_name;
use crate::completion::{command::CommandCompleter, CommandProbe, CompletionState};
use crate::config::SyntaxHighlightConfig;
use crate::path_utils::split_shell_path_list;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum SyntaxKind {
    Default,
    UnknownToken,
    ReservedWord,
    Builtin,
    Command,
    CommandSeparator,
    Path,
    PathPrefix,
    SingleQuotedArgument,
    DoubleQuotedArgument,
    Variable,
    CommandSubstitution,
    SingleHyphenOption,
    DoubleHyphenOption,
    Assign,
    Redirection,
    Comment,
}

impl SyntaxKind {
    fn style_key(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::UnknownToken => "unknown-token",
            Self::ReservedWord => "reserved-word",
            Self::Builtin => "builtin",
            Self::Command => "command",
            Self::CommandSeparator => "commandseparator",
            Self::Path => "path",
            Self::PathPrefix => "path_prefix",
            Self::SingleQuotedArgument => "single-quoted-argument",
            Self::DoubleQuotedArgument => "double-quoted-argument",
            Self::Variable => "dollar-double-quoted-argument",
            Self::CommandSubstitution => "command-substitution",
            Self::SingleHyphenOption => "single-hyphen-option",
            Self::DoubleHyphenOption => "double-hyphen-option",
            Self::Assign => "assign",
            Self::Redirection => "redirection",
            Self::Comment => "comment",
        }
    }
}

/// Reedline highlighter for common shell tokens.
pub struct NiubashSyntaxHighlighter {
    styles: HashMap<SyntaxKind, Style>,
    commands: HashSet<String>,
    completion_state: Option<Arc<Mutex<CompletionState>>>,
    /// GAP-7 (niubash#863): the editor flavor's handle on the
    /// REPL's shell — the known-command probe reads the live
    /// completion view through one short completion attempt opened
    /// on it. `None` for highlighters built without a shell (their
    /// probe falls back to the process environment, as before).
    shell: Option<crate::shell::EditorShellHandle>,
    /// Live-probe memo for highlighters built without engine state; the
    /// state-carrying path shares [`CompletionState::command_probe`] instead.
    local_probe: Mutex<CommandProbe>,
    max_length: Option<usize>,
}

impl NiubashSyntaxHighlighter {
    pub fn new(config: &SyntaxHighlightConfig) -> Self {
        Self::new_with_commands(config, std::iter::empty::<String>())
    }

    pub fn new_with_commands<I, S>(config: &SyntaxHighlightConfig, commands: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self::new_with_commands_internal(config, commands, None)
    }

    pub fn new_with_commands_and_state<I, S>(
        config: &SyntaxHighlightConfig,
        commands: I,
        completion_state: Arc<Mutex<CompletionState>>,
    ) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self::new_with_commands_internal(config, commands, Some(completion_state))
    }

    fn new_with_commands_internal<I, S>(
        config: &SyntaxHighlightConfig,
        commands: I,
        completion_state: Option<Arc<Mutex<CompletionState>>>,
    ) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut styles = default_styles();
        for (key, value) in &config.styles {
            if let Some(kind) = kind_from_style_key(key) {
                let default = styles.get(&kind).copied().unwrap_or_default();
                styles.insert(kind, parse_style(value, default));
            }
        }

        // The static seed is I/O-free: the engine's builtin names and
        // the curated common list. PATH names are answered by the lazily
        // built PATH image (`probe_indexed`) instead of a full PATH scan
        // at editor build — that scan stat()ed every PATH entry before
        // the first prompt (and again on every editor rebuild), and its
        // snapshot never retired when PATH changed afterwards.
        let mut command_set: HashSet<String> = CommandCompleter::get_builtin_commands()
            .into_iter()
            .chain(CommandCompleter::get_common_commands())
            .map(|command| fold_command_name(&command))
            .collect();
        command_set.extend(
            commands
                .into_iter()
                .map(|command| fold_command_name(command.as_ref())),
        );

        Self {
            styles,
            commands: command_set,
            completion_state,
            shell: None,
            local_probe: Mutex::new(CommandProbe::default()),
            max_length: config.max_length,
        }
    }

    /// GAP-7 (niubash#863): attach the editor shell handle (the
    /// REPL's editor instance). The handle's safety contract is
    /// documented on `EditorShellHandle`.
    pub fn with_shell(
        mut self,
        shell: std::rc::Rc<std::cell::RefCell<crate::shell::Shell>>,
    ) -> Self {
        self.shell = Some(crate::shell::EditorShellHandle::new(shell));
        self
    }

    fn style(&self, kind: SyntaxKind) -> Style {
        self.styles.get(&kind).copied().unwrap_or_default()
    }

    /// The backing directory for the session's `/tmp`: the value the
    /// shell syncs into the shared completion state (engine-resolved
    /// from the session env, so a session TMPDIR assignment moves it
    /// immediately — niubash#627 G2). Highlighters built without
    /// engine state fall back to the process temp dir.
    /// The backing directory for the session's `/tmp`: the value the
    /// shell syncs into the shared completion state (engine-resolved
    /// from the session env, so a session TMPDIR assignment moves it
    /// immediately — niubash#627 G2). Highlighters built without
    /// engine state fall back to the process temp dir.
    fn session_tmp_base(&self) -> PathBuf {
        self.completion_state
            .as_ref()
            .and_then(|state| state.lock().ok())
            .map(|state| state.tmp_base.clone())
            .unwrap_or_else(std::env::temp_dir)
    }

    /// The engine token view of `line` (GAP-9, niubash#863): the
    /// live session's view when this highlighter carries the
    /// editor shell — a plain `&self` read through the handle
    /// (the Q-H shape: never a completion attempt) — the
    /// stateless oracle's view otherwise. `Session` is
    /// deliberately `!Send` (rubash pins it with
    /// `PhantomData<Rc<()>>`), so a shell-less highlighter
    /// cannot own a fallback session and stay `Send` for
    /// ruline's `Highlighter`; the oracle is the fallback, the
    /// same one the completion contexts use.
    fn token_view(&self, line: &str) -> rubash::api::TokenView {
        if let Some(handle) = &self.shell {
            handle.with_shell_mut(|shell| shell.session().token_view(line))
        } else {
            crate::completion::stateless_token_view(line)
        }
    }
}

impl Highlighter for NiubashSyntaxHighlighter {
    fn highlight(&self, line: &str, _cursor: usize) -> StyledText {
        if self
            .max_length
            .map(|max| line.chars().count() > max)
            .unwrap_or(false)
        {
            return plain_text(line);
        }

        let view = self.token_view(line);
        if view.tokens.is_empty() {
            return plain_text(line);
        }

        let mut styled = StyledText::new();
        let mut pos = 0;
        // One `/tmp` base per paint, not one lock + PathBuf clone per word.
        let tmp_base = self.session_tmp_base();

        for span in &view.tokens {
            if pos < span.start {
                styled.push((
                    self.style(SyntaxKind::Default),
                    line[pos..span.start].to_string(),
                ));
            }

            let kind = self.classify_span(span, &tmp_base);
            styled.push((self.style(kind), span.text.clone()));
            pos = span.end;
        }

        if pos < line.len() {
            styled.push((self.style(SyntaxKind::Default), line[pos..].to_string()));
        }

        styled
    }
}

fn plain_text(line: &str) -> StyledText {
    let mut styled = StyledText::new();
    styled.push((Style::new(), line.to_string()));
    styled
}

impl NiubashSyntaxHighlighter {
    /// The style of one engine token span (GAP-9, niubash#863).
    /// Separators, redirections, comments and here-doc bodies
    /// map straight off the span kind; word-shaped spans map off
    /// the engine-folded role — Reserved / Assignment / Builtin
    /// are the engine's verdicts, not the retired host tables.
    fn classify_span(&self, span: &rubash::api::TokenSpan, tmp_base: &Path) -> SyntaxKind {
        use rubash::api::{TokenKindView, TokenRole};
        match span.kind {
            TokenKindView::Comment => SyntaxKind::Comment,
            TokenKindView::HereDocBody => SyntaxKind::Default,
            TokenKindView::RedirectOut
            | TokenKindView::RedirectIn
            | TokenKindView::Append
            | TokenKindView::RedirectErr
            | TokenKindView::RedirectErrAppend
            | TokenKindView::HereDoc
            | TokenKindView::HereString => SyntaxKind::Redirection,
            kind if kind.is_separator() => SyntaxKind::CommandSeparator,
            _ => match span.role {
                TokenRole::Reserved => SyntaxKind::ReservedWord,
                TokenRole::Assignment => SyntaxKind::Assign,
                TokenRole::Builtin => SyntaxKind::Builtin,
                TokenRole::RedirectTarget => {
                    path_kind(&unquote_word(&span.text), tmp_base).unwrap_or(SyntaxKind::Default)
                }
                TokenRole::Plain => self.classify_plain_word(span, tmp_base),
            },
        }
    }

    /// A word-shaped span the engine roles `Plain`: the
    /// command-position chain when the span stands where a
    /// command word may stand, the argument chain otherwise.
    /// The span's `command_position` replaces the retired
    /// scanner's `expect_command` state; the `role` already
    /// settled the reserved-word / builtin / prefix-assignment
    /// questions, so this chain only keeps the host-owned
    /// decisions — REPL-only commands, the known-command probe,
    /// and the path fallback.
    fn classify_plain_word(&self, span: &rubash::api::TokenSpan, tmp_base: &Path) -> SyntaxKind {
        if span.command_position {
            let unquoted = unquote_word(&span.text);
            // REPL-only commands (`self-update`, `update-niubash`,
            // `logout`) never resolve on PATH, but the interactive
            // shell accepts them, so color them like builtins
            // instead of unknown tokens (niu#260).
            if crate::repl::is_repl_reserved_command(&unquoted) {
                return SyntaxKind::Builtin;
            }
            if self.is_known_command(&unquoted) {
                return SyntaxKind::Command;
            }
            if let Some(path_kind) = path_kind(&unquoted, tmp_base) {
                return path_kind;
            }
            return SyntaxKind::UnknownToken;
        }
        classify_argument_word(&span.text, tmp_base)
    }
}

/// The argument-position chain, unchanged from the retired
/// scanner's: quotes, command substitution, variables, options,
/// then a trailing assignment, then the path fallback.
fn classify_argument_word(word: &str, tmp_base: &Path) -> SyntaxKind {
    if word.starts_with('\'') {
        return SyntaxKind::SingleQuotedArgument;
    }
    if word.starts_with('"') {
        return SyntaxKind::DoubleQuotedArgument;
    }
    if word.contains("$(") || word.contains('`') {
        return SyntaxKind::CommandSubstitution;
    }
    if contains_variable(word) {
        return SyntaxKind::Variable;
    }
    if word.starts_with("--") {
        return SyntaxKind::DoubleHyphenOption;
    }
    if word.starts_with('-') && word.len() > 1 {
        return SyntaxKind::SingleHyphenOption;
    }
    if is_assignment(&unquote_word(word)) {
        return SyntaxKind::Assign;
    }
    path_kind(&unquote_word(word), tmp_base).unwrap_or(SyntaxKind::Default)
}

fn is_assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    match chars.next() {
        Some(ch) if ch == '_' || ch.is_ascii_alphabetic() => {}
        _ => return false,
    }
    chars.all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
}

include!("syntax_highlighting_known_cmd.rs");

fn kind_from_style_key(key: &str) -> Option<SyntaxKind> {
    let key = key.to_ascii_lowercase();
    [
        SyntaxKind::Default,
        SyntaxKind::UnknownToken,
        SyntaxKind::ReservedWord,
        SyntaxKind::Builtin,
        SyntaxKind::Command,
        SyntaxKind::CommandSeparator,
        SyntaxKind::Path,
        SyntaxKind::PathPrefix,
        SyntaxKind::SingleQuotedArgument,
        SyntaxKind::DoubleQuotedArgument,
        SyntaxKind::Variable,
        SyntaxKind::CommandSubstitution,
        SyntaxKind::SingleHyphenOption,
        SyntaxKind::DoubleHyphenOption,
        SyntaxKind::Assign,
        SyntaxKind::Redirection,
        SyntaxKind::Comment,
    ]
    .into_iter()
    .find(|kind| kind.style_key() == key)
}

fn default_styles() -> HashMap<SyntaxKind, Style> {
    HashMap::from([
        (SyntaxKind::Default, Style::new()),
        (SyntaxKind::UnknownToken, Style::new().fg(Color::Red)),
        (
            SyntaxKind::ReservedWord,
            Style::new().bold().fg(Color::Purple),
        ),
        (SyntaxKind::Builtin, Style::new().fg(Color::Cyan)),
        (SyntaxKind::Command, Style::new().fg(Color::Green)),
        (SyntaxKind::CommandSeparator, Style::new().bold()),
        (SyntaxKind::Path, Style::new().underline().fg(Color::Cyan)),
        (SyntaxKind::PathPrefix, Style::new().fg(Color::Cyan)),
        (
            SyntaxKind::SingleQuotedArgument,
            Style::new().fg(Color::Yellow),
        ),
        (
            SyntaxKind::DoubleQuotedArgument,
            Style::new().fg(Color::Yellow),
        ),
        (SyntaxKind::Variable, Style::new().fg(Color::LightPurple)),
        (
            SyntaxKind::CommandSubstitution,
            Style::new().fg(Color::LightPurple),
        ),
        (SyntaxKind::SingleHyphenOption, Style::new().fg(Color::Blue)),
        (SyntaxKind::DoubleHyphenOption, Style::new().fg(Color::Blue)),
        (SyntaxKind::Assign, Style::new().fg(Color::LightCyan)),
        (SyntaxKind::Redirection, Style::new().fg(Color::Yellow)),
        (SyntaxKind::Comment, Style::new().fg(Color::DarkGray)),
    ])
}

#[path = "syntax_highlighting_probe.rs"]
mod probe;
#[cfg(all(test, unix))]
pub(crate) use probe::dir_listing_scan_count;
use probe::*;

#[cfg(test)]
#[path = "syntax_highlighting_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "syntax_highlighting_perf_tests.rs"]
mod perf_tests;

#[cfg(test)]
#[path = "syntax_highlighting_bench.rs"]
mod bench;
