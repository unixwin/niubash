---
name: niubash
description: Runs and troubleshoots Bash-compatible tasks in Niubash (niu) on Windows. Use for a Niubash session, launching niu from a host, debugging niu scripts or niu path translation, ~/.niubashrc, ~/.niubash/plugins.json, or WinuxCmd and wpm package or link issues. Skip tasks confined to Git Bash, MSYS2, WSL, or PowerShell unless they involve Niubash interoperability.
---

# Niubash

## Choose the execution environment

Niubash runs a Rust implementation of Bash-compatible syntax on Windows.
It can run Windows executables directly without Git Bash or an MSYS runtime.

- If the host expects Niubash, check it once per session with `$NIU_SHELL`.
  In a Bash-compatible shell, inspect `printf '%s\n' "${NIU_SHELL-}"`.
  For a known, trusted path, `"$NIU_SHELL" --version` identifies that binary.
  A child can inherit the variable. An unset value leaves the shell unknown.
  Check the host's configured executable before diagnosing a fallback.
  A prompt or `uname -s` alone is inconclusive (MSYS-like identity by default).
- In a confirmed niu session, use Bash syntax and native tools directly.
  Avoid an extra `niu -c` or another shell just for quoting. Use `cmd /c` for
  required batch semantics, PowerShell for .NET or remoting, and WSL for
  a Linux runtime. Respect an explicitly requested environment.
- Windows paths such as `'C:/work/my repo'` are useful for native programs.
  Translation depends on the child and argument. ConPTY supports many TUIs.
  Check tools that depend on POSIX terminals or job control individually.

## Recommended patterns

- **External host.** Use `niu -c <command>`. Pass the command as a single
  argument and check the exit status. For fragile quoting use
  `niu --encoded-command <base64>` with UTF-8 command bytes. Prefix the
  payload with `v1:` if it crosses a Git Bash or MSYS argument rewriter.
- **Startup.** Ordinary `-c` and script runs skip the interactive loader and
  rc. Check `NIU_ENV`, then `BASH_ENV` for unexpected initialization.
  Use `niu -C <command>` when a host needs REPL startup for one command.
- **Missing tool.** Check `command -v <tool>` and `type -a <tool>`. If missing
  on Windows, check `command -v wpm` first. If available, use `wpm installed`
  and `wpm search <tool>` to identify the package. Inspect links before repair.
- **Prompt or plugins.** Check `niu plugin list` and `niu doctor`. On normal
  interactive startup the generated loader runs before `~/.niubashrc`.
  Keep user overrides in the rc. Never hand-edit the loader. Verify changes
  in a fresh interactive session.
- **Scripts.** Reproduce subtle expansion, redirection or completion issues
  with a small safe example. Use `niu -x script.sh` for a trace,
  `niu --debug script.sh` for terminal stepping, or `niu --dap script.sh`
  for an editor. Check the installed version's help for supported options.

## Check local help and identify the responsible project

| Question | First check | Project |
| --- | --- | --- |
| Host flags, startup, plugins, installation | `niu --help`, `niu plugin --help`, `niu doctor` | unixwin/niubash |
| Bash syntax, expansion, built-ins, child arguments | `help <name>`, `help -s '*'` and a minimal reproduction | unixwin/rubash |
| Windows applets, links and packages | `winuxcmd --version`, `winuxcmd --list-all`, `wpm --help` | unixwin/WinuxCmd |

`niu help` lists host topics such as `niu help keys`. For the agent bundle
use `niu skill --help` and `niu skill status --target all`. Bare status
checks Claude only. Use `--target <dir>` for a custom skills root.
Read the diagnostic rows even when the command exits successfully.

## Read only the relevant reference

- [Paths](references/paths.md) when a Windows program, applet, MSYS host
  or WSL bridge interprets an argument unexpectedly.
- [Prompt and plugins](references/prompt-plugins.md) before editing rc or
  plugin settings, or when a theme or loader stops working.
- [WPM](references/wpm.md) for the WinuxCmd package manager, missing commands,
  broken links, index refreshes and updates.
- [Quick reference](references/quickref.md) for launcher forms, debugger
  options, skill targets, plugin verbs or an offline command lookup.

## Bundled snapshot

The generated sections below reflect recorded data. Verify names, options
and availability against the running version and PATH. A help topic or
completion entry alone does not establish which program will run.

<!-- BEGIN GENERATED:capability-snapshot -->
- **77 shell built-ins & reserved words** — the GNU bash 5.3 `shell_builtins[]` table (`alias`, `cd`, `declare`, `printf`, `set`, `trap`, `if`/`while`/`case`, ...); every one documents itself via `help <name>`.
- **178 winuxcmd applets** on PATH (`ls`, `grep`, `sed`, `awk`, `find`, `tar`, `top`, `xxd`, ...) — 176 commands plus the internal `wpm` package manager and `[`; real Windows binaries, not emulated inside the shell; full inventory in `references/quickref.md`.
- **Launcher verbs** — `setup`, `font`, `doctor`, `config`, `plugin`, `skill`, `--self-update`; table in `references/quickref.md`.
- **Verbatim handoff** — `--encoded-command`/`-EncodedCommand`/`--ec <b64>` runs a base64 payload with zero quoting; optional `v1:` prefix guards MSYS-family rewriting in transit.
- **Plugin system** — git-clone-only external sources (oh-my-bash, bash-it, bpkg), driven by a declarative spec (`~/.niubash/plugins.json`) with lockfile verbs (`add/list/enable/disable/sync/update/restore/rollback/clean/migrate-rc/source/recipe/distro/mirror/ui`). An installed source contributes once it is enabled — there is no trust state.
- **TUI surfaces** — `niu setup` wizard (theme/prompt/tools), `niu plugin ui` menu, theme gallery, `niu font` picker; all non-interactive-friendly and safe to skip (`-c` loads none of them).
- **Bundle version**: niubash 1.5.10 (generated; see `scripts/generate-skill.py`).
<!-- END GENERATED:capability-snapshot -->

Recorded shell help topics, including reserved words.

<!-- BEGIN GENERATED:builtin-names -->
`!` `%` `(( ... ))` `.` `:` `[` `[[ ... ]]` `alias` `bg` `bind` `break` `builtin` `caller`
`case` `cd` `command` `compgen` `complete` `compopt` `continue` `coproc` `declare` `dirs`
`disown` `echo` `enable` `eval` `exec` `exit` `export` `false` `fc` `fg` `for` `for ((`
`function` `getopts` `hash` `help` `history` `if` `jobs` `kill` `let` `local` `logout`
`mapfile` `popd` `printf` `pushd` `pwd` `read` `readarray` `readonly` `return` `select`
`set` `shift` `shopt` `source` `suspend` `test` `time` `times` `trap` `true` `type`
`typeset` `ulimit` `umask` `unalias` `unset` `until` `variables` `wait` `while` `{ ... }`
<!-- END GENERATED:builtin-names -->
