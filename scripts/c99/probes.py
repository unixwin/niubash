"""Run the T73 Group H probes on a built niu. B33 requires util-linux script."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile

FIXTURES = {
    ".profile": "echo fallback",
    ".config/bash/bashrc": "echo XDG",
    ".config/bash/bash_profile": "echo profile",
    ".config/bash/bash_logout": "echo logout",
    ".config/readline/inputrc": "set bell-style visible",
}

PROBES = {
    "F09": ("bind -l 2>/dev/null | grep -x shell-expand-and-requote-line",
            b"shell-expand-and-requote-line\n", 0),
    "F10": ('"$SH" --noprofile -ic : 2>/dev/null', b"XDG\n", 0),
    "F11": ("""XDG_CONFIG_HOME="$HOME/.config" "$SH" -lc 'exit 0'""",
            b"profile\nlogout\n", 0),
    "F12": ('"$SH" --noprofile --norc -ic \'bind -v\' 2>/dev/null | grep \'^set bell-style\'',
            b"set bell-style visible\n", 0),
    "B33": ('script -qec "$SH --noprofile --norc -n" /dev/null <<<"exit 12" >/dev/null',
            b"", 12),
}


def probe(shell, name, script):
    with tempfile.TemporaryDirectory() as home:
        if name in ("F10", "F11", "F12"):
            for relative, line in FIXTURES.items():
                path = Path(home) / relative
                path.parent.mkdir(exist_ok=True, parents=True)
                path.write_bytes((line + "\n").encode())
        return subprocess.run(
            [shell, "--noprofile", "--norc", "-c", script, "p"],
            cwd=home, stdin=subprocess.DEVNULL, capture_output=True, timeout=30,
            env=dict(SH=shell, HOME=home, PATH="/usr/bin:/bin",
                     LC_ALL="C", TZ="UTC", TERM="dumb"),
        )


if __name__ == "__main__":
    binary = str(Path(sys.argv[1]).resolve(strict=True))
    failed = False
    for item, (command, expected, code) in PROBES.items():
        out = probe(binary, item, command)
        matches = (out.stdout, out.stderr, out.returncode) == (expected, b"", code)
        failed |= not matches
        print(item, json.dumps([out.stdout.decode(errors="surrogateescape"),
                               out.stderr.decode(errors="surrogateescape"), out.returncode]),
              "MATCH" if matches else "DIVERGES")
    sys.exit(int(failed))
