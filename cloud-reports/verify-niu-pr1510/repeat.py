"""Repeat the runtime suite and the two stopped-job tests without changing the source."""
from pathlib import Path
import os
import subprocess
import sys

from compare import test_result

JOBS = {
    "1131": "shell::invocation_name_tests::issue1131_stopped_jobs_defer_exit_and_honor_jobs_listing_latch",
    "2859": "shell::tests::issue2859_background_jobs_segment_follows_session_jobs",
}


def repeat(out):
    revision = subprocess.check_output(["git", "rev-parse", "HEAD"])
    assert revision == (out / "revision").read_bytes()

    def run(label, *args):
        command = ["cargo", "test", "--locked", "-p", "niubash-runtime", "--lib", *args]
        with (out / f"{label}.log").open("wb") as log:
            status = subprocess.run(command, stdout=log, stderr=subprocess.STDOUT,
                                    env=dict(os.environ, RUST_TEST_THREADS="1", CARGO_TERM_COLOR="never"))
        (out / f"{label}.exit").write_text(f"{status.returncode}\n")
        return test_result(out, label)

    for trial in (2, 3):
        print(out.name, trial, run(f"runtime-{trial}")[0], flush=True)
    for key, name in JOBS.items():
        results = []
        for trial in range(1, 21):
            counts, failed, _, names = run(f"job-{key}-{trial}", "--", "--exact", name)
            assert names == {name} and sum(counts[:2]) == 1
            results.append("F" if failed else "P")
        print(out.name, name, "".join(results), flush=True)


if __name__ == "__main__":
    repeat(Path(sys.argv[1]))
