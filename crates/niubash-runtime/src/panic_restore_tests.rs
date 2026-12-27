mod tests {
    use super::super::*;

    #[test]
    fn restore_is_safe_to_call_repeatedly() {
        restore_terminal_state();
        restore_terminal_state();
    }

    #[test]
    fn install_is_safe_to_call_repeatedly() {
        install_panic_hook();
        install_panic_hook();
    }
}
