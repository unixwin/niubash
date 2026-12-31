"""Verify recorded comparisons and reconstruct both PTY channels offline."""
from collections import Counter
import json
from pathlib import Path
import sys

from cases import CASES
from harness import BASH, NIU, CPR, DSR, HERE, check_wire, observe, response
from minima import MIN


def read(path):
    return json.loads(path.read_text())


def verify_tty(c, x, shell):
    # Re-interleave per-descriptor strings, with no access to the strace log.
    data = {1: x["stdout"].encode("latin1"), 2: x["stderr"].encode("latin1")}
    wire = x["pty"].encode("latin1")
    raw = bytearray()
    for fd, size in x["writes"]:
        assert 0 < size <= len(data[fd])
        raw.extend(data[fd][:size])
        data[fd] = data[fd][size:]
    assert not any(data.values())
    check_wire(raw, wire)

    events = x["input"]
    assert [e[0] for e in events] == sorted(e[0] for e in events)
    assert [e[1] for e in events] == sorted(e[1] for e in events)
    assert events[-1][1] <= len(wire)
    assert [e[3].encode("latin1") for e in events if e[2] == "CPR"] == [CPR] * wire.count(DSR)
    events = [e for e in events if e[2] != "CPR"]
    assert events[-1][2:] == ["exit", "exit\r"]
    assert x["history"].endswith("exit\n")
    replies, retries = [], []
    i = 0
    for n, line in enumerate(c["turns"], 1):
        if "read" in c:
            assert events[i][2:] == ["read", c["read"] + "\r"]
            i += 1
        for keys, ms in line:
            assert events[i][2:] == ["keys", keys]
            assert events[i+1][0] - events[i][0] >= ms - 0.01
            i += 1
        assert events[i][2:] == ["accept", "\r"]
        offset = events[i][1]
        i += 1
        if events[i][2] == "retry":
            assert events[i][3] == "\r" and events[i][0] - events[i-1][0] >= 1799.99
            retries.append(n)
            i += 1
        replies.append(response(wire[offset:events[i][1]], shell, "read" in c))
    assert i == len(events) - 1 and x["retries"] == retries and x["replies"] == replies


def verify(directory, cases):
    info = read(directory / "environment.json")
    ref = info["reference"]
    assert ref.startswith("UNCALIBRATED GNU bash, version ")
    pairs = {}
    assert {p.stem for p in directory.glob("*.json")} == {"environment", *(c["id"] for c in cases)}
    for c in cases:
        k = c["id"]
        pair = read(directory / (k + ".json"))
        assert k not in pairs and pair["case"] == c and pair["reference"] == ref, k
        pty = "turns" in c
        for side, shell in (("niu", NIU), ("gnu", BASH)):
            x = pair[side]
            assert 0 <= x["status"] <= 255
            for stream in ("stdout", "stderr"):
                x[stream].encode("latin1")
            if pty:
                verify_tty(c, x, shell)
        fields = ("history", "replies", "retries", "status") if pty else ("stdout", "stderr", "status")
        diff = [f for f in fields if pair["niu"][f] != pair["gnu"][f]]
        assert diff == pair["differences"], k
        assert pair["verdict"] == ("DIVERGENCE" if diff else "MATCH"), k
        pairs[k] = pair
    return pairs, info


def audit(originals, reductions):
    inputs = [{k: v for k, v in c.items() if k not in ("id", "title")} for c in CASES]
    assert len(set(json.dumps(i, sort_keys=True) for i in inputs)) == len(CASES)
    pairs, info = verify(originals, CASES)
    smaller, red_info = verify(reductions, MIN)
    for f in ("reference", "bash_sha256", "niu_sha256", "rc", "env"):
        assert info[f] == red_info[f]
    assert set(smaller) == {k for k, p in pairs.items() if p["differences"]}
    for k, p in smaller.items():
        assert p["differences"] and set(p["differences"]) == set(pairs[k]["differences"]), k
    return pairs, smaller, info


def check_repeat(directory, original, env):
    targets = "P H06 H07 H08 H17 H20 H21 H22 M01 M11 M13 V22 V25".split()
    selected = [c for c in CASES if c["id"].startswith(tuple(targets))]
    repeats, info = verify(directory, selected)
    for f in ("reference", "bash_sha256", "niu_sha256", "rc", "env"):
        assert info[f] == env[f]
    for k, p in repeats.items():
        for side in ("niu", "gnu"):
            assert observe(p[side]) == observe(original[k][side]), (k, side)
    print("repeat pairs with identical compared fields", len(repeats))


if __name__ == "__main__":
    dirs = list(map(Path, sys.argv[1:])) or [HERE / "results", HERE / "reduced"]
    original, reduced, env = audit(*dirs[:2])
    print(env["reference"])
    if not sys.argv[1:] or len(dirs) == 3:
        check_repeat(dirs[2] if len(dirs) == 3 else HERE / "repeat", original, env)
    for group in sorted({k[0] for k in original}):
        print(group, dict(Counter(p["verdict"] for k, p in original.items() if k[0] == group)))
    for label, corpus in (("original", original), ("reduced", reduced)):
        ttys = [x for x in corpus.values() if "turns" in x["case"]]
        print(label, len(corpus), dict(Counter(p["verdict"] for p in corpus.values())))
        print("PTY pairs", len(ttys), "identical raw streams",
              sum(x["niu"]["pty"] == x["gnu"]["pty"] for x in ttys))
        print("verified PTY bytes", {s: sum(len(x[s]["pty"]) for x in ttys) for s in ("niu", "gnu")})
