# WinuxCmd -- provenance

- Component: WinuxCmd v1.2.4 -- the C++ toolchain providing the
  GNU-compatible external command applets (`sed`, `cp`, `grep`, `awk`
  forwarder, ...). Bundled into every Windows release per
  `scripts/release/winuxcmd-pin.json`
  (SHA-256 `9d2f48416418a8115b39d85189aa29199dbf68678e2050ff924ca55617c5d653`
  windows-x64, `8be4dd17ad84f5457a2374bb9e492d568e7bb7ff4a185f9dbdcda0f52db64583`
  windows-arm64, over the `WinuxCmd-*-win-<arch>.zip` release assets).
- Status: original MIT C++ software of the unixwin team -- not a port or
  redistribution of another codebase. The bundled `LICENSE` is copied
  verbatim from the WinuxCmd repository (`LICENSE` at
  `https://github.com/unixwin/WinuxCmd`, Copyright (c) 2026
  [caomengxuan666]). Before this directory existed, the only in-repo
  assertion of WinuxCmd's MIT/original status was a planning note; the
  license text here is the durable record.
- Binary origin: the WinuxCmd GitHub release matching the pin tag --
  `https://github.com/unixwin/WinuxCmd/releases/tag/v1.2.4`, downloaded
  and verified by the release workflow (sha256 per winuxcmd-pin.json).
- Corresponding Source: the WinuxCmd repository itself at the pinned tag
  (public GitHub repository; MIT does not impose a source-delivery
  obligation beyond retaining the copyright and license notice, which this
  file and the bundled `LICENSE` provide).
