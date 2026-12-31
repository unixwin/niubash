"""Stage the C99 dependencies once, then use normal Cargo commands."""

from pathlib import Path
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
VENDOR = ROOT / "vendor" / "c99"
ENGINE = "305f14c0d43e6380fdd6825da6b3515f0367f0a2"
EDITOR = "ff34aee5504e490842b813bab2f2c32570d76610"  # Niubash main
RULINE_MAIN = "6ac3769e0f0cb8d34d3a477cdc0e51bc0f0b726c"
RULINE_C99 = "df33eec5fb4da90062fd24c94fcd5f08fdaab50e"


def stage(name, base, patch):
    source = ROOT.parent / name
    dest = VENDOR / name
    if dest.exists():
        # Refuse to overwrite a different tree or discard local edits.
        if subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=dest).strip() != base.encode():
            raise SystemExit(f"Unexpected base in {dest}")
        subprocess.run(["git", "apply", "--reverse", "--check"], cwd=dest, input=patch, check=True)
        return
    with tempfile.TemporaryDirectory(dir=VENDOR) as staging:
        clone = Path(staging) / name
        subprocess.run(["git", "clone", "--quiet", "--no-checkout", source, clone], check=True)
        subprocess.run(["git", "-c", "core.autocrlf=false", "checkout",
                        "--quiet", "--detach", base], cwd=clone, check=True)
        subprocess.run(["git", "apply"], cwd=clone, input=patch, check=True)
        clone.rename(dest)


if __name__ == "__main__":
    VENDOR.mkdir(parents=True, exist_ok=True)
    stage("rubash", ENGINE, (HERE / "rubash.patch").read_bytes())
    # Ruline main has unrelated changes since Niubash's editor pin. One
    # context line keeps the module declaration independent of those edits.
    diff = subprocess.check_output(
        ["git", "diff", "--no-ext-diff", "--no-color", "-U1", RULINE_MAIN, RULINE_C99, "--", "readline-abi"],
        cwd=ROOT.parent / "ruline",
    )
    stage("ruline", EDITOR, diff)
