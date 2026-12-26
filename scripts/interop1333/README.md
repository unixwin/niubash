# Interactive entry points (Refs #1333)

Copy these files outside the checkout into an empty folder on a disposable
Windows NTFS VM. Use Python 3.11+, gsudo, VS Code and its Python extension.
Run from that folder. Replace ROOT with the quoted installation directory
and SCOPE with user or machine. Use separate snapshots for each scope.

1. Install the earlier version with desktop shortcuts enabled. Run
   `python check.py ROOT SCOPE before`. Close Niubash, upgrade in place via
   the installer with the same tasks and run `python check.py ROOT SCOPE after`.
   Compare the reported versions with the intended packages. For a fresh
   install use `clean` instead of the before/after pair.
2. Check both shortcut targets, icons and working directories. Open each
   shortcut and change to the fixture folder. Run `source ./observe.sh`
   directly at the prompt. Record the direct parent shown by gsudo and the
   status exit code. Missing parent evidence remains unverified. Run
   `python.exe check.py ROOT SCOPE start` for Start Menu and use `desktop`
   for the desktop shortcut. The Python parent is an independent observation.
   Expect the installed hardlinked bash.exe. For an extracted portable
   control use scope portable, clean, and launch winuxcmd/bin/bash.exe
   directly for start. Expect the forwarding shim to run niu.exe.
3. From a clean session run `python check.py ROOT SCOPE prepare` once,
   then `code --new-window .`. Open check.py, select the local .venv
   interpreter and create a new default terminal. Record the extension's
   actual activation command (expect source with activate). If hidden,
   leave its syntax unverified. Without manual activation run
   `python.exe check.py ROOT SCOPE python` using PATH.

Exit zero covers automated checks only. Keep generated JSON, environment
and editor settings local. Use a fresh copy per run and revert the VM.
Fixture self-tests use temporary hardlinks and mocked process observations.
Run `python -B -m unittest -v` from this folder.
