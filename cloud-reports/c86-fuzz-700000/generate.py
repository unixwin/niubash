"""C86 invocation grammar. One independent derivation per seed, no shell quoting of argv."""
import argparse
import json
import random
import shlex
from pathlib import Path

HERE = Path(__file__).resolve().parent
SEEDS = range(700000, 702000)
CODE = "@SCRIPT@"
NAMES = ["niu", "niu", "niu", "bash", "sh"]
ARGS = ["", "a b", "-n", "--", "+x", "x=y", "a:b", "a'b", '"q"', "$Y", "*",
        "[ab]", "one", "two", "three", r"A\B", "π", "03", "a\nb", "x\ty"]
OPTIONS = [[], [], [], ["-f"], ["+B"], ["-u"], ["-eu"], ["-a"], ["-o", "pipefail"],
           ["-o", "noglob"], ["+o", "braceexpand"], ["-O", "nullglob"],
           ["+O", "extglob"], ["-O", "expand_aliases"], ["-o", "posix"]]
ROUTES = ("command", "file", "stdin", "pty-command", "pty-file", "pty-input")


def invocation(r, route):
    pty = route.startswith("pty-")
    name = r.choice(NAMES)
    opts = []
    if route == "pty-input":
        # A single canonical input line. No editor escape sequences or host-specific PS1.
        opts += ["--noediting"]
        opts += r.choice([["--norc"], ["--rcfile", "./rc"], ["--init-file", "./rc"],
                          ["--posix"]])
        form = r.choice([[], ["-i"], ["-is", "--"], ["-i", "-s", "-"]])
        return [name, *opts, *form, *(r.choices(ARGS, k=2) if len(form) > 1 else [])], None
    opts += r.choice([[], [], ["--posix"], ["--noprofile"], ["--noprofile", "--login"]])
    opts += r.choice([[], ["--norc"], ["--rcfile", "./rc"], ["--init-file", "./rc"]]
                     if pty else [[], [], ["--norc"], ["--rcfile", "./rc"]])
    opts += r.choice(OPTIONS)
    tail = r.choices(ARGS, k=r.randrange(6))
    file = None
    if route.endswith("command"):
        switch = r.choice([["-ic"], ["-ci"], ["-i", "-c"]] if pty else
                          [["-c"], ["-c"], ["-fc"], ["-uc"], ["-c", "--"]])
        if r.randrange(5):
            tail.insert(0, r.choice(["cmd", "", "my script", "-n", "x=y", "job/one"]))
        opts += [*switch, CODE]
    elif route.endswith("file"):
        file = r.choice(["unit", "./unit", "two words.sh", "-script", "x=y"])
        if pty:
            opts += ["-i"]
        opts += ["--"] if file.startswith("-") else r.choice([[], ["--"], ["-"]])
        opts += [file]
    else:
        if r.randrange(5):
            opts += [r.choice(["-s", "-fs", "-su", "-es"]), r.choice(["--", "-"])]
        else:
            tail = []
    return [name, *opts, *tail], file


def startup(r, route):
    env = {"X": r.choice(ARGS), "Y": r.choice(ARGS), "SHLVL": r.choice(["0", "1", "8", "-1", "x"])}
    if r.randrange(3) == 0:
        env["BASH_ARGV0"] = r.choice(["alt", "name with space", ""])
    if r.randrange(2):
        key, value = r.choice([("SHELLOPTS", "pipefail:noglob"), ("BASHOPTS", "nullglob"),
                               ("POSIXLY_CORRECT", "1"), ("IFS", ":"), ("SHELLOPTS", "allexport")])
        env[key] = value
    if r.randrange(5):
        env["BASH_ENV"] = r.choice(["./boot", "$HOME/boot", "${HOME}/boot", "./absent", ""])
    if route.startswith("pty-") or r.randrange(2):
        env["ENV"] = r.choice(["./posix", "$HOME/posix"])
    if r.randrange(8) == 0:
        env["NIU_ENV"] = "./native"
    # Bind R at startup, before the body can observe changes in the argument frame.
    observe = r.choice(["$-", "$0", "$#", "${1-}", "$SHLVL", "${X-}", "ok", "ok"])
    def init(tag):
        return f'export R="{tag}/{observe}"\n' + ("PS1='p> '\n" if route == "pty-input" else "")
    files = {f: init(tag) for f, tag in [(".bashrc", "rc"), (".niubashrc", "rc"),
                                        ("rc", "custom"), ("posix", "posix"),
                                        ("boot", "boot"), ("native", "native")]}
    return env, files


def word(r, depth=2):
    """word := leaf | prefix word | substitution(word) | default(word)"""
    rule = r.randrange(10) if depth else 0
    if rule < 7:
        return r.choice(["$-", "$#", "$0", "$*", "${1-}", "${2:-_}", "${!#}",
                         "${R-no}", "${BASH_ARGV0-}", "$SHLVL", "$X", "$Y", "${#X}",
                         "${X%:*}", "${Y^^}", "${X//a/A}", "$LINENO", "${BASH_SOURCE[0]-}"])
    child = word(r, depth - 1)
    if rule == 7:
        return r.choice(["pre-", "v=", "@"]) + child
    if rule == 8:
        return "$(printf %s \"" + child + "\")"
    return "${3:-" + child + "}"


def output(r, fields):
    fmt = r.choice(["%s\\n", "<%s>", "[%s]\\n", "%s|", "(%s) ", "%s\\000"])
    return "printf " + shlex.quote(fmt) + " " + " ".join(f'"{v}"' for v in fields)


def stream(r, emit):
    """stream := producer [redirect] | producer connector [filter |] sink [redirect]"""
    producer = r.choice([emit, emit, "{ " + emit + "; echo err >&2; }",
                         "( " + emit + "; false )", "cat <input", 'cat <<<"$X"'])
    connector = r.choice([" | ", " 2>&1 | ", " |& "])
    middle = r.choice(["", "cat | ", "tr a-z A-Z | "])
    sink = r.choice(["cat", "wc -c", "tr A-Z a-z", "cat"])
    pipe = producer + connector + middle + sink
    return r.choice([pipe, pipe + " >&2", pipe + " >saved; cat <saved",
                     emit + " 3>&1 1>&2 >&3", emit + " >saved; " + pipe + " >>saved; cat saved",
                     "{ " + emit + "; echo err >&2; } >saved 2>&1; cat saved",
                     "cat 4<input <&4 | " + sink, emit + " 2>&1 >saved; cat saved >&2"])


def derive(seed):
    r = random.Random(seed)
    route = r.choices(ROUTES, weights=[32, 23, 20, 17, 3, 5])[0]
    argv, file = invocation(r, route)
    env, files = startup(r, route)
    files["input"] = r.choice(ARGS) + "\n" + r.choice(ARGS) + "\n"
    fields = [r.choice(["$#", "$-", "$0", "${R-no}", "${R-no}", "$@", "$*"]),
              word(r), word(r)]
    r.shuffle(fields)
    head = output(r, fields)
    emit = output(r, [word(r), r.choice(["$@", "$X", "$Y", "${R-no}", "${1-}"])])
    if r.randrange(3):
        tail = stream(r, emit)
    else:
        tail = r.choice([emit, "shift 2>/dev/null || :; " + emit,
                         "IFS=:; " + emit, "set -- \"$Y\" \"$@\"; " + emit,
                         "if shopt -q nullglob; then echo on; else echo off; fi",
                         "false | cat; echo \"$?\"", 'printf "<%s>" unfilled-*.z {a,b}'])
    parts = [head, tail]
    if route == "pty-input" or r.randrange(4) == 0:
        parts.append(r.choice(["exit 0", "exit 7", "exit 23", "exit $?", "exit 1"]))
    sep = "; " if route == "pty-input" else r.choice(["; ", "\n"])
    return dict(seed=seed, route=route, argv=argv, file=file, env=env, files=files,
                script=sep.join(parts) + "\n")


def corpus():
    cases = [derive(seed) for seed in SEEDS]
    assert len({c["script"] for c in cases}) == len(cases)
    return "".join(json.dumps(c, ensure_ascii=True) + "\n" for c in cases)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--extract", type=Path, help="also write one .sh per seed here")
    args = parser.parse_args()
    dest = HERE / "corpus.jsonl"
    data = corpus().encode()
    if args.check:
        assert dest.read_bytes() == data, "corpus differs from seed derivations"
    else:
        dest.write_bytes(data)
    if args.extract:
        args.extract.mkdir(parents=True, exist_ok=True)
        for row in data.splitlines():
            case = json.loads(row)
            (args.extract / f"{case['seed']}.sh").write_bytes(case["script"].encode())
    print(f"{len(SEEDS)} distinct scripts, seeds {SEEDS.start}..{SEEDS.stop - 1}")
