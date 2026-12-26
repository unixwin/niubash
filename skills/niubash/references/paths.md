# Path contract on Windows

Check which program receives the argument. Niubash recognizes several
path spellings on Windows. A shell path can have different meanings for
a native executable, an applet or a remote command.

## Local path spellings

| Input spelling | Typical local meaning |
| --- | --- |
| `C:/Users/me`, `'C:\Users\me'` | Native path, subject to shell quoting |
| `/c/Users/me`, `/mnt/c/Users/me` | Drive paths referring to `C:/Users/me` |
| `/usr/bin`, `/bin`, `/etc` | Directories in the WinuxCmd shell tree |
| `/tmp` | Session temp directory. Check `TMPDIR` if overridden |
| `/var/tmp` | `var/tmp` under the process temp directory |
| `~`, `/home/me` | Shell home and a user directory under the home parent. Check `HOME` before `USERPROFILE` |
| `/dev/null` | Null device, `NUL` for native Windows programs |
| `D:`, `cd D:` | Drive root in niu |

Quote paths with spaces. Prefer `'C:/work/my repo'` for a native program.
A drive-relative form such as `D:work` is ambiguous. Use `D:/work`.

## What reaches a child

The default Windows rules depend on the program, argument position and
spelling. The two drive forms below illustrate the difference.

| Receiver | `/d/repo/x` as a file operand | `/mnt/d/repo/x` as a file operand |
| --- | --- | --- |
| Ordinary native executable | `D:\repo\x` | `D:\repo\x` |
| Bundled WinuxCmd applet such as `ls` | `D:\repo\x` | `/mnt/d/repo/x`, resolved by the applet |
| `cmd.exe` | `/d/repo/x`, to preserve switch forms | `D:\repo\x` |
| `wsl`, `ssh`, `scp`, `sftp` | Original spelling | Original spelling |

- WinuxCmd applets also resolve shell-tree paths such as `/tmp` and
  `/usr/bin` themselves. Third-party executables such as `rg`, `bat` or
  `fd` can share their directory while using native path handling.
- The bare `/` and drive roots `/d` and `/d/` pass through to ordinary
  native programs. Use `D:/` to supply an unambiguous drive root.
- Known pattern and script operands, such as the search pattern for
  `grep`, have separate handling. For an attached value like `--opt=/d/x`,
  check the receiving program's parser. Use a native spelling if needed.
- The built-in `printf '%s\n' /tmp/x` prints the literal string. It tests
  shell expansion only. To diagnose an external program inspect its argv
  or compare a quoted native path with the shell spelling.
- `> /tmp/f` and the bundled `cat /tmp/f` should refer to the same file.

## Contrast with MSYS and Git Bash

MSYS2 and Git Bash can rewrite arguments for native programs before
Niubash receives them. A native niu session needs no MSYS conversion
exclusions. A launch through another shell can still be affected by that
outer shell. Never infer a Linux runtime just from a `/mnt/c` spelling.

For a discrepancy record the host, resolved program, original arguments
and observed result. Check shell translation in `unixwin/rubash` and
applet behavior in `unixwin/WinuxCmd`. The Niubash repository includes
the detailed contract in `docs/src/windows-path-contract.md`.
