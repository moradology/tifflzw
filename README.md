# `tifflzw`

A TIFF LZW decoder in Rust with no runtime dependencies. It decodes the LZW variant
TIFF uses (compression tag 5): MSB-first bit order, early-change code widths from 9
to 12 bits, and `CLEAR` (256) and `EOI` (257) codes. The decoder writes straight into
a buffer you provide and does not allocate. It returns an error on malformed or
truncated input and does not panic. Its output is checked byte for byte against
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
| `Error` | A non-exhaustive enum implementing `Copy`, `Display` and `core::error::Error`. |

`decode_complete` and `decode_strict` are aliases for `LzwDecoder::decode`.
All entry points can return `Ok(n)` with `n < out.len()`. Check `n` if you expect
a particular decoded size. Even with 8-byte stores, the decoder preserves
`out[n..]` and never zeroes the tail. Output buffers larger than `u32::MAX` bytes
return `Error::OutputTooLarge`. Input lengths whose bit count
exceeds `u64::MAX` return `Error::InputTooLarge`.

## Properties

| | |
| --- | --- |
| Dependencies | None (`proptest` is a dev-dependency only) |
| Cargo features | None |
| `std` | The crate is `#![no_std]`. |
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

## License

Licensed under either of MIT or Apache-2.0, at your option.
