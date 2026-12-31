#!/usr/bin/env python3
"""Rerun the PR's reported regressions, plus any others in our join, one ID at a time."""

import argparse
import csv
import os
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

RUBASH = Path(__file__).resolve().parents[3] / "rubash"
TEST = RUBASH / "tests/fixtures/ecosuite/bash-completion/upstream/test"
RELAY = RUBASH / "scripts/ecosuite-bash-completion-relay.py"
CASES = {
    "test_complete.py::TestComplete::test_1",
    "test_rsync.py::TestRsync::test_1",
    "unit/test_unit_compgen_variables.py::TestUnitCompgenVariables::test_hash_prefix",
}


def single(binary, case, dest):
    dest.mkdir(parents=True, exist_ok=False)
    report = dest / "junit.xml"
    with tempfile.TemporaryDirectory() as home, (dest / "log").open("w") as log:
        env = dict(os.environ, HOME=home, RELAY_EDITOR="niu", NIU_COMPLETION_STYLE="gnu",
                   BASH_COMPLETION_TEST_BASH=shlex.join([sys.executable, str(RELAY), str(binary)]),
                   PYTHONDONTWRITEBYTECODE="1", PYTEST_ADDOPTS="-p no:cacheprovider")
        for var in ("BASH_ENV", "WINUXSH_ROOT", "BASH_COMPLETION_SUITE",
                    "BASH_COMPLETION_TEST_BASH_COMPLETION", "RELAY_PROMPT_TAIL"):
            env.pop(var, None)
        proc = subprocess.run(
            [sys.executable, "-m", "pytest", "-q", "--tb=short", "--disable-warnings",
             "--junitxml", report, "t/" + case],
            cwd=TEST, env=env, stdout=log, stderr=subprocess.STDOUT,
        )
    if proc.returncode not in (0, 1):
        raise RuntimeError(f"check {dest / 'log'}")
    tests = ET.parse(report).findall(".//testcase")
    if not tests:
        raise ValueError("no result")
    for kind in ("error", "failure", "skipped"):
        if any(test.find(kind) is not None for test in tests):
            return kind
    return "pass"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("main", type=Path)
    parser.add_argument("head", type=Path)
    args = parser.parse_args()
    out = args.out.resolve()
    with (out / "suite.tsv").open() as suite:
        for row in csv.DictReader(suite, delimiter="\t", quoting=csv.QUOTE_NONE):
            if row["main"] == "pass" and row["head"] in ("fail", "error"):
                CASES.add(row["file"] + "::" + row["test"])
    print("ID", "build", "attempt", "result", sep="\t")
    for i, case in enumerate(sorted(CASES)):
        for n in (1, 2):
            for leg in ("main", "head"):
                result = single(getattr(args, leg).resolve(), case, out / f"rerun-{i}-{leg}-{n}")
                print(case, leg, n, result, sep="\t", flush=True)
