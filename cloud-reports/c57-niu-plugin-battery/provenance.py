"""Capture host, version and build evidence for this Linux run."""
import argparse
import hashlib
import json
import platform
from pathlib import Path
import subprocess
import tomllib

from battery import BASE, ROOT, NIU, BASH, VERSION, EDITOR


def output(*args):
    return subprocess.check_output(args, cwd=ROOT, text=True).strip()


def digest(path):
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def embedded_versions():
    # Read the built-in editor's exported version variables from this
    # little-endian ELF64 executable. Do not infer from installed libreadline.
    data = Path(BASH).read_bytes()
    assert data[:6] == b"\x7fELF\x02\x01"
    symbols = [s.split() for s in output("readelf", "-Ws", BASH).splitlines()
               if s.endswith((" rl_library_version", " rl_readline_version"))]
    loads = [s.split() for s in output("readelf", "-lW", BASH).splitlines()
             if s.strip().startswith("LOAD ")]

    def offset(va):
        for row in loads:
            off, addr, size = (int(row[i], 16) for i in (1, 2, 4))
            if addr <= va < addr + size:
                return off + va - addr
        raise ValueError(va)

    values = {}
    for row in symbols:
        pos = offset(int(row[1], 16))
        n = int.from_bytes(data[pos:pos + int(row[2])], "little")
        values[row[-1]] = (f"0x{n:04x}" if row[-1] == "rl_readline_version"
                           else data[offset(n):].split(b"\0", 1)[0].decode())
    assert len(values) == 2 and all(f"{k} {v}" in EDITOR for k, v in values.items())
    return values


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("build_log", type=Path)
    args = parser.parse_args()
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
    rubash = output("git", "-C", "../rubash", "rev-parse", "HEAD")
    assert not output("git", "-C", "../rubash", "status", "--porcelain")
    niu = output(NIU, "--version")
    assert rubash[:12] in niu and "Niubash 1.5.10" in niu
    assert output("git", "diff", "--name-only", BASE, "--", ".", ":(exclude)cloud-reports") == ""
    print(json.dumps({
        "source": BASE, "rubash": rubash, "ruline": next(x["source"] for x in lock["package"]
                                                         if x["name"] == "ruline"),
        "build": "cargo build --locked", "log": args.build_log.read_text(),
        "cargo": output("cargo", "--version"), "rustc": output("rustc", "--version"),
        "system": platform.freedesktop_os_release()["PRETTY_NAME"], "arch": platform.machine(),
        "python": platform.python_version(), "binary": NIU, "version": niu,
        "binary_sha256": digest(NIU), "lock_sha256": digest(ROOT / "Cargo.lock"),
        "gnu": BASH, "reference": "UNCALIBRATED " + VERSION, "gnu_sha256": digest(BASH),
        "package": output("dpkg-query", "-W", "bash"), "embedded_editor": embedded_versions(),
        "plugin_help": output(NIU, "plugin", "--help")
    }, indent=2))


if __name__ == "__main__":
    main()
