mod tests {
    use super::super::*;

    fn compress(names: &[&str]) -> String {
        compress_braces(
            &names
                .iter()
                .map(|name| name.to_string())
                .collect::<Vec<_>>(),
        )
        .expect("non-empty names compress")
    }

    #[test]
    fn brace_compression_matches_gnu_shapes() {
        // All names share a prefix: the prefix moves outside the braces.
        assert_eq!(compress(&["foobar", "foobaz"]), "fooba{r,z}");
        assert_eq!(compress(&["foo1", "foo2", "foo3"]), "foo{1,2,3}");
        // No common prefix: the whole list gets a surrounding brace.
        assert_eq!(compress(&["apple", "banana"]), "{apple,banana}");
        // Several groups at top level each keep their own prefix.
        assert_eq!(compress(&["file1", "file2", "other"]), "{file{1,2},other}");
        // A single match is just quoted, without braces.
        assert_eq!(compress(&["only"]), "only");
        assert_eq!(compress_braces(&[]), None);
    }

    #[test]
    fn brace_compression_backslash_quotes_special_bytes() {
        // Spaces, commas and literal braces are quoted; structural braces
        // are not.
        assert_eq!(compress(&["a b", "a c"]), "a\\ {b,c}");
        assert_eq!(compress(&["a,b", "a,c"]), "a\\,{b,c}");
        assert_eq!(compress(&["x{1", "x{2"]), "x\\{{1,2}");
        // A leading comment character is quoted like sh_backslash_quote.
        assert_eq!(compress(&["#a", "#b"]), "\\#{a,b}");
    }

    #[test]
    fn sh_backslash_quote_follows_the_default_bstab() {
        assert_eq!(sh_backslash_quote("plain-name.txt"), "plain-name.txt");
        assert_eq!(sh_backslash_quote("a b"), "a\\ b");
        assert_eq!(sh_backslash_quote("a{b}|c"), "a\\{b\\}\\|c");
        assert_eq!(sh_backslash_quote("a#b"), "a#b");
        assert_eq!(sh_backslash_quote("#tag"), "\\#tag");
        assert_eq!(sh_backslash_quote("a\\b"), "a\\\\b");
        assert_eq!(sh_backslash_quote("héllo"), "héllo");
    }

    #[test]
    fn brace_compression_respects_utf8_char_boundaries() {
        assert_eq!(compress(&["è", "é"]), "{è,é}");
        assert_eq!(compress(&["世.txt", "中.txt"]), "{世.txt,中.txt}");
        assert_eq!(compress(&["dir/中文", "dir/中国"]), "dir/中{国,文}");
    }
}
