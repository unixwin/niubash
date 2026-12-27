mod tests {
    use super::super::*;
    use ruline::{IdeMenu, ListMenu, MenuBuilder};

    fn flag() -> Arc<AtomicBool> {
        Arc::new(AtomicBool::new(false))
    }

    fn raised(flag: &Arc<AtomicBool>) -> bool {
        flag.load(Ordering::Relaxed)
    }

    /// niubash#832: a stock ListMenu (the completion List style, the
    /// inline style, and the history menu all ride it) raises the
    /// shared flag while active and lowers it on Deactivate — the
    /// hinter stands down for exactly the menu's visible life.
    #[test]
    fn issue832_list_menu_flag_tracks_activation() {
        let flag = flag();
        let mut menu = MenuOpenFlagMenu::new(
            Box::new(ListMenu::default().with_name("completion_menu")),
            flag.clone(),
        );
        assert_eq!(menu.name(), "completion_menu");
        assert!(!raised(&flag));
        menu.menu_event(MenuEvent::Activate(false));
        assert!(menu.is_active());
        assert!(raised(&flag), "an open list menu must raise the flag");
        menu.menu_event(MenuEvent::Deactivate);
        assert!(!menu.is_active());
        assert!(!raised(&flag), "the flag must fall with the menu");
    }

    /// niubash#832: the Ide popup gets the same tracking, and a direct
    /// `set_active` (the engine's other activation face) syncs too.
    #[test]
    fn issue832_ide_menu_flag_tracks_activation_and_set_active() {
        let flag = flag();
        let mut menu = MenuOpenFlagMenu::new(Box::new(IdeMenu::default()), flag.clone());
        menu.set_active(true);
        assert!(raised(&flag));
        menu.set_active(false);
        assert!(!raised(&flag));
        menu.menu_event(MenuEvent::Activate(false));
        assert!(raised(&flag));
        menu.menu_event(MenuEvent::Deactivate);
        assert!(!raised(&flag));
    }
}
