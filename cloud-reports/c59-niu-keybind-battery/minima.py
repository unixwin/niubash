"""Hand reductions for the observed differences. Use run.py via python3 -B minima.py OUT."""
from cases import CASES, D, E, END, ESC, PLAY, START, VI, X, line

BASE = {c["id"]: c for c in CASES}
MIN = []


def keep(key, reason, **changes):
    c = dict(BASE[key], **changes)
    c["title"] = reason
    MIN.append(c)


def keys(key, reason, *turns, **changes):
    keep(key, reason, turns=list(turns), **changes)


# Atomic interface calls. Comparing a filter or pipeline alone would discard
# the stream or status of the builtin. The report also identifies a witness line.
for k in "B01 B02 B05 B10 B17 B18 B19 B22 B23 B25 B28".split():
    keep(k, "One bind invocation with the queried function, map or dump flag.")
keep("B35", "One widget and one listing suffice. No replacement needed.",
     script="""bind -x '"g":x'; bind -X""")
keep("B38", "One mode selection and its query retain both the warning and the displayed key.")
keep("B39", "No prior vi selection or function name needed.", script="set -o emacs; bind -X")
keep("B43", "Drop the assignment. The default variable dump already differs.", script="bind -v")
keys("E10", "Only a hyphen and a letter before the kill.", line("q -x", "\x17"))
keys("E29", "One byte on each side of quoted Tab exposes the argument boundary.",
     line("q a", "\x16", "\t", "b"))
a, ab = line("q a"), line("q ab")
keys("H06", "One hit and a one-letter query.", a, line("\x12", "a"))
keys("H07", "Two hits keep the repeat meaningful. No intervening miss.", a, ab, line("\x12", "a", "\x12"))
keys("H08", "One hit and a one-letter draft distinguish abort from recall.",
     a, line("q b", "\x12", "a", "\x07"))
keys("H14", "One entry and one prefix byte before PageUp.", a, line("q", E+"[5~"))
keys("H20", "One hit via the alternate key.", a, line("\x07", "a"))
keys("H21", "One entry. Send slash and a single query byte together.",
     a, line(ESC, "/a", "\r"))
keys("H22", "Two hits. Reverse twice then change direction and leave search.",
     a, ab, line("\x12", "a", "\x12", "\x14", "\x05"))
g = r"""bind '"\C-g": "x"'"""
keys("M11", "Record one expansion of a one-byte macro and play once.",
     line("q ", START, "\x07", END, PLAY), setup=[g])
for k in ("P09", "P21"):
    keys(k, "One chord, no timeout override. Retain the measured gap condition.",
         line("q ", BASE[k]["turns"][0][1], "z"), setup=[BASE[k]["setup"][-1]])
for k in ("P10", "P20"):
    keys(k, "Keep only the two overlapping sequences. Preserve write boundaries.",
         BASE[k]["turns"][0], setup=BASE[k]["setup"][-2:])
keys("P15", "Default timeout. No insertion needed to see a literal b.",
     line("q a", (E, 700), "b"), setup=[])
for k in ("R07", "R08", "R23"):
    keys(k, "One removal and one insertion on a one-letter operand.",
         BASE[k]["turns"][0], line("q a", "\x02", "X"))
keys("R18", "Drop the Emacs assignment to isolate vi insertion of C-g.",
     line("q ", "\x07"), setup=list(VI))
keys("R21", "Remove the else branch. Keep the single Bash conditional.",
     line("q ", "\x07"), inputrc='$if Bash\n"\\C-g": "A"\n$endif\n')
for k in ("R22", "R25"):
    keys(k, "One letter followed by DEL exposes whether it was removed.",
         line("q a", "\x7f"))
keys("R24", "Listing a single short widget suffices without executing it.",
     line("bind -X"), setup=["""bind -x '"g":x'"""])
for k in ("V22", "V25"):
    keys(k, "Only the typed variable change, one operand and Escape x.",
         BASE[k]["turns"][0], line("q a", ESC, "x"))
read = """read -e -p 'I9> ' {}v; q "$v" """
keys("I06", "Empty read, one key, one-byte expansion.", line("\x07"), setup=[g],
     read=read.format("").strip())
keys("I07", "One initial character and one inserted character.",
     line("\x07", "Z"), setup=[D], read=read.format("-i a ").strip())
keys("I08", "One initial character and Escape x.", line(ESC, "x"),
     read=read.format("-i a ").strip())

if __name__ == "__main__":
    import run
    run.main(MIN)
