mod tests {
    use super::super::*;
    use ruline::{Completer, CompletionResult, LineBuffer, Span, Suggestion, UndoBehavior};
    use std::sync::{atomic::AtomicBool, Arc};

    fn fresh_menu() -> ColumnMenu {
        ColumnMenu::new(ColumnarMenu::default(), Arc::new(AtomicBool::new(false)))
    }

    /// Prefix completer over a fixed candidate list (mirrors the shape
    /// niubash's real completer produces for path words).
    struct PrefixCompleter {
        values: Vec<String>,
    }

    impl PrefixCompleter {
        fn new(values: &[&str]) -> Self {
            Self {
                values: values.iter().map(|value| value.to_string()).collect(),
            }
        }
    }

    impl Completer for PrefixCompleter {
        fn complete(&mut self, line: &str, pos: usize) -> CompletionResult {
            let word_start = line[..pos].rfind(' ').map(|index| index + 1).unwrap_or(0);
            let word = &line[word_start..pos];
            let suggestions: Vec<Suggestion> = self
                .values
                .iter()
                .filter(|value| value.starts_with(word))
                .map(|value| Suggestion {
                    value: value.clone(),
                    display_override: None,
                    description: None,
                    style: None,
                    extra: None,
                    span: Span {
                        start: word_start,
                        end: pos,
                    },
                    append_whitespace: false,
                    match_indices: None,
                })
                .collect();
            CompletionResult::fresh(suggestions)
        }
    }

    fn editor_with(line: &str) -> Editor {
        let mut editor = Editor::default();
        editor.edit_buffer(
            |buf: &mut LineBuffer| buf.set_buffer(line.to_string()),
            UndoBehavior::CreateUndoPoint,
        );
        editor
    }

    fn activate(menu: &mut ColumnMenu, editor: &mut Editor, completer: &mut dyn Completer) {
        menu.menu_event(MenuEvent::Activate(false));
        menu.update_values(editor, completer);
    }

    #[test]
    fn unique_dir_splice_deactivates_menu() {
        // `cd proj<TAB>` with a single `projects/` candidate: the splice
        // lands and the menu closes — no children grid on the same TAB.
        // (Owner ruling 2026-10-26: zsh/bash parity, never skip the stop
        // window where the user may just want to `cd projects/`.)
        let mut menu = fresh_menu();
        let mut completer = PrefixCompleter::new(&["projects/"]);
        let mut editor = editor_with("cd proj");
        activate(&mut menu, &mut editor, &mut completer);
        assert!(menu.is_active());
        assert!(menu.can_partially_complete(false, &mut editor, &mut completer));
        assert_eq!(editor.get_buffer(), "cd projects/");
        assert!(
            !menu.is_active(),
            "unique splice must close the menu instead of listing children"
        );
    }

    #[test]
    fn ambiguous_prefix_splice_deactivates_menu() {
        // `cd ruba<TAB>` over 20 `rubash*` dirs: the common prefix splices
        // and the menu closes — the grid is a second TAB away.
        let mut menu = fresh_menu();
        let mut completer = PrefixCompleter::new(&["rubash/", "rubash-1013/", "rubash-1020/"]);
        let mut editor = editor_with("cd ruba");
        activate(&mut menu, &mut editor, &mut completer);
        assert!(menu.can_partially_complete(false, &mut editor, &mut completer));
        assert_eq!(editor.get_buffer(), "cd rubash");
        assert!(
            !menu.is_active(),
            "spliced prefix must not auto-show the grid on the same TAB"
        );
    }

    #[test]
    fn no_splice_keeps_menu_open_for_disambiguation() {
        // `cd r<TAB>` with genuinely ambiguous candidates and no common
        // prefix beyond the typed text: nothing splices, the grid stays up
        // as the disambiguation aid.
        let mut menu = fresh_menu();
        let mut completer = PrefixCompleter::new(&["rubash/", "repro/"]);
        let mut editor = editor_with("cd r");
        activate(&mut menu, &mut editor, &mut completer);
        assert!(!menu.can_partially_complete(false, &mut editor, &mut completer));
        assert!(menu.is_active());
        assert_eq!(menu.get_values().len(), 2);
    }

    #[test]
    fn navigation_path_splice_leaves_menu_alone() {
        // Arrow-key navigation (`MenuNext`) also routes through
        // `can_partially_complete`; the stop rule must not fire there or
        // in-menu navigation would die mid-browse.
        let mut menu = fresh_menu();
        let mut completer = PrefixCompleter::new(&["rubash/", "rubash-1013/"]);
        let mut editor = editor_with("cd ruba");
        activate(&mut menu, &mut editor, &mut completer);
        // Simulate the navigation flow: a non-Activate event disarms the
        // one-shot rule before the partial call.
        menu.menu_event(MenuEvent::NextElement);
        assert!(menu.can_partially_complete(false, &mut editor, &mut completer));
        assert_eq!(editor.get_buffer(), "cd rubash");
        assert!(
            menu.is_active(),
            "navigation-flow splice must keep the menu alive"
        );
    }

    #[test]
    fn menu_open_flag_tracks_visibility_for_the_hinter() {
        // The shared flag mirrors what the painter asks: set while the
        // grid is on screen so the history hinter stands down instead of
        // painting a ghost over the same word.
        let flag = Arc::new(AtomicBool::new(false));
        let mut menu = ColumnMenu::new(ColumnarMenu::default(), flag.clone());
        let mut completer = PrefixCompleter::new(&["projects/"]);
        let mut editor = editor_with("cd proj");
        assert!(!flag.load(std::sync::atomic::Ordering::Relaxed));
        menu.menu_event(MenuEvent::Activate(false));
        assert!(flag.load(std::sync::atomic::Ordering::Relaxed));
        menu.update_values(&mut editor, &mut completer);
        assert!(menu.can_partially_complete(false, &mut editor, &mut completer));
        // The stop-rule deactivation flows through our own handler, so the
        // flag clears with the menu.
        assert!(!menu.is_active());
        assert!(!flag.load(std::sync::atomic::Ordering::Relaxed));
    }
}
