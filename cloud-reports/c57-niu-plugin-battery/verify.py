"""Check saved observations, stream integrity and coverage of divergences."""
import argparse
from collections import Counter
import json
from pathlib import Path

from battery import BASH, CASES, HERE, marks
import cases  # noqa: F401


def load(folder):
    return {p.stem: json.loads(p.read_text()) for p in sorted(folder.glob("*.json"))}


def verify_record(r):
    steps = r["steps"]
    assert r["reference"].startswith("UNCALIBRATED ") and r["checks"]
    assert any("argv" in s and s["argv"][0] != BASH for s in steps)
    assert any("argv" in s and s["argv"][0] == BASH for s in steps) == (
        "GNU bash, version" in r["reference"])
    for s in steps:
        if "argv" not in s:
            continue
        if "combined" not in s:
            for key in ("stdout", "stderr", "stdin"):
                s[key].encode("latin1")
            assert s["exit"] in range(256)
            continue
        one, two = s["combined"], s["split"]
        assert marks(one["pty"]) == marks(two["stdout"])
        assert one["exit"] == two["exit"] and one["exit"] in range(256)
        assert one["pty"]
        for out, channels in ((one, ["pty"]), (two, ["stdout", "stderr"])):
            inputs = []
            for channel in channels:
                n = len(out[channel].encode("latin1"))
                offsets = [event["after"][channel] for event in out["writes"]]
                assert offsets == sorted(offsets) and all(0 <= i <= n for i in offsets)
            for event in out["writes"]:
                if event["input"] != "\x1b[5;1R":
                    inputs.append(event["input"])
            assert inputs in (s["keys"], s["keys"] + ["exit\r"])

    for check in r["checks"]:
        end = check["after"]
        assert 1 <= end <= len(steps)
        field = check["field"]
        if field == "pipe bytes and exit":
            for command, side in zip(steps[end-2:end], ["niu", "reference"]):
                assert {k: command[k] for k in ("stdout", "stderr", "exit")} == check[side]
        elif field in ("PTY records and exit", "candidates printed"):
            terms = [s["combined"] for s in steps[:end] if "combined" in s]
            gnu = "GNU bash, version" in r["reference"]
            for side, result in ([("niu", terms[-2]), ("reference", terms[-1])] if gnu
                                 else [("niu", terms[-1])]):
                if field == "PTY records and exit":
                    assert check[side] == dict(records=marks(result["pty"]), exit=result["exit"])
                else:
                    words = ["qx", "qy"] if "parent" in r else ["peridot", "periwinkle"]
                    assert check[side] == [word for word in words if word in result["pty"]]
        elif field.startswith("plugin ") and field.endswith(" success"):
            assert check["niu"] == (steps[end-1]["exit"] == 0)
        elif field == "startup records":
            assert check["niu"] == marks(steps[end-1]["combined"]["pty"])
    matches = all(c["niu"] == c["reference"] for c in r["checks"])
    assert r["verdict"] == ("MATCH" if matches else "DIVERGENCE")


def verify(primary, reduced):
    assert primary.keys() == CASES.keys()
    for key, r in {**primary, **reduced}.items():
        assert key == r["id"]
        parent = r.get("parent", key)
        assert r["reference"] == CASES[parent][1] and r["title"] == CASES[parent][0]
        verify_record(r)
    diff = {k for k, r in primary.items() if r["verdict"] == "DIVERGENCE"}
    for verdict in ["MATCH", "DIVERGENCE"]:
        assert {r["parent"] for r in reduced.values() if r["verdict"] == verdict} == diff
    return diff


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", nargs="?", type=Path, default=HERE)
    args = parser.parse_args()
    rows, small = load(args.root / "runs"), load(args.root / "reduced")
    diff = verify(rows, small)
    for name, data in [("main", rows), ("reductions", small)]:
        print(name, len(data), Counter(r["verdict"] for r in data.values()))
        print(Counter(("PTY" if "combined" in step else "pipes",
                       "GNU" if step["argv"][0] == BASH else "niu")
                      for r in data.values() for step in r["steps"] if "argv" in step))
    print("Covered by reduced witnesses and controls", sorted(diff))


if __name__ == "__main__":
    main()
