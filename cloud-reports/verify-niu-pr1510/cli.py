"""Probe the just-built Linux niu. Use sibling result directories on both runs."""
from hashlib import sha256
import json
from pathlib import Path
import subprocess
import sys

BAD = ["setup", "--preset", "no-such-1510"]
MINIMAL = ["setup", "--preset", "minimal"]
ZH = {"NIU_LANG": "zh_CN"}
SEED = b"# user\r\nexport KEEP='yes'"  # no trailing LF
# name, argv, language overrides, home setup/action, expected substring
CASES = [
    ("wizard-zh", ["setup"], ZH, "create", "欢迎来到 Niubash"),
    ("wizard-en", ["setup"], {"NIU_LANG": "en"}, "create", "Welcome to Niubash"),
    ("fresh", MINIMAL, ZH, "create", "预设已应用"),
    ("existing", MINIMAL, ZH, "seed", "请自行审阅后手动应用"),
    ("dangling", MINIMAL, ZH, "symlink", "未做任何改动"),
    ("override-zh", BAD, {"NIU_LANG": "ZH-tw"}, "reject", "未知预设"),
    ("override-en", BAD, {"NIU_LANG": "en", "LC_ALL": "zh_CN"}, "reject", "unknown preset"),
    ("lc-zh", BAD, {"NIU_LANG": "", "LC_ALL": "zh_CN"}, "reject", "未知预设"),
    ("lc-en", BAD, {"LANG": "zh_CN"}, "reject", "unknown preset"),
    ("lang-zh", BAD, {"LC_ALL": "", "LANG": "zh_CN"}, "reject", "未知预设"),
    ("help", [*BAD, "--help"], ZH, "read", "Usage"),
    ("policy", ["setup", "--rc-policy=primary-only"], ZH, "read", "NIU_RC_POLICY"),
    ("conflict", [*MINIMAL, "--rc-policy=primary-only"], ZH, "reject", "separate runs"),
]


def run(out):
    niu = Path("target/debug/niu").resolve(strict=True)
    homes = out / "homes"
    homes.mkdir()
    # Reuse one absolute path across cases and revisions. Never normalize output.
    home = out.parent / "home"
    common = dict(HOME=str(home), USERPROFILE=str(home), PATH="/usr/bin:/bin",
                  NIU_PLUGIN_SOURCES_ROOT=str(home / "sources"), LC_ALL="C", LANG="C")
    state = home / ".niubash"
    rc = home / ".niubashrc"
    sample = state / "candidates/setup-proposed.niubashrc"
    pending = state / "setup-apply-pending"
    done = state / ".setup-done"
    journal = state / "setup-journal.json"
    captures = {}
    generated = None
    for name, argv, overrides, action, expected in CASES:
        home.mkdir()
        try:
            if action == "seed":
                rc.write_bytes(SEED)
            if action == "symlink":
                rc.symlink_to("missing-target")
            env = common | overrides
            p = subprocess.run([niu, *argv], cwd=home, env=env, timeout=30,
                               stdin=subprocess.DEVNULL, capture_output=True)
            print(name, p.returncode, len(p.stdout), len(p.stderr), flush=True)
            record = dict(argv=argv, overrides=overrides, exit=p.returncode,
                          stdout=p.stdout.decode(), stderr=p.stderr.decode())
            captures[name] = record
            assert b"\x1b" not in p.stdout + p.stderr, name
            if action == "reject":
                assert p.returncode > 0 and not p.stdout and expected.encode() in p.stderr, record
            else:
                assert p.returncode == 0 and not p.stderr and expected.encode() in p.stdout, record
            if action in ("read", "reject"):
                assert not any(f.exists() for f in (rc, sample, pending, done, journal)), name
                continue
            assert done.read_bytes() == b""
            receipt = json.loads(journal.read_bytes())
            assert receipt["preset"] == "minimal"
            if action == "create":
                assert pending.read_bytes() == b"" and not sample.exists()
                assert receipt["rc_created"] and "rc_sample" not in receipt
                data = rc.read_bytes()
            else:
                assert "rc_created" not in receipt and receipt["rc_sample"] == str(sample)
                assert not pending.exists()
                assert f"diff -u {rc} {sample}".encode() in p.stdout
                if action == "seed":
                    assert rc.read_bytes() == SEED
                else:
                    assert str(rc.readlink()) == "missing-target" and not rc.exists()
                data = sample.read_bytes()
            assert not list((state / "backups").glob("*"))
            assert data.startswith(b"# Niubash interactive rc")
            if generated is None:
                generated = data
            assert data == generated, name
            record["rc_action"] = action
            record["pending"] = pending.exists()
            record["done"] = done.exists()
        finally:
            home.rename(homes / name)

    print("rc", len(generated), sha256(generated).hexdigest())
    output = dict(environment=common, seeded_rc=SEED.decode(),
                  generated_rc=generated.decode(), cases=captures)
    # UTF-8 strict decoding and JSON escaping preserve all bytes including CR/LF.
    (out / "cli.json").write_bytes((json.dumps(output, ensure_ascii=False, indent=2) + "\n").encode())


if __name__ == "__main__":
    run(Path(sys.argv[1]).resolve())
