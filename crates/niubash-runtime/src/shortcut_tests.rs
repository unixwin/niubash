mod tests {
    use super::super::*;

    #[test]
    fn plan_is_the_single_direct_form() {
        let niu = Path::new("C:/Program Files/Niubash/niu.exe");
        let ico = Path::new("C:/Program Files/Niubash/assets/niubash-icon.ico");
        let plan = ShortcutPlan::build(niu, Some(ico), Path::new("%USERPROFILE%"));
        assert_eq!(plan.target, niu);
        assert_eq!(plan.arguments, "");
        assert_eq!(plan.working_directory, Path::new("%USERPROFILE%"));
        assert_eq!(plan.icon, Some(ico.to_path_buf()));
    }

    #[test]
    fn plan_for_installation_starts_in_the_literal_user_profile() {
        let niu = Path::new("C:/Program Files/Niubash/niu.exe");
        let plan = plan_for_installation(niu, None);
        assert_eq!(plan.target, niu);
        assert_eq!(plan.working_directory, PathBuf::from("%USERPROFILE%"));
    }
}
