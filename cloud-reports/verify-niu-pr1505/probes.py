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


def capture(driver, session, cwd):
    rows = {}

    def probe(label, *args, program=driver, **env):
        assert label not in rows
        result = subprocess.run(
            [program, *args], cwd=cwd, stdin=subprocess.DEVNULL, capture_output=True,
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
    probe("G1", program=driver.parent / "gcm")
    probe("S1", program=session)
    probe("S2", program=session, NIU_USER_PATH_FIRST="1")
    return rows


def compile_drivers(dest):
    debug = Path("target/debug")
    # Support both the older flat deps/ and Cargo's per-unit output directories.
    dirs = [debug / "deps", *sorted(debug.glob("build/*/*/out"))]
    flags = [f"-Ldependency={p}" for p in dirs if p.exists()]
    rustc = ["rustc", "--edition=2021", *flags]
    subprocess.run([*rustc, HERE / "driver.rs", "--extern",
                    "niubash_runtime=target/debug/libniubash_runtime.rlib",
                    "-o", dest / "driver"], check=True)
    injection = SRC / FILES[1]
    if not injection.exists():
        parent = (SRC / FILES[0]).read_bytes()
        start = parent.index(b"/// Directories one installation contributes")
        end = parent.index(b'\n#[path = "winuxcmd_niugit.rs"]', start)
        injection = dest / "injection.rs"
        injection.write_bytes(parent[start:end])
    deps = []
    for crate in ("log", "anyhow"):
        lib = next(f for p in dirs for f in sorted(p.glob(f"lib{crate}-*.rlib")))
        deps.extend(["--extern", f"{crate}={lib}"])
    subprocess.run([*rustc, HERE / "session.rs", *deps, "-o", dest / "session"],
                   env=dict(os.environ, INJECTION_SOURCE=str(injection.resolve()),
                            PATH_ENV_SOURCE=str((SRC / "winuxcmd_path_env.rs").resolve())),
                   check=True)
    # The host candidate helper is private and last in this source file.
    niugit = (SRC / "winuxcmd_niugit.rs").read_bytes()
    start = niugit.index(b"pub(super) fn host_gcm_candidates_from_env(")
    (dest / "candidates.rs").write_bytes(niugit[start:])
    (dest / "gcm.rs").write_bytes((HERE / "gcm.rs").read_bytes())
    subprocess.run(["rustc", "--edition=2021", dest / "gcm.rs", "-o", dest / "gcm"],
                   check=True)


def main(dest):
    result = layout()
    print(json.dumps(result, indent=2))
    compile_drivers(dest)
    with TemporaryDirectory(dir=dest) as tmp:
        fixtures(Path(tmp))
        result["probes"] = capture(dest / "driver", dest / "session", tmp)
    (dest / "probes.json").write_text(json.dumps(result, indent=2) + "\n")


if __name__ == "__main__":
    main(Path(sys.argv[1]).resolve())
