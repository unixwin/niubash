#!/usr/bin/env python3
"""Run from a clean tested checkout. Keep raw logs outside it."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).resolve().parent
PROBES = ("loadable-builtin-build", "enable-f", "loadable-builtin-niu",
          "inputrc-startup", "inputrc-reread")
RUNTIME = ["cargo", "test", "--frozen", "-p", "niubash-runtime", "--lib"]


def run(out, name, cmd, **env):
    print("+", *cmd, flush=True)
    with (out / name).open("wb") as stdout, (out / (name + ".err")).open("wb") as stderr:
        rc = subprocess.run(cmd, env={**os.environ, **env}, stdout=stdout, stderr=stderr).returncode
    print(name, "exit", rc, flush=True)
    return rc


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--main", help="baseline SHA, supplied only on PR head")
    args = parser.parse_args()
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=True)
    assert not subprocess.check_output(["git", "status", "--porcelain"])
    expected = json.loads(Path("scripts/release/rubash-pin.json").read_text())["rubash_rev"]
    assert subprocess.check_output(["git", "-C", "../rubash", "rev-parse", "HEAD"],
                                    text=True).strip() == expected
    assert not subprocess.check_output(["git", "-C", "../rubash", "status", "--porcelain"])
    layout = [sys.executable, HERE / "layout.py"]
    files = [Path("crates/niubash-runtime/src/readline_live.rs")]
    if args.main:
        layout.append(args.main)
        files.append(files[0].with_name("readline_live_pending.rs"))
    codes = {}
    codes["layout"] = run(out, "layout.json", layout)
    codes["rustfmt"] = run(out, "rustfmt", ["rustfmt", "--edition", "2021", "--check", *files])
    codes["build"] = run(out, "cargo.jsonl", ["cargo", "build", "--workspace", "--frozen",
                                              "--message-format=json"])
    if codes["build"]:
        raise SystemExit("Build failed, see cargo.jsonl and cargo.jsonl.err")
    plugin = ["sh", "scripts/readline-plugin-probes/run.sh", "--keep", "--niu", "target/debug/niu"]
    # Capture the dev binary's PTY output before the integration build can relink it.
    dev_rc = run(out, "dev-pty.log", plugin + ["--probe", "loadable-builtin-niu"],
                 NIU_PROBE_OUT=str(out / "dev-pty"))
    for name, command in [
        ("live", RUNTIME + ["readline_live::tests::"]),
        ("runtime", RUNTIME),
        ("exports", ["cargo", "test", "--frozen", "-p", "niubash", "--test", "readline_abi_exports"]),
    ]:
        codes[name] = run(out, name, command + ["--", "--test-threads=1", "--color=never"])
    for name in PROBES:
        plugin.extend(["--probe", name])
    codes["plugin"] = run(out, "plugin", plugin, NIU_PROBE_OUT=str(out / "plugin-data"))
    (out / "codes.json").write_text(json.dumps(codes, indent=2) + "\n")
    # The runtime tests can create an empty history file in the clean worktree.
    status = subprocess.check_output(["git", "status", "--porcelain"])
    if status:
        assert status == b"?? .niubash_history\n" and Path(".niubash_history").stat().st_size == 0
    print(codes)
    return int(any(codes.values()) or dev_rc != 0)


if __name__ == "__main__":
    sys.exit(main())
