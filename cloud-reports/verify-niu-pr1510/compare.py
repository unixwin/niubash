"""Check the split and compare two captures made by layout.py, cli.py and tests.sh."""
from collections import Counter
from hashlib import sha256
from pathlib import Path
import json
import re
import subprocess
import sys

from layout import RC, ZH, START, INCLUDE


def git(*args):
    return subprocess.check_output(["git", *args]).decode().strip()


def purity(main, pr):
    old, head = [(d / "revision").read_text().strip() for d in (main, pr)]
    base = git("merge-base", old, head)
    print("main", old, "head", head, "merge base", base)
    assert git("diff", "--name-only", base, head).splitlines() == [str(RC), str(ZH)]
    assert not git("diff", "--name-only", base, old, "--", str(RC), str(ZH))
    for folder in (main, pr):
        counts = json.loads((folder / "census.json").read_bytes())
        print(folder.name, counts["main_bucket"])
        print([item for item in counts["oversized_files"] if item["path"] in (str(RC), str(ZH))])
    original = (main / RC.name).read_bytes()
    shell = (pr / RC.name).read_bytes()
    table = (pr / ZH.name).read_bytes()
    moved = original[original.index(START):]
    a = Counter(moved.splitlines(keepends=True))
    b = Counter(table.splitlines(keepends=True))
    print("moved raw lines", a.total(), b.total(), "distinct", len(a), len(b),
          "removed", (a-b).total(), "added", (b-a).total())
    assert a == b and moved == table
    assert shell.count(INCLUDE) == 1 and shell.endswith(INCLUDE)
    expanded = shell.replace(INCLUDE, table)
    print("source vs expanded", *(sha256(d).hexdigest() for d in (original, expanded)))
    assert original == expanded
    for strip in (False, True):
        def lines(data):
            raw = data.splitlines(keepends=True)
            return Counter(x.strip() for x in raw if x.strip()) if strip else Counter(raw)
        before, after = lines(original), lines(shell) + lines(table)
        print("stripped" if strip else "raw", before.total(), after.total(),
              "removed", before-after, "added", after-before)
        assert not before-after and after-before == lines(INCLUDE)


def test_result(folder, name):
    log = (folder / (name + ".log")).read_text(errors="replace")
    status = int((folder / (name + ".exit")).read_text())
    summary = re.findall(r"^test result: \w+\. (\d+) passed; (\d+) failed; "
                         r"(\d+) ignored; (\d+) measured; (\d+) filtered out", log, re.M)
    assert len(summary) == 1, (name, log[-800:])
    counts = tuple(map(int, summary[0]))
    # Some tests write diagnostics between the test name and its status.
    # Use libtest's final failure list rather than grepping for " ... FAILED".
    names = re.findall(r"^test (\S+) \.\.\. ", log, re.M)
    ignored = set(re.findall(r"^test (\S+) \.\.\. ignored", log, re.M))
    assert len(names) == len(set(names)) == sum(counts[:4]), (name, counts, len(names))
    assert len(ignored) == counts[2], (name, ignored)
    failed = set()
    if counts[1]:
        failures = log.rsplit("\nfailures:\n", 1)[1].split("\ntest result:", 1)[0]
        failed = set(failures.split())
    assert len(failed) == counts[1] and status == (101 if failed else 0), (name, status)
    assert failed <= set(names) and not failed & ignored
    return counts, failed, ignored, set(names)


def compare(main, pr):
    purity(main, pr)
    for filename in ("cli.json", "table.stdout", "table.stderr", "table.status"):
        a, b = [(root / filename).read_bytes() for root in (main, pr)]
        assert a == b, filename
        print(filename, "identical", len(a), sha256(a).hexdigest())
    for name, case in json.loads((main / "cli.json").read_bytes())["cases"].items():
        print(name, case["exit"], *[len(case[k].encode()) for k in ("stdout", "stderr")])
    print("suite: passed failed ignored measured filtered")
    mismatch = []
    for suite in ("runtime", "wizard", "issue195_setup_help_plain",
                  "issue531_backup_retention", "rc_readonly_loader", "startup_files"):
        a, b = [test_result(root, suite) for root in (main, pr)]
        print(suite, a[0], b[0], "symmetric differences (failed, ignored, all)",
              [len(left ^ right) for left, right in zip(a[1:], b[1:])])
        if a[1] or b[1]:
            print("common failures", *sorted(a[1] & b[1]), sep="\n  ")
            print("main only", sorted(a[1] - b[1]), "PR only", sorted(b[1] - a[1]))
        if a != b:
            mismatch.append(suite)
    assert not mismatch, mismatch


if __name__ == "__main__":
    compare(*map(Path, sys.argv[1:]))
