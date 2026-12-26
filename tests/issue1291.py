"""Run with python issue1291.py <path-to-niu-or-niu.exe>. No file operands."""
import argparse
from pathlib import Path
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("niu", type=Path)
binary = parser.parse_args().niu.resolve(strict=True)
cases = [(prefix + flag, 0, b"") for prefix in ("rm ", "command rm ")
         for flag in ("-f", "-fr", "-rf", "--force", "-f --")]
cases.append(("if rm -f && rm -fr && rm -rf; then echo OK; else echo BAD; fi", 0, b"OK\n"))
cases.append(("rm", None, b""))
failures = 0
with tempfile.TemporaryDirectory(prefix="niu1291-") as tmp:
    subprocess.run([binary, "--version"], cwd=tmp, check=True, timeout=15)
    for script, status, stdout in cases:
        (Path(tmp) / "t.sh").write_bytes((script + "\n").encode("ascii"))
        p = subprocess.run([binary, "--norc", "t.sh"], cwd=tmp,
                           capture_output=True, timeout=15, stdin=subprocess.DEVNULL)
        ok = (p.returncode == status and not p.stderr if status == 0
              else 0 < p.returncode < 126 and bool(p.stderr))
        ok = ok and p.stdout.replace(b"\r\n", b"\n") == stdout
        print("PASS" if ok else "FAIL", script, "rc=", p.returncode,
              "out=", repr(p.stdout), "err=", repr(p.stderr))
        failures += int(not ok)
print(f"{failures}/{len(cases)} failed")
raise SystemExit(int(bool(failures)))
