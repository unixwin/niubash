#!/usr/bin/env python3
"""Check outcomes by full test name and exact probe streams in two result directories."""
from collections import Counter
from hashlib import sha256
import json
from pathlib import Path
import re
import sys

from suite import PROBES


def libtest(path):
    log = path.read_text(errors="replace")
    totals = re.findall(r"test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored;", log)
    assert len(totals) == 1, path
    # Some tests write a bell or a whole transcript between libtest's name
    # and status. Serial execution lets us read the end of each record.
    body = log.split("\n\nfailures:", 1)[0].split("\n\ntest result:", 1)[0]
    records = re.split(r"^test (.+?) \.\.\. ", body, flags=re.M)
    tests = []
    for name, record in zip(records[1::2], records[2::2]):
        status = re.search(r"(ok|FAILED|ignored)(?:, [^\n]+)?$", record.rstrip())
        assert status, (path, name, record[-100:])
        tests.append((name, status[1]))
    counts = Counter(status for _, status in tests)
    assert [counts[k] for k in ("ok", "FAILED", "ignored")] == list(map(int, totals[0])), path
    assert len(dict(tests)) == len(tests) > 0, path
    return dict(tests)


def plugin(out):
    rows = (out / "plugin-data/results.tsv").read_text().splitlines()
    mapping = {"PASS": "ok", "FAIL": "FAILED", "SKIP": "ignored"}
    tests = {name: mapping[status] for status, name, _ in (row.split("\t", 2) for row in rows)}
    assert set(tests) == set(PROBES) and len(rows) == len(tests)
    return tests


def summary(out):
    layout = json.loads((out / "layout.json").read_bytes())
    codes = json.loads((out / "codes.json").read_bytes())
    tests = {k: libtest(out / k) for k in ("live", "runtime", "exports")}
    tests["plugin"] = plugin(out)
    assert tests["live"] == {k: v for k, v in tests["runtime"].items()
                              if k.startswith("readline_live::tests::")}
    assert len(tests["live"]) == layout["files"]["readline_live_tests.rs"]["test_attributes"]
    result = {"commit": layout["commit"], "exits": codes}
    for name, outcomes in tests.items():
        counts = Counter(outcomes.values())
        assert bool(codes[name]) == bool(counts["FAILED"])
        normalized = "".join(f"{test}\t{outcomes[test]}\n" for test in sorted(outcomes))
        (out / f"{name}.tsv").write_text(normalized)
        result[name] = {
            "passed": counts["ok"], "failed": counts["FAILED"], "ignored": counts["ignored"],
            "failures": sorted(k for k, v in outcomes.items() if v == "FAILED"),
            "sha256": sha256(normalized.encode()).hexdigest(),
        }
    for stem in ("observations", "sweep"):
        stdout = (out / f"{stem}.tsv").read_bytes()
        rows = stdout.splitlines()[1:]
        result[stem] = {
            "cases": len(rows), "bytes": len(stdout), "stdout_sha256": sha256(stdout).hexdigest(),
            "stderr_bytes": (out / f"{stem}.err").stat().st_size,
            "exit": int((out / f"{stem}.rc").read_text()),
        }
        assert result[stem]["exit"] == 0 and rows
        if stem == "sweep":
            assert [row.split(b"\t")[:2] for row in rows] == [
                [prefix, f"{key:02x}".encode()] for prefix in (b"-", b"1b") for key in range(256)
            ]
    pty = (out / "dev-pty/niu-builtin.transcript").read_bytes()
    assert (out / "dev-pty/results.tsv").read_text().startswith("PASS\tloadable-builtin-niu\t")
    result["live_pty"] = {"bytes": len(pty), "sha256": sha256(pty).hexdigest()}
    # Retain raw sizes/digests on the repeated PTY runs too. Terminal echo
    # timing can change the bytes independently of the plugin assertions.
    result["plugin_captures"] = {}
    for name in ("niu-builtin.transcript", "inputrc.transcript", "logs/inputrc-startup.log"):
        data = (out / "plugin-data" / name).read_bytes()
        result["plugin_captures"][name] = {"bytes": len(data), "sha256": sha256(data).hexdigest()}
    for trial in sorted(out.glob("repeat-*/results.tsv")):
        rows = [line.split("\t")[:2] for line in trial.read_text().splitlines()]
        assert rows == [["PASS", "loadable-builtin-niu"], ["PASS", "inputrc-reread"]]
        result[trial.parent.name] = {p.name: sha256(p.read_bytes()).hexdigest()
                                     for p in sorted(trial.parent.glob("*.transcript"))}
    if result["runtime"]["failed"]:
        block = (out / "runtime").read_text().split("\n\nfailures:\n")[1]
        block = re.sub(r"\(\d+\) panicked at ", "(pid) panicked at ", block)
        (out / "assertions.txt").write_text(block)
        result["runtime"]["assertion_sha256"] = sha256(block.encode()).hexdigest()
    return tests, result, layout


if __name__ == "__main__":
    main, head = map(Path, sys.argv[1:])
    a, first, base = summary(main)
    b, second, pr = summary(head)
    print(json.dumps({"main": first, "head": second}, indent=2))
    assert pr["purity"]["main"] == base["commit"]
    for k in a:
        diff = sorted(t for t in a[k].keys() | b[k].keys() if a[k].get(t) != b[k].get(t))
        print(k, "different or absent", diff, file=sys.stderr)
    assert a == b, "test sets or outcomes differ"
    assert first["runtime"] == second["runtime"], "panic diagnostics differ"
    for stem in ("observations", "sweep"):
        for ext in ("tsv", "err", "rc"):
            name = f"{stem}.{ext}"
            assert (main / name).read_bytes() == (head / name).read_bytes(), name
    pty = "dev-pty/niu-builtin.transcript"
    assert (main / pty).read_bytes() == (head / pty).read_bytes(), pty
    for result in (first, second):
        assert all(result["exits"][k] == 0 for k in ("layout", "rustfmt", "build"))
    print("Equal named outcomes, Rust traces and initial PTY. Later capture differences:",
          [k for k, v in first["plugin_captures"].items() if v != second["plugin_captures"][k]],
          file=sys.stderr)
