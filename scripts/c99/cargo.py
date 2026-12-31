"""Run Cargo with the C99 host API patch in a private copy of ../rubash."""

import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
BASE = "305f14c0d43e6380fdd6825da6b3515f0367f0a2"


def engine_source():
    patch = HERE / "rubash.patch"
    key = hashlib.sha256(patch.read_bytes()).hexdigest()[:12]
    target = ROOT / "target"
    target.mkdir(exist_ok=True)
    source = target / f"rubash-{BASE[:10]}-{key}"
    if not source.exists():
        # Use committed files only. Never apply a patch to the sibling tree.
        with tempfile.TemporaryDirectory(dir=target) as staging:
            clone = Path(staging) / "rubash"
            subprocess.run(["git", "clone", "--quiet", "--no-checkout",
                            ROOT.parent / "rubash", clone], check=True)
            subprocess.run(["git", "-c", "core.autocrlf=false", "checkout",
                            "--quiet", "--detach", BASE], cwd=clone, check=True)
            subprocess.run(["git", "apply", patch], cwd=clone, check=True)
            clone.rename(source)
    return source


if __name__ == "__main__":
    path = json.dumps(engine_source().as_posix(), ensure_ascii=False)
    override = f'patch."https://github.com/unixwin/rubash.git".rubash.path={path}'
    sys.exit(subprocess.call(["cargo", "--config", override, *sys.argv[1:]], cwd=ROOT))
