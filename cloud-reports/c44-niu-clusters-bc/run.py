#!/usr/bin/env python3
"""Compare the two file invocation paths on Linux. Run from the niubash root."""
import argparse
from pathlib import Path
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
BASH = Path("/usr/bin/bash")
# ID, argv after the shell name, initial file (if any), startup action
CASES = [
    ("B1", ["f", "x"], "f", ""),
    ("B2", ["f"], "f", ""),
    ("B3", ["./f", "x", "z z"], "f", ""),
    ("B4", ["missing", "x"], None, ""),
    ("B5", ["./missing"], None, ""),
    ("B6", ["f", "x"], None, "create"),
    ("B7", ["missing", "x"], None, "exit"),
    ("B8", ["f", "x"], "f", "rename"),
    ("C1", ["--", "f", "x"], "f", ""),
    ("C2", ["-u", "f", "x"], "f", ""),
    ("C3", ["-e", "./f", "x"], "f", ""),
    ("C4", ["-u", "--", "f", "x", "z z"], "f", ""),
    ("C5", ["--", "-file", "x"], "-file", ""),
    ("C6", ["-u", "missing", "x"], None, ""),
    ("C7", ["-o", "nounset", "f", "x"], "f", "rename"),
]


def run(shell, args, filename, action):
    with tempfile.TemporaryDirectory() as work:
        if filename:
            (Path(work) / filename).write_bytes((HERE / "body.sh").read_bytes())
        env = dict(
            LC_ALL="C", PATH="/usr/bin:/bin", HOME=work,
            BASH_ENV=str(HERE / "startup.sh"), ACTION=action,
        )
        if action == "rename":
            env["BASH_ARGV0"] = "custom"
        # Same argv[0] for both processes, including on open errors.
        result = subprocess.run(
            ["niu", *args], executable=shell, cwd=work, env=env,
            stdin=subprocess.DEVNULL, capture_output=True, timeout=10,
        )
        return result.stdout, result.stderr, result.returncode


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("niu", type=Path, nargs="?", default=Path("target/debug/niu"))
    niu = parser.parse_args().niu.resolve(strict=True)
    version = subprocess.check_output([BASH, "--version"], env={"LC_ALL": "C"})
    print(version.splitlines()[0].decode(), "UNCALIBRATED")
    print("Values are (stdout, stderr, status).")
    different = 0
    for case, args, filename, action in CASES:
        reference = run(BASH, args, filename, action)
        candidate = run(niu, args, filename, action)
        fields = zip(("stdout", "stderr", "status"), reference, candidate)
        changes = [key for key, a, b in fields if a != b]
        print(case, args, action or "set", " ".join(changes) or "match")
        print("  bash", reference)
        print("  niu ", candidate)
        different += bool(changes)
    print(f"{len(CASES) - different}/{len(CASES)} match, {different} differ")
    return int(different != 0)


if __name__ == "__main__":
    raise SystemExit(main())
