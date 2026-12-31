"""Join the two result tables with the inputs, preserving both process transcripts."""
import csv
import json
import sys
from collections import Counter
from pathlib import Path

from inventory import calls

root = Path(sys.argv[1])
dest = Path(sys.argv[2])
dest.mkdir(parents=True, exist_ok=True)
results = {}
for side in ("main", "head"):
    folder = root / side
    captures = {}
    for run in ("near", "full"):
        captures.update(json.loads((folder / run / "bytes.json").read_text()))
    (dest / f"{side}.json").write_text(json.dumps(captures, indent=2) + "\n")
    with (folder / "full/default/results.tsv").open() as stream:
        rows = list(csv.DictReader(stream, delimiter="\t"))
    results[side] = {r["test"]: (r["status"], r["exit_code"]) for r in rows}
    assert len(results[side]) == len(rows)
    print(side, Counter(r["status"] for r in rows))
    print("Failures", sorted(r["test"] for r in rows if r["status"] == "FAIL"))

main, head = results["main"], results["head"]
assert main.keys() == head.keys()
with (dest / "runners.tsv").open("w", newline="") as stream:
    table = csv.writer(stream, delimiter="\t", lineterminator="\n")
    table.writerow(["runner", "inputs", "main", "main_rc", "head", "head_rc"])
    for name in sorted(main):
        inputs = calls((root / "bash/tests" / name).read_text())
        table.writerow([name, " ".join(inputs), *main[name], *head[name]])
        if main[name] != head[name]:
            print("Changed", name, main[name], head[name])
