"""Linux PTY recorder. No shell/editor code is imported from the projects under test."""
import argparse
import errno
import fcntl
import hashlib
import json
import os
from pathlib import Path
import pty
import re
import select
import signal
import struct
import subprocess as sp
import tempfile
import termios
import time
import unicodedata
from concurrent.futures import ProcessPoolExecutor

HERE = Path(__file__).resolve().parent
BASH = Path("/bin/bash")
NIU = Path(os.environ.get("NIU", "target/debug/niu")).resolve()
ROWS = 40
PS = "@ "
ENV = dict(TERM="xterm-256color", LC_ALL="C.UTF-8", PATH="/usr/bin:/bin",
           INPUTRC="/dev/null", HISTFILE="/dev/null", PS1=PS, PS2=".. ")
QUIET = float(os.environ.get("QUIET", ".12"))


def string(buf):
    return buf.decode("utf-8", "surrogateescape")


def output(*args):
    return string(sp.check_output(args)).strip()


def versions():
    with tempfile.TemporaryDirectory() as tmp:
        module = Path(tmp) / "rl.so"
        sp.run(["cc", "-fPIC", "-shared", HERE / "readline-version.c", "-o", module],
               check=True)
        rl = output(BASH, "--noprofile", "--norc", "-c", 'enable -f "$1" rlprobe && rlprobe',
                    "probe", module)
    bash = output(BASH, "--version").splitlines()[0]
    return dict(reference=f"UNCALIBRATED {bash} / embedded Readline {rl}",
                niu=output(NIU, "--version"), term=ENV, rows=ROWS, quiet=QUIET,
                sha256={k: hashlib.file_digest(p.open("rb"), "sha256").hexdigest()
                        for k, p in [("niu", NIU), ("bash", BASH)]},
                strace=output("strace", "--version").splitlines()[0],
                system=output("uname", "-srm"), python=output("python3", "-V"))


def width(c):
    if unicodedata.combining(c):
        return 0
    return 2 if unicodedata.east_asian_width(c) in ("W", "F") else 1


class Screen:
    """Small VT subset for these transcripts. Cell coordinates are zero based."""
    def __init__(self, cols):
        self.cols = cols
        self.lines = [[" "] * cols for _ in range(ROWS)]
        self.x = self.y = 0
        self.saved = (0, 0)

    def feed(self, data):
        s = string(data)
        while s:
            c, s = s[0], s[1:]
            if c == "\033":
                if s.startswith(("7", "8")):
                    if s[0] == "7":
                        self.saved = self.x, self.y
                    else:
                        self.x, self.y = self.saved
                    s = s[1:]
                    continue
                m = re.match(r"\[([?;\d]*)([A-Za-z@~])", s)
                if not m:
                    raise ValueError(repr(s[:50]))
                args, op = m.groups()
                s = s[m.end():]
                if op in "mhlnt":
                    continue  # styles, mode toggles, DSR
                ns = [int(n or 0) for n in args.split(";")]
                v = ns[0] or 1
                if op in "Hf":
                    self.y, self.x = v - 1, ((ns + [1])[1] or 1) - 1
                elif op == "G":
                    self.x = v - 1
                elif op == "A":
                    self.y = max(0, self.y - v)
                elif op == "B":
                    self.y += v
                elif op == "C":
                    self.x = min(self.cols - 1, self.x + v)
                elif op == "D":
                    self.x = max(0, self.x - v)
                elif op in "JK" and ns[0] == 0:
                    self.lines[self.y][self.x:] = [" "] * (self.cols - self.x)
                    if op == "J":
                        for y in range(self.y+1, ROWS):
                            self.lines[y] = [" "] * self.cols
                else:
                    raise ValueError((args, op))
            elif c == "\r":
                self.x = 0
            elif c == "\n":
                self.y += 1
            elif c == "\b":
                self.x = max(0, self.x-1)
            elif c == "\a":
                pass
            elif c == "\t":
                self.x = min(self.cols-1, (self.x//8+1)*8)
            else:
                assert c >= " ", repr(c)
                w = width(c)
                if self.x+w > self.cols:
                    self.x, self.y = 0, self.y+1
                if not w:
                    idx = self.x-1
                    while idx and not self.lines[self.y][idx]:
                        idx -= 1
                    self.lines[self.y][idx] += c
                else:
                    self.lines[self.y][self.x:self.x+w] = [c] + [""]*(w-1)
                    self.x += w

    def snapshot(self, start, bells):
        cells = self.lines[self.y]
        line = "".join(cells[:self.x]) + "".join(cells[self.x:]).rstrip()
        if not line.startswith(PS):
            raise ValueError((line, self.y, self.x, self.lines[start:self.y+2]))
        rows = []
        for i in range(start, ROWS):
            text = "".join(self.lines[i]).rstrip()
            if i != self.y and text and not (i == start and text.startswith(PS.rstrip())):
                rows.append([i-self.y, text])
        return dict(line=line[len(PS):], cursor=self.x-len(PS), rows=rows, bells=bells)


def decode_hex(s):
    return bytes.fromhex(s.replace(r"\x", ""))


def terminal_writes(trace, stream):
    """Partition by target fd before the terminal's possible NL => CR NL conversion."""
    fds = {1: bytearray(), 2: bytearray()}
    total = bytearray()
    for ln in trace.read_text().splitlines():
        if "write" not in ln:
            continue
        m = re.fullmatch(r'\d+\s+write(v?)\((\d+)<([^>]*)>, (.*)\)\s+= (\d+)', ln)
        if not m:
            raise ValueError(ln[:120])
        vector, fd, path, args, count = m.groups()
        if not decode_hex(path).startswith((b"/dev/pts/", b"/dev/tty")):
            continue
        chunks = re.findall(r'"((?:\\x[0-9a-f]{2})*)"', args)
        data = b"".join(map(decode_hex, chunks))[:int(count)]
        assert len(data) == int(count) and int(fd) in fds
        fds[int(fd)].extend(data)
        total.extend(data)
    # Account for OPOST being switched on/off as the editor enters/leaves raw mode.
    assert re.fullmatch(b"\r?\n".join(map(re.escape, total.split(b"\n"))), stream), (
        repr(total)[:400], repr(stream)[:400])
    return dict(stdout=string(fds[1]), stderr=string(fds[2]))


def interactive(shell, env, cwd, case):
    home = cwd.parent
    trace = home / "writes"
    rc = home / "rc"
    rc.write_text("PS1='@ '\nPS2='.. '\n" + case["setup"] + "\n")
    cols = case["cols"]
    screen = Screen(cols)
    events, frames = [], []
    stream = bytearray()
    pid, master = pty.fork()
    if not pid:
        try:
            os.chdir(cwd)
            fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, cols, 0, 0))
            os.execve("/usr/bin/strace", ["strace", "-qq", "-f", "-xx", "-y", "-s",
                      "1048576", "-e", "trace=write,writev", "-o", str(trace),
                      str(shell), "--noprofile", "--rcfile", str(rc), "-i"], env)
        finally:
            os._exit(127)

    def step(phase, keys=b"", until=b"", final=False):
        if shell == NIU and not final:
            until = b"\x1b[?2026l"
        if keys:
            assert os.write(master, keys) == len(keys)
        offset = len(stream)
        replies = []
        end = time.monotonic() + 8
        next_query = offset
        while True:
            remaining = end-time.monotonic()
            if remaining <= 0:
                raise TimeoutError((phase, string(stream[-350:])))
            waiting = final or until not in stream[offset:] or (
                phase == "type" and len(stream) == offset)
            if not select.select([master], [], [], remaining if waiting else QUIET)[0]:
                if waiting:
                    continue
                break
            try:
                chunk = os.read(master, 65536)
            except OSError as ex:
                if ex.errno != errno.EIO:
                    raise
                chunk = b""
            if not chunk:
                if not final:
                    raise RuntimeError(string(stream))
                break
            stream.extend(chunk)
            while (dsr := stream.find(b"\x1b[6n", next_query)) != -1:
                # Replay through DSR, even if part of a larger read.
                view = Screen(cols)
                view.feed(stream[:dsr])
                answer = f"\x1b[{view.y+1};{min(cols, view.x+1)}R".encode()
                os.write(master, answer)
                next_query = dsr+4
                replies.append([next_query, string(answer)])
        data = stream[offset:]
        screen.feed(data)
        events.append(dict(phase=phase, keys=string(keys), start=offset, end=len(stream),
                           replies=replies))
        return data

    waited = False
    try:
        step("startup", until=PS.encode())
        start = screen.y
        if case["type"]:
            step("type", case["type"].encode())
        before = screen.snapshot(start, 0)
        assert before["line"] == case["type"], (case, before, string(stream))
        for i in range(case["tabs"]):
            tab = step(f"tab{i+1}", b"\t")
            frame = screen.snapshot(start, tab.count(7))
            frame["callback"] = (home / "calls").read_text() if (home / "calls").exists() else ""
            frames.append(frame)
        if frames[-1]["line"]:
            step("clear", b"\x15")
        assert screen.snapshot(start, 0)["line"] == "", string(stream[-350:])
        step("exit", b"exit\r", final=True)
        _, status = os.waitpid(pid, 0)
        waited = True
    finally:
        os.close(master)
        if not waited:
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            os.waitpid(pid, 0)
    return dict(**terminal_writes(trace, bytes(stream)), status=os.waitstatus_to_exitcode(status),
                pty=string(stream), events=events, frames=frames)


def run(shell, c):
    with tempfile.TemporaryDirectory(prefix="c56-") as tmp:
        root = Path(tmp)
        cwd = root / "work"
        cwd.mkdir()
        for name in c["files"]:
            path = cwd / name
            assert path.is_relative_to(cwd) and ".." not in path.parts
            if name.endswith("/"):
                path.mkdir(parents=True, exist_ok=True)
            else:
                path.parent.mkdir(parents=True, exist_ok=True)
                path.touch()
        env = dict(ENV, HOME=tmp, **c.get("env", {}))
        if "inputrc" in c:
            inputrc = root / "inputrc"
            inputrc.write_text(c["inputrc"] + "\n")
            env["INPUTRC"] = str(inputrc)
        if "script" in c:
            p = sp.run([shell, "--noprofile", "--norc", "-c", c["script"]], cwd=cwd, env=env,
                       stdin=sp.DEVNULL, capture_output=True, timeout=10)
            return dict(stdout=string(p.stdout), stderr=string(p.stderr), status=p.returncode)
        return interactive(shell, env, cwd, c)


def diff(a, b):
    fields = ["status"]
    if "frames" in a:
        differences = [f"tab{i}.{key}" for i, (x, y) in enumerate(zip(a["frames"], b["frames"],
                        strict=True), 1) for key in x if x[key] != y[key]]
    else:
        fields += ["stdout", "stderr"]
        differences = []
    return [k for k in fields if a[k] != b[k]] + differences


def pair(c):
    try:
        n, b = run(NIU, c), run(BASH, c)
        d = diff(n, b)
        return dict(case=c, niu=n, bash=b, differences=d,
                    verdict="DIVERGENCE" if d else "MATCH")
    except Exception as err:
        raise RuntimeError(c) from err


def record(cases, directory, jobs):
    directory.mkdir(parents=True, exist_ok=True)
    meta = versions()
    (directory / "environment.json").write_text(json.dumps(meta, indent=2) + "\n")
    assert len({c["id"] for c in cases}) == len(cases)
    with ProcessPoolExecutor(jobs) as pool, (directory / "runs.jsonl").open("w") as f:
        pending = [(c, pool.submit(pair, c)) for c in cases]
        failed = []
        for c, job in pending:
            try:
                r = job.result()
            except Exception:
                import traceback
                traceback.print_exc()
                failed.append(c["id"])
                continue
            r["reference"] = meta["reference"]
            print(json.dumps(r), file=f, flush=True)
            print(r["case"]["id"], r["verdict"], *r["differences"], flush=True)
    if failed:
        raise RuntimeError(f"Invalid sessions: {failed}")


if __name__ == "__main__":
    from cases import cases
    parser = argparse.ArgumentParser()
    parser.add_argument("directory", type=Path)
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--only", default=".")
    args = parser.parse_args()
    record([c for c in cases if re.search(args.only, c["id"])], args.directory, args.jobs)
