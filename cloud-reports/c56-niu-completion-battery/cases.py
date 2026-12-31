"""C56 inputs. Every row gets a new working directory, rc, home, and shell."""
cases = []


def add(group, title, **data):
    num = 1 + sum(c["id"][0] == group for c in cases)
    cases.append(dict(id=f"{group}{num:02d}", title=title, **data))


def batch(title, script, *files):
    add("B", title, script=script, files=files)


def tab(group, title, text, setup="", files=(), cols=80, tabs=1, env=None):
    add(group, title, type=text, setup=setup, files=files, cols=cols, tabs=tabs, env=env or {})


batch("Word list, prefix and order", "compgen -W 'hush hemp halo iris' -- h")
batch("Word list with no match", "compgen -W 'hush hemp' -- xyz")
batch("Repeat a candidate", "compgen -W 'zip zap zip' -- z")
batch("Expand a variable in the list", "v='ash elm'; compgen -W '$v oak' -- e")
batch("Preserve quoted space", """compgen -W '"two dots" tile' -- tw""")
batch("Negative filter", "compgen -W 'j.o j.c k.c' -X '*.o' -- j")
batch("Inverted filter", "compgen -W 'red react read' -X '!*d' -- re")
batch("Substitute current word in filter", "compgen -W 'pig pine pink' -X '&g' -- pi")
batch("Decorate matches", "compgen -P '--' -S '=' -W 'host hour' -- ho")
batch("Terminator before a long option", "compgen -W '--read --redo -r' -- --re")
batch("Shell options", "compgen -A setopt -- pipef")
batch("Shopt names", "compgen -A shopt -- nocase")
batch("Enabled builtin names", "compgen -A enabled -- compl")
batch("Reserved word", "compgen -A keyword -- esa")
batch("Completion function action", "zz_fir(){ :; }; compgen -A function -- zz_f")
batch("Completion alias action", "alias zz_log=echo; compgen -A alias -- zz_l")
batch("Variable including unexported", "ZZ_C56=ivy; compgen -v -- ZZ_C")
batch("Exported only", "ZZ_LOCAL=a; export ZZ_PUBLIC=b; compgen -e -- ZZ_")
batch("File name includes spaces", "compgen -f -- fr", "frame of mind", "frost/")
batch("Directory only with metacharacter", "compgen -d -- arc", "arch[2]/", "archive")
batch("Explicit dot", "compgen -f -- .fog", ".fog bank")
batch("Glob action and disjoint word", "compgen -G '*.dat' -- miss", "bank.dat", "ash.txt")
batch("Fallback file generator", "compgen -o default -W zero -- lu", "lunar")
batch("Additional directories", "compgen -o plusdirs -W bed -- be", "beam/")
batch("Noninteractive function generator", "f(){ COMPREPLY=(opal); }; compgen -F f -- o")
batch("Inspect command registration", "complete -W 'oak elm' -o nospace forge; complete -p forge")
batch("Replace a registration", "complete -W one q; complete -A directory q; complete -p q")
batch("Remove one, retain another", "complete -W two q r; complete -r q; complete -p r")
batch("Inspect empty-line specification", "complete -E -W init; complete -p -E")
batch("Inspect default specification", "complete -D -A file; complete -p -D")
batch("Inspect initial-word specification", "complete -I -W init; complete -p -I")
batch("Mutate completion flags", "complete -W ore q; compopt -o nosort q; complete -p q")
batch("Cancel nospace", "complete -o nospace -W ore q; compopt +o nospace q; complete -p q")
batch("Query complete options", "complete -o dirnames q; compopt q")
batch("No registration left", "complete -W one q; complete -r q; complete -p")
batch("Disabled progcomp still allows generation", "shopt -u progcomp; compgen -W 'red rue' -- ru")


# The callback writes once per invocation. No Enter is sent on the probed line.
CALL = r"""f(){ printf '%s\n' hit >> ../calls; COMPREPLY=(falcon); }; """
ARGS = r"""f(){ printf '<%s>\n' "$1" "$2" "$3" "$COMP_CWORD" "$COMP_LINE" "$COMP_POINT" "$COMP_TYPE" "$COMP_KEY" >> ../calls; COMPREPLY=(falcon); }; """
SPEC = CALL + "complete -F f q"
SHOW = "bind 'set show-all-if-ambiguous on'"
GNU = {"NIU_COMPLETION_STYLE": "gnu", "NIU_COMPLETION_INTERACTION": "insert"}


def trigger(title, line, spec=SPEC, **kw):
    tab("T", title, line, spec, **kw)


trigger("Named function on partial word", "q fa")
trigger("Named function on fresh argument", "q ")
trigger("Different command, no call", "r fa")
trigger("No trigger inside initial command", "qf", CALL + "complete -F f qflight")
trigger("Dispatch via basename", "./bin/q fa")
trigger("Callback arguments and editor variables", "q first fa", ARGS + "complete -F f q")
trigger("Previous word after quoted whitespace", "q 'red dot' fa", ARGS + "complete -F f q")
trigger("Callback may replace unrelated prefix", "q zz")
trigger("Nested function sets nospace", "q fa", CALL.replace("COMPREPLY", "compopt -o nospace; COMPREPLY") + "complete -F f q")
trigger("Function disabled with progcomp", "q fa", SPEC + "; shopt -u progcomp")
trigger("Remove named spec", "q fa", SPEC + "; complete -r q")
trigger("Default fallback", "zorb fa", CALL + "complete -D -F f")
trigger("Named spec outranks default", "q fa", CALL + "complete -D -F f; complete -W fable q")
trigger("Initial word handler", "fazz", CALL + "complete -I -F f")
trigger("Empty line handler", "", CALL + "complete -E -F f")
trigger("Assignment before command", "A=red q fa")
trigger("Alias expansion enabled for completion", "bird fa", "alias bird=q; shopt -s progcomp_alias; " + SPEC)
trigger("Completion command", "q fa", """complete -C 'echo falcon' q""")
trigger("Dynamic word list", "q fa", "v=fable; complete -W '$v' q; v=falcon")
trigger("Filter candidates before insertion", "q fa", "complete -X '*e' -W 'fable falcon' q")
trigger("Retry after replacing the spec", "q fa", """f(){ printf retry >> ../calls; complete -W falcon q; return 124; }; complete -F f q""")
trigger("Empty reply with file fallback", "q fa", "f(){ COMPREPLY=(); }; complete -F f -o default q", files=["fawn"])
trigger("Directory fallback", "q fa", "complete -W zero -o dirnames q", files=["farm/", "fawn"])


GRID = "na nb nccc nd ne nf ng"


def listing(title, width=80, words=GRID, prefix="n", bind=SHOW, env=None, tabs=1, opts=""):
    spec = f"complete {opts} -W '{words}' q".replace("  ", " ")
    tab("L", title, "q "+prefix, (bind+"; " if bind else "") + spec,
        cols=width, env=env, tabs=tabs)


listing("Defaults, no further common prefix", bind="")
listing("Defaults, longer shared prefix", words="north normal", bind="")
listing("Two Tabs, defaults", bind="", tabs=2)
listing("Show-all, narrow", 18)
listing("Show-all, exact multiple", 24)
listing("Show-all, one extra cell", 25)
listing("Show-all, medium", 38)
listing("Show-all, wide", 90)
listing("Show-all while extending common prefix", 48, "nomad normal north")
listing("Horizontal listing", 25, bind=SHOW+"; bind 'set print-completions-horizontally on'")
listing("Display width lower than PTY", 80, bind=SHOW+"; bind 'set completion-display-width 19'")
listing("List only if no extension", 44, bind="bind 'set show-all-if-unmodified on'")
listing("Disable sorting", 60, "nz na nc nx", opts="-o nosort")
listing("Wide CJK cells", 23, "n一 nme n二二 nxy n三")
listing("Combining acute accent", 21, "ne\u0301 nz nerez nx nété")
listing("Distinct byte and cell counts", 24, "nox naïve nœud nπ nÉ")
listing("Elide a long prefix", 38, "nimbus1 nimbus2 nimbus3", "nimbus",
        SHOW+"; bind 'set completion-prefix-display-length 3'")
listing("GNU style and insert interaction", 38, env=GNU)
listing("GNU style and insert, two Tabs", 38, bind="", env=GNU, tabs=2)
listing("No extension with cycle interaction", 46, env={"NIU_COMPLETION_INTERACTION": "cycle"})
tab("L", "Mixed directory and file suffixes", "echo gr", SHOW, ["green/", "grey", "grit/"], cols=36)
tab("L", "Basenames under directory", "echo bay/pa", SHOW,
    ["bay/pale blue", "bay/palm", "bay/path/"], cols=40)


def path(title, name, prefix="ke", cmd="echo"):
    tab("P", title, cmd+" "+prefix, files=[name])


for title, tail in [
    ("Embedded space", "y lime"), ("Two spaces", "y  lime"), ("Trailing space", "y "),
    ("Single quote", "y's"), ("Double quote", 'y"note'), ("Dollar", "y$ink"),
    ("Literal backslash", "y\\pad"), ("Backtick", "y"+chr(96)+"pad"),
    ("Semicolon", "y;pad"), ("Ampersand", "y&pad"), ("Bang", "y!pad"),
    ("Hash inside word", "y#pad"), ("Literal glob star", "y*.txt"), ("Question mark", "y?.txt"),
    ("Character class", "y[27]"), ("Brace pair", "y{a,b}"), ("Parentheses", "y(1)"),
    ("Vertical bar", "y|pipe"), ("Greater than", "y>out"), ("Less than", "y<in"),
    ("Colon", "y:note"), ("Equals", "y=note"), ("Comma", "y,note"),
    ("UTF-8 plus space", "y茶 room"), ("Directory with space", "y folder/"),
]:
    path(title, "ke"+tail)
path("Finish escaped basename", "key lime", r"key\ l")
path("Open double quote", "key lime", '"ke')
path("Open single quote", "key lime", "'ke")
path("Dollar inside double quote", "key$name", '"ke')
path("Apostrophe inside single quote", "key's note", "'ke")
path("Space in escaped parent", "key room/desk top", r"key\ room/de")
path("Space in quoted parent", "key room/desk top", '"key room/de')
path("Explicit relative path", "key lime", "./ke")
path("Hidden file with space", ".key lime", ".ke")
path("Leading dash", "--key lime", "--ke")
path("Leading hash after slash", "#key lime", "./#ke")
path("cd into directory with spaces", "key room/", "ke", "cd")


def option(title, text, setup, files=()):
    tab("O", title, text, setup, files)


FLAGS = "complete -W '--fetch --from --file= -F -v' q"
option("Unique long switch", "q --fe", FLAGS)
option("Unique short switch", "q -v", FLAGS)
option("Uppercase short switch", "q -F", FLAGS)
option("Ambiguous long switches", "q --f", FLAGS)
option("Complete an equals-terminated option", "q --fi", FLAGS)
option("Equals with nospace", "q --fi", FLAGS+"; compopt -o nospace q")
option("Attach a suffix", "q --ho", "complete -W '--host' -S = -o nospace q")
option("Attach a prefix", "q ve", "complete -P -- -W 'verbose dry' q")
option("After option terminator", "q -- --fe", FLAGS)
option("Exclude long switch", "q --f", "complete -W '--fetch --from' -X '*m' q")
option("Value separated by space", "q --mode am", "complete -W 'amber green' q")
option("Value following equals", "q --mode=am", "complete -W 'amber green' q")
option("Full token with equals", "q --mode=am", "complete -W '--mode=amber --mode=green' q")
option("Function examines previous option", "q -m vi",
       'f(){ if [[ $3 = -m ]]; then COMPREPLY=(violet); fi; }; complete -F f q')
option("Filename as option value", "q --file=ke", "complete -f q", ["key pad"])
option("Native set option name", "q pipef", "complete -A setopt q")
option("Native shopt name", "q nocaseg", "complete -A shopt q")
option("Unregistered switch with matching file", "q --fe", "", ["--fetch"])
option("Bare double dash, one candidate", "q --", "complete -W '--help' q")


IGNORE = "bind 'set completion-ignore-case on'"
OFF = "bind 'set completion-ignore-case off'"


def casefold(title, text, setting="", files=("Mango",)):
    tab("C", title, text, setting, files)


casefold("Default lower prefix", "echo ma")
casefold("Explicit off", "echo ma", OFF)
casefold("Explicit on", "echo ma", IGNORE)
casefold("Exact case when enabled", "echo Ma", IGNORE)
casefold("Turn on then off", "echo ma", IGNORE+"; "+OFF)
casefold("Turn off then on", "echo ma", OFF+"; "+IGNORE)
casefold("Fold uppercase input", "echo MA", IGNORE, ["mango"])
casefold("Fold in directory", "echo fruit/ma", IGNORE, ["fruit/Mango"])
casefold("Two differently cased matches", "echo ma", IGNORE+"; "+SHOW, ["Mango", "maple"])
casefold("Non-ASCII initial", "echo é", IGNORE, ["Éclair"])
casefold("Dash versus underscore", "echo ma-", IGNORE+"; bind 'set completion-map-case on'", ["ma_go"])
casefold("nocaseglob alone", "echo ma", "shopt -s nocaseglob")
casefold("nocasematch alone", "echo ma", "shopt -s nocasematch")
casefold("Folding against word list", "q ma", IGNORE+"; complete -W Mango q", [])
casefold("Folding against option", "q --fe", IGNORE+"; complete -W --Fetch q", [])
casefold("Folding against file action", "q ma", IGNORE+"; complete -f q")
casefold("Folding against shell function name", "mangoz", IGNORE+"; MangoZoom(){ :; }", [])
casefold("Word list with nocasematch", "q ma", "shopt -s nocasematch; complete -W Mango q", [])


def context(title, text, setup=SPEC, files=()):
    tab("R", title, text, setup, files)


context("Command after spaced pipe", "echo a | zzpi", "zzpipe(){ :; }")
context("Command after tight pipe", "echo a|zzpi", "zzpipe(){ :; }")
context("Command after stderr pipe", "echo a |& zzpi", "zzpipe(){ :; }")
context("Function trigger after pipe", "echo a | q fa")
context("Function trigger after tight pipe", "echo a|q fa")
context("Function trigger after stderr pipe", "echo a |& q fa")
context("Arguments relative to pipeline segment", "echo a | q fa", ARGS + "complete -F f q")
context("Option after pipe", "echo a | q --fe", FLAGS)
context("Quoted pipe remains data", "q 'a|b' fa")
context("Escaped pipe remains data", r"q a\|b fa")
for label, op in [("Output", "> "), ("Attached output", ">"), ("Append", ">> "),
                  ("Input", "< "), ("Attached input", "<"), ("Read-write", "<> "),
                  ("Clobber", ">| "), ("Both streams", "&> "), ("Stderr", "2>"),
                  ("Numbered append", "3>>"), ("Here-string", "<<< ")]:
    context(label + " target with active spec", "q "+op+"fa", files=["farm land"])
context("Argument after input file", "q < in fa", files=["in"])
context("Argument after output file", "q > out fa")
context("Argument after fd duplication", "q 2>&1 fa")
context("Redirection before command", ">out q fa")
context("File completion on pipe right", "echo a | cat < fa", "", ["farm land"])
context("Quoted target", 'echo a > "fa', "", ["farm land"])
context("Escaped target", r"echo a >> farm\ l", "", ["farm land"])
context("Two redirects and a directory", "q <in > fo", files=["in", "forest/"])


# Follow-ups isolate startup configuration, native commands and callback status.
trigger("Previous word at equals sign", "q --fl=fa", ARGS + "complete -F f q")
trigger("Successful function with return one", "q fa", CALL.replace(");", "); return 1;") + "complete -F f q")
trigger("Trigger on second Tab", "q fa", CALL.replace("(falcon)", "(falcon fable)") + "complete -F f q", tabs=2)
listing("GNU style with default interaction", 38, env={"NIU_COMPLETION_STYLE": "gnu"})
listing("Insert with default style", 38, env={"NIU_COMPLETION_INTERACTION": "insert"})
listing("Startup show-all in insert mode", 38, bind="", env=GNU)
cases[-1]["inputrc"] = "set show-all-if-ambiguous on"
option("No spec, ls long option", "ls --vers", "")
option("No spec, builtin help", "printf --hel", "")
option("No spec, set option", "set -o pipef", "")
option("No spec, shopt option", "shopt -s nocaseg", "")
for state in ["off", "on"]:
    casefold("Startup folding " + state, "echo ma")
    cases[-1]["inputrc"] = "set completion-ignore-case " + state
    casefold("Startup folding " + state + " on word list", "q ma", "complete -W Mango q", [])
    cases[-1]["inputrc"] = "set completion-ignore-case " + state
casefold("Override startup on with bind off", "echo ma", OFF)
cases[-1]["inputrc"] = "set completion-ignore-case on"
casefold("Override startup off with bind on", "echo ma", IGNORE)
cases[-1]["inputrc"] = "set completion-ignore-case off"
