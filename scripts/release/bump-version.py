#!/usr/bin/env python3
"""Bump every niubash-owned version surface in one pass.

    python3 scripts/release/bump-version.py 1.5.9
    python3 scripts/release/bump-version.py 1.5.9 --dry-run

niubash's own version lives in four places that must move together:

    1. Cargo.toml                          [package] version
    2. crates/niubash-runtime/Cargo.toml   [package] version
    3. Cargo.lock                          niubash + niubash-runtime entries
    4. skills/niubash/SKILL.md             "Bundle version" stamp
                                           (generated from #1 by
                                           scripts/generate-skill.py)

The 1.5.8 train missed #2 on the first pass (the rename gate's
version section caught it: root=1.5.8 runtime=1.5.7) and #4 on the
first pass too (nobody re-ran the generator; an install test caught
it). This script moves all four atomically: it asserts every edit
really landed (a pattern that no longer matches is a hard failure,
never a silent no-op), re-runs the skill generator, re-reads the
faces for equality, and greps the tree for the old version.

Grep caliber: niubash and rubash ship the SAME version numbers, so
the old literal legitimately survives in the rubash faces: Cargo.lock's
rubash entry, the pin files' history notes, and the rubash floor lines
(`rubash = { version = ... }`) in both manifests. Cargo.lock and the
two pin files are therefore NOT grep-whitelisted blindly -- they are
checked structurally instead (own lock entries by name adjacency; the
pin trio by the rename gate). The plain-text grep covers everything
else and is line-aware: a hit on a rubash floor line is the cross-repo
face (owned by the ignition sequence), any other hit fails. CHANGELOG.md
(history) and docs/repo-stats.md (weekly generated snapshot) are
whitelisted outright.

NOT this script's job (cross-repo faces, moved by the ignition
sequence in scripts/release/IGNITION-ORDER.md): the rubash floors in
both manifests, scripts/release/rubash-pin.json (rev + rubash_version),
scripts/release/winuxcmd-pin.json (tag + asset digests). The script
reports their state at the end as a reminder, and the rename gate
(scripts/check-rename-clean.sh) enforces their consistency in CI.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
VERSION_RE = re.compile(r"[0-9]+\.[0-9]+\.[0-9]+")
TOP_VERSION_RE = re.compile(r'^version\s*=\s*"([^"]+)"', re.MULTILINE)
STAMP_RE = re.compile(r"\*\*Bundle version\*\*: niubash ([0-9][0-9.]*)")

WHITELIST_FILES = {
    "CHANGELOG.md",
    "docs/repo-stats.md",
    "scripts/check-rename-clean.sh",
    "scripts/release/IGNITION-ORDER.md",
}
STRUCTURAL_FILES = {
    "Cargo.lock",
    "scripts/release/rubash-pin.json",
    "scripts/release/winuxcmd-pin.json",
}
SKIP_DIRS = {".git", "target"}


def fail(message: str) -> "SystemExit":
    print(f"FAIL bump-version: {message}", file=sys.stderr)
    raise SystemExit(1)


def top_version(path: Path) -> str:
    match = TOP_VERSION_RE.search(path.read_text(encoding="utf-8"))
    if not match:
        fail(f"no top-level version in {path.relative_to(ROOT)}")
    return match.group(1)


def replace_top_version(path: Path, old: str, new: str, dry_run: bool) -> None:
    text = path.read_text(encoding="utf-8")
    pattern = re.compile(r'^version\s*=\s*"' + re.escape(old) + r'"', re.MULTILINE)
    text, count = pattern.subn(f'version = "{new}"', text, count=1)
    if count != 1:
        fail(f"{path.relative_to(ROOT)}: top-level version {old!r} not found")
    if not dry_run:
        path.write_text(text, encoding="utf-8")


def lock_version(path: Path, package: str) -> str | None:
    lines = path.read_text(encoding="utf-8").splitlines()
    for i, line in enumerate(lines):
        if line.strip() == f'name = "{package}"' and i + 1 < len(lines):
            match = re.match(r'\s*version\s*=\s*"([^"]+)"', lines[i + 1])
            if match:
                return match.group(1)
    return None


def replace_lock_version(path: Path, package: str, old: str, new: str, dry_run: bool) -> None:
    lines = path.read_text(encoding="utf-8").splitlines(keepends=True)
    hits = 0
    for i, line in enumerate(lines):
        if line.strip() == f'name = "{package}"' and i + 1 < len(lines):
            if lines[i + 1].strip() == f'version = "{old}"':
                lines[i + 1] = lines[i + 1].replace(f'"{old}"', f'"{new}"')
                hits += 1
    if hits != 1:
        fail(f"Cargo.lock: entry {package} {old!r} not found exactly once (found {hits})")
    if not dry_run:
        path.write_text("".join(lines), encoding="utf-8")


def skill_stamp() -> str | None:
    text = (ROOT / "skills" / "niubash" / "SKILL.md").read_text(encoding="utf-8")
    match = STAMP_RE.search(text)
    return match.group(1) if match else None


def version_token_pattern(version: str) -> re.Pattern[str]:
    return re.compile(r"(?<![0-9.])" + re.escape(version) + r"(?![0-9.])")


def grep_old_version(old: str) -> list[str]:
    self_rel = Path(__file__).resolve().relative_to(ROOT).as_posix()
    floor_line = re.compile(
        r'^\s*rubash\s*=\s*\{.*version\s*=\s*"' + re.escape(old) + r'"')
    pattern = version_token_pattern(old)
    hits = []
    for path in sorted(ROOT.rglob("*")):
        if not path.is_file():
            continue
        rel = path.relative_to(ROOT).as_posix()
        if rel == self_rel or rel in WHITELIST_FILES or rel in STRUCTURAL_FILES:
            continue
        if any(part in SKIP_DIRS for part in path.relative_to(ROOT).parts):
            continue
        try:
            text = path.read_text(encoding="utf-8")
        except (UnicodeDecodeError, OSError):
            continue
        for line in text.splitlines():
            if pattern.search(line) and not floor_line.match(line):
                hits.append(rel)
                break
    return hits


def cross_repo_report() -> None:
    """Print (never edit) the cross-repo faces the ignition sequence owns."""
    lock = ROOT / "Cargo.lock"
    locked_rubash = lock_version(lock, "rubash")
    pin = json.loads((ROOT / "scripts" / "release" / "rubash-pin.json").read_text(encoding="utf-8"))
    print("cross-repo faces (not touched by this script; see IGNITION-ORDER.md):")
    print(f"  Cargo.lock rubash entry:        {locked_rubash}")
    print(f"  rubash-pin.json rubash_version: {pin.get('rubash_version')}")
    print(f"  rubash-pin.json rubash_rev:     {pin.get('rubash_rev')}")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("new_version", help="target version, bare X.Y.Z")
    parser.add_argument("--dry-run", action="store_true",
                        help="print the plan and verify the patterns, write nothing "
                             "(the skill generator is not run)")
    args = parser.parse_args()

    new = args.new_version
    if not VERSION_RE.fullmatch(new):
        fail(f"invalid version {new!r}: expected bare X.Y.Z")

    root_toml = ROOT / "Cargo.toml"
    runtime_toml = ROOT / "crates" / "niubash-runtime" / "Cargo.toml"
    lock = ROOT / "Cargo.lock"

    old = top_version(root_toml)
    if old == new:
        fail(f"root Cargo.toml is already at {new}")
    print(f"bump niubash {old} -> {new} (dry-run={args.dry_run})")

    # Pre-flight: the own-version faces must currently agree, so the
    # bump starts from a consistent tree or not at all. (The skill
    # stamp is exempt: regenerating it is part of the bump.)
    if top_version(runtime_toml) != old:
        fail(f"niubash-runtime is at {top_version(runtime_toml)}, root is at {old}: "
             "the tree is already divergent; fix it by hand first")
    for package in ("niubash", "niubash-runtime"):
        recorded = lock_version(lock, package)
        if recorded != old:
            fail(f"Cargo.lock records {package} {recorded}, root is at {old}: "
                 "the tree is already divergent; fix it by hand first")

    skill_md = ROOT / "skills" / "niubash" / "SKILL.md"
    originals = {
        path: path.read_text(encoding="utf-8")
        for path in (root_toml, runtime_toml, lock, skill_md)
        if path.exists()
    }

    def restore_originals() -> None:
        for path, content in originals.items():
            path.write_text(content, encoding="utf-8")

    try:
        replace_top_version(root_toml, old, new, args.dry_run)
        print("  1/4 Cargo.toml [package] version")
        replace_top_version(runtime_toml, old, new, args.dry_run)
        print("  2/4 crates/niubash-runtime/Cargo.toml [package] version")
        replace_lock_version(lock, "niubash", old, new, args.dry_run)
        replace_lock_version(lock, "niubash-runtime", old, new, args.dry_run)
        print("  3/4 Cargo.lock niubash + niubash-runtime entries")

        if args.dry_run:
            print("dry-run: all patterns matched; nothing written, generator not run")
            return 0

        generator = ROOT / "scripts" / "generate-skill.py"
        result = subprocess.run([sys.executable, str(generator)], cwd=ROOT)
        if result.returncode != 0:
            restore_originals()
            fail("scripts/generate-skill.py failed; restored version files")
        print("  4/4 scripts/generate-skill.py re-run (SKILL.md stamp)")

        # Post-checks: every own-version face re-reads as the new version.
        if top_version(root_toml) != new or top_version(runtime_toml) != new:
            restore_originals()
            fail("post-check: a manifest does not read back as the new version")
        for package in ("niubash", "niubash-runtime"):
            if lock_version(lock, package) != new:
                restore_originals()
                fail(f"post-check: Cargo.lock {package} does not read back as the new version")
        stamp = skill_stamp()
        if stamp != new:
            restore_originals()
            fail(f"post-check: SKILL.md bundle stamp reads {stamp}, expected {new}")

        hits = grep_old_version(old)
        if hits:
            restore_originals()
            print(f"FAIL bump-version: old version {old} still present outside the "
                  "whitelist/structural set (restored version files):", file=sys.stderr)
            for hit in hits:
                print(f"  {hit}", file=sys.stderr)
            return 1
    except BaseException:
        if not args.dry_run:
            restore_originals()
        raise

    print(f"OK: niubash {old} -> {new}; own-version faces consistent, stamp regenerated, "
          f"no stray {old} in grep scope")
    cross_repo_report()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
