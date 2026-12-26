"""Windows: py -3 check1393.py niu.exe (give a relative path to the binary).
Parser tests: python -m unittest -v test_check1393
Linux control only: python3 check1393.py "$(command -v bash)"
0 consistent (observation only), 1 disagreement, 2 invalid or incomplete.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import tempfile

CASE = """ls -l top.txt | cut -c1-10; stat -c %a top.txt; test -x top.txt; printf 'x=%s' "$?" """

def classify(output):
    lines = output.strip().splitlines()
    if len(lines) != 3:
        raise ValueError("expected three lines")
    listing, mode, status = lines
    if not (re.fullmatch(r"-(?:[r-][w-][x-]){3}", listing)
            and re.fullmatch(r"0?[0-7]{3}", mode)
            and status in ("x=0", "x=1")):
        raise ValueError("invalid listing, mode or test result")
    listed = int("".join("0" if ch == "-" else "1" for ch in listing[1:]), 2)
    return {"ls_matches_stat": listed == int(mode, 8),
            "test_matches_mode": (status == "x=0") == bool(int(mode, 8) & 0o111)}

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    args = parser.parse_args()
    binary = args.binary.resolve()
    control = os.name != "nt"
    if control and (not shutil.which("bash") or binary != Path(shutil.which("bash")).resolve()):
        parser.error("Linux supports bash as a control only")
    if not control and binary.name.lower() != "niu.exe":
        parser.error("select the installed niu.exe")
    report = {"platform": platform.platform(), "control_only": control,
              "binary": binary.name, "observations": []}
    try:
        report["sha256"] = hashlib.sha256(binary.read_bytes()).hexdigest()
        with tempfile.TemporaryDirectory(prefix="niu1393-") as work:
            target = Path(work) / "top.txt"
            target.write_bytes(b"ordinary text\n")
            report["attributes"] = getattr(target.stat(), "st_file_attributes", None)
            for command in ("test -f top.txt", "type -t test", "command -v stat", CASE):
                result = subprocess.run([str(binary), "-c", command], cwd=work,
                                        capture_output=True, timeout=15, text=True,
                                        encoding="utf-8", errors="replace")
                report["observations"].append(dict(command=command, rc=result.returncode,
                                                   stdout=result.stdout, stderr=result.stderr))
                if result.returncode or result.stderr.strip():
                    raise ValueError("command failed or wrote diagnostics")
                if command == "type -t test" and result.stdout.strip() != "builtin":
                    raise ValueError("test was not a shell builtin")
            checks = classify(result.stdout)
            report.update(checks)
            return 0 if all(checks.values()) else 1
    except (OSError, ValueError, subprocess.TimeoutExpired) as exc:
        report["error"] = str(exc)
        return 2
    finally:
        print(json.dumps(report, indent=2))

if __name__ == "__main__":
    raise SystemExit(main())
