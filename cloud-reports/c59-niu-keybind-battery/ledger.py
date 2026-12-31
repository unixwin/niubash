"""Generate the Markdown case tables from audited pairs. Run in this directory."""
from audit import audit, HERE

GROUPS = {
    "B": "Non-interactive bind and read",
    "E": "Default Emacs editing",
    "V": "Vi insertion, commands and mode changes",
    "H": "History and search",
    "M": "Recording and replay",
    "P": "Prefix selection and timeout",
    "R": "Bindings, widgets and inputrc",
    "I": "Interactive read -e",
}


def code(s):
    tick = chr(96)
    delim = tick * (2 if tick in s else 1)
    return delim + s.replace("|", "\\|") + delim


def value(p, side):
    x = p[side]
    if "pty" not in x:
        return f"{len(x['stdout'])}/{len(x['stderr'])}/{x['status']}"
    parts = [r.removesuffix("\r\n") for r in x["replies"]]
    # Include the widget listing and mode/key readbacks, even before final execution.
    items = parts[-2:] if p["case"]["id"] in ("R23", "R24", "V25") else parts[-1:]
    out = " → ".join(code(r.replace("\x07", r"\x07")) if r else "∅" for r in items)
    if x["retries"]:
        out += " + CR"
    if p["case"]["id"][0] == "P":
        ts = [t for t, _, kind, _ in x["input"] if kind == "keys"][1:]
        gaps = ", ".join(f"{b-a:.1f}" for a, b in zip(ts, ts[1:]))
        out += " · " + (gaps + " ms" if gaps else "one write")
    return out


def short_input(c):
    if "script" in c:
        return code(c["script"])
    fields = [code(s) for s in c["setup"]]
    if c["inputrc"]:
        fields.append("inputrc " + code(c["inputrc"].strip().replace("\n", r"\n")))
    if "read" in c:
        fields.append(code(c["read"]))
    turns = []
    for turn in c["turns"]:
        turns.append(" ".join(code(ascii(keys)) + (f" +{ms}ms" if ms != 70 else "")
                              for keys, ms in turn))
    fields.append(" ↵ ".join(turns))
    return " · ".join(fields)


def witness(p, side):
    if "pty" in p[side]:
        return value(p, side)
    cid = p["case"]["id"]
    x = p[side]
    lines = x["stdout"].splitlines()
    if cid in ("B17", "B18", "B19"):
        return "lists bash-vi-complete" if any("bash-vi-complete" in v for v in lines) else "absent"
    if cid in ("B22", "B23", "B43"):
        return code(next(v for v in lines if "convert-meta" in v))
    out = "" if not lines else code(lines[0])
    if "stderr" in p["differences"]:
        out += " warning" if x["stderr"] else " no warning"
    if "status" in p["differences"]:
        out += f" exit {x['status']}"
    return out.strip()


def table(heading, columns, pairs, directory):
    print("\n### " + heading + "\n")
    print("| Case | " + columns + " | niu | GNU | Verdict | Reference |")
    print("|---|---|---|---|---|---|")
    for k, p in sorted(pairs.items()):
        c = p["case"]
        if directory == "reduced":
            title, show = short_input(c), witness
        else:
            title, show = c["title"], value
        link = f"[{k}]({HERE.name}/{directory}/{k}.json)"
        print(f"| {link} | {title} | {show(p, 'niu')} | {show(p, 'gnu')} | {p['verdict']} | {p['reference']} |")


def main():
    pairs, smaller, _ = audit(HERE / "results", HERE / "reduced")
    print("## Case ledger\n")
    print("Each ID opens both raw captures and the exact stimulus. The non-interactive columns show "
          "stdout bytes / stderr bytes / exit status. The PTY columns show the final command reply "
          "without its line ending, with an earlier readback where useful. "
          "∅ means no reply. The marker + CR records a second Enter. "
          "Prefix rows also show observed gaps between writes after the initial text, rounded to 0.1 ms. "
          "The verdict uses all compared fields, including earlier turns and history whitespace.")
    for prefix, name in GROUPS.items():
        table(name, "Probe", {k: v for k, v in pairs.items() if k[0] == prefix}, "results")
    print("\n## Reduced reproductions\n")
    print("Each ID here opens a separate paired rerun. The listed stimulus keeps the shared fixture. "
          "Setup appears first, separated by a middle dot. Each quoted Python byte string in the "
          "key sequence is a separate write, with a 70 ms pause unless overridden. "
          "↵ separates turns. Each turn ends in an implicit CR. A quoted " + code(r"'\r'") +
          " is an additional key inside a turn. For dumps the table isolates one differing entry. "
          "The JSON includes the entire output and the reason for the reduction.")
    table("Witnesses", "Reduced stimulus", smaller, "reduced")


if __name__ == "__main__":
    main()
