# dll-closure -- provenance (DLLs shipped inside the gawk payload)

These five DLLs land in `<root>\opt\gawk\` alongside `gawk.exe` because the
pinned gawk payload's import closure requires them (`files` list of the wpm
`gawk` package entry in `scripts/release/preinstall.json`). The closure for
this revision was determined from the built binaries' actual import tables,
transitive imports included: `libwinpthread-1.dll` is imported by both
`libmpfr-6.dll` and `libncursesw6.dll` and ships for exactly that reason --
revision 5.4.1-unixwin1 once dropped transitively-imported DLLs and gawk
died with 0xC0000135 on clean machines (wpm-artifacts#2), so this time the
closure was read off the import tables in full, transitive dependencies
included, instead of trusting a direct-import reading. All five ship as the
exact bytes inside the pinned gawk zip (SHA-256
`f20d333229da6c37ff8b58c619d59768af62e3eeef894d6e437c1304e89227f9`, built by
unixwin and published via unixwin/wpm-artifacts -- see
`../gawk/PROVENANCE.md`).

| DLL | Project | License | Text |
| --- | --- | --- | --- |
| `libgmp-10.dll` | GMP 6.3.0 (GNU Multiple Precision Arithmetic Library) | dual: LGPL-3.0 / GPL-2.0 (GMP's standard dual license) | `LICENSE-LGPL-3.0.txt`, `LICENSE-GPL-2.0.txt` |
| `libmpfr-6.dll` | MPFR 4.2.2 (GNU MPFR) | LGPL-3.0 | `LICENSE-LGPL-3.0.txt` |
| `libreadline8.dll` | GNU Readline 8.3 | GPL-3.0-or-later | `LICENSE-GPL-3.0.txt` |
| `libncursesw6.dll` | ncurses 6.6 (wide-character build; replaces the previous pin's non-wide `libncurses6.dll`) | MIT-style (ncurses COPYRIGHT NOTICE) | `LICENSE-NCURSES.txt` |
| `libwinpthread-1.dll` | MinGW-w64 winpthreads (transitive dependency of `libmpfr-6.dll` and `libncursesw6.dll`) | MIT-style, with BSD-3-Clause parts derived from the Lockless Inc. Posix Threads library | `LICENSE-WINPTHREADS.txt` |

Upstream project homes:

- GMP: `https://gmplib.org/`
- GNU MPFR: `https://www.mpfr.org/`
- GNU Readline: `https://tiswww.case.edu/php/chet/readline/rltop.html`
- ncurses: `https://invisible-island.net/ncurses/` (the notice in
  `LICENSE-NCURSES.txt` is the license statement published by the ncurses
  maintainer at `https://invisible-island.net/ncurses/ncurses-license.html`)
- MinGW-w64: `https://www.mingw-w64.org/`

Corresponding Source for each DLL is the upstream project's own official
source archive for the version in the table above (the GMP, MPFR, Readline
and ncurses archives are published under `https://ftp.gnu.org/gnu/`; the
winpthreads source ships inside the MinGW-w64 source tree). The DLLs were
compiled from those unmodified sources with the same WinLibs
MinGW-w64/UCRT toolchain as gawk itself. The ncurses license requires that
its COPYRIGHT NOTICE accompany any distribution and its documentation --
that is what this directory and the shipped `licenses\dll-closure\` copy do.
