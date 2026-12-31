"""Run at the root of one checkout. Measure and compile its actual wizard source."""
from hashlib import sha256
from pathlib import Path
import re
import subprocess
import sys

SRC = Path("crates/niubash-runtime/src")
RC = SRC / "setup_wizard_rc.rs"
ZH = SRC / "setup_wizard_rc_zh.rs"
WIZARD = SRC / "setup_wizard.rs"
START = b"/// Built-in Chinese (Simplified)"
INCLUDE = b'include!("setup_wizard_rc_zh.rs");\n'
# Capture Rust literals as source. rustc handles escapes and line continuations.
STRING = rb'"(?:[^"\\]|\\.)*"'
ARMS = re.compile(rb'^        (' + STRING + rb') =>\s*(' + STRING + rb'),$', re.M | re.S)


def section(data, start, end):
    i = data.index(start)
    return data[i:data.index(end, i)]


def locations(data, prefix):
    return [i for i, line in enumerate(data.splitlines(), 1) if line.startswith(prefix)]


def exercise_table(out, wizard, table, pairs):
    # Keep the real cfg and fallback. On Linux the excluded key must miss.
    code = section(wizard, b"/// UI language for the setup wizard.", b"/// How the ")
    code += section(wizard, b"fn fill(", b"/// Unwrap an ")
    code += section(wizard, b"pub(crate) fn session_apply_notice(", b"// \xe2\x94\x80")
    code += table
    code += b"\nfn main() {\n    let pairs = [\n"
    for key, value in pairs:
        code += b"(" + key + b", " + value + b"),\n"
    code += br'''    ];
    assert!(wizard_lang_is_chinese());
    let mut keys = std::collections::HashSet::new();
    for (key, value) in pairs {
        assert!(keys.insert(key));
        let gated = key == "fail after setup, restart niu or run \x60wpm links rebuild\x60.";
        let expected = if gated && !cfg!(windows) { None } else { Some(value) };
        assert_eq!(zh(key), expected);
        assert_eq!(Lang::Zh.tr(key), expected.unwrap_or(key));
        assert_eq!(Lang::En.tr(key), key);
        assert_eq!(key.matches("{}").count(), value.matches("{}").count());
        println!("{key:?}\t{:?}\t{:?}", zh(key), Lang::Zh.tr(key));
    }
    for key in ["", "Welcome to Niubash ", "skip", "UNKNOWN\n{}"] {
        assert_eq!(zh(key), None);
        assert_eq!(Lang::Zh.tr(key), key);
        println!("miss\t{:?}", Lang::Zh.tr(key));
    }
    println!("filled\t{:?}", fill(Lang::Zh.tr("pack '{}' skipped ('{}' not found on PATH)"),
                                 &[&"AAA", &"BBB"]));
    println!("apply\t{:?}", session_apply_notice());
    println!("failed\t{:?}", session_apply_failed_notice());
}
'''
    rust = out / "vocabulary.rs"
    rust.write_bytes(code)
    exe = out / "vocabulary"
    subprocess.run(["rustc", "--edition", "2021", rust, "-o", exe], check=True)
    run = subprocess.run([exe], env={"NIU_LANG": "zh"}, capture_output=True)
    for stream in ("stdout", "stderr"):
        (out / f"table.{stream}").write_bytes(getattr(run, stream))
    (out / "table.status").write_text(f"{run.returncode}\n")
    run.check_returncode()
    assert not run.stderr
    print("table output", len(run.stdout), sha256(run.stdout).hexdigest())
    print(*run.stdout.decode().splitlines()[len(pairs):], sep="\n")


def measure(out):
    out.mkdir(exist_ok=True, parents=True)
    subprocess.run(["git", "diff", "--exit-code", "HEAD", "--", str(SRC)], check=True)
    (out / "revision").write_bytes(subprocess.check_output(["git", "rev-parse", "HEAD"]))
    files = [RC, ZH] if ZH.exists() else [RC]
    subprocess.run(["rustfmt", "--edition", "2021", "--check", *files], check=True)
    rc, wizard = RC.read_bytes(), WIZARD.read_bytes()
    block = ZH.read_bytes() if ZH.exists() else rc[rc.index(START):]
    assert block.startswith(START) and block.endswith(b"\n")
    pairs = ARMS.findall(block)
    assert len(pairs) + 1 == block.count(b"=>") and pairs
    for path in files:
        data = path.read_bytes()
        (out / path.name).write_bytes(data)
        print(path.name, "lines", data.count(b"\n"), "bytes", len(data),
              "fn zh", locations(data, b"fn zh("),
              "functions", len(locations(data, b"fn ")),
              "test attrs", data.count(b"#[test]"))
    print("wizard includes rc", locations(wizard, b'include!("setup_wizard_rc.rs");'))
    print("rc includes zh", locations(rc, INCLUDE.rstrip()))
    for name in (b"generate_rc", b"write_primary_rc", b"timestamp_id"):
        print(name.decode(), locations(rc, b"fn " + name + b"("))
    print("doc line in table owner", locations(ZH.read_bytes() if ZH.exists() else rc, START))
    print("table", block.count(b"\n"), "lines", len(block), "bytes", sha256(block).hexdigest())
    print("blank lines", sum(not x.strip() for x in block.splitlines()))
    print("literal arms", len(pairs), "windows attrs", block.count(b"#[cfg(windows)]"))
    print("fallback line in table", locations(block, b"        _ => return None,"))
    print("templates with arguments", sum(b"{}" in k for k, v in pairs))
    print("placeholders per side", [sum(pair[i].count(b"{}") for pair in pairs) for i in (0, 1)])
    exercise_table(out, wizard, block, pairs)


if __name__ == "__main__":
    measure(Path(sys.argv[1]).resolve())
