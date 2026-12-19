#!/usr/bin/env python3
"""Unit tests for scripts/fmt-segmented.sh (niubash#894 Rule 5)."""

from pathlib import Path
import subprocess
import tempfile
import unittest

REPO_ROOT = Path(__file__).resolve().parent.parent
SCRIPT = REPO_ROOT / "scripts" / "fmt-segmented.sh"


class TestFmtSegmented(unittest.TestCase):
    def _run(self, *args: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            ["bash", str(SCRIPT), *args],
            cwd=REPO_ROOT,
            capture_output=True,
            text=True,
            check=False,
        )

    def test_help_and_unknown_flag(self) -> None:
        res_help = self._run("--help")
        self.assertEqual(res_help.returncode, 0)
        self.assertIn("--check", res_help.stdout)
        self.assertIn("--write", res_help.stdout)

        res_bad = self._run("--nonexistent-flag")
        self.assertEqual(res_bad.returncode, 2)

    def test_check_clean_file_exits_zero(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            f = Path(td) / "clean.rs"
            content = "fn main() {\n    println!(\"ok\");\n}\n"
            f.write_text(content, encoding="utf-8")

            res = self._run("--check", str(f))
            self.assertEqual(res.returncode, 0, msg=res.stdout + res.stderr)
            self.assertIn("status=ok", res.stdout)
            self.assertEqual(f.read_text(encoding="utf-8"), content)

    def test_check_dirty_file_exits_one_and_never_writes(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            f = Path(td) / "dirty.rs"
            dirty = "fn main(){println!(\"hi\");}\n"
            f.write_text(dirty, encoding="utf-8")

            res = self._run("--check", str(f))
            self.assertEqual(res.returncode, 1, msg=res.stdout + res.stderr)
            self.assertIn("status=drift", res.stdout)
            # Contract: --check must never modify the file on disk.
            self.assertEqual(f.read_text(encoding="utf-8"), dirty)

    def test_write_formats_only_targeted_file(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            target = Path(td) / "target.rs"
            untouched = Path(td) / "untouched.rs"
            dirty = "fn main(){println!(\"hi\");}\n"
            target.write_text(dirty, encoding="utf-8")
            untouched.write_text(dirty, encoding="utf-8")

            res = self._run("--write", str(target))
            self.assertEqual(res.returncode, 0, msg=res.stdout + res.stderr)
            self.assertNotEqual(target.read_text(encoding="utf-8"), dirty)
            self.assertEqual(untouched.read_text(encoding="utf-8"), dirty)

            # Follow-up --check on the formatted target must pass.
            verify = self._run("--check", str(target))
            self.assertEqual(verify.returncode, 0, msg=verify.stdout + verify.stderr)

    def test_segment_classification_runtime_vs_root(self) -> None:
        runtime_file = REPO_ROOT / "crates" / "niubash-runtime" / "src" / "syntax_highlighting.rs"
        res = self._run("--check", str(runtime_file))
        self.assertEqual(res.returncode, 0, msg=res.stdout + res.stderr)
        self.assertIn("fmt-segmented [niubash-runtime]:", res.stdout)


if __name__ == "__main__":
    unittest.main()
