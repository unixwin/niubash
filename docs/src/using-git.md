# Using Git With Niubash

Niubash ships a real git — [niu-git](https://github.com/unixwin/niu-git), the
git-for-windows C source rebuilt with MSVC — so a fresh machine has a working
`git` with zero setup. Two questions come up once you already have another git
(Git for Windows, a scoop git) or want niu's git from outside the shell:

- [Which git does niu use?](#which-git-does-niu-use) — the bundled one by
  default; yours, with one switch.
- [How does git credential authentication work?](#how-does-git-credential-authentication-work)
  — automatic GCM/`wincred` seeding inside `niu`; user config outside.
- [How do I use niu's git from other programs?](#how-do-i-use-nius-git-from-other-programs)
  — one PATH entry (`winuxcmd\bin`), never `usr\bin`.

## Which git does niu use?

`git` inside niu resolves through `PATH`, like every external command —
and so does the prompt's git segment, which spawns `git` by name, so both
always agree. The resolution order is:

1. **The bundled niugit wins by default.** At startup niu injects the
   bundled command directories ahead of the `PATH` it inherited, and
   nothing is moved back in front of them: the bundled commands — git
   included — are the highest-priority commands in the shell, ahead of
   `System32` and of anything else on your `PATH`. That is deliberate:
   the bundled commands are built for niu's POSIX argument handling, and
   a same-named program elsewhere on `PATH` silently taking over has
   caused real breakage before. `git` therefore resolves to
   `<root>\winuxcmd\usr\bin\git.exe` (niu-git), and on a machine with no
   other git everything works out of the box — that is the point of
   bundling it (niubash#209).
2. **Your own git wins with one switch.** Set `NIU_USER_PATH_FIRST=1`
   in the environment niu starts with, and the bundled directories are
   *appended behind* your inherited `PATH` instead of prepended. Your
   `PATH` order then wins wholesale: your git — with its own
   configuration (`credential.helper`, `core.editor`, GPG, SSH keys all
   behave as outside) — and equally your own `bash`, `grep`, and
   everything else you placed ahead. The bundled commands stay on `PATH`
   as a fallback for names you don't provide. This is a whole-`PATH`
   decision, not a per-command one: niu never promotes a single
   command's directory, because a directory that holds your git often
   holds other programs too — a scoop shims directory carries `bash`/`sh`
   alongside `git` — and promoting it for git's sake once shadowed niu's
   own `bash`/`sh` with Git for Windows' (niubash#1050).

Check which one you are on:

```sh
which git          # ...\winuxcmd\usr\bin\git.exe, or your install's path
git --version      # niugit builds self-identify as ...windows.N.niugit
```

To use your own git, have it on `PATH` before niu starts, as you already
would, and set `NIU_USER_PATH_FIRST=1` in the environment niu starts
with (your user environment variables, or your terminal's profile) —
the switch is read once, at startup, when the bundled directories are
injected. When your own `git` leads the effective `PATH` under
`NIU_USER_PATH_FIRST=1`, niu also suppresses automatic credential seeding so
your git's own configuration applies unchanged.

Also note that `niu-git` itself has no MSYS runtime, while external or helper
utilities not shipped in WinuxCmd (`gzip`, `perl`, `mount`, `tar`, `ssh`, `xz`)
resolve via system `PATH` — falling through to Git for Windows'
MSYS/GNU/mingw64 tree if installed. See
[External tool provenance](windows-path-contract.md#external-tool-provenance-niubash1126).

## How does git credential authentication work?

Because `niu-git` ships without an MSYS tree or a bundled copy of Git
Credential Manager, `niu` seeds a fallback `credential.helper` at session
startup on Windows (niubash#1069, niubash#1112):

- **When seeding runs (effective-`PATH` gate):** `niu` rebuilds the
  session's effective `PATH` (bundled directories prepended by default, or
  appended behind inherited `PATH` under `NIU_USER_PATH_FIRST=1`). Seeding
  runs only when bundled `niu-git` leads that effective `PATH` — so having an
  external `git` on your inherited `PATH` no longer suppresses seeding by
  default, while setting `NIU_USER_PATH_FIRST=1` with your own `git` leading
  `PATH` suppresses seeding cleanly.
- **When user overrides stay in charge:** `niu` skips seeding if an unscoped
  `[credential] helper = ...` already exists in `GIT_CONFIG_GLOBAL`,
  `~/.gitconfig`, or `$XDG_CONFIG_HOME/git/config` (`~/.config/git/config`),
  or if `GIT_ASKPASS`, `GIT_CONFIG_NOSYSTEM`, `GIT_CONFIG_GLOBAL=NUL|/dev/null`,
  `GIT_CONFIG_PARAMETERS` (`credential.helper`), or `GIT_CONFIG_COUNT` already
  configures `credential.helper`. (Scoped subsections such as
  `[credential "https://github.com"]` do not suppress the fallback for other
  hosts.)
- **Probe order & `GIT_CONFIG_COUNT`:** when allowed, `niu` probes for host
  Git Credential Manager (`git-credential-manager.exe` on `PATH` and standard
  Windows install paths, checking the Git for Windows 2.56+ `ucrt64` layout
  ahead of `mingw64`, plus legacy `git-credential-manager-core.exe`) and
  seeds it via `GIT_CONFIG_COUNT` (appending to any existing entries). If no
  host GCM is found, `niu` falls back to bundled `wincred`
  (`<root>\opt\niugit\mingw64\libexec\git-core\git-credential-wincred.exe`).
- **Outside a `niu` session:** standalone calls to `winuxcmd\bin\git.exe`
  from PowerShell, `cmd.exe`, VS Code, or another IDE bypass `niu` startup
  and do **not** receive `GIT_CONFIG_COUNT`. Standalone callers still need a
  user-configured helper (for example `git config --global credential.helper
  wincred`, or configuring your installed host Git Credential Manager).

## How do I use niu's git from other programs?

The install exposes exactly one directory to the process `PATH`:
`<root>\winuxcmd\bin` — the *PATH entry directory*
([installer.md](installer.md#the-path-entry-directory-contract), niubash#376).
Everything a package installs has a hardlink there, and `git` is no exception:

- **From v1.5.1** the package ships the entry links themselves, so a fresh
  install already has `<root>\winuxcmd\bin\git.exe` (niubash#1052 — the 1.5.0
  packager dropped them; `wpm install niugit` inside niu produces the same
  links on 1.5.0 and earlier).
- **From v1.5.3** (`niubash#1141`), the Windows installer (`*-setup.exe`)
  automatically adds both `{app}` and `{app}\winuxcmd\bin` to the user
  `PATH` (`HKCU\Environment\Path`) on both fresh install and upgrade (keeping
  `winuxcmd\usr\bin` off `PATH`). No manual `PATH` edit is needed after
  running the installer.
- For portable archive installs (`.tar.gz`, `.7z`, `.zip`) or explicit IDE
  configuration, you can add `<install>\winuxcmd\bin` to the **user** `PATH`
  or point your IDE/editor's git path directly at
  `<install>\winuxcmd\bin\git.exe`. The entry link *is* the git binary — a
  hardlink, not a launcher — so calling it from anywhere costs the same as
  calling `git.exe` itself (12.7 ms measured vs 32.2 ms through a forwarding
  wrapper, unixwin/niu-git#8).
- Remember that standalone `winuxcmd\bin\git.exe` calls outside a `niu`
  session still need an explicit `credential.helper` configured (see
  [above](#how-does-git-credential-authentication-work)).

**Do not put `winuxcmd\usr\bin` on `PATH`.** It holds the whole Unix command
set; on a machine that also has Git for Windows, its `find`, `sort`, `sed`,
`cygpath` would be shadowed in every Git Bash session and GUI process — the
exact collision the entry-directory contract exists to prevent
([installer.md](installer.md#the-path-entry-directory-contract)).

Keeping both gits is also fine and needs no decisions: leave your Git for
Windows (or scoop git) directory wherever it is on `PATH` for other programs,
and niu will use that same one inside the shell (see
[above](#which-git-does-niu-use)). The bundled niugit stays as the fallback
for machines without any other install, and `wpm` keeps it up to date with
`wpm update winuxcmd`.

Accepted limitation (same as the installer contract): in a GUI-launched
process `bash` still resolves to the WSL launcher, because `System32` sits
ahead of the user `PATH`; `git` resolves to whichever directory you put on
`PATH` as above.
