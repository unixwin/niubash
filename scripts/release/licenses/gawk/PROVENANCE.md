# gawk -- provenance

- Component: GNU Awk (gawk) 5.4.2, wpm revision `unixwin1`.
- Version pin: `scripts/release/preinstall.json` (`gawk` 5.4.2-unixwin1),
  artifact SHA-256 `f20d333229da6c37ff8b58c619d59768af62e3eeef894d6e437c1304e89227f9`
  (windows-x64; no arm64 artifact exists -- the arm64 release leg ships
  without gawk by design, as with the previous pin).
- Binary origin: wpm package `gawk`, artifact
  `https://github.com/unixwin/wpm-artifacts/releases/download/gawk-5.4.2-unixwin1/gawk-5.4.2-unixwin1-win-x64.zip`
  (published through unixwin/wpm-artifacts).
- Build source: built by unixwin from the official GNU gawk 5.4.2 source
  distribution with the WinLibs MinGW-w64 toolchain (UCRT runtime, native
  x86_64). The gawk source itself is unmodified; the build-level additions
  are the UCRT builds of its bundled libraries (see Corresponding Source)
  and a merged Windows application manifest with `activeCodePage=UTF-8`
  embedded at link time. On Windows 10 1903+ that manifest makes argv,
  ENVIRON and file names reach gawk as UTF-8 regardless of the system ANSI
  code page, which is what fixes niubash#1307; on pre-1903 Windows the
  manifest entry is ignored.
- License: GPL-3.0-or-later -- text in `LICENSE` (GNU GPL v3).
- Corresponding Source: the official GNU gawk 5.4.2 source distribution
  (`https://ftp.gnu.org/gnu/gawk/`, the `gawk-5.4.2` archive). The payload
  also bundles DLLs built from the official source archives of GMP 6.3.0
  (`https://ftp.gnu.org/gnu/gmp/`, the `gmp-6.3.0` archive), MPFR 4.2.2
  (`https://ftp.gnu.org/gnu/mpfr/`, the `mpfr-4.2.2` archive), GNU
  Readline 8.3 (`https://ftp.gnu.org/gnu/readline/`, the `readline-8.3`
  archive) and ncurses 6.6 (`https://ftp.gnu.org/gnu/ncurses/`, the
  `ncurses-6.6` archive) -- see `../dll-closure/PROVENANCE.md` for the
  per-DLL mapping. Because the shipped binaries are built from those
  unmodified upstream sources, those archives are the Corresponding Source
  for the shipped bytes; the SHA-256 pin above is the byte-level guarantee
  this repo makes. The build recipe used to produce the shipped bytes,
  `build-gawk-ucrt.sh` (which also generates the merged manifest source
  inline), is published as an additional asset of the same wpm-artifacts
  release:
  `https://github.com/unixwin/wpm-artifacts/releases/tag/gawk-5.4.2-unixwin1`.
- Note (niubash#467): the payload keeps its shipped text-mode-build bytes;
  the LF behavior contract lives in the bundled WinuxCmd forwarder
  (`-v BINMODE=3` argv splice), not in this payload.
