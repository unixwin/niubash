"""Rerun smaller witnesses and neighboring controls in independent homes."""
import argparse
import json
from pathlib import Path
import tempfile

from provenance import embedded_versions

from battery import CASES, PROMPT, RC, ROOT, Trial, marks
from cases import listing


def eof(c, text, direct=False):
    if direct:
        c.put("x", text)
        c.pair(source=". ./x", manual=". ./x")
    else:
        c.add({"x.sh": text})
        c.enable("p/x.sh")
        c.pair()


def manager(c, name, composure=False):
    files = {name: "echo '@57|x'\n"}
    if composure:
        files["lib/composure.bash"] = ""
    c.add(files)
    c.put(RC, PROMPT)
    c.snapshot()
    result = c.tty(["-i"], [])
    c.check("startup records", marks(result["pty"]), [])
    c.check("exit", result["exit"], 0)


def reply(c, var):
    c.wild('i(){ echo "@57|$1"; }\nf(){ COMPREPLY=(' + var + '); }\ncomplete -F f i')
    c.interactive("i \t")


def quote(c, prefix):
    c.wild('i(){ echo "@57|$(history 1)"; }\ncomplete -W x i')
    c.interactive("i " + prefix + "\t")


def repeat(c, n):
    c.wild('i(){ echo "@57|$1"; }\ncomplete -W "qx qy" i')
    c.interactive("i " + "\t" * n)
    listing(c, ["qx", "qy"])


def reductions(emit):
    emit("F06", "if", eof, "if")
    emit("F06", "direct", eof, "if", True)
    emit("F06", "empty", eof, "")
    for key, name in [("R08", "oh-my-bash.sh"), ("R09", "bash_it.sh"), ("R10", "bash_completion")]:
        emit(key, "entry", manager, name, key == "R09")
        # Remove one necessary fingerprint. Keep an installable wild script.
        emit(key, "wild", manager, name if key == "R09" else "x.sh")
    emit("T15", "key", reply, "$COMP_KEY")
    emit("T15", "type", reply, "$COMP_TYPE")
    emit("T15", "literal", reply, "9")
    emit("T25", "quote", quote, '"')
    emit("T25", "plain", quote, "")
    for n in [1, 2, 3]:
        emit("T29", f"tabs{n}", repeat, n)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    embedded_versions()  # Refuse to mislabel a different embedded editor.
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=ROOT.parent, prefix="c57-reduced-") as folder:
        def emit(parent, name, fn, *inputs):
            key = parent + "-" + name
            c = Trial(Path(folder) / key, key, CASES[parent][0], CASES[parent][1])
            fn(c, *inputs)
            result = c.finish()
            result["parent"] = parent
            (args.out / (key + ".json")).write_text(json.dumps(result, indent=2) + "\n")
            print(key, result["verdict"], result["checks"][-2:], flush=True)
        reductions(emit)


if __name__ == "__main__":
    main()
