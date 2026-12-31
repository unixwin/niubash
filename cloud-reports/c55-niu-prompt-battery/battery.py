"""Linux differential recorder. No PTY library beyond the Python standard library."""
import argparse
import errno
import hashlib
import json
import os
from pathlib import Path
import pty
import pwd
import re
import select
import signal
import subprocess
import tempfile
import termios
import time

from terminal import Screen

HERE = Path(__file__).resolve().parent
BASH = Path("/bin/bash")
MARK = b"\x1b[2J\x1b[H"
ROWS = 24
END = "exit 0\r"
STRACE = "/usr/bin/strace"
BASE_ENV = dict(PATH="/usr/bin:/bin", TERM="xterm-256color", LC_ALL="C.UTF-8",
                TZ="UTC0", HISTFILE="/dev/null", NIU_NO_UPDATE_CHECK="1")
INPUTRC = "set enable-bracketed-paste off\nset editing-mode emacs\n"


def read_jsonl(path):
    return [json.loads(line) for line in path.read_text().splitlines()]


def string(b):
    return b.decode("utf-8", "surrogateescape")


def binary(s):
    return s.encode("utf-8", "surrogateescape")


def reference():
    version = subprocess.check_output([BASH, "--version"], env=BASE_ENV, text=True).splitlines()[0]
    # Query the running bash executable, independently of the installed libreadline.so.
    with tempfile.TemporaryDirectory() as directory:
        probe = Path(directory) / "version.so"
        source = """
        #include <stdio.h>
        extern int rl_readline_version;
        extern const char *rl_library_version;
        __attribute__((constructor)) static void report(void) {
            printf("GNU Readline rl_readline_version=%#06x, rl_library_version=%s",
                   rl_readline_version, rl_library_version);
        }
        """
        subprocess.run(["cc", "-fPIC", "-shared", "-x", "c", "-", "-o", probe],
                       text=True, input=source, check=True)
        # The version probe is never loaded into a test process.
        rl = subprocess.check_output([BASH, "--norc", "--noprofile", "-c", ":"],
                                     env=dict(BASE_ENV, LD_PRELOAD=str(probe)), text=True)
    return "UNCALIBRATED " + version + " / " + rl


def unpack_hex(s):
    return bytes.fromhex(s.replace("\\x", ""))


def tty_writes(trace, device, pty_bytes):
    """Split writes to the slave by syscall fd. Include child processes, exclude pipes/files."""
    streams = {1: bytearray(), 2: bytearray()}
    pending = {}
    pos = 0
    for line in trace.read_text().splitlines():
        pid, call = line.split(maxsplit=1)
        if "<unfinished ...>" in call:
            pending[pid] = call.split("<unfinished ...>")[0]
            continue
        if call.startswith("<... "):
            call = pending.pop(pid) + call.split(" resumed>", 1)[1]
        if not call.startswith(("write(", "writev(")):
            continue
        fd = re.match(r"writev?\((\d+)<([^>]+)>", call)
        if not fd or unpack_hex(fd[2]) != device:
            continue
        count = int(call.rsplit(" = ", 1)[1].split()[0])
        if count <= 0:
            raise ValueError(call)
        data = b"".join(unpack_hex(v) for v in re.findall(r'"([^"]*)"', call))
        if len(data) < count:
            raise ValueError("truncated write: " + call[:100])
        data = data[:count]
        streams.setdefault(int(fd[1]), bytearray()).extend(data)
        # Depending on terminal mode, ONLCR may add a CR before each LF.
        # Require that the writes account for the complete master transcript.
        wire = data if pty_bytes.startswith(data, pos) else data.replace(b"\n", b"\r\n")
        if not pty_bytes.startswith(wire, pos):
            raise ValueError(("unaccounted PTY output", pos, pty_bytes[pos:pos+60], data[:60]))
        pos += len(wire)
    assert pos == len(pty_bytes)
    assert not pending
    return {("stdout" if fd == 1 else "stderr" if fd == 2 else f"fd{fd}"): string(data)
            for fd, data in streams.items()}


def send(master, data):
    assert os.write(master, data) == len(data)


def transact(master, spec, niu):
    editing = spec["mode"] == "edit"
    screen = Screen(spec["cols"], ROWS) if editing else None
    output = bytearray()
    events = []
    for key in ["", *spec["keys"], END]:
        start = len(output)
        event = dict(input=key, start=start, replies=[])
        if key:
            send(master, binary(key))
        deadline = time.monotonic() + 6
        last = time.monotonic()
        while True:
            now = time.monotonic()
            if now > deadline:
                raise TimeoutError((spec["id"], key, output[-250:]))
            # Wait through the welcome message and any terminal position request.
            ready = MARK in output
            if editing and niu:
                # The editor emits DECRST 2026 after painting. A fresh prompt also
                # enables bracketed paste and issues DSR before that repaint.
                frame = output[start:]
                painted = frame.rfind(b"\x1b[?2026l")
                closing = frame.rfind(b"\x1b[?2004l")
                query = frame.rfind(b"\x1b[6n")
                ready = ready and painted > max(closing, query)
                if not key or closing >= 0:
                    ready = ready and query > closing
            if editing and not niu and key != END:
                # In particular, do not feed exit into the cooked line discipline
                # while a pipeline is still running and Readline has not resumed.
                ready = ready and not (termios.tcgetattr(master)[3] & termios.ICANON)
                if key:
                    ready = ready and len(output) > start
            # Empty prompts really can be silent. Give them a longer grace
            # period so a slow command cannot shift output to the next frame.
            quiet = 0.12
            if not editing and (len(output) == start or output.endswith(MARK)):
                quiet = 0.65
            if key != END and ready and now - last >= quiet:
                break
            if not select.select([master], [], [], 0.01)[0]:
                continue
            try:
                part = os.read(master, 65536)
            except OSError as exc:
                if exc.errno != errno.EIO:
                    raise
                part = b""
            if not part:
                if key != END:
                    raise RuntimeError(("premature exit", spec, output[-250:]))
                break
            last = time.monotonic()
            output.extend(part)
            if screen:
                for reply in screen.feed(part):
                    send(master, reply)
                    event["replies"].append([len(output), string(reply)])
        event["end"] = len(output)
        if screen:
            assert not screen.tail and not screen.decoder.getstate()[0]
            event["screen"] = screen.snapshot()
        events.append(event)
    return dict(pty=string(output), events=events)


def interactive(shell, home, env, spec):
    rc = home / ".niubashrc"
    rc.write_text(spec["rc"] + "\nprintf '\\033[2J\\033[H'\n")
    (home / ".inputrc").write_text(INPUTRC)
    trace = home / "writes"
    args = [STRACE, "-qq", "-f", "--seccomp-bpf", "-y", "-xx", "-s", "65535",
            "-e", "trace=write,writev", "-o", str(trace), str(shell),
            "--noprofile", "--rcfile", str(rc)]
    if spec["mode"] == "plain":
        args.append("--noediting")
    args.append("-i")
    master, slave = pty.openpty()
    device = os.ttyname(slave).encode()
    termios.tcsetwinsize(slave, (ROWS, spec["cols"]))
    if spec["mode"] == "plain":
        attr = termios.tcgetattr(slave)
        attr[3] &= ~(termios.ECHO | termios.ECHONL)
        termios.tcsetattr(slave, termios.TCSANOW, attr)
    pid = os.fork()
    if pid == 0:
        try:
            os.close(master)
            os.login_tty(slave)
            os.chdir(home)
            os.execve(STRACE, args, env)
        finally:
            os._exit(127)
    os.close(slave)
    try:
        result = transact(master, spec, shell != BASH)
    except BaseException:
        try:
            os.killpg(pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        raise
    finally:
        os.close(master)
        status = os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1])
    result.update(tty_writes(trace, device, binary(result["pty"])))
    assert string(MARK) in result["stdout"]
    result["status"] = status
    return result


def observe(shell, home, spec):
    home.mkdir()
    (home / "alpha/beta/two words").mkdir(parents=True)
    (home / "alias").symlink_to("alpha/beta")
    user = pwd.getpwuid(os.getuid()).pw_name
    env = dict(BASE_ENV, HOME=str(home), INPUTRC=str(home / ".inputrc"), USER=user, LOGNAME=user)
    env.update(spec.get("env", {}))
    if spec["mode"] in ("plain", "edit"):
        return interactive(shell, home, env, spec)
    args = [shell, "--noprofile", "--norc"]
    if spec["mode"] == "command":
        args.extend(["-c", spec["source"]])
        stdin = b""
    else:
        assert spec["mode"] == "stdin"
        args.append("-s")
        stdin = binary(spec["source"] + "\n")
    r = subprocess.run(args, cwd=home, env=env, input=stdin, capture_output=True, timeout=6)
    return dict(stdout=string(r.stdout), stderr=string(r.stderr), status=r.returncode)


def measure(spec, result):
    """The case's tested observable. Every mode also checks process status."""
    if spec["mode"] in ("command", "stdin"):
        return result
    if spec.get("routing"):
        assert spec["mode"] == "plain" and not spec["keys"]
        return dict(status=result["status"],
                    stdout=result["stdout"].split(string(MARK), 1)[1],
                    stderr=result["stderr"].removesuffix("exit\n"))
    if spec["mode"] == "edit":
        frames = [event["screen"] for event in result["events"][:-1]]
    else:
        stream = binary(result["pty"])
        frames = [string(stream[e["start"]:e["end"]]) for e in result["events"][:-1]]
        frames[0] = frames[0].split(string(MARK), 1)[1]
    return dict(status=result["status"], frames=frames)


def compare(spec, niu, bash):
    n, b = measure(spec, niu), measure(spec, bash)
    return dict(verdict="MATCH" if n == b else "DIVERGENCE",
                equal={k: niu[k] == bash[k] for k in ("stdout", "stderr", "status", "pty") if k in niu},
                niu_view=n, bash_view=b)


def pair(spec, niu, ref):
    for _ in range(6):
        with tempfile.TemporaryDirectory(prefix="c55-") as tmp:
            home = Path(tmp) / "home"
            start = time.time()
            n = observe(niu, home, spec)
            home.rename(home.parent / "done")
            b = observe(BASH, home, spec)
            stop = time.time()
        if not spec.get("clock") or int(start) == int(stop):
            return dict(id=spec["id"], reference=ref, home=str(home), interval=[start, stop],
                        niu=n, bash=b, **compare(spec, n, b))
        time.sleep(1.02 - time.time() % 1)
    raise RuntimeError("clock pair did not fit inside a second")


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("niu", type=Path)
    p.add_argument("cases", type=Path)
    p.add_argument("output", type=Path)
    p.add_argument("ids", nargs="*")
    args = p.parse_args()
    niu = args.niu.resolve()
    ref = reference()
    print(ref, digest(niu), digest(BASH), flush=True)
    specs = read_jsonl(args.cases)
    assert len(set(s["id"] for s in specs)) == len(specs)
    assert set(args.ids) <= {s["id"] for s in specs}
    with args.output.open("x") as out:
        for spec in specs:
            if args.ids and spec["id"] not in args.ids:
                continue
            row = pair(spec, niu, ref)
            print(json.dumps(row, separators=(",", ":")), file=out, flush=True)
            print(row["id"], row["verdict"], flush=True)


if __name__ == "__main__":
    main()
