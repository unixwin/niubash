"""UNVERIFIED-BY-CAPTAIN. Run with Python 3.9+ on windows-11-arm.

python scripts/release/smoke-win-arm64.py
Use --inspect-only on other platforms for archive checks without execution.
"""

import argparse
import ctypes
import hashlib
import io
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import urllib.request
import zipfile

NAME = "niubash-v1.5.9-win-arm64"
URL = f"https://github.com/unixwin/niubash/releases/download/v1.5.9/{NAME}.zip"
SHA256 = "9477f17021a591fee4ab80eacfb8e4b45b2db162ba3309484ae8d48ef455520a"
ARM64 = 0xAA64
BINS = ("winuxcmd/bin", "winuxcmd/usr/bin")
SHELLS = ["niu.exe"] + [f"{d}/{s}.exe" for d in BINS for s in ("bash", "sh")]
WINUX = "winuxcmd/usr/bin/winuxcmd.exe"


def require_host():
    if sys.platform != "win32":
        sys.exit("Windows ARM64 required before download or execution")
    # Ask Windows for the native OS architecture even under emulated Python.
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    process, native = ctypes.c_ushort(), ctypes.c_ushort()
    if not kernel.IsWow64Process2(ctypes.c_void_p(-1), ctypes.byref(process),
                                 ctypes.byref(native)):
        raise ctypes.WinError(ctypes.get_last_error())
    print(f"native machine={native.value:#06x}, guest={process.value:#06x}")
    if native.value != ARM64:
        sys.exit("Windows ARM64 required")


def unpack(parent):
    print(URL)
    with urllib.request.urlopen(URL, timeout=60) as response:
        data = response.read()
    digest = hashlib.sha256(data).hexdigest()
    print(f"{len(data)} bytes sha256={digest}")
    if digest != SHA256:
        sys.exit(f"SHA-256 mismatch, expected {SHA256}")
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        archive.extractall(parent)
    root = parent / NAME
    for rel in SHELLS + [WINUX] + [f"{d}/env.exe" for d in BINS]:
        with (root / rel).open("rb") as f:
            if f.read(2) != b"MZ":
                sys.exit(f"{rel}: missing DOS signature")
            f.seek(0x3C)
            f.seek(struct.unpack("<I", f.read(4))[0])
            signature, machine = struct.unpack("<4sH", f.read(6))
        print(f"{rel}: machine={machine:#06x}")
        if signature != b"PE\0\0" or machine != ARM64:
            sys.exit(f"{rel}: expected ARM64 PE")
    return root


def smoke(root, home):
    home.mkdir()
    env = {k: os.environ[k] for k in ("SystemRoot", "ComSpec", "PATHEXT")}
    env.update(HOME=str(home), USERPROFILE=str(home), TEMP=str(home), TMP=str(home),
               PATH=os.pathsep.join(str(root / d) for d in BINS),
               WINUXCMD_PATH=str(root / WINUX))

    def check(exe, args, out=b"", err=b"", rc=0, stdin=b""):
        p = subprocess.run([str(root / exe), *args], cwd=home, env=env,
                           input=stdin, capture_output=True, timeout=30)
        actual = p.stdout, p.stderr, p.returncode
        print(f"{exe} {ascii(args)} stdout/stderr/rc={actual!r}")
        if actual != (out, err, rc):
            sys.exit(f"expected {(out, err, rc)!r}")

    sample = "牛壳-λ".encode("utf-8")
    for exe in SHELLS:
        check(exe, ["-c", "printf '%s' '牛壳-λ'"], sample)
        check(exe, ["-c", "printf diagnostic >&2; exit 37"], err=b"diagnostic", rc=37)
    check(WINUX, ["cat"], sample, stdin=sample)
    check(WINUX, ["grep", "absent"], rc=1, stdin=b"present\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--inspect-only", action="store_true",
                        help="verify ZIP and PE layout only, never run binaries")
    args = parser.parse_args()
    if not args.inspect_only:
        require_host()
    with tempfile.TemporaryDirectory() as tmp:
        root = unpack(Path(tmp))
        if args.inspect_only:
            print("Archive verified only. Native smoke NOT RUN.")
            return
        smoke(root, Path(tmp) / "home")
    print("Native Windows ARM64 consumer smoke passed.")


if __name__ == "__main__":
    main()
