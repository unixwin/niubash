/// Keep the raw prefix through the last unquoted colon. Drive words
/// have `:` scoped out of COMP_WORDBREAKS by Shell::drive_completion.
fn colon_completion_prefix<'a>(typed: &'a str, env: &HashMap<String, String>) -> Option<&'a str> {
    if !typed.contains(':')
        || env
            .get("COMP_WORDBREAKS")
            .is_some_and(|breaks| !breaks.is_empty() && !breaks.contains(':'))
    {
        return None;
    }
    let mut prefix = None;
    let mut quote = None;
    let mut chars = typed.char_indices();
    while let Some((i, ch)) = chars.next() {
        match ch {
            '\\' if quote != Some('\'') => {
                chars.next();
            }
            _ if quote == Some(ch) => quote = None,
            '\'' | '"' if quote.is_none() => quote = Some(ch),
            ':' if quote.is_none() => prefix = Some(&typed[..=i]),
            _ => {}
        }
    }
    prefix
}

fn should_append_completion_whitespace(completion: &str) -> bool {
    let unquoted = completion.trim_end_matches('"').trim_end_matches('\'');
    let value = unquoted.trim_end();
    // A backslash escaping a trailing blank is part of the filename,
    // not a directory separator. Paired backslashes escape each other.
    if value.ends_with('\\') && unquoted[value.len()..].starts_with([' ', '\t']) {
        return value.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1;
    }
    !(value.ends_with('/') || value.ends_with('\\'))
}

/// Run a registered shell-function completion through the open
/// completion attempt and shape its candidates. The function is
/// resolved by the command word against the compdef registry the
/// driver captured into the attempt's host faces; its candidates
/// are filtered by the current word prefix. Without an attempt
/// there is no compdef source (the retired bridge's absence
/// produced the same `None`).
fn compdef_suggestions(
    context: &CompletionContext,
    engine: Option<&mut AttemptRun<'_, '_>>,
) -> Option<CompletionResult> {
    if context.is_command_position() {
        return None;
    }
    let engine = engine?;
    let command_word = command_words_before_cursor(context)?.first()?.clone();
    let cword = comp_cword(context);
    let function = engine
        .faces
        .compdefs
        .iter()
        .find(|(cmd, _)| cmd == &command_word)
        .map(|(_, function)| function.clone())?;

    // COMP_WORDS includes the word being completed, matching bash.
    // `command_words_before_cursor` splits the segment up to the cursor,
    // so its last element already IS the in-progress word when the cursor
    // sits inside one — pushing `current_word` again handed compdef
    // functions a duplicated final word (B5: `mycmd c` produced
    // NIU_COMP_WORDS "mycmd c c"). When the cursor follows whitespace,
    // the word being completed is the empty word after the last complete
    // word; it still occupies the COMP_CWORD slot, so append it as an
    // empty element (bash COMP_WORDS=(mycmd "") with COMP_CWORD=1).
    let mut words = command_words_before_cursor(context)?;
    let current_word = context.get_current_word().unwrap_or_default();
    let appending = context
        .input
        .get(..context.cursor_pos.min(context.input.len()))
        .and_then(|input| input.chars().last())
        .is_some_and(char::is_whitespace);
    if appending {
        words.push(String::new());
    }

    let entries = run_compdef_through_attempt(engine.attempt, &function, &words, cword);
    if entries.is_empty() {
        return None;
    }

    let mut completions = Vec::new();
    let mut descriptions = Vec::new();
    for (value, description) in entries {
        // niubash#851: honor the configured matcher (case sensitivity
        // and Prefix/Substring mode) like every other candidate
        // source — the hardcoded case-sensitive `starts_with` here
        // silently under-delivered compdef candidates under an
        // insensitive/substring configuration.
        if !current_word.is_empty()
            && !appending
            && !context.behavior.matches(&value, current_word.as_str())
        {
            continue;
        }
        completions.push(value);
        descriptions.push(description);
    }
    if completions.is_empty() {
        return None;
    }
    Some(CompletionResult::with_descriptions(
        completions,
        descriptions,
    ))
}

/// Run one compdef function through the open attempt's function
/// face (GAP-7, niubash#863) — the guard form of the retired
/// `Shell::run_compdef_function`, with the same contract:
///
/// The function sees the command line through `NIU_COMP_WORDS` (space
/// joined) and `NIU_COMP_CWORD` (bash COMP_CWORD semantics), passed
/// as the call's temporary env — the guard restores both when the
/// call returns. It writes back `NIU_COMP_RESULT` with one candidate
/// per line, shaped `value` or `value<TAB>description`. Compdef
/// functions must not print to stdout: completion runs while the
/// line editor owns the terminal. `NIU_COMP_RESULT` is deliberately
/// NOT unset here — the guard exposes no post-call mutation face —
/// the driver unsets it once the attempt drops
/// (`Shell::drive_completion`), before any later command can
/// observe it.
pub(crate) fn run_compdef_through_attempt(
    attempt: &mut rubash::api::CompletionAttempt<'_>,
    function: &str,
    words: &[String],
    cword: usize,
) -> Vec<(String, Option<String>)> {
    let joined = words.join(" ");
    if let Err(err) = attempt.call_function_with_env(
        function,
        std::iter::empty::<String>(),
        [
            ("NIU_COMP_WORDS", joined.as_str()),
            ("NIU_COMP_CWORD", cword.to_string().as_str()),
        ],
    ) {
        log::warn!("completion function '{}' failed: {}", function, err);
    }

    // The stored read (GAP-6's `variable_value`): the result
    // channel is a plain assignment by contract, where the stored
    // read and the retired method's expansion read agree; the
    // guard exposes no `&mut` variables view for the expansion
    // form.
    let result = attempt.session().variable_value("NIU_COMP_RESULT");

    result
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| match line.split_once('\t') {
            Some((value, description)) => (
                value.trim().to_string(),
                Some(description.trim().to_string()),
            ),
            None => (line.to_string(), None),
        })
        .collect()
}

/// Words of the current command segment before the cursor (the compdef
/// call's COMP_WORDS/COMP_CWORD inputs). Moved here from the retired
/// completion::runtime module — this file is their only consumer.
fn command_words_before_cursor(context: &CompletionContext) -> Option<Vec<String>> {
    // GAP-9 (niubash#863): the words are the token view's segment
    // derivation — the segment after the last top-level separator,
    // each word's dequoted value, from the one grammar. This
    // retires both the completer's private splitter and its
    // separator rescan: niubash#836's quoted-separator shapes
    // (`mycmd "a|b" <TAB>`) are the lexer's own verdicts now.
    let words: Vec<String> = context
        .view()
        .segment_words_before(context.cursor())
        .into_iter()
        .map(|span| span.value.clone())
        .collect();
    (!words.is_empty()).then_some(words)
}

fn comp_cword(context: &CompletionContext) -> usize {
    let Some(words) = command_words_before_cursor(context) else {
        return 0;
    };
    if context
        .input
        .get(..context.cursor_pos.min(context.input.len()))
        .and_then(|input| input.chars().last())
        .is_some_and(char::is_whitespace)
    {
        words.len()
    } else {
        words.len().saturating_sub(1)
    }
}

#[derive(Debug, Eq, PartialEq)]
struct CwdPathCandidate {
    is_dir: bool,
    value: String,
    /// The LS_COLORS style (niubash#743); not part of ordering.
    style: Option<nu_ansi_term::Style>,
}

impl Ord for CwdPathCandidate {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        match (self.is_dir, other.is_dir) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            _ => self
                .value
                .to_ascii_lowercase()
                .cmp(&other.value.to_ascii_lowercase())
                .then_with(|| self.value.cmp(&other.value)),
        }
    }
}

impl PartialOrd for CwdPathCandidate {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Completer for NiubashCompleter {
    fn complete(&mut self, line: &str, pos: usize) -> ReedlineCompletionResult {
        // Through the inherent `complete` so an editor-flavor
        // completer drives the call through a completion attempt
        // (GAP-7, niubash#863) — the trait surface is how reedline's
        // menus invoke this completer at a live Tab.
        ReedlineCompletionResult::fresh(self.complete(line, pos))
    }
}

/// Escape a single path segment so it is safe to insert into a shell line.
/// Mirrors the escaping rules used by `path::shell_escape_path` but does not
/// include quoting, because command-position suggestions are full tokens and
/// the trailing `/` should remain visible to the user.
fn shell_escape_path_segment(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        if matches!(
            ch,
            ' ' | '\t'
                | '\\'
                | '\''
                | '"'
                | '$'
                | '`'
                | '!'
                | '&'
                | ';'
                | '('
                | ')'
                | '<'
                | '>'
                | '|'
                | '*'
                | '?'
                | '['
                | ']'
                | '{'
                | '}'
        ) {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}
