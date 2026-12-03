#!/usr/bin/env python3
r"""Runtime probe for the installer's PATH editing (niubash#1144).

Since niubash#1144 the installer edits two PATH values: the user PATH for a
per-user install and the system PATH (HKLM ...\Session Manager\Environment)
for an all-users install. A mistake on the system value breaks every account
on the machine, so the edit is entry-exact (`PathHasEntry`,
`PathWithEntryAppended`, `PathWithoutEntries` in `installer/niubash.iss`
[Code]). `tests/installer_surface.rs` is the static leg (which registry
values may be written, and only from which mode); this script is the runtime
leg for the string logic itself, executed by Inno Setup's own Pascal engine
rather than re-implemented:

  1. the [Code] section of installer/niubash.iss is copied VERBATIM into a
     throwaway harness script with its own AppId (never the product's);
  2. the harness's InitializeSetup runs the PATH vectors below through the
     real functions, writes one PASS/FAIL line per vector to the file named
     by `/OUT=`, and returns False — Setup aborts before its wizard, so
     nothing is installed, no directory is created, and no registry value
     is read or written;
  3. ISCC compiles the harness, the resulting setup runs silently, and this
     script reports the lines.

Needs Inno Setup 6 (ISCC.exe) — found on PATH, in the standard install
locations, or through `--iscc`. Windows only.

Usage:

    python scripts/installer-path-probe.py
    python scripts/installer-path-probe.py --iscc "C:\path\to\ISCC.exe" --keep

Exit code 0 = every vector held; 1 = a vector failed; 2 = inputs unusable.
"""

from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
SCRIPT = REPO / "installer" / "niubash.iss"

APP = r"C:\Tools\Niubash"
BIN = APP + r"\winuxcmd\bin"

# (function, name, arguments..., expected)
HAS_CASES = [
    ("plain entry", r"C:\A;C:\Tools\Niubash;D:\B", APP, True),
    ("case and trailing separator", r"C:\A;c:\tools\niubash\;D:\B", APP, True),
    ("quoted entry", 'C:\\A;"C:\\Tools\\Niubash";D:\\B', APP, True),
    ("padded entry", r"C:\A; C:\Tools\Niubash ;D:\B", APP, True),
    ("prefix of a longer entry", r"C:\Tools\Niubash2;C:\A", APP, False),
    ("child of the entry", BIN, APP, False),
    ("empty PATH", "", APP, False),
]

APPEND_CASES = [
    ("after an entry", r"C:\A", APP, r"C:\A;C:\Tools\Niubash"),
    ("after a trailing separator", "C:\\A;", APP, r"C:\A;C:\Tools\Niubash"),
    ("into an empty PATH", "", APP, APP),
]

WITHOUT_CASES = [
    (
        "both entries, middle",
        r"C:\A;C:\Tools\Niubash;C:\Tools\Niubash\winuxcmd\bin;D:\B",
        r"C:\A;D:\B",
    ),
    ("only entry", APP, ""),
    ("both entries only", APP + ";" + BIN, ""),
    (
        "spelling variants",
        r"C:\A;c:\TOOLS\niubash\;C:\TOOLS\NIUBASH\WINUXCMD\BIN\;D:\B",
        r"C:\A;D:\B",
    ),
    (
        "longer entries sharing the prefix survive",
        r"C:\Tools\Niubash2;C:\Tools\Niubash\winuxcmd\binx;C:\Tools\Niubash",
        r"C:\Tools\Niubash2;C:\Tools\Niubash\winuxcmd\binx",
    ),
    (
        "empty entries and trailing separator survive",
        "C:\\A;;C:\\Tools\\Niubash;D:\\B;",
        "C:\\A;;D:\\B;",
    ),
    (
        "unexpanded entries survive",
        r"%USERPROFILE%\bin;C:\Tools\Niubash\winuxcmd\bin;%SystemRoot%",
        r"%USERPROFILE%\bin;%SystemRoot%",
    ),
    ("nothing to remove", r"C:\A;D:\B", r"C:\A;D:\B"),
    ("empty PATH", "", ""),
]


def pascal(text: str) -> str:
    return "'" + text.replace("'", "''") + "'"


def harness(code_section: str, out_dir: Path) -> str:
    calls = []
    for name, path, directory, expected in HAS_CASES:
        calls.append(
            f"  ProbeBool({pascal('PathHasEntry: ' + name)}, "
            f"PathHasEntry({pascal(path)}, {pascal(directory)}), "
            f"{'True' if expected else 'False'});"
        )
    for name, path, directory, expected in APPEND_CASES:
        calls.append(
            f"  ProbeStr({pascal('PathWithEntryAppended: ' + name)}, "
            f"PathWithEntryAppended({pascal(path)}, {pascal(directory)}), "
            f"{pascal(expected)});"
        )
    for name, path, expected in WITHOUT_CASES:
        calls.append(
            f"  ProbeStr({pascal('PathWithoutEntries: ' + name)}, "
            f"PathWithoutEntries({pascal(path)}, {pascal(APP)}, {pascal(BIN)}), "
            f"{pascal(expected)});"
        )
    # Install then uninstall on a realistic PATH must restore it exactly.
    original = r"C:\Windows\system32;C:\Windows;%SystemRoot%\System32\Wbem"
    calls.append(
        "  ProbeStr('round trip: add both entries, then remove them', "
        "PathWithoutEntries(PathWithEntryAppended(PathWithEntryAppended("
        f"{pascal(original)}, {pascal(APP)}), {pascal(BIN)}), "
        f"{pascal(APP)}, {pascal(BIN)}), {pascal(original)});"
    )
    calls.append(
        f"  ProbeStr('TrimPathSeparators keeps a drive root', "
        f"TrimPathSeparators({pascal('C:' + chr(92))}), {pascal('C:' + chr(92))});"
    )
    body = "\n".join(calls)
    return f"""; Generated by scripts/installer-path-probe.py — throwaway harness.
[Setup]
AppId=NiubashInstallerPathProbe
AppName=NiubashInstallerPathProbe
AppVersion=0
CreateAppDir=no
Uninstallable=no
PrivilegesRequired=lowest
OutputDir={out_dir}
OutputBaseFilename=niubash-installer-path-probe

{code_section}

var
  ProbeResults: string;

procedure ProbeRecord(Name: string; Passed: Boolean; Detail: string);
begin
  if Passed then
    ProbeResults := ProbeResults + 'PASS ' + Name + #13#10
  else
    ProbeResults := ProbeResults + 'FAIL ' + Name + ': ' + Detail + #13#10;
end;

procedure ProbeBool(Name: string; Got: Boolean; Expected: Boolean);
begin
  if Got then
    ProbeRecord(Name, Got = Expected, 'got True')
  else
    ProbeRecord(Name, Got = Expected, 'got False');
end;

procedure ProbeStr(Name: string; Got: string; Expected: string);
begin
  ProbeRecord(Name, Got = Expected, 'got [' + Got + '] expected [' + Expected + ']');
end;

function InitializeSetup(): Boolean;
begin
  ProbeResults := '';
{body}
  SaveStringToFile(ExpandConstant('{{param:OUT}}'), ProbeResults, False);
  // Abort before the wizard: the harness installs nothing.
  Result := False;
end;
"""


def find_iscc(explicit: str | None) -> Path | None:
    if explicit:
        return Path(explicit) if Path(explicit).is_file() else None
    on_path = shutil.which("ISCC") or shutil.which("iscc")
    if on_path:
        return Path(on_path)
    roots = [
        os.environ.get("ProgramFiles(x86)"),
        os.environ.get("ProgramFiles"),
        os.path.join(os.environ.get("LOCALAPPDATA", ""), "Programs"),
    ]
    for root in roots:
        if root:
            candidate = Path(root) / "Inno Setup 6" / "ISCC.exe"
            if candidate.is_file():
                return candidate
    return None


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--iscc", help="path to ISCC.exe")
    parser.add_argument(
        "--work-dir",
        help="parent directory for the throwaway harness (default: the system temp directory)",
    )
    parser.add_argument("--keep", action="store_true", help="keep the harness directory")
    args = parser.parse_args()

    if os.name != "nt":
        print("installer-path-probe: Windows only (Inno Setup harness)", file=sys.stderr)
        return 2
    iscc = find_iscc(args.iscc)
    if iscc is None:
        print("installer-path-probe: ISCC.exe not found (pass --iscc)", file=sys.stderr)
        return 2

    text = SCRIPT.read_text(encoding="utf-8")
    lines = text.splitlines()
    try:
        start = next(i for i, line in enumerate(lines) if line.strip() == "[Code]")
    except StopIteration:
        print("installer-path-probe: no [Code] section in installer/niubash.iss", file=sys.stderr)
        return 2
    trailing_sections = [
        line
        for line in lines[start + 1 :]
        if line.strip().startswith("[") and line.strip().endswith("]") and "=" not in line
    ]
    if trailing_sections:
        print(
            f"installer-path-probe: [Code] is no longer the last section ({trailing_sections}); "
            "update the extraction",
            file=sys.stderr,
        )
        return 2
    code_section = "\n".join(lines[start:])

    if args.work_dir:
        Path(args.work_dir).mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="niubash-installer-path-probe-", dir=args.work_dir))
    try:
        script = work / "harness.iss"
        script.write_text(harness(code_section, work), encoding="utf-8")
        compiled = subprocess.run(
            [str(iscc), "/Q", str(script)], capture_output=True, text=True, errors="replace"
        )
        if compiled.returncode != 0:
            print(compiled.stdout + compiled.stderr, file=sys.stderr)
            print("installer-path-probe: harness did not compile", file=sys.stderr)
            return 1
        results = work / "results.txt"
        setup = work / "niubash-installer-path-probe.exe"
        subprocess.run(
            [str(setup), "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", f"/OUT={results}"],
            timeout=120,
        )
        if not results.is_file():
            print("installer-path-probe: the harness wrote no results", file=sys.stderr)
            return 1
        report = results.read_text(encoding="utf-8", errors="replace").splitlines()
        expected = len(HAS_CASES) + len(APPEND_CASES) + len(WITHOUT_CASES) + 2
        failed = [line for line in report if not line.startswith("PASS ")]
        for line in report:
            print(line)
        print(f"{len(report) - len(failed)}/{expected} passed")
        if failed or len(report) != expected:
            return 1
        return 0
    finally:
        if args.keep:
            print(f"harness kept at {work}")
        else:
            shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
