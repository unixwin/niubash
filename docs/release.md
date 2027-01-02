# Release pipeline

How `.github/workflows/release.yml` turns a `vX.Y.Z` tag into release
artifacts. Runtime checks vary by target. Windows arm64 gets a PE
architecture check on x64 and Android gets an ELF check on Linux.

## Trigger and pinning (all platforms)

- Trigger: push of a `v*` tag, or `workflow_dispatch` with an explicit tag.
- Pushed `v*` tags are protected by the `release-tags-are-immutable`
  ruleset (niubash#425, [release-tag-ruleset.md](release-tag-ruleset.md)):
  creation stays open to anyone with `write`, but moving or deleting a
  tag requires an org-admin bypass. A tag push is therefore one-shot —
  re-fly failures via `workflow_dispatch`, fix bad releases forward with
  the next patch tag.
- The tag must match `^v\d+\.\d+\.\d+$`, must exist as a git tag, and the
  `version` in `Cargo.toml` at that tag must equal the tag's version. Any
  mismatch fails the build.
- The Windows, Linux and macOS jobs fetch the exact `rubash_rev` from
  [rubash-pin.json](../scripts/release/rubash-pin.json) into `../rubash`
  (the `[patch]` path override). Each job reports its revision and fails if
  that checkout is dirty. `build.rs` embeds the same revision into the
  binary, so `niu --version` names the engine the binary actually contains.
- The `release` job checks that the three platform jobs compiled the same
  rubash revision before publishing.

## Artifact matrix

| Job | Runner | Rust target | Artifacts | Contents |
| --- | --- | --- | --- | --- |
| `build-windows` (x64) | `windows-2025` | `x86_64-pc-windows-msvc` (crt-static) | `niubash-v{ver}-win-x64.zip`, `.tar.gz`, `.7z`, `-setup.exe`, `niubash-win-x64.*` aliases | `niu.exe`, WinuxCmd, bash/sh shims, icons |
| `build-windows` (arm64) | `windows-2025` | `aarch64-pc-windows-msvc` (crt-static) | same, `-arm64` | same |
| `build-linux` (x86_64) | `ubuntu-22.04` | `x86_64-unknown-linux-gnu` | `niubash-v{ver}-linux-x86_64.tar.gz` | `niu`, `README.md`, `LICENSE` |
| `build-linux` (x86_64, musl) | `ubuntu-22.04` | `x86_64-unknown-linux-musl` (static) | `niubash-v{ver}-linux-x86_64-musl.tar.gz` | same |
| `build-linux` (aarch64) | `ubuntu-22.04-arm` | `aarch64-unknown-linux-gnu` | `niubash-v{ver}-linux-aarch64.tar.gz` | same |
| `build-linux` (aarch64, musl) | `ubuntu-22.04-arm` | `aarch64-unknown-linux-musl` (static) | `niubash-v{ver}-linux-aarch64-musl.tar.gz` | same |
| `build-macos` (aarch64) | `macos-latest` (arm64) | `aarch64-apple-darwin` | `niubash-v{ver}-macos-aarch64.tar.gz` | same |
| `build-macos` (x86_64) | `macos-latest` (arm64) | `x86_64-apple-darwin` (cross) | `niubash-v{ver}-macos-x86_64.tar.gz` | same |
| `build-android` (optional) | `ubuntu-22.04` | `aarch64-linux-android`, `armv7-linux-androideabi` | `niubash-v{ver}-android-{aarch64,armv7}.zip` | `niu`, `README.md`, `LICENSE` |

Each tarball unpacks to a single `niubash-v{ver}-{os}-{arch}/` directory
(musl tarballs: `niubash-v{ver}-linux-{arch}-musl/`);
`./niu` runs from anywhere. The `release` job attaches every artifact
(`*.zip`, `*.exe`, `*.tar.gz`, `*.7z`) with `fail_on_unmatched_files: true`.

## Windows portable archives: hardlink-native by design (niubash#470)

The Windows portable tree ships the wpm install layout, whose payload
families are NTFS hardlinks (the whole `git.exe` family is one shared
binary; `awk`/`gawk` likewise). `Copy-Item` staging flattens those links,
which is why the v1.4.2 x64 zip weighed 57.1 MB with ~61% duplicated
payload bytes. `package-release.ps1` now re-links byte-identical staged
files (SHA-256 grouped, content-neutral — every path keeps the same bytes,
so the zip, the setup.exe, and the staged smoke gates are unchanged) and
produces two companions next to the unchanged zip:

- **`*.tar.gz` — recommended.** Windows' built-in bsdtar records the
  hardlinks as tar hardlink entries and restores them on extraction
  (measured on the v1.4.2 tree: 54.47 MB zip -> 29.63 MB tar.gz; unpacked,
  the git/awk families share one physical copy again). `tar -xf` works on
  Windows 10 1803+ out of the box. On a filesystem without hardlink support
  (FAT32/exFAT) extraction degrades harmlessly to independent byte-identical
  copies.
- **`*.7z` — smallest download.** Solid LZMA collapses the duplicated
  content on its own (13.09 MB measured); `-snh` is passed for intent, but
  measured 7-Zip 26.04 neither stores nor restores NTFS hardlinks, so a
  7z-extracted tree holds independent copies — byte-identical files, larger
  disk footprint.
- **`*.zip` — unchanged**, stores every payload in full, kept for tooling
  that only speaks zip.

The workflow's "Verify hardlink-native archives" step round-trips both
companions before upload: byte-identity of every file against the staged
tree (both formats), plus `fsutil` link-count probes on the `.tar.gz`
extraction (the bash/sh shim family on every leg; the `git.exe` family when
niugit pre-installed). The rejected alternative — zero-byte placeholders
plus a relink manifest/script — is recorded as such in #470: it breaks
manual unzip, fights wpm's upgrade path, trips antivirus on zero-byte
executables, and its symlink fallback fails on FAT32/non-admin; hardlink
sharing inside a tree of complete files has none of those failure modes.

## Unix decisions (recorded)

- **gnu and musl both released** — the Unix release ships `*-linux-gnu`
  for the glibc floor below, plus fully static
  `*-linux-{x86_64,aarch64}-musl` tarballs for Alpine, scratch containers
  and hosts older than that floor. The musl legs were originally held
  back because "musl has never been compiled in this repo, so a musl leg
  would ship an untested libc surface; add musl legs only after they
  carry the same smoke gate green." That condition is now discharged on
  both arches:
  - `cross-target-check` compiles the workspace for
    `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl` and
    `aarch64-unknown-linux-ohos` (the OpenHarmony target, HarmonyOS PC)
    — this caught rubash's glibc-only `__rlimit_resource_t` typedef,
    which broke both targets while the glibc-only `cross-check` stayed
    green (rubash#449). The aarch64 musl leg runs on the native arm64
    runner, where musl-tools provides a native aarch64 musl-gcc — no
    cross toolchain, no glibc headers in the loop.
  - `cross-target-smoke` (x86_64) and `cross-target-smoke-aarch64`
    build each musl binary `--release` and run the **same checks as the
    release legs** (see "The smoke gate" below) against it, natively —
    a static musl binary runs on its native-arch runner, so unlike the
    ohos target it carries the real gate, not just a compile check.
    Both first assert the binary is actually static (`ldd` must report
    `statically linked`), so a silent re-link against the runner's
    glibc cannot pass.

  With that coverage in place, the owner made the delivery decision to
  ship the musl tarballs on 2027-01-01. The release legs run the same
  smoke gate as the gnu legs and additionally assert static linkage
  before packaging (see "The smoke gate").
- **glibc floor: 2.35** (the ubuntu-22.04 build image). Covers Ubuntu 22.04+,
  Debian 12+. When the ubuntu-22.04 image retires, move all four Linux
  legs forward together and update this floor — never leave the legs of
  one arch on different images.
- **Native arm64 runner, not cross/qemu** — `ubuntu-22.04-arm` is free for
  public repos and runs the smoke gate on the real target CPU. `cross`/qemu
  builds cannot execute the binary natively without extra emulation, which
  weakens the honest gate.
- **macOS shape** — `macos-13` (the last Intel runner) is retired, so both
  macOS targets build on the arm64 runner: `aarch64-apple-darwin` natively,
  `x86_64-apple-darwin` as a first-class Apple cross-compile (same SDK).
  The x86_64 smoke gate runs under Rosetta 2 (`arch -x86_64`), installed on
  demand by the job. The effective macOS deployment floor is whatever the
  runner's SDK + rustc defaults produce; treat the smoke-verified host
  (printed by `sw_vers` in the job log) as the tested configuration.
- **No bundling on Unix** — Unix tarballs carry only `niu` + `README.md` +
  `LICENSE`. Native system tools (coreutils etc.) are used as-is. WinuxCmd
  and the wpm package-manager surface are Windows-only by compile-time cfg;
  that red line must not be weakened (no `wpm` strings on non-Windows
  paths).

## The smoke gate (contract)

The Linux and macOS jobs run these checks against the built binary before
uploading it. The musl legs first assert the binary is statically linked
(`ldd` reports `not a dynamic executable` / `statically linked`); a musl
binary that silently linked the runner's glibc fails the gate before the
five checks.

1. `niu --version` — must print `Niubash <tag-version> ` and
   `rubash   git <pinned-revision>`. The substrings are pinned by
   `tests/rubash_revision_banner.rs::version_banner_lines_match_release_smoke_greps`.
2. `niu -c 'echo ok'` — must print exactly `ok` (engine execution).
3. `printf 'a\nb\n' | niu -c 'sort | head -1'` — must print exactly `a`
   (external commands + pipelines through the platform's native coreutils).
4. Offline plugin-stack check — with an isolated `HOME` and an empty
   `NIU_PLUGIN_SPEC`, `niu plugin sync --bootstrap` must exit 0 with zero
   output and touch no network.

5. Invocation-face checks: renamed `bash` and `sh` binaries must print GNU
   `--help` and `--version`, and bind default `$0` to the invoked face.
   The plain `niu` face must retain `$0 = niu`.

Any failure blocks upload. The macOS x86_64 leg runs all five through
Rosetta 2. Windows x64 checks the staged shell entry points and product
help. The x64 runner checks PE machine types for arm64. The optional
Android job checks ELF architecture and runs independently of publication.

What the gate does **not** cover: the interactive journey (prompt, readline,
TTY behavior). The ConPTY journey harness is Windows-specific; a Unix
interactive journey harness (expectrl family) is future work and must not be
faked — until it exists, interactive-mode claims on Unix stay out of the
release notes.

## Windows behavior (unchanged)

`build-windows` keeps its shape: package-release.ps1 + Inno Setup
installers, WinuxCmd bundling from a matched release, and `niubash-win-*`
latest-compatible aliases. Unix jobs deliberately do not add such aliases.

One stage was added between WinuxCmd staging and packaging
(niubash#189): **manifest-driven pre-install**. The workflow reads
`scripts/release/preinstall.json`, installs each named package into a
staged WinuxCmd root with `winuxcmd wpm install <pkg> --root <root>
--yes` (wpm ships inside winuxcmd.exe — the binary the download step
extracted is the package manager), materializes the manifest's command
shims as winuxcmd.exe hardlinks, and package-release.ps1 copies the
root's `usr\bin` shims plus the whole `opt\` payload tree into the
package (the .iss `recursesubdirs` copy carries them into the installer
for free). First entry: gawk 5.4.1 with an `awk` shim — bash-it plugins
and completions call plain `awk`, and wpm's gawk package registers only
`gawk`. The exclusions (compression tools, `goawk`, and `link` —
forbidden forever, MSVC collision) are recorded policy in the manifest
and pinned by `tests/preinstall_manifest.rs`. Installs are **fail-open**:
three attempts with backoff (the local proxy `http://127.0.0.1:7897` as
the final-attempt fallback, same convention as the perfbudget gate), and
a failure warns (`::warning` + step summary + release-notes caveat)
instead of blocking the release — currently that only bites the arm64
legs, whose wpm index has no artifact. Whatever DID install is
hard-verified in the staged package before upload (`--version` per shim
plus a plugin-shaped `awk '{print $1}'` pipeline through the packaged
niu.exe); a package that installed but does not run FAILS the job.

niubash#467 adds a byte-level contract to that awk check: the bundled
gawk payload is a text-mode mingw build whose CRT rewrote every `\n` as
`\r\n` on write (and folded `\r\n` into `\n` on read), while every
winuxcmd applet does binary stdio — `awk '{print}' > f` landed CRLF
files and `ORS="\r\n"` doubled the CR. The shipped fix is not a rebuilt
payload but the bundled WinuxCmd forwarder splicing `-v BINMODE=3`
ahead of the forwarded argv for `awk`/`gawk` (the build honors the `-v`
assignment — its only lever — and ignores the `BINMODE` environment
variable), which flips stdin/stdout/stderr and the program's own opens
to binary. Because a PowerShell native-command capture silently strips
`\r`, string equality could never see the regression — the verify step
instead lets the packaged `niu.exe` redirect the pipeline to a file and
asserts the raw bytes (`a\nb\n`, plus the `a\r\nb\r\n` pass-through an
explicit `ORS="\r\n"` must produce). A release whose bundled forwarder
lacks the adapter fails the x64 gate.

## Payload licenses & source

The Windows archives are not just `niu.exe`: they bundle third-party
payloads (gawk with its DLL closure, niugit, ripgrep, fd) and WinuxCmd.
License texts and per-component provenance ship in the archive under
`licenses\`, staged from `scripts/release/licenses/` — one directory per
component, each carrying the canonical license text (`LICENSE`) and a
`PROVENANCE.md` naming the upstream project, the exact version, the binary
origin, and the Corresponding Source pointer. Repo-root `NOTICE` is the
short attribution table; `scripts/gen-third-party-notices.mjs` inventories
niubash's own Rust crates from Cargo.lock.

- **niugit** — git-for-windows C source built with MSVC. The Corresponding
  Source recipe is explicit: the upstream tarball (sha256-pinned in niu-git's
  `scripts/build.py`) + `patches/0001-0006` + the build script, all in
  `unixwin/niu-git`.
- **gawk** — the wpm payload is a repackaged mirror of ezwinports
  (`gawk-5.4.1-w32-bin.zip`), pinned by SHA-256 in `preinstall.json`; the
  five DLLs in its import closure ship their own licenses under
  `licenses\dll-closure\`.
- **ripgrep / fd** — upstream release assets re-pinned by SHA-256; both are
  dual-licensed (`MIT OR Unlicense` / `MIT OR Apache-2.0`) and both option
  texts ship.
- **WinuxCmd** — original MIT C++ of the unixwin team, not a port of another
  codebase (previously asserted only in a planning note; the bundled
  `licenses\winuxcmd\LICENSE` is now the durable record).

## Checking the engine pin before release

Run this from the repository root to fetch and verify the pinned Rubash
checkout in a temporary directory. This checks the engine pin only.

```sh
python3 scripts/release/verify-rubash-pin.py --fetch
```

**Pushing a release tag or dispatching the release workflow can publish a real
release.** For a retry on an existing tag, supply `tag`, `winuxcmd_tag` and
`winuxcmd_sha256` as described in the [release runbook](release-runbook.md#ignition-sequence).
