"""Record the C57 battery in isolated homes. Run with python3 -B run.py."""
import json
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

from pty_driver import terminal, wire

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
NIU = str(ROOT / "target/debug/niu")
BASH = "/usr/bin/bash"
BASE = "9432a81c366baecc0e9d732aca37cac77cfb7b69"
VERSION = subprocess.check_output([BASH, "--version"], env={"LC_ALL": "C"}).decode().splitlines()[0]
GNU = "UNCALIBRATED " + VERSION
EDITOR = GNU + " / embedded GNU Readline (rl_readline_version 0x0802, rl_library_version 8.1)"
DOC = "UNCALIBRATED niubash 1.5.10 @" + BASE + " "
GUIDE = "docs/plugins-guide.md"
QUICK = "docs/plugins-quickref.md"
PLUG = "docs/src/plugins.md"
START = "docs/src/getting-started.md:172-197"
ADV = "docs/src/advanced-usage.md:469-512"
MOD = "crates/niubash-runtime/src/plugins/"
SWITCH = MOD + "loader.rs:158-163"
ENV = GUIDE + ":340-347"
ACT = PLUG + ":39-57"
SOURCES = "home/.niubash/sources"
LOADER = "home/.niubash/generated/plugins.niu"
SPEC = "home/.niubash/plugins.json"
RC = "home/.niubashrc"
PROMPT = "PS1='C57> '\n"
SOURCE = '. "$HOME/.niubash/generated/plugins.niu"\n'
MANUAL = '. "$HOME/.niubash/sources/p/x.sh"\n'
CASES = {}


def case(key, title, ref, fn=None):
    def register(f):
        assert key not in CASES
        CASES[key] = (title, ref if ref.startswith("UNCALIBRATED ") else DOC + ref, f)
        return f
    return register(fn) if fn else register


def marks(s):
    # Only emitted records carry this literal prefix. It never occurs in keys.
    return re.findall(r"@57\|([^\r\n\x1b]*)", s)


class Trial:
    def __init__(self, folder, key, title, ref):
        self.root = folder
        self.home = folder / "home"
        self.home.mkdir(parents=True)
        self.env = dict(HOME=str(self.home), PATH="/usr/bin:/bin", LC_ALL="C.UTF-8",
                        TERM="xterm-256color", INPUTRC="/dev/null", HISTFILE="/dev/null",
                        NIU_COMPLETION_STYLE="gnu")
        self.steps = []
        self.checks = []
        self.doc = ref.startswith(DOC)
        self.result = dict(id=key, title=title, reference=ref, cwd=str(folder),
                           environment=self.env.copy(), steps=self.steps, checks=self.checks)

    def put(self, name, data):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        b = data.encode() if isinstance(data, str) else data
        path.write_bytes(b)
        self.steps.append({"write": name, "bytes": wire(b)})

    def move(self, old, new):
        (self.root / old).rename(self.root / new)
        self.steps.append({"rename": [old, new]})

    def get(self, name):
        p = self.root / name
        return p.read_text(encoding="utf-8", errors="surrogateescape") if p.is_file() else None

    def check(self, what, actual, expected):
        self.checks.append(dict(after=len(self.steps), field=what, niu=actual, reference=expected))

    def config(self, **values):
        self.env.update(values)
        self.steps.append({"setenv": values})

    def run(self, *args, exe=NIU, stdin=b""):
        argv = [exe, *args]
        r = subprocess.run(argv, cwd=self.root, env=self.env, input=stdin,
                           capture_output=True, timeout=8)
        output = dict(stdout=wire(r.stdout), stderr=wire(r.stderr), exit=r.returncode)
        self.steps.append(dict(argv=argv, stdin=wire(stdin), **output))
        return output

    def plugin(self, *args, ok=True):
        r = self.run("plugin", *args)
        if self.doc:
            self.check("plugin " + " ".join(args[:2]) + " success", r["exit"] == 0, ok)
        elif r["exit"] != 0:
            raise RuntimeError(self.steps[-1])
        return r

    def add(self, files, name="p", *flags, ok=True):
        for path, data in files.items():
            self.put(name + "/" + path, data)
        return self.plugin("add", str(self.root / name), *flags, ok=ok)

    def enable(self, *items):
        for item in items:
            self.plugin("enable", item)

    def wild(self, script, enabled=True):
        self.add({"x.sh": script + "\n"})
        if enabled:
            self.enable("p/x.sh")

    def inventory(self):
        return json.loads(self.plugin("list", "--json")["stdout"].encode("latin1"))

    def snapshot(self):
        self.steps.append({"snapshot": {p: self.get(p) for p in [SPEC, LOADER, RC]}})

    def pair(self, body="", manual=MANUAL, source=SOURCE, pre="", stdin=b"", options=("-c",)):
        self.snapshot()
        actual = self.run(*options, pre + source + body, stdin=stdin)
        reference = self.run("--noprofile", "--norc", *options, pre + manual + body,
                             stdin=stdin, exe=BASH)
        self.check("pipe bytes and exit", actual, reference)

    def tty(self, args, keys, exe=NIU, early=False, menu=False):
        argv = [exe, *args]
        assert all("@57|" not in k for k in keys)
        # The legacy-block notice is once per home. Start both observations
        # from the same state and carry only the normal PTY's changes forward.
        with tempfile.TemporaryDirectory(dir=self.root.parent) as stash:
            before = Path(stash) / "before"
            shutil.copytree(self.home, before, symlinks=True)
            split = terminal(argv, self.env, self.root, keys, split=True, early_exit=early, menu=menu)
            self.home.rename(Path(stash) / "replay")
            before.rename(self.home)
        both = terminal(argv, self.env, self.root, keys, early_exit=early, menu=menu)
        self.steps.append(dict(argv=argv, keys=keys, combined=both, split=split))
        if both["exit"] != split["exit"] or marks(both["pty"]) != marks(split["stdout"]):
            raise RuntimeError(("inconsistent PTY replay", self.steps[-1]))
        return both

    def interactive(self, line, expected=None, manual=MANUAL, rc="", args=("-i",),
                    early=False, status=0, setup_rc=True):
        if setup_rc:
            self.put(RC, rc + PROMPT)
        self.snapshot()
        keys = [] if early else [*line.split("\t")[:1]]
        if not early:
            for part in line.split("\t")[1:]:
                keys.append("\t")
                if part:
                    keys.append(part)
            keys.append("\r")
        a = self.tty(args, keys, early=early)
        observed = {"records": marks(a["pty"]), "exit": a["exit"]}
        if self.doc:
            target = {"records": expected, "exit": status}
        else:
            self.put("gnu.rc", manual + rc + PROMPT)
            b = self.tty(["--noprofile", "--rcfile", "gnu.rc", "-i"], keys, BASH, early)
            target = {"records": marks(b["pty"]), "exit": b["exit"]}
            if not early and not target["records"]:
                raise RuntimeError(("missing GNU result marker", self.steps[-1]))
        self.check("PTY records and exit", observed, target)
        return a["pty"]

    def finish(self):
        assert self.checks
        mismatch = any(x["niu"] != x["reference"] for x in self.checks)
        self.result["verdict"] = "DIVERGENCE" if mismatch else "MATCH"
        return self.result
