"""Small invocation examples and controls, separate from the seeded totals."""
import argparse
import json

from run import CODE, HERE, REFERENCE, run


def example(name, route, options, script, *, argv0="niu", env=None, files=None):
    case = dict(route=route, argv=[argv0, *options], script=script,
                file="f" if route.endswith("file") else None, env=env or {}, files=files or {})
    row = run(dict(case, seed=None))
    del row["seed"]
    return dict(example=name, case=case, **row)


def examples():
    boot = dict(BASH_ENV="./boot")
    yield example("separator", "command", ["-c", "--", CODE], "")
    yield example("separator-echo", "command", ["-c", "--", CODE], "echo")
    yield example("no-separator", "command", ["-c", CODE], "echo")
    pty = ["--noediting", "--norc", "-i"]
    yield example("prompt", "pty-input", pty, "", files={".niubashrc": ""})
    yield example("prompt-flags", "pty-input", pty, "echo $-;exit\n", files={".niubashrc": ""})
    yield example("native", "command", ["-c", CODE], "echo $R",
                  env={"NIU_ENV": "./native"}, files={"native": "R=n\n"})
    yield example("both", "command", ["-c", CODE], "echo $R",
                  env=dict(boot, NIU_ENV="./native"), files={"native": "R=n\n", "boot": "R=b\n"})
    yield example("negative", "command", ["-c", CODE], "echo $SHLVL", env={"SHLVL": "-1"})
    yield example("zero", "command", ["-c", CODE], "echo $SHLVL", env={"SHLVL": "0"})
    yield example("stdin", "stdin", ["-s"], "echo $0", env=boot, files={"boot": ":\n"})
    yield example("stdin-plain", "stdin", ["-s"], "echo $0")
    yield example("startup-flags", "command", ["-c", CODE], "echo $R",
                  env=boot, files={"boot": "R=$-\n"})
    yield example("body-flags", "command", ["-c", CODE], "echo $-")
    yield example("empty-name", "command", ["-c", CODE], "echo $0", env={"BASH_ARGV0": ""})
    yield example("unset-name", "command", ["-c", CODE], "echo $0")
    yield example("indirect", "command", ["-uc", CODE], "echo ${!#}", argv0="sh")
    yield example("indirect-default", "command", ["-uc", CODE], "echo ${!#}")
    yield example("exit", "pty-file", ["--norc", "-i", "f"], "exit")
    yield example("logout", "pty-file", ["--noprofile", "--login", "-i", "f"], "exit")
    yield example("filename", "file", ["--", "f"], "echo $R", env=boot, files={"boot": "R=$0\n"})
    yield example("filename-plain", "file", ["f"], "echo $R", env=boot, files={"boot": "R=$0\n"})
    yield example("positional", "file", ["f", "x"], "echo $R", env=boot, files={"boot": "R=$1\n"})
    yield example("lineno", "pty-command", ["--norc", "-ic", CODE], "\necho `echo $LINENO`")
    yield example("lineno-direct", "pty-command", ["--norc", "-ic", CODE], "\necho $LINENO")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    path = HERE / "examples.jsonl"
    rows = list(examples())
    data = "".join(json.dumps(r) + "\n" for r in rows)
    if args.check:
        assert path.read_bytes() == data.encode()
    else:
        path.write_bytes(data.encode())
    print(REFERENCE)
    for r in rows:
        print(r["example"], r["verdict"], r["niu"], r["bash"])
