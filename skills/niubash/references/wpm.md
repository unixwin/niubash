# WPM on Windows

WinuxCmd provides Windows command applets. Its package manager, `wpm`,
also manages links, an index and additional packages. Start with read-only
checks in the affected environment.

## Find the command and installation

```bash
command -v wpm
command -v winuxcmd
type -a rg
```

If a manager is missing, check `niu doctor` and PATH before invoking it.
A present `winuxcmd.exe` can also dispatch `winuxcmd wpm --help`.
When the commands resolve, compare the active installation and package state.

```bash
winuxcmd --version
winuxcmd --list-all
wpm --version
wpm --help
wpm installed
wpm links list
wpm index status
```

`winuxcmd --list-all` lists registered commands. A registered command can
lack a link, and a shell built-in or another installation can take precedence.
`wpm installed` can merge user and machine entries. If local help lists
`--scope`, select `--scope user` or `--scope machine` to narrow the results.
Use `--root <dir>` to select a specific root.

## Locate and install a package

- For an empty or stale index, refresh with `wpm index update` when authorized.
  If it fails, inspect `wpm source list` and connectivity.
- `wpm list` normally shows ready packages. Use `wpm list --all` to include
  index-only entries. Search by command and inspect the actual package ID.
- For example, to supply `rg`, check the following before making changes.

```bash
wpm search rg
wpm info ripgrep
wpm install ripgrep --dry-run
```

If installation is requested and the plan matches, run `wpm install ripgrep`.
Check `command -v rg` and `rg --version` in the same session. A new executable
in an existing PATH directory should be found on the next lookup. If it
is missing, compare scopes, PATH order, package entries and links.

## Repair only the affected layer

- For a missing or stale core link inspect `wpm links list`. Where supported,
  `wpm links verify` identifies links pointing to a different core image.
  Preview `wpm links rebuild --dry-run`. If repair is authorized, rebuild
  without `--force` first. Use force only for a confirmed replacement.
- For an installed package without an exposed command, inspect the package
  and consider `wpm expose <package> --dry-run` where supported.
- For a locked file, identify the process holding it. For access errors,
  verify the target and scope. User installs are the default. Machine
  writes need an authorized elevated shell. Recheck links and run the tool.

## Choose the update target

| Target | Command |
| --- | --- |
| Niubash host | `niu update` (alias `niu --self-update`) |
| WinuxCmd core | `wpm update winuxcmd`. A machine-wide core can require `--scope machine` and elevation |
| Additional package | Check `wpm outdated`. Use `wpm update <package>` only if local help supports it. Some versions list only `wpm update winuxcmd` |
| Package index | `wpm index update` |
