"""Run trusted C86 scripts on Linux. No output stripping, decoding or status mapping."""
import argparse
from collections import Counter
import errno
import fcntl
import hashlib
import json
from multiprocessing import Pool
import os
from pathlib import Path
import selectors
import shutil
import subprocess
import tempfile
import termios
import time

from generate import CODE, HERE, SEEDS, corpus

NIU = HERE.parents[1] / "target/debug/niu"
BASH = Path("/usr/bin/bash")
REFERENCE = "UNCALIBRATED " + subprocess.check_output([BASH, "--version"]).splitlines()[0].decode()
BASE = dict(PATH="/usr/bin:/bin", LC_ALL="C", TERM="dumb", PS1="p> ", PS2="s> ",
            INPUTRC="/dev/null", HISTFILE="/dev/null", NIU_NO_UPDATE_CHECK="1")
CHANNELS = ["stdout", "stderr", "status"]
TIMEOUT = 6


def terminal():
    master, slave = os.openpty()
    attr = termios.tcgetattr(slave)
    attr[1] &= ~termios.OPOST
    attr[3] &= ~(termios.ECHO | termios.ECHONL)
    termios.tcsetattr(slave, termios.TCSANOW, attr)
    termios.tcsetwinsize(slave, (24, 100))
    return master, slave


def acquire_terminal():
    os.setsid()
    fcntl.ioctl(0, termios.TIOCSCTTY, 0)


def interactive(kwargs, data):
    # Keep fd 0 and 2 on the controlling terminal, and fd 1 on a second tty.
    # Queue canonical input before exec with echo off, so it can't leak into fd 2.
    err, control = terminal()
    out, output = terminal()
    fds = {err, control, out, output}
    streams = {out: bytearray(), err: bytearray()}
    try:
        if data is not None:
            assert not data or data.endswith(b"\n")
            n = os.write(err, data + b"\x04")
            assert n == len(data) + 1
        with subprocess.Popen(**kwargs, stdin=control, stdout=output, stderr=control,
                              preexec_fn=acquire_terminal) as proc, selectors.DefaultSelector() as sel:
            try:
                for fd in (control, output):
                    os.close(fd)
                    fds.remove(fd)
                for fd in streams:
                    sel.register(fd, selectors.EVENT_READ)
                deadline = time.monotonic() + TIMEOUT
                while sel.get_map():
                    ready = sel.select(max(0, deadline - time.monotonic()))
                    if not ready:
                        raise TimeoutError(f"terminal stalled: {streams!r}")
                    for key, _ in ready:
                        try:
                            block = os.read(key.fd, 65536)
                        except OSError as e:
                            if e.errno != errno.EIO:  # Linux pty EOF
                                raise
                            block = b""
                        if block:
                            streams[key.fd].extend(block)
                        else:
                            sel.unregister(key.fd)
                status = proc.wait(timeout=TIMEOUT)
                return bytes(streams[out]), bytes(streams[err]), status
            finally:
                if proc.poll() is None:
                    proc.kill()
    finally:
        for fd in fds:
            os.close(fd)


def execute(case, root, exe):
    source = case["script"]
    for name, value in case["files"].items():
        (root / name).write_bytes(value.encode())
    if case["file"]:
        (root / case["file"]).write_bytes(source.encode())
    argv = [source if a == CODE else a for a in case["argv"]]
    env = dict(BASE, HOME=str(root), USERPROFILE=str(root), **case["env"])
    kwargs = dict(args=argv, executable=exe, cwd=root, env=env)
    data = source.encode() if case["route"] in ("stdin", "pty-input") else None
    if case["route"].startswith("pty-"):
        return interactive(kwargs, data)
    result = subprocess.run(**kwargs, input=data or b"", capture_output=True, timeout=TIMEOUT)
    return result.stdout, result.stderr, result.returncode


def pair(case):
    # Recreate the same absolute working path before the second run.
    with tempfile.TemporaryDirectory(prefix="c86-") as parent:
        def once(exe):
            root = Path(parent) / "home"
            root.mkdir()
            try:
                return execute(case, root, exe)
            finally:
                shutil.rmtree(root)
        try:
            return once(NIU), once(BASH)
        except Exception as e:
            raise RuntimeError(f"seed {case['seed']}, {case['script']!r}") from e


def differences(outputs):
    a, b = outputs
    return [k for k, x, y in zip(CHANNELS, a, b) if x != y]


def record(case, outputs):
    # Latin-1 maps each byte to the same-numbered code point, including NUL.
    def pack(result):
        out, err, status = result
        return dict(stdout=out.decode("latin-1"), stderr=err.decode("latin-1"), status=status)
    diff = differences(outputs)
    return dict(seed=case["seed"], reference=REFERENCE,
                verdict="DIVERGENCE" if diff else "MATCH", different=diff,
                niu=pack(outputs[0]), bash=pack(outputs[1]))


def run(case):
    return record(case, pair(case))


def cases():
    data = (HERE / "corpus.jsonl").read_bytes()
    if data != corpus().encode():
        raise ValueError("corpus does not reproduce from seeds")
    return [json.loads(row) for row in data.splitlines()]


def filehash(path):
    with path.open("rb") as src:
        return hashlib.file_digest(src, "sha256").hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seed", type=int, metavar="SEED")
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--check", action="store_true", help="compare to saved records")
    args = parser.parse_args()
    all_cases = cases()
    if args.seed is not None:
        if args.seed not in SEEDS:
            parser.error("unknown seed")
        case = all_cases[args.seed - SEEDS.start]
        print(json.dumps(case, indent=2))
        print(json.dumps(run(case), indent=2))
        return
    print(REFERENCE, flush=True)
    with Pool(args.jobs) as pool:
        rows = pool.map(run, all_cases, chunksize=8)
    data = "".join(json.dumps(row) + "\n" for row in rows).encode()
    dest = HERE / "results.jsonl"
    if args.check:
        if dest.read_bytes() != data:
            old = [json.loads(line) for line in dest.read_bytes().splitlines()]
            raise ValueError([r["seed"] for r, o in zip(rows, old, strict=True) if r != o])
        print("All records reproduced byte-for-byte")
    else:
        dest.write_bytes(data)
        meta = dict(reference=REFERENCE, niu=subprocess.check_output([NIU, "--version"]).decode(),
                    niu_sha256=filehash(NIU), bash_sha256=filehash(BASH),
                    corpus_sha256=filehash(HERE / "corpus.jsonl"), results_sha256=filehash(dest))
        (HERE / "run.json").write_text(json.dumps(meta, indent=2) + "\n")
    print(Counter(r["verdict"] for r in rows))


if __name__ == "__main__":
    main()
