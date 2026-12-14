# `tifflzw`

A TIFF LZW decoder in Rust with no runtime dependencies. It decodes the LZW variant
TIFF uses (compression tag 5): MSB-first bit order, early-change code widths from 9
to 12 bits, and `CLEAR` (256) and `EOI` (257) codes. The decoder writes straight into
a buffer you provide and does not allocate. It returns an error on malformed or
truncated input and does not panic. Its output is checked byte for byte against
pinned libtiff.

Extracted from [cogzilla](https://github.com/moradology/cogzilla).

```rust
use tifflzw::LzwDecoder;

let mut dec = LzwDecoder::new();
let mut out = [0u8; 4];
// CLEAR (256), literal 0x41, EOI (257)
let stream = [0x80, 0x10, 0x60, 0x20];
let n = dec.decode_complete(&stream, &mut out).unwrap();
assert_eq!(&out[..n], b"A");
// Bytes past the decoded length are never modified.
assert_eq!(&out[n..], &[0, 0, 0]);

// `decode_prefix` stops once `out` is full; `decode_complete` rejects the overflow.
let mut one = [0u8; 1];
let stream = [0x80, 0x10, 0x48, 0x50, 0x10]; // CLEAR, 'A', 'B', EOI
assert_eq!(dec.decode_prefix(&stream, &mut one), Ok(1));
assert!(dec.decode_complete(&stream, &mut one).is_err());
```

## API

| Item | Description |
| --- | --- |
| `LzwDecoder` | Reusable decoder state: a 32 KiB dictionary table, held inline. `new()` / `Default`. |
| `LzwDecoder::decode_complete(src, out)` | Decodes a whole stream and returns the number of bytes written. Requires an `EOI` code: returns `Error::MissingEoi` if the input ends first, and `Error::OutputOverflow` if the data does not fit in `out`. |
| `LzwDecoder::decode_prefix(src, out)` | Decodes until `out` is full, an `EOI` code, or the end of the input, whichever comes first, and returns the number of bytes written. A missing `EOI` is not an error. |
| `Error` | `#[non_exhaustive]`: `InvalidStream(&'static str)`, `OutputOverflow { capacity, required }` or `MissingEoi`. Implements `Display` and `std::error::Error`. |

`out` can be at most `u32::MAX` bytes. Both methods leave `out[n..]` unmodified, where `n` is the
returned length, and on error they never write past the last decoded byte.

## Properties

| | |
| --- | --- |
| Dependencies | None (`proptest` is a dev-dependency only) |
| Cargo features | None |
| `std` | Required (`std::error::Error`, `std::fmt`) |
| `unsafe` | 17 sites in `src/lib.rs`, all inside the decode loop: two `unsafe fn`s (tail code reader, short-phrase store) and 15 `unsafe` blocks for unchecked table loads, unaligned 8-byte source and output reads, and output writes. |
| Targets | 64-bit and 32-bit targets, including `wasm32-unknown-unknown` (checked in CI). Bit positions are tracked as `u64`, so they do not overflow on 32-bit targets. |
| MSRV | Rust 1.88 |

## Testing

- Unit and property tests (`proptest`) cover truncated input, bad codes and buffer limits.
- Differential oracle: `oracle/run.sh` builds `oracle/generate.c` against the libtiff
  version pinned in `oracle/LIBTIFF_VERSION`, available through pkg-config. It
  regenerates three fixtures: an LZW tile that covers 9–12 bit codes and dictionary
  resets, a strip of repeated runs, and a short final strip. Both the compressed
  fixtures and the decoded bytes must match exactly. To replay the checked-in fixtures
  offline, run `cargo test --locked --test libtiff`.

## Release verification

Before tagging, run the [oracle workflow](https://github.com/moradology/tifflzw/actions/workflows/oracle.yml)
manually on the candidate revision. Then check that the **Verify release candidate**
job passed on that commit and on its `v*` tag before publishing. That job fails unless
the libtiff comparison passed, and it runs `cargo publish --dry-run`. It does not
publish.

## License

Licensed under either of MIT or Apache-2.0, at your option.
