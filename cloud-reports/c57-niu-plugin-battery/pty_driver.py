"""Linux PTY recorder for C57. No expect library or project test driver."""
import errno
import fcntl
import os
import pty
import select
import signal
import struct
import termios
import time


def wire(b):
    # One code point per byte, serialized as ASCII with JSON escapes.
    return b.decode("latin1")


def terminal(argv, env, cwd, keys, split=False, early_exit=False, menu=False):
    """Run a fresh full-screen-capable shell. Return bytes through the last close."""
    master, slave = pty.openpty()
    other, output = pty.openpty() if split else (master, slave)
    for fd in {slave, output}:
        fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 36, 132, 0, 0))
    pid = os.fork()
    if pid == 0:
        try:
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)
            for i, fd in enumerate([slave, output, slave]):
                os.dup2(fd, i)
            os.chdir(cwd)
            os.execve(argv[0], argv, env)
        finally:
            os._exit(126)
    for fd in {slave, output}:
        os.close(fd)

    channels = {master: "stderr", other: "stdout"} if split else {master: "pty"}
    buffers = {name: bytearray() for name in channels.values()}
    writes = []
    pending = set(channels)
    deadline = time.monotonic() + 8

    def send(data):
        writes.append({"after": {k: len(v) for k, v in buffers.items()}, "input": wire(data)})
        assert os.write(master, data) == len(data)

    def read_for(seconds):
        if time.monotonic() > deadline:
            raise TimeoutError((argv, writes, buffers))
        ready = select.select(sorted(pending), [], [], seconds)[0]
        for fd in ready:
            try:
                chunk = os.read(fd, 65536)
            except OSError as exc:
                if exc.errno != errno.EIO:
                    raise
                chunk = b""
            if not chunk:
                pending.remove(fd)
                continue
            buf = buffers[channels[fd]]
            begin = len(buf)
            buf.extend(chunk)
            # A request can straddle two reads. Fixed virtual cursor, also
            # recorded among the inputs, keeps the menu clear of the bottom.
            for _ in range(buf[max(0, begin - 3):].count(b"\x1b[6n")):
                send(b"\x1b[5;1R")
        return bool(ready)

    def settle():
        while pending and read_for(.035):
            pass

    try:
        if not early_exit:
            target = b"Quit" if menu else b"C57> "
            while pending and not any(target in buf for buf in buffers.values()):
                read_for(.1)
            settle()
            for key in keys:
                if not pending:
                    raise RuntimeError(("premature exit", argv, writes, buffers))
                send(key.encode())
                settle()
            if not menu:
                send(b"exit\r")
        while pending:
            read_for(.1)
        _, status = os.waitpid(pid, 0)
        return {"writes": writes, "exit": os.waitstatus_to_exitcode(status),
                **{k: wire(v) for k, v in buffers.items()}}
    except BaseException:
        try:
            os.kill(pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        os.waitpid(pid, 0)
        raise
    finally:
        for fd in channels:
            os.close(fd)
