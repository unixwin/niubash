#!/usr/bin/env python3
"""Run the exact head test against an already-built historical control binary."""
import argparse
import os
from pathlib import Path
import subprocess

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("main", type=Path, help="main checkout after cargo test")
parser.add_argument("head", type=Path, help="PR checkout containing the integration test")
parser.add_argument("control", type=Path, help="old or uptake checkout with a built niu")
args = parser.parse_args()
binary = (args.control / "target/debug/niu").resolve(strict=True)
test = (args.head / "tests/issue1391_1479_engine.rs").resolve(strict=True)
debug = (args.main / "target/debug").resolve(strict=True)
# Reuse the exact portable-pty library Cargo built for main's copy of this
# integration test. No shell implementation is linked into the test process.
(pty,) = debug.rglob("libportable_pty-*.rlib")
deps = sorted({p.parent for glob in ("*.rlib", "*.so") for p in debug.rglob(glob)})
env = dict(os.environ, CARGO_BIN_EXE_niu=str(binary), CARGO_MANIFEST_DIR=str(args.head.resolve()),
           NIU_INTERACTIVE_TESTS="1")
runner = binary.parent / "control-tests"
compile_result = subprocess.run(
    ["rustc", "--test", "--edition=2021", str(test), "--extern", f"portable_pty={pty}",
     *(f"-Ldependency={p}" for p in deps), "-o", str(runner)], env=env
)
if compile_result.returncode:
    raise SystemExit(compile_result.returncode)
raise SystemExit(subprocess.run([runner, "--test-threads=1", "--nocapture"], env=env).returncode)
