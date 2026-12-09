# Pinned terminal checkpoint extensions

Existing dependencies, copied from the crates.io releases already locked by Forge:
- vt100 0.18.1 (MIT): https://github.com/doy/vt100-rust
- vte 0.15.0 (MIT OR Apache-2.0): https://github.com/alacritty/vte

Original licenses and manifests are retained. The only intended functional
extension is optional serialization of the complete emulator and decoder
state, including both grids and pending escape sequences. Snapshot format is
private, versioned, and not a stable cross-release storage format. It is not
a parser for untrusted network input. No shpool, zmx, Rex, or tmux code is used.

A second, read-only extension in vt100: every `Row` carries a content stamp
(`Screen::visible_rows` / `VisibleRow::stamp`) that is reset by each `&mut`
row method, assigned lazily from a process-wide counter and excluded from
serialization, so the snapshot format is unchanged. Forge's render snapshot
uses it to copy only changed rows. Any new row mutator must call `touch()`.

When updating either crate, review upstream state structs, reapply the small
snapshot patch, increment the format/protocol version for incompatible changes,
and run the split-at-every-byte equivalence tests in forge-runtime.

Crossterm 0.29.0 (MIT, original crate archive) has one additional input event for outer OSC 5522 packets and an 8 KiB per-packet quarantine bound. Ordinary keyboard, mouse and bracketed paste events retain their existing paths. Forge's outer-input recovery handles a fragmented initial Escape/Alt+] using the existing short framing deadline. This is a read-side protocol extension, not a second terminal reader.
