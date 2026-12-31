"""Use --out DIR for a new recording. Give case IDs to run a subset."""
import argparse
import json
from pathlib import Path
import tempfile

from provenance import embedded_versions

from battery import CASES, Trial, ROOT
import cases  # noqa: F401  (registers the stimuli)


def record(folder, key):
    title, ref, fn = CASES[key]
    c = Trial(folder / key, key, title, ref)
    fn(c)
    return c.finish()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("ids", nargs="*")
    args = parser.parse_args()
    embedded_versions()  # Refuse to mislabel a different embedded editor.
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="c57-", dir=ROOT.parent) as folder:
        for key in args.ids or sorted(CASES):
            r = record(Path(folder), key)
            path = args.out / (key + ".json")
            path.write_text(json.dumps(r, indent=2) + "\n")
            diffs = [x for x in r["checks"] if x["niu"] != x["reference"]]
            print(key, r["verdict"], r["title"], str(diffs)[:650] if diffs else "", flush=True)


if __name__ == "__main__":
    main()
