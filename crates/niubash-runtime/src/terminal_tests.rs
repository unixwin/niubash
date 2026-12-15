mod tests {
    use super::super::*;

    /// niubash#852: zero dimensions must not reach layout math, and
    /// a real dimension must survive untouched.
    #[test]
    fn issue852_sane_terminal_size_guards_zero_dimensions() {
        assert_eq!(sane_terminal_size(Some((120, 40))), (120, 40));
        assert_eq!(sane_terminal_size(Some((0, 40))), (80, 40));
        assert_eq!(sane_terminal_size(Some((120, 0))), (120, 24));
        assert_eq!(sane_terminal_size(Some((0, 0))), (80, 24));
        assert_eq!(sane_terminal_size(None), (80, 24));
    }
}
