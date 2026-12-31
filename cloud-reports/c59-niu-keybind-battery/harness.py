"""C59 Linux differential harness. Python stdlib, strace and the two shells."""
import errno
import hashlib
import os
from pathlib import Path
import pty
import re
import select
import signal
import subprocess
import tempfile
import termios
from time import monotonic_ns

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
NIU = ROOT / "target/debug/niu"
BASH = Path("/bin/bash")
STRACE = "/usr/bin/strace"
RC = """PS1='P9> '
PS2='C9> '
q() { printf '<%s>\\n' "$*"; }
"""
ENV = dict(PATH="/usr/bin:/bin", TERM="xterm", LC_ALL="C.UTF-8", USER="tester",
           NIU_NO_UPDATE_CHECK="1", NIU_LANG="en", NIU_DISABLE_DEFAULT_PLUGINS="1")
ON, OFF = b"\x1b[?2004h", b"\x1b[?2004l"
DSR, CPR = b"\x1b[6n", b"\x1b[10;1R"


def unpack(data):
    """Latin-1 is a 1:1 byte mapping, including for UTF-8 and ANSI controls."""
    return data.decode("latin1")


def digest(path):
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def channels(trace):
    """Use the PTY writes only. Exclude internal pipeline fds. Count by return value."""
    out = {1: bytearray(), 2: bytearray()}
    combined = bytearray()
    pending = {}
    writes = []
    def unhex(text):
        return bytes.fromhex("".join(re.findall(r"\\x([a-f0-9]{2})", text)))

    for line in trace.read_text().splitlines():
        tid, call = line.split(None, 1)
        if call.endswith("<unfinished ...>"):
            pending[tid] = call.split("<unfinished")[0]
            continue
        if " resumed>" in call:
            call = pending.pop(tid) + call.split(" resumed>", 1)[1]
        m = re.match(r"writev?\(([12])<([^>]+)>, ", call)
        if not m or not unhex(m[2]).startswith(b"/dev/pts/"):
            continue
        size = int(call.rsplit(" = ", 1)[1].split()[0])
        if size <= 0:
            continue
        payload = unhex(call[m.end():])
        assert len(payload) >= size, call
        out[int(m[1])].extend(payload[:size])
        combined.extend(payload[:size])
        writes.append([int(m[1]), size])
    assert not pending
    return bytes(out[1]), bytes(out[2]), bytes(combined), writes


def check_wire(writes, wire):
    # TTY postprocessing can insert CR before LF outside raw mode.
    i = 0
    for byte in writes:
        if byte == 10 and wire[i:i+2] == b"\r\n":
            i += 1
        if wire[i:i+1] != bytes([byte]):
            raise ValueError(f"unaccounted terminal data at {i}: {wire[i:i+60]!r}")
        i += 1
    if i != len(wire):
        raise ValueError(f"unexpected tail {wire[i:i+60]!r}")


def interactive(shell, home, env, case):
    rc = home / "rc"
    rc.write_text(RC + "".join(x + "\n" for x in case["setup"]))
    trace = home / "writes"
    args = [STRACE, "--seccomp-bpf", "-qq", "-f", "-y", "-xx", "-s", "1048576", "-e", "trace=write,writev",
            "-o", str(trace), str(shell), "--noprofile", "--rcfile", str(rc), "-i"]
    pid, fd = pty.fork()
    if not pid:
        os.chdir(home)
        termios.tcsetwinsize(0, (40, 120))
        os.execve(STRACE, args, env)

    origin = monotonic_ns()
    wire = bytearray()
    events = []
    eof = False
    answered = 0

    def send(data, kind):
        events.append([round((monotonic_ns() - origin) / 1e6, 3), len(wire), kind, unpack(data)])
        if os.write(fd, data) != len(data):
            raise IOError("short PTY input write")

    def pump(ms, start=None):
        nonlocal eof, answered
        deadline = monotonic_ns() + int(ms * 1e6)
        while not eof:
            if start is not None:
                # A fresh turn requires paste re-enable, not a mid-line repaint.
                pos = wire.rfind(ON, start)
                if pos >= 0 and b"P9> " in wire[pos:] and (
                        shell == BASH or b"\x1b[?2026l" in wire[pos:]):
                    return
            left = (deadline - monotonic_ns()) / 1e9
            if left <= 0 or not select.select([fd], [], [], left)[0]:
                break
            try:
                chunk = os.read(fd, 65536)
            except OSError as e:
                if e.errno != errno.EIO:
                    raise
                chunk = b""
            if not chunk:
                eof = True
                break
            wire.extend(chunk)
            while wire.count(DSR) > answered:
                send(CPR, "CPR")
                answered += 1
        if start is not None:
            raise TimeoutError(f"{case['id']} {shell.name}, prompt missing: {wire[-400:]!r}")

    retries = []
    replies = []
    try:
        pump(5000, 0)
        for number, line in enumerate(case["turns"], 1):
            if "read" in case:
                start = len(wire)
                send(case["read"].encode("ascii") + b"\r", "read")
                pump(350)
                if b"I9> " not in wire[start:].partition(OFF)[2]:
                    raise TimeoutError("read did not prompt")
            for keys, delay_ms in line:
                send(keys.encode("latin1"), "keys")
                pump(delay_ms)
            before = len(wire)
            send(b"\r", "accept")
            try:
                pump(1800, before)
            except TimeoutError:
                # Search can consume CR to leave the minibuffer without executing.
                if eof or ON in wire[before:]:
                    raise
                retries.append(number)
                send(b"\r", "retry")
                pump(3000, before)
            replies.append(response(wire[before:], shell, "read" in case))
        send(b"exit\r", "exit")
        pump(4000)
        if not eof:
            raise TimeoutError(f"{case['id']} {shell.name}, exit: {wire[-400:]!r}")
    finally:
        if not eof:
            # Only our own foreground job on this newly allocated terminal.
            fg = os.tcgetpgrp(fd)
            if fg > 0 and fg != os.getpgrp():
                os.killpg(fg, signal.SIGKILL)
        os.close(fd)
        status = os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1])

    stdout, stderr, all_writes, writes = channels(trace)
    check_wire(all_writes, wire)
    history = Path(env["HISTFILE"]).read_bytes()
    return dict(stdout=unpack(stdout), stderr=unpack(stderr), status=status,
                pty=unpack(wire), writes=writes, input=events, history=unpack(history),
                replies=replies, retries=retries)


def response(window, shell, reading):
    if reading:
        # read -e can paint its own editor without a second paste enable/disable.
        result = re.search(rb"(<[^\n]*>\r\n)" + re.escape(ON), window)
        assert result, window
        return unpack(result[1])
    # Use the command phase after accept. Widgets can also toggle paste during edits.
    _, sep, phase = bytes(window).rpartition(OFF)
    assert sep
    reply, sep, _ = phase.partition(ON)
    assert sep
    return unpack(reply.removeprefix(b"\r") if shell == BASH else reply)


def run_one(shell, case):
    with tempfile.TemporaryDirectory(prefix="c59-") as tmp:
        home = Path(tmp)
        keys = home / "keys"
        keys.write_text(case.get("inputrc", ""))
        env = dict(ENV, HOME=tmp, HISTFILE=str(home / "hist"), INPUTRC=str(keys))
        if "script" in case:
            p = subprocess.run([shell, "--noprofile", "--norc", "-c", case["script"], "probe"],
                               cwd=home, env=env, stdin=subprocess.DEVNULL,
                               capture_output=True, timeout=5)
            return dict(stdout=unpack(p.stdout), stderr=unpack(p.stderr), status=p.returncode)
        return interactive(shell, home, env, case)


def observe(result):
    if "pty" in result:
        return {k: result[k] for k in ("history", "replies", "retries", "status")}
    return result


def run_pair(case, reference):
    niu = run_one(NIU, case)
    gnu = run_one(BASH, case)
    delta = [k for k in observe(gnu) if niu[k] != gnu[k]]
    return dict(case=case, reference=reference, niu=niu, gnu=gnu, differences=delta,
                verdict="DIVERGENCE" if delta else "MATCH")
