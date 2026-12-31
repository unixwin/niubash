"""Run the pinned C86 corpus once with the specified executables on Linux."""
import argparse
import json
import multiprocessing
import os
from pathlib import Path
import subprocess
import sys
import tempfile

SOURCE = "e6ba039cae106104009c25d755b6306d838da10c:cloud-reports/c86-fuzz-700000"
HERE = Path(__file__).resolve().parent


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bash", type=Path)
    parser.add_argument("niu", type=Path)
    args = parser.parse_args()
    bash = args.bash.resolve(strict=True)
    if not subprocess.check_output([bash, "--version"]).startswith(b"GNU bash, version 5.3.20("):
        parser.error("use the local Bash 5.3.20 build")
    # Only read the three files at the exact C86 object. Import the runner
    # from a temporary copy so the recorded reference comes from this Bash.
    with tempfile.TemporaryDirectory() as folder:
        for filename in ("run.py", "generate.py", "corpus.jsonl"):
            data = subprocess.check_output(["git", "show", f"{SOURCE}/{filename}"], cwd=HERE)
            if filename == "run.py":
                old = b'BASH = Path("/usr/bin/bash")'
                if data.count(old) != 1:
                    raise ValueError("unrecognized C86 runner")
                data = data.replace(old, b"BASH = Path(os.environ['C107_BASH'])")
            (Path(folder) / filename).write_bytes(data)
        os.environ["C107_BASH"] = str(bash)
        sys.path.insert(0, folder)
        import run
        run.NIU = args.niu.resolve(strict=True)
        cases = run.cases()  # verifies the exact seed derivation against corpus.jsonl
        with multiprocessing.get_context("fork").Pool(3) as pool:
            for result in pool.imap(run.run, cases, chunksize=4):
                print(json.dumps(result))


if __name__ == "__main__":
    main()
