#!/usr/bin/env python3
"""Capture literal per-keystroke PTY bytes, independent of the suite relay."""

import argparse
import subprocess
import tempfile
from pathlib import Path

import pexpect

TAB = b"\t"
ENTER = b"\r"
SMALL = "foo bar"
GRID = "ant bee cat dog eel"
MANY = " ".join(f"foo{n:03}" for n in range(110))
WIDE = " ".join(f"w{n:02}" for n in range(20))
DEFAULT = {
    "show-all-if-ambiguous": "on",
    "bell-style": "none",
    "completion-query-items": "-1",
    "page-completions": "off",
    "completion-display-width": "0",
}


def case(label, words=SMALL, line="testcmd ", keys=(TAB,), *, width=0, cols=240,
         query=-1, page="off", show="on", style="gnu", setup="", defaults=False):
    settings = {"bell-style": "none"} if defaults else {
        **DEFAULT, "show-all-if-ambiguous": show, "completion-query-items": str(query),
        "page-completions": page, "completion-display-width": str(width),
    }
    return (label, words, line, keys, cols, style, settings, setup)


CASES = [
    case("A1 bare and repeat", keys=(TAB, TAB, ENTER)),
    case("A2 growing", "foo1 foo2", "testcmd f", (TAB, ENTER)),
    case("A3 unchanged", "foo1 foo2", "testcmd foo", (TAB, ENTER)),
    case("A4 positive", GRID, width=11),
    case("A5 show off", show="off", keys=(TAB, TAB)),
    case("A6 long list", MANY, keys=(TAB, TAB)),
    case("A7 paged", page="on"),
    case("A8 query equal", query=2),
    case("A9 below query", query=3),
    case("A10 defaults", defaults=True, keys=(TAB, TAB)),
    case("A11 no match", line="testcmd x", keys=(TAB, ENTER)),
    case("A12 lone match", line="testcmd b", keys=(TAB, ENTER)),
    case("N1 exact fit", GRID, width=10),
    case("N2 narrow terminal", WIDE, width=-1, cols=32),
    case("N3 wide terminal", WIDE, width=101),
    case("N4 over terminal", WIDE, width=101, cols=32),
    case("N5 list only", "foo1 foo2", "testcmd f", (b"\x1b?", ENTER)),
    case("N6 middle", "foo1 foo2", "testcmd f zz", (b"\x02", b"\x02", b"\x02", TAB, ENTER)),
    case("N7 live bind", show="off", setup="bind 'set show-all-if-ambiguous on'"),
    case("N8 inline", style="inline", keys=(TAB, TAB)),
    case("N9 edit to unique", keys=(TAB, b"b", TAB, ENTER)),
    case("N10 unicode", "aaa 界a bbb 界b", width=11),
    case("N11 second Tab narrow", WIDE, "testcmd w", width=-1, cols=32, show="off", keys=(TAB, TAB)),
    case("N12 painter narrow", WIDE, width=101, cols=32, page="on"),
    case("N13 query clipping", MANY, query=100),
    case("N14 query zero", MANY, query=0),
    case("N15 default growth", "foo1 foo2", "testcmd f", (TAB, TAB, TAB), defaults=True),
]


def response(child, marker=None):
    """Collect until quiet, preserving controls and even empty responses."""
    data = bytearray()
    while True:
        waiting = marker and marker not in data
        try:
            delay = 10 if waiting else (0.18 if data else 1)
            data.extend(child.read_nonblocking(65536, timeout=delay))
        except pexpect.TIMEOUT:
            return bytes(data)


def probe(binary, item):
    label, words, line, keys, cols, style, settings, setup = item
    print(f"\n[{label}] 24x{cols} style={style}")
    with tempfile.TemporaryDirectory() as home:
        root = Path(home)
        rc = root / ".inputrc"
        rc.write_text("".join(f"set {k} {v}\n" for k, v in settings.items()))
        script = ("testcmd() { printf '<%s>\\n' \"$@\"; }\n"
                  f"complete -W '{words}' testcmd\n{setup}\nbind -v > vars\n")
        (root / "s").write_text(script)
        print("inputrc", repr(rc.read_bytes()))
        print("setup", repr(script.encode()))
        env = dict(HOME=home, PATH="/usr/bin:/bin", TERM="dumb", PS1="/@",
                   LC_ALL="C.UTF-8", INPUTRC=str(rc), NIU_COMPLETION_STYLE=style)
        child = pexpect.spawn(str(binary), ["--norc"], cwd=home, env=env,
                              dimensions=(24, cols), encoding=None)
        child.delaybeforesend = 0
        try:
            init = response(child, b"/@")
            print("start", repr(init))
            if b"/@" not in init:
                raise RuntimeError("missing initial prompt")
            for i, data in enumerate((b". ./s\r", line.encode(), *keys)):
                if child.send(data) != len(data):
                    raise RuntimeError("short write")
                answer = response(child, b"/@" if i == 0 else None)
                print(repr(data), "=>", repr(answer), flush=True)
                if i == 0:
                    if b"/@" not in answer:
                        raise RuntimeError("setup did not return to prompt")
                    bindings = (root / "vars").read_bytes().splitlines(keepends=True)
                    relevant = b"".join(row for row in bindings
                                        if len(row.split()) > 1 and row.split()[1].decode() in DEFAULT)
                    print("bind -v (selected)", repr(relevant))
                if i == 1 and line.encode() not in answer:
                    raise RuntimeError("missing command echo")
        finally:
            child.close(force=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("cases", nargs="*", help="optional case IDs, e.g. A1 N1")
    parser.add_argument("--gnu-bash", action="store_true", help="skip niu-only inline preset")
    args = parser.parse_args()
    binary = args.binary.resolve()
    print(subprocess.check_output([binary, "--version"]).decode().splitlines()[0])
    for item in CASES:
        if args.cases and item[0].split()[0] not in args.cases:
            continue
        if args.gnu_bash and item[5] != "gnu":
            continue
        probe(binary, item)
