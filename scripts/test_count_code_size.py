#!/usr/bin/env python3
"""Unit tests for scripts/count_code_size.py (niubash#894)."""

from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import count_code_size as ccs


class CountCodeSizeTests(unittest.TestCase):
    def test_count_rust_lines_skips_blank_and_comments(self) -> None:
        sample = [
            "// single line comment\n",
            "\n",
            "/* block\n",
            "   comment */\n",
            "pub fn live() -> i32 {\n",
            "    /* inline */ 42 // trailing\n",
            "}\n",
        ]
        counts = ccs.count_rust_lines(sample)
        self.assertEqual(counts.physical, 7)
        self.assertEqual(counts.net, 3)

    def test_count_rust_lines_ignores_comment_markers_inside_string_literals(self) -> None:
        # A `/*` inside a string literal used to open a phantom block comment
        # that swallowed the rest of the file (doctor.rs `/dev/*` lost 533
        # lines this way).
        sample = [
            'let rules = "/dev/* are path-converted";\n',
            "fn live() -> i32 {\n",
            "    42\n",
            "}\n",
        ]
        counts = ccs.count_rust_lines(sample)
        self.assertEqual(counts.physical, 4)
        self.assertEqual(counts.net, 4)

    def test_count_rust_lines_handles_raw_strings_and_nested_block_comments(self) -> None:
        sample = [
            'let script = r#"for f in "$DIR"/*; do :; done"#;\n',
            "fn live() {}\n",
            "/* outer /* inner */ still comment */\n",
            "fn after_comment() {}\n",
            "/* back to comment\n",
            "   fn hidden() {}\n",
            "*/\n",
            "fn tail() {}\n",
        ]
        counts = ccs.count_rust_lines(sample)
        self.assertEqual(counts.physical, 8)
        self.assertEqual(counts.net, 4)

    def test_count_rust_lines_char_literals_and_lifetimes_do_not_shift_state(self) -> None:
        sample = [
            "fn quote(c: char) -> char { '\"' }\n",
            "fn slash(c: char) -> bool { c == '/' || c == '\\'' }\n",
            "fn first<'a>(s: &'a str) -> &'a str { s }\n",
            "fn live() {}\n",
        ]
        counts = ccs.count_rust_lines(sample)
        self.assertEqual(counts.physical, 4)
        self.assertEqual(counts.net, 4)

    def test_count_rust_lines_hex_char_literal_keeps_quote_state(self) -> None:
        # Regression (CodeRabbit review): the `\x` arm checked the closing
        # quote one digit early, so `'\x41'` never consumed its closing
        # tick; the tick paired with the next literal's opening tick and
        # the `"` became a persistent string opener, counting the
        # comment-only line as code (3 net instead of 2).
        sample = [
            "fn main() { let _ = ['\\x41','\"'];\n",
            "    // comment only\n",
            "}\n",
        ]
        counts = ccs.count_rust_lines(sample)
        self.assertEqual(counts.physical, 3)
        self.assertEqual(counts.net, 2)

    def test_split_inline_test_block_ignores_external_path_mod(self) -> None:
        lines = [
            "pub fn a() {}\n",
            "#[cfg(test)]\n",
            '#[path = "foo_tests.rs"]\n',
            "mod tests;\n",
        ]
        main_lines, test_lines = ccs.split_inline_test_block(lines)
        self.assertEqual(len(main_lines), 4)
        self.assertEqual(len(test_lines), 0)

    def test_split_inline_test_block_extracts_inline_mod(self) -> None:
        lines = [
            "pub fn a() {}\n",
            "#[cfg(test)]\n",
            "mod tests {\n",
            "    #[test]\n",
            "    fn t() {}\n",
            "}\n",
        ]
        main_lines, test_lines = ccs.split_inline_test_block(lines)
        self.assertEqual(len(main_lines), 1)
        self.assertEqual(len(test_lines), 5)

    def test_analyze_repo_buckets_oversized_and_dead_code(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "src").mkdir()
            (root / "tests").mkdir()
            (root / "crates" / "niubash-runtime" / "src" / "plugins").mkdir(parents=True)

            # Main file with inline tests + plain allow(dead_code) + cfg_attr
            (root / "src" / "main.rs").write_text(
                "\n".join(
                    [
                        "#[allow(dead_code)]",
                        "fn plain_zombie() {}",
                        "#[cfg_attr(not(windows), allow(dead_code))]",
                        "fn win_only() {}",
                        "fn main() {}",
                        "#[cfg(test)]",
                        "mod tests {",
                        "    #[test]",
                        "    fn ok() {}",
                        "}",
                    ]
                )
                + "\n",
                encoding="utf-8",
            )
            # Ratified rollback zone file
            (root / "crates" / "niubash-runtime" / "src" / "plugins" / "assets.rs").write_text(
                "#[allow(dead_code)]\nfn rollback() {}\n",
                encoding="utf-8",
            )
            # External *_tests.rs and tests/ files
            (root / "src" / "main_tests.rs").write_text("fn ext_test() {}\n", encoding="utf-8")
            (root / "tests" / "smoke.rs").write_text("fn smoke() {}\n", encoding="utf-8")

            report = ccs.analyze_repo(root, oversized_threshold=5)
            self.assertEqual(report["main_bucket"]["files"], 2)
            self.assertEqual(report["main_bucket"]["physical"], 7)
            self.assertEqual(report["main_bucket"]["net"], 7)
            self.assertEqual(report["test_bucket"]["external_test_files"], 2)
            self.assertEqual(report["test_bucket"]["inline_test_physical"], 5)
            self.assertEqual(report["test_bucket"]["physical"], 7)
            self.assertEqual(len(report["oversized_files"]), 1)
            self.assertEqual(report["oversized_files"][0]["path"], "src/main.rs")
            self.assertEqual(
                report["dead_code_summary"],
                {
                    "cfg_attr_not_windows": 1,
                    "plain": 1,
                    "ratified_rollback_zone": 1,
                },
            )
            # Ensure JSON and Markdown formatters succeed cleanly
            json.dumps(report)
            md = ccs.format_markdown(report)
            self.assertIn("`src/main.rs`", md)
            self.assertIn("ratified_rollback_zone", md)


if __name__ == "__main__":
    unittest.main()
