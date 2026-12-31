"""Run from the checkout with python3 cloud-reports/c47-niu-clusters-ij/compare.py target/debug/niu."""

import argparse
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from cases import CASES, REPLACEMENT

BASH = Path("/usr/bin/bash")


def run(shell, case):
    with TemporaryDirectory() as tmp:
        home = Path(tmp)
        init = home / ".c47-init"
        env = dict(HOME=tmp, PATH="/usr/bin:/bin", LC_ALL="C")
        if case.init is not None:
            env["BASH_ENV"] = str(init)
            init.write_text(case.init)
        (home / "new").write_text(REPLACEMENT)
        if case.indirect:
            env["C47_FILE"] = env["BASH_ENV"]
            env["BASH_ENV"] = "${C47_FILE}"
        if case.niu_env:
            (home / "host").write_text("echo host\n")
            env["NIU_ENV"] = str(home / "host")
        if case.ps1 is not None:
            env["PS1"] = case.ps1
        if case.ps2 is not None:
            env["PS2"] = case.ps2
        args = [shell]
        if case.profile:
            (home / case.profile_name).write_text(case.profile + "\n")
            args.append("--login")
        stdin = b""
        if case.mode == "command":
            args.extend(["-c", case.body])
        elif case.mode == "file":
            (home / "body").write_text(case.body)
            args.append("body")
        elif case.mode == "stdin":
            args.append("-s")
            stdin = case.body.encode()
        else:
            raise ValueError(case.mode)
        result = subprocess.run(args, cwd=home, env=env, input=stdin,
                                capture_output=True, timeout=10)
        return result.stdout, result.stderr, result.returncode


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("niu", type=Path)
    niu = parser.parse_args().niu.resolve(strict=True)
    version = subprocess.check_output([BASH, "--version"], env={"LC_ALL": "C"})
    print("UNCALIBRATED", version.splitlines()[0].decode())
    print("candidate", niu)
    print("case verdict (stdout, stderr, status) — reference then candidate")
    matches = 0
    for case in CASES:
        reference, candidate = run(BASH, case), run(niu, case)
        same = reference == candidate
        print(case.name, "MATCH" if same else "DIFF", reference, candidate)
        matches += same
    print(f"{matches}/{len(CASES)} match")
    return int(matches != len(CASES))


if __name__ == "__main__":
    raise SystemExit(main())
