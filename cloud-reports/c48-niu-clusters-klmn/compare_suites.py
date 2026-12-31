#!/usr/bin/env python3
"""Summarize two complete cargo test --workspace --no-fail-fast logs."""
import argparse
from collections import Counter
import json
from pathlib import Path
import re
import sys

TARGET = re.compile(r'^ +(?:Running (.+?) \(.*\)|Doc-tests (.+))$')
SUMMARY = re.compile(r'^test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; '
                     r'(\d+) ignored; (\d+) measured; (\d+) filtered out;')


def read_log(path):
    totals = Counter()
    names = set()
    targets = {}
    current = None
    failure_list = None
    for line in path.read_text(errors='replace').splitlines():
        if target := TARGET.match(line):
            if current is not None:
                raise ValueError(f'Missing result for {current} in {path}')
            current = target[1] or 'Doc-tests ' + target[2]
        elif match := SUMMARY.match(line):
            if not current or current in targets:
                raise ValueError(f'Missing or duplicate target {current} in {path}')
            counts = dict(zip(('passed', 'failed', 'ignored', 'measured', 'filtered'),
                              map(int, match.groups())))
            # The live progress line can be interrupted by child output.
            # Use libtest's final per-target failure list instead.
            if counts['failed']:
                if not failure_list or len(failure_list) != counts['failed']:
                    raise ValueError(f'Incomplete failure list for {current} in {path}')
                names.update(f'{current}::{name}' for name in failure_list)
            failure_list = None
            totals.update(counts)
            targets[current] = sum(counts.values())
            current = None
        elif line == 'failures:':
            failure_list = []
        elif failure_list is not None and line.startswith('    '):
            failure_list.append(line.strip())
    if current or not targets or len(names) != totals['failed']:
        raise ValueError(f'Incomplete results in {path}, last target {current}, {totals}')
    return dict(targets=len(targets), **totals, failures=sorted(names)), targets


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('main', type=Path)
    parser.add_argument('branch', type=Path)
    args = parser.parse_args()
    before, old = read_log(args.main)
    after, new = read_log(args.branch)
    added = sorted(set(after['failures']) - set(before['failures']))
    removed = sorted(set(before['failures']) - set(after['failures']))
    delta = {key: new.get(key, 0) - old.get(key, 0) for key in sorted(old.keys() | new.keys())
             if old.get(key) != new.get(key)}
    print(json.dumps(dict(main=before, branch=after, added=added, removed=removed,
                          target_size_changes=delta), indent=2))
    return int(bool(added or old.keys() - new.keys() or any(v < 0 for v in delta.values())))


if __name__ == '__main__':
    sys.exit(main())
