// ─── Simulated-namespace completion (niubash#627) ───────────────────────
//
// On Windows the /dev and /proc namespaces are simulated by the
// engine: there is no real directory behind them (the enclave's
// physical dev dir exists but is empty, and /proc has no physical
// counterpart at all), so the filesystem walk can only ever answer
// "no candidates". The candidates below come from the engine's
// special-path registry (rubash::special_paths) — the same table the
// open points classify through — so completion can never promise a
// spelling the opens do not serve, nor hide one they do. The host
// keeps no special-path knowledge of its own here.

/// Candidates for a word whose directory part names a simulated
/// namespace, or None when it names an ordinary directory (the
/// caller then does the filesystem walk). A simulated answer is
/// authoritative even when empty (no name matches the prefix, or the
/// net dirs whose children are free text): it must not fall through
/// to a walk of the enclave's physical directories.
fn simulated_namespace_candidates(
    query: &PathQuery,
    word: &str,
    context: &CompletionContext,
    directories_only: bool,
) -> Option<Vec<PathCandidate>> {
    let dir = logical_dir_of(word)?;
    #[cfg(windows)]
    {
        if let Some(candidates) = dev_namespace_candidates(&dir, query, context, directories_only) {
            return Some(candidates);
        }
    }
    // The registry's proc enumeration face is the /proc directory
    // source; it answers None off Windows, where the real procfs
    // lists itself through the ordinary walk.
    if let Some(names) = rubash::special_paths::synthetic_proc_dir_entries(&dir) {
        let mut candidates = Vec::new();
        for name in &names {
            if !name_matches(&query.prefix, name, context.behavior) {
                continue;
            }
            let is_dir =
                rubash::special_paths::synthetic_proc_dir_entries(&format!("{dir}/{name}"))
                    .is_some();
            if directories_only && !is_dir {
                continue;
            }
            candidates.push(PathCandidate::new(
                if is_dir {
                    ListedKind::Directory
                } else {
                    ListedKind::Other
                },
                &query.display_prefix,
                name,
                query.quote,
                kind_style(context.file_colors.as_ref(), is_dir, name),
            ));
        }
        return Some(candidates);
    }
    None
}

/// The style for a candidate whose kind is known only as "directory
/// or not" — the simulated-namespace tiers never stat a real entry.
fn kind_style(
    file_colors: Option<&FileColors>,
    is_dir: bool,
    name: &str,
) -> Option<nu_ansi_term::Style> {
    file_colors.and_then(|colors| {
        colors.style_for(
            if is_dir {
                CandidateKind::Directory
            } else {
                CandidateKind::File
            },
            name,
        )
    })
}

/// The /dev family's candidates, by directory spelling. Compiled for
/// tests on every platform; the dispatch only calls it on Windows,
/// where the namespace is simulated — elsewhere /dev is a real
/// directory the ordinary walk lists.
#[cfg(any(windows, test))]
fn dev_namespace_candidates(
    dir: &str,
    query: &PathQuery,
    context: &CompletionContext,
    directories_only: bool,
) -> Option<Vec<PathCandidate>> {
    match dir {
        // Static tier: the registry's listable /dev names.
        "/dev" => {
            let mut candidates = Vec::new();
            for (name, is_dir) in rubash::special_paths::special_dev_entries() {
                if directories_only && !is_dir {
                    continue;
                }
                if !name_matches(&query.prefix, name, context.behavior) {
                    continue;
                }
                candidates.push(PathCandidate::new(
                    if *is_dir {
                        ListedKind::Directory
                    } else {
                        ListedKind::Other
                    },
                    &query.display_prefix,
                    name,
                    query.quote,
                    kind_style(context.file_colors.as_ref(), *is_dir, name),
                ));
            }
            Some(candidates)
        }
        // Dynamic tier: the session's live fd numbers, from the fd
        // table snapshot in the context — never a name list. The
        // /proc/self/fd spelling is the same table by alias.
        "/dev/fd" | "/proc/self/fd" => {
            let mut candidates = Vec::new();
            if !directories_only {
                for fd in &context.open_fds {
                    let name = fd.to_string();
                    if name_matches(&query.prefix, &name, context.behavior) {
                        candidates.push(PathCandidate::new(
                            ListedKind::Other,
                            &query.display_prefix,
                            &name,
                            query.quote,
                            kind_style(context.file_colors.as_ref(), false, &name),
                        ));
                    }
                }
            }
            Some(candidates)
        }
        // Net dirs: children are free-text host/port pairs. GNU has
        // no completion there, and neither do we — an authoritative
        // empty answer, so the enclave walk cannot invent any.
        "/dev/tcp" | "/dev/udp" => Some(Vec::new()),
        _ => None,
    }
}

/// The directory portion of the word as typed, in logical
/// (forward-slash) form: "/dev/fd/3" → "/dev/fd", "/dev/" → "/dev".
/// None when the word has no separator (a bare name completes in the
/// current directory).
fn logical_dir_of(word: &str) -> Option<String> {
    let sep = word.rfind(['/', '\\'])?;
    if sep == 0 {
        return Some("/".to_string());
    }
    Some(word[..sep].replace('\\', "/"))
}
