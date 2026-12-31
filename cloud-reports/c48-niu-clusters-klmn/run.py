#!/usr/bin/env python3
"""Compare raw streams and status. Write lossless ASCII probe records as JSONL."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import tempfile

from cases import CASES, FILES


def run(shell, case):
    with tempfile.TemporaryDirectory() as home:
        root = Path(home)
        (root / 'empty').mkdir()
        for name, body in FILES.items():
            (root / name).write_bytes(body.encode('ascii'))
        result = subprocess.run(
            case['argv'], executable=shell, cwd=home, timeout=10,
            env=dict(PATH='/usr/bin:/bin', LC_ALL='C', HOME=home, **case['env']),
            input=case['stdin'].encode('ascii'), capture_output=True,
        )
        return result.stdout, result.stderr, result.returncode


def record(triple):
    out, err, status = triple
    # Fail loudly if a probe stops producing ASCII. No replacement or stripping.
    return dict(out=out.decode('ascii'), err=err.decode('ascii'), status=status)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('niu', type=Path)
    args = parser.parse_args()
    niu = args.niu.resolve(strict=True)
    bash = '/usr/bin/bash'
    version = subprocess.check_output([bash, '--version'], env={'LC_ALL': 'C'})
    label = version.splitlines()[0].decode('ascii') + ' UNCALIBRATED'
    print(json.dumps(dict(reference=label, candidate=subprocess.check_output(
        [niu, '--version']).decode().splitlines()[:2]), ensure_ascii=False))
    print(label, file=sys.stderr)
    mismatches = []
    for case in CASES:
        reference = run(bash, case)
        candidate = run(niu, case)
        same = reference == candidate
        if not same:
            mismatches.append(case['id'])
        print(json.dumps(dict(**case, bash=record(reference), niu=record(candidate), same=same)))
    print(f'{len(CASES)} probes, {len(mismatches)} differences', *mismatches, file=sys.stderr)
    return int(bool(mismatches))


if __name__ == '__main__':
    sys.exit(main())
