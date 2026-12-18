<p align="center">
  <img src="assets/niubash-banner.svg" alt="niubash — real Bash, native on Windows, Linux, and macOS." />
</p>

# Niubash — native Bash for Windows (Git Bash alternative)

> **Real Bash, native on Windows, Linux, and macOS.** No WSL, no VM, no `/mnt/c`, no cmdlet dialect — one `niu` binary for the shell your fingers already know and your AI agent already speaks.

<div align="center">

[English](README.md) · [中文](README-zh.md) · [Docs & downloads](https://unixwin.dev)

[![niubash CI](https://github.com/unixwin/niubash/actions/workflows/ci.yml/badge.svg)](https://github.com/unixwin/niubash/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/unixwin/niubash)](https://github.com/unixwin/niubash/releases)
[![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20Linux%20%7C%20macOS%20%7C%20Android-blue)](https://github.com/unixwin/niubash)
[![Rust](https://img.shields.io/badge/rust-1.95%2B-orange)](https://github.com/unixwin/niubash)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Stars](https://img.shields.io/github/stars/unixwin/niubash)](https://github.com/unixwin/niubash/stargazers)

<a href="#quick-start"><img src="https://img.shields.io/winget/v/Unixwin.Niubash?style=for-the-badge&logo=windows&label=winget" height="36" alt="winget"></a>&nbsp;&nbsp;<a href="https://apps.microsoft.com/detail/xpddrqg5vcvn51"><picture><source media="(prefers-color-scheme: dark)" srcset="https://get.microsoft.com/images/en-us%20dark.svg"><img src="https://get.microsoft.com/images/en-us%20light.svg" height="36" alt="Microsoft Store"></picture></a>

</div>

**[Quick start](#quick-start) · [What ships](#what-niu-ships) · [Git & credentials](#git-and-credentials) · [Why niu](#why-niu) · [AI agents](#built-for-ai-agents) · [Platforms](#platforms) · [Limitations](#known-limitations-stated-plainly)**

<p align="center">
  <a href="assets/demo-gitbash.gif"><img src="assets/demo-gitbash-poster.png" alt="The same commands under Git Bash and under niubash, side by side" width="880" /></a>
</p>

*The same commands, side by side — Git Bash's MSYS layer vs niu. Tap the image for the animated version.*

## Quick start

All downloads start at [unixwin.dev](https://unixwin.dev); the newest build is always on [Releases](https://github.com/unixwin/niubash/releases).

**Windows — winget:**

```powershell
winget install --id Unixwin.Niubash
```

**Windows — installer:** download `niubash-v*-win-*-setup.exe` from [Releases](https://github.com/unixwin/niubash/releases) and run it. The per-user installer needs no administrator rights, creates the Windows Terminal profile, and — since [#1141](https://github.com/unixwin/niubash/pull/1141) — puts both `{app}` (so `niu` resolves) and `{app}\winuxcmd\bin` (the declared `git` / `wpm` command-entry directory) on the user `PATH`; `winuxcmd\usr\bin` deliberately stays off `PATH`.

**Linux — apt** (x86_64, aarch64; Ubuntu 22.04+, Debian 12+):

```sh
curl -fsSL https://unixwin.github.io/apt/KEY.gpg | sudo gpg --dearmor -o /usr/share/keyrings/niubash-archive-keyring.gpg
echo "deb [signed-by=/usr/share/keyrings/niubash-archive-keyring.gpg] https://unixwin.github.io/apt stable main" | sudo tee /etc/apt/sources.list.d/niubash.list
sudo apt update && sudo apt install niubash
```

**Linux / macOS portable:** take the matching `.tar.gz` from [Releases](https://github.com/unixwin/niubash/releases), untar it, and run `niu`. Linux requires glibc 2.35+; macOS builds cover aarch64 and x86_64. Android (aarch64, armv7) ships release `.zip` assets for Termux — see [Platforms](#platforms).

<details>
<summary><strong>Scoop, archive formats, and building from source</strong></summary>

**Scoop** installs the portable zip and shims `niu` onto `PATH`. The Extras-bucket submission ([ScoopInstaller/Extras#19334](https://github.com/ScoopInstaller/Extras/pull/19334)) is still in review; once it merges, use `scoop bucket add extras` and `scoop install niubash`. Until then:

```powershell
scoop install https://raw.githubusercontent.com/unixwin/niubash/master/installer/scoop/niubash.json
```

**Which Windows archive?** Prefer `.tar.gz` (`tar -xf niubash-v*-win-x64.tar.gz`, built into Windows 10+): it restores the bundled git/awk payload's hardlinks, so the extracted tree stays small. `.7z` is the smallest download but expands the duplicated payload content. `.zip` is for tooling that only speaks zip; it cannot represent the hardlinks and is much larger. The full packaging contract is in [installer.md](docs/src/installer.md).

**From source** (Rust 1.95+):

```sh
git clone https://github.com/unixwin/niubash.git
cd niubash
cargo build --release
```

</details>

On Windows, configuration is one file, `~/.niubashrc`, in plain Bash syntax. Linux/macOS login shells additionally follow the GNU profile chain; `~/.bashrc` is never sourced directly. Start with [Getting started](docs/src/getting-started.md).

### First run, verified

```console
$ niu --version
Niubash <version> — bash-compatible shell for Windows, Linux, macOS, and Android
  rubash   git <rubash-revision>
  winuxcmd WinuxCmd <winuxcmd-version>

$ niu -c 'echo $BASH_VERSION'
5.3.20(1)-release
```

`--version` names the exact engine and command-layer builds the binary carries, so “which build am I talking to” always has an answer on record — the property an agent's logs depend on ([rubash#488](https://github.com/unixwin/rubash/issues/488)). The engine revision each release pins lives in `scripts/release/rubash-pin.json`, which is the single source for that value; `niu --version` reports the build actually running, and WinuxCmd 1.2.4 rides the same release. The release badge above tracks the current release.

## What niu ships

On Windows, one `niu.exe` carries the whole stack:

- the [rubash](https://github.com/unixwin/rubash) language engine — GNU Bash 5.3 semantics implemented natively in Rust, with no emulation layer;
- [WinuxCmd](https://github.com/unixwin/winuxcmd) — 176 Unix commands plus the internal `wpm` and `[` helpers (178 applets), built native for shell use;
- [niu-git](https://github.com/unixwin/niu-git) — the real git-for-windows C source built with MSVC, so the `git` binary is git itself: no MSYS runtime, no launcher hop, no bundled perl; git's shell-script parts run on niubash's own `sh`;
- a git-aware prompt, completion, and a permission-modeled plugin system driven by `~/.niubashrc`.

The Linux and macOS builds are portable `niu` binaries that use the system's own tools. The full per-platform contract, including the honest status of every target, lives in [platform-support.md](docs/src/platform-support.md).

**The MSYS boundary, stated honestly ([#1126](https://github.com/unixwin/niubash/issues/1126)):** the shell engine, WinuxCmd coreutils, and niu-git themselves contain no MSYS runtime and load no `msys-2.0.dll`. Tools that WinuxCmd does not currently ship — `gzip`, `perl`, `mount`, `tar`, `ssh`, and `xz` — are outside the bundle and resolve through the normal system `PATH`; on a machine with Git for Windows installed, that can mean Git's MSYS or mingw64 trees. That PATH fall-through is the current behavior and is documented here as a product-coverage boundary rather than hidden behind the “no MSYS runtime” claim; whether and how to change it is tracked in [#1126](https://github.com/unixwin/niubash/issues/1126).

## Git and credentials

Inside niu, the bundled niu-git wins by default because the bundled command directories are injected ahead of the inherited `PATH`. Set `NIU_USER_PATH_FIRST=1` before starting niu to make your own `PATH` order win wholesale instead — your git, bash, grep, and everything else — with the bundled commands appended as fallback. Programs outside niu can use the bundled git through the single entry directory `<root>\winuxcmd\bin`; never put `winuxcmd\usr\bin` on `PATH`. Details: [Using Git](docs/src/using-git.md).

Credential setup is automatic where it is safe. When a niu session will actually run the bundled niu-git and the user has not configured a credential helper, niu seeds a session-scoped `credential.helper` through git's environment config: it prefers the host Git Credential Manager — including the `ucrt64` layout — and falls back to the bundled `wincred` helper ([#1069](https://github.com/unixwin/niubash/pull/1069), [#1112](https://github.com/unixwin/niubash/pull/1112)). The seed is skipped when a foreign git leads the effective `PATH` or when the user already configured credentials. Standalone `niu-git` launched outside niu does not receive this niu-session seeding; it uses the git configuration visible to that process, so configure `credential.helper` there as you would for any other git.

## Why niu

| | **Niubash** | **Git Bash** |
| --- | --- | --- |
| Engine | Bash semantics reimplemented natively in Rust; no emulation layer | GNU Bash ported onto the MSYS2 POSIX emulation runtime |
| Bash language level | GNU Bash 5.3 semantics, including `${ cmd; }` no-fork substitution | GNU Bash 5.2 in current Git for Windows |
| Path handling | Windows paths are native; one documented translation contract | Heuristic argument rewriting, with `MSYS_NO_PATHCONV` as the opt-out |
| `git` | Real git-for-windows C source built with MSVC | git launched through the MSYS runtime |
| Subshells | `( )` and `$( )` run in-process | `fork()` emulation |
| Console devices | `/dev/tty` redirects behave like GNU | Console device redirects fail in the MSYS layer |
| Install footprint | ≈16 MB, zero DLLs | ≈440 MB + 20 MB `msys-2.0.dll` (project-measured, 2026-10-25) |

The long version — with same-command-line side-by-sides of what reaches a native process — is [Why niubash](docs/src/why-niubash.md).

<details>
<summary><strong>Why not Git Bash / MSYS2 / Cygwin — the longer evidence</strong></summary>

**Git Bash** calls itself, verbatim, “a BASH emulation used to run Git from the command line” — an emulation built to run Git. Console device redirects such as `echo >/dev/tty` fail outright with `Invalid argument` in its MSYS layer, where niubash matches GNU. Its bundled bash is on the 5.2 line, so bash 5.3's `${ cmd; }` nofork substitution does not exist. Its prompt runs `__git_ps1` — a git process — on every draw. niu's git segment asks your own git at most once per prompt pass (one bounded `status --porcelain=v2 --branch` query, 2 s timeout), and repaints within the pass reuse that result instead of spawning again.

**MSYS2**'s own documentation concedes that arguments resembling Unix paths are automatically rewritten before being passed to native programs — and that the rewriting “isn't perfect,” hitting arguments that aren't paths, or path lists that aren't. niubash keeps translation deliberately narrow: quoted arguments are translated exactly like unquoted ones when they spell a path, `name=value` forms are left alone, and the only device translation is the exact token `/dev/null` → `nul`; every overreach ever found became a public issue and a pinned regression test.

**Cygwin** states on its own site that its core is a DLL providing POSIX API functionality, and that applications must be rebuilt from source to run in its world. The simulation layer is its official definition. niubash is a native build: no simulation DLL.

</details>

<details>
<summary><strong>Command-layer and lightweight-shell measurements</strong></summary>

The bundled command layer is **WinuxCmd**: native Windows builds evolved in lockstep with this shell; path forms, argument passing, and shell interplay are designed against shell semantics. The obvious alternative, Microsoft's own coreutils package, is an upstream uutils build *packaged* for PowerShell/CMD. Its README states its own limits: no `/dev/null`, no POSIX signals, `kill` and `timeout` not shipped, and twenty-plus commands — `chmod`, `chown`, `id`, `tty`, `mkfifo`, `nohup`, `stty`, … — dropped wholesale as “POSIX-only concepts”. A command layer for a shell cannot start by discarding the concepts a shell lives on.

Of the lightweight Rust-shell peers, hush is a Lua-based language that never claimed to replace bash, and Oils/OSH calls itself an “upgrade path from bash”, not a drop-in. **brush** claims the drop-in. Measured with a 306-case differential corpus byte-compared against GNU Bash 5.3.20, its shipped v0.4.0 scored 181/306 and a source build of its then-latest master scored 183/306, against rubash's 304/306 on the same ruler. The misses were foundation mechanisms: alias timing, `wait $!`, recursive globstar, and nameref `unset`. Its Windows support is self-described “Preview”, and v0.4.0 shipped no Windows binary.

Complete bash semantics re-implemented path by path without fork, plus cross-platform itself, is what the published same-caliber ledgers currently put at **456,762 net lines**: rubash 391,758 + niubash 65,004, tests excluded. The rubash ledger is [rubash docs/code-size.md](https://github.com/unixwin/rubash/blob/master/docs/code-size.md); the niubash-side measurement there is dated 2026-11-20, and this repository's gross weekly table is under [Code size](#code-size).

</details>

## Built for AI agents

Models are trained on Bash; on Windows their commands deserve a shell that executes them the way they were written.

- **Launching an agent from niu usually just works.** niu exports `SHELL=<path to niu.exe>`, so agents that follow the POSIX shell convention inherit niu automatically. Agents started outside niu do not inherit that variable and require the per-agent setup documented in [Coding agents on Windows](docs/src/agents.md).
- **Install the agent skill:** `niu skill install` installs the bundled niubash skill for agent consumption (`--target all` covers the supported agent directories); `niu skill status` reports whether each copy is current.
- **`--ec`: stop quoting commands, base64 them instead.** An agent's command passes through several hosts before it reaches the shell — and every one can break nested quotes, expand `$`, or eat backslashes. niu accepts the whole command as one base64 string, so there is nothing left to escape:

  ```console
  # printf '%s\n' "hello from niu"
  $ niu --ec cHJpbnRmICclc1xuJyAiaGVsbG8gZnJvbSBuaXUi
  hello from niu
  ```

  PowerShell's `-EncodedCommand` spelling works too; the decoder accepts wrapped lines, missing padding, and an optional `v1:` prefix. The full Python / Node / Rust / PowerShell cookbook is in [agents.md](docs/src/agents.md#--ec--the-verbatim-handoff-cookbook).

- **Wiring a tool to niu?** Wherever the host assembles `["-c", cmd]`, assemble `["--ec", b64]` instead. Shell flags still work in front of the payload: `niu -eu -o pipefail --ec <b64>`.
- **Deterministic non-interactive behavior.** `niu -c` and script runs are quiet and stable: no banners, stable stdout/stderr, exact exit-code propagation.
- **No path roulette.** There is no `MSYS_NO_PATHCONV` to remember and no heuristic rewriting behind the child's back — path-shaped operands follow one documented contract ([windows-path-contract.md](docs/src/windows-path-contract.md)).

The casualty list that motivates this — real agent failures on PowerShell and emulation shells, with receipts — is in [Why niubash](docs/src/why-niubash.md#agent-casualties-with-receipts).

## Compatibility & testing

niu's language semantics are the rubash engine's, and they are gated mechanically, not anecdotally:

- GNU's own 83-suite upstream corpus is the yardstick; the full ledger lives in the [rubash README](https://github.com/unixwin/rubash#compatibility-at-a-glance), and rubash CI replays the corpus on Linux on every push.
- The independent 246-case differential suite against GNU Bash 5.3.20 is at 244/246 byte-identical in the last published audit; the 306-case corpus used for peer measurements scores rubash 304/306.
- Every fixed issue lands with a regression test named for the issue, asserting the GNU behavior (`tests/compat.rs`, `tests/host_contract.rs`, and the per-capability fixtures in the [compatibility matrix](docs/src/rubash-bash-compat-matrix.md)).
- Releases are smoke-gated and budget-gated: no artifact ships unless it runs on its own OS and stays inside the per-asset timing budgets.
- Live repository counters are machine-generated in [docs/repo-stats.md](docs/repo-stats.md) rather than hardcoded here.

## Receipts

Each claim links to the artifact that produced it: a committed log, a baseline file, or a CI gate.

<details>
<summary><strong>Real-world harvest and framework timing evidence</strong></summary>

**6,336 real-world shell assets, harvested and replayed one by one.** The pipeline pulls shell scripts, frameworks, themes, and dotfiles from GitHub and sources each one under niu, recording a per-asset verdict: 4,891 OK, 350 slow, 224 that GNU Bash also fails, 101 hangs, 698 that never fetched — plus 72 in the small buckets: 54 syntax forms rubash still rejects where GNU accepts, 17 early exits, 1 error storm. The full log is committed ([eco-harvest.py](scripts/harvest/eco-harvest.py), [eco-test.py](scripts/harvest/eco-test.py), snapshot [wt92-local-20261005](scripts/harvest/snapshots/wt92-local-20261005/)).

**Framework assets are sourced and timed.** The timing baseline loads 437 real oh-my-bash and bash-it assets (166 themes plus plugins, completions, aliases) and measures three phases per asset (source, first prompt, re-render) as a median of three runs. That includes the nvm assets of both frameworks, and real users' dotfiles that load nvm.sh go through the same harness with per-phase timings on record ([baseline](scripts/perf/baselines/asset-timing-baseline.json), [snapshot](scripts/harvest/snapshots/wt92-local-20261005/)).

**A release cannot ship slow.** Every asset in [budgets.json](scripts/perf/budgets.json) carries a measured budget (healthy themes re-render in 11–35 ms and the budget line is 120 ms on the Windows reference baseline; 5× over budget is a hard fail). The release pipeline runs the `perfbudget` gate and fails the release on a breach; a nightly run watches the trend.

</details>

## Performance

Every number below comes from one published protocol — the 2026-10-25 baseline (PERF-BASELINE-2026-10-25, in the public [shellbench](https://github.com/unixwin/shellbench) repo): release builds, Linux, against a self-built GNU Bash 5.3.20.

**The honest headline.** The embedded rubash engine pays a roughly uniform **~3× floor tax** on interpreter-bound micro-work (arithmetic, function calls, assignment, read loops at 2.8–3.2× per-op). Beating GNU across the full table is the stated goal; the current status is published, not hidden. Where the cost is process creation, the model inverts: pipeline stages and command substitution run in-process, at **0.05×** (pipe) and **0.11×** (command-substitution loop) of GNU's time.

**Startup — the one quotable set.** `-c 'true'`, p50 of 50 interleaved samples, release builds, Linux: **niu 3.96 ms, rubash 3.43 ms, GNU Bash 5.3.20 2.59 ms**. No Windows startup figures are quoted until re-measured on real Windows hardware under the same protocol.

**Loop scripts — one Windows machine, measured.** Same-machine Windows measurement (niubash 1.4.4): a 50-iteration loop over a `sed|grep|awk` pipeline — 150 external command launches in total — takes 1.502s in niubash and 27.256s in Git Bash, roughly 18×. The gap is Windows process-startup cost: no fork, no POSIX emulation layer, a startup surface more than an order of magnitude smaller. Original record: [niubash #567](https://github.com/unixwin/niubash/issues/567).

**Android, stated plainly.** An on-device Android baseline exists ([#352](https://github.com/unixwin/niubash/issues/352)); its engine-side root causes were found and closed, fork-bound workloads already ran faster there, and a post-fix on-device re-measure is still owed — we say so instead of quoting stale pre-fix numbers.

## Platforms

| Platform | Status | Ships as |
|---|---|---|
| Windows x64 / ARM64 | Released; smoke-gated every release | installer `.exe` + portable `.tar.gz`/`.7z`/`.zip`, Unix commands bundled |
| Linux x86_64 / aarch64 (glibc 2.35+) | Released; smoke-gated every release | apt repo (`stable`), portable `.tar.gz`, uses system tools |
| macOS aarch64 / x86_64 | Released; smoke-gated every release | portable `.tar.gz`, uses system tools |
| Android aarch64 / armv7 | Shipped since v1.4.3; runs on real devices (Termux), release smoke gate not yet wired in CI | NDK-linked `.zip` release asset |
| OpenHarmony (`aarch64-unknown-linux-ohos`) | CI check only, no release | kept compiling by CI, never run on a device |

“Smoke-gated” means the artifact is built, then run on its own OS against four checks (`--version`, `-c` execution, a pipeline through native coreutils, the offline plugin stack) before upload. OpenHarmony has not passed that gate; Android still lacks the automated per-release smoke leg in CI. The per-platform contract and full status matrix live in [platform-support.md](docs/src/platform-support.md).

## Quick answers

- **Does niu require WSL?** No. niu is a native build on every platform it ships for: on Windows there is no Linux VM, no emulation layer, no `/mnt/c`.
- **Does niu run real Bash scripts?** Yes. The rubash engine is gated on GNU Bash's own upstream test suites; the record lives in the [compatibility matrix](docs/src/rubash-bash-compat-matrix.md).
- **Beyond Git Bash compatibility.** Console device redirects work where even Git Bash fails: `echo >/dev/tty`, `exec 3<>/dev/tty`, and `test -e /dev/tty` all behave like GNU — the engine maps `/dev/tty` to the console and splits `CON` into its `CONIN$`/`CONOUT$` halves. This is what keeps `git`/`ssh` askpass prompts working.
- **Can I install niu on Android or HarmonyOS today?** Android yes: release `.zip` assets ship since v1.4.3 and run on real devices (Termux aarch64/armv7). HarmonyOS not yet: it compiles in CI but has no installable artifact.
- **Which git does niu use — and how do I use niu's git from pwsh or an IDE?** The bundled niu-git wins inside niu by default; set `NIU_USER_PATH_FIRST=1` to let your own `PATH` order win instead. Outside niu, use `<root>\winuxcmd\bin` — never `usr\bin`. Details: [Using Git](docs/src/using-git.md).
- **Migrating a Git Bash script — why does `cmd //c` sit at a prompt?** `//` is MSYS's escape for its own argument rewriting, which niu does not have: cmd.exe receives the literal `//c` and opens an interactive session. Use `cmd /c`; under niu it works as written ([path contract](docs/src/windows-path-contract.md#shell-namespace-ownership)).

## Known limitations, stated plainly

- **The installer is not code-signed yet.** Windows SmartScreen will warn on first run ([#511](https://github.com/unixwin/niubash/issues/511) — a SignPath signing route is set up; production release-signing approval is still pending). Verify downloads against the published SHA-256 sums in the meantime.
- **Interpreter speed is a measured, published gap** (see [Performance](#performance)) — not a hidden one. Process-bound workloads already lead; interpreter-bound micro-work is the hard target of the performance programme.
- **The WinuxCmd coverage boundary is explicit.** Tools outside the bundled command set resolve through system `PATH`, which can include Git for Windows' MSYS-tree tools ([#1126](https://github.com/unixwin/niubash/issues/1126); see [What niu ships](#what-niu-ships)).

## Documentation

[Docs site](https://unixwin.github.io/niubash/) · [Getting started](docs/src/getting-started.md) · [Installer](docs/src/installer.md) · [Using Git](docs/src/using-git.md) · [Coding agents](docs/src/agents.md) · [Why niubash](docs/src/why-niubash.md) · [Platform support](docs/src/platform-support.md) · [Bash compatibility matrix](docs/src/rubash-bash-compat-matrix.md) · [Roadmap](docs/src/niubash-roadmap.md)

On the engine side, the 1.5 line includes the **embeddable engine API** ([rubash#595](https://github.com/unixwin/rubash/issues/595)) and a **native script debugger** — `rubash --debug` for humans and `--dap` for editors, two front ends over one debug session ([rubash#497](https://github.com/unixwin/rubash/issues/497)).

---

If niu saved you a Linux VM, a mangled quote, or an argument PowerShell ate, [star the repo](https://github.com/unixwin/niubash) and tell a developer. ★

## Code size

The net caliber (non-blank lines, tests excluded) is shared with rubash and maintained in [rubash's docs/code-size.md](https://github.com/unixwin/rubash/blob/master/docs/code-size.md). The table below is the gross caliber — [tokei](https://github.com/XAMPPRocky/tokei) over the whole tree, tests included, refreshed weekly by the readme-stats workflow.

<!-- AUTO:CODE-SIZE:START -->
| Language | Files | Code lines |
|---|---:|---:|
| Rust | 344 | 133,773 |
| JSON | 24 | 65,396 |
| Python | 47 | 21,017 |
| TOML | 185 | 9,638 |
| Shell | 58 | 2,576 |
| PowerShell | 10 | 1,254 |
| C | 1 | 352 |
| SVG | 23 | 180 |
| BASH | 12 | 69 |
| JavaScript | 1 | 66 |
| Other | 3 | 105 |
| **Total** | **708** | **234,426** |
<!-- AUTO:CODE-SIZE:END -->

## Maintainers

| Maintainer | Role |
|---|---|
| [@caomengxuan666](https://github.com/caomengxuan666) | Creator and core maintainer |
| [@arookieofc](https://github.com/arookieofc) | Core maintainer |

Everyone who has landed code is listed under [Contributors](#contributors).

## Contributors

<!-- ALL-CONTRIBUTORS-BADGE:START - Do not remove or modify this section -->
[![All Contributors](https://img.shields.io/badge/all_contributors-70-orange.svg?style=flat-square)](#contributors)
<!-- ALL-CONTRIBUTORS-BADGE:END -->

Thanks to everyone building niubash — issues, fixes, plugins, adapted work, and engine work upstream ([emoji key](https://allcontributors.org/docs/en/emoji-key)):

<!-- ALL-CONTRIBUTORS-LIST:START - Do not remove or modify this section -->
<!-- prettier-ignore-start -->
<!-- markdownlint-disable -->
<table>
  <tbody>
    <tr>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/caomengxuan666"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F114896873&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="caomengxuan666" title="caomengxuan666" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/arookieofc"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F186315048&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="arookieofc" title="arookieofc" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/apps/devin-ai-integration"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F158243242&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="devin-ai-integration[bot]" title="devin-ai-integration[bot]" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/daiaji"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F25875791&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="daiaji" title="daiaji" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/cognition-team"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F167951170&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="cognition-team" title="cognition-team" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/Uarz"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F149165079&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="Uarz" title="Uarz" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/Catapult291"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F200960228&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="Catapult291" title="Catapult291" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/Yuren0312"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F168316868&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="Yuren0312" title="Yuren0312" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/jhermelink"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F32125320&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="jhermelink" title="jhermelink" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/x2410516039"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F234159335&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="x2410516039" title="x2410516039" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/cmx"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F42783691&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="cmx" title="cmx" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/apps/github-actions"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F41898282&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="github-actions[bot]" title="github-actions[bot]" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/arookieofc-ai"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F282213208&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="arookieofc-ai" title="arookieofc-ai" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/dingyi580"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F63770542&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="dingyi580" title="dingyi580" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/ShiomiHC"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F136112345&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="ShiomiHC" title="ShiomiHC" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/qwased"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F35343489&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="qwased" title="qwased" /></a></td>
    </tr>
    <tr>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/kite12580"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F93443965&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="kite12580" title="kite12580" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/xuangeyouneihan"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F50788434&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="xuangeyouneihan" title="xuangeyouneihan" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/jay-waves"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F88886108&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="jay-waves" title="jay-waves" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/whq12520"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F113580774&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="whq12520" title="whq12520" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/YMRwithNoworry"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F168279861&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="YMRwithNoworry" title="YMRwithNoworry" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/codex"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F267193182&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="codex" title="codex" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/sonyxu"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F25625821&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="sonyxu" title="sonyxu" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/chmzs"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F66004504&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="chmzs" title="chmzs" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/willisdai"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F9738313&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="willisdai" title="willisdai" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/yangxu52"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F64672399&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="yangxu52" title="yangxu52" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/xiaoyun94"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F8382233&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="xiaoyun94" title="xiaoyun94" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/CKlimeths"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F86591721&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="CKlimeths" title="CKlimeths" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/yidasanqian"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F10655188&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="yidasanqian" title="yidasanqian" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/CarterLi"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F6134068&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="CarterLi" title="CarterLi" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/debugzxcv"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F5125392&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="debugzxcv" title="debugzxcv" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/jacklove123"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F16149385&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="jacklove123" title="jacklove123" /></a></td>
    </tr>
    <tr>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/I-Want-ToBelieve"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F24669431&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="I-Want-ToBelieve" title="I-Want-ToBelieve" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/h897105167"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F55684602&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="h897105167" title="h897105167" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/cristianadam"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F1257414&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="cristianadam" title="cristianadam" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/yzc3582"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F122617095&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="yzc3582" title="yzc3582" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/aiprogramming"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F37262905&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="aiprogramming" title="aiprogramming" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/mm-zcx"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F23428120&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="mm-zcx" title="mm-zcx" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/poorjackman"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F59805382&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="poorjackman" title="poorjackman" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/linrongbin16"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F6496887&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="linrongbin16" title="linrongbin16" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/aphrody-dev"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F324927936&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="aphrody-dev" title="aphrody-dev" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/Aether-254"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F67494671&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="Aether-254" title="Aether-254" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/nicriverhoo"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F28250187&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="nicriverhoo" title="nicriverhoo" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/magicprinc"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F362366&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="magicprinc" title="magicprinc" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/Zniece"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F193718422&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="Zniece" title="Zniece" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/T-Auto"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F183904010&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="T-Auto" title="T-Auto" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/SuperYogurt"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F43920641&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="SuperYogurt" title="SuperYogurt" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/heptaspirit"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F36258795&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="heptaspirit" title="heptaspirit" /></a></td>
    </tr>
    <tr>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/GavinMo1"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F147314959&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="GavinMo1" title="GavinMo1" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/Yzyxmm"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F167607192&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="Yzyxmm" title="Yzyxmm" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/leeefun"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F66462907&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="leeefun" title="leeefun" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/chengzhirenchaoshuai"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F39147322&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="chengzhirenchaoshuai" title="chengzhirenchaoshuai" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/bbvdf"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F5507755&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="bbvdf" title="bbvdf" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/ceeeeeeeeeeeeeeeeb"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F109498063&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="ceeeeeeeeeeeeeeeeb" title="ceeeeeeeeeeeeeeeeb" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/delta-me13"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F122070254&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="delta-me13" title="delta-me13" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/EidnG3lZ"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F117754938&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="EidnG3lZ" title="EidnG3lZ" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/arookieofc-dev"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F186315048&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="arookieofc-dev" title="arookieofc-dev" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/Pius-x"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F22451519&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="Pius-x" title="Pius-x" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/Vector2053"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F160245269&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="Vector2053" title="Vector2053" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/WXR-SEU"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F181736666&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="WXR-SEU" title="WXR-SEU" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/Flybicy"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F88018322&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="Flybicy" title="Flybicy" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/StvEmn"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F57534923&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="StvEmn" title="StvEmn" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/Ghost2391"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F30175260&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="Ghost2391" title="Ghost2391" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/huxint"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F58075853&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="huxint" title="huxint" /></a></td>
    </tr>
    <tr>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/iamxiaojianzheng"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F29248764&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="iamxiaojianzheng" title="iamxiaojianzheng" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/lanyu-211"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F221097972&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="lanyu-211" title="lanyu-211" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/K-Jotaro"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F111753946&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="K-Jotaro" title="K-Jotaro" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/vecStardo"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F76275318&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="vecStardo" title="vecStardo" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/Zhanhuo0"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F88447325&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="Zhanhuo0" title="Zhanhuo0" /></a></td>
      <td align="center" valign="top" width="6.25%"><a href="https://github.com/hollykbuck"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F101749900&w=80&h=80&fit=cover&mask=circle" width="40" height="40" alt="hollykbuck" title="hollykbuck" /></a></td>
    </tr>
  </tbody>
</table>

<!-- markdownlint-restore -->
<!-- prettier-ignore-end -->

<!-- ALL-CONTRIBUTORS-LIST:END -->
Commit counts for everyone who has landed code (bots excluded), refreshed weekly by the readme-stats workflow:

<!-- AUTO:CONTRIBUTORS:START -->
| Contributor | Commits |
|---|---:|
| [@caomengxuan666](https://github.com/caomengxuan666) | 2,028 |
| [@arookieofc](https://github.com/arookieofc) | 35 |
| [@cognition-team](https://github.com/cognition-team) | 5 |
| [@Catapult291](https://github.com/Catapult291) | 4 |
| [@Uarz](https://github.com/Uarz) | 4 |
| [@daiaji](https://github.com/daiaji) | 4 |
| [@arookieofc-ai](https://github.com/arookieofc-ai) | 2 |
| [@jhermelink](https://github.com/jhermelink) | 2 |
| [@Yuren0312](https://github.com/Yuren0312) | 1 |
| [@codex](https://github.com/codex) | 1 |
| [@dingyi580](https://github.com/dingyi580) | 1 |
<!-- AUTO:CONTRIBUTORS:END -->

## License

MIT. See [LICENSE](LICENSE).
