/// All history-completion candidates for WORD, per
/// `history_completion_generator` (bashline.c:3782-3807): every
/// token of every history entry (walked newest first) is collected,
/// the list is sorted, and the generator yields the tokens that
/// start with WORD. The returned list is sorted and deduplicated —
/// the completion machinery presents each distinct match once.
pub fn history_completion_matches(entries: &[String], word: &str) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for entry in entries.iter().rev() {
        all.extend(history_tokens(entry));
    }
    all.sort();
    all.into_iter()
        .filter(|token| token.starts_with(word))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// `rl_complete_internal` inserts when several matches agree).
pub fn common_prefix(matches: &[String]) -> String {
    let Some(first) = matches.first() else {
        return String::new();
    };
    let mut end = first.len();
    for other in &matches[1..] {
        let shared = first
            .chars()
            .zip(other.chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum::<usize>()
            .min(end);
        end = shared;
        if end == 0 {
            break;
        }
    }
    first[..end].to_string()
}

/// The text one completion press inserts for MATCHES, given the word
/// being completed — `rl_complete_internal`'s default (non-listing)
/// outcome: a lone match is inserted whole, with the word-breaking
/// space GNU appends after a complete filename; several matches
/// insert their longest common prefix. `None` means the press made
/// no progress (it dings in GNU).
pub fn completion_replacement(matches: &[String], word: &str) -> Option<String> {
    match matches {
        [] => None,
        [only] => {
            let mut replacement = only.clone();
            let bare = replacement
                .trim_end_matches('"')
                .trim_end_matches('\'')
                .trim_end();
            if !(bare.ends_with('/') || bare.ends_with('\\')) {
                replacement.push(' ');
            }
            Some(replacement)
        }
        many => {
            let prefix = common_prefix(many);
            (prefix != word).then_some(prefix)
        }
    }
}

/// One line of GNU history expansion (`histexpand.c`
/// `history_expand`), the first step of `shell_expand_line`
/// (bashline.c:2989-2991): ENTRIES are the session history, oldest
/// first, addressed from base 1 like the engine's own snapshot
/// (`HistSnapshot`). HISTCHARS is the session's `histchars` value
/// (`!^#` by default) and POSIX the session's posix mode — the
/// same context the engine builds for its interactive lines.
/// Returns `None` on an expansion error (GNU status -1: the
/// command fails and the line stays as it was).
pub fn history_expand_line(
    line: &str,
    entries: &[String],
    histchars: Option<&str>,
    posix: bool,
) -> Option<String> {
    struct Lookup<'a> {
        entries: &'a [String],
    }
    impl rubash::history_expand::HistLookup for Lookup<'_> {
        fn base(&self) -> usize {
            1
        }
        fn length(&self) -> usize {
            self.entries.len()
        }
        fn get(&self, offset: usize) -> Option<&str> {
            if offset >= 1 {
                self.entries.get(offset - 1).map(String::as_str)
            } else {
                None
            }
        }
    }
    let mut chars = rubash::history_expand::HistChars::default();
    if let Some(value) = histchars {
        let mut it = value.chars();
        if let Some(c) = it.next() {
            chars.expand = c;
        }
        if let Some(c) = it.next() {
            chars.subst = c;
        }
        if let Some(c) = it.next() {
            chars.comment = c;
        }
    }
    let ctx = rubash::history_expand::HistCtx { chars, posix };
    let mut state = rubash::history_expand::HistEngineState::default();
    let result = rubash::history_expand::history_expand(line, &Lookup { entries }, &mut state, ctx);
    if result.status < 0 {
        None
    } else {
        Some(result.text)
    }
}
