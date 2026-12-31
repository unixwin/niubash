"""Each PTY turn is a list of (bytes as Latin-1, pause in ms), then implicit CR."""
CASES = []


def batch(key, title, script, inputrc=""):
    CASES.append(dict(id=key, title=title, script=script, inputrc=inputrc))


def line(*parts):
    return [[p, 70] if isinstance(p, str) else list(p) for p in parts]


def live(key, title, *turns, setup=(), inputrc=""):
    CASES.append(dict(id=key, title=title, turns=list(turns), setup=list(setup), inputrc=inputrc))


# Query concrete keys as well as the bind interface's dump and mutation paths.
for i, command in enumerate((
    "beginning-of-line", "end-of-line", "backward-char", "forward-char",
    "backward-word", "delete-char", "yank", "undo", "reverse-search-history",
    "history-search-backward", "history-substring-search-forward",
    "start-kbd-macro", "end-kbd-macro", "call-last-kbd-macro",
    "vi-movement-mode", "no-such-editor-action",
), 1):
    batch(f"B{i:02}", "query " + command, "bind -q " + command)
for i, (opt, title) in enumerate((
    ("-p", "re-readable functions"), ("-P", "human-readable functions"),
    ("-l", "function names"), ("-s", "re-readable macros"), ("-S", "human-readable macros"),
    ("-v", "re-readable variables"), ("-V", "human-readable variables"),
    ("-X", "initial shell commands"),
), 17):
    batch(f"B{i:02}", title, "bind " + opt)
batch("B25", "vi insertion map", "bind -m vi-insert -q vi-movement-mode")
batch("B26", "vi command alias", "bind -m vi-command -q vi-insertion-mode")
batch("B27", "Emacs control-X submap", "bind -m emacs-ctlx -q start-kbd-macro")
batch("B28", "Emacs Meta submap", "bind -m emacs-meta -q backward-word")
batch("B29", "invalid map", "bind -m badmap -q yank")
batch("B30", "unbind function", "bind -u yank; bind -q yank")
batch("B31", "unbind key", r"bind -r '\C-y'; bind -q yank")
batch("B32", "remove one of two invocations", r"""bind '"\C-g": yank'; bind -r '\C-y'; bind -q yank""")
batch("B33", "overwrite function with macro", r"""bind '"\C-y": "pop"'; bind -q yank; bind -s""")
batch("B34", "print escaped macro", r"""bind '"\C-xp": "x\C-by"'; bind -S""")
batch("B35", "replace shell command", r"""bind -x '"\C-xq":echo X'; bind -x '"\C-xq":echo Y'; bind -X""")
batch("B36", "remove shell command", r"""bind -x '"\C-xq":echo X'; bind -r '\C-xq'; bind -X""")
batch("B37", "isolate Emacs from vi", r"""bind -m vi-insert '"\C-g": yank'; bind -m emacs -q yank""")
batch("B38", "select vi and query default map", "set -o vi; bind -q vi-movement-mode")
batch("B39", "switch back from vi", "set -o vi; set -o emacs; bind -q yank")
batch("B40", "unknown function on assignment", r"""bind '"\C-g": nonexistent-widget'""")
batch("B41", "load macro via file", "bind -f keys; bind -s", '"xy": "mint"\n')
batch("B42", "load comment and function via file", "bind -f keys; bind -q yank", '# test\n"z": yank\n')
batch("B43", "variable change and dump", "bind 'set keyseq-timeout 175'; bind -v")
batch("B44", "missing bindings file", "bind -f absent-file")
batch("B45", "multi-key override on vi motion map", r"""bind -m vi-move '"gh": yank'; bind -m vi-move -q yank""")
batch("B46", "function replaces macro", r"""bind '"\C-g": "X"'; bind '"\C-g": yank'; bind -s""")
batch("B47", "macro in Meta map", r"""bind -m emacs-meta '"p": "o"'; bind -m emacs-meta -s""")
batch("B48", "read -e with a here-string", r"""read -e -r v <<< 'flat'; printf '[%s]\n' "$v" """.strip())

# Default Emacs map, without explicitly enabling Emacs in the rc.
E = "\x1b"
X = "\x18"
for i, (title, parts) in enumerate((
    ("C-b insert before last", ("q kiln", "\x02", "i")),
    ("C-f restore cursor", ("q abc", "\x02\x02", "\x06", "X")),
    ("C-a insert command prefix", ("ash", "\x01", "q ")),
    ("C-e return to tail", ("q bay", "\x01", "\x05", "s")),
    ("C-d delete under cursor", ("q iris", "\x02", "\x04")),
    ("DEL erase previous", ("q a7", "\x7f")),
    ("C-h erase previous", ("q a7", "\x08")),
    ("C-k kill suffix", ("q hedges", "\x02\x02", "\x0b")),
    ("C-u kill prefix", ("weed", "\x02", "\x15", "q ")),
    ("C-w remove whitespace-delimited word", ("q on blue-ink", "\x17", "dry")),
    ("C-y restore word", ("q wax", "\x17", "hot-", "\x19")),
    ("C-t swap at end", ("q od", "\x14")),
    ("C-t swap in middle", ("q abcd", "\x02\x02", "\x14")),
    ("C-_ undo erase", ("q abc", "\x7f", "\x1f")),
    ("C-x C-u undo transpose", ("q dog", "\x14", X+"\x15")),
    ("M-b move back over word", ("q sun ray", E+"b", "X")),
    ("M-f advance a word", ("q sun ray", "\x01", E+"f", E+"f", "X")),
    ("M-d kill word forward", ("q sun ray", E+"b", E+"d")),
    ("M-DEL kill word backward", ("q blue-ink", E+"\x7f", "sky")),
    ("M-u uppercase word", ("q sKy", E+"b", E+"u")),
    ("M-l lowercase word", ("q RED", E+"b", E+"l")),
    ("M-c capitalize word", ("q tREE", E+"b", E+"c")),
    ("M-t transpose words", ("q sea foam", E+"t")),
    ("M-3 repeat insertion", ("q ", E+"3", "z")),
    ("numeric backward char", ("q abcd", E+"3", "\x02", "T")),
    ("M-backslash delete spaces", ("q a   ", E+"\\", "b")),
    ("kill and yank before tail", ("q seed", "\x02\x02", "\x0b", "X", "\x19")),
    ("C-l redraw with point preserved", ("q wide", "\x02", "\x0c", "n")),
    ("quoted Tab", ("q a", "\x16", "\t", "b")),
    ("CSI left and right", ("q ab", E+"[D", E+"[D", E+"[C", "i")),
    ("CSI delete", ("q axb", "\x02\x02", E+"[3~")),
    ("CSI Home", ("oak", E+"[H", "q ")),
    ("CSI End", ("q elm", "\x01", E+"[F", "s")),
    ("C-x C-x exchange with mark", ("q abc", "\x00", "xy", X+X, "Z")),
    ("C-y then M-y rotate kills", ("q red", "\x17", "tan", "\x17", "\x19", E+"y")),
), 1):
    live(f"E{i:02}", title, line(*parts))

# Give a standalone Escape time to leave insertion mode. Fast Escape cases are P.
ESC = (E, 800)
VI = ("set -o vi",)
for i, (title, text, operation) in enumerate((
    ("Escape then x", "q bolt", "x"),
    ("h then i", "q bolt", "hiZ"),
    ("append at end", "q ash", "hA!"),
    ("0 then w into insert", "q blue", "0wiZ"),
    ("b then insert", "q red sun", "biZ"),
    ("delete to end", "q west", "hhD"),
    ("replace character", "q red", "rX"),
    ("substitute", "q mat", "hsO"),
    ("toggle case", "q ink", "~"),
    ("delete and undo", "q ice", "xu"),
    ("change from word start", "q red fox", "bcwNEW"),
    ("counted deletion", "q waves", "hh2x"),
    ("delete whole line and re-enter insert", "q old", "ddiq new"),
    ("paste deleted character", "q oak", "xP"),
    ("find backward then append", "q radio", "FraX"),
    ("insert at start", "owl", "Iq "),
    ("move to end then append", "q tall", "0$aZ"),
    ("replace mode", "q lima", "hhRox"),
), 1):
    live(f"V{i:02}", title, line(text, ESC, operation), setup=VI)
live("V19", "typed vi switch", line("set -o vi"), line("q gate", ESC, "x"))
live("V20", "vi to Emacs at next prompt", line("set -o emacs"), line("q open", "\x02", "X"), setup=VI)
live("V21", "vi to Emacs then vi again", line("set -o emacs"), line("set -o vi"),
     line("q iris", ESC, "x"), setup=VI)
live("V22", "select vi with bind variable", line("bind 'set editing-mode vi'"), line("q pad", ESC, "x"))
live("V23", "insert state resets between lines", line("q glass", ESC, "x"), line("q home"), setup=VI)
live("V24", "vi by inputrc", line("q field", ESC, "x"), inputrc="set editing-mode vi\n")

# Seed actual commands through the same PTY, including prefix and non-prefix hits.
OLD, MID, NEW = line("q pea1"), line("q red pea2"), line("q sky")
PREV = r"""bind '"\C-g": history-search-backward'"""
NEXT = r"""bind '"\C-t": history-search-forward'"""
SUB = r"""bind '"\C-g": history-substring-search-backward'"""
live("H01", "previous history at tail", OLD, MID, line("\x10", "X"))
live("H02", "next after two previous", OLD, NEW, line("\x10", "\x10", "\x0e"))
live("H03", "up/down recover draft", OLD, line("q now", E+"[A", E+"[B"))
live("H04", "oldest via M-less", OLD, NEW, line(E+"<"))
live("H05", "end via M-greater", OLD, NEW, line("q now", E+"<", E+">"))
live("H06", "C-r substring then accept", OLD, MID, NEW, line("\x12", "pea"))
live("H07", "C-r repeat same query", OLD, MID, NEW, line("\x12", "pea", "\x12"))
live("H08", "C-g abort incremental search", OLD, line("q draft", "\x12", "pea", "\x07"))
live("H09", "C-e leave search and append", OLD, NEW, line("\x12", "pea", "\x05", "X"))
live("H10", "prefix search skips infix", OLD, MID, NEW, line("q pe", "\x07"), setup=(PREV,))
live("H11", "forward prefix after two hits", OLD, line("q pea2"), NEW,
     line("q pe", "\x07", "\x07", "\x14"), setup=(PREV, NEXT))
live("H12", "substring binding", OLD, MID, NEW, line("pea", "\x07"), setup=(SUB,))
live("H13", "unmatched history prefix", OLD, line("q z", "\x07"), setup=(PREV,))
live("H14", "default PageUp prefix", OLD, NEW, line("q p", E+"[5~"))
live("H15", "vi k previous", OLD, NEW, line(ESC, "k"), setup=VI)
live("H16", "vi j after kk", OLD, NEW, line(ESC, "kkj"), setup=VI)
live("H17", "vi slash search", OLD, NEW, line(ESC, "/", "pea", "\r"), setup=VI)
live("H18", "last argument with M-dot", MID, line("q ", E+"."))
live("H19", "M-p non-incremental search", OLD, NEW, line(E+"p", "pea", "\r"))
live("H20", "rebound reverse search", OLD, NEW, line("\x07", "pea"), setup=(r"""bind '"\C-g": reverse-search-history'""",))

START, END, PLAY = X+"(", X+")", X+"e"
live("M01", "record and call", line("q ", START, "ab", END, PLAY))
live("M02", "two calls", line("q ", START, "k", END, PLAY, PLAY))
live("M03", "play on next line", line("q ", START, "X", END), line("q v", PLAY))
live("M04", "record movement and insert", line("q ab", START, "\x02", "Z", END, PLAY))
live("M05", "record transpose", line("q ab", START, "\x14", END, "z", PLAY))
live("M06", "record backward delete", line("q abc", START, "\x7f", END, PLAY))
live("M07", "replace last recording", line("q ", START, "r", END, START, "s", END, PLAY))
live("M08", "numeric call count", line("q ", START, "d", END, E+"3", PLAY))
live("M09", "call before recording", line("q empty", PLAY, "X"))
live("M10", "rebind call-last-kbd-macro", line("q ", START, "A", END, "\x07"),
     setup=(r"""bind '"\C-g": call-last-kbd-macro'""",))
live("M11", "record macro expansion", line("q ", START, "\x07", END, PLAY),
     setup=(r"""bind '"\C-g": "fox"'""",))
live("M12", "custom recorder endpoints", line("q ", "\x07", "G", "\x14", PLAY),
     setup=(r"""bind '"\C-g": start-kbd-macro'""", r"""bind '"\C-t": end-kbd-macro'"""))

# Overlapping macro keys, pure prefixes, and Escape ambiguity. Distinct gaps.
SHORT = """bind '"j": "S"'"""
LONG = """bind '"jk": "L"'"""
def timeout(ms):
    return f"bind 'set keyseq-timeout {ms}'"


for i, (ms, gap) in enumerate(((250, 30), (250, 600), (100, 300), (900, 300), (0, 700)), 1):
    live(f"P{i:02}", f"j or jk, timeout {ms} ms, gap {gap} ms",
         line("q ", ("j", gap), "k"), setup=(timeout(ms), SHORT, LONG))
live("P06", "prefix and suffix in one write", line("q ", "jk"), setup=(SHORT, LONG))
live("P07", "fallback on wrong suffix", line("q ", ("j", 30), "t"), setup=(SHORT, LONG))
live("P08", "long then short assignment", line("q ", ("j", 40), "k"), setup=(LONG, SHORT))
live("P09", "C-x only as prefix beyond timeout", line("q ", (X, 600), "z"),
     setup=(timeout(150), r"""bind '"\C-xz": "G"'"""))
live("P10", "three-byte binding in chunks", line("q ", ("j", 40), ("k", 40), "l"),
     setup=(timeout(250), SHORT, LONG, """bind '"jkl": "T"'"""))
live("P11", "vi fast Escape-b", line("q red", (E, 40), "biX"), setup=VI+(timeout(300),))
live("P12", "vi slow Escape-b", line("q red", (E, 750), "biX"), setup=VI+(timeout(300),))
live("P13", "vi short timeout before b", line("q red", (E, 280), "biX"), setup=VI+(timeout(100),))
live("P14", "vi long timeout before b", line("q red", (E, 280), "biX"), setup=VI+(timeout(900),))
live("P15", "Emacs delayed Meta prefix", line("q red", (E, 700), "bX"), setup=(timeout(100),))
live("P16", "inputrc sets ambiguous timeout", line("q ", ("j", 400), "k"),
     inputrc='set keyseq-timeout 120\n"j": "S"\n"jk": "L"\n')

G = r"""bind '"\C-g": "red"'"""
D = r"""bind '"\C-g": backward-char'"""
UN = r"""bind -r '\C-g'"""
live("R01", "literal macro in rc", line("q x", "\x07"), setup=(G,))
live("R02", "function in rc", line("q ab", "\x07", "x"), setup=(D,))
live("R03", "function bound at prompt", line(D), line("q ab", "\x07", "X"))
live("R04", "macro replaces function live", line(G), line("q ", "\x07"), setup=(D,))
live("R05", "function replaces macro live", line(D), line("q ab", "\x07", "X"), setup=(G,))
live("R06", "remove macro live", line(UN), line("q r", "\x07", "s"), setup=(G,))
live("R07", "remove default C-b", line(r"bind -r '\C-b'"), line("q ab", "\x02", "X"))
live("R08", "unbind backward-char", line("bind -u backward-char"), line("q ab", "\x02", "X"))
live("R09", "redefine C-b as forward-char", line("q ab", E+"[D", "\x02", "X"),
     setup=(r"""bind '"\C-b": forward-char'""",))
live("R10", "macro with embedded motion", line("q ", "\x07"), setup=(r"""bind '"\C-g": "ab\C-bZ"'""",))
live("R11", "macro invoking another macro", line("q ", "\x14"), setup=(G, r"""bind '"\C-t": "\C-g"'"""))
live("R12", "bind -x replaces entire buffer", line("q old", ("\x07", 300)),
     setup=(r"""bind -x '"\C-g":READLINE_LINE="q new"'""",))
live("R13", "bind -x moves point", line("q ab", "\x07", "X"),
     setup=(r"""bind -x '"\C-g":READLINE_POINT=2'""",))
live("R14", "bind -x reads current point", line("q ab", "\x02", ("\x07", 300)),
     setup=(r"""bind -x '"\C-g":READLINE_LINE="q $READLINE_POINT"'""",))
live("R15", "bind -x on C-x chord", line("q x", (X+"g", 300)),
     setup=(r"""bind -x '"\C-xg":READLINE_LINE+=Y'""",))
live("R16", "vi insert-specific macro", line("q x", "\x07"),
     setup=VI+(r"""bind -m vi-insert '"\C-g": "V"'""",))
live("R17", "vi command-specific function", line("q xy", ESC, "z"),
     setup=VI+("""bind -m vi-command '"z": delete-char'""",))
live("R18", "Emacs-specific macro in vi", line("q x", "\x07"),
     setup=(r"""bind -m emacs '"\C-g": "E"'""",)+VI)
live("R19", "read macro from INPUTRC", line("q ", "\x07"), inputrc='"\\C-g": "R"\n')
live("R20", "reload file with bind -f", line("bind -f keys"), line("q xy", "\x07", "X"),
     inputrc='"\\C-g": backward-char\n', setup=(G,))
live("R21", "conditional Bash inputrc", line("q ", "\x07"),
     inputrc='$if Bash\n"\\C-g": "A"\n$else\n"\\C-g": "B"\n$endif\n')
live("R22", "rebind DEL to backward-char", line("q oak", "\x7f", "Z"),
     setup=(r"""bind '"\C-?": backward-char'""",))

batch("B49", "isolate keyseq-timeout readback",
      """bind 'set keyseq-timeout 175'; bind -v | grep '^set keyseq-timeout '""")
live("H21", "vi slash and query in one write", OLD, NEW, line(ESC, "/pea", "\r"), setup=VI)
live("H22", "rebound forward search after repeat", OLD, MID, NEW,
     line("\x12", "pea", "\x12", "\x14", "\x05", "Z"),
     setup=(r"""bind '"\C-t": forward-search-history'""",))
live("H23", "substring forward after backward", OLD, MID, NEW,
     line("pea", "\x07", "\x07", "\x14"),
     setup=(SUB, r"""bind '"\C-t": history-substring-search-forward'"""))
live("M13", "record two separate inserts", line("q ", START, "a", "b", END, PLAY))
live("P17", "C-x chord within timeout", line("q ", (X, 30), "z"),
     setup=(timeout(150), r"""bind '"\C-xz": "G"'"""))
live("P18", "Emacs fast Meta prefix", line("q red", (E, 30), "bX"), setup=(timeout(100),))
live("P19", "three-byte binding alone", line("q ", "j", "k", "l"),
     setup=("""bind '"jkl": "T"'""",))
live("P20", "three-byte binding one write with shorter alternatives", line("q ", "jkl"),
     setup=(timeout(250), SHORT, LONG, """bind '"jkl": "T"'"""))
live("R23", "query after live removal, then try key", line(r"bind -r '\C-b'"),
     line("bind -q backward-char"), line("q a", "\x02", "X"))
live("R24", "display shell widget before use", line("bind -X"), line("q a", ("\x07", 300)),
     setup=(r"""bind -x '"\C-g":READLINE_LINE+=X'""",))
for i, (title, seed, keys, setup) in enumerate((
    ("move inside initial text", "ab", ["\x02", "Z"], ()),
    ("transpose", "ab", ["\x14"], ()),
    ("kill and yank", "word", ["\x17", "hot-", "\x19"], ()),
    ("Meta-b before word", "abc", [E+"b", "Z"], ()),
    ("delete forward", "ab", ["\x02", "\x04"], ()),
    ("macro on C-g", "", ["x", "\x07"], (G,)),
    ("rebound backward-char", "ab", ["\x07", "Z"], (D,)),
    ("vi escape and delete", "abc", [ESC, "x"], VI),
), 1):
    live(f"I{i:02}", "read -e " + title, line(*keys), setup=setup)
    initial = " -i " + seed if seed else ""
    CASES[-1]["read"] = f"read -e -r -p 'I9> '{initial} v; q \\"$v\\""

# Controls for map, removal, terminal key, and gap effects.
live("V25", "read back bind-selected editing mode then edit",
     line("bind 'set editing-mode vi'"), line("bind -v | grep '^set editing-mode '"),
     line("q lamp", ESC, "x"))
live("H24", "explicit PageUp prefix", OLD, NEW, line("q p", E+"[5~"),
     setup=(r"""bind '"\e[5~": history-search-backward'""",))
live("P21", "C-x chord past default timeout", line("q ", (X, 700), "z"),
     setup=(r"""bind '"\C-xz": "G"'""",))
live("R25", "rebind DEL with hex notation", line("q oak", "\x7f", "Z"),
     setup=(r"""bind '"\x7f": backward-char'""",))

CASES.sort(key=lambda c: c["id"])
