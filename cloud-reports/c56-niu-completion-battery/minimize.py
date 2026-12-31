"""Hand reductions. Replay each distinct witness, keeping its original IDs."""
from pathlib import Path
import argparse
import json
from runner import HERE, record
from cases import SHOW, IGNORE

minis = []


def keep(parents, title, text, setup="", files=(), cols=80, tabs=1, env=None, inputrc=None):
    ids = parents.split()
    c = dict(id="m" + ids[0], parents=ids, title=title, files=files)
    if ids[0].startswith("B"):
        c["script"] = text
    else:
        c.update(type=text, setup=setup, cols=cols, tabs=tabs, env=env or {})
        if inputrc:
            c["inputrc"] = inputrc
    minis.append(c)


keep("B08", "Filter keeps the exact current word", "compgen -W 'a ab' -X '&' a")
keep("B22", "Glob disjoint from current word", "compgen -G a b", files=["a"])
keep("B25", "Warning prefix only", "f(){ COMPREPLY=(x); }; compgen -F f")
keep("B34", "Extra fullquote field", "complete -f q;compopt q")

# When neither editor finds a match the only differing observation is BEL.
keep("T03 T10 T11 O13 O22 O23 C18 C20 R24 R25", "Unmatched argument, no spec needed", "q ")
keep("T04", "Unmatched command", "qf")
keys = "f(){ echo $COMP_TYPE $COMP_KEY > ../calls; COMPREPLY=(x); }; complete -F f q"
keep("T06 T07 R07", "Tab identifiers, no previous arguments needed", "q ", keys)
keep("T21", "Retry leaves status 124", "q ", "f(){ complete -W a q; return 124; }; complete -F f q")
keep("T24", "Equals loses left side and key IDs differ", "q a=b", keys)
keep("T25", "Completion leaves status one", "q ", "f(){ COMPREPLY=(x); return 1; }; complete -F f q")
keep("T26", "Callback count on second Tab", "q ",
     "f(){ echo x >> ../calls; COMPREPLY=(a b); }; complete -F f q", tabs=2)


def grid(ids, title, words="a b", cols=80, bind=SHOW, opts="", **kwargs):
    setup = (bind + "; " if bind else "") + "complete " + opts + "-W '" + words + "' q"
    keep(ids, title, "q ", setup, cols=cols, **kwargs)


# Keep narrow/wide boundaries, relevant settings and glyph classes as applicable.
grid("L01", "Default ambiguity", bind="")
grid("L02", "Default common prefix", "xa xb", bind="")
grid("L03", "Cycle versus relist", bind="", tabs=2)
grid("L04", "Narrow wrapping", "a b cccc", 18)
grid("L05", "Exact width boundary", "a b cccc d", 24)
grid("L06", "Just past boundary", "a b cccc d", 25)
grid("L07", "Different row count", "a b cccc d e f g", 38)
grid("L08", "Wide padding", cols=90)
grid("L09", "Common prefix with immediate list", "xa xb", 48)
grid("L10", "Horizontal order", "aa bb cccc dd ee ff", 25,
     SHOW+"; bind 'set print-completions-horizontally on'")
grid("L11", "Column cap", "a b cccc d", bind=SHOW+"; bind 'set completion-display-width 19'")
grid("L12", "Unmodified-only setting", bind="bind 'set show-all-if-unmodified on'")
grid("L13", "Unsorted order", "b a", opts="-o nosort ")
grid("L14", "Wide glyph", "a 一", 23)
grid("L15", "Combining mark", "a ccccc e\u0301", 21)
grid("L16", "Multibyte glyph", "a b ccccc π", 24)
grid("L17", "Abbreviated prefix", "abcda abcdb", 38,
     SHOW+"; bind 'set completion-prefix-display-length 3'")
gnu = dict(NIU_COMPLETION_STYLE="gnu")
grid("L18 L23", "GNU style, missing first list", env=gnu)
grid("L19", "GNU style, second list placement", bind="", tabs=2, env=gnu)
grid("L20", "Cycle setting", env=dict(NIU_COMPLETION_INTERACTION="cycle"))
keep("L21", "Directory marker with one file", "q ", SHOW, ["b/", "a"])
keep("L22", "Basenames in directory", "q d/", SHOW, ["d/a", "d/b/"])
grid("L24", "Insert setting", env=dict(NIU_COMPLETION_INTERACTION="insert"))
grid("L25", "Startup setting, GNU style", bind="", env=gnu, inputrc="set show-all-if-ambiguous on")

for parent, title, name in [("P16", "Comma after opening brace", "a{,"),
                            ("P21", "Colon", "a:"), ("P22", "Equals", "a=")]:
    keep(parent, title, "q a", files=[name])
keep("P35 O18", "Leading hyphen inhibits file", "q -", files=["-a"])
keep("O04", "Ambiguous switches", "q -", "complete -W '-a -b' q")
keep("O07", "Missing suffix", "q a", "complete -S = -W a q")
keep("O08", "Missing prefix", "q a", "complete -P - -W a q")
keep("O12", "Word list loses left side of equals", "q a=b", "complete -W b q")
keep("O15", "File action loses left side of equals", "q a=b", "complete -f q", ["b"])
keep("O20", "Native version switch", "ls --v")
keep("O21", "Native help switch", "printf --h")
keep("C01 C02 C05 C12 C13 C19 C23", "File folding even without settings", "q a", files=["A"])
keep("C09", "Two casings", "q a", IGNORE+"; "+SHOW, ["A", "ab"])
keep("C10", "Accent case pair", "q é", IGNORE, ["É"])
keep("C11", "Dash and underscore", "q a-", IGNORE+"; bind 'set completion-map-case on'", ["a_"])
keep("C14", "Word list folding", "q a", IGNORE+"; complete -W A q")
keep("C22", "Startup folding on a word list", "q a", "complete -W A q", inputrc="set completion-ignore-case on")
keep("C15", "Switch folding", "q -a", IGNORE+"; complete -W -A q")
keep("R17", "Clobber dispatches function instead of file", "q >| a",
     "f(){ echo x > ../calls; COMPREPLY=(x); }; complete -F f q", ["aa"])


def load_rows(path):
    return [json.loads(line) for line in path.read_text().splitlines()]


def check(full, small):
    originals = {r["case"]["id"]: r for r in full if r["verdict"] == "DIVERGENCE"}
    mapping = {}
    for r in small:
        m = r["case"]
        for key in m["parents"]:
            assert key not in mapping
            mapping[key] = r
            source = originals[key]
            assert r["reference"] == source["reference"]
            assert r["differences"] == source["differences"], (key, r["differences"], source["differences"])
            for side in ["niu", "bash"]:
                assert r[side]["status"] == source[side]["status"], key
                for a, b in zip(r[side].get("frames", []), source[side].get("frames", []), strict=True):
                    assert (a["bells"], bool(a["rows"])) == (b["bells"], bool(b["rows"])), key
    assert mapping.keys() == originals.keys(), originals.keys() - mapping.keys()
    return mapping


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("directory", type=Path)
    parser.add_argument("--full", type=Path, default=HERE / "runs.jsonl")
    parser.add_argument("--jobs", type=int, default=6)
    args = parser.parse_args()
    record(minis, args.directory, args.jobs)
    check(load_rows(args.full), load_rows(args.directory / "runs.jsonl"))
