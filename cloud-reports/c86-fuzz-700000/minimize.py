"""Exhaust the C86 reduction grammar, with argv, environment and fixtures held fixed."""
import argparse
from collections import Counter
from itertools import product
import json
from multiprocessing import Pool

from run import HERE, REFERENCE, cases, run

DEST = HERE / "minimized.jsonl"
DASH = "--: command not found"
UNBOUND = "!: unbound variable"
# Original leaves and their permitted compact spellings. Keep the observed variable.
ATOMS = {
    "${R-no}": ["$R", "${R-}", "${R-no}"],
    "$0": ["$0"],
    "${BASH_ARGV0-}": ["$BASH_ARGV0", "${BASH_ARGV0-}"],
    "$SHLVL": ["$SHLVL"],
    "${!#}": ["${!#}"],
    "$LINENO": ["$LINENO", "`echo $LINENO`", "$(echo $LINENO)"],
    "${BASH_SOURCE[0]-}": ["$BASH_SOURCE", "${BASH_SOURCE[0]-}"],
    "$-": ["$-"],
}


def diagnostics(row):
    return DASH in row["niu"]["stderr"], UNBOUND in row["bash"]["stderr"]


def payload_diff(case, row):
    """For choosing reductions only. The verdict always uses both entire raw streams."""
    n, b = row["niu"], row["bash"]
    out, err = n["stdout"], n["stderr"]
    other = b["stderr"]
    if case["route"] == "pty-input":
        prefix = "Niubash 1.5.10\np> "
        assert out.startswith(prefix) and other.startswith("p> ")
        out = out[len(prefix):]
        other = other[3:]
    if case["route"] == "pty-file" and "exit" in case["script"]:
        err = err.removesuffix("exit\n").removesuffix("logout\n")
    return out != b["stdout"], err != other


def isolate(case, row):
    """Re-run the original grammar with each candidate leaf left live in turn."""
    target = payload_diff(case, row)
    if not any(target):
        return []
    live = []
    for leaf in ATOMS:
        if leaf not in case["script"]:
            continue
        source = case["script"]
        for token in ATOMS:
            if token != leaf:
                source = source.replace(token, "z")
        probe = dict(case, script=source)
        if any(payload_diff(probe, run(probe))):
            live.append(leaf)
    assert live, case["seed"]
    return live


def candidates(case, row, live):
    yield ""
    dash, unbound = diagnostics(row)
    if unbound:
        yield from ["${!#}", ": ${!#}", "echo ${!#}", ":`${!#}`", "echo ${!#}|cat"]
    elif dash:
        yield from ["echo", "! echo", "echo;exit 7", "echo;exit 23"]
    elif case["route"] == "pty-input" and not live:
        yield "exit\n"
    else:
        ending = ""
        if case["route"] == "pty-input":
            ending = ";exit\n"  # keep one prompt
        if case["route"] == "pty-file" and "exit" in case["script"]:
            yield "exit"
            ending = ";exit"
        if not live:
            return
        out, err = payload_diff(case, row)
        for words in product(*(ATOMS[k] for k in live)):
            for sep in ("", " "):
                emit = "echo " + sep.join(words)
                commands = ([emit] if out else []) + ([emit + ">&2"] if err else [])
                body = ";".join(commands) + ending
                yield body
                if "$LINENO" in live:
                    yield "\n" + body


def size(s):
    return len(s.encode()), s


def same(case, orig, probe, result, live):
    if orig["different"] != result["different"] or diagnostics(orig) != diagnostics(result):
        return False
    for side in ("niu", "bash"):
        if "status" in orig["different"] and result[side]["status"] != orig[side]["status"]:
            return False
        messages = ["unbound variable", "command not found"]
        if case["route"] == "pty-file" and "stderr" in orig["different"]:
            messages += ["exit\n", "logout\n"]
        for msg in messages:
            if (msg in orig[side]["stderr"]) != (msg in result[side]["stderr"]):
                return False
    if live:
        if not probe["script"] or probe["script"] == "exit":
            return False
        if payload_diff(case, orig) != payload_diff(probe, result):
            return False
        # A divergent field must still change the result on its own.
        if len(live) > 1:
            for leaf in live:
                single = isolate_word(probe, leaf)
                if not any(payload_diff(single, run(single))):
                    return False
    return True


def isolate_word(probe, leaf):
    source = probe["script"]
    for other, spellings in ATOMS.items():
        if other != leaf:
            for word in sorted(spellings, key=len, reverse=True):
                source = source.replace(word, "")
    return dict(probe, script=source)


def shorter(case, live, script):
    """Also try individual fields when the full witness needs multiple observations."""
    if not live:
        return None
    options = set()
    for k in live:
        for word in ATOMS[k]:
            options.add("echo " + word)
    if any(k in live for k in ("${BASH_ARGV0-}", "${!#}")):
        # Accept the $0 shorthand alone only if it yields the very same bytes.
        options.add("echo $0")
    for small in sorted(options, key=size):
        if len(small) >= len(script):
            break
        result = run(dict(case, script=small))
        if result["different"] != ["stdout"] or any(diagnostics(result)):
            continue
        if any(r["stderr"] for r in (result["niu"], result["bash"])):
            continue
        if small == "echo $0" and "$0" not in live:
            if not any(result == run(dict(case, script="echo " + ATOMS[k][0]))
                       for k in ("${BASH_ARGV0-}", "${!#}") if k in live):
                continue
        return dict(script=small, result=result)
    return None


def minimize(item):
    case, orig = item
    diag = diagnostics(orig)
    live = [] if any(diag) else isolate(case, orig)
    trigger = None
    for count, script in enumerate(sorted(set(candidates(case, orig, live)), key=size), 1):
        probe = dict(case, script=script)
        result = run(probe)
        if result["verdict"] == "MATCH":
            continue
        replay = dict(script=script, result=result)
        if trigger is None and diagnostics(result) == diag and (
                any(diag) or case["route"] == "pty-input" or script == "exit"):
            trigger = replay
        if same(case, orig, probe, result, live):
            assert size(script)[0] < size(case["script"])[0]
            if trigger is None:
                trigger = shorter(case, live, script)
            return dict(seed=case["seed"], fields=live, candidates_tested=count,
                        **replay, shorter_trigger=trigger if trigger != replay else None)
    raise AssertionError((case["seed"], live, orig))


def replay(item):
    case, saved = item
    for probe in [saved, saved["shorter_trigger"]]:
        if probe is not None:
            actual = run(dict(case, script=probe["script"]))
            if actual != probe["result"] or actual["verdict"] != "DIVERGENCE":
                raise AssertionError((case["seed"], probe, actual))
    return saved


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--check", action="store_true", help="replay all recorded minima")
    parser.add_argument("--seed", type=int, help="print the complete fixture and replay its minima")
    args = parser.parse_args()
    inputs = cases()
    rows = [json.loads(line) for line in (HERE / "results.jsonl").read_bytes().splitlines()]
    assert all(c["seed"] == r["seed"] and r["reference"] == REFERENCE
               for c, r in zip(inputs, rows, strict=True))
    work = [(c, r) for c, r in zip(inputs, rows) if r["verdict"] == "DIVERGENCE"]
    check = args.check or args.seed is not None
    if check:
        saved = [json.loads(line) for line in DEST.read_bytes().splitlines()]
        for (c, r), s in zip(work, saved, strict=True):
            assert c["seed"] == s["seed"]
            if args.seed is None or c["seed"] == args.seed:
                assert same(c, r, dict(c, script=s["script"]), s["result"], s["fields"])
        work = [(c, s) for (c, _), s in zip(work, saved)]
    print(REFERENCE, flush=True)
    if args.seed is not None:
        for c, s in work:
            if c["seed"] == args.seed:
                print(json.dumps(dict(fixture=c, minimum=replay((c, s))), indent=2))
                return
        parser.error("expected a divergent seed")
    with Pool(args.jobs) as pool:
        results = pool.map(replay if check else minimize, work, chunksize=3)
    if not check:
        DEST.write_text("".join(json.dumps(r) + "\n" for r in results))
    print(len(results), "replayed" if check else "minimized")
    print(Counter(r["script"] for r in results))
    print(sum(bool(r["shorter_trigger"]) for r in results), "shorter triggers")


if __name__ == "__main__":
    main()
