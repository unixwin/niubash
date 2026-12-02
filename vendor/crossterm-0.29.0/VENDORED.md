# Vendored crossterm 0.29.0

Contents of the crates.io `crossterm` 0.29.0 package
(sha256 of the .crate file:
`d8b9f2e4c67f833b660cdb0a3523065869fb35570177239812ed4c905aeff87b`),
vendored for unixwin niubash#1154. Registry bookkeeping files were
dropped (`.cargo-checksum.json`, `.cargo_vcs_info.json`, `.cargo-ok`,
`.github/`, and the package-internal Cargo.lock, plus the two docs/*.png images); every remaining
file is byte-identical to the published crate except for the deltas
below.

## Deltas vs upstream

### Delta 1 — `src/event/source/unix/mio.rs` (niubash#1154 fix)

In the `TTY_TOKEN` read loop of `UnixInternalEventSource::try_read`:

- `Ok(0)` (EOF — the pty master closed) now returns
  `Err(ErrorKind::UnexpectedEof)` instead of falling through into an
  unbounded `read() == 0` spin at 100% CPU.
- A read error that is neither `WouldBlock` nor `Interrupted` (e.g.
  `EIO` on a revoked pty) now returns `Err(e)` instead of silently
  retrying in the same loop.

### Delta 2 — `src/terminal/sys/unix.rs` (lint: `unused_parens`)

Removed redundant parentheses around the closure body in both
`window_size()` variants — line 70 (`#[cfg(feature = "libc")]`:
`FileDesc::new(file.into_raw_fd(), true)`) and line 87
(`#[cfg(not(feature = "libc"))]`: `FileDesc::Owned(file.into())`).
A registry dependency gets its lints capped by cargo, but a
`[patch.crates-io]` path copy is linted as first-party code, and the
niubash workspace builds with `-D warnings`, so this upstream lint
broke the build. Pure syntax change; no behavior difference.

Remove this directory and the `[patch.crates-io]` entry in the
niubash root Cargo.toml once upstream crossterm ships an equivalent
fix for delta 1.
