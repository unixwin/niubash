import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from types import SimpleNamespace
import check


class Fixture(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / "Program Files/Niubash"
        self.root.mkdir(parents=True)
        self.engine = self.root / "niu.exe"
        self.engine.write_bytes(b"old")
        self.bash = self.root / "winuxcmd/bin/bash.exe"
        for d in ("bin", "usr/bin"):
            folder = self.root / "winuxcmd" / d
            folder.mkdir(parents=True)
            for name in ("bash.exe", "sh.exe"):
                os.link(self.engine, folder / name)

    def run_case(self, action, parent=None, scope="machine"):
        with patch.object(check, "HERE", self.root), patch.object(check, "parent_image", return_value=parent), \
             patch.object(check.subprocess, "run", return_value=SimpleNamespace(returncode=0, stdout="niu")), \
             patch("builtins.print"):
            return check.check(SimpleNamespace(root=self.root, action=action, scope=scope))

    def test_upgrade(self):
        self.assertEqual(self.run_case("before"), 0)
        self.engine.write_bytes(b"new")
        self.assertEqual(self.run_case("after"), 0)

    def test_no_upgrade(self):
        self.run_case("before")
        self.assertEqual(self.run_case("after"), 1)

    def test_stale_face(self):
        self.bash.unlink()
        self.bash.write_bytes(b"old")
        self.assertEqual(self.run_case("clean"), 1)

    def test_same_inode_wrong_name(self):
        self.assertEqual(self.run_case("start", self.engine), 1)
        self.assertEqual(self.run_case("desktop", self.bash), 0)

    def test_portable(self):
        for face in (self.root / "winuxcmd").rglob("*.exe"):
            face.unlink()
            face.write_bytes(b"shim")
        self.assertEqual(self.run_case("start", self.engine, "portable"), 0)

    def test_activation(self):
        config = json.loads(json.dumps(check.settings(self.root)))
        self.assertEqual(config["terminal.integrated.profiles.windows"]["Niubash"]["path"], str(self.bash))
        with patch.dict(os.environ, VIRTUAL_ENV=str(check.VENV)), patch.object(check.sys, "prefix", str(check.VENV)):
            self.assertEqual(self.run_case("python", self.bash), 0)

    def test_no_activation(self):
        with patch.dict(os.environ, VIRTUAL_ENV=""):
            self.assertEqual(self.run_case("python", self.bash), 1)
