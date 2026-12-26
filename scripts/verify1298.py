"""Run the four Windows nextest cases, or inspect one saved run with --log.

The first case is the #1298 candidate. The remaining cases are baseline
controls. Exit zero requires a single clean PASS for each case.
"""
import argparse
from pathlib import Path
import re
import subprocess
import sys

TARGET = "issue1122_piped_stdout_finish"
CASES = (
    "background_job_output_to_file_lets_shell_exit_promptly",
    "background_job_inheriting_stdout_lets_shell_exit_promptly",
    "reader_gone_with_background_job_still_exits_at_once",
    "script_file_route_lets_shell_exit_promptly",
)


def audit(data):
    lines = re.sub(r"\x1b\[[0-9;]*m", "", data).splitlines()
    clean = True
    for index, case in enumerate(CASES):
        flags = []
        for line in lines:
            if not line.rstrip().endswith(TARGET + " " + case):
                continue
            match = re.search(r"\b([A-Z-]+)\s+\[", line)
            flags.append(match.group(1) if match else "UNKNOWN")
        print("candidate" if index == 0 else "control", case, flags or ["MISSING"])
        clean &= flags == ["PASS"]
    return 0 if clean else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--log", type=Path)
    args = parser.parse_args()
    if args.log:
        return audit(args.log.read_text(encoding="utf-8-sig"))
    if sys.platform != "win32":
        parser.error("a provisioned Windows checkout is required")
    expression = " | ".join(f"test(={case})" for case in CASES)
    cmd = [
        "cargo", "nextest", "run", "--locked", "--profile", "ci",
        "--color", "never", "--status-level", "pass",
        "--test", TARGET, "-E", expression,
    ]
    run = subprocess.run(
        cmd, cwd=Path(__file__).resolve().parents[1],
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
    )
    result = audit(run.stdout.decode("utf-8", "replace"))
    return run.returncode or result


if __name__ == "__main__":
    sys.exit(main())
