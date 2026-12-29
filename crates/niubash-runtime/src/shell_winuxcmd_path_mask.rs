/// Per-argument mask controlling which WinuxCmd command arguments may be
/// slash-drive translated. Pattern, regex, or script operands of `grep`,
/// `sed`, `awk`, and `find` are left untouched so a `/x/`-shaped pattern is
/// not rewritten into a Windows drive path (unixwin/niubash#61).
fn winuxcmd_path_translation_mask(command_name: &str, words: &[String]) -> Vec<bool> {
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
fn mask_all_positionals(words: &[String], mask: &mut [bool]) {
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

fn short_option_char(opts: &[&str]) -> Option<char> {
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
fn mask_first_positional_pattern(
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
fn mask_find_expression(words: &[String], mask: &mut [bool]) {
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
