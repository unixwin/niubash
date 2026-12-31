"""Verify evidence without running either shell, or inspect one original/reduced case."""
import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path
from cases import cases
from minimize import check, load_rows, minis
from runner import HERE, PS, Screen, diff


def raw(s):
    return s.encode("utf-8", "surrogateescape")


def digest(file):
    return hashlib.sha256(file.read_bytes()).hexdigest()


def verify_session(c, x):
    buf = raw(x["pty"])
    pos, tabs = 0, 0
    view = Screen(c["cols"])
    for e in x["events"]:
        phase = e["phase"]
        assert e["start"] == pos and pos <= e["end"] <= len(buf)
        data = buf[pos:e["end"]]
        assert data.count(b"\033[6n") == len(e["replies"])
        for offset, answer in e["replies"]:
            assert pos < offset <= e["end"] and buf[offset-4:offset] == b"\033[6n"
            cursor = Screen(c["cols"])
            cursor.feed(buf[:offset-4])
            assert answer == f"\033[{cursor.y+1};{min(c['cols'], cursor.x+1)}R"
        view.feed(data)
        if phase == "startup":
            start = view.y
            assert PS.encode() in data
        elif phase == "type":
            assert c["type"] == e["keys"] == view.snapshot(start, 0)["line"]
        elif phase.startswith("tab"):
            assert phase == f"tab{tabs+1}" and e["keys"] == "\t"
            frame = x["frames"][tabs]
            assert view.snapshot(start, data.count(7)) == {k: v for k, v in frame.items()
                                                           if k != "callback"}
            tabs += 1
        elif phase == "clear":
            assert e["keys"] == "\x15" and not view.snapshot(start, 0)["line"]
        else:
            assert phase == "exit" and e["keys"] == "exit\r"
        pos = e["end"]
    assert tabs == len(x["frames"]) == c["tabs"]
    assert pos == len(buf) and x["events"][-1]["phase"] == "exit"


def verify_rows(rows, definitions, reference):
    assert [r["case"] for r in rows] == json.loads(json.dumps(definitions))
    for r in rows:
        assert reference == r["reference"] and "UNCALIBRATED" in reference
        assert r["differences"] == diff(r["niu"], r["bash"])
        assert r["verdict"] == ("DIVERGENCE" if r["differences"] else "MATCH")
        for side in ("niu", "bash"):
            x = r[side]
            assert isinstance(x["status"], int)
            for key in ("stdout", "stderr"):
                raw(x[key])
            if "type" in r["case"]:
                verify_session(r["case"], x)


def audit():
    runs = load_rows(HERE / "runs.jsonl")
    small = load_rows(HERE / "minimized.jsonl")
    meta = json.loads((HERE / "environment.json").read_text())
    verify_rows(runs, cases, meta["reference"])
    verify_rows(small, minis, meta["reference"])
    mapping = check(runs, small)
    return runs, small, mapping, meta


def compare_repeat(other, meta):
    repeat = json.loads((other / "environment.json").read_text())
    assert repeat == dict(meta, quiet=repeat["quiet"])
    assert (HERE / "runs.jsonl").read_bytes() == (other / "runs.jsonl").read_bytes()
    return dict(reference=repeat["reference"], quiet=repeat["quiet"],
                sha256=digest(other / "runs.jsonl"))


def inspect(r):
    print(r["reference"])
    print(json.dumps(r["case"], ensure_ascii=False, indent=2))
    print(r["verdict"], *r["differences"])
    for side in ("niu", "bash"):
        x = r[side]
        print(side, "status", x["status"])
        for key in ("stdout", "stderr"):
            print(key, raw(x[key]))
        for e in x.get("events", []):
            print(e["phase"], repr(e["keys"]), raw(x["pty"])[e["start"]:e["end"]])
            if e["replies"]:
                print("DSR replies", e["replies"])
        for frame in x.get("frames", []):
            print(frame)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("id", nargs="?")
    parser.add_argument("--repeat", type=Path)
    args = parser.parse_args()
    runs, small, mapping, meta = audit()
    if args.repeat:
        print(json.dumps(compare_repeat(args.repeat, meta), indent=2))
    elif args.id:
        inspect(next(r for r in runs + small if r["case"]["id"] == args.id))
        if args.id in mapping:
            print("Reduced witness", mapping[args.id]["case"]["id"])
    else:
        assert json.loads((HERE / "repeat.json").read_text())["sha256"] == digest(HERE / "runs.jsonl")
        print(meta["reference"])
        for group in "BTLPOCR":
            print(group, Counter(r["verdict"] for r in runs if r["case"]["id"][0] == group))
        print(len(runs), "originals,", len(mapping), "divergences,", len(small), "reduced cases")
