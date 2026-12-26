"""Run on a disposable Windows test VM with Python 3.10+ and an unpacked,
trusted, unmodified Niubash portable release. Use a local NTFS temp volume.
Usage: py -3 scripts/wt1347.py "Niubash portable"
Only temporary copies are relinked. No installer, WT settings or registry
commands. This checks the fragment launch target, not WT's UI/discovery.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

FRAGMENT = Path("Microsoft/Windows Terminal/Fragments/Niubash/niubash.json")
GUID = "{7d8b7341-8f4d-4c56-91f0-4ad220d41db1}"


def require(ok, detail):
    if not ok:
        raise RuntimeError(detail)


def invoke(exe, env, *args):
    p = subprocess.run([str(exe), *args], cwd=env["HOME"], env=env,
                       stdin=subprocess.DEVNULL, capture_output=True, timeout=60)
    print(str(exe), args, "exit", p.returncode, p.stdout, p.stderr, flush=True)
    p.check_returncode()
    return p.stdout


def environment(work):
    env = {k: v for k, v in os.environ.items()
           if k.upper() in {"SYSTEMROOT", "WINDIR", "COMSPEC", "PATHEXT",
                            "PROCESSOR_ARCHITECTURE", "NUMBER_OF_PROCESSORS"}}
    env["PATH"] = str(Path(env.get("SYSTEMROOT", "/")) / "System32")
    for key in ("HOME", "USERPROFILE", "LOCALAPPDATA", "APPDATA", "ProgramData",
                "TEMP", "TMP", "XDG_DATA_HOME"):
        folder = work / key
        folder.mkdir(parents=True)
        env[key] = str(folder)
    return env


def generate(root, env):
    target = root / "winuxcmd/bin/bash.exe"
    path = Path(env["ProgramData"]) / FRAGMENT
    require(not path.exists(), "expected a clean temporary ProgramData")
    invoke(root / "niu.exe", env, "--install-wt-profile", "--scope", "machine", "--quiet")
    raw = path.read_bytes()
    profile, = json.loads(raw.decode("utf-8"))["profiles"]
    require(profile["guid"].lower() == GUID and profile["name"] == "Niubash", profile)
    command = profile["commandline"]
    print("WT commandline", command)
    require(command == '"' + target.as_posix() + '"', command)
    return Path(command[1:-1])


def check_layout(source, work, installed):
    root = work / "Niubash 测试"
    env = environment(work)
    shutil.copytree(source, root)
    niu = root / "niu.exe"
    bash = root / "winuxcmd/bin/bash.exe"
    sh = bash.with_name("sh.exe")
    require(niu.read_bytes() != bash.read_bytes(), "need the portable shim as input")
    if installed:
        invoke(niu, env, "--relink-shells", "--force", "--quiet")
    for face in (bash, sh):
        require(niu.samefile(face) == installed, f"wrong link type for {face}")
    launch = generate(root, env)
    for face, name in ((launch, b"bash"), (sh, b"sh")):
        output = invoke(face, env, "-c", "echo $0")
        require(output.rstrip(b"\r\n") == name, (face, output, name))
    print("PASS", work.name)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("portable", type=Path)
    source = parser.parse_args().portable.resolve(strict=True)
    if os.name != "nt":
        parser.error("Windows required for product validation")
    for rel in ("niu.exe", "winuxcmd/bin/bash.exe", "winuxcmd/bin/sh.exe"):
        print(rel, hashlib.sha256((source / rel).read_bytes()).hexdigest())
    with tempfile.TemporaryDirectory(prefix="WT 1347 ") as tmp:
        base = Path(tmp).resolve()
        require(not base.is_relative_to(source), "move input outside the temp parent")
        for label in ("portable", "installed"):
            check_layout(source, base / label, label == "installed")


if __name__ == "__main__":
    main()
