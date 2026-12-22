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

A separate provenance bit marks a literal Unix BS byte (`0x08`); the parsed key code and modifiers remain Ctrl+H. The editor treats this ambiguous legacy event as Backspace, while an explicitly reported Ctrl+H (CSI-u/Windows) can open Replace. Embedded PTYs keep their input semantics. On Unix/mio, the remaining readiness tokens are retained when a single poll yields both a resize and terminal input, so a first key does not wait for the next key. Re-run the decoder/terminal/editor shortcut tests when updating the vendored dependency.


Ratatui Crossterm backend 0.1.2 (MIT, original crate source, checksum
567584a3b0e6a8203c23de40b4861497266725eb5363dbfd18a1edd603cca9f0):
https://github.com/ratatui/ratatui/tree/main/ratatui-crossterm

The Forge patch extracts the original draw encoder into one function and
wraps it in a scoped 64 KiB BufWriter on non-Windows targets. The successful
draw drains pending bytes without an additional underlying flush; errors
discard the pending batch rather than retrying it on drop. All cursor,
clear, flush, and Windows native console operations retain their original
behavior. The pinned source includes its original MIT license and manifests.
When updating, review the upstream draw encoder and rerun the terminal_output
integration tests plus the PTY byte-equivalence benchmark. Remove the patch
if the upstream backend or toolkit provides equivalent batching.


The vt100 grid cancels pending wrap on explicit cursor up and down (CUU
and CUD). After a full row, the next print starts in the last physical
column of the target row. Keep the vertical motion regression in
forge-runtime's checkpoint tests when updating the parser.

The vt100 parser also has a printable-ASCII fast path in screen.rs and
cell.rs. It bypasses Unicode width lookup for U+0020..U+007E and writes
within a single drawing row. The original general path still handles all
other codepoints. On changes to upstream text processing, keep the ASCII
path consistent with wrap, last-character, row-stamp, and wide-cell repair
semantics. The Cell layout and serialized checkpoint format are unchanged.
Run forge-runtime's checkpoint integration tests and compare the old/new
benchmark-vt-parse snapshot streams before updating this patch.


The vt100 scrollback additionally shares adjacent immutable history rows
when their complete trimmed cell storage and wrapped flag are identical.
This includes the unused UTF-8 bytes in each Cell (not just display
equality), preserving the existing serialized checkpoint bytes. The
newly scrolled live row is reset in place when its history storage can
be shared. History length and eviction callbacks still count every
logical row. Growing or pulling shared rows uses the existing copy-on-write
path. This is snapshot-feature-only, with no global interning table.
See forge-runtime's checkpoint tests and the unique/repeated parser
benchmarks. Reevaluate the CPU cost before broadening this optimization.
