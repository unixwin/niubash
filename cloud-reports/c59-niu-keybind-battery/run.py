"""Run selected cases into a new or scratch directory. See the parent report."""
import argparse
from concurrent.futures import ProcessPoolExecutor, as_completed
import json
from pathlib import Path
import platform
import subprocess
import sys
import traceback

from cases import CASES
from harness import BASH, NIU, ROOT, STRACE, ENV, RC, digest, observe, run_pair


def output(*cmd):
    return subprocess.check_output(cmd, cwd=ROOT, text=True).strip()


def save(file, data):
    file.write_text(json.dumps(data, indent=2, ensure_ascii=True) + "\n")


def execute(c, directory, reference):
    pair = run_pair(c, reference)
    save(directory / (c["id"] + ".json"), pair)
    a, b = (str(observe(pair[x]))[:250] for x in ("niu", "gnu"))
    return f"{c['id']} {pair['verdict']} {a}" + (" vs " + b if a != b else "")


def main(corpus=CASES):
    parser = argparse.ArgumentParser()
    parser.add_argument("out", type=Path)
    parser.add_argument("ids", nargs="*", help="optional case IDs or group prefixes")
    parser.add_argument("-j", type=int, default=3)
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    cases = [c for c in corpus if not args.ids or c["id"].startswith(tuple(args.ids))]
    assert cases and len({c["id"] for c in cases}) == len(cases)
    version = output(BASH, "--version").splitlines()[0]
    ref = "UNCALIBRATED " + version
    info = dict(reference=ref, bash_sha256=digest(BASH), niu=output(NIU, "--version"),
                niu_sha256=digest(NIU), head=output("git", "rev-parse", "HEAD"),
                rubash=output("git", "-C", "../rubash", "rev-parse", "HEAD"),
                platform=platform.platform(), python=sys.version, env=ENV, rc=RC,
                strace=output(STRACE, "--version").splitlines()[0])
    save(args.out / "environment.json", info)
    errors = []
    with ProcessPoolExecutor(max_workers=args.j) as pool:
        jobs = {pool.submit(execute, c, args.out, ref): c["id"] for c in cases}
        for job in as_completed(jobs):
            try:
                print(job.result(), flush=True)
            except Exception:
                errors.append(jobs[job])
                traceback.print_exc()
    if errors:
        sys.exit(f"Failed cases: {sorted(errors)}")


if __name__ == "__main__":
    main()
