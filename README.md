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
let n = dec.decode(&stream, &mut out).unwrap();
assert_eq!(&out[..n], b"A");
```

## API

| Item | Description |
| --- | --- |
| `LzwDecoder` | Reusable decoder state: a 32 KiB dictionary table, held inline. `new()` / `Default`. |
| `LzwDecoder::decode(src, out)` | Decodes into `out` and returns the number of bytes written. Stops when `out` is full. |
| `LzwDecoder::decode_into(src, out, allow_prefix)` | Same as `decode`, but with `allow_prefix = false` it returns `Error::OutputOverflow` when the stream produces more data than `out` can hold. |
| `Error` | `InvalidStream(&'static str)` or `OutputOverflow { capacity, required }`. Implements `Display` and `std::error::Error`. |

`out` can be at most `u32::MAX` bytes.

## Properties

| | |
| --- | --- |
| Dependencies | None (`proptest` is a dev-dependency only) |
| Cargo features | None |
| `std` | Required (`std::error::Error`, `std::fmt`) |
| `unsafe` | 14 sites in `src/lib.rs`, all inside the decode loop: one `unsafe fn` (tail code reader) and 13 `unsafe` blocks for unchecked table loads, unaligned 8-byte source reads and `copy_nonoverlapping` output writes. |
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
