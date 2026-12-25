/// Remove `cleared` lines from raw (still-encoded) file lines as a
/// subsequence starting at `start`: for each cleared line in order, drop
/// its first occurrence at or after the previous drop. Lines before
/// `start` predate the session and are never its own; a cleared line with
/// no occurrence left is simply gone already. Multiplicity is honored:
/// clearing the same line twice removes two occurrences.
/// niubash#733: one entry of the raw history file as the session-end
/// reconcile sees it: the entry's raw line plus the `#<epoch>` stamp
/// lines preceding it. The reader consumes a stamp line as the
/// FOLLOWING entry's timestamp (histfile.c:140 HIST_TIMESTAMP_START;
/// see `is_stamp_line`), so in the raw file a stamp and its entry are
/// one unit: the reconcile must never remove or truncate one without
/// the other — an orphaned stamp re-pairs with the next surviving
/// entry at the next load. Stamp lines with no following entry (a
/// dangling tail a foreign writer left) form a unit with no entry:
/// cleared text never matches it, and HISTFILESIZE never counts it.
struct HistoryFileUnit {
    /// The stamp lines preceding the entry, in file order.
    stamps: Vec<String>,
    /// The entry's raw (encoded) line, when one follows the stamps.
    entry: Option<String>,
}

impl HistoryFileUnit {
    /// Raw file lines this unit occupies.
    fn raw_len(&self) -> usize {
        self.stamps.len() + usize::from(self.entry.is_some())
    }

    /// The unit's raw lines, in file order.
    fn into_lines(self) -> impl Iterator<Item = String> {
        self.stamps.into_iter().chain(self.entry)
    }
}

/// niubash#733: group raw history-file lines into entry+stamp units.
/// The grouping partitions the input exactly — flattening the units
/// reproduces the original line sequence — so on a file without
/// stamp lines every unit is a single entry line and the reconcile
/// behaves exactly as the raw-line model did.
fn group_history_file_units(lines: Vec<String>) -> Vec<HistoryFileUnit> {
    let mut units = Vec::new();
    let mut stamps: Vec<String> = Vec::new();
    for line in lines {
        if is_stamp_line(&line) {
            stamps.push(line);
        } else {
            units.push(HistoryFileUnit {
                stamps: std::mem::take(&mut stamps),
                entry: Some(line),
            });
        }
    }
    if !stamps.is_empty() {
        units.push(HistoryFileUnit {
            stamps,
            entry: None,
        });
    }
    units
}

/// niubash#733: how many units sit completely inside the first
/// `raw_lines` raw lines — the unit coordinate of a raw-line boundary
/// (the session ledger keeps its base window in raw lines,
/// `SessionLedger::base_lines`; the reconcile translates it against
/// the actual file it is about to rewrite).
fn units_within_raw_prefix(units: &[HistoryFileUnit], raw_lines: usize) -> usize {
    let mut covered = 0usize;
    let mut count = 0usize;
    for unit in units {
        if covered + unit.raw_len() > raw_lines {
            break;
        }
        covered += unit.raw_len();
        count += 1;
    }
    count
}

/// niubash#733: cleared-line removal on entry+stamp units — the
/// forward-subsequence match runs on entry lines (encoded, exactly
/// as the raw-line model matched them), and a matched unit leaves
/// with all its stamp lines.
fn remove_cleared_units(
    units: Vec<HistoryFileUnit>,
    cleared: &[String],
    start: usize,
) -> Vec<HistoryFileUnit> {
    let encoded: Vec<String> = cleared.iter().map(|c| encode_history_line(c)).collect();
    let mut out = Vec::with_capacity(units.len());
    let mut next = 0usize;
    for (index, unit) in units.into_iter().enumerate() {
        if index >= start
            && next < encoded.len()
            && unit.entry.as_deref() == Some(encoded[next].as_str())
        {
            next += 1;
        } else {
            out.push(unit);
        }
    }
    out
}

/// The HISTCONTROL bits the record path consults (niubash#646),
/// mirroring bashhist.c check_history_control: values are
/// colon-separated tokens; `ignoreboth` is ignorespace + ignoredups;
/// unknown tokens are ignored, as are the values when the variable is
/// unset or empty.
#[derive(Clone, Copy, Default)]
struct HistControl {
    ignore_space: bool,
    ignore_dups: bool,
    erase_dups: bool,
}

impl HistControl {
    fn parse(value: &str) -> Self {
        let mut control = Self::default();
        for token in value.split(':') {
            match token {
                "ignorespace" => control.ignore_space = true,
                "ignoredups" => control.ignore_dups = true,
                "ignoreboth" => {
                    control.ignore_space = true;
                    control.ignore_dups = true;
                }
                "erasedups" => control.erase_dups = true,
                _ => {}
            }
        }
        control
    }
}

/// Mirror of bashhist.c history_should_ignore (niubash#646): the
/// colon-separated HISTIGNORE patterns are trimmed, empty ones are
/// skipped, `&` anywhere in a pattern is replaced by the previous
/// history entry's text, and the (substituted) pattern must match the
/// WHOLE line as a shell glob. The engine's own copy of this function
/// (rubash history.rs) is private to the engine's session list, so the
/// host carries the same semantics for the REPL record path.
fn history_should_ignore(line: &str, last_entry: &str, histignore: &str) -> bool {
    if histignore.is_empty() {
        return false;
    }
    for raw in histignore.split(':') {
        let pattern = raw.trim();
        if pattern.is_empty() {
            continue;
        }
        let substituted = pattern.replace('&', last_entry);
        let pattern_chars: Vec<char> = substituted.chars().collect();
        let line_chars: Vec<char> = line.chars().collect();
        if glob_full_match(&pattern_chars, &line_chars) {
            return true;
        }
    }
    false
}

/// Whole-string shell glob match (`*`, `?`, `[...]` classes with
/// ranges and `^`/`!` negation, `\` quoting the next character) — the
/// fnmatch semantics HISTIGNORE patterns use, without fnmatch's
/// pathname/period flags (bashhist.c passes 0 flags beyond the
/// extended-glob toggle, and history lines are not pathnames).
fn glob_full_match(pattern: &[char], text: &[char]) -> bool {
    glob_match_at(pattern, 0, text, 0)
}

fn glob_match_at(pattern: &[char], mut pi: usize, text: &[char], mut ti: usize) -> bool {
    while pi < pattern.len() {
        match pattern[pi] {
            '*' => {
                let mut star_end = pi;
                while star_end < pattern.len() && pattern[star_end] == '*' {
                    star_end += 1;
                }
                if star_end == pattern.len() {
                    return true;
                }
                for skip in ti..=text.len() {
                    if glob_match_at(pattern, star_end, text, skip) {
                        return true;
                    }
                }
                return false;
            }
            '?' => {
                if ti >= text.len() {
                    return false;
                }
                pi += 1;
                ti += 1;
            }
            '[' => {
                if ti >= text.len() {
                    return false;
                }
                match glob_class_match(pattern, pi, text[ti]) {
                    Some((true, next)) => {
                        pi = next;
                        ti += 1;
                    }
                    Some((false, _)) => return false,
                    None => {
                        // No closing bracket: a literal '['.
                        if text[ti] != '[' {
                            return false;
                        }
                        pi += 1;
                        ti += 1;
                    }
                }
            }
            '\\' if pi + 1 < pattern.len() => {
                if ti >= text.len() || text[ti] != pattern[pi + 1] {
                    return false;
                }
                pi += 2;
                ti += 1;
            }
            literal => {
                if ti >= text.len() || text[ti] != literal {
                    return false;
                }
                pi += 1;
                ti += 1;
            }
        }
    }
    ti == text.len()
}

fn next_class_char(pattern: &[char], index: usize) -> Option<(char, usize)> {
    let ch = *pattern.get(index)?;
    if ch == '\\' {
        pattern.get(index + 1).map(|&escaped| (escaped, index + 2))
    } else {
        Some((ch, index + 1))
    }
}

/// Match one character against a `[...]` class starting at
/// `pattern[start]`. Returns `(matched, index just past ']'`), or
/// `None` when the class is unterminated (the `[` is literal then).
fn glob_class_match(pattern: &[char], start: usize, c: char) -> Option<(bool, usize)> {
    let mut i = start + 1;
    let negated = i < pattern.len() && (pattern[i] == '^' || pattern[i] == '!');
    if negated {
        i += 1;
    }
    let mut matched = false;
    let mut first = true;
    while i < pattern.len() && (pattern[i] != ']' || first) {
        first = false;
        let (lo, after_lo) = next_class_char(pattern, i)?;
        if after_lo + 1 < pattern.len() && pattern[after_lo] == '-' && pattern[after_lo + 1] != ']'
        {
            let (hi, after_hi) = next_class_char(pattern, after_lo + 1)?;
            if lo <= c && c <= hi {
                matched = true;
            }
            i = after_hi;
        } else {
            if lo == c {
                matched = true;
            }
            i = after_lo;
        }
    }
    if i >= pattern.len() {
        return None;
    }
    Some((matched != negated, i + 1))
}
