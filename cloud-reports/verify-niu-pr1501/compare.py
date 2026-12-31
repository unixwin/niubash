#!/usr/bin/env python3
"""Audit the recorded PTY responses and report candidate geometry, without the relay."""

import ast
from pathlib import Path
import re
import sys

from probes import CASES


def load(path):
    records = {}
    for line in path.read_text().splitlines():
        if line.startswith("["):
            key = line[1:].split()[0]
            if key in records:
                raise ValueError(f"duplicate {key}")
            records[key] = []
        elif line.startswith("b") and " => " in line:
            sent, received = map(ast.literal_eval, line.split(" => ", 1))
            records[key].append((sent, received))
    expected = set()
    for label, _, text, keys, _, style, _, _ in CASES:
        if path.name == "gnu.txt" and style != "gnu":
            continue
        key = label.split()[0]
        expected.add(key)
        if [sent for sent, _ in records[key]] != [b". ./s\r", text.encode(), *keys]:
            raise ValueError(f"incomplete input record {key}")
    if records.keys() != expected:
        raise ValueError(f"unexpected records in {path}")
    return records


def rows(raw, token):
    # For the numbered cases, count only complete candidate tokens (no typed prefixes).
    return [row for row in raw.split(b"\r\n") if re.search(token, row)]


def describe(key, raw):
    if key in ("A6", "N13", "N14"):
        names = re.findall(rb"foo\d{3}", raw)
        expected = [f"foo{i:03}".encode() for i in range(110)]
        if sorted(names) != expected[:len(names)]:
            raise ValueError(f"missing or duplicated candidates in {key}")
        counts = [len(re.findall(rb"foo\d{3}", line)) for line in rows(raw, rb"foo\d{3}")]
        return (f"{len(names)} matches over {len(counts)} rows, "
                f"max {max(counts, default=0)} per row, sequential={names == sorted(names)}")
    if key in ("N2", "N3", "N4", "N11", "N12"):
        lines = rows(raw, rb"w\d\d")
        counts = [len(re.findall(rb"w\d\d", line)) for line in lines]
        spans = [line.rfind(b"w") + 3 - re.search(rb"w\d\d", line).start() for line in lines]
        return f"{counts} items per row, longest span {max(spans, default=0)}"
    return repr(raw)


if __name__ == "__main__":
    root = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).resolve().parent
    captures = {leg: load(root / f"{leg}.txt") for leg in ("main", "head", "gnu")}
    for key in captures["main"]:
        print(key)
        for leg, events in captures.items():
            if key in events:
                for sent, response in events[key][2:]:
                    if sent in (b"\t", b"\x1b?"):
                        print(" ", leg, describe(key, response))
