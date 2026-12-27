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

### Delta 3 — `src/event/sys/windows/parse.rs` (niubash#1129 fix)

In `parse_key_event_record`, the `u_char` C0 arm (`0x00..=0x1f`) no
longer sends every record through `get_char_for_key`
(`ToUnicodeEx` under the foreground window's keyboard layout):

- A Ctrl+letter chord whose control unit matches its letter virtual
  key (`VK 'A'..'Z'`, unit `vk - 0x40` — the pair the console host
  itself derives) decodes by that key identity (`control_chord_letter`):
  Ctrl+D is `Char('d') + CONTROL` under every layout, not Ctrl+'в' under
  a Cyrillic one. Case still follows Shift/CapsLock; on Latin layouts
  the result is identical to upstream's.
- A record with NO virtual key (`wVirtualKeyCode == 0` — the console
  host's `ENABLE_VIRTUAL_TERMINAL_INPUT` re-encoding, and plain
  `WriteConsoleInputW` injectors) decodes its unit with the byte table
  the Unix parser applies to terminal bytes (`vk_less_byte_key`):
  ESC/CR/TAB as their keys, `0x01..=0x1A` as Ctrl+letter, `0x1C..=0x1F`
  as Ctrl+`4`..`7`. Upstream dropped these records, so once a child
  left the console in VT input mode Ctrl+D (and every control chord)
  vanished at the prompt — and under ConPTY, which re-encodes Enter
  too, a typed line was displayed but never submitted. A
  virtual-key-less NUL keeps the drop.
- A virtual-key-less DEL (`0x7F`, the VT encoding of Backspace) decodes
  as Backspace instead of inserting a literal DEL character.

Records carrying any other virtual key take upstream's path unchanged.

Remove this directory and the `[patch.crates-io]` entry in the
niubash root Cargo.toml once upstream crossterm ships equivalent
fixes for deltas 1 and 3.
