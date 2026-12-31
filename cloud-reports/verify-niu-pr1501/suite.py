#!/usr/bin/env python3
"""Run one fresh upstream bash-completion leg, or join the recorded legs by ID."""

import argparse
import collections
from pathlib import Path
import runpy

RUBASH = Path(__file__).resolve().parents[3] / "rubash"
MATRIX = runpy.run_path(str(RUBASH / "scripts/bash_completion_matrix.py"))
EDITORS = {"main": "niu", "head": "niu", "gnu": "gnu"}


def join(out):
    read = MATRIX["read_leg"]
    expected = read(MATRIX["OWN"] / "gnu-verdicts.tsv").keys()  # IDs only
    legs = {}
    for name, editor in EDITORS.items():
        rows = read(out / name / editor / "bash-completion-verdicts.tsv")
        if rows.keys() != expected:
            raise ValueError(f"{name} missing {len(expected - rows.keys())}, "
                             f"extra {len(rows.keys() - expected)}")
        legs[name] = {
            key: "error" if status == "fail" and body.startswith("error:") else status
            for key, (status, body) in rows.items()
        }
        print(name, len(rows), collections.Counter(legs[name].values()))
    with (out / "suite.tsv").open("w", encoding="utf-8") as stream:
        print("file", "test", *legs, sep="\t", file=stream)
        for key in sorted(expected):
            print(*key, *(leg[key] for leg in legs.values()), sep="\t", file=stream)
    changes = collections.Counter()
    for key in sorted(expected):
        old, new, gnu = (leg[key] for leg in legs.values())
        changes[old, new] += 1
        if old == "pass" and new in ("fail", "error"):
            print("regression", *key, "GNU", gnu)
    print("main -> head", changes)
    for name in ("main", "head"):
        print(name, "fail/error where GNU passes", sum(
            legs[name][k] in ("fail", "error") and legs["gnu"][k] == "pass"
            for k in expected))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("leg", choices=[*EDITORS, "join"])
    parser.add_argument("out", type=Path)
    parser.add_argument("binary", type=Path, nargs="?")
    parser.add_argument("--jobs", type=int, default=3)
    args = parser.parse_args()
    if args.leg == "join":
        join(args.out)
    else:
        if not args.binary or args.jobs < 1:
            parser.error("run needs a binary and a positive worker count")
        dest = args.out.resolve() / args.leg
        dest.mkdir(parents=True, exist_ok=False)
        MATRIX["run"](EDITORS[args.leg], args.binary.resolve(), dest, args.jobs)
        print((dest / EDITORS[args.leg] / "log").read_text().splitlines()[-1])
