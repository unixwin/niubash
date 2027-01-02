use super::*;

impl NiubashCompleter {
    /// Build current-directory path suggestions when the cursor is at command
    /// position. Returns suggestions with the same `span` shape as the rest of
    /// the pipeline.
    pub(super) fn cwd_path_suggestions_at_command_position(
        &self,
        context: &CompletionContext,
    ) -> Vec<Suggestion> {
        if !context.is_command_position() {
            return Vec::new();
        }
        let word = context.get_current_word().unwrap_or_default();
        // Skip flag-like input and explicit path indicators; those are handled
        // by the path completer with its own prefix preservation rules.
        if word.starts_with('-')
            || word.contains('/')
            || word.contains('\\')
            || word.starts_with('.')
        {
            return Vec::new();
        }

        // niubash#747: enumerate through the session's stat-free
        // listing cache — this overlay used to walk the cwd (and
        // stat every non-directory in it) on every query.
        let listing = match &context.dir_cache {
            Some(handle) => handle.listing(&context.current_dir),
            None => uncached_listing(&context.current_dir),
        };
        let Some(listing) = listing else {
            return Vec::new();
        };

        let mut candidates: Vec<CwdPathCandidate> = Vec::new();
        for entry in listing.entries() {
            let file_name = &entry.name;
            if !context.behavior.matches(file_name, &word) {
                continue;
            }
            let mut is_dir = entry.kind == ListedKind::Directory;
            // niubash#671: a non-directory qualifies for the command
            // slot only when it is executable — offering plain files
            // (`notes.txt`) as `./notes.txt` manufactures commands the
            // shell would never resolve at this position. The verdict
            // is the one per-entry check that needs metadata; the
            // session cache memoizes it (niubash#747).
            if !is_dir {
                let is_exec = match &context.dir_cache {
                    Some(handle) => handle.exec_verdict(&context.current_dir, file_name),
                    None => entry_is_executable(&context.current_dir, file_name),
                };
                if !is_exec {
                    continue;
                }
            }
            // GAP-11 (niubash#863): the FILTER above is unchanged —
            // a symlink still has to pass the exec verdict to be
            // offered at all — but its KIND follows the link: a
            // symlink-to-directory completes like a directory
            // (`./name/`, directory paint, no trailing space), the
            // same classification the engine's `-d` generation and
            // GNU's display stat (`path_isdir`, which follows
            // links) give it. One link-following stat, only for
            // symlink entries that already passed the gate — the
            // same shape path.rs's directories-only arm uses.
            if !is_dir && entry.kind == ListedKind::Symlink {
                is_dir = std::fs::metadata(context.current_dir.join(file_name))
                    .is_ok_and(|md| md.is_dir());
            }
            if file_name.starts_with('.') && !word.starts_with('.') {
                continue;
            }
            let escaped = shell_escape_path_segment(file_name);
            let value = if is_dir {
                format!("./{escaped}/")
            } else {
                format!("./{escaped}")
            };
            // niubash#743: these are real filesystem entries — paint
            // them through the session's LS_COLORS table too.
            let style = context.file_colors.as_ref().and_then(|colors| {
                colors.style_for(
                    if is_dir {
                        crate::completion::CandidateKind::Directory
                    } else {
                        crate::completion::CandidateKind::Executable
                    },
                    file_name,
                )
            });
            candidates.push(CwdPathCandidate {
                is_dir,
                value,
                style,
            });
        }

        if candidates.is_empty() {
            return Vec::new();
        }

        candidates.sort();
        candidates.dedup();

        let (span_start, span_end) = context
            .current_word_span()
            .unwrap_or((context.cursor_pos, context.cursor_pos));

        candidates
            .into_iter()
            .map(|candidate| Suggestion {
                append_whitespace: !candidate.is_dir,
                value: candidate.value,
                display_override: None,
                description: None,
                style: candidate.style,
                extra: None,
                span: Span {
                    start: span_start,
                    end: span_end,
                },
                match_indices: None,
            })
            .collect()
    }

    pub(super) fn alias_suggestions_at_command_position(
        &self,
        context: &CompletionContext,
        aliases: &HashSet<String>,
    ) -> Vec<Suggestion> {
        if !context.is_command_position() {
            return Vec::new();
        }
        let Some(word) = context.get_current_word() else {
            return Vec::new();
        };
        if word.contains('/') || word.contains('\\') || word.starts_with('.') {
            return Vec::new();
        }

        let (span_start, span_end) = context
            .current_word_span()
            .unwrap_or((context.cursor_pos, context.cursor_pos));
        let mut candidates: Vec<_> = aliases
            .iter()
            .filter(|alias| context.behavior.matches(alias, &word))
            .cloned()
            .collect();
        candidates.sort();

        candidates
            .into_iter()
            .map(|candidate| Suggestion {
                value: candidate,
                display_override: None,
                description: Some("alias".to_string()),
                style: None,
                extra: None,
                span: Span {
                    start: span_start,
                    end: span_end,
                },
                append_whitespace: true,
                match_indices: None,
            })
            .collect()
    }

    pub(super) fn function_suggestions_at_command_position(
        &self,
        context: &CompletionContext,
        functions: &HashSet<String>,
    ) -> Vec<Suggestion> {
        if !context.is_command_position() {
            return Vec::new();
        }
        let Some(word) = context.get_current_word() else {
            return Vec::new();
        };
        if word.contains('/') || word.contains('\\') || word.starts_with('.') {
            return Vec::new();
        }

        let (span_start, span_end) = context
            .current_word_span()
            .unwrap_or((context.cursor_pos, context.cursor_pos));
        let mut candidates: Vec<_> = functions
            .iter()
            .filter(|function| context.behavior.matches(function, &word))
            .cloned()
            .collect();
        candidates.sort();

        candidates
            .into_iter()
            .map(|candidate| Suggestion {
                value: candidate,
                display_override: None,
                description: Some("function".to_string()),
                style: None,
                extra: None,
                span: Span {
                    start: span_start,
                    end: span_end,
                },
                append_whitespace: true,
                match_indices: None,
            })
            .collect()
    }
    /// The only shaping entry (GAP-9, niubash#863): the span is a
    /// token-view derivation read from the pipeline's own context,
    /// which carries the attempt session's view — a fresh context
    /// here would re-derive it from the stateless oracle and could
    /// disagree with the context that produced the candidates
    /// (posix mode).
    pub(super) fn format_completions_for(
        &self,
        result: CompletionResult,
        context: &CompletionContext,
    ) -> Vec<Suggestion> {
        let mut suggestions = Vec::new();
        let (span_start, span_end) = context
            .current_word_span()
            .unwrap_or((context.cursor_pos, context.cursor_pos));

        for (i, completion) in result.completions.iter().enumerate() {
            let description = result.descriptions.get(i).and_then(|d| d.as_deref());
            let style = result.styles.get(i).copied().flatten();

            suggestions.push(Suggestion {
                value: completion.clone(),
                display_override: result.displays.get(i).cloned().flatten(),
                description: description.map(|s| s.to_string()),
                style,
                extra: None,
                span: Span {
                    start: span_start,
                    end: span_end,
                },
                // A producer carrying an engine insert policy
                // (niubash#837: -o nospace via rubash's
                // CompletionPolicy) overrides the text-shape rule;
                // every other producer keeps it.
                append_whitespace: !result.suppress_append
                    && should_append_completion_whitespace(completion),
                match_indices: None,
            });
        }

        suggestions
    }
}
