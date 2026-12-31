"""Verify focused captures. Optionally compare four fresh C86 replays and emit changed pairs."""
import argparse
import gzip
import hashlib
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
    if path.is_file():
        data = path.read_bytes()
    else:
        data = gzip.decompress(path.with_suffix(".jsonl.gz").read_bytes())
    if path.parent == HERE / "replay":
        entry = hashlib.sha256(data).hexdigest() + "  replay/" + path.name
        require(entry in (HERE / "SHA256SUMS").read_text().splitlines(), f"hash mismatch: {path}")
    return [json.loads(line) for line in data.splitlines()]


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
    counts, transitions, changes, lost = Counter(), Counter(), Counter(), Counter()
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
            changes[label] += int(actual != record["before"])
            lost[label] += int(record["before"] == ref and actual != ref)
            require(actual["status"] == record["before"]["status"], f"status change: {seed}")
        transitions[(record["before"] == ref, record["after"] == ref)] += 1
        if any(record[label] != record["before"] for label in BUILDS[1:]):
            print(json.dumps(record, separators=(",", ":")))
    print("C86 matches", counts, "before / after", transitions, file=sys.stderr)
    print("C86 changed", changes, "lost", lost, file=sys.stderr)
    require(not any(lost.values()), "lost a baseline match")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--focused", type=Path, default=HERE)
    parser.add_argument("--c86", type=Path, help="directory with one C86 JSONL or JSONL.gz per build")
    args = parser.parse_args()
    focused(args.focused)
    if args.c86:
        c86(args.c86.resolve())
