"""Refs #1362. Run python verify1362.py on an authorized Windows x64 CI worker.
--check-zips DIR only checks the Windows artifacts, never executes a client.
"""
import argparse
import hashlib
import os
from pathlib import Path
import platform
import subprocess
import tempfile
import time
import urllib.request
import zipfile

PACKAGES = [
    ("unixwin/niubash", "v1.5.9", "niubash-v1.5.9-win-x64.zip",
     "niubash-v1.5.9-win-x64/niu.exe", "9a978204d6baf4918c67fdfc8e59d417d10d2f02a9e65b42782969133f4969e3"),
    ("atuinsh/atuin", "v18.29.0", "atuin-x86_64-pc-windows-msvc.zip",
     "atuin.exe", "6a3e95c13e06f3c9e9fbffe5c8c1c505af202943b88dbcc7be4e1d97f661b343"),
    ("jdx/mise", "v2026.12.18", "mise-v2026.12.18-windows-x64.zip",
     "mise/bin/mise.exe", "6d172ed81c93cca21e40afd742a1a53e430bd5ad14ce19a2ccfe02aff9dd9324"),
]

def prepare(root, local):
    apps = []
    for repo, tag, name, entry, digest in PACKAGES:
        archive = (local or root) / name
        if not local:
            urllib.request.urlretrieve(f"https://github.com/{repo}/releases/download/{tag}/{name}", archive)
        if hashlib.sha256(archive.read_bytes()).hexdigest() != digest:
            raise ValueError(name)
        dest = root / repo.split('/')[1]
        with zipfile.ZipFile(archive) as z:
            z.extractall(dest)
        exe = dest / entry
        with exe.open('rb') as f:
            f.seek(60)
            f.seek(int.from_bytes(f.read(4), 'little'))
            if f.read(6) != b'PE\0\0\x64\x86':
                raise ValueError(entry)
        print("SHA256 + PE x64 OK", name, entry)
        apps.append(exe)
    return apps

def test(root, apps):
    niu, atuin, mise = apps
    home = root / "home"
    demo = home / "demo"
    demo.mkdir(parents=True)
    cfg = demo / "mise.toml"
    cfg.write_text('[env]\nNIU1362 = "inside"\n', encoding="ascii")
    env = {k: os.environ[k] for k in ("SystemRoot","WINDIR","COMSPEC","PATHEXT","OS","PROCESSOR_ARCHITECTURE") if k in os.environ}
    env.update(PATH=os.pathsep.join([str(p.parent) for p in apps]+[str(Path(env["SystemRoot"])/"System32")]),
               HOME=str(home), USERPROFILE=str(home), TEMP=str(root), TMP=str(root),
               USERNAME="ci1362", MISE_OFFLINE="1", ATUIN_SYNC__RECORDS="false")
    for key in ("LOCALAPPDATA","APPDATA","XDG_DATA_HOME","XDG_CONFIG_HOME","XDG_CACHE_HOME","ATUIN_CONFIG_DIR","ATUIN_DATA_DIR"):
        d = home / key
        d.mkdir()
        env[key] = str(d)

    def run(*args):
        p = subprocess.run(args, env=env, cwd=home, stdin=subprocess.DEVNULL,
                           capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=60)
        print(args, "rc", p.returncode, p.stdout, p.stderr, flush=True)
        p.check_returncode()
        if "command not found" in p.stderr.lower():
            raise RuntimeError(p.stderr)
        return p.stdout.splitlines()

    for app in apps:
        run(app, "--version")
    env["ATUIN_SESSION"] = run(atuin, "uuid")[-1].strip()
    failures = []
    for name, script, markers in [
        ("mise", '''eval "$(mise activate bash)" &&
cd demo && _mise_hook && printf 'enter=%s\\n' "$NIU1362" &&
cd .. && _mise_hook && printf 'leave=%s\\n' "${NIU1362-unset}"''', ["enter=inside","leave=unset"]),
        ("atuin", '''eval "$(atuin init bash)" &&
__atuin_preexec "echo win1362" && test -n "$ATUIN_HISTORY_ID" &&
__atuin_precmd''', ["echo win1362"]),
    ]:
        try:
            if name == "mise":
                run(mise, "trust", str(cfg))
            lines = run(niu, "--norc", "-i", "-c", script)
            if name == "atuin":
                # history end is detached by the integration, so shell wait is insufficient.
                for _ in range(10):
                    time.sleep(0.5)
                    lines = run(atuin, "history", "list", "--format", "{command}")
                    if markers[0] in lines:
                        break
            if not all(marker in lines for marker in markers):
                raise ValueError(f"missing expected lines {markers}")
        except (ValueError, RuntimeError, subprocess.SubprocessError) as exc:
            failures.append((name, str(exc)))
    if failures:
        raise SystemExit(str(failures))
    print("PASS Windows x64 explicit hooks only")

if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--check-zips", type=Path)
    local = parser.parse_args().check_zips
    if not local and (os.name != "nt" or platform.machine().lower() not in ("amd64","x86_64")):
        raise SystemExit("Requires Windows x64")
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        apps = prepare(root, local)
        if not local:
            test(root, apps)
