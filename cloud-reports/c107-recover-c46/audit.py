"""Verify focused captures. Optionally compare four fresh C86 replays and emit changed pairs."""
import argparse
from collections import Counter
import json
from pathlib import Path
import sys

HERE = Path(__file__).resolve().parent
BUILDS = ("before", "level-only", "reader-only", "after")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def load(path):
    return [json.loads(line) for line in path.read_bytes().splitlines()]


def focused(root):
    metadata = load(root / "before.jsonl")[0]
    for suffix, labels in [("", BUILDS), ("-edges", ("before", "after"))]:
        source = load(root / f"before{suffix}.jsonl")[1:]
        ids = [x["id"] for x in source]
        require(len(ids) == len(set(ids)) == (2 if suffix else 36), "missing or duplicate probe")
        for label in labels:
            header, *rows = load(root / f"{label}{suffix}.jsonl")
            require(header["reference"].startswith("GNU bash, version 5.3.20("), "wrong reference")
            require(header["reference"] == metadata["reference"] and
                    header["base_env"] == metadata["base_env"], "inconsistent reference or env")
            counts = Counter()
            for prior, row in zip(source, rows, strict=True):
                key = row["id"]
                require(all(prior[k] == row[k] for k in ("id", "argv", "env", "files", "stdin", "bash")),
                        f"input or reference drift: {key}")
                group = key.split("/")[0]
                patched = not suffix and (label == "after" or label == group + "-only")
                require(row["niu"] == (row["bash"] if patched else prior["niu"]),
                        f"unexpected result: {label} {key}")
                require(row["match"] == (row["niu"] == row["bash"]), f"wrong verdict: {key}")
                counts[group] += int(row["match"])
            print(label + suffix, dict(counts), file=sys.stderr)


def c86(root):
    counts, transitions = Counter(), Counter()
    rows = [load(root / (label + ".jsonl")) for label in BUILDS]
    for seed, *runs in zip(range(700000, 702000), *rows, strict=True):
        ref = runs[0]["bash"]
        record = {"seed": seed, "bash": ref}
        for label, result in zip(BUILDS, runs, strict=True):
            require(result["seed"] == seed and result["bash"] == ref, f"reference drift: {seed}")
            require(result["reference"] == runs[0]["reference"] and
                    "version 5.3.20(" in result["reference"], "reference version")
            actual = result["niu"]
            require((result["verdict"] == "MATCH") == (actual == ref), f"wrong verdict: {seed}")
            counts[label] += int(actual == ref)
            record[label] = actual
        transitions[(record["before"] == ref, record["after"] == ref)] += 1
        if any(record[label] != record["before"] for label in BUILDS[1:]):
            print(json.dumps(record, separators=(",", ":")))
    print("C86 matches", counts, "before / after", transitions, file=sys.stderr)
    require(not transitions[True, False], "lost a baseline match")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--focused", type=Path, default=HERE)
    parser.add_argument("--c86", type=Path, help="directory with one C86 JSONL per build")
    args = parser.parse_args()
    focused(args.focused)
    if args.c86:
        c86(args.c86)
