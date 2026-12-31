#!/usr/bin/env python3
"""Link probes.rs against exactly the libraries emitted by suite.py's Cargo build."""
import json
from pathlib import Path
import subprocess
import sys

out = Path(sys.argv[1]).resolve()
source = Path(__file__).resolve().with_name("probes.rs")
libs = {}
paths = set()
with (out / "cargo.jsonl").open() as data:
    for line in data:
        item = json.loads(line)
        paths.update(item.get("linked_paths", []))
        if item["reason"] != "compiler-artifact":
            continue
        name = item["target"]["name"]
        for filename in item["filenames"]:
            f = Path(filename)
            if f.suffix in (".rlib", ".so", ".dylib", ".dll"):
                paths.add(f"dependency={f.parent}")
            if f.suffix == ".rlib" and name in ("niubash_runtime", "ruline", "readline"):
                assert name not in libs, name
                libs[name] = f
assert len(libs) == 3, libs
binary = out / "probes"
cmd = ["rustc", "--edition=2021", source, "-o", binary]
for name, filename in libs.items():
    cmd.extend(["--extern", f"{name}={filename}"])
cmd.extend(f"-L{path}" for path in sorted(paths))
subprocess.run(cmd, check=True)
for name, args in (("observations", []), ("sweep", ["--sweep"])):
    result = subprocess.run([binary, *args], capture_output=True)
    (out / f"{name}.tsv").write_bytes(result.stdout)
    (out / f"{name}.err").write_bytes(result.stderr)
    (out / f"{name}.rc").write_text(f"{result.returncode}\n")
    print(name, len(result.stdout.splitlines()) - 1, "rows, exit", result.returncode)
    sys.stderr.buffer.write(result.stderr)
    result.check_returncode()
