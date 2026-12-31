"""Print Markdown case tables from the recorded observations."""
import argparse
import json
from pathlib import Path

from battery import DOC, EDITOR, GNU, HERE
from verify import load, verify

SECTIONS = {"D": "Discovery and inventory", "O": "Load order and startup",
            "C": "Commands and registration", "F": "Failure and recovery",
            "E": "Environment", "T": "Interactive completion", "R": "Restarts and activation"}


def label(ref):
    if ref in (GNU, EDITOR):
        return GNU + (" / Readline 0x0802 (string 8.1)" if ref == EDITOR else "")
    assert ref.startswith(DOC)
    labels = []
    for item in ref.removeprefix(DOC).split(" + "):
        if item.startswith("niu "):
            labels.append(item)
        else:
            path, lines = item.split(":")
            first = lines.split(",")[0].replace("-", "-L")
            labels.append(f"[{Path(path).name} L{lines}](../{path}#L{first})")
    return "UNCALIBRATED niubash 1.5.10 " + " + ".join(labels)


def brief(r, side):
    terms, outputs, other = [], [], []
    for check in r["checks"]:
        x = check[side]
        name = check["field"]
        if name.startswith("plugin ") and name.endswith(" success"):
            if not x:
                other.append("refusal")
        elif name == "PTY records and exit":
            terms.append(json.dumps(x["records"]) + " / " + str(x["exit"]))
        elif isinstance(x, dict) and "stdout" in x:
            err = " + stderr" if x["stderr"] else ""
            if r["id"].startswith("F06") and x["stderr"]:
                tail = x["stderr"].split("syntax error: ")[-1].strip().replace(chr(96), "'")
                err += " (" + tail + ")"
            outputs.append(json.dumps(x["stdout"]) + err + " / " + str(x["exit"]))
        elif name == "candidates printed":
            terms[-1] += " list " + json.dumps(x)
        elif name == "name, tag, selected":
            other.append(", ".join(a[0] + " " + a[1].split(" —")[0] for a in x))
        else:
            other.append(name + " " + json.dumps(x, ensure_ascii=False))
    detail = " → ".join(terms) or ", ".join(outputs or other)
    detail = detail.replace(r["environment"]["HOME"] + "/.niubash/sources", "$SRC")
    detail = detail.replace(r["cwd"], "$CASE")
    return "`" + detail.replace("|", r"\|") + "`"


def table(rows, folder):
    print("| Record | Probe | Niubash observation | UNCALIBRATED reference | Verdict |")
    print("|---|---|---|---|---|")
    for key, r in rows.items():
        obs = brief(r, "niu")
        verdict = r["verdict"]
        if verdict == "DIVERGENCE":
            obs += "<br>Ref " + brief(r, "reference")
            verdict = "**" + verdict + "**"
        link = f"[{key}]({HERE.name}/{folder}/{key}.json)"
        if any("combined" in s for s in r["steps"]):
            link += " PTY"
        name = r["title"]
        if "parent" in r:
            kind = key.split("-")[1]
            name = {"direct": "Source bare if directly", "empty": "Empty plugin", "if": "Plugin containing only if",
                    "entry": "Manager fingerprint only", "wild": "Same body as ordinary file",
                    "key": "COMP_KEY alone", "type": "COMP_TYPE alone", "literal": "Literal reply 9",
                    "plain": "Without opening quote", "quote": "Opening double quote, one-letter word",
                    "tabs1": "One Tab", "tabs2": "Two Tabs", "tabs3": "Three Tabs"}[kind]
        print(f"| {link} | {name} | {obs} | {label(r['reference'])} | {verdict} |")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", nargs="?", type=Path, default=HERE)
    args = parser.parse_args()
    rows = load(args.root / "runs")
    reduced = load(args.root / "reduced")
    verify(rows, reduced)
    for prefix, name in SECTIONS.items():
        print(f"### {name}\n")
        table({k: v for k, v in rows.items() if k.startswith(prefix)}, "runs")
        print()
    print("### Reduced runs and controls\n")
    table(reduced, "reduced")


if __name__ == "__main__":
    main()
