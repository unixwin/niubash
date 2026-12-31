#!/usr/bin/env python3
"""Probe a built niu on Linux. Outputs are binary, including diagnostics and LF."""
import argparse
import json
import os
import pty
import select
import subprocess
import tempfile
import termios
import time
from pathlib import Path

# Each entry starts a new niu. The child niu comes from the same build.
CASES = [
    ("P1", r"""\builtin printf 'a\n' | { read -r v && printf '<%s>\n' "$v"; }""", b"<a>\n"),
    ("P2", r"""printf 'b\n' | \builtin read -r v""", b""),
    ("P3", r"""printf 'c\n' | \command read -r v""", b""),
    ("P4", r"""pr\intf 'd\n' | { read -r v && printf '<%s>\n' "$v"; }""", b"<d>\n"),
    ("P5", r"""consume() { read -r v && echo "function=$v"; }; echo one | con\sume""",
     b"function=one\n"),
    ("P6", r"""echo two | \niu -c 'read -r v && echo "external=$v"'""", b"external=two\n"),
    ("P7", r"""echo three | \command n\iu -c 'read -r v && echo "command=$v"'""",
     b"command=three\n"),
    ("P8", r"""x=$(\builtin echo pipe | cat); printf '[%s]\n' "$x" """, b"[pipe]\n"),
    ("P9", r"""\builtin printf 'a\n' | cat
echo b | \builtin read -r v; echo "rc=$?"
echo c | \cat""", b"a\nrc=0\nc\n"),
    ("N1", r"""set -o pipefail; \false | true""", b"", b"", 1),
    ("N2", r"""take() { read -r v && echo "$v"; }; echo pipe | \take <<< file""", b"file\n"),
    ("N3", r"""x='ec\ho'; printf 'input\n' | "$x" bad""", b"", b"", 127),
    ("N4", r"""\e$(printf x >>hits; printf c)ho once | cat; cat hits""", b"once\nx"),
    ("N5", r"""IFS= read -rsn3 a && IFS= read -rsn1 b && printf '<%s><%s>' "$a" "$b" """,
     b"<\x1b[A><Z>", b"\x1b[AZ"),
    ("N6", r"""IFS= read -rsn2 a; r=$?; printf '<%s>:%s' "$a" "$r" """, b"<[>:1", b"["),
]
READ = "IFS= read -rsn1 -t 4 a && printf '<%s>' \"$a\""
ARROW = READ + " && IFS= read -rsn2 -t 4 b && printf '<%s>' \"$b\""
PAIR = READ + " && IFS= read -rsn1 -t 4 b && printf '<%s>' \"$b\""
MENU = ARROW + " && IFS= read -rsn1 -t 4 c && printf '<%s>' \"$c\""
CASES.extend([
    ("K1", ARROW, b"<\x1b><[B>", b"\x1b[B"),
    ("K2", READ, b"<\x1b>", b"\x1b"),
    ("K3", READ, b"<j>", b"j"),
    ("K4", ARROW, b"<\x1b><[B>", b"\x1b[B"),
    ("K5", PAIR, b"<\x1b><j>", b"\x1bj"),
    ("K6", MENU, b"<\x1b><[B><j>", b"\x1b[Bj"),
])


def terminal(command, env, data, split):
    # Only stdin is a PTY. Keep stdout and stderr separate and untranslated.
    master, slave = pty.openpty()
    original = termios.tcgetattr(slave)
    try:
        with subprocess.Popen(command, stdin=slave, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, env=env) as proc:
            try:
                deadline = time.monotonic() + 5
                while termios.tcgetattr(slave)[3] & (termios.ICANON | termios.ECHO):
                    if proc.poll() is not None or time.monotonic() > deadline:
                        raise RuntimeError("read did not enter silent noncanonical mode")
                    time.sleep(0.005)
                if split:
                    os.write(master, data[:1])
                    # Require observable output from ESC alone before sending j.
                    if not select.select([proc.stdout], [], [], 3)[0]:
                        raise RuntimeError("no response to bare ESC")
                    first = os.read(proc.stdout.fileno(), 3)
                    time.sleep(0.4)
                    os.write(master, data[1:])
                else:
                    os.write(master, data)
                    first = b""
                out, err = proc.communicate(timeout=10)
                return proc.returncode, first + out, err, termios.tcgetattr(slave) == original
            finally:
                if proc.poll() is None:
                    proc.kill()
    finally:
        os.close(master)
        os.close(slave)


def run(binary, name, command, want, data=b"", status=0):
    env = dict(HOME=os.getcwd(), PATH=f"{binary.parent}:/usr/bin:/bin", LC_ALL="C", TERM="xterm")
    argv = [str(binary), "-c", command]
    use_pty = name in ("K4", "K5", "K6")
    if use_pty:
        rc, out, err, restored = terminal(argv, env, data, name == "K5")
    else:
        result = subprocess.run(argv, env=env, input=data, capture_output=True, timeout=12)
        rc, out, err, restored = result.returncode, result.stdout, result.stderr, None
    diagnostic_ok = err == (b"niu: line 1: ec\\ho: command not found\n" if name == "N3" else b"")
    ok = rc == status and out == want and diagnostic_ok and restored is not False
    return dict(id=name, command=command, stdin="pty" if use_pty else "pipe",
                input_hex=data.hex(), rc=rc, stdout_hex=out.hex(), stderr_hex=err.hex(),
                termios_restored=restored, passed=ok)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    work = Path.cwd()
    rows = []
    for case in CASES:
        with tempfile.TemporaryDirectory() as home:
            try:
                os.chdir(home)
                rows.append(run(binary, *case))
            finally:
                os.chdir(work)
    print(json.dumps(rows, indent=2))
    return int(not all(row["passed"] for row in rows))


if __name__ == "__main__":
    raise SystemExit(main())
