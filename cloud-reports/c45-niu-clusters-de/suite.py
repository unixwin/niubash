#!/usr/bin/env python3
"""Compare full --no-fail-fast Cargo logs, including every libtest failure."""
import re
import sys
from pathlib import Path


def summarize(path):
    log = Path(path).read_text(errors="replace")
    totals = re.findall(r"^test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored;", log, re.M)
    passed, failed, ignored = (sum(map(int, col)) for col in zip(*totals))
    # Individual status lines can be interleaved with terminal output. Use the
    # per-target failure lists printed immediately before the result summaries.
    lists = re.findall(
        r"^failures:\n((?:    [^\n]+\n)+)\ntest result: FAILED\.[^\n]+\n\n"
        r"error: test failed, to rerun pass `(-p [^`]+)`$",
        log, re.M,
    )
    targets = re.findall(r"^    `(-p [^`]+)`$", log, re.M)
    if sorted(t for _, t in lists) != sorted(targets) or len(lists) != log.count("test result: FAILED."):
        raise ValueError(f"{path}: incomplete or unexpected failed target summary")
    names = {f"{target}  {name.strip()}" for block, target in lists for name in block.splitlines()}
    if len(names) != failed or "Doc-tests niubash_runtime" not in log:
        raise ValueError(f"{path}: missing, ambiguous or truncated test results")
    print(f"{Path(path).name}: {passed} passed, {failed} failed, {ignored} ignored, "
          f"{len(targets)} failed targets")
    return names


def show(label, names):
    print(f"\n{label} ({len(names)})")
    for name in sorted(names):
        print(name)


if __name__ == "__main__":
    before, after = map(summarize, sys.argv[1:])
    show("Failed on both", before & after)
    show("Main only", before - after)
    show("Branch only", after - before)
    sys.exit(bool(after - before))
