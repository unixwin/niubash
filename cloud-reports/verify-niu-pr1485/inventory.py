"""Run from a clean Niubash worktree beside its release-pinned rubash."""
import argparse
import json
import os
import re
import subprocess as sp
from collections import Counter
from pathlib import Path


def git(repo, *args):
    return sp.check_output(["git", "-C", repo, *args], text=True).strip()


def selector(code, **env):
    # Only the reviewed list expressions, never the Windows baseline itself.
    return sp.check_output(["/bin/bash", "-eu", "-c", code], text=True,
                           env={**os.environ, **env, "LC_ALL": "C"}).splitlines()


def calls(script):
    # These fixtures use either a direct operand, TEST_NAME, or stdin.
    name = re.search(r"^TEST_NAME='([^']+)'", script, re.M)
    if name:
        script = script.replace("${TEST_NAME}", name[1])
    lines = [s for s in script.splitlines() if s.startswith("${THIS_SH}")]
    inputs = [re.match(r"^\${THIS_SH\} (?:< )?\./([\w.-]+)\s", s)[1] for s in lines]
    assert inputs, script
    return inputs


def inventory(root, bash):
    rub = root.parent / "rubash"
    pin = json.loads((root / "scripts/release/rubash-pin.json").read_text())
    assert git(rub, "rev-parse", "HEAD") == pin["rubash_rev"]
    fixture = git(rub, "rev-parse", "HEAD:third_party/bash")
    historic = git(rub, "rev-parse", "764b9dde:third_party/bash")
    tree = git(bash, "rev-parse", "HEAD:tests")
    assert git(bash, "rev-parse", "HEAD") == fixture
    assert git(bash, "rev-parse", historic + ":tests") == tree
    assert not git(bash, "status", "--porcelain", "--", "tests")
    print("Niubash", git(root, "rev-parse", "HEAD"))
    print("Rubash", pin["rubash_version"], pin["rubash_rev"])
    print("Bash", fixture, "historical", historic, "shared tests tree", tree)

    tests = bash / "tests"
    files = {p.name for p in tests.iterdir() if p.is_file() and not p.is_symlink()}
    suites = {f for f in files if f.endswith(".tests")}
    raw = {f for f in files if f.startswith("run-")}
    excluded = {"run-all", "run-minimal", "run-gprof"}
    runners = raw - excluded
    print("Top-level", len(suites), "suites,", len(raw), "run-*,", len(runners), "selected")
    print("Excluded", sorted(raw & excluded), "absent", sorted(excluded - raw))
    print("Nested", sorted(str(p.relative_to(tests)) for p in tests.rglob("*")
                           if p.parent != tests and p.is_file()
                           and (p.match("*.tests") or p.match("run-*"))))

    baseline = (rub / "scripts/true-baseline.sh").read_text()
    gate = (root / "scripts/run-bash-upstream-with-niubash.sh").read_text()
    ls = next(s for s in baseline.splitlines() if "SUITES=$(cd " in s)
    find = re.search(r"^mapfile -t RUNNERS .*?^\)$", gate, re.M | re.S)[0]
    rub_names = selector(ls + '\nprintf "%s\\n" $SUITES', TESTS_SRC=str(tests))
    niu_names = selector(find + '\nprintf "%s\\n" "${RUNNERS[@]}"', BASH_TEST_DIR=str(tests))
    assert sorted(x + ".tests" for x in rub_names) == sorted(suites)
    assert niu_names == sorted(runners)
    assert 'count_diff_env "$w/gnu.out" "$w/rb.out"' in baseline
    ledger = (rub / "README.md").read_text()
    section = ledger.split("clean suites by name", 1)[1].split("</details>", 1)[0]
    clean = re.findall(r"`([\w-]+)`", section)
    assert sorted(clean + ["nameref"]) == sorted(rub_names)
    print("Both selectors agree. Ledger clean names", len(clean), "plus nameref")
    matching = {r for r in runners if r[4:] + ".tests" in suites}
    print("Same stems", len(matching), "unmatched suites",
          sorted(suites - {r[4:] + ".tests" for r in matching}))
    records = {}
    by_input = Counter()
    kinds = Counter()
    for r in niu_names:
        inputs = calls((tests / r).read_text())
        assert set(inputs) <= files
        by_input.update(inputs)
        if r in matching:
            assert inputs == [r[4:] + ".tests"]
            kind = "direct"
        elif set(inputs) <= suites:
            kind = "rename" if len(inputs) == 1 else "combined"
        else:
            assert len(inputs) == 1 and inputs[0] not in suites
            kind = "extra"
        kinds[kind] += 1
        delta = 1 - len(set(inputs) & suites)
        records[r] = (kind, inputs, delta)
        if kind != "direct":
            print(r, *inputs, f"{delta:+d}")
    assert {k for k in by_input if k.endswith(".tests")} == suites
    assert all(n == 1 for n in by_input.values())
    assert len(suites) + sum(row[2] for row in records.values()) == len(runners)
    print("Inputs", len(by_input), dict(kinds))
    return records, pin, fixture


def documentation(root, records, pin, fixture):
    path = Path("docs/planning/bash-upstream-local.md")
    doc = (root / path).read_text()
    # This heading uses only ASCII words, spaces, digits and a slash.
    anchors = [re.sub(r"[^a-z0-9 -]", "", h.lower()).replace(" ", "-")
               for h in re.findall(r"^## (.*)$", doc, re.M)]
    checks = {}
    for name in ["README.md", "README-zh.md"]:
        line = next(s for s in (root / name).read_text().splitlines()
                    if s.startswith("- ") and "83/83" in s)
        links = re.findall(r"\(" + re.escape(str(path)) + r"#([^)]+)\)", line)
        checks[name] = len(links) == 1 and anchors.count(links[0]) == 1 and "86" in line
    matrix = (root / "docs/src/rubash-bash-compat-matrix.md").read_text()
    row = next(s for s in matrix.splitlines() if s.startswith("| GNU Bash upstream local gate"))
    checks["matrix_both"] = "83/83" in row and "86/86" in row
    checks["gate_target"] = "Total: 86\nPassed: 86\nFailed: 0" in doc
    checks["focus_scope"] = "focused invocation counts only" in doc
    checks["source_links"] = (
        f"unixwin/rubash/blob/{pin['rubash_rev']}/scripts/true-baseline.sh)" in doc
        and f"bash-source-mirror/tree/{fixture}/tests)" in doc
        and "(../../scripts/run-bash-upstream-with-niubash.sh)" in doc
        and ((root / path).parent / "../../scripts/run-bash-upstream-with-niubash.sh").is_file())
    expected = {r: (args, n) for r, (kind, args, n) in records.items() if kind != "direct"}
    found = {}
    for line in doc.splitlines():
        if line.startswith("| `run-"):
            runner, *args = re.findall(r"`([^`]+)`", line)
            assert runner not in found
            cells = line.strip("|").split("|")
            delta = int(cells[2].strip().replace("−", "-")) if len(cells) == 3 else None
            found[runner] = (args, delta)
    checks["table"] = found == expected
    checks["direct"] = f"{len(records) - len(expected)} names match directly" in doc
    print("Documented exceptional runners (including prose)",
          sorted(r for r in expected if f"`{r}`" in doc))
    print("Table rows", len(found), "with exact inputs and deltas",
          sum(v == expected.get(k) for k, v in found.items()))
    print("Document checks", checks)
    return all(checks.values())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bash", type=Path, help="external Bash mirror checkout")
    parser.add_argument("--require-map", action="store_true")
    opt = parser.parse_args()
    cwd = Path.cwd()
    records, pin, fixture = inventory(cwd, opt.bash.resolve())
    complete = documentation(cwd, records, pin, fixture)
    size = sp.check_output(["python3", "scripts/count_code_size.py", "--json"])
    print("Main bucket", json.loads(size)["main_bucket"])
    if opt.require_map and not complete:
        raise SystemExit("incomplete documentation")
