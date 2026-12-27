// Variable completion for WinSH
// Provides Tab completion for environment variables

use crate::completion::{CompletionContext, CompletionResult};
use anyhow::Result;
use std::collections::HashMap;

/// Variable completer
pub struct VariableCompleter;

impl VariableCompleter {
    /// Complete a variable name
    pub fn complete(
        context: &CompletionContext,
        env_vars: &HashMap<String, String>,
    ) -> Result<Option<CompletionResult>> {
        let word = match context.get_current_word() {
            Some(w) => w,
            None => return Ok(None),
        };

        // Check if it's a variable reference
        if !word.starts_with('$') {
            return Ok(None);
        }

        // Extract variable name (after $ and potentially {)
        // niubash#838: an empty name is the bare prefix ('echo $',
        // 'echo ${') — GNU lists every variable for it, exactly as
        // `complete_names` below already does. Bail only when the
        // word carries no $ prefix at all (handled above).
        let var_name = if let Some(stripped) = word.strip_prefix("${") {
            stripped
        } else if let Some(stripped) = word.strip_prefix('$') {
            stripped
        } else {
            return Ok(None);
        };

        // Get all available variables
        let mut all_vars = Self::get_environment_variables();

        // Add shell variables
        for key in env_vars.keys() {
            all_vars.push(key.clone());
        }
        // Every exported variable lives in both tables, so the merged list
        // carries duplicates; one variable must appear once in the menu.
        all_vars.sort();
        all_vars.dedup();

        // Filter variables that start with the name. GNU's
        // `all_variables_matching_prefix` is a case-sensitive prefix test
        // (variables.c), the same rule `complete_names` applies below.
        let matches: Vec<String> = all_vars
            .into_iter()
            .filter(|var| var.starts_with(var_name))
            .map(|var| {
                // Preserve the $ prefix in the completion
                if word.starts_with("${") {
                    format!("${{{}}}", var)
                } else {
                    format!("${}", var)
                }
            })
            .collect();

        if matches.is_empty() {
            Ok(None)
        } else {
            Ok(Some(CompletionResult::new(matches)))
        }
    }

    /// `variable_completion_function` (bashline.c:2568) for the
    /// `complete-variable` entry point: unlike [`Self::complete`], the
    /// word need not start with `$` — GNU completes bare names too
    /// (`HO` → `HOME`), and preserves whichever prefix the user typed
    /// (`$`, `${`). Matching is the C function's case-sensitive
    /// prefix test (`all_variables_matching_prefix`, variables.c).
    pub fn complete_names(
        word: &str,
        env_vars: &HashMap<String, String>,
    ) -> Option<CompletionResult> {
        let (prefix, suffix, var_name) = if let Some(rest) = word.strip_prefix("${") {
            ("${", "}", rest)
        } else if let Some(rest) = word.strip_prefix('$') {
            ("$", "", rest)
        } else {
            ("", "", word)
        };

        let mut all_vars = Self::get_environment_variables();
        all_vars.extend(env_vars.keys().cloned());
        all_vars.sort();
        all_vars.dedup();

        let matches: Vec<String> = all_vars
            .into_iter()
            .filter(|var| var.starts_with(var_name))
            .map(|var| format!("{prefix}{var}{suffix}"))
            .collect();

        (!matches.is_empty()).then(|| CompletionResult::new(matches))
    }

    /// Get system environment variables
    pub fn get_environment_variables() -> Vec<String> {
        std::env::vars().map(|(key, _)| key).collect()
    }

    /// Get common environment variables for quick completion
    pub fn get_common_variables() -> Vec<String> {
        vec![
            "HOME".to_string(),
            "USER".to_string(),
            "PATH".to_string(),
            "PWD".to_string(),
            "SHELL".to_string(),
            "TERM".to_string(),
            "LANG".to_string(),
            "LC_ALL".to_string(),
            "EDITOR".to_string(),
            "VISUAL".to_string(),
            "PAGER".to_string(),
            "PS1".to_string(),
            "PS2".to_string(),
            "HOSTNAME".to_string(),
            "HOSTTYPE".to_string(),
            "OSTYPE".to_string(),
            "MACHTYPE".to_string(),
            "SHLVL".to_string(),
            "LOGNAME".to_string(),
        ]
    }

    // niubash#843(f): `expand_variables` used to live here — a
    // string-rewriting expander whose replacement could itself
    // contain `$`, so a value like `$A` in a variable looped
    // forever. It was dead code (its only caller was its own test;
    // real expansion is the engine's), so it is deleted rather
    // than bounded: nothing in the crate may reintroduce a
    // host-side variable expander next to the engine's.
}

#[cfg(test)]
#[path = "variables_tests.rs"]
mod variables_tests;
