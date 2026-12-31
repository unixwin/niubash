"""Replay two unassigned C86 observations against a locally built GNU Bash 5.3.20."""
import argparse
import errno
import fcntl
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import termios

BASE = dict(PATH="/usr/bin:/bin", LC_ALL="C", TERM="dumb", INPUTRC="/dev/null",
            HISTFILE="/dev/null", NIU_NO_UPDATE_CHECK="1", PS1="p> ", PS2="s> ")
LEVEL = 'echo $SHLVL'
BOOT = 'printf "init=%s\\n" "$SHLVL"\n'


def cases():
    for label, level in [("minus1", "-1"), ("minus2", "-2"), ("padded", " -3\t"),
                         ("zero", "0"), ("positive", "8"), ("malformed", "-1x"),
                         ("empty", ""), ("unset", None)]:
        yield f"level/{label}", ["-c", LEVEL], {} if level is None else {"SHLVL": level}, {}, ""
    env = {"SHLVL": "-1", "BASH_ENV": "./boot"}
    yield "level/command", ["-c", LEVEL], env, {"boot": BOOT}, ""
    yield "level/file", ["f"], env, {"boot": BOOT, "f": LEVEL + "\n"}, ""
    yield "level/stdin", ["-s"], env, {"boot": BOOT}, LEVEL + "\n"
    yield "level/change", ["-c", LEVEL], env, {"boot": BOOT + "SHLVL=7\n"}, ""
    yield "level/early", ["-c", "echo body"], env, {"boot": '[ "$SHLVL" = 0 ] && exit 18\n'}, ""
    yield "level/child", ["-c", "/usr/bin/printenv SHLVL; :"], env, {"boot": BOOT}, ""

    opts = ["--norc", "-i"]
    login = ["--noprofile", "--login", "-i"]
    for label, argv, body in [
        ("exit", opts, "exit"), ("logout", login, "exit"),
        ("status", opts, "exit 17\n"), ("login-status", login, "exit 19\n"),
        ("diagnostic", opts, "printf 'sentinel\\n' >&2; exit 5\n"),
        ("function", opts, "bye() { exit 7; }; bye\n"),
        ("trap", opts, "trap 'echo trap' EXIT; exit 6\n"),
        ("exit-in-trap", opts, "trap 'exit 5' EXIT; exit 6\n"),
        ("private-state", opts, 'echo "${__RUBASH_INTERACTIVE_FLAG_OFF-unset}"\n'),
        ("bad-status", opts, "exit bad\n"),
        ("too-many", opts, "exit 2 3\necho ok\n"),
        ("redirect", opts, "echo ok; exit 6 2>/dev/null\n"),
        ("missing-command", opts, "nosuchcommand\n"),
        ("flags", opts, 'echo "$-"\n'),
        ("implicit", opts, "false\n"), ("plain", [], "exit 17\n"),
        ("option", ["-u"], "exit 23\n"),
    ]:
        yield f"reader/{label}", argv + ["f"], {}, {"f": body}, ""
    for label, argv in [("command", opts), ("login-command", login)]:
        yield f"reader/{label}", argv + ["-c", "exit 13"], {}, {}, ""
    rc = ["--rcfile", "./rc", "-i", "f"]
    yield "reader/rc-exit", rc, {}, {"rc": "exit 9\n", "f": "echo body\n"}, ""
    yield "reader/rc-body", rc, {}, {"rc": "echo init\n", "f": "echo body; exit 3\n"}, ""
    yield "reader/flag", opts + ["f"], {}, {"f": 'case $- in *i*) echo interactive;; esac\nexit 2\n'}, ""


def edges():
    # Separate probes of adjacent behavior outside the two proposed changes.
    yield "limit/high", ["-c", LEVEL], {"SHLVL": "999"}, {}, ""
    yield "limit/syntax", ["--norc", "-i", "f"], {}, {"f": "foo )\n"}, ""


def claim_tty():
    os.setsid()
    fcntl.ioctl(0, termios.TIOCSCTTY, 0)


def tty_run(cmd):
    # Same 24x100 two-PTY layout as C86. The fixed probes print only a few
    # bytes, so we can drain after exit without a reader thread.
    masters, slaves = zip(os.openpty(), os.openpty())
    try:
        try:
            for slave in slaves:
                attrs = termios.tcgetattr(slave)
                attrs[1] &= ~termios.OPOST
                attrs[3] &= ~(termios.ECHO | termios.ECHONL)
                termios.tcsetattr(slave, termios.TCSANOW, attrs)
                termios.tcsetwinsize(slave, (24, 100))
            proc = subprocess.run(**cmd, stdin=slaves[1], stderr=slaves[1], stdout=slaves[0],
                                  preexec_fn=claim_tty, timeout=10)
        finally:
            for fd in slaves:
                os.close(fd)
        return drain(masters[0]), drain(masters[1]), proc.returncode
    finally:
        for fd in masters:
            os.close(fd)


def drain(fd):
    os.set_blocking(fd, False)
    data = bytearray()
    try:
        while chunk := os.read(fd, 4096):
            data.extend(chunk)
    except OSError as exc:
        if exc.errno != errno.EIO:  # Linux terminal hangup
            raise
    return bytes(data)


def run(exe, args, env, files, stdin):
    with tempfile.TemporaryDirectory() as home:
        for path, content in files.items():
            (Path(home) / path).write_bytes(content.encode("ascii"))
        cmd = dict(args=["niu", *args], executable=exe, cwd=home,
                   env=dict(BASE, HOME=home, USERPROFILE=home, **env))
        if "-i" in args:
            out, err, status = tty_run(cmd)
        else:
            p = subprocess.run(**cmd, input=stdin.encode("ascii"), capture_output=True, timeout=10)
            out, err, status = p.stdout, p.stderr, p.returncode
        if status < 0:
            raise RuntimeError(f"{exe} killed by signal {-status}")
        return [out.decode("ascii"), err.decode("ascii"), status]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bash", type=Path)
    parser.add_argument("niu", type=Path)
    parser.add_argument("--edges", action="store_true", help="check only adjacent limitations")
    args = parser.parse_args()
    reference, candidate = args.bash.resolve(), args.niu.resolve()
    version = subprocess.check_output([reference, "--version"]).splitlines()[0].decode()
    if not version.startswith("GNU bash, version 5.3.20("):
        parser.error(f"need a 5.3.20 reference, got {version}")
    print(json.dumps({"reference": version, "candidate": subprocess.check_output(
        [candidate, "--version"]).decode().splitlines()[:2], "base_env": BASE}))
    different = []
    for name, argv, env, files, stdin in (edges() if args.edges else cases()):
        ref, actual = [run(exe, argv, env, files, stdin) for exe in (reference, candidate)]
        print(json.dumps(dict(id=name, argv=["niu", *argv], env=env, files=files, stdin=stdin,
                              bash=ref, niu=actual, match=ref == actual)))
        if ref != actual:
            different.append(name)
    print("Differences:", len(different), *different, file=sys.stderr)
    return int(bool(different))


if __name__ == "__main__":
    sys.exit(main())
