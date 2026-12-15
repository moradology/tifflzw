# TIFF LZW proofs

With elan installed, run these commands from this directory. The toolchain
file selects Lean 4.36.0. No third-party Lean packages are required.

```sh
lake build
lake env lean check_axioms.lean
```

The audit checks every declaration in `TifflzwProofs.Lzw`, including
definitions, opaque constants and generated helpers. It rejects custom
axioms and requires exactly 15 named theorems in the module namespace.
Only `propext`, `Classical.choice`, and `Quot.sound` may occur as axiom dependencies.

## Scope

- Given the original two output words, a one-to-six-byte store writes exactly
  the requested low bytes, preserves the tail, and forms the next lookahead.
- For offsets 0 through 7 in a big-endian word, each batch result matches its
  12 input bits and is below 4096. With 40 bytes free, four short writes
  leave at least 16 bytes free even after the fourth.
- The initial state and CLEAR have no previous code. CLEAR preserves the
  output position. The first data code must be a literal. Normal codes
  reference active entries, and KwKwK uses the next free slot. Widths grow
  at 511, 1023 and 2047. Insertions stop at 4096.
- For completed phrases, induction proves that the previous code is active
  and its phrase ends exactly at the current output position. Normal insertion
  uses the previous start for long entries. KwKwK records the new start for
  long entries. Both normal long copies and KwKwK copies read ranges ending
  at or before the destination, including when truncated. On the long-copy path
  the KwKwK suffix is a separate write (the short fast path emits the packed
  phrase together).

These handwritten models are not mechanically extracted from Rust. Entries
represent lengths and offsets only. The proofs do not verify packed entries,
payload bytes, pointer validity, Rust execution, the streaming decoder, or
end-to-end decoding.
