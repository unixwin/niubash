#!/usr/bin/env python3
"""Inspect checkout steps and exercise the reviewed CI shell bodies in fresh directories."""
import argparse
import json
import os
import shutil
import subprocess
from pathlib import Path

import yaml

VERIFY = Path("scripts/release/verify-rubash-pin.py")
PIN = VERIFY.with_name("rubash-pin.json")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tree", type=Path)
    parser.add_argument("output", type=Path, help="new directory to keep the isolated checkouts")
    args = parser.parse_args()
    base = args.output.resolve()
    base.mkdir()
    jobs = yaml.safe_load((args.tree / ".github/workflows/ci.yml").read_bytes())["jobs"]
    steps = {name: step["run"] for name, job in jobs.items() for step in job["steps"]
             if step.get("name") == "Checkout rubash path dependency"}
    body = steps["build-and-test"]
    pin = json.loads((args.tree / PIN).read_bytes())["rubash_rev"]
    results = {"pin": pin, "same_as_build": [job for job in steps if steps[job] == body],
               "checkouts": steps, "probes": {}}

    def invoke(label, argv, event="pull_request"):
        proc = subprocess.run(argv, cwd=host, env=dict(os.environ, GITHUB_EVENT_NAME=event,
                              RUNNER_OS="Linux", LC_ALL="C"), capture_output=True, timeout=180)
        results["probes"][label] = {"rc": proc.returncode, "stdout_hex": proc.stdout.hex(),
                                   "stderr_hex": proc.stderr.hex()}
        return proc

    for event in ("pull_request", "push", "schedule"):
        host = base / event / "niubash"
        (host / VERIFY.parent).mkdir(parents=True)
        for f in (PIN, VERIFY):
            shutil.copyfile(args.tree / f, host / f)
        # The same script body is shared across the PR jobs. Invoke it once per event.
        proc = invoke(event, ["bash", "-eo", "pipefail", "-c", body], event)
        if proc.returncode == 0:
            rev = subprocess.check_output(["git", "-C", "../rubash", "rev-parse", "HEAD"], cwd=host)
            results["probes"][event]["revision"] = rev.decode().strip()
        if event != "pull_request":
            continue
        cli = ["python3", str(VERIFY)]
        invoke("audit", cli + ["--checkout", "../rubash"])
        invoke("self_test", cli + ["--self-test"])
        invoke("fresh", cli + ["--fetch-into", "fresh"])
        (host / "existing").mkdir()
        sentinel = host / "existing/keep"
        sentinel.write_bytes(b"unchanged\n")
        invoke("existing", cli + ["--fetch-into", "existing"])
        assert sentinel.read_bytes() == b"unchanged\n" and list(sentinel.parent.iterdir()) == [sentinel]
        invoke("conflict", cli + ["--checkout", "../rubash", "--fetch-into", "other"])
        assert not (host / "other").exists()
    print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
