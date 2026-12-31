#!/usr/bin/env python3
"""Run in a niubash checkout. Pass a main commit to audit the split at HEAD."""
from collections import Counter
from hashlib import sha256
from pathlib import Path
import json
import re
import subprocess
import sys

SRC = Path("crates/niubash-runtime/src")
LIVE = SRC / "readline_live.rs"
PENDING = SRC / "readline_live_pending.rs"
INCLUDE = b'include!("readline_live_pending.rs");\n'


def git(*args):
    return subprocess.check_output(["git", *args])


def rev(*args):
    return git(*args).decode().strip()


def layout():
    result = {}
    for path in (LIVE, PENDING, SRC / "readline_live_tests.rs",
                 *sorted(SRC.glob("readline_live_keymap*.rs"))):
        if not path.exists():
            result[path.name] = None
            continue
        data = path.read_bytes()
        assert data == git("show", f"HEAD:{path}"), path
        assert data.endswith(b"\n")
        lines = data.splitlines(keepends=True)
        result[path.name] = {
            "lines": len(lines), "bytes": len(data), "sha256": sha256(data).hexdigest(),
            "test_attributes": sum(line.strip() == b"#[test]" for line in lines),
        }
        if path in (LIVE, PENDING):
            result[path.name]["locations"] = {
                line.decode().strip(): i for i, line in enumerate(lines, 1)
                if re.match(rb"^(?:static PENDING|(?:pub )?fn (?:reset_pending|meta_pending|"
                            rb"flush_pending|apply_pending|finish_|dispatch_state|begin_read|take_)"
                            rb"|include!|#\[path|mod tests)", line)
            }
    return result


def purity(main):
    base = rev("merge-base", main, "HEAD")
    assert base == rev("rev-parse", "HEAD^")
    changed = rev("diff", "--name-status", base, "HEAD").splitlines()
    assert changed == [f"M\t{LIVE}", f"A\t{PENDING}"], changed
    git("diff", "--check", base, "HEAD")
    assert not git("diff", "--name-only", base, main, "--", SRC / "readline_live*.rs")
    assert not git("ls-tree", main, "--", PENDING)
    old = git("show", f"{main}:{LIVE}")
    parent = git("show", f"{base}:{LIVE}")
    assert old == parent
    # Take deletions from the diff independently of the new file's size.
    patch = git("diff", "--no-ext-diff", "--no-color", "-U0", base, "HEAD", "--", LIVE)
    hunk = patch.split(b"\n@@ ")[1:]
    assert len(hunk) == 1
    header, body = hunk[0].split(b"\n", 1)
    delta = body.splitlines(keepends=True)
    assert [s[1:] for s in delta if s.startswith(b"+")] == [INCLUDE]
    removed = [s[1:] for s in delta if s.startswith(b"-")]
    moved = PENDING.read_bytes()
    added = moved.splitlines(keepends=True)
    a, b = Counter(removed), Counter(added)
    stripped = lambda lines: Counter(s.strip() for s in lines if s.strip())
    x, y = stripped(removed), stripped(added)
    assert a == b and x == y and removed == added
    live = LIVE.read_bytes()
    assert live.count(INCLUDE) == 1 and live.replace(INCLUDE, moved) == old
    return {
        "main": main, "parent": base, "changed": changed,
        "numstat": rev("diff", "--numstat", base, "HEAD").splitlines(),
        "hunk": header.decode(), "lines": len(removed), "unique": len(a),
        "nonblank": x.total(), "unique_stripped": len(x),
        "raw_missing": (a - b).total(), "raw_extra": (b - a).total(),
        "stripped_missing": (x - y).total(), "stripped_extra": (y - x).total(),
        "deleted_block_sha256": sha256(b"".join(removed)).hexdigest(),
        "expanded_sha256": sha256(live.replace(INCLUDE, moved)).hexdigest(),
        "common_with_parent": sha256(parent).hexdigest(),
    }


if __name__ == "__main__":
    result = {"commit": rev("rev-parse", "HEAD"), "files": layout()}
    if len(sys.argv) == 2:
        result["purity"] = purity(rev("rev-parse", sys.argv[1]))
    print(json.dumps(result, indent=2))
