#!/usr/bin/env python3
"""Run each startup probe twice, preserving both byte streams and the status."""
import argparse
from pathlib import Path
import subprocess
import tempfile

BASH = "/usr/bin/bash"
HERE = Path(__file__).resolve().parent
NAME = r"""printf 'after %s %s <%s>\n' "$0" "$BASH_ARGV0" "${1-}" """
ENTRY = """printf 'entry %s %s\\n' "$0" "$BASH_ARGV0" """
FLAGS = """printf 'start %s <%s>\\n' "$-" "${{BASH_EXECUTION_STRING-unset}}"
{}
printf 'end %s <%s>\\n' "$-" "${{BASH_EXECUTION_STRING-unset}}"
"""
BODY = (HERE / "flags.sh").read_text().rstrip("\n")


def probes():
    # id, argv (excluding argv[0]), stdin, BASH_ENV file contents, extra env
    yield "D1", ["-s"], NAME, ENTRY + " >&2", {}
    yield "D2", ["-s", "--", "arg"], "source ./name.sh\n" + NAME, ENTRY, {}
    yield "D3", ["-s"], NAME, "source ./name.sh\n" + ENTRY, {}
    yield "D4", ["-s"], "BASH_ARGV0=seed source ./name.sh\n" + NAME, "", {}
    yield "D5", ["-s", "arg"], "BASH_ARGV0=seed . ./name.sh local\n" + NAME, "", {}
    yield "D6", ["-s"], NAME, "BASH_ARGV0=seed source ./name.sh\n" + ENTRY, {}
    yield "D7", ["-s"], "source ./name.sh\n" + NAME, "BASH_ARGV0=real", {}
    yield "D8", ["-s"], "BASH_ARGV0=seed :\n" + NAME + "\nexit 7", "", {}
    yield "D9", ["-s"], NAME, "unset BASH_ARGV0; BASH_ARGV0=seed\n" + ENTRY, {}
    yield "D10", ["-s"], NAME, "unset BASH_ARGV0", {"BASH_ARGV0": "import"}
    yield "D11", ["-c", NAME, "named"], "", "BASH_ARGV0=real", {}
    yield "D12", ["-s"], NAME, ENTRY, {"BASH_ARGV0": ""}
    yield "D13", ["-s"], NAME, "BASH_ARGV0=real", {"BASH_ARGV0": "import"}
    local = "f() { local BASH_ARGV0=seed; " + ENTRY + "; }\nf"
    yield "D14", ["-s"], "source ./name.sh\n" + NAME, local, {}
    yield "D15", ["-s"], "BASH_ARGV0=seed source ./missing\n" + NAME, ":", {}
    yield "D16", ["--", "name.sh", "arg"], "", ENTRY, {}
    yield "D17", ["--", "name.sh"], "", "unset BASH_ARGV0; BASH_ARGV0=seed\n" + ENTRY, {}
    yield "D18", ["name.sh"], "", "unset BASH_ARGV0; BASH_ARGV0=seed", {}
    yield "E1", ["-c", BODY], "", FLAGS.format("unset BASH_EXECUTION_STRING"), {}
    yield "E2", ["-c", BODY, "named"], "", FLAGS.format("BASH_EXECUTION_STRING=late"), {}
    yield "E3", ["-s"], BODY, FLAGS.format("BASH_EXECUTION_STRING=late"), {}
    yield "E4", ["flags.sh"], "", FLAGS.format("BASH_EXECUTION_STRING="), {}
    yield "E5", ["-sc", BODY, "named"], "", FLAGS.format("unset BASH_EXECUTION_STRING"), {
        "BASH_EXECUTION_STRING": "inherited"
    }
    yield "E6", [], BODY, FLAGS.format("BASH_EXECUTION_STRING=late"), {}
    yield "E7", ["-c", 'unset BASH_EXECUTION_STRING; ' + BODY], "", "", {}
    yield "E8", ["-c", ""], "", FLAGS.format("unset BASH_EXECUTION_STRING"), {}
    yield "E9", ["-s"], BODY, FLAGS.format("unset BASH_EXECUTION_STRING"), {
        "BASH_EXECUTION_STRING": "inherited"
    }
    # Check inherited names, real assignments, and the file-only rebind.
    yield "C1", ["-s"], "source ./name.sh\n" + NAME, ENTRY, {"BASH_ARGV0": "inherited"}
    yield "C2", ["-s"], "source ./set.sh\n" + NAME, "", {}
    yield "C3", ["-c", NAME, "named", "one"], "", ENTRY, {"BASH_ARGV0": "inherited"}
    yield "C4", ["name.sh"], "", "BASH_ARGV0=real\n" + ENTRY, {}


def run(shell, args, stdin, env, cwd):
    proc = subprocess.run(["engine", *args], executable=shell, cwd=cwd, env=env,
                          input=stdin.encode(), capture_output=True, timeout=10)
    return proc.stdout, proc.stderr, proc.returncode


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("niu", type=Path)
    args = parser.parse_args()
    version = subprocess.check_output([BASH, "--version"], env={"LC_ALL": "C"})
    print("UNCALIBRATED", version.splitlines()[0].decode())
    mismatches = []
    count = 0
    for key, argv, stdin, startup, extra in probes():
        count += 1
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            for fixture in ("name.sh", "flags.sh"):
                (root / fixture).write_bytes((HERE / fixture).read_bytes())
            (root / "set.sh").write_bytes(b"BASH_ARGV0=real\n")
            env = dict(PATH="/usr/bin:/bin", HOME=scratch, LC_ALL="C", **extra)
            if startup:
                (root / "startup").write_bytes((startup + "\n").encode())
                env["BASH_ENV"] = "./startup"
            ref = run(BASH, argv, stdin + "\n", env, root)
            niu = run(args.niu.resolve(), argv, stdin + "\n", env, root)
        print(key, "bash", ref)
        print(key, "niu ", niu)
        if niu != ref:
            mismatches.append(key)
    print(f"{count - len(mismatches)}/{count} identical. Differences: {' '.join(mismatches) or 'none'}")
    return bool(mismatches)


if __name__ == "__main__":
    raise SystemExit(main())
