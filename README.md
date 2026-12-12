# `tifflzw`

Fast, zero-dependency, hostile-input-hardened TIFF LZW decoder (MSB-first, early-change 9–12 bit codes) in pure Rust.

```rust
use tifflzw::LzwDecoder;

let mut dec = LzwDecoder::new();
let mut out = [0u8; 4];
// CLEAR (256), literal 0x41, EOI (257)
let stream = [0x80, 0x10, 0x60, 0x20];
let n = dec.decode(&stream, &mut out).unwrap();
assert_eq!(&out[..n], b"A");
```

Requires Rust 1.88 or later. Licensed under MIT or Apache-2.0 at your option.

## Release verification

Run the [oracle workflow](https://github.com/moradology/tifflzw/actions/workflows/oracle.yml)
manually on the candidate revision before tagging. Require a successful
**Verify release candidate** job on that same commit and its `v*` tag before
publishing. The job requires the independent comparison to pass and runs
`cargo publish --dry-run`. It does not publish.

Keep reference versions pinned and inputs reproducible. When updating a
reference, review fixture differences and document any tolerance or intentional
deviation alongside the comparison.

Run `oracle/run.sh` with the libtiff version in `oracle/LIBTIFF_VERSION` available through pkg-config. It regenerates an LZW tile spanning 9–12 bit codes and dictionary resets, a repeated-run strip and a short final strip. Compressed fixtures and decoded bytes must match exactly. Replay offline with `cargo test --locked --test libtiff`.
