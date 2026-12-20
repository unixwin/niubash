#!/usr/bin/env python3
"""Render .all-contributorsrc as one tight row of small round avatars.

Replaces `npx all-contributors-cli generate` for the README wall: the CLI can
only emit a <table> grid, which wastes space.  Avatars are cropped to circles
with the wsrv.nl image proxy.  Only the text between the ALL-CONTRIBUTORS
markers (and the count inside the badge) is rewritten.
"""
import json
import re
import sys
import urllib.parse
from pathlib import Path

SIZE = 36
root = Path(sys.argv[1] if len(sys.argv) > 1 else ".")
rc = json.loads((root / ".all-contributorsrc").read_text(encoding="utf-8"))
people = rc["contributors"]


def avatar(c):
    src = c["avatar_url"].split("?")[0]
    url = "https://wsrv.nl/?url=" + urllib.parse.quote(src, safe="") + f"&w={SIZE * 2}&h={SIZE * 2}&fit=cover&mask=circle"
    login = c["login"]
    return (f'<a href="{c["profile"]}"><img src="{url}" width="{SIZE}" height="{SIZE}" '
            f'alt="{login}" title="{login}" /></a>')


body = '<p align="center">\n' + "&#8201;".join(avatar(c) for c in people) + "\n</p>"
list_re = re.compile(r"(<!-- ALL-CONTRIBUTORS-LIST:START[^\n]*-->)(.*?)(<!-- ALL-CONTRIBUTORS-LIST:END -->)", re.S)
badge_re = re.compile(r"all_contributors-\d+-")
for name in rc.get("files", ["README.md"]):
    f = root / name
    raw = f.read_bytes().decode("utf-8")
    nl = "\r\n" if "\r\n" in raw else "\n"
    text = raw.replace("\r\n", "\n")
    text = list_re.sub(lambda m: m.group(1) + "\n" + body + "\n" + m.group(3), text)
    text = badge_re.sub(f"all_contributors-{len(people)}-", text)
    f.write_bytes(text.replace("\n", nl).encode("utf-8"))
print(f"wall: {len(people)} contributors")
