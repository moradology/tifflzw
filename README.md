# `tifflzw`

A TIFF LZW decoder in Rust with no runtime dependencies. It decodes the LZW variant
TIFF uses (compression tag 5): MSB-first bit order, early-change code widths from 9
to 12 bits, and `CLEAR` (256) and `EOI` (257) codes. The decoder writes straight into
a buffer you provide and does not allocate. Strict decoding rejects malformed codes and
missing EOI. Its output is checked byte for byte against
pinned libtiff.

## Example

Reuse the same decoder for a full strip and a prefix that ends partway through
a dictionary string.

```rust
use tifflzw::{Error, LzwDecoder};

// CLEAR, 'A', code 258 ("AA"), code 259 ("AAA"), EOI
let strip = [0x80, 0x10, 0x60, 0x50, 0x38, 0x08];
let mut decoder = LzwDecoder::new();
let mut out = [0xEE; 8];
let n = decoder.decode(&strip, &mut out)?;
assert_eq!(&out[..n], b"AAAAAA");
assert_eq!(&out[n..], &[0xEE; 2]);

let mut prefix = [0; 4];
let n = decoder.decode_prefix(&strip, &mut prefix)?;
assert_eq!(&prefix[..n], b"AAAA");
# Ok::<(), Error>(())
```

## Why tifflzw

- **Zero heap allocations.** The 32 KiB dictionary lives inside `LzwDecoder`, and output goes
  straight into your buffer.
- **Fast.** The dictionary fits in L1 cache, and short strings are emitted with a single
  8-byte store. It is designed for higher throughput than general-purpose LZW crates such as
  [`weezl`](https://crates.io/crates/weezl) on TIFF data (no benchmark numbers are published here yet).

Extracted from [cogzilla](https://github.com/moradology/cogzilla).

## API

| Item | Description |
| --- | --- |
| `LzwDecoder` | Reusable decoder state: a 32 KiB dictionary table, held inline. `new()` / `Default`. |
| `tifflzw::decode(src, out)` | One-shot strict decode using a temporary decoder. |
| `LzwDecoder::decode(src, out)` | Decodes a whole stream and returns the number of bytes written. Requires an `EOI` code: returns `Error::MissingEoi` if the input ends first, and `Error::OutputOverflow` if the data does not fit in `out`. |
| `LzwDecoder::decode_prefix(src, out)` | Decodes until `out` is full, an `EOI` code, or the end of the input, whichever comes first, and returns the number of bytes written. A missing `EOI` is not an error. |
| `LzwDecoder::decode_complete_tolerant(src, out)` | Checks the entire stream for malformed codes and overflow in one pass. Returns the written length even if EOI is missing. |
| `StreamingDecoder` | Resumable decoder for fragmented input and reusable output windows. |
| `Error` | A non-exhaustive enum implementing `Copy`, `Display` and `core::error::Error`. |

`decode_complete` and `decode_strict` are aliases for `LzwDecoder::decode`.
Whole-block methods can return `Ok(n)` with `n < out.len()`. Check `n` if you expect
a particular decoded size. Even with 8-byte stores, the decoder preserves
`out[n..]` and never zeroes the tail. Output buffers larger than `u32::MAX` bytes
return `Error::OutputTooLarge`. Input lengths whose bit count
exceeds `u64::MAX` return `Error::InputTooLarge`.

## Streaming into reusable rows

Pass only the unconsumed input to the next call. Once a row fills, you can
reverse its predictor or recycle it immediately. The decoder keeps its own
dictionary and pending phrase in about 20 KiB of inline storage.

```rust
use tifflzw::{EoiPolicy, Error, Status, StreamingDecoder};

let mut src = &[0x80, 0x10, 0x60, 0x50, 0x38, 0x08][..];
let mut decoder = StreamingDecoder::new();
let mut row = [0; 2];
for _ in 0..3 {
    let p = decoder.push(src, &mut row)?;
    src = &src[p.consumed..];
    assert_eq!(p.written, row.len());
    assert_eq!(&row, b"AA");
    row.fill(0);
}
// Check for extra output after the last expected row.
let p = decoder.push(src, &mut [])?;
assert_eq!(p.status, Status::EndOfStream);
decoder.finish(EoiPolicy::Strict)?;
# Ok::<(), Error>(())
```

With fragmented input, `NeedInput` means to keep filling the current row
with the next input chunk. At input exhaustion call `finish` after draining
any pending output. `NeedOutput` on an empty output slice indicates excess
data. Both policies reject pending output. `EoiPolicy::Tolerant` accepts
a missing EOI and any partial final code, so verify the decoded length.
Use `reset()` before the next strip or tile.

## TIFF 6.0 compatibility

For compatibility with libtiff, even strict decoding accepts two departures
from TIFF 6.0 encoding rules:

- A stream may start with a literal byte instead of an initial `CLEAR` (256).
- If the encoder continues past code 4094, the decoder fills entry 4095.
  The full 4096-entry dictionary then stays frozen until the next `CLEAR`.
  Existing codes, including 4095, remain valid at 12 bits.

## Properties

| | |
| --- | --- |
| Dependencies | None (`proptest` is a dev-dependency only) |
| Cargo features | None |
| `std` | The crate is `#![no_std]`. |
| `unsafe` | 17 sites in `src/lib.rs`, all in the whole-block decoder: two `unsafe fn`s (tail code reader, short-phrase store) and 15 `unsafe` blocks for unchecked table loads, unaligned 8-byte source and output reads, and output writes. |
| Targets | 64-bit and 32-bit targets, including `wasm32-unknown-unknown` (checked in CI). Bit positions are tracked as `u64`, so they do not overflow on 32-bit targets. |
| MSRV | Rust 1.88 |

## Verification

### Lean 4 proves

The [Lean 4 proofs](proofs/lean/) cover handwritten models of selected
whole-block decoder operations. They establish tail preservation and lookahead
updates for one-to-six-byte stores, four 12-bit slices of a 64-bit input word,
and space for four short stores given 40 free bytes.

For modeled histories of completed phrases, the proofs bound dictionary growth
and phrase lengths. They show that the previous phrase ends at the current
output position, so even a full KwKwK copy reads only earlier output.

The models are not mechanically extracted from Rust. They do not verify
pointer operations, packed entries, or end-to-end decoding.

### Kani proves

The [Kani harnesses](src/kani_proofs.rs) check the Rust implementation directly.

- For 1–6 bytes at offsets 0–8 in a 24-byte buffer, `store_short` writes only
  the requested low bytes and updates lookahead to the next eight bytes.
- For inputs up to 10 bytes, every valid bit position and widths 9–12,
  `read_code_slow` stays in bounds and returns a code of the requested width
  exactly when enough bits remain.
- Extending lengths 1–4095 preserves the first byte, increments the length
  and stores the exact 32-bit offset for phrases longer than six bytes.
- For every 5-byte input and initial 24-byte output, a successful strict
  decode returns an in-bounds length and preserves every byte after it.
  This covers at most four 9-bit codes.
- Starting from the dictionary and output after runs of 1–16 A bytes, the
  fast loop builds a 17-byte KwKwK phrase and reuses it as a normal entry.
  Each copy is also checked with only 16 bytes of output remaining.

Run `cargo kani --output-format terse -j 1` with Kani 0.68.0.

## Testing

- Unit and property tests (`proptest`) cover truncated input, bad codes and buffer limits.
- The `decoder_sequence` fuzz target compares a reused decoder with fresh decoders and
  a scalar reference across independent strips. It checks full and prefix results,
  including bytes left untouched after errors. With nightly and `cargo-fuzz` installed,
  run `cargo +nightly fuzz run decoder_sequence -- -max_total_time=15`.
- Differential oracle: `oracle/run.sh` builds `oracle/generate.c` against the libtiff
  version pinned in `oracle/LIBTIFF_VERSION`, available through pkg-config. It
  regenerates three fixtures: an LZW tile that covers 9–12 bit codes and dictionary
  resets, a strip of repeated runs, and a short final strip. Both the compressed
  fixtures and the decoded bytes must match exactly. To replay the checked-in fixtures
  offline, run `cargo test --test libtiff`.

## License

Licensed under either of MIT or Apache-2.0, at your option.
