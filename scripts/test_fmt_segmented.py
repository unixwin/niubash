#!/usr/bin/env python3
"""Unit tests for scripts/fmt-segmented.sh (niubash#894 Rule 5)."""

from pathlib import Path
import subprocess
import tempfile
import unittest

REPO_ROOT = Path(__file__).resolve().parent.parent
SCRIPT = REPO_ROOT / "scripts" / "fmt-segmented.sh"


class TestFmtSegmented(unittest.TestCase):
    def _run(self, *args: str, cwd: Path = REPO_ROOT) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            ["bash", str(SCRIPT), *args],
            cwd=cwd,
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

    def test_invalid_base_ref_fails_nonzero(self) -> None:
        res = self._run("--check", "--base", "refs/nonexistent/invalid-ref-999999")
        self.assertEqual(res.returncode, 2, msg=res.stdout + res.stderr)
        self.assertIn("invalid --base ref", res.stderr)

    def test_missing_explicit_file_fails_nonzero(self) -> None:
        res = self._run("--check", "does_not_exist_12345.rs")
        self.assertEqual(res.returncode, 2, msg=res.stdout + res.stderr)
        self.assertIn("target file not found", res.stderr)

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

    def test_write_formats_only_targeted_file_and_skips_child_mods(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            parent = Path(td) / "parent.rs"
            child = Path(td) / "child.rs"
            untouched = Path(td) / "untouched.rs"
            parent_dirty = "mod child;\nfn main(){child::f();}\n"
            child_dirty = "pub fn f(){let x=1;let _=x;}\n"
            parent.write_text(parent_dirty, encoding="utf-8")
            child.write_text(child_dirty, encoding="utf-8")
            untouched.write_text(child_dirty, encoding="utf-8")

            res = self._run("--write", str(parent))
            self.assertEqual(res.returncode, 0, msg=res.stdout + res.stderr)
            self.assertNotEqual(parent.read_text(encoding="utf-8"), parent_dirty)
            # Stdin mode must not follow or modify out-of-line child module.
            self.assertEqual(child.read_text(encoding="utf-8"), child_dirty)
            self.assertEqual(untouched.read_text(encoding="utf-8"), child_dirty)

            verify = self._run("--check", str(parent))
            self.assertEqual(verify.returncode, 0, msg=verify.stdout + verify.stderr)

    def test_write_mode_syntax_error_exits_nonzero(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            broken = Path(td) / "broken.rs"
            broken.write_text("fn main( {\n", encoding="utf-8")

            res = self._run("--write", str(broken))
            self.assertNotEqual(res.returncode, 0, msg=res.stdout + res.stderr)

    def test_relative_path_resolved_from_caller_cwd(self) -> None:
        runtime_dir = REPO_ROOT / "crates" / "niubash-runtime"
        res = self._run("--check", "src/syntax_highlighting.rs", cwd=runtime_dir)
        self.assertEqual(res.returncode, 0, msg=res.stdout + res.stderr)
        self.assertIn("fmt-segmented [niubash-runtime]:", res.stdout)


if __name__ == "__main__":
    unittest.main()
