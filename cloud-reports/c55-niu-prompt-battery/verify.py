"""Offline checks. Pass IDs to also print the complete paired observations."""
from collections import Counter
import json
import sys

from battery import END, HERE, MARK, ROWS, Screen, binary, compare, read_jsonl, string


def check_session(case, name, result):
    for field in ("stdout", "stderr"):
        assert string(binary(result[field])) == result[field]
    assert type(result["status"]) is int
    if case["mode"] in ("command", "stdin"):
        assert set(result) == {"status", "stdout", "stderr"}
        return
    events = result["events"]
    wire = binary(result["pty"])
    assert [e["input"] for e in events] == ["", *case["keys"], END]
    assert wire.count(MARK) == 1
    assert set(result) == {"status", "stdout", "stderr", "pty", "events"}
    # The recorder checks write order and ONLCR at capture. Independently check
    # byte multiplicities here without needing the (ephemeral) syscall log.
    diff = Counter(wire)
    diff.subtract(binary(result["stdout"]) + binary(result["stderr"]))
    assert all(key == 13 or count == 0 for key, count in diff.items())
    assert 0 <= diff[13] <= wire.count(b"\n")
    pos = 0
    if case["mode"] == "edit":
        screen = Screen(case["cols"], ROWS)
    for event in events:
        assert pos == event["start"] <= event["end"]
        if case["mode"] == "edit":
            for offset, sent in event["replies"]:
                assert pos <= offset <= event["end"]
                assert screen.feed(wire[pos:offset]) == [binary(sent)]
                pos = offset
            assert screen.feed(wire[pos:event["end"]]) == []
            assert not screen.tail and not screen.decoder.getstate()[0]
            assert event["screen"] == screen.snapshot()
        else:
            assert not event["replies"]
        pos = event["end"]
    assert pos == len(wire)
    if case["mode"] == "plain":
        # No output shifted into the final exit step.
        assert wire[events[-1]["start"]:] == (b"exit\r\n" if name == "bash" else b"")


def checked(inputs, observations):
    cases = read_jsonl(HERE / inputs)
    results = read_jsonl(HERE / observations)
    assert len({c["id"] for c in cases}) == len(cases)
    assert len({json.dumps({k: v for k, v in c.items() if k not in ("id", "title", "covers")},
                           sort_keys=True) for c in cases}) == len(cases)
    pairs = {}
    for case, result in zip(cases, results, strict=True):
        key = case["id"]
        assert result["id"] == key
        assert result["reference"].startswith("UNCALIBRATED GNU bash, version ")
        if case.get("clock"):
            start, stop = result["interval"]
            assert int(start) == int(stop)
        for shell in ("niu", "bash"):
            check_session(case, shell, result[shell])
        computed = compare(case, result["niu"], result["bash"])
        assert all(result[k] == v for k, v in computed.items()), key
        pairs[key] = (case, result)
    return pairs


def main():
    if not __debug__:
        sys.exit("Run without -O so assertions are enabled")
    primary = checked("cases.jsonl", "results.jsonl")
    repeat = checked("cases.jsonl", "repeat-results.jsonl")
    reduced = checked("reductions.jsonl", "reduced-results.jsonl")
    all_pairs = primary | reduced
    assert len(all_pairs) == len(primary) + len(reduced)
    refs = {v["reference"] for _, v in all_pairs.values()}
    assert len(refs) == 1
    label = refs.pop()
    assert json.loads((HERE / "environment.json").read_text())["reference"] == label
    print(label)
    for key, (case, first) in primary.items():
        again = repeat[key][1]
        assert again["reference"] == label and first["verdict"] == again["verdict"], key
        if not case.get("clock"):
            assert first["niu_view"] == again["niu_view"], key
            assert first["bash_view"] == again["bash_view"], key
    print(len(repeat), "repeat verdicts confirmed")
    differences = {k for k, (_, v) in primary.items() if v["verdict"] == "DIVERGENCE"}
    covered = set()
    for case, result in reduced.values():
        assert result["verdict"] == "DIVERGENCE", case["id"]
        assert case["covers"]
        for original in case["covers"]:
            assert primary[original][0]["mode"] == case["mode"]
            covered.add(original)
    assert covered == differences, covered ^ differences
    print(len(primary), "cases", dict(Counter(v["verdict"] for _, v in primary.values())))
    print(len(reduced), "reproductions covering", len(covered), "divergences")
    for key in sys.argv[1:]:
        print(json.dumps(all_pairs[key], indent=2))


if __name__ == "__main__":
    main()
