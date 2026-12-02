# Vendored crossterm 0.29.0

Contents of the crates.io `crossterm` 0.29.0 package
(sha256 of the .crate file:
`d8b9f2e4c67f833b660cdb0a3523065869fb35570177239812ed4c905aeff87b`),
vendored for unixwin niubash#1154. Registry bookkeeping files were
dropped (`.cargo-checksum.json`, `.cargo_vcs_info.json`, `.cargo-ok`,
`.github/`, and the package-internal Cargo.lock, plus the two docs/*.png images); every remaining
file is byte-identical to the published crate except the one source
file below.

## Delta vs upstream

Only `src/event/source/unix/mio.rs` differs, in the `TTY_TOKEN` read
loop of `UnixInternalEventSource::try_read`:

- `Ok(0)` (EOF — the pty master closed) now returns
  `Err(ErrorKind::UnexpectedEof)` instead of falling through into an
  unbounded `read() == 0` spin at 100% CPU.
- A read error that is neither `WouldBlock` nor `Interrupted` (e.g.
  `EIO` on a revoked pty) now returns `Err(e)` instead of silently
  retrying in the same loop.

Remove this directory and the `[patch.crates-io]` entry in the
niubash root Cargo.toml once upstream crossterm ships an equivalent
fix.
