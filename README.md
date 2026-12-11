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
