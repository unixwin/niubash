"""Capture a fresh local Niubash upstream run or its neighboring cases."""
import argparse
import csv
import json
import os
import subprocess as sp
from collections import Counter
from pathlib import Path

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("bash", type=Path, help="external Bash mirror checkout")
parser.add_argument("output", type=Path, help="new scratch directory")
selection = parser.add_mutually_exclusive_group()
selection.add_argument("--full", action="store_true")
selection.add_argument("--runners", nargs="+", help="focused control run")
args = parser.parse_args()
out = args.output.resolve()
out.mkdir(parents=True)
fixture = args.bash.resolve()
niu = Path("target/debug/niu").resolve(strict=True)
captures = {}


def capture(name, argv, **kwargs):
    p = sp.run(argv, capture_output=True, **kwargs)
    # One code point per byte. Encode each JSON string as latin-1 to reverse.
    captures[name] = dict(rc=p.returncode, stdout=p.stdout.decode("latin-1"),
                          stderr=p.stderr.decode("latin-1"))
    (out / "bytes.json").write_text(json.dumps(captures, indent=2) + "\n")
    return p


def gate(name, tree, *runners, rc=0):
    dest = out / name
    env = dict(os.environ, BASH_UPSTREAM_DIR=str(tree), NIU_BASH_UPSTREAM_OUT_DIR=str(dest),
               NIU_BASH_UPSTREAM_SHELL_BIN=str(niu))
    p = capture(name, ["/bin/bash", "scripts/run-bash-upstream-with-niubash.sh", *runners],
                env=env, stdin=sp.DEVNULL)
    assert p.returncode == rc, p
    with (dest / "results.tsv").open() as f:
        rows = [(r["test"], r["status"], int(r["exit_code"]))
                for r in csv.DictReader(f, delimiter="\t")]
    counts = Counter(status for _, status, _ in rows)
    print(name, len(rows), dict(counts), "process exit", p.returncode, flush=True)
    if rc == 0:
        assert p.stderr == b"", p.stderr
        assert (f"- Total: {len(rows)}\n- Passed: {counts['PASS']}\n"
                f"- Failed: {counts['FAIL']}\n").encode() in p.stdout
    return rows


if args.runners:
    rows = gate("control", fixture, *args.runners)
    assert [r for r, _, _ in rows] == args.runners
    print(rows)
    raise SystemExit

if args.full:
    rows = gate("default", fixture)
    expected = sorted(p.name for p in (fixture / "tests").glob("run-*")
                      if p.is_file() and not p.is_symlink()
                      and p.name not in {"run-all", "run-minimal", "run-gprof"})
    assert [r for r, _, _ in rows] == expected
    print("Failed", [(r, code) for r, status, code in rows if status == "FAIL"])
    raise SystemExit

# A focused run on the actual fixture preserves argument order and duplicates.
focus = ["run-case", "run-alias", "run-case"]
assert [r for r, _, _ in gate("focus", fixture, *focus)] == focus
for label, operand in [("slash", "./run-alias"), ("backslash", r".\run-alias")]:
    assert not gate(label, fixture, operand, rc=2)
    assert captures[label]["stderr"] == f"Refusing runner name with path separators: {operand}\n"
    assert captures[label]["stdout"] == ""

# A separate, tiny fixture makes the absent exclusion and verdict rules observable.
fake = out / "synthetic"
tests = fake / "tests"
(tests / "nested").mkdir(parents=True)
(tests / "dummy.right").touch()
for name in ["run-all", "run-minimal", "run-gprof", "nested/run-hidden"]:
    (tests / name).write_text("exit 19\n")
(tests / "run-warning").write_text("printf 'warning: demo\\n\\n' >&2\n")
(tests / "run-noise").write_text("printf 'unexpected\\n'\n")
(tests / "run-error").write_text("exit 7\n")
assert gate("filtered", fake) == [
    ("run-error", "FAIL", 7), ("run-noise", "FAIL", 0), ("run-warning", "PASS", 0)]
assert gate("explicit", fake, "run-gprof") == [("run-gprof", "FAIL", 19)]

# Direct probes have literal byte expectations and no reference-shell dependency.
for name, command, data, stdout, stderr, code in [
    ("words", """set -- 'a b' '' c; printf '<%s>\\n' "$@" """, b"", b"<a b>\n<>\n<c>\n", b"", 0),
    ("stdin", r"""IFS= read -r v; printf '%s' "$v" """, b" a\\b \n", b" a\\b ", b"", 0),
    ("streams", r"""printf 'A\0B'; printf 'err\n' >&2; exit 7""", b"", b"A\0B", b"err\n", 7),
]:
    p = capture(name, [niu, "-c", command], input=data)
    print(name, p.stdout, p.stderr, p.returncode)
    assert (p.stdout, p.stderr, p.returncode) == (stdout, stderr, code)
