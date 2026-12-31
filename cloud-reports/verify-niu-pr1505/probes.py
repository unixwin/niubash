"""Probe one clean checkout after cargo build. Keep original bytes in hex."""
import json
import os
from pathlib import Path
import re
import subprocess
import sys
from tempfile import TemporaryDirectory

HERE = Path(__file__).resolve().parent
SRC = Path("crates/niubash-runtime/src")
FILES = ("winuxcmd.rs", "winuxcmd_path_inject.rs", "winuxcmd_inspect.rs")
HELPERS = (
    "injected_path_dirs", "prepend_root_dirs_to_path", "prepend_session_link_dirs",
    "user_path_first", "command_links_ready", "version", "list_commands",
)


def layout():
    files, helpers = {}, {}
    for name in FILES:
        p = SRC / name
        if not p.exists():
            files[name] = None
            continue
        lines = p.read_bytes().splitlines(keepends=True)
        assert all(line.endswith(b"\n") for line in lines)
        functions = 0
        includes = {}
        for i, line in enumerate(lines):
            if line.startswith(b'include!('):
                includes[line.decode().split('"')[1]] = i + 1
            found = re.match(rb"^(?:pub(?:\(crate\))? )?fn (\w+)\b", line)
            if found:
                functions += 1
                fn = found[1].decode()
                if fn in HELPERS:
                    assert fn not in helpers
                    end = lines.index(b"}\n", i) + 1
                    helpers[fn] = [name, i + 1, end, end - i]
        files[name] = dict(lines=len(lines), functions=functions, includes=includes)
    assert set(helpers) == set(HELPERS)
    subprocess.run(["rustfmt", "--edition", "2021", "--check",
                    *(SRC / f for f in FILES if files[f])], check=True)
    return dict(files=files, helpers=helpers)


def fixtures(root):
    # Execute a real child through the runtime's suppressed_command API on Linux.
    program = ("#!" + sys.executable + "\n" + r"""
import os, sys
mode = os.getenv("MODE")
if sys.argv[1:] == ["--version"]:
    data = b"v2.5 \r\nignored\n"
elif sys.argv[1:] == ["--list"]:
    data = b" zeta \r\n \nalpha\t\nzeta\n"
else:
    sys.exit(64)
if mode == "blank":
    data = b" \r\n\t\n"
sys.stdout.buffer.write(data)
sys.exit(7 if mode == "fail" else 0)
""").encode()
    for rel in ("tree/usr/bin", "flat", "scan", "links", "stale", "repair/usr/bin"):
        folder = root / rel
        folder.mkdir(parents=True)
        exe = folder / "winuxcmd.exe"
        exe.write_bytes(program)
        exe.chmod(0o755)
        if rel in ("links", "stale"):
            for cmd in ("cat", "ls", "ln", "grep", "env"):
                dst = folder / (cmd + ".exe")
                if rel == "stale" and cmd == "ls":
                    dst.write_bytes(program)  # same bytes, distinct inode
                else:
                    os.link(exe, dst)
    (root / "repair/bin").mkdir()
    (root / "tree/winuxcmd.exe").touch()
    (root / "empty").mkdir()
    for item in ("Zulu.EXE", "alpha.exe", "other.txt", "x.y.Exe"):
        (root / "scan" / item).touch()


def capture(driver, cwd):
    rows = {}

    def probe(label, *args, **env):
        assert label not in rows
        result = subprocess.run(
            [driver, *args], cwd=cwd, stdin=subprocess.DEVNULL, capture_output=True,
            env={"PATH": "user:other", "NIU_SKIP_WINUXCMD_ACTIVATION": "1",
                 "LC_ALL": "C", **env}, timeout=10)
        rows[label] = [result.returncode, result.stdout.hex(), result.stderr.hex()]
        print(label, result.returncode, repr(result.stdout), repr(result.stderr))

    probe("P1", "inject", "tree")
    probe("P2", "inject", "tree", NIU_USER_PATH_FIRST="1")
    probe("P3", "inject", "tree", NIU_USER_PATH_FIRST=" 1\t")
    probe("P4", "inject", "tree", NIU_USER_PATH_FIRST="true")
    probe("P5", "inject", "flat", PATH="")
    probe("P6", "twice", "tree", PATH=':user:"tree/usr/bin/":tree\\bin: :other:tree')
    probe("P7", "twice", "flat", PATH="flat:user:other:flat", NIU_USER_PATH_FIRST="1")
    probe("I1", "version", WINUXCMD_PATH="scan")
    probe("I2", "version", WINUXCMD_PATH="scan", MODE="fail")
    probe("I3", "list", WINUXCMD_PATH="scan")
    probe("I4", "list", WINUXCMD_PATH="scan", MODE="blank")
    probe("I5", "list", WINUXCMD_PATH="scan", MODE="fail")
    probe("I6", "list")
    probe("I7", "ready", WINUXCMD_PATH="links")
    probe("I8", "ready", WINUXCMD_PATH="stale")
    probe("I9", "ready", WINUXCMD_PATH="flat")
    probe("N1", "resolve", "tree", WINUXCMD_PATH="flat")
    probe("N2", "resolve", "empty", WINUXCMD_PATH="flat")
    probe("N3", "root", "suite/usr/local/bin/winuxcmd.exe")
    probe("N4", "repair", "repair")
    return rows


def main(dest):
    result = layout()
    print(json.dumps(result, indent=2))
    driver = dest / "driver"
    subprocess.run(["rustc", "--edition=2021", HERE / "driver.rs",
                    "--extern", "niubash_runtime=target/debug/libniubash_runtime.rlib",
                    "-L", "dependency=target/debug/deps", "-o", driver], check=True)
    with TemporaryDirectory(dir=dest) as tmp:
        fixtures(Path(tmp))
        result["probes"] = capture(driver, tmp)
    (dest / "probes.json").write_text(json.dumps(result, indent=2) + "\n")


if __name__ == "__main__":
    main(Path(sys.argv[1]).resolve())
