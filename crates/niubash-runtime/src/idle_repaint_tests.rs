mod tests {
    use super::super::*;
    use crate::completion::cycle_menu::CycleSession;
    use crate::test_support::PROCESS_STATE_LOCK;

    #[test]
    fn issue787_landing_restamps_the_cell_and_fires_once() {
        let _guard = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        end_pass();
        let worktree = PathBuf::from("/tmp/issue787-cell-repo");
        let cell = Arc::new(LiveVcsCell::new(None));
        register_editor(Arc::new(|| {}), None);
        begin_pass(Some(worktree.clone()), Some(cell.clone()));
        let before = repaint_request_count();
        on_segment_landed(&worktree, &Some("main".to_string()));
        assert_eq!(cell.get().as_deref(), Some("main"));
        assert_eq!(
            repaint_request_count() - before,
            1,
            "a landing that changes the shown value fires exactly one repaint"
        );
        // A second landing with the same value is a visual no-op:
        // no re-stamp change, no repaint.
        on_segment_landed(&worktree, &Some("main".to_string()));
        assert_eq!(repaint_request_count() - before, 1);
        // A dirty flip re-stamps and fires once more.
        on_segment_landed(&worktree, &Some("main*".to_string()));
        assert_eq!(cell.get().as_deref(), Some("main*"));
        assert_eq!(repaint_request_count() - before, 2);
        end_pass();
    }

    #[test]
    fn issue787_landing_for_another_worktree_is_ignored() {
        let _guard = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        end_pass();
        let worktree = PathBuf::from("/tmp/issue787-other-repo");
        let cell = Arc::new(LiveVcsCell::new(None));
        register_editor(Arc::new(|| {}), None);
        begin_pass(Some(worktree.clone()), Some(cell.clone()));
        let before = repaint_request_count();
        on_segment_landed(
            Path::new("/tmp/issue787-elsewhere"),
            &Some("dev".to_string()),
        );
        assert_eq!(
            cell.get(),
            None,
            "another repo's landing must not land here"
        );
        assert_eq!(repaint_request_count(), before);
        end_pass();
    }

    #[test]
    fn issue787_landing_without_a_pass_is_ignored() {
        let _guard = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        end_pass();
        let worktree = PathBuf::from("/tmp/issue787-nopass-repo");
        let cell = Arc::new(LiveVcsCell::new(None));
        register_editor(Arc::new(|| {}), None);
        let before = repaint_request_count();
        // No begin_pass: a landing while a command executes (or in a
        // non-interactive shell) must not touch any prompt state.
        on_segment_landed(&worktree, &Some("main".to_string()));
        assert_eq!(cell.get(), None);
        assert_eq!(repaint_request_count(), before);
    }

    #[test]
    fn issue787_open_menu_defers_the_repaint_but_keeps_the_value() {
        let _guard = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        end_pass();
        let worktree = PathBuf::from("/tmp/issue787-menu-repo");
        let cell = Arc::new(LiveVcsCell::new(None));
        let session: SharedCycleSession = Arc::new(Mutex::new(CycleSession::default()));
        session.lock().unwrap().open = true;
        register_editor(Arc::new(|| {}), Some(session.clone()));
        begin_pass(Some(worktree.clone()), Some(cell.clone()));
        let before = repaint_request_count();
        on_segment_landed(&worktree, &Some("main".to_string()));
        assert_eq!(
            cell.get().as_deref(),
            Some("main"),
            "the value lands in the cell even while the menu owns the screen"
        );
        assert_eq!(
            repaint_request_count(),
            before,
            "no repaint may race an open completion menu; the updated cell rides the next natural repaint"
        );
        end_pass();
    }
}
