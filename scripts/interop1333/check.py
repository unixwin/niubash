"""Run inside a fresh disposable Windows test VM. No elevation or setup commands."""
import argparse
import ctypes
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).resolve().parent
VENV = HERE / ".venv"


def parent_image():
    from ctypes import wintypes as w
    k = ctypes.WinDLL("kernel32", use_last_error=True)
    k.OpenProcess.argtypes = [w.DWORD, w.BOOL, w.DWORD]
    k.OpenProcess.restype = w.HANDLE
    k.QueryFullProcessImageNameW.argtypes = [w.HANDLE, w.DWORD, w.LPWSTR, ctypes.POINTER(w.DWORD)]
    k.CloseHandle.argtypes = [w.HANDLE]
    handle = k.OpenProcess(0x1000, False, os.getppid())
    if not handle:
        raise ctypes.WinError(ctypes.get_last_error())
    try:
        buf = ctypes.create_unicode_buffer(32768)
        length = w.DWORD(len(buf))
        if not k.QueryFullProcessImageNameW(handle, 0, buf, ctypes.byref(length)):
            raise ctypes.WinError(ctypes.get_last_error())
        return Path(buf.value)
    finally:
        k.CloseHandle(handle)


def layout(root):
    engine = root / "niu.exe"
    links = {f"{d}/{name}": (root / "winuxcmd" / d / name).samefile(engine)
             for d in ("bin", "usr/bin") for name in ("bash.exe", "sh.exe")}
    return {"hardlinks": links, "sha256": hashlib.sha256(engine.read_bytes()).hexdigest()}


def settings(root):
    profile = {"path": str(root / "winuxcmd/bin/bash.exe"), "args": []}
    return {"terminal.integrated.profiles.windows": {"Niubash": profile},
            "terminal.integrated.defaultProfile.windows": "Niubash",
            "terminal.integrated.automationProfile.windows": profile,
            "python.defaultInterpreterPath": str(VENV / "Scripts/python.exe"),
            "python.terminal.activateEnvironment": True}


def check(args):
    root = args.root.resolve(strict=True)
    data = layout(root)
    bash = root / "winuxcmd/bin/bash.exe"
    if args.action == "prepare":
        if VENV.exists() or (HERE / ".vscode").exists():
            raise SystemExit("Use a fresh fixture directory")
        subprocess.run([sys.executable, "-m", "venv", "--without-pip", str(VENV)], check=True)
        (HERE / ".vscode").mkdir()
        (HERE / ".vscode/settings.json").write_text(json.dumps(settings(root), indent=2), encoding="utf8")
        return 0
    report = HERE / f"{args.scope}-{args.action}.json"
    data.update(root=str(root), scope=args.scope, action=args.action)
    if args.action in ("before", "after", "clean"):
        result = subprocess.run([str(root / "niu.exe"), "--version"], capture_output=True,
                                text=True, errors="replace", timeout=15)
        data.update(version=result.stdout.strip(), code=result.returncode)
        ok = result.returncode == 0 and bool(data["version"])
        if args.action == "after":
            old = json.loads((HERE / f"{args.scope}-before.json").read_text(encoding="utf8"))
            data["updated_in_place"] = old["root"] == str(root) and old["sha256"] != data["sha256"]
            ok &= data["updated_in_place"]
    else:
        observed = parent_image()
        expected = root / "niu.exe" if args.scope == "portable" else bash
        data.update(parent=str(observed), expected=str(expected))
        ok = observed == expected
        if args.action == "python":
            active = os.getenv("VIRTUAL_ENV")
            data.update(virtual_env=active, interpreter=sys.executable, prefix=sys.prefix)
            ok &= bool(active) and Path(active) == VENV and Path(sys.prefix) == VENV and sys.prefix != sys.base_prefix
    if args.action != "before":
        ok &= all(v == (args.scope != "portable") for v in data["hardlinks"].values())
    data["automatic_checks_only"] = ok
    print(json.dumps(data, indent=2))
    with report.open("x", encoding="utf8") as out:
        json.dump(data, out, indent=2)
    return 0 if ok else 1


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("root", type=Path)
    p.add_argument("scope", choices=["user", "machine", "portable"])
    p.add_argument("action", choices=["before", "after", "clean", "prepare", "start", "desktop", "python"])
    args = p.parse_args()
    if os.name != "nt":
        p.error("Windows VM required")
    sys.exit(check(args))
