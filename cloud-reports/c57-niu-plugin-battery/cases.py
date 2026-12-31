"""C57 stimuli. All plugin trees, startup files and manager stand-ins are local."""
import json
import re

from battery import (ACT, ADV, EDITOR, ENV, GNU, GUIDE, LOADER, MANUAL, MOD, PLUG,
                     PROMPT, QUICK, RC, SOURCES, SPEC, START, SWITCH, case)

INVENTORY = QUICK + ":15-41,67-73"
WILD = MOD + "descriptors_enumerate.rs:48-61,89-110,161-166"
UI = PLUG + ":171-178,198-200"
OMB = {"oh-my-bash.sh": ":", "plugins/rain/rain.plugin.sh": ":",
       "themes/storm/storm.theme.sh": ":", "completions/sand.completion.sh": ":",
       "aliases/cloud.aliases.sh": ":"}
BIT = {"bash_it.sh": ":", "lib/composure.bash": ":", "plugins/available/air.plugin.bash": ":"}
BC = {"bash_completion": ":"}


@case("D01", "Empty home has no installed sources", INVENTORY)
def empty(c):
    c.check("inventory", c.inventory(), [])


@case("D02", "Discover advertises managers without installing", ADV)
def discover(c):
    before = sorted(str(p) for p in c.home.rglob("*"))
    s = c.plugin("discover")["stdout"]
    c.check("catalog names", all(x in s for x in ("bash-it", "oh-my-bash", "bash-completion")), True)
    c.check("home entries", sorted(str(p) for p in c.home.rglob("*")), before)


@case("D03", "Discover reports installed snapshot read-only", ADV)
def installed(c):
    c.wild("echo readme")
    before = {str(p): p.read_bytes() for p in c.home.rglob("*") if p.is_file()}
    out = c.plugin("discover", "--verbose")["stdout"]
    c.check("ready source", "ready p " in out, True)
    c.check("unchanged files", before == {str(p): p.read_bytes() for p in c.home.rglob("*")
                                          if p.is_file()}, True)


def assets(c, files, expected):
    c.add(files)
    items = c.inventory()[0]["assets"]
    c.check("name, tag, selected", [[x["asset"]["name"], x["asset"]["tag"], x["enabled"]]
                                    for x in items], [[path, tag, False] for path, tag in expected])


tag = "installer/test-like — review before sourcing"
for num, title, files, expected in [
    (4, "Nested scripts, same basename and unrelated text",
     {"n/a.sh": ":", "a.sh": ":", "b.bash": ":", "readme.txt": ":"},
     [("a.sh", "fragment"), ("b.bash", "fragment"), ("n/a.sh", "fragment")]),
    (5, "Shebang script versus source fragment", {"run.sh": "#!/bin/bash\n:", "lib.bash": ":"},
     [("lib.bash", "fragment"), ("run.sh", "script")]),
    (6, "Installer and test files remain visible", {"tests/ok.sh": ":", "install.sh": "#!/bin/sh"},
     [("install.sh", tag), ("tests/ok.sh", tag)]),
    (7, "Visible extensionless shebang versus README and hidden entry",
     {"color": "#!/bin/sh\n:", "README": "notes", ".hidden": "#!/bin/sh\n:", "other.sh": ":"},
     [("color", "script"), ("other.sh", "fragment")]),
    (8, "Space and Unicode in tree-relative asset names",
     {"kit v2/red leaf.sh": ":", "niña.bash": ":"},
     [("niña.bash", "fragment"), ("kit v2/red leaf.sh", "fragment")]),
]:
    case(f"D{num:02}", title, INVENTORY + " + " + WILD,
         lambda c, f=files, e=expected: assets(c, f, e))


@case("D09", "Reject tree without a sourceable file", GUIDE + ":257-258")
def no_script(c):
    r = c.add({"guide.txt": "echo ignored"}, ok=False)
    c.check("diagnosis", "no sourceable" in r["stderr"], True)
    c.check("installation", c.inventory(), [])


@case("D10", "Explicit id and local snapshot independent of original", INVENTORY + " + niu plugin --help (add)")
def custom(c):
    c.add({"set.sh": "echo old"}, "sample", "--id", "cobalt")
    c.put("sample/set.sh", "echo changed")
    c.check("id", c.inventory()[0]["status"]["id"], "cobalt")
    c.check("installed bytes", c.get(SOURCES + "/cobalt/set.sh"), "echo old")


@case("D11", "Single local file with explicit id", INVENTORY + " + niu plugin --help (add)")
def single(c):
    c.put("one.sh", "echo 1")
    c.plugin("add", str(c.root / "one.sh"), "--id", "one")
    c.check("candidate names", [x["asset"]["name"] for x in c.inventory()[0]["assets"]], ["one.sh"])


def adapter(c, tree, kind):
    c.add(tree)
    state = c.inventory()[0]["status"]
    c.check("adapter", state["adapter"], kind)
    c.check("install id", state["id"], "p" if kind in ("file", "bpkg") else kind)


for num, title, tree, kind in [
    (12, "OMB entry takes precedence over loose scripts", OMB, "oh-my-bash"),
    (13, "Complete Bash-it fingerprint", BIT, "bash-it"),
    (14, "Bash-it without composure falls back to file", {"bash_it.sh": ":"}, "file"),
    (15, "bash_completion without a suffix", BC, "bash-completion"),
    (16, "bpkg.json uses array-valued scripts", {"bpkg.json": '{"scripts":["start.sh"]}',
                                                "start.sh": ":", "other.sh": ":"}, "bpkg"),
    (17, "package.json scripts array", {"package.json": '{"scripts":["task.bash"]}',
                                        "task.bash": ":"}, "bpkg"),
    (18, "npm scripts object leaves wild files", {"package.json": '{"scripts":{"test":"ok"}}',
                                                 "task.sh": ":"}, "file"),
]:
    case(f"D{num}", title, INVENTORY, lambda c, t=tree, k=kind: adapter(c, t, k))


@case("D19", "OMB distinguishes alias, completion, plugin and theme", GUIDE + ":18-22,42-55 + " + INVENTORY)
def omb_types(c):
    c.add(OMB)
    row = c.inventory()[0]
    c.check("kinds", {a["asset"]["name"]: a["asset"]["kind"] for a in row["assets"]},
            {"rain": "plugin", "storm": "theme", "sand": "completion", "cloud": "alias"})


@case("D20", "No implicit entry when enabling an entire wild tree", GUIDE + ":267-269")
def whole(c):
    c.add({"one.sh": ":", "two.sh": ":"})
    r = c.plugin("enable", "p", ok=False)
    c.check("selection advice", "pick one" in r["stderr"], True)


@case("D21", "Ambiguous unqualified script across sources", INVENTORY)
def ambiguous(c):
    c.add({"one.sh": ":"}, "ocean")
    c.add({"one.sh": ":"}, "river")
    c.plugin("enable", "one.sh", ok=False)
    c.check("selections", [x["activated"] for x in c.inventory()], [False, False])


@case("D22", "Qualified choice resolves same-name collision", INVENTORY)
def qualified(c):
    c.add({"one.sh": ":"}, "ocean")
    c.add({"one.sh": ":"}, "river")
    c.enable("river/one.sh")
    c.check("selections", {x["status"]["id"]: x["activated"] for x in c.inventory()},
            {"ocean": False, "river": True})


@case("D23", "Duplicate declaration refusal", QUICK + ":34,117-118")
def duplicate(c):
    c.wild(":", False)
    r = c.plugin("add", str(c.root / "p"), ok=False)
    c.check("duplicate diagnostic", "already declared" in r["stderr"], True)


@case("D24", "Registered completion distinguished from other wild scripts", WILD)
def comp_asset(c):
    c.add({"tool.sh": "ink() { :; }", "paint.sh": "complete -F _paint ink"})
    c.check("kinds", {a["asset"]["name"]: a["asset"]["kind"] for a in c.inventory()[0]["assets"]},
            {"tool.sh": "plugin", "paint.sh": "completion"})


@case("D25", "UI refuses pipes and suggests CLI", UI)
def no_ui(c):
    err = c.plugin("ui", ok=False)["stderr"]
    c.check("repair", "interactive terminal" in err and "niu plugin enable" in err, True)


@case("D26", "Menu shows missing sources before ready ones", UI)
def menu(c):
    c.add({"x.sh": ":"}, "ice")
    c.add({"y.sh": ":"}, "wind")
    c.move(SOURCES + "/ice", "absent")
    r = c.tty(["plugin", "ui"], ["\x1b"], menu=True)
    text = re.sub(r"\x1b\[[0-9;]*m", "", r["pty"])
    order = [text.find(x) for x in ["Needs repair", "Installed & ready", "Recipes", "Collections", "Global"]]
    c.check("sections in order", min(order) >= 0 and order == sorted(order), True)
    c.check("repair and ready counts", [s.strip().endswith("[1]") for s in
            [line for line in text.splitlines()
             if "Needs repair" in line or "Installed & ready" in line]], [True, True])
    c.check("Esc status", r["exit"], 0)


@case("D27", "Open installed section and return with Esc", UI)
def row(c):
    c.add({"x.sh": ":"}, "tangerine")
    r = c.tty(["plugin", "ui"], ["j", "\r", "\x1b", "\x1b"], menu=True)
    c.check("installed row", "[ready] tangerine" in re.sub(r"\x1b\[[0-9;]*m", "", r["pty"]), True)
    c.check("exit", r["exit"], 0)


# Each pipe oracle sources just the installed file, independently of the loader.
def pipe(c, script, command, **kw):
    c.wild(script)
    c.pair(command, **kw)


def pipes(prefix, rows):
    for i, (title, script, command, *options) in enumerate(rows, 1):
        case(f"{prefix}{i:02}", title, GNU,
             lambda c, s=script, line=command, kw=options: pipe(c, s, line, **(kw[0] if kw else {})))


pipes("C", [
    ("Argument boundaries include blank and glob",
     r"""ink() { printf '%s\n' "$#" "$@"; }""", "ink 'two words' '' '*'"),
    ("Function name with a dash", 'wet-ink() { echo "ink:$1"; }', "wet-ink blue"),
    ("Function has nonzero final status", 'ink() { echo dry; return 19; }', "ink"),
    ("Function stderr independent of stdout", 'ink() { echo pen; echo stain >&2; }', "ink"),
    ("Pipeline consumes plugin output", 'ink() { echo cobalt; }', "ink | /usr/bin/tr a-z A-Z"),
    ("Nested helper and caller local", 'nib() { echo "$tone"; }\nink() { local tone=green; nib; }',
     'tone=gold; ink; echo "$tone"'),
    ("Command substitution isolates plugin state", 'ink() { ((n+=1)); echo "$n"; }',
     'n=3; echo "$(ink)"; echo "$n"'),
    ("Repeated calls mutate state", 'n=0\nink() { echo "$((++n))"; }', "ink; ink; ink"),
    ("Plugin export passed to child command", 'ink() { export DYE="$1"; /usr/bin/printenv DYE; }',
     "ink 'midnight blue'"),
    ("Input forwarded to function", 'ink() { IFS= read -r a; echo "<$a>"; }', "ink",
     {"stdin": b"  green\\leaf  \n"}),
    ("Alias installed with expand_aliases",
     "shopt -s expand_aliases\nalias ink='echo dye'", "ink blue"),
    ("Type and command lookup", "ink() { :; }", "type -t ink; command -v ink"),
    ("Function overrides a builtin", 'pwd() { echo "ink:$1"; }', "pwd tag; type -t pwd"),
    ("Unset exported plugin function", "ink() { :; }\nexport -f ink", "unset -f ink; type -t ink"),
    ("Chain after command failure", "ink() { return 23; }", "ink || echo retry:$?"),
    ("Source path at definition and call",
     'path=$BASH_SOURCE\nink() { echo "$path|${BASH_SOURCE[0]}"; }', "ink"),
    ("Array argument quoting", 'ink() { local a=("$@"); printf "[%s]\\n" "${a[@]}"; }',
     "ink 'x y' '*' ''"),
    ("Plugin registers a word list", "complete -W 'navy teal' ink", "complete -p ink"),
    ("Plugin replaces a compspec", "complete -W cyan ink\ncomplete -F _ink ink", "complete -p ink"),
    ("Removing one of two shared specs", "complete -W blue ink nib",
     "complete -r ink; complete -p nib; complete -p ink 2>/dev/null"),
    ("Function emits NUL-delimited records", r"""ink() { printf '%s\0' "$@"; }""", "ink a 'b c'"),
    ("Function installed by eval", """eval 'ink() { echo "tool:$1"; }'""", "ink pen"),
])


@case("C23", "Plugin loads sibling by source directory", GNU)
def sibling(c):
    c.add({"x.sh": '. "$(dirname "${BASH_SOURCE[0]}")/lib.bash"\n',
           "lib.bash": "ink() { echo nib; }\n"})
    c.enable("p/x.sh")
    c.pair("ink")


pipes("F", [
    ("Bare framework dependency missing", "_c57_require_module paper", ""),
    ("Explicit load failure preserves status", "echo damaged >&2\nreturn 37\necho unreachable", ""),
    ("Plugin ending with false", "false", ""),
    ("Partial definition survives return", "ink() { echo partial; }\nreturn 8\nink() { :; }",
     "echo status:$?; ink"),
    ("Plugin exit stops caller", "echo stop\nexit 29", "echo after"),
    ("Malformed conditional at EOF", "echo before\nif true; then\necho in", "echo after:$?"),
    ("Unmatched quote after export", "export SHADE=top\necho 'unfinished", 'echo "$?:$SHADE"'),
    ("Syntax error inside function definition", "ink() { ) ; }", "echo after:$?"),
    ("Missing sibling file", '. "$HOME/c57-absent.bash"', ""),
    ("Subshell exits while plugin continues", "(exit 11)\necho inner:$?", "echo outer:$?"),
    ("Errexit during plugin load", "false\necho reached", "echo tail", {"pre": "set -e\n"}),
    ("Nounset load error", 'echo "$C57_MISSING"', "echo tail", {"pre": "set -u\n"}),
    ("Invalid completion option", "complete -Q ink", ""),
    ("Missing framework helper followed by a command",
     "_c57_missing\nink() { echo recovered; }", "ink"),
])


@case("F15", "Failed load followed by healthy plugin at real startup", EDITOR)
def partial(c):
    c.add({"bad.sh": 'echo "@57|bad"\nreturn 4\n', "good.sh": 'echo "@57|ok"\n'})
    c.enable("p/bad.sh", "p/good.sh")
    c.interactive('echo "@57""|live"', manual='. "$HOME/.niubash/sources/p/bad.sh"\n'
                                             '. "$HOME/.niubash/sources/p/good.sh"\n')


@case("F16", "Exit in enabled plugin preempts first prompt and rc", EDITOR)
def abort(c):
    c.wild('echo "@57|abort"\nexit 31')
    c.interactive("", early=True, rc='echo "@57|rc"\n')


@case("F17", "Missing installed tree silently skipped at startup", GUIDE + ":264-266")
def gone(c):
    c.wild('echo "@57|loaded"')
    c.move(SOURCES + "/p", "away")
    stream = c.interactive('echo "@57""|live"', ["live"])
    c.check("missing-file diagnostic", "No such file" in stream, False)


@case("F18", "Missing tree cannot enable", PLUG + ":190-191")
def broken(c):
    c.wild(":", False)
    c.move(SOURCES + "/p", "away")
    c.plugin("enable", "p/x.sh", ok=False)
    c.check("missing in listing", c.inventory()[0]["status"]["missing"], True)


@case("F19", "Invalid generated header blocked before rc", MOD + "loader.rs:37-41,341-349")
def invalid(c):
    c.wild('echo "@57|loaded"')
    c.put(LOADER, 'echo "@57|foreign"\n')
    data = c.interactive('echo "@57""|live"', ["live"])
    c.check("diagnosed", "failed validation" in data, True)


@case("F20", "Non-UTF8 loader diagnosed and skipped", MOD + "loader.rs:116-126,341-349")
def unreadable(c):
    c.wild('echo "@57|loaded"')
    c.put(LOADER, b"echo '@57|foreign'\n\xff")
    data = c.interactive('echo "@57""|live"', ["live"])
    c.check("diagnosed", "could not be read" in data, True)


LIVE = 'echo "@57""|live"'
STATE = 'echo "@57""|${COLOR-none}"'
ON = 'COLOR=jade'
ORDER = MOD + "assets_generation.rs:242-247 + " + ACT
POSIX = "docs/src/advanced-usage.md:94-109"
ONESHOT = "docs/src/advanced-usage.md:49-75"


@case("O01", "Reverse add order versus source id order", ORDER)
def reverse(c):
    for name in ("zeta", "beta", "alpha"):
        c.add({"x.sh": 'echo "@57|' + name + '"\n'}, name)
        c.enable(name + "/x.sh")
    c.interactive(LIVE, ["alpha", "beta", "zeta", "live"])


@case("O02", "Reverse file enable order versus explicit a, m, z sourcing", EDITOR)
def files_order(c):
    names = ["z.sh", "m/f.sh", "a.bash"]
    c.add({n: 'echo "@57|' + n + '"\n' for n in names})
    c.enable(*["p/" + n for n in names])
    c.interactive(LIVE, manual="".join('. "$HOME/.niubash/sources/p/' + n + '"\n'
                                      for n in ["a.bash", "m/f.sh", "z.sh"]))


@case("O03", "Lexical source order supplies a function to the next plugin", ORDER)
def dependent(c):
    c.add({"run.sh": 'first violet\n'}, "later")
    c.add({"first.sh": 'first() { echo "@57|$1"; }\n'}, "early")
    c.enable("later/run.sh", "early/first.sh")
    c.interactive(LIVE, ["violet", "live"])


@case("O04", "Same command in two sources, last definition wins", EDITOR)
def collision(c):
    for name in ["wax", "dye"]:
        c.add({"x.sh": 'ink() { echo "@57|' + name + '"; }\n'}, name)
        c.enable(name + "/x.sh")
    c.interactive("ink", manual='. "$HOME/.niubash/sources/dye/x.sh"\n. "$HOME/.niubash/sources/wax/x.sh"\n')


@case("O05", "User function overrides plugin definition", START)
def override(c):
    c.wild('ink() { echo "@57|plugin"; }\necho "@57|init"')
    c.interactive("ink", ["init", "rc"], rc='ink() { echo "@57|rc"; }\n')


@case("O06", "User alias overrides plugin alias", START)
def alias_override(c):
    c.wild("""alias ink='echo "@57|plugin"'\necho "@57|init" """)
    c.interactive("ink", ["init", "rc"], rc="""alias ink='echo "@57|rc"'\n""")


@case("O07", "Rc reads plugin export then replaces it", ACT)
def export_order(c):
    c.wild("export COLOR=jade")
    c.interactive(STATE, ["jade", "blue"], rc='echo "@57|$COLOR"\nexport COLOR=blue\n')


@case("O08", "POSIX startup loads plugin before ENV and skips rc", POSIX)
def posix(c):
    c.config(ENV=str(c.home / "env"))
    c.put("home/env", 'echo "@57|env:$COLOR"\nCOLOR=env\n' + PROMPT)
    c.wild(ON)
    c.interactive(STATE, ["env:jade", "env"], args=("--posix", "-i"), rc="COLOR=rc\n")


@case("O09", "POSIX login order across profile, plugin and ENV", POSIX)
def login(c):
    c.config(ENV=str(c.home / "env"))
    c.put("home/.profile", 'echo "@57|profile"\nCOLOR=profile\n')
    c.put("home/.bash_profile", 'echo "@57|profile"\nCOLOR=profile\n')
    c.put("home/env", 'echo "@57|env:$COLOR"\n' + PROMPT)
    c.wild('echo "@57|plugin:$COLOR"\n' + ON)
    c.interactive(STATE, ["profile", "plugin:profile", "env:jade", "jade"],
                  args=("--posix", "--login", "-i"), rc="COLOR=rc\n")


@case("O10", "A legacy managed block suppresses second execution", START)
def legacy(c):
    c.wild('echo "@57|body"')
    rc = '# >>> niu source p (managed by ${placeholder}) >>>\n'.replace(
        '${placeholder}', chr(96) + 'niu plugin enable/disable' + chr(96))
    c.interactive(LIVE, ["body", "live"], rc=rc + MANUAL + "# <<< niu source p <<<\n")


@case("O11", "Reconcile a changed manifest only on explicit sync", GUIDE + ":140-167 + " + ACT)
def explicit(c):
    c.wild(ON)
    spec = json.loads(c.get(SPEC))
    spec["sources"][0]["enable"] = []
    c.put(SPEC, json.dumps(spec))
    c.interactive(STATE, ["jade"])
    c.plugin("sync")
    c.interactive(STATE, ["none"])


@case("O12", "Repeat sync leaves loader byte-identical", MOD + "loader.rs:10-16 + " + ACT)
def stable(c):
    c.add({"z.sh": "z=1", "a.sh": "x=1"})
    c.enable("p/z.sh", "p/a.sh")
    c.snapshot()
    old = (c.root / LOADER).read_bytes()
    r = c.plugin("sync")
    c.snapshot()
    c.check("unchanged row", "unchanged" in r["stdout"], True)
    c.check("loader unchanged", (c.root / LOADER).read_bytes() == old, True)


@case("O13", "Simple -c skips activated plugin and rc", ONESHOT)
def no_startup(c):
    c.wild("echo plugin\n" + ON)
    c.put(RC, "echo rc\n")
    c.snapshot()
    c.check("command", c.run("-c", 'echo "${COLOR-absent}"'),
            dict(stdout="absent\n", stderr="", exit=0))


@case("O14", "One-shot REPL -C runs the loader before rc", "docs/src/getting-started.md:130-132 + " + ACT)
def repl(c):
    c.wild(ON)
    c.put(RC, "COLOR=$COLOR:rc\n")
    c.snapshot()
    c.check("REPL command", c.run("-C", 'echo "$COLOR"'), dict(stdout="jade:rc\n", stderr="", exit=0))


@case("O15", "Sourced asset with spaces in directory and basename", EDITOR)
def spaced(c):
    c.add({"bundle one/fern light.sh": ON})
    c.enable("p/bundle one/fern light.sh")
    c.interactive(STATE, manual='. "$HOME/.niubash/sources/p/bundle one/fern light.sh"\n')


def switch(c, value, want):
    c.config(NIU_PLUGIN_LOADER=value)
    c.wild(ON)
    c.interactive(STATE, [want], rc=': rc\n')
    c.check("verbs still generated activation", "p/x.sh" in c.get(LOADER), True)


for num, desc, value, want in [
    (1, "off at install and startup", "off", "none"),
    (2, "mixed-case false", "FaLsE", "none"),
    (3, "numeric zero", "0", "none"),
    (4, "upper-case NO", "NO", "none"),
    (5, "empty retains loading", "", "jade"),
    (6, "unrecognized value retains loading", "custom", "jade"),
]:
    case(f"E{num:02}", "Loader switch " + desc, SWITCH,
         lambda c, v=value, w=want: switch(c, v, w))


@case("E07", "Alternate sources root with whitespace", ENV)
def alt_sources(c):
    loc = c.root / "two words"
    c.config(NIU_PLUGIN_SOURCES_ROOT=str(loc))
    c.wild(ON)
    c.check("alternative root installed", (loc / "p/x.sh").is_file(), True)
    c.check("default root unused", (c.root / SOURCES / "p").exists(), False)
    c.interactive(STATE, ["jade"])


@case("E08", "Runtime sources root resolves a different tree", GUIDE + ":24-36,340-347")
def runtime_root(c):
    c.wild(ON)
    c.put("overlay/p/x.sh", "COLOR=coral\n")
    c.config(NIU_PLUGIN_SOURCES_ROOT=str(c.root / "overlay"))
    c.interactive(STATE, ["coral"])


@case("E09", "Missing overridden root does not fall through", GUIDE + ":24-36,340-347")
def missing_root(c):
    c.wild(ON)
    c.config(NIU_PLUGIN_SOURCES_ROOT=str(c.root / "empty"))
    c.interactive(STATE, ["none"])


@case("E10", "Alternate spec used by add, enable and disable", ENV + " + " + ACT)
def alt_spec(c):
    c.config(NIU_PLUGIN_SPEC=str(c.root / "config/spec.json"))
    c.wild(ON)
    c.check("alt selection", json.loads(c.get("config/spec.json"))["sources"][0]["enable"], ["x.sh"])
    c.plugin("disable", "p/x.sh")
    c.check("disabled", json.loads(c.get("config/spec.json"))["sources"][0].get("enable", []), [])
    c.check("default spec untouched", c.get(SPEC), None)


@case("E11", "Loader path relocates writer and reader", MOD + "loader.rs:66-82")
def alt_loader(c):
    c.config(NIU_PLUGIN_LOADER_PATH=str(c.root / "custom/activate.niu"))
    c.wild(ON)
    c.check("custom loader", "p/x.sh" in c.get("custom/activate.niu"), True)
    c.check("no default loader", c.get(LOADER), None)
    c.interactive(STATE, ["jade"])


@case("E12", "NIU_ENV selects loader ahead of BASH_ENV", ONESHOT)
def prefer(c):
    c.wild(ON)
    c.put("home/other", "COLOR=bad")
    c.config(NIU_ENV="~/.niubash/generated/plugins.niu", BASH_ENV=str(c.home / "other"))
    c.snapshot()
    c.check("one-shot", c.run("-c", "echo $COLOR"), dict(stdout="jade\n", stderr="", exit=0))


@case("E13", "BASH_ENV points to generated loader", GNU)
def bash_env(c):
    c.wild('export COLOR=jade\nink() { echo "$COLOR"; }')
    c.config(BASH_ENV=str(c.root / LOADER))
    c.pair("ink", manual="", source="")


@case("E14", "Exported value survives in external process", GNU)
def export(c):
    c.config(C57_PALETTE="host")
    pipe(c, 'export C57_PALETTE="$C57_PALETTE plugin"', "/usr/bin/printenv C57_PALETTE")


@case("E15", "Unexported plugin setting stays local", GNU)
def unexported(c):
    pipe(c, 'C57_PALETTE=local', 'echo "$C57_PALETTE"; /usr/bin/printenv C57_PALETTE')


@case("E16", "Plugin unsets inherited setting", GNU)
def unset(c):
    c.config(C57_PALETTE="host")
    pipe(c, "unset C57_PALETTE", 'echo "${C57_PALETTE-unset}"; /usr/bin/printenv C57_PALETTE')


@case("E17", "Plugin prepends tool directory to PATH", GNU)
def path(c):
    c.put("bin/freshink", "#!/bin/sh\necho fresh\n")
    (c.root / "bin/freshink").chmod(0o755)
    c.steps.append({"chmod": "bin/freshink", "mode": "0755"})
    pipe(c, 'export PATH="$PWD/bin:$PATH"', "freshink")


@case("E18", "OMB theme and plugin array visible in manager entry", ADV + " + " + GUIDE + ":37-59")
def omb_vars(c):
    c.add(dict(OMB, **{"oh-my-bash.sh": 'echo "@57|$OSH_THEME:${plugins[*]}"\n'}))
    c.enable("oh-my-bash/storm", "oh-my-bash/rain")
    c.interactive(LIVE, ["storm:rain", "live"])


@case("E19", "Plugin passes an empty export to child", GNU)
def blank(c):
    pipe(c, 'export C57_PALETTE=""', "/usr/bin/printenv C57_PALETTE")


@case("E20", "Switch set in rc is too late for current startup", ACT)
def late_switch(c):
    c.wild(ON)
    c.interactive(STATE, ["jade"], rc="export NIU_PLUGIN_LOADER=off\n")


INK = 'ink() { echo "@57|$#:$*"; }\n'
GNU_STYLE = "docs/src/completion.md:12-58,80-99"


def tab(c, script, line, rc=""):
    c.wild(INK + script)
    c.interactive(line, rc=rc)


for i, (title, script, keys, *tail) in enumerate([
    ("Unique word", "complete -W 'ochre lilac' ink", "ink oc\t"),
    ("Longest common prefix of two words", "complete -W 'magnet magnum' ink", "ink ma\t"),
    ("No matching word", "complete -W 'navy denim' ink", "ink zz\t"),
    ("Unique long option", "complete -W '--paint --dry' ink", "ink --p\t"),
    ("Unique word inserts space before next token", "complete -W 'blue' ink", "ink bl\tx"),
    ("Nospace appends literal text", "complete -o nospace -W 'blue' ink", "ink bl\tx"),
    ("Prefix and suffix added", "complete -P pre -S end -W 'indigo' ink", "ink in\t"),
    ("Filter removes a competing word", "complete -X '*r' -W 'cedar celery' ink", "ink ce\t"),
    ("Late expansion of environment in word list", "export TINT=violet\ncomplete -W '$TINT' ink",
     "ink vi\t", "TINT=viridian\n"),
    ("Function supplies single reply", "_i() { COMPREPLY=(carmine); }\ncomplete -F _i ink", "ink ca\t"),
    ("COMP_CWORD at second argument", '_i() { COMPREPLY=("idx$COMP_CWORD"); }\ncomplete -F _i ink',
     "ink a i\t"),
    ("COMP_WORDS previous argument", '_i() { COMPREPLY=("x${COMP_WORDS[1]}"); }\ncomplete -F _i ink',
     "ink lime x\t"),
    ("Callback argv includes command, current, previous",
     '_i() { COMPREPLY=("$2-$1-$3"); }\ncomplete -F _i ink', "ink wet q\t"),
    ("Live COMP_POINT and COMP_LINE length",
     '_i() { COMPREPLY=("p$COMP_POINT-${#COMP_LINE}"); }\ncomplete -F _i ink', "ink p\t"),
    ("Completion invocation type and key",
     '_i() { COMPREPLY=("k$COMP_TYPE-$COMP_KEY"); }\ncomplete -F _i ink', "ink k\t"),
    ("Callback compopt suppresses separator",
     "_i() { compopt -o nospace; COMPREPLY=(blue); }\ncomplete -F _i ink", "ink bl\t+"),
    ("Callback delegates filtering to compgen",
     """_i() { COMPREPLY=($(compgen -W 'ash ebony' -- "$2")); }\ncomplete -F _i ink""", "ink eb\t"),
    ("Function returns a candidate containing a space",
     "_i() { COMPREPLY=('wet paint'); }\ncomplete -F _i ink", "ink we\t"),
    ("Callback returns no candidates", "_i() { COMPREPLY=(); }\ncomplete -F _i ink", "ink xy\t"),
    ("Completion from external command", """complete -C 'echo pink' ink""", "ink pi\t"),
    ("Rc replaces plugin compspec", "complete -W olive ink", "ink o\t", "complete -W onion ink\n"),
    ("Removed spec no longer contributes", "complete -W blue ink\ncomplete -r ink", "ink bl\t"),
    ("Plugin function name at command position", 'c57saffron() { echo "@57|command"; }', "c57saf\t"),
    ("Compspec on a plugin alias", "alias tin=ink\ncomplete -W 'gold silver' tin", "tin si\t"),
    ("Open double quote during completion", "complete -W lemon ink", 'ink "le\t'),
    ("Cursor moved back before suffix", "complete -W berry ink", "ink be x\x1b[D\x1b[D\t"),
    ("Default compspec when named spec absent", "complete -D -W thistle", "ink th\t"),
    ("Function plus static list share common prefix",
     "_i() { COMPREPLY=(cerulean); }\ncomplete -F _i -W ceramic ink", "ink c\t"),
    ("Repeated Tab lists and retains shared stem", "complete -W 'periwinkle peridot' ink", "ink pe\t\t"),
    ("Complete shell variable introduced by plugin", "export C57_TONE=rain", "ink $C57_TO\t"),
], 1):
    case(f"T{i:02}", title, EDITOR, lambda c, s=script, k=keys, r=tail: tab(c, s, k, *r))


def menu_tab(c, style, keys, expected):
    c.config(NIU_COMPLETION_STYLE="column", NIU_COMPLETION_INTERACTION=style)
    c.wild(INK + "complete -W 'quartz quince' ink")
    c.interactive(keys, [expected])


for i, (title, style, keys, expected) in enumerate([
    ("Select accepts first choice then executes", "select", "ink q\t\r", "1:quartz"),
    ("Cycle advances to second choice", "cycle", "ink q\t\t\r", "1:quince"),
    ("Select wraps at end of grid", "select", "ink q\t\t\t\r", "1:quartz"),
    ("Insert first Tab extends shared stem", "insert", "ink q\t", "1:qu"),
], 31):
    case(f"T{i}", title, GNU_STYLE,
         lambda c, st=style, k=keys, e=expected: menu_tab(c, st, k, e))

