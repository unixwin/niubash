"""Reconcile source, process triples and libtest names across the three runs."""
from collections import Counter
from hashlib import sha256
import json
from pathlib import Path
import re
import subprocess
import sys

from probes import FILES, SRC

PARENT, *FRAGMENTS = FILES
LABELS = ("main", "head", "base")


def digest(data):
    return sha256(data).hexdigest()


def purity(out):
    roots = {k: out / k / "niubash" for k in LABELS}

    def git(*args):
        return subprocess.check_output(["git", *args], cwd=roots["main"])

    rev = {k: (out / k / "revisions").read_text().splitlines()[0] for k in LABELS}
    assert git("merge-base", rev["main"], rev["head"]).strip().decode() == rev["base"]
    patch = (rev["base"], rev["head"])
    git("diff", "--check", *patch)
    changed = git("diff", "--name-only", *patch).decode().splitlines()
    assert sorted(changed) == sorted(str(SRC / f) for f in FILES)
    old = (roots["main"] / SRC / PARENT).read_bytes()
    assert old == (roots["base"] / SRC / PARENT).read_bytes()
    new = (roots["head"] / SRC / PARENT).read_bytes()
    deleted = [line[1:] for line in git("diff", "-U0", *patch, "--", SRC / PARENT)
               .splitlines(keepends=True) if line.startswith(b"-") and not line.startswith(b"--- ")]
    expanded = new
    moved = []
    blocks = {}
    for f in FRAGMENTS:
        directive = f'include!("{f}");\n'.encode()
        data = (roots["head"] / SRC / f).read_bytes()
        assert expanded.count(directive) == old.count(data) == 1
        expanded = expanded.replace(directive, data)
        start = old[:old.index(data)].count(b"\n") + 1
        blocks[f] = dict(start=start, lines=data.count(b"\n"), bytes=len(data),
                         sha256=digest(data))
        moved.extend(data.splitlines(keepends=True))
    raw_old, raw_new = Counter(deleted), Counter(moved)
    stripped_old, stripped_new = (Counter(x.strip() for x in lines if x.strip())
                                  for lines in (deleted, moved))
    facts = dict(numstat=git("diff", "--numstat", *patch).decode().splitlines(),
                 blocks=blocks, removed=len(deleted), moved=len(moved),
                 distinct=len(raw_new), nonblank=stripped_new.total(),
                 missing=(raw_old - raw_new).total(), extra=(raw_new - raw_old).total(),
                 stripped_missing=(stripped_old - stripped_new).total(),
                 stripped_extra=(stripped_new - stripped_old).total(),
                 ordered_equal=deleted == moved, main_sha256=digest(old),
                 expanded_sha256=digest(expanded), parent_bytes=len(old))
    print(json.dumps(facts, indent=2))
    assert raw_old == raw_new and stripped_old == stripped_new
    assert deleted == moved and old == expanded
    return facts


def suite(log):
    # Keep suite names to disambiguate tests of the same name in different targets.
    names, totals = {}, {}
    target = None
    for line in log.read_text(errors="replace").splitlines():
        start = re.match(r" +Running (?:unittests )?(\S+) \(", line)
        if start or line.strip().startswith("Doc-tests "):
            assert target is None, line
            target = start[1] if start else line.strip()
            counts = Counter()
        item = re.match(r"test (.+?) \.\.\. (ok|FAILED|ignored)\b", line)
        if item:
            assert target, line
            key = target + " " + item[1]
            assert key not in names, key
            names[key] = item[2]
            counts[item[2]] += 1
        summary = re.match(r"test result: \S+ (\d+) passed; (\d+) failed; (\d+) ignored;"
                           r" (\d+) measured; (\d+) filtered out", line)
        if summary:
            assert target and target not in totals
            tally = [counts[s] for s in ("ok", "FAILED", "ignored")]
            assert tally + [0, 0] == list(map(int, summary.groups())), (target, tally, line)
            totals[target] = tally
            target = None
    assert target is None and "src/lib.rs" in totals
    expect = set("tests/" + f.name for f in (log.parent / "niubash" / "crates"
                                              / "niubash-runtime" / "tests").glob("*.rs"))
    assert expect <= totals.keys(), expect - totals.keys()
    return names, totals


def status(dest, key):
    return int((dest / (key + ".rc")).read_text())


def main(out):
    result = {"purity": purity(out)}
    all_tests = {}
    for name in LABELS:
        dest = out / name
        data = json.loads((dest / "probes.json").read_text())
        tests, totals = suite(dest / "tests.log")
        all_tests[name] = tests
        failures = sorted(key for key, value in tests.items() if value == "FAILED")
        codes = {key: status(dest, key) for key in ("build", "windows", "tests")}
        if name != "main":
            codes["release"] = status(dest, "release")
        assert codes["tests"] == (101 if failures else 0)
        assert codes["build"] == codes["windows"] == 0
        path_tests = {k: v for k, v in tests.items() if k.startswith("src/lib.rs winuxcmd::")}
        assert path_tests
        print(name, totals, Counter(tests.values()), "failures", failures)
        result[name] = dict(revisions=(dest / "revisions").read_text().splitlines(),
                            exit_codes=codes, suites=totals, failures=failures,
                            winuxcmd=path_tests, files=data["files"], helpers=data["helpers"])
        if name == "main":
            result["process_triples"] = data["probes"]
        else:
            assert result["process_triples"] == data["probes"], name
    for name in ("main", "base"):
        left, right = all_tests[name], all_tests["head"]
        common = left.keys() & right.keys()
        delta = dict(only_before=sorted(left.keys() - right.keys()),
                     only_head=sorted(right.keys() - left.keys()), shared=len(common),
                     changed=sorted(k for k in common if left[k] != right[k]),
                     failures_equal=result[name]["failures"] == result["head"]["failures"])
        print(name, "vs head", delta)
        result[name + "_vs_head"] = delta
    (out / "results.json").write_text(json.dumps(result, indent=2) + "\n")
    assert all(result[k + "_vs_head"]["failures_equal"] for k in ("main", "base"))
    assert all_tests["base"] == all_tests["head"]


if __name__ == "__main__":
    main(Path(sys.argv[1]).resolve())
