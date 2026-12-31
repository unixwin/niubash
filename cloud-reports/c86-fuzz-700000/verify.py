"""Audit recorded pairs and check single-byte deletions of the shortest C86 witnesses."""
from collections import Counter
import json
from multiprocessing import Pool

from minimize import DEST
from run import BASH, CHANNELS, HERE, NIU, REFERENCE, cases, filehash, run


def check_pair(row):
    assert row["reference"] == REFERENCE
    diff = [k for k in CHANNELS if row["niu"][k] != row["bash"][k]]
    assert row["different"] == diff
    assert row["verdict"] == ("DIVERGENCE" if diff else "MATCH")
    for name in ("niu", "bash"):
        assert 0 <= row[name]["status"] <= 255
        for stream in ("stdout", "stderr"):
            row[name][stream].encode("latin-1")


def deletions(item):
    case, mini = item
    shortest = mini["shorter_trigger"] or mini
    script = shortest["script"]
    # Only these reviewed ASCII productions are subject to character deletion.
    assert script in ("", "echo $R", "echo ${R-}", "echo $0", "echo $SHLVL",
                      "exit", "${!#}", "\necho `echo $LINENO`")
    assert shortest["result"] == run(dict(case, script=script))
    identical = []
    for i in range(len(script)):
        smaller = script[:i] + script[i + 1:]
        actual = run(dict(case, script=smaller))
        if actual == shortest["result"]:
            identical.append((case["seed"], script, i, smaller))
    return len(script), identical


def main():
    print(REFERENCE, flush=True)
    meta = json.loads((HERE / "run.json").read_text())
    assert meta["reference"] == REFERENCE
    for key, path in [("niu", NIU), ("bash", BASH), ("corpus", HERE / "corpus.jsonl"),
                      ("results", HERE / "results.jsonl")]:
        assert filehash(path) == meta[key + "_sha256"]
    inputs = cases()
    rows = [json.loads(line) for line in (HERE / "results.jsonl").read_bytes().splitlines()]
    minis = [json.loads(line) for line in DEST.read_bytes().splitlines()]
    work = []
    for c, r in zip(inputs, rows, strict=True):
        assert c["seed"] == r["seed"]
        check_pair(r)
        if r["different"]:
            m = minis[len(work)]
            assert m["seed"] == r["seed"] == m["result"]["seed"]
            check_pair(m["result"])
            assert r["different"] == m["result"]["different"]
            assert len(m["script"].encode()) < len(c["script"].encode())
            if "status" in r["different"]:
                for name in ("niu", "bash"):
                    assert m["result"][name]["status"] == r[name]["status"]
            if t := m["shorter_trigger"]:
                check_pair(t["result"])
                assert t["result"]["different"] and t["result"]["seed"] == c["seed"]
                assert len(t["script"].encode()) < len(m["script"].encode())
            work.append((c, m))
    assert len(work) == len(minis)
    print(Counter(r["verdict"] for r in rows), flush=True)
    with Pool(4) as pool:
        sizes, hits = zip(*pool.map(deletions, work, chunksize=4))
    report = dict(reference=REFERENCE, triggers=len(work), empty=sizes.count(0),
                  single_byte_deletions=sum(sizes), identical_pairs=sum(map(len, hits)),
                  minimized_sha256=filehash(DEST))
    print(report)
    assert not any(hits), [x for x in hits if x]
    (HERE / "verification.json").write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
