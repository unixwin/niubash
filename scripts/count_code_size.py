#!/usr/bin/env python3
"""In-repo code governance counter for unixwin/niubash (niubash#894).

Provides a single deterministic, zero-dependency accounting tool for:
  - Main-bucket physical and net (non-blank, non-comment) Rust lines
  - Test-bucket physical and net Rust lines (tests/, *_tests.rs, inline #[cfg(test)])
  - Oversized source files (> 3,000 physical lines) with inline-test breakdown
  - Classified `allow(dead_code)` inventory (plain vs. ratified rollback zone vs. cfg_attr)
"""

from __future__ import annotations

import argparse
import json
import os
import re
import sys
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Iterable

OVERSIZED_THRESHOLD = 3000
RATIFIED_ROLLBACK_ZONE_FILES = {
    "crates/niubash-runtime/src/plugins/assets.rs",
    "crates/niubash-runtime/src/plugins/assets_rc_blocks.rs",
}

CFG_TEST_RE = re.compile(r"^\s*#\[cfg\(test\)\]")
PATH_ATTR_RE = re.compile(r"^\s*#\[path\s*=")
ALLOW_DEAD_CODE_RE = re.compile(r"allow\([^)]*\bdead_code\b[^)]*\)")


@dataclass
class LineCounts:
    physical: int = 0
    net: int = 0

    def add(self, other: "LineCounts") -> None:
        self.physical += other.physical
        self.net += other.net


@dataclass
class OversizedFile:
    path: str
    physical: int
    main_net: int
    inline_test_physical: int


@dataclass
class DeadCodeSite:
    path: str
    line: int
    category: str
    text: str


RAW_STRING_START_RE = re.compile(r'(?:b|c|br|cr)?r(#*)"')


def _char_literal_end(line: str, start: int) -> int | None:
    """Return the index just past a char literal opening at `start` (`'`).

    None means the quote is a lifetime/label tick rather than a literal.
    """
    n = len(line)
    if start + 2 < n and line[start + 1] != "\\" and line[start + 2] == "'":
        return start + 3
    if start + 1 < n and line[start + 1] == "\\":
        j = start + 2
        if j + 1 < n and line[j] == "u" and line[j + 1] == "{":
            end = line.find("}", j + 2)
            if end != -1 and end + 1 < n and line[end + 1] == "'":
                return end + 2
            return None
        if j + 2 < n and line[j] == "x" and line[j + 2] == "'":
            return j + 3
        if j + 1 < n and line[j + 1] == "'":
            return j + 2
    return None


def _raw_string_start(line: str, start: int) -> int | None:
    """Number of `#` delimiters when a raw string literal opens at `start`
    (`r"`, `r#"`, `br#"`, `cr"`, ...), else None."""
    if start > 0 and (line[start - 1].isalnum() or line[start - 1] == "_"):
        return None
    match = RAW_STRING_START_RE.match(line, start)
    if match is None:
        return None
    return len(match.group(1))


def count_rust_lines(lines: Iterable[str]) -> LineCounts:
    """Count physical and net (non-blank, non-comment) Rust lines.

    Comments, string literals (quoted, byte/C strings and raw strings) and
    char literals are tracked so a `//` or `/*` inside a literal never
    toggles comment state: the old scan let `/dev/*` inside a string open a
    phantom block comment that swallowed every following line of the file.
    """
    physical = 0
    net = 0
    block_comment_depth = 0
    # None, ("quoted", 0) or ("raw", hashes): the literal a line ended inside.
    string_state: tuple[str, int] | None = None

    for raw in lines:
        physical += 1
        line = raw.rstrip("\r\n")
        if not line.strip():
            continue

        idx = 0
        has_code = string_state is not None
        n = len(line)
        while idx < n:
            if block_comment_depth > 0:
                if line.startswith("/*", idx):
                    block_comment_depth += 1
                    idx += 2
                elif line.startswith("*/", idx):
                    block_comment_depth -= 1
                    idx += 2
                else:
                    idx += 1
                continue

            if string_state is not None:
                kind, hashes = string_state
                if kind == "raw":
                    closing = '"' + "#" * hashes
                    if line.startswith(closing, idx):
                        string_state = None
                        idx += len(closing)
                    else:
                        idx += 1
                elif line[idx] == "\\":
                    idx += 2
                elif line[idx] == '"':
                    string_state = None
                    idx += 1
                else:
                    idx += 1
                continue

            if line[idx].isspace():
                idx += 1
                continue
            if line.startswith("//", idx):
                break
            if line.startswith("/*", idx):
                block_comment_depth = 1
                idx += 2
                continue

            hashes = _raw_string_start(line, idx)
            if hashes is not None:
                has_code = True
                string_state = ("raw", hashes)
                idx = line.index('"', idx) + 1
                continue
            if line[idx] == '"':
                has_code = True
                string_state = ("quoted", 0)
                idx += 1
                continue
            if line[idx] == "'":
                end = _char_literal_end(line, idx)
                if end is not None:
                    has_code = True
                    idx = end
                    continue

            has_code = True
            idx += 1

        if has_code:
            net += 1

    return LineCounts(physical=physical, net=net)


def split_inline_test_block(lines: list[str]) -> tuple[list[str], list[str]]:
    """Split trailing inline `#[cfg(test)] mod ... { ... }` block if present.

    External `#[cfg(test)] #[path = "..."] mod tests;` declarations stay in the
    main slice because their body lives in the separate `*_tests.rs` file.
    """
    for i, line in enumerate(lines):
        if not CFG_TEST_RE.match(line):
            continue
        lookahead = lines[i + 1 : i + 6]
        if any(PATH_ATTR_RE.match(l) for l in lookahead):
            continue
        if any(re.match(r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{", l) for l in lookahead):
            return lines[:i], lines[i:]
    return lines, []


def classify_dead_code_attr(rel_path: str, line_text: str) -> str:
    stripped = line_text.strip()
    if "cfg_attr(not(windows)" in stripped:
        return "cfg_attr_not_windows"
    if "cfg_attr(not(test)" in stripped:
        return "cfg_attr_not_test"
    if "cfg_attr(" in stripped:
        return "cfg_attr_other"
    if rel_path in RATIFIED_ROLLBACK_ZONE_FILES:
        return "ratified_rollback_zone"
    return "plain"


def iter_rust_files(root: Path, subdirs: list[str]) -> list[Path]:
    found: list[Path] = []
    for sub in subdirs:
        base = root / sub
        if not base.exists():
            continue
        for dp, dirnames, filenames in os.walk(base):
            dirnames[:] = sorted(
                d for d in dirnames if d not in {"target", ".git", "vendor", "node_modules"}
            )
            for fn in sorted(filenames):
                if fn.endswith(".rs"):
                    found.append(Path(dp) / fn)
    return found


def is_test_path(rel_posix: str) -> bool:
    parts = rel_posix.split("/")
    if "tests" in parts or "benches" in parts or "examples" in parts:
        return True
    if rel_posix.endswith("_tests.rs"):
        return True
    return False


def analyze_repo(root: Path, oversized_threshold: int = OVERSIZED_THRESHOLD) -> dict:
    main_bucket = LineCounts()
    test_bucket = LineCounts()
    inline_test_bucket = LineCounts()
    oversized: list[OversizedFile] = []
    dead_code_sites: list[DeadCodeSite] = []

    rs_files = iter_rust_files(root, ["src", "crates", "tests"])
    main_file_count = 0
    test_file_count = 0

    for path in rs_files:
        rel = path.relative_to(root).as_posix()
        with path.open("r", encoding="utf-8", errors="replace") as f:
            lines = f.readlines()

        if is_test_path(rel):
            test_file_count += 1
            test_bucket.add(count_rust_lines(lines))
            continue

        main_file_count += 1
        main_lines, inline_test_lines = split_inline_test_block(lines)
        main_counts = count_rust_lines(main_lines)
        inline_counts = count_rust_lines(inline_test_lines)

        main_bucket.add(main_counts)
        inline_test_bucket.add(inline_counts)
        test_bucket.add(inline_counts)

        if len(lines) > oversized_threshold:
            oversized.append(
                OversizedFile(
                    path=rel,
                    physical=len(lines),
                    main_net=main_counts.net,
                    inline_test_physical=inline_counts.physical,
                )
            )

        for idx, text in enumerate(main_lines, start=1):
            if ALLOW_DEAD_CODE_RE.search(text):
                dead_code_sites.append(
                    DeadCodeSite(
                        path=rel,
                        line=idx,
                        category=classify_dead_code_attr(rel, text),
                        text=text.strip(),
                    )
                )

    oversized.sort(key=lambda item: (-item.physical, item.path))
    dead_code_counts: dict[str, int] = {}
    for site in dead_code_sites:
        dead_code_counts[site.category] = dead_code_counts.get(site.category, 0) + 1

    return {
        "main_bucket": {
            "files": main_file_count,
            "physical": main_bucket.physical,
            "net": main_bucket.net,
            "physical_with_inline_tests": main_bucket.physical + inline_test_bucket.physical,
        },
        "test_bucket": {
            "external_test_files": test_file_count,
            "physical": test_bucket.physical,
            "net": test_bucket.net,
            "inline_test_physical": inline_test_bucket.physical,
        },
        "oversized_threshold": oversized_threshold,
        "oversized_files": [asdict(item) for item in oversized],
        "dead_code_summary": dict(sorted(dead_code_counts.items())),
        "dead_code_sites": [asdict(site) for site in dead_code_sites],
    }


def format_markdown(report: dict) -> str:
    mb = report["main_bucket"]
    tb = report["test_bucket"]
    dc = report["dead_code_summary"]
    lines = [
        "# Code Governance Census Snapshot (`niubash#894`)",
        "",
        "Generated by `python3 scripts/count_code_size.py --markdown`.",
        "",
        "## Headline Buckets",
        "",
        "| Bucket | Files | Physical Lines | Net Lines (non-blank, non-comment) |",
        "| --- | ---: | ---: | ---: |",
        f"| Main (`src/` + `crates/*/src/`, excl. `*_tests.rs` & inline tests) | {mb['files']} | {mb['physical']} | {mb['net']} |",
        f"| Main (physical incl. inline `#[cfg(test)]`) | {mb['files']} | {mb['physical_with_inline_tests']} | — |",
        f"| Tests (`tests/` + `*_tests.rs` + inline `#[cfg(test)]`) | {tb['external_test_files']} (+ inline) | {tb['physical']} | {tb['net']} |",
        "",
        f"## Oversized Source Files (> {report['oversized_threshold']} physical lines)",
        "",
        "| File | Total Physical | Main Net | Inline `#[cfg(test)]` Physical |",
        "| --- | ---: | ---: | ---: |",
    ]
    for item in report["oversized_files"]:
        lines.append(
            f"| `{item['path']}` | {item['physical']} | {item['main_net']} | {item['inline_test_physical']} |"
        )

    lines.extend(
        [
            "",
            "## `allow(dead_code)` Inventory (Main Bucket)",
            "",
            "| Category | Count | Disposition |",
            "| --- | ---: | --- |",
            f"| `plain` | {dc.get('plain', 0)} | Must be proven live or deleted (Rule 3) |",
            f"| `ratified_rollback_zone` | {dc.get('ratified_rollback_zone', 0)} | Accepted Rule-3 exception: `plugins/assets.rs` rc rollback zone locked by 359.12 ratchet (`tests/rc_readonly_loader.rs`) |",
            f"| `cfg_attr_not_windows` | {dc.get('cfg_attr_not_windows', 0)} | Platform-gated (live on Windows; excluded from zombie count) |",
            f"| `cfg_attr_not_test` | {dc.get('cfg_attr_not_test', 0)} | Test-only helper; review for `#[cfg(test)]` scoping |",
        ]
    )
    if dc.get("cfg_attr_other", 0):
        lines.append(
            f"| `cfg_attr_other` | {dc['cfg_attr_other']} | Conditional suppression |"
        )

    plain_or_test = [
        s for s in report["dead_code_sites"] if s["category"] in {"plain", "cfg_attr_not_test"}
    ]
    if plain_or_test:
        lines.extend(["", "### Non-Platform / Non-Rollback Sites", ""])
        for site in plain_or_test:
            lines.append(f"- `{site['path']}:{site['line']}` (`{site['category']}`): `{site['text']}`")

    lines.append("")
    return "\n".join(lines)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="niubash#894 code governance counter")
    parser.add_argument(
        "--root",
        type=Path,
        default=Path(__file__).resolve().parent.parent,
        help="Repository root directory",
    )
    parser.add_argument("--json", action="store_true", help="Emit JSON output")
    parser.add_argument("--markdown", action="store_true", help="Emit Markdown snapshot")
    parser.add_argument(
        "--threshold",
        type=int,
        default=OVERSIZED_THRESHOLD,
        help="Oversized physical line threshold (default: 3000)",
    )
    args = parser.parse_args(argv)

    report = analyze_repo(args.root.resolve(), oversized_threshold=args.threshold)
    if args.json:
        json.dump(report, sys.stdout, indent=2, ensure_ascii=False)
        sys.stdout.write("\n")
    elif args.markdown:
        sys.stdout.write(format_markdown(report))
    else:
        mb = report["main_bucket"]
        tb = report["test_bucket"]
        print(
            f"main: files={mb['files']} physical={mb['physical']} net={mb['net']} "
            f"(with_inline_tests={mb['physical_with_inline_tests']})"
        )
        print(
            f"tests: external_files={tb['external_test_files']} physical={tb['physical']} "
            f"net={tb['net']} (inline_physical={tb['inline_test_physical']})"
        )
        print(f"oversized(>{report['oversized_threshold']}): {len(report['oversized_files'])}")
        print(f"dead_code: {report['dead_code_summary']}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
