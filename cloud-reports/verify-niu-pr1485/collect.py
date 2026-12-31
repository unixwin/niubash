"""Join gate results to runner inputs and preserve the process transcripts."""
import csv
import json
import sys
from collections import Counter
from pathlib import Path

from inventory import calls


def rows(folder):
    with (folder / "results.tsv").open() as stream:
        data = list(csv.DictReader(stream, delimiter="\t"))
    result = {r["test"]: (r["status"], r["exit_code"]) for r in data}
    assert len(result) == len(data)
    print(folder, dict(Counter(r["status"] for r in data)))
    return result


def compare(a, b, name):
    x, y = [(folder / f"logs/{name}.unexpected.log").read_bytes() for folder in (a, b)]
    return "different" if x != y else ("identical" if x else "both empty")


root = Path(sys.argv[1])
dest = Path(sys.argv[2])
dest.mkdir(parents=True, exist_ok=True)
results = {}
sides = ("main", "head")
for side in sides:
    folder = root / side
    summary = [(folder / "inventory.txt").read_text().rstrip(),
               "SHA-256 " + (folder / "verified-hash.txt").read_text().strip()]
    for line in (folder / "tests.log").read_text().splitlines():
        if line.strip().startswith("Running tests/"):
            summary.append(line.split()[1])
        elif line.startswith(("test result:", "[bash_smoke] stderr:")) or line.endswith("... FAILED"):
            summary.append(line)
    (dest / f"{side}.txt").write_text("\n".join(summary) + "\n")
    captures = json.loads((folder / "near/bytes.json").read_text())
    for run, label in [("full", "preliminary"), ("verified", "default")]:
        captures[label] = json.loads((folder / run / "bytes.json").read_text())["default"]
        results[side, run] = rows(folder / run / "default")
    for run in ("recheck", "configured"):
        if (folder / run / "bytes.json").exists():
            captures[run] = json.loads((folder / run / "bytes.json").read_text())["control"]
    (dest / f"{side}.json").write_text(json.dumps(captures, indent=2) + "\n")

main, head = (results[s, "verified"] for s in sides)
assert all(r.keys() == main.keys() for r in results.values())
base = {}
base_captures = {}
for folder in sorted((root / "head").glob("control-*/control")):
    result = rows(folder)
    assert not base.keys() & result.keys()
    base.update({name: (*status, compare(folder, root / "head/verified/default", name))
                 for name, status in result.items()})
    transcript = json.loads((folder.parent / "bytes.json").read_text())["control"]
    base_captures[" ".join(result)] = transcript
(dest / "base.json").write_text(json.dumps(base_captures, indent=2) + "\n")

with (dest / "runners.tsv").open("w", newline="") as stream:
    table = csv.writer(stream, delimiter="\t", lineterminator="\n")
    table.writerow(["runner", "inputs", "main", "main_rc", "head", "head_rc", "unexpected_logs",
                    "base", "base_rc", "base_vs_head_logs", "prelim_main", "prelim_head"])
    for name in sorted(main):
        inputs = calls((root / "bash/tests" / name).read_text())
        match = compare(root / "main/verified/default", root / "head/verified/default", name)
        initial = [results[s, "full"][name][0] for s in sides]
        table.writerow([name, " ".join(inputs), *main[name], *head[name], match,
                        *base.get(name, ("-", "-", "-")), *initial])
        if main[name] != head[name]:
            print("Changed", name, main[name], head[name], "base", base.get(name))
        if initial != [main[name][0], head[name][0]]:
            print("Recheck", name, initial, "->", main[name][0], head[name][0])
