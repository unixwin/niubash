//! Readline alias-position expansion helpers for [`super`] (extracted from `readline_commands.rs`, Refs #894).

/// Alias expansion of LINE, a direct port of GNU's
/// `alias_expand` (alias.c:465) with its `skipws` (:353),
/// `rd_token` (:438), and `skipquotes` (:308) — the function
/// `shell_expand_line` applies (bashline.c:3003-3011). The scan is
/// purely textual (byte-wise, like the C), which fixes the
/// observable details:
///
/// - whitespace and quoted/backslash-quoted stretches are copied
///   verbatim by the skip pass and are never alias candidates;
/// - the first token, a token after a command separator
///   (`\r\n;|&(` — including separators the skip pass crossed),
///   and the token after a value that ends in a blank are the
///   only candidates; a token containing a backslash never
///   expands;
/// - the value replaces the token VERBATIM: a trailing-blank
///   value plus the original separating blank yields two blanks
///   (`g st` with `g='git '` gives `git  status`), and the
///   substituted text is NOT rescanned, so a value whose first
///   word names another alias stays as written (`a='ll -h'`
///   gives `ll -h`, not the chain) — both confirmed against the
///   oracle binary's M-C-e. Chain expansion is the parser's
///   business when the line executes, not this function's.
pub fn expand_alias_positions(line: &str, aliases: &[(String, String)]) -> String {
    let lookup = |word: &str| -> Option<&str> {
        aliases
            .iter()
            .find(|(name, _)| name == word)
            .map(|(_, value)| value.as_str())
    };
    let bytes = line.as_bytes();
    let at = |p: usize| -> u8 { bytes.get(p).copied().unwrap_or(0) };
    let command_separator = |c: u8| matches!(c, b'\r' | b'\n' | b';' | b'|' | b'&' | b'(');

    let mut out: Vec<u8> = Vec::with_capacity(line.len());
    let mut i = 0usize;
    let mut command_word = true;
    let mut expand_next = false;
    loop {
        let start = i;
        i = alias_skipws(bytes, i, &mut command_word);
        if start == i && i >= bytes.len() {
            break;
        }
        out.extend_from_slice(&bytes[start..i]);

        let real_start = i;
        if command_separator(at(i)) {
            command_word = true;
        }
        let mut expand_this_token = command_word || expand_next;
        expand_next = false;

        let tok_start = i;
        i = alias_rd_token(bytes, i);
        let mut tl = i - tok_start;
        if tl == 0 && i < bytes.len() {
            // A single-character token, probably a delimiter.
            tl = 1;
            i += 1;
        }
        // Token boundaries fall on ASCII delimiters, so the token
        // is always whole UTF-8; the fallback is defensive only.
        let token = std::str::from_utf8(&bytes[tok_start..tok_start + tl]).unwrap_or("");
        if token.contains('\\') {
            expand_this_token = false;
        }
        let mut expanded = false;
        if !token.is_empty() && expand_this_token {
            if let Some(value) = lookup(token) {
                out.extend_from_slice(value.as_bytes());
                if matches!(value.bytes().last(), Some(b' ') | Some(b'\t')) {
                    expand_next = true;
                }
                expanded = true;
            }
        }
        if !expanded {
            out.extend_from_slice(&bytes[real_start..real_start + tl]);
        }
        command_word = false;
    }
    String::from_utf8(out).unwrap_or_else(|_| line.to_string())
}

/// `skipquotes` (alias.c:308): the index of the quote closing
/// the quoted string that opens at START (or the end of input).
fn alias_skipquotes(bytes: &[u8], start: usize) -> usize {
    let delimiter = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 1;
            if i >= bytes.len() {
                break;
            }
            i += 1;
            continue;
        }
        if bytes[i] == delimiter {
            return i;
        }
        i += 1;
    }
    i
}

/// `skipws` (alias.c:353): skip whitespace, quoted strings,
/// backslash-quoted words, and command separators (crossing a
/// separator marks the next token a command word). The caller
/// copies the skipped span verbatim.
fn alias_skipws(bytes: &[u8], start: usize, command_word: &mut bool) -> usize {
    let at = |p: usize| -> u8 { bytes.get(p).copied().unwrap_or(0) };
    let mut i = start;
    let mut pass_next = false;
    let mut backslash_quoted_word = false;
    while i < bytes.len() {
        let c = bytes[i];
        if pass_next {
            pass_next = false;
            i += 1;
            continue;
        }
        if c == b' ' || c == b'\t' {
            backslash_quoted_word = false;
            i += 1;
            continue;
        }
        if c == b'\\' {
            if i + 1 >= bytes.len() {
                break;
            }
            if at(i + 1).is_ascii_alphabetic() {
                backslash_quoted_word = true;
            } else {
                pass_next = true;
            }
            i += 1;
            continue;
        }
        if c == b'\'' || c == b'"' {
            i = alias_skipquotes(bytes, i);
            if i >= bytes.len() {
                break;
            }
            if at(i + 1).is_ascii_alphabetic() {
                backslash_quoted_word = true;
            }
            i += 1;
            continue;
        }
        if backslash_quoted_word {
            i += 1;
            continue;
        }
        if matches!(c, b'\r' | b'\n' | b';' | b'|' | b'&' | b'(') {
            *command_word = true;
            i += 1;
            continue;
        }
        break;
    }
    i
}

/// `rd_token` (alias.c:438): the index one past the token that
/// starts at START — a run of token characters (anything but
/// whitespace and the self-delimiting set ` \t\n\r;|&()`), with
/// backslash escapes and quoted stretches consumed whole.
fn alias_rd_token(bytes: &[u8], start: usize) -> usize {
    let self_delimiting = |c: u8| {
        matches!(
            c,
            b' ' | b'\t' | b'\n' | b'\r' | b';' | b'|' | b'&' | b'(' | b')'
        )
    };
    let mut i = start;
    while i < bytes.len() && !self_delimiting(bytes[i]) {
        if bytes[i] == b'\\' {
            i += 1;
            if i >= bytes.len() {
                break;
            }
            i += 1;
            continue;
        }
        if bytes[i] == b'\'' || bytes[i] == b'"' {
            i = alias_skipquotes(bytes, i);
            if i >= bytes.len() {
                break;
            }
            i += 1;
            continue;
        }
        i += 1;
    }
    i
}
