# Installer and Self-Update

For Windows x64 or arm64, download the matching installer from
[GitHub Releases](https://github.com/unixwin/niubash/releases/latest).
For a specific version, choose the tag and compare the file's SHA-256 with
`SHA256SUMS` on that release. [v1.5.9](https://github.com/unixwin/niubash/releases/tag/v1.5.9)
also lists an x64 MSIX. The Inno Setup instructions below apply to the EXE.

- `niubash-v<version>-win-<arch>-setup.exe` for normal users.
- `niubash-v<version>-win-<arch>.tar.gz` / `.7z` / `.zip` for portable,
  agent, or scripted use. Prefer the `.tar.gz`: it ships the bundled
  git/awk payload as real hardlinks, so it downloads and unpacks much
  smaller than the `.zip`, and Windows 10 1803+ untars it natively
  (`tar -xf ...`). The `.zip` stays for tooling that only speaks zip.

> **中文速查**　需要 1.5.9 时，可从上方发布页下载对应架构的安装包。
> [WinGet](#winget) 已合并清单，客户端可见性和安装结果尚未核实。
> [Scoop](#scoop) 请用 unixwin 自建桶，核对时桶和备用清单均为 1.5.8。
> 安装后新开终端运行 `niu --version`。Linux 和 macOS 请先核对
> [架构与发布文件](platform-support.md#status-matrix)，此版未列出 macOS arm64 压缩包。

## WinGet

Microsoft merged the x64 and arm64 per-user installers for 1.5.9 in
[winget-pkgs#517450](https://github.com/microsoft/winget-pkgs/pull/517450).
Both architectures use `/CURRENTUSER`. For an all-users installation, use
the standalone installer with `/ALLUSERS`. WinGet client availability and
installation results are unverified. Check your source first.

```pwsh
winget show --id Unixwin.Niubash -e --source winget --versions
```

If it lists the version you want, choose **one** command. Add
`--version 1.5.9` to request that exact version. If it is missing, use
the tagged installer above.

```pwsh
# First install
winget install --id Unixwin.Niubash -e --source winget
```

```pwsh
# Upgrade an existing per-user installation
winget upgrade --id Unixwin.Niubash -e --source winget
```

Open a new terminal and run `niu --version` to check the active copy.

## Scoop

Use the project's [unixwin bucket](https://github.com/unixwin/scoop-unixwin).
Add it once, then install the portable package. Scoop puts a shim for
`niu.exe` on PATH and keeps WinuxCmd in the app directory.

```pwsh
scoop bucket add unixwin https://github.com/unixwin/scoop-unixwin
scoop install unixwin/niubash
niu --version
```

For later updates, run `scoop update niubash`. At the v1.5.9 release check,
both the [bucket manifest](https://github.com/unixwin/scoop-unixwin/blob/main/bucket/niubash.json)
and the fallback below still pointed to **1.5.8**. Check the manifest's
`version` before installing. Use the tagged download if you need 1.5.9.

If you cannot add the bucket, install directly from the repository instead:

```pwsh
scoop install https://raw.githubusercontent.com/unixwin/niubash/main/installer/scoop/niubash.json
```

A Scoop install is updated by Scoop. Self-update normally reruns the
setup.exe installer with `/DIR=<this install>`, which would write an
Inno-registered tree (uninstaller, PATH entry, Windows Terminal profile)
into the directory Scoop tracks by version. So when Scoop's install receipt
(`scoop-install.json`, or `install.json` from older Scoop) sits next to
`niu.exe`, `niu --self-update` / `self-update` print
`... managed by Scoop — update it with scoop update niubash` and exit 0,
and the daily update reminder stays quiet — the same step-aside a Microsoft
Store install gets.

## Linux and macOS

The v1.5.9 assets include Linux x86_64 and aarch64, and macOS x86_64.
There is no macOS aarch64 archive in that release. See
[Platform Support](platform-support.md#status-matrix) for build and runtime checks.
After downloading the matching archive, extract it and run the binary from
its directory. For Linux x86_64:

```sh
tar -xf niubash-v1.5.9-linux-x86_64.tar.gz
cd niubash-v1.5.9-linux-x86_64
./niu --version
./niu -c 'echo ok'
```

Run `./niu` to start an interactive shell.

## Windows setup and self-update

The installer is built with Inno Setup and installs per user by default under:

```text
%LOCALAPPDATA%\Programs\Niubash
```

The per-user install does not require administrator privileges. An
all-users install is available as an explicit opt-in — see
[Installing For All Users](#installing-for-all-users). The default installer
tasks:

- add both `{app}` and `{app}\winuxcmd\bin` to the user's `PATH`
  (`HKCU\Environment\Path`) on fresh install and upgrade, while keeping
  `winuxcmd\usr\bin` off `PATH` (niubash#1141).
- add or update a Windows Terminal profile named `Niubash`.
- launch `{app}\winuxcmd\bin\bash.exe` from the profile, falling back to
  `niu.exe` if the packaged Bash entry is missing.
- set that profile's starting directory to `%USERPROFILE%`.
- use the installed `niubash-icon.ico` for the profile icon.

The per-user installer runs the following command to write the profile fragment.

```sh
niu --install-wt-profile --scope user --quiet
```

The all-users installer uses `--scope machine`. After moving an install,
run `niu --install-wt-profile` to use its detected scope. To also set Niubash as
the Windows Terminal default profile, run:

```sh
niu --install-wt-profile --set-default
```

Self-update uses Windows WinHTTP directly to follow the GitHub Release
`releases/latest` redirect, download the latest installer for the current
architecture, and start it silently. It does not depend on the GitHub REST API.

```sh
niu --self-update
```

Inside an interactive Niubash REPL, use:

```sh
self-update
```

The REPL command hands the update to a child process and exits the current
shell so the installer can replace `niu.exe`. Self-update always reruns the
installer in the install mode of the copy that launched it (`/CURRENTUSER` or
`/ALLUSERS`, never left to the installer's own guess); an all-users install
asks for administrator approval first — see below.

Useful dry-run modes:

```sh
niu --self-update --check
niu --self-update --dry-run
```

Interactive shells check for updates at most once per day. The check is
best-effort and silent on network failures; when a newer release exists, Niubash
prints a short hint to run `self-update` in the REPL or
`niu --self-update` outside it. Set
`NIU_UPDATE_CHECK=0` or `NIU_NO_UPDATE_CHECK=1` to disable the reminder.

The installer invokes `winuxcmd.exe wpm links rebuild --root ... --force` after
copying the files, so the bundled commands are materialized immediately. On NTFS,
WPM creates hard links to the installed `winuxcmd.exe`. The portable zip keeps the
first-start fallback: if command links are missing, Niubash runs
`winuxcmd/activate-winuxcmd.sh` once from the bundle.

The bundled package shims (`usr\bin\gawk.exe`, `awk.exe`) sit outside that
rebuild: wpm only reconciles names recorded in `.wpm` state, which the
product deliberately does not ship, so an upgrade that replaces
`winuxcmd.exe` under its own name would leave those links on the previous
image (niubash#468). The installer therefore runs
`niu --relink-bundled-shims --force --quiet` right after the rebuild, and
startup activation runs the same reconcile: every declared shim name is
brought back onto the current `winuxcmd.exe` image — relinked when stale or
missing, hardlinked when the payload delivered only a copy, and never
touched when the machine's own `.wpm` state owns the name.

## Installing For All Users

Per user is the default and never asks for administrator rights. To install
once for every account on the machine (niubash#1144), pick **Install for all
users** in the install-mode dialog the installer shows when it starts, or pass
`/ALLUSERS`; `/CURRENTUSER` forces the per-user mode and skips the dialog:

```pwsh
niubash-win-x64-setup.exe /ALLUSERS                # all users: asks for administrator approval
niubash-win-x64-setup.exe /VERYSILENT /ALLUSERS    # unattended, from an elevated prompt
niubash-win-x64-setup.exe /VERYSILENT /CURRENTUSER # unattended per-user install
```

**Unattended installs must name a mode.** On a machine with no previous
niubash install, a silent run that passes neither switch stops at the
install-mode dialog and waits for input that never comes: the dialog is
shown even under `/VERYSILENT`, before Setup has written a log line or a
single file (niubash#1222 — this is what failed the winget 1.5.5
installation validation). Adding `/SUPPRESSMSGBOXES` to a `/SILENT` or
`/VERYSILENT` run also unblocks it, by taking the dialog's recommended
choice, which is the per-user default; the winget manifest passes
`/CURRENTUSER /SUPPRESSMSGBOXES` in its silent switches for this reason.
Once any install exists on the machine, upgrades reuse its recorded mode
and the dialog does not appear.

What the all-users mode (Inno Setup's administrative install mode) changes:

| | Per user (default) | All users |
| --- | --- | --- |
| Default directory | `%LOCALAPPDATA%\Programs\Niubash` | `%ProgramFiles%\Niubash` |
| Uninstall entry | `HKCU` | `HKLM` |
| PATH task | the user `PATH` (`HKCU\Environment`) | the system `PATH` (`HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment`) |
| Start menu and desktop links | yours | shared by every account; each starts in the launching account's `%USERPROFILE%` |
| Windows Terminal profile | a fragment in your `%LOCALAPPDATA%\Microsoft\Windows Terminal\Fragments\Niubash` | a fragment in the shared `%ProgramData%\Microsoft\Windows Terminal\Fragments\Niubash`, visible to every account after a WT restart |
| Shortcuts | direct `%LOCALAPPDATA%\Programs\Niubash\winuxcmd\bin\bash.exe`, start in `%USERPROFILE%` | the same single form (`%ProgramFiles%\Niubash\winuxcmd\bin\bash.exe`), in the shared Start menu / public desktop |
| File association ("Open with") | your `HKCU\Software\Classes` | `HKLM\Software\Classes` — every account sees it; your own `niu associate` (user scope) still overrides it for you |
| `niu --self-update` | runs as you | asks for administrator approval on an interactive desktop; fails fast with instructions in CI/SSH/no-console sessions and under `--no-elevate` |

- **Upgrades keep their mode; opposite modes prompt to uninstall first.** The
  installer finds its own registration and reuses that install's mode without
  asking, so an upgrade never moves an install from one mode to the other. If
  you switch modes while an installation of the opposite mode is already
  registered (per-user in `HKCU` vs. all-users in `HKLM`), Setup detects it in
  `InitializeSetup`, prompts you to uninstall the existing copy first, and
  exits rather than silently coexisting. `niu doctor` names the scope of the
  running copy (the `install scope` row) and flags any other `niu` on `PATH`
  that is not the running one.
- **The tree is administrator-owned.** Ordinary sessions read and run it but
  cannot change it. The installer therefore provisions the shell-root
  directories niu prepares under `winuxcmd` (`bin`, `usr\bin`,
  `usr\local\bin`, `etc`, `var`, `dev\shm`) while it holds the rights — with
  no extra permissions, because `usr\local\bin` heads every session's `PATH`
  — and a session that still finds one missing in a read-only tree carries on
  without it instead of failing. Machine-layer changes
  (`wpm install --scope machine`, `wpm update winuxcmd --scope machine`)
  need an elevated shell; each account's `/var` and `/dev/shm` live in
  its own writable user layer (below), and `/tmp` is always the
  account's own temp directory.
- **Self-update asks first.** For an all-users install, niu requests
  administrator rights itself before the installer starts. Declining the
  prompt (or a standard account without administrator credentials) changes
  nothing: niu reports that the installation was not updated, names the two
  ways forward (approve the prompt, or have an administrator run
  `niu --self-update` from an elevated shell) and exits non-zero, and the
  `self-update` REPL command keeps the session open. A shell that already runs
  elevated updates without a prompt. The daily update reminder of an
  all-users install says up front that the update asks for approval.
- **Uninstall is exact.** It removes this install's two `PATH` entries (the
  install directory and its `winuxcmd\bin`) and nothing else: every other
  entry keeps its spelling and order. Both scopes are edited entry by entry,
  never by substring; `scripts/installer-path-probe.py` runs those editing
  functions of the real installer script through Inno Setup's own engine.
  Each uninstall touches only its own mode's `PATH` hive and associations,
  and never traverses other users' profiles: every account's
  `~/.niubash`, `%LOCALAPPDATA%\Niubash\root`, HKCU associations and WT
  `settings.json` survive a per-machine uninstall.

- **Two layers at runtime (all-users installs).** The machine layer
  (`<install>\winuxcmd`) is shared and read-only for ordinary sessions.
  Each account also gets a user layer at `%LOCALAPPDATA%\Niubash\root`
  (created lazily on first need): it is that account's writable shell
  root (`NIU_ROOT`), and `wpm` installs into it by default — an admin in
  an elevated shell still defaults to the user scope; machine writes are
  always explicit (`wpm install <pkg> --scope machine`). Inside `niu`,
  the user layer's `bin` directories precede the machine layer's, so a
  user copy shadows the machine copy; `WPM_SCOPE_PRIORITY=machine`
  flips that order. `/etc/profile` is read from the user layer first
  and falls back to the machine layer per file, so an image can
  pre-seed a global profile that users can still override.
- **Your user layer is not on your Windows PATH by default.** Windows
  composes the process PATH as HKLM-then-HKCU, so an HKCU entry could
  never shadow a same-named machine command in external shells anyway —
  automatic registration would promise a shadowing it cannot deliver.
  Brand-new (non-shadowing) commands become visible externally only
  after the explicit opt-in `niu path --add-user-bin` (undo with
  `niu path --remove-user-bin`). Inside `niu`, shadowing always works
  via the session PATH injection above.
- **Before switching modes**, record `wpm installed` output and
  reinstall your packages in the new mode; there is no automatic
  cross-mode migration.

### Unattended / CI per-machine installs

For a silent per-machine install on x64, run the downloaded installer as
SYSTEM or the built-in administrator. Use `niubash-win-arm64-setup.exe`
on arm64.

```
niubash-win-x64-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /ALLUSERS /LOG=install.log /MERGETASKS="!desktopicon"
```

The resulting HKLM system PATH then serves the non-admin service
account that later runs jobs. Processes started in the *same* process
tree as the installer keep the installer's environment block — re-read
the PATH or start a fresh shell; that is Windows environment-block
semantics, not an installer defect. Fragment and association writes
never block or prompt under `/VERYSILENT`; failures are logged and do
not mask payload install success. On such machines
`niu --self-update` follows the CI fail-fast rule above — update via
your image/installer pipeline instead.

Other channels:

- **Scoop**: `scoop install --global unixwin/niubash` from an elevated shell installs
  under Scoop's machine-wide root. `niu --self-update` steps aside with
  `scoop update niubash --global`, the command that updates a global app.
- **Microsoft Store / MSIX**: Windows registers a package per user. An
  administrator who provisions it machine-wide uses Windows' own provisioning
  tools; updates come from the Store either way.

## Updating WinuxCmd with WPM

The Unix command set (`ls`, `cat`, `grep`, `sed`, ...) is delivered by
WinuxCmd and managed separately from the Niubash binary. Winux Package
Manager (`wpm`) handles it:

```sh
wpm update winuxcmd          # update WinuxCmd from the local index
wpm index status             # inspect the local index state
wpm list                     # indexed packages and install state
```

`wpm update winuxcmd` refreshes the command set in place; command links are
rebuilt automatically. Run `wpm --help` for the full surface (`index`,
`source`, `search`, `info`, `install`, `links`).

So the update story has two parts:

```sh
niu --self-update        # the shell itself
wpm update winuxcmd          # the Unix commands it ships with
```

## Bash And sh Command Links

`bash.exe` and `sh.exe` are **the shell itself under another name**: where
hardlinks are available they are hardlinks to `niu.exe`, and the engine takes
the face from `argv[0]` (`$0`, `BASH_VERSION`, and POSIX mode for `sh`/`ash`).
That is worth real time - a hardlink costs nothing, while a forwarding launcher
runs one extra process on every `bash -c` / `sh -c` (measured at ~13 ms per
call, unixwin/niubash#377).

Run this after laying the tree down, and again after any update that replaces
`niu.exe` (a replaced binary leaves the names pointing at the previous inode):

```sh
niu --relink-shells --force
```

It links `bash.exe` and `sh.exe` in `<root>\bin`, `<root>\winuxcmd\bin` and
`<root>\winuxcmd\usr\bin`, skips directories that are not present, is
idempotent, and parks an existing name out of the way before replacing it, so a
shell that is running right now keeps its bytes. The Niubash installer does
this from `[Run]`.

Where hardlinks are unavailable (exFAT, a network share) the shipped forwarding
shim stays the fallback. It sets `NIU_INVOKED_AS=bash` / `NIU_INVOKED_AS=sh`
and re-executes `niu`, which produces exactly the identity the `argv[0]` path
provides - keep both working instead of assuming either:

```text
NIU_INVOKED_AS=bash
NIU_INVOKED_AS=sh
NIU_INVOKED_AS=ash
```

Niubash consumes that value before constructing Rubash; a plain `niu.exe`
launch must leave it unset, and a launcher must preserve all original argv
values rather than parsing shell options of its own.

Installer acceptance tests for either provider:

```sh
bash.exe -c 'test -z "$POSIXLY_CORRECT"'
sh.exe -c 'set -o | grep posix'
ash.exe -c 'set -o | grep posix'
```

This repository does not create the links inside a WinuxCmd tree by itself; the
installation provider calls `niu --relink-shells` (or implements the
`NIU_INVOKED_AS` contract above).

## The PATH Entry Directory Contract

Only two directories of the installation ever appear on the process `PATH`:
`{app}` itself (so `niu` resolves) and `<root>\winuxcmd\bin` — the single
*command* directory. From v1.5.3 onward (niubash#1141), `installer/niubash.iss`
adds both `{app}` and `{app}\winuxcmd\bin` to `HKCU\Environment\Path` whenever
either is missing — covering both fresh installs and upgrades from earlier
versions — while uninstall removes both. The contract for what may live in the
command directory (niubash#376):

- **Hardlinks to the payload only, never forwarding launchers.** A hardlink is
  the same file — the spawn cost equals the payload's (`git.exe` there measured
  12.7 ms against a forwarding wrapper's 32.2 ms, unixwin/niu-git#8). A
  launcher re-executes the real binary and pays a full process per call, which
  removes the entire reason the entry exists.
- **`usr\bin` never goes on `PATH`.** It holds the whole Unix command set;
  putting it there shadows `git`, `cygpath`, `find`, `sort`, `sed` and friends
  in Git for Windows sessions and every GUI process.
- **The entry set is declared, not accumulated.** `wpm links rebuild`
  (installer `[Run]`) materializes the package-declared links, and
  `niu --relink-shells` keeps the shell faces on the current `niu.exe` inode.
  An undeclared link survives as a stale binary while the payload moves on.
- **Dead payloads are swept, not kept.** Retired shapes — `*.bak-*` and
  `*.old-*` left by earlier updaters, and `*.niu-old-*`, the relinker's park
  name when a crash lands between park and drop — are removed by the
  installer's `[InstallDelete]`/`[UninstallDelete]` sweeps; a directory on
  `PATH` must stay auditable. The sweeps match only these generated shapes
  inside the two app-owned directories; a user file that borrows one of these
  suffixes there would be removed with them, so keep user files out of the
  installation tree.

Accepted limitation: in a GUI-launched process `bash` still resolves to the
WSL launcher (`System32` and `WindowsApps` sit ahead of the user `PATH`);
`sh` and `git` resolve to the entry directory. Winning the `bash` name would
need a machine-scope `PATH` entry placed before `System32`, which neither
install mode does: the all-users install appends its entries to the system
`PATH`, after `System32`.

## The Git Bash Slot Is Never Claimed

`C:\Program Files\Git\bin\bash.exe` is a convention slot that some IDEs may
resolve. A machine was found with an unowned, unsigned .NET shim parked there
forwarding into Niubash (niubash#398) — not placed by this installer and not
rebuildable from any repository. The ruling (PR #414, now pinned by
`tests/installer_surface.rs` and `scripts/installer-slot-probe.py`): the
install tree does not claim the slot.

- The per-user install runs with `PrivilegesRequired=lowest` and never
  elevates, so it cannot write into an admin-walled directory like
  `C:\Program Files\Git\bin`. Since niubash#1144 an all-users install does
  elevate, on explicit opt-in only, and the slot stays unclaimed by the
  surface rules below rather than by missing privileges.
- `installer/niubash.iss` may not name an absolute foreign path at all — the
  one sanctioned program-folder constant is its own default directory,
  `{autopf}\Niubash`; every write, delete, shortcut and `[Run]` surface stays
  inside `{app}` and Inno-managed shell folders, and the only registry values
  written are the two `Environment\Path` values: `HKCU\Environment\Path`, and
  — from an all-users install only — the system `PATH` under `HKLM`.
- A full install/uninstall cycle must leave every foreign slot byte-identical
  and leave no face name outside the removed tree. The cycle probe replays
  the executable installer steps in a user-directory sandbox and checks
  exactly that, so the ruling is a tested invariant rather than a promise.

Revisit only with evidence that an editor actually resolves that exact path
and an accepted opt-in elevated task — the same stale-link class niubash#376
rule 5 bans otherwise.

## Plugin Ecosystem In Packages

Release packages ship no plugin content. The built-in plugin/theme stack —
including the `oh-my-niu` bundle — is retired (niubash#145), and the plugin
verbs hard-bail on bundles, so staging one would lay down a tree the product
refuses to use (niubash#161). Packages contain the shell, the WinuxCmd
command set, and the command links.

The external bash ecosystem (oh-my-bash, bash-it, bash-completion, wild
plugins) installs on explicit user command — `niu plugin add <id>` clones
from upstream into the user profile. There is
nothing to pre-stage and nothing to update with the shell.
