#!/usr/bin/env python3
"""Select the affected files from the repository's own #894 counter."""
import json
import subprocess
import sys

data = json.loads(subprocess.check_output(
    [sys.executable, "scripts/count_code_size.py", "--json", "--threshold", "0"]
))
print(json.dumps({
    "commit": subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip(),
    "main_bucket": data["main_bucket"],
    "test_bucket": data["test_bucket"],
    "affected": [row for row in data["oversized_files"]
                 if row["path"].endswith(("/readline_live.rs", "/readline_live_pending.rs"))],
}, indent=2))
