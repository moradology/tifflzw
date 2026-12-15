# TIFF LZW proofs

With elan installed, run these commands from this directory. The toolchain
file selects Lean 4.36.0. No third-party Lean packages are required.

```sh
lake build
lake env lean check_axioms.lean
```

The audit checks every declaration in `TifflzwProofs.Lzw`, including helpers,
and reports the named theorem count. Only `propext`, `Classical.choice`, and
`Quot.sound` may occur as axiom dependencies.

## Scope

- Given the original two output words, a one-to-six-byte store writes exactly
  the requested low bytes, preserves the tail, and forms the next lookahead.
- For offsets 0 through 7 in a big-endian word, each batch result matches its
  12 input bits and is below 4096. With 40 bytes free, four short writes
  leave at least 16 bytes free even after the fourth.
- Each dictionary history starts with a literal after reset. It tracks TIFF
  width changes at 511, 1023 and 2047, then stops inserting at 4096.
  Entries model the length and offset fields, ignoring inline payloads.
  Given a completed previous phrase, normal insertion points back to its
  start. KwKwK copies from that phrase and records the new phrase's start.
  The source ends at or before the destination for full and partial copies.

These are hand-written models of the whole-block decoder in `src/lib.rs`.
They do not verify Rust execution, pointer validity, field packing, the
streaming decoder, or end-to-end decoding.
