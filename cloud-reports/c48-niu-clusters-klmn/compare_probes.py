#!/usr/bin/env python3
"""Verify paired captures, count differing fields and fail for any remaining delta."""
import argparse
from collections import Counter
import json
from pathlib import Path
import sys

from cases import CASES


def read_capture(path):
    with path.open(encoding='utf-8') as stream:
        label = json.loads(next(stream))['reference']
        rows = [json.loads(line) for line in stream]
    for case, row in zip(CASES, rows, strict=True):
        if case != {key: row[key] for key in case}:
            raise ValueError(f'Probe input changed in {path} at {case["id"]}')
        if row['same'] != (row['bash'] == row['niu']):
            raise ValueError(f'Invalid equality flag in {path} at {case["id"]}')
    return label, rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('before', type=Path)
    parser.add_argument('after', type=Path)
    args = parser.parse_args()
    label, before = read_capture(args.before)
    other, after = read_capture(args.after)
    if label != other:
        raise ValueError(f'Different references: {label} vs {other}')
    print(label)
    counts = {cluster: Counter() for cluster in 'KLMN'}
    for old, new in zip(before, after, strict=True):
        if old['bash'] != new['bash']:
            raise ValueError(f'Reference changed at {old["id"]}')
        group = counts[old['id'][0]]
        group['probes'] += 1
        for field in ('out', 'err', 'status'):
            group[field] += old['bash'][field] != old['niu'][field]
        group['before'] += not old['same']
        group['after'] += not new['same']
    counts['Total'] = sum(counts.values(), Counter())
    columns = ('probes', 'out', 'err', 'status', 'before', 'after')
    print('cluster', *columns, sep='\t')
    for name, group in counts.items():
        print(name, *(group[field] for field in columns), sep='\t')
    return int(bool(counts['Total']['after']))


if __name__ == '__main__':
    sys.exit(main())
