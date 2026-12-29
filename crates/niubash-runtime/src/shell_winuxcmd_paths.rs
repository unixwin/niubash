use super::*;

pub(super) fn normalize_cd_windows_drive_args(ast: &mut Ast) {
    if !cfg!(windows) {
        return;
    }

    for command in &mut ast.commands {
        normalize_cd_windows_drive_command(command);
    }
}

pub(super) fn normalize_cd_windows_drive_command(command: &mut rubash::parser::CommandNode) {
    if let Some(and_or_list) = &mut command.and_or_list {
        for command in &mut and_or_list.commands {
            normalize_cd_windows_drive_command(command);
        }
    }

    if !command
        .words
        .first()
        .is_some_and(|word| word.eq_ignore_ascii_case("cd"))
    {
        return;
    }

    for word in command.words.iter_mut().skip(1) {
        if let Some(normalized) = cd_tilde_path_to_slash_drive(word)
            .or_else(|| windows_drive_path_to_slash_drive(word))
            .or_else(|| slash_drive_path_to_windows_native(word))
        {
            *word = normalized;
        }
    }
}

pub(super) fn normalize_bare_windows_drive_commands(ast: &mut Ast) {
    if !cfg!(windows) {
        return;
    }

    for command in &mut ast.commands {
        normalize_bare_windows_drive_command(command);
    }
}

pub(super) fn normalize_bare_windows_drive_command(command: &mut rubash::parser::CommandNode) {
    if let Some(and_or_list) = &mut command.and_or_list {
        for command in &mut and_or_list.commands {
            normalize_bare_windows_drive_command(command);
        }
    }

    if !is_bare_windows_drive_command_shape(command)
        || command_has_redirects(command)
        || !command.assignments.is_empty()
        || !command.compound_assignments.is_empty()
        || !command.array_element_assignments.is_empty()
    {
        return;
    }

    let Some(drive_root) = bare_windows_drive_command_root(command) else {
        return;
    };

    command.words = vec!["cd".to_string(), drive_root];
    command.word_kinds = vec![TokenKind::Word, TokenKind::Word];
    command.word_metadata = command
        .words
        .iter()
        .enumerate()
        .map(|(index, word)| {
            rubash::parser::WordMetadata::literal(index, word.clone(), word.clone())
        })
        .collect();
}

pub(super) fn is_bare_windows_drive_command_shape(command: &rubash::parser::CommandNode) -> bool {
    command.pipe.is_none()
        && !command.background
        && !command.inverted
        && command.pipeline_command.is_none()
        && command.and_or_list.is_none()
        && command.time_command.is_none()
        && command.background_command.is_none()
        && command.inverted_command.is_none()
        && !command.subshell
        && !command.subshell_end
        && command.for_command.is_none()
        && command.arithmetic_command.is_none()
        && command.if_command.is_none()
        && command.loop_command.is_none()
        && command.conditional_command.is_none()
        && command.subshell_command.is_none()
        && command.case_command.is_none()
        && command.select_command.is_none()
        && command.function_command.is_none()
        && command.brace_group.is_none()
        && command.coproc_command.is_none()
}

pub(super) fn bare_windows_drive_command_root(
    command: &rubash::parser::CommandNode,
) -> Option<String> {
    let [word] = command.words.as_slice() else {
        return None;
    };
    // The `word_quotes` half of this admission is gone: the
    // engine field was always empty (any word that would record
    // a quote is stored in its quoted form instead — the field's
    // own doc named this reader as its last consumer), so the
    // disjunct never fired. Dropping the read retires the field
    // engine-side (companion deletion in rubash).
    if command
        .word_metadata
        .first()
        .is_some_and(|metadata| metadata.raw.as_str() != word)
    {
        return None;
    }

    let bytes = word.as_bytes();
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        Some(format!("{}:/", (bytes[0] as char).to_ascii_uppercase()))
    } else {
        None
    }
}

pub(super) fn cd_tilde_path_to_slash_drive(value: &str) -> Option<String> {
    if !cfg!(windows) {
        return None;
    }

    let rest = if value == "~" {
        ""
    } else {
        value.strip_prefix("~/")?
    };

    let home = std::env::var("HOME")
        .ok()
        .filter(|value| !value.is_empty())
        .or_else(|| {
            std::env::var("USERPROFILE")
                .ok()
                .filter(|value| !value.is_empty())
        })?;
    let home = windows_drive_path_to_slash_drive(&home).unwrap_or_else(|| home.replace('\\', "/"));
    if rest.is_empty() {
        Some(home)
    } else {
        Some(format!("{}/{}", home.trim_end_matches('/'), rest))
    }
}

pub(super) fn is_plain_simple_command(command: &rubash::parser::CommandNode) -> bool {
    command.pipe.is_none()
        && !command.background
        && command.and_or.is_none()
        && !command.inverted
        && command.pipeline_command.is_none()
        && command.and_or_list.is_none()
        && command.time_command.is_none()
        && command.background_command.is_none()
        && command.inverted_command.is_none()
        && !command.subshell
        && !command.subshell_end
        && command.for_command.is_none()
        && command.arithmetic_command.is_none()
        && command.if_command.is_none()
        && command.loop_command.is_none()
        && command.conditional_command.is_none()
        && command.subshell_command.is_none()
        && command.case_command.is_none()
        && command.select_command.is_none()
        && command.function_command.is_none()
        && command.brace_group.is_none()
        && command.coproc_command.is_none()
}

pub(super) fn command_has_redirects(command: &rubash::parser::CommandNode) -> bool {
    !command.redirects.is_empty()
        || command.redirect_in.is_some()
        || command.redirect_out.is_some()
        || command.append.is_some()
        || command.redirect_err.is_some()
        || command.redirect_err_append.is_some()
        || command.heredoc.is_some()
        || command.heredoc_delimiter.is_some()
        || !command.heredoc_redirects.is_empty()
        || command.here_string.is_some()
}

pub(super) fn rewrite_winuxcmd_command_shims(
    tokens: &mut Vec<Token>,
    interactive_terminal_colors: bool,
) {
    if !cfg!(windows) {
        return;
    }

    let mut command_start = 0;
    while command_start < tokens.len() {
        let command_end = find_command_separator(tokens, command_start).unwrap_or(tokens.len());
        let separator = tokens.get(command_end).map(|token| &token.kind);
        let terminal_output = !matches!(separator, Some(TokenKind::Background));
        rewrite_winuxcmd_command_shims_in_command(
            tokens,
            command_start,
            command_end,
            interactive_terminal_colors && terminal_output,
        );
        if command_end == tokens.len() {
            break;
        }
        command_start = command_end + 1;
    }
}

pub(super) fn find_command_separator(tokens: &[Token], start: usize) -> Option<usize> {
    tokens
        .iter()
        .enumerate()
        .skip(start)
        .find_map(|(index, token)| {
            matches!(
                token.kind,
                TokenKind::Semicolon
                    | TokenKind::And
                    | TokenKind::Or
                    | TokenKind::Background
                    | TokenKind::Eof
            )
            .then_some(index)
        })
}

pub(super) fn rewrite_winuxcmd_command_shims_in_command(
    tokens: &mut Vec<Token>,
    start: usize,
    end: usize,
    interactive_terminal_colors: bool,
) {
    let mut stage_start = start;
    while stage_start < end {
        let stage_end = find_pipeline_separator(tokens, stage_start, end).unwrap_or(end);
        let add_terminal_grep_color = interactive_terminal_colors
            && stage_end == end
            && stage_outputs_to_terminal(tokens, stage_start, stage_end);
        rewrite_winuxcmd_command_shims_in_stage(
            tokens,
            stage_start,
            stage_end,
            add_terminal_grep_color,
        );
        stage_start = stage_end + 1;
    }
}

pub(super) fn find_pipeline_separator(tokens: &[Token], start: usize, end: usize) -> Option<usize> {
    tokens[start..end]
        .iter()
        .position(|token| matches!(token.kind, TokenKind::Pipe | TokenKind::PipeErr))
        .map(|offset| start + offset)
}

pub(super) fn stage_outputs_to_terminal(tokens: &[Token], start: usize, end: usize) -> bool {
    !tokens[start..end]
        .iter()
        .any(|token| matches!(token.kind, TokenKind::RedirectOut | TokenKind::Append))
}

pub(super) fn rewrite_winuxcmd_command_shims_in_stage(
    tokens: &mut Vec<Token>,
    start: usize,
    end: usize,
    add_terminal_grep_color: bool,
) {
    let Some(command_index) = simple_command_word_index(tokens, start, end) else {
        return;
    };

    match winuxcmd_command_shim(&tokens[command_index]) {
        Some(WinuxCmdShim::Exe { target }) => {
            tokens[command_index].value = target.to_string();
            tokens[command_index].raw = target.to_string();
        }
        None => return,
    }

    if add_terminal_grep_color
        && grep_command_name(&tokens[command_index])
        && !grep_stage_has_color_option(tokens, command_index + 1, end)
    {
        tokens.insert(
            command_index + 1,
            Token::new(
                TokenKind::Word,
                "--color=always",
                tokens[command_index].position,
            ),
        );
    }
}

/// Decode rubash transport words to user-visible text for host-side
/// consumers that read `ast.words`/`token.value` directly (native plugins,
/// process plugins, script dispatch). The executor decodes carriers at its
/// own argv boundary; host code must use the public decoder instead of
/// touching carrier bytes itself.
pub(super) fn decoded_words(words: &[String]) -> Vec<String> {
    words
        .iter()
        .map(|word| decode_to_visible_text(word))
        .collect()
}

pub(super) fn simple_command_word_index(
    tokens: &[Token],
    start: usize,
    end: usize,
) -> Option<usize> {
    let mut saw_command_prefix = false;
    for (offset, token) in tokens[start..end].iter().enumerate() {
        match token.kind {
            TokenKind::Assignment => continue,
            TokenKind::Word if token.value == "command" && !saw_command_prefix => {
                saw_command_prefix = true;
            }
            TokenKind::Word if token.value == "builtin" && !saw_command_prefix => return None,
            TokenKind::Word => return Some(start + offset),
            _ => {}
        }
    }
    None
}

/// True when a tokenized line runs `hash` or `wpm` at any command position
/// (niubash#574's probe-memo invalidation trigger).
pub(super) fn line_touches_command_resolution(tokens: &[Token]) -> bool {
    let mut start = 0;
    while start < tokens.len() {
        let end = find_command_separator(tokens, start).unwrap_or(tokens.len());
        let mut stage_start = start;
        while stage_start < end {
            let stage_end = find_pipeline_separator(tokens, stage_start, end).unwrap_or(end);
            if let Some(index) = simple_command_word_index(tokens, stage_start, stage_end) {
                let name = decode_to_visible_text(&tokens[index].value);
                if command_resolution_mutator(&name) {
                    return true;
                }
            }
            stage_start = stage_end + 1;
        }
        if end == tokens.len() {
            break;
        }
        start = end + 1;
    }
    false
}

pub(super) fn command_resolution_mutator(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let stem = name
        .strip_suffix(".exe")
        .or_else(|| name.strip_suffix(".cmd"))
        .or_else(|| name.strip_suffix(".bat"))
        .unwrap_or(&name);
    matches!(stem, "hash" | "wpm")
}

pub(super) enum WinuxCmdShim {
    Exe { target: &'static str },
}

pub(super) fn winuxcmd_command_shim(token: &Token) -> Option<WinuxCmdShim> {
    if !matches!(token.kind, TokenKind::Word) {
        return None;
    }

    for (name, target) in WINUXCMD_EXE_SHIMS {
        if token.value.eq_ignore_ascii_case(name) && token.raw.eq_ignore_ascii_case(name) {
            return Some(WinuxCmdShim::Exe { target });
        }
    }

    if token.value.eq_ignore_ascii_case("grep.exe") && token.raw.eq_ignore_ascii_case("grep.exe") {
        return Some(WinuxCmdShim::Exe { target: "grep.exe" });
    }
    None
}

const WINUXCMD_EXE_SHIMS: &[(&str, &str)] = &[("grep", "grep.exe")];

pub(super) fn grep_command_name(token: &Token) -> bool {
    token.value.eq_ignore_ascii_case("grep") || token.value.eq_ignore_ascii_case("grep.exe")
}

pub(super) fn grep_stage_has_color_option(tokens: &[Token], start: usize, end: usize) -> bool {
    for token in &tokens[start..end] {
        if !matches!(
            token.kind,
            TokenKind::Word | TokenKind::Variable | TokenKind::Assignment | TokenKind::CommandSubst
        ) {
            continue;
        }
        let value = token.value.as_str();
        if value == "--" {
            break;
        }
        if value == "--color"
            || value == "--colour"
            || value.starts_with("--color=")
            || value.starts_with("--colour=")
        {
            return true;
        }
    }
    false
}

pub(super) fn normalize_winuxcmd_slash_drive_args(ast: &mut Ast) {
    if !cfg!(windows) {
        return;
    }

    for command in &mut ast.commands {
        normalize_winuxcmd_slash_drive_command(command);
    }
}

pub(super) fn normalize_winuxcmd_slash_drive_command(command: &mut rubash::parser::CommandNode) {
    if let Some(and_or_list) = &mut command.and_or_list {
        for command in &mut and_or_list.commands {
            normalize_winuxcmd_slash_drive_command(command);
        }
    }

    let Some(command_name) = command.words.first().cloned() else {
        return;
    };
    if !is_winuxcmd_path_command(&command_name) {
        return;
    }

    let translate = winuxcmd_path_translation_mask(&command_name, &command.words);
    for (index, word) in command.words.iter_mut().enumerate() {
        if index == 0 || !translate.get(index).copied().unwrap_or(true) {
            continue;
        }
        if let Some(normalized) = slash_drive_arg_to_windows_native(word) {
            *word = normalized;
        }
    }
}

pub(super) fn is_winuxcmd_path_command(command: &str) -> bool {
    let command = command.to_ascii_lowercase();
    let command = command.strip_suffix(".exe").unwrap_or(&command);
    WINUXCMD_PATH_COMMANDS.contains(&command)
}

const WINUXCMD_PATH_COMMANDS: &[&str] = &[
    "awk",
    "b2sum",
    "base32",
    "base64",
    "basename",
    "basenc",
    "cat",
    "chcon",
    "chgrp",
    "chmod",
    "chown",
    "chroot",
    "cksum",
    "cmp",
    "col",
    "column",
    "comm",
    "cp",
    "cpio",
    "csplit",
    "cut",
    "cygpath",
    "d2u",
    "dd",
    "df",
    "diff",
    "diff3",
    "dir",
    "dirname",
    "dos2unix",
    "du",
    "expand",
    "fd",
    "file",
    "find",
    "fmt",
    "fold",
    "grep",
    "head",
    "hexdump",
    "hmac256",
    "install",
    "join",
    "jq",
    "less",
    "link",
    "ln",
    "lsof",
    "ls",
    "md5sum",
    "mkdir",
    "mkfifo",
    "mknod",
    "mktemp",
    "more",
    "mv",
    "nl",
    "od",
    "paste",
    "patch",
    "pathchk",
    "pr",
    "ptx",
    "readlink",
    "realpath",
    "rev",
    "rm",
    "rmdir",
    "sdiff",
    "sed",
    "sha1sum",
    "sha224sum",
    "sha256sum",
    "sha384sum",
    "sha512sum",
    "shred",
    "shuf",
    "sort",
    "split",
    "stat",
    "strings",
    "sum",
    "tac",
    "tail",
    "tar",
    "tee",
    "tic",
    "toe",
    "touch",
    "tree",
    "truncate",
    "tsort",
    "u2d",
    "unexpand",
    "uniq",
    "unix2dos",
    "unlink",
    "vdir",
    "wc",
    "xxd",
];

/// Per-argument mask controlling which WinuxCmd command arguments may be
/// slash-drive translated. Pattern, regex, or script operands of `grep`,
/// `sed`, `awk`, and `find` are left untouched so a `/x/`-shaped pattern is
/// not rewritten into a Windows drive path (unixwin/niubash#61).
pub(super) fn winuxcmd_path_translation_mask(command_name: &str, words: &[String]) -> Vec<bool> {
    let mut mask = vec![true; words.len()];
    if let Some(first) = mask.first_mut() {
        *first = false;
    }

    let name = command_name.trim_end_matches(".exe").to_ascii_lowercase();
    match name.as_str() {
        "grep" => mask_first_positional_pattern(
            words,
            &mut mask,
            &["-e", "--regexp"],
            &["-f", "--file"],
            &[
                "-m",
                "--max-count",
                "-A",
                "--after-context",
                "-B",
                "--before-context",
                "-C",
                "--context",
                "-d",
                "--devices",
                "-D",
                "--directories",
            ],
        ),
        "sed" => mask_first_positional_pattern(
            words,
            &mut mask,
            &["-e", "--expression"],
            &["-f", "--file"],
            &[],
        ),
        "awk" => mask_first_positional_pattern(words, &mut mask, &[], &["-f", "--file"], &[]),
        "find" => mask_find_expression(words, &mut mask),
        // basename/dirname are filesystem-blind string transforms: GNU
        // dirname.c/basename.c never stat their operand, so a POSIX-shaped
        // NAME is display text, not a slash-drive path (niubash#346:
        // `dirname /a/b` must print `/a`, not the drive-form effect `A:`).
        // Mask every positional, mirroring rubash's argv_data_primary_positions.
        "basename" | "dirname" => mask_all_positionals(words, &mut mask),
        _ => {}
    }
    mask
}

/// Masks every non-switch word: for filesystem-blind string tools
/// (basename/dirname) each positional — NAME and SUFFIX alike — is data.
pub(super) fn mask_all_positionals(words: &[String], mask: &mut [bool]) {
    for (index, arg) in words.iter().enumerate() {
        if index == 0 {
            continue;
        }
        if !(arg.len() > 1 && arg.starts_with('-')) {
            if let Some(slot) = mask.get_mut(index) {
                *slot = false;
            }
        }
    }
}

pub(super) fn short_option_char(opts: &[&str]) -> Option<char> {
    opts.iter().find_map(|opt| {
        let bytes = opt.as_bytes();
        if bytes.len() == 2 && bytes[0] == b'-' && bytes[1].is_ascii_alphabetic() {
            Some(bytes[1] as char)
        } else {
            None
        }
    })
}

/// Marks the first positional operand of a pattern/script command as
/// non-translatable. `pattern_opts` consume a separate pattern value,
/// `file_opts` consume a separate file operand, and `value_opts` consume a
/// numeric or action value; any of the first two suppresses the positional
/// pattern. Attached `--opt=value` and `-oVALUE` clusters carry the value in
/// the same token and only gate the positional operand.
pub(super) fn mask_first_positional_pattern(
    words: &[String],
    mask: &mut [bool],
    pattern_opts: &[&str],
    file_opts: &[&str],
    value_opts: &[&str],
) {
    let pattern_short = short_option_char(pattern_opts);
    let file_short = short_option_char(file_opts);

    let mut pattern_via_option = false;
    let mut after_dashdash = false;
    let mut first_positional: Option<usize> = None;
    let mut i = 1;
    while i < words.len() {
        let arg = words[i].as_str();
        if !after_dashdash && arg == "--" {
            after_dashdash = true;
            i += 1;
            continue;
        }
        let is_option = !after_dashdash && arg.starts_with('-') && arg.len() > 1;

        if is_option {
            if pattern_opts.contains(&arg) {
                pattern_via_option = true;
                if let Some(slot) = mask.get_mut(i + 1) {
                    *slot = false;
                }
                i += 2;
                continue;
            }
            if file_opts.contains(&arg) {
                pattern_via_option = true;
                i += 2;
                continue;
            }
            if value_opts.contains(&arg) {
                i += 2;
                continue;
            }
            if let Some(name) = arg
                .strip_prefix("--")
                .and_then(|rest| rest.split('=').next())
            {
                let long = format!("--{name}");
                if pattern_opts.contains(&long.as_str()) || file_opts.contains(&long.as_str()) {
                    pattern_via_option = true;
                }
            } else if let Some(cluster) = arg.strip_prefix('-') {
                if let Some(first) = cluster.chars().next() {
                    if Some(first) == pattern_short || Some(first) == file_short {
                        pattern_via_option = true;
                    }
                }
            }
        } else if first_positional.is_none() {
            first_positional = Some(i);
        }
        i += 1;
    }

    if !pattern_via_option {
        if let Some(idx) = first_positional {
            if let Some(slot) = mask.get_mut(idx) {
                *slot = false;
            }
        }
    }
}

/// Marks `find` pattern-primary values (`-name`, `-path`, `-regex`, ...) as
/// non-translatable. Leading non-option operands are starting paths and stay
/// translatable.
pub(super) fn mask_find_expression(words: &[String], mask: &mut [bool]) {
    let pattern_primaries = [
        "-name",
        "-path",
        "-regex",
        "-iregex",
        "-ipath",
        "-lname",
        "-wholename",
        "-ilname",
        "-iwholename",
    ];
    let mut in_expression = false;
    let mut i = 1;
    while i < words.len() {
        let arg = words[i].as_str();
        if !in_expression && (arg.starts_with('-') || matches!(arg, "!" | "(" | ")")) {
            in_expression = true;
        }
        if in_expression && pattern_primaries.contains(&arg) {
            if let Some(slot) = mask.get_mut(i + 1) {
                *slot = false;
            }
            i += 2;
            continue;
        }
        i += 1;
    }
}

pub(super) fn slash_drive_arg_to_windows_native(value: &str) -> Option<String> {
    if let Some(path) = slash_drive_path_to_windows_native(value) {
        return Some(path);
    }

    let (prefix, path) = value.split_once('=')?;
    slash_drive_path_to_windows_native(path).map(|path| format!("{prefix}={path}"))
}

pub(super) fn slash_drive_path_to_windows_native(value: &str) -> Option<String> {
    let normalized = value.replace('\\', "/");
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && (bytes.len() == 2 || bytes.get(2) == Some(&b'/'))
    {
        Some(shell_path_to_host_path(&normalized).replace('\\', "/"))
    } else {
        None
    }
}

pub(super) fn windows_drive_path_to_slash_drive(value: &str) -> Option<String> {
    if !cfg!(windows) {
        return None;
    }

    let normalized = value.replace('\\', "/");
    let bytes = normalized.as_bytes();
    if bytes.len() < 2 || bytes[1] != b':' || !bytes[0].is_ascii_alphabetic() {
        return None;
    }

    let drive = (bytes[0] as char).to_ascii_lowercase();
    if bytes.len() == 2 {
        return Some(format!("/{drive}/"));
    }
    if bytes.get(2) == Some(&b'/') {
        return Some(format!("/{drive}{}", &normalized[2..]));
    }

    None
}

pub(super) fn normalize_shell_dir_for_compare(value: &str) -> String {
    let normalized = normalize_shell_visible_path(value)
        .trim_end_matches(['/', '\\'])
        .replace('/', "\\");
    if normalized.is_empty() {
        value.to_string()
    } else {
        normalized
    }
}

pub(super) fn normalize_native_windows_path_literals(input: &str) -> String {
    if !cfg!(windows) {
        return input.to_string();
    }

    let chars: Vec<char> = input.chars().collect();
    let mut output = String::with_capacity(input.len());
    let mut changed = false;
    let mut quote: Option<char> = None;
    let mut index = 0;

    while index < chars.len() {
        let ch = chars[index];

        if let Some(quote_char) = quote {
            output.push(ch);
            if ch == quote_char {
                quote = None;
            }
            index += 1;
            continue;
        }

        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            output.push(ch);
            index += 1;
            continue;
        }

        if is_native_windows_path_literal_start(&chars, index) {
            while index < chars.len() && !is_shell_word_boundary(chars[index]) {
                let path_ch = chars[index];
                if path_ch == '\\' {
                    // Double the separator so Rubash's lexer returns one literal
                    // backslash instead of treating it as a shell escape.
                    output.push('\\');
                    output.push('\\');
                    changed = true;
                } else {
                    output.push(path_ch);
                }
                index += 1;
            }
            continue;
        }

        output.push(ch);
        index += 1;
    }

    if changed {
        output
    } else {
        input.to_string()
    }
}

pub(super) fn is_native_windows_path_literal_start(chars: &[char], index: usize) -> bool {
    index + 2 < chars.len()
        && chars[index].is_ascii_alphabetic()
        && chars[index + 1] == ':'
        && chars[index + 2] == '\\'
        && (index == 0 || is_windows_path_literal_boundary(chars[index - 1]))
}

pub(super) fn is_windows_path_literal_boundary(ch: char) -> bool {
    ch.is_ascii_whitespace()
        || matches!(
            ch,
            '=' | '(' | '[' | '{' | ',' | ';' | '|' | '&' | '<' | '>'
        )
}

pub(super) fn is_shell_word_boundary(ch: char) -> bool {
    ch.is_ascii_whitespace() || matches!(ch, ';' | '|' | '&' | '<' | '>' | '(' | ')' | '\'' | '"')
}
