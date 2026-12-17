use super::*;
use std::{string::ToString, vec, vec::Vec};

/// Encode a sequence of MSB-first TIFF LZW codes at variable bit widths (9..=12).
fn pack_lzw_codes(codes: &[(u16, u8)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut acc: u64 = 0;
    let mut bits: u32 = 0;
    for &(code, width) in codes {
        acc = (acc << width) | (code as u64);
        bits += width as u32;
        while bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xFF) as u8);
        }
    }
    if bits > 0 {
        out.push(((acc << (8 - bits)) & 0xFF) as u8);
    }
    // Pad with 16 trailing bytes so `(bit_pos >> 3) + 8 <= src_len` holds in the 12-bit batch loop.
    out.extend_from_slice(&[0u8; 16]);
    out
}

#[test]
fn const_decoder_and_clone_decode_identically() {
    #[allow(clippy::large_const_arrays)]
    const DECODER: LzwDecoder = LzwDecoder::new();
    let mut decoder = DECODER;
    let mut cloned = decoder.clone();
    let stream = pack_lzw_codes(&[
        (CLEAR_CODE, 9),
        (65, 9),
        (66, 9),
        (FIRST_CODE, 9),
        (EOI_CODE, 9),
    ]);
    for dec in [&mut decoder, &mut cloned] {
        let mut out = [0; 4];
        assert_eq!(dec.decode(&stream, &mut out), Ok(4));
        assert_eq!(&out, b"ABAB");
    }
}

#[test]
fn accepts_initial_literal_without_clear() {
    let mut decoder = LzwDecoder::new();
    let mut one = [0; 1];
    assert_eq!(
        decoder.decode(&unpadded_9bit(&[65, EOI_CODE]), &mut one),
        Ok(1)
    );
    assert_eq!(&one, b"A");

    // Enough input and output for the fast loop to define and reuse code 258.
    let stream = unpadded_9bit(&[65, 66, FIRST_CODE, 67, 68, 69, 70, 71, 72, EOI_CODE]);
    let mut out = [0; 32];
    assert_eq!(decoder.decode(&stream, &mut out), Ok(10));
    assert_eq!(&out[..10], b"ABABCDEFGH");
}

#[test]
fn full_output_allows_control_codes_and_counts_a_dictionary_phrase() {
    let stream = |codes: &[u16]| pack_lzw_codes(&codes.iter().map(|&c| (c, 9)).collect::<Vec<_>>());
    let mut dec = LzwDecoder::new();
    let mut out = [0; 1];
    assert_eq!(
        dec.decode_complete(&stream(&[65, CLEAR_CODE, EOI_CODE]), &mut out)
            .unwrap(),
        1
    );
    assert!(matches!(
        dec.decode_complete(&stream(&[65, FIRST_CODE, EOI_CODE]), &mut out),
        Err(Error::OutputOverflow {
            capacity: 1,
            required: 3
        })
    ));
}

#[test]
fn packed_literal_store_has_stream_byte_order() {
    let codes: Vec<_> = [CLEAR_CODE]
        .into_iter()
        .chain(65..=80)
        .chain([EOI_CODE])
        .map(|code| (code, 9))
        .collect();
    let mut dst = [0; 16];
    assert_eq!(
        LzwDecoder::new()
            .decode_prefix(&pack_lzw_codes(&codes), &mut dst)
            .unwrap(),
        16
    );
    assert_eq!(&dst, b"ABCDEFGHIJKLMNOP");
}

/// Independent, safe, code-at-a-time TIFF LZW reference decoder with no output limit.
///
/// Returns decoded bytes, cumulative output offsets, and (next_code, width) at EOI.
/// The offsets let the exact `OutputOverflow { required }` be derived for any capacity.
fn reference_lzw_decode_with_code_ends(src: &[u8]) -> (Vec<u8>, Vec<usize>, (usize, usize)) {
    let mut dict: Vec<Vec<u8>> = (0..=255u8).map(|b| vec![b]).collect();
    dict.push(Vec::new());
    dict.push(Vec::new());
    let (mut out, mut ends) = (Vec::new(), Vec::new());
    let (mut bit_pos, mut code_bits) = (0usize, 9usize);
    let mut prev: Option<Vec<u8>> = None;
    while bit_pos + code_bits <= src.len() * 8 {
        let mut code = 0usize;
        for _ in 0..code_bits {
            code = (code << 1) | ((src[bit_pos >> 3] >> (7 - (bit_pos & 7))) & 1) as usize;
            bit_pos += 1;
        }
        match code {
            257 => return (out, ends, (dict.len(), code_bits)),
            256 => {
                dict.truncate(258);
                code_bits = 9;
                prev = None;
                continue;
            }
            _ => {}
        }
        let entry = match &prev {
            None => dict[code].clone(),
            Some(p) => {
                let s = if code < dict.len() {
                    dict[code].clone()
                } else {
                    assert_eq!(code, dict.len(), "reference: out-of-range code");
                    let mut s = p.clone();
                    s.push(p[0]);
                    s
                };
                if dict.len() < MAX_TABLE {
                    let mut n = p.clone();
                    n.push(s[0]);
                    dict.push(n);
                }
                s
            }
        };
        out.extend_from_slice(&entry);
        ends.push(out.len());
        prev = Some(entry);
        if dict.len() == (1 << code_bits) - 1 && code_bits < 12 {
            code_bits += 1;
        }
    }
    panic!("reference stream ended without EOI")
}

#[derive(Clone)]
/// Builds TIFF LZW code sequences while tracking the decoder's dictionary size and width.
struct CodeBuilder {
    codes: Vec<(u16, u8)>,
    next_code: u16,
    width: u8,
    have_prev: bool,
}

impl CodeBuilder {
    fn new() -> Self {
        Self {
            codes: vec![(CLEAR_CODE, 9)],
            next_code: FIRST_CODE,
            width: 9,
            have_prev: false,
        }
    }
    fn push(&mut self, code: u16) {
        assert!(code <= self.next_code);
        self.codes.push((code, self.width));
        if self.have_prev && (self.next_code as usize) < MAX_TABLE {
            self.next_code += 1;
        }
        self.have_prev = true;
        if self.next_code == (1 << self.width) - 1 && self.width < 12 {
            self.width += 1;
        }
    }
    fn finish(mut self) -> Vec<u8> {
        self.codes.push((EOI_CODE, self.width));
        pack_lzw_codes(&self.codes)
    }
}

#[test]
fn long_kwkwk_copy_at_output_limit() {
    // Each next-code reference copies the preceding run and appends one byte.
    let mut builder = CodeBuilder::new();
    builder.push(b'A' as u16);
    for _ in 2..=17 {
        builder.push(builder.next_code);
    }
    let stream = builder.finish();
    let prefix_len = (1..=16).sum::<usize>();
    let required = prefix_len + 17;
    // The last phrase takes the tail loop at 15 bytes and the fast loop at 16.
    for remaining in [15, 16, 17] {
        let capacity = prefix_len + remaining;
        let mut out = vec![0xcc; capacity];
        let expected = if capacity < required {
            Err(Error::OutputOverflow { capacity, required })
        } else {
            Ok(required)
        };
        assert_eq!(decode(&stream, &mut out), expected);
        assert!(out.iter().all(|&b| b == b'A'));
    }
}

#[test]
fn lzw_12bit_batch_at_end_of_input() {
    let mut builder = CodeBuilder::new();
    while builder.width < 12 {
        builder.push(b'A' as u16);
    }
    let prefix_len = builder.codes.len() - 1; // Exclude CLEAR.
    let bits: usize = builder.codes.iter().map(|&(_, w)| usize::from(w)).sum();
    assert_eq!(bits % 8, 7);
    for byte in *b"BCDE" {
        builder.push(u16::from(byte));
    }
    let stream = builder.finish();

    // With exactly eight bytes left the batch load reaches the allocation end.
    // Seven forces the tail loop, and six cuts through the fourth code.
    let mut dec = LzwDecoder::new();
    for (remaining, written) in [(6, 3), (7, 4), (8, 4), (9, 4)] {
        let src = stream[..bits / 8 + remaining].to_vec().into_boxed_slice();
        let mut out = vec![0xcc; prefix_len + 40];
        let expected = if remaining == 9 {
            Ok(prefix_len + written)
        } else {
            Err(Error::MissingEoi)
        };
        assert_eq!(dec.decode(&src, &mut out), expected);
        assert!(out[..prefix_len].iter().all(|&b| b == b'A'));
        assert_eq!(&out[prefix_len..prefix_len + written], &b"BCDE"[..written]);
        assert!(out[prefix_len + written..].iter().all(|&b| b == 0xcc));
    }
}

#[test]
fn lzw_12bit_batch_long_followed_by_short_never_overflows_or_underflows() {
    // Grow a run of 'A' via KwKwK: after literal 'A', emitting `next_code` each time yields
    // code 258 + i = "A" * (i + 2). So the code for length L is `258 + L - 2`.
    const MAX_LONG: usize = 41;
    let long_code = |len: usize| FIRST_CODE + (len - 2) as u16;
    let short_code = long_code(2); // "AA"

    let mut base = CodeBuilder::new();
    base.push(b'A' as u16);
    for len in 2..=MAX_LONG {
        let code = base.next_code;
        assert_eq!(code, long_code(len));
        base.push(code);
    }

    // Each long code must decode, on its own, to exactly its intended length.
    for len in 33..=MAX_LONG {
        let mut probe = base.codes.clone();
        probe.push((long_code(len), base.width));
        probe.push((EOI_CODE, base.width));
        let (full, ends, _) = reference_lzw_decode_with_code_ends(&pack_lzw_codes(&probe));
        let start = ends[ends.len() - 2];
        assert_eq!(ends.last().unwrap() - start, len);
        assert!(full[start..].iter().all(|&b| b == b'A'));
        let mut out = vec![0u8; full.len()];
        assert_eq!(
            LzwDecoder::new().decode_complete(&pack_lzw_codes(&probe), &mut out),
            Ok(full.len())
        );
        assert_eq!(out, full);
    }

    // Fill the dictionary with literals until codes are 12 bits wide.
    let mut sym: u16 = 0;
    while base.width < 12 {
        base.push(sym & 0xFF);
        sym = sym.wrapping_add(17);
    }

    let mut dec = LzwDecoder::new();
    // `pad` shifts the batch's alignment relative to earlier 4-code 12-bit groups, so for one
    // of them `long` is exactly `c0` of a batch iteration entered with `out_pos + 40 <= out_len`.
    let (lens, extras): (Vec<usize>, Vec<usize>) = if cfg!(miri) {
        (vec![34, 36, 38, 40], (36..=44).collect())
    } else {
        ((33..=MAX_LONG).collect(), (0..=48).collect())
    };
    for pad in 0..4u16 {
        for &len in &lens {
            let mut b = base.clone();
            for i in 0..pad {
                b.push(66 + i);
            }
            let prefix_codes = b.codes.len();
            b.push(long_code(len));
            for _ in 0..3 {
                b.push(short_code);
            }
            // A trailing long code exercises the overflow path after the shorts.
            b.push(long_code(len));
            assert_eq!(b.width, 12);
            let stream = b.finish();
            let (full, ends, _) = reference_lzw_decode_with_code_ends(&stream);
            let batch_start = ends[prefix_codes - 2];
            assert_eq!(ends[prefix_codes - 1] - batch_start, len);

            for &extra in &extras {
                let cap = batch_start + extra;
                let mut out = vec![0xCDu8; cap + 8];
                let n = dec.decode_prefix(&stream, &mut out[..cap]).unwrap();
                let want = full.len().min(cap);
                assert_eq!(n, want, "pad={pad} len={len} extra={extra}");
                assert_eq!(&out[..n], &full[..n], "pad={pad} len={len} extra={extra}");
                assert!(out[n..].iter().all(|&b| b == 0xCD), "tail clobbered");

                let mut out = vec![0xCDu8; cap + 8];
                let got = dec.decode_complete(&stream, &mut out[..cap]);
                let expected = match ends.iter().find(|&&e| e > cap) {
                    None => Ok(full.len()),
                    Some(&required) => Err(Error::OutputOverflow {
                        capacity: cap,
                        required,
                    }),
                };
                assert_eq!(got, expected, "pad={pad} len={len} extra={extra}");
                let written = got.unwrap_or(cap);
                assert_eq!(&out[..written], &full[..written]);
                assert!(out[cap..].iter().all(|&b| b == 0xCD), "wrote past capacity");
            }
        }
    }
}

/// Safe, single-code-at-a-time reference TIFF MSB-first (early-change) LZW decoder.
fn reference_lzw_decode_single_code(src: &[u8], max_out: usize) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    reference_lzw_decode_into(src, max_out, &mut out)?;
    Ok(out)
}

// Keep the decoded prefix available to callers even on an invalid code.
fn reference_lzw_decode_into(src: &[u8], max_out: usize, out: &mut Vec<u8>) -> Result<(), Error> {
    out.clear();
    let mut dict: Vec<Vec<u8>> = (0..=255u8).map(|b| vec![b]).collect();
    dict.push(Vec::new()); // 256 = CLEAR
    dict.push(Vec::new()); // 257 = EOI

    let mut bit_pos: usize = 0;
    let src_bits = src.len() * 8;
    let mut code_bits: u32 = 9;
    let mut prev: Option<Vec<u8>> = None;

    while bit_pos + (code_bits as usize) <= src_bits && out.len() < max_out {
        let mut code: u16 = 0;
        for _ in 0..code_bits {
            let byte = src[bit_pos >> 3];
            let bit = (byte >> (7 - (bit_pos & 7))) & 1;
            code = (code << 1) | (bit as u16);
            bit_pos += 1;
        }
        if code == EOI_CODE {
            break;
        }
        if code == CLEAR_CODE {
            dict.truncate(FIRST_CODE as usize);
            code_bits = 9;
            prev = None;
            continue;
        }
        let entry = if let Some(ref prev_str) = prev {
            if (code as usize) < dict.len() {
                let s = dict[code as usize].clone();
                if dict.len() < MAX_TABLE {
                    let mut new_s = prev_str.clone();
                    new_s.push(s[0]);
                    dict.push(new_s);
                }
                s
            } else if (code as usize) == dict.len() {
                let mut s = prev_str.clone();
                s.push(prev_str[0]);
                if dict.len() < MAX_TABLE {
                    dict.push(s.clone());
                }
                s
            } else {
                return Err(Error::InvalidStream("out-of-range LZW code"));
            }
        } else {
            if code >= 256 {
                return Err(Error::InvalidStream(
                    "first code after CLEAR must be literal",
                ));
            }
            dict[code as usize].clone()
        };

        let remain = max_out - out.len();
        let take = entry.len().min(remain);
        out.extend_from_slice(&entry[..take]);
        if take < entry.len() {
            break;
        }
        prev = Some(entry);
        if dict.len() == ((1usize << code_bits) - 1) && code_bits < 12 {
            code_bits += 1;
        }
    }
    Ok(())
}

#[test]
fn lzw_hostile_truncated_corrupt_all_zero_and_all_ff_streams_never_panic_or_oob() {
    let mut dec = LzwDecoder::new();
    let out_sizes = [0usize, 1, 2, 7, 8, 15, 16, 39, 40, 64, 512];

    // 1. Empty and short truncated streams
    let truncated_cases: Vec<Vec<u8>> = vec![
        vec![],
        vec![0x80],
        vec![0x80, 0x00],
        vec![0x80, 0x01, 0x02],
        vec![0x80, 0x20, 0x90, 0x48, 0x24],
        pack_lzw_codes(&[(CLEAR_CODE, 9)]),
        pack_lzw_codes(&[(CLEAR_CODE, 9), (65, 9)]),
    ];
    for src in &truncated_cases {
        for &out_len in &out_sizes {
            let mut out = vec![0xAAu8; out_len];
            match dec.decode_prefix(src, &mut out) {
                Ok(n) => assert!(n <= out_len, "decoded len {n} exceeded out_len {out_len}"),
                Err(Error::InvalidStream(_)) => {}
                Err(other) => panic!("unexpected error variant: {other:?}"),
            }
        }
    }

    // 2. All-0x00 and all-0xFF streams across tail-loop and fast-loop lengths
    for &fill in &[0x00u8, 0xFFu8] {
        for &src_len in &[1usize, 2, 7, 8, 15, 16, 64, 512] {
            let src = vec![fill; src_len];
            for &out_len in &out_sizes {
                let mut out = vec![0x55u8; out_len];
                match dec.decode_prefix(&src, &mut out) {
                    Ok(n) => assert!(n <= out_len),
                    Err(Error::InvalidStream(_)) => {}
                    Err(other) => panic!("unexpected error variant: {other:?}"),
                }
            }
        }
    }

    // 3. Explicitly corrupt code streams must return Err(Error::InvalidStream) without panicking
    let corrupt_streams = [
        // Non-literal immediately after CLEAR (in fast loop and tail loop)
        pack_lzw_codes(&[(CLEAR_CODE, 9), (258, 9), (EOI_CODE, 9)]),
        pack_lzw_codes(&[(CLEAR_CODE, 9), (400, 9), (EOI_CODE, 9)]),
        // Out-of-range code mid-stream
        pack_lzw_codes(&[(CLEAR_CODE, 9), (65, 9), (66, 9), (500, 9), (EOI_CODE, 9)]),
        // Out-of-range code without CLEAR
        pack_lzw_codes(&[(300, 9), (EOI_CODE, 9)]),
    ];
    for src in &corrupt_streams {
        // With room past any valid prefix literals, the corrupt code must be reached and rejected.
        for &out_len in &[8usize, 32, 256] {
            let mut out = vec![0u8; out_len];
            let res = dec.decode_prefix(src, &mut out);
            assert!(
                matches!(res, Err(Error::InvalidStream(_))),
                "expected Lzw error for corrupt stream with out_len={out_len}, got {res:?}"
            );
        }
        // With tiny output buffer (1 byte), decoder either stops cleanly at out_len or rejects.
        let mut tiny = [0u8; 1];
        match dec.decode_prefix(src, &mut tiny) {
            Ok(n) => assert!(n <= 1),
            Err(Error::InvalidStream(_)) => {}
            Err(other) => panic!("unexpected error variant: {other:?}"),
        }
    }
}

#[test]
fn lzw_max_code_overflow_table_full_and_reset_never_panics() {
    let mut codes: Vec<(u16, u8)> = Vec::new();
    let mut width: u8 = 9;
    let mut next_code: u16 = FIRST_CODE;
    codes.push((CLEAR_CODE, width));
    codes.push((65, width)); // first literal after CLEAR

    // Fill the entire 4096-entry table without CLEAR so `next_code` reaches MAX_TABLE (4096).
    let mut sym: u16 = 0;
    while (next_code as usize) < MAX_TABLE {
        codes.push((sym & 0xFF, width));
        sym = sym.wrapping_add(13);
        next_code += 1;
        if next_code == (1u16 << width) - 1 && width < 12 {
            width += 1;
        }
    }
    assert_eq!(width, 12);
    assert_eq!(next_code as usize, MAX_TABLE);

    // Continue emitting valid 12-bit codes at table-full (exercises `insert_table = false`
    // in both the 4-code 12-bit batch path and the single-code loop), including code 4095.
    for batch in 0..8u16 {
        codes.push((4095, 12));
        codes.push((258 + batch, 12));
        codes.push(((batch * 31) & 0xFF, 12));
        codes.push((4094 - batch, 12));
    }
    // Reset table with CLEAR, emit a few more literals, then EOI.
    codes.push((CLEAR_CODE, 12));
    codes.push((90, 9));
    codes.push((91, 9));
    codes.push((EOI_CODE, 9));

    let stream = pack_lzw_codes(&codes);
    let expected = reference_lzw_decode_single_code(&stream, 65536).unwrap();

    let mut dec = LzwDecoder::new();
    let mut out = vec![0xCDu8; expected.len() + 64];
    let got = dec.decode_prefix(&stream, &mut out).unwrap();
    assert_eq!(got, expected.len());
    assert_eq!(&out[..got], expected.as_slice());

    assert_eq!(fragmented(&stream, || (7, 3)).unwrap().0, expected);

    // Also test truncated output when table is full.
    let trunc_len = expected.len().saturating_sub(17);
    let mut trunc_out = vec![0xCDu8; trunc_len];
    let got_trunc = dec.decode_prefix(&stream, &mut trunc_out).unwrap();
    assert_eq!(got_trunc, trunc_len);
    assert_eq!(trunc_out.as_slice(), &expected[..trunc_len]);
}

#[test]
fn lzw_deterministic_pseudorandom_streams_never_panic_or_oob() {
    let mut dec = LzwDecoder::new();
    let mut state: u64 = 0xDEAD_BEEF_CAFE_BABEu64;
    let next_u8 = |s: &mut u64| -> u8 {
        *s ^= *s << 13;
        *s ^= *s >> 7;
        *s ^= *s << 17;
        (*s & 0xFF) as u8
    };

    for case in 0..256usize {
        let src_len = 1 + ((case * 37) % 512);
        let mut src = Vec::with_capacity(src_len + 2);
        // Prefix half the streams with a 9-bit CLEAR code (0x80, 0x00) so decoding
        // enters the main table-building loop instead of failing on the very first code.
        if case % 2 == 0 {
            src.push(0x80);
            src.push(0x00);
        }
        for _ in 0..src_len {
            src.push(next_u8(&mut state));
        }
        for &out_len in &[0usize, 1, 7, 16, 40, 256, 2048] {
            let mut out = vec![0xEEu8; out_len];
            match dec.decode_prefix(&src, &mut out) {
                Ok(n) => assert!(n <= out_len, "case={case} n={n} > out_len={out_len}"),
                Err(Error::InvalidStream(_)) => {}
                Err(other) => panic!("case={case} unexpected error: {other:?}"),
            }
        }
    }
}

#[test]
fn lzw_12bit_batch_path_matches_single_code_reference() {
    // Build a rich TIFF LZW stream that exercises:
    // - 9 -> 10 -> 11 -> 12 bit-width transitions
    // - inline entries (len <= 6) and long out-of-line entries (len > 6)
    // - KwKwK (`code == next_code`) codes
    // - 4-code 12-bit batch fast path both while inserting (`next_code < 4096`) and full (`next_code == 4096`)
    // - mid-stream CLEAR reset and re-entry into 12-bit batch mode
    let mut codes: Vec<(u16, u8)> = Vec::new();
    let mut width: u8 = 9;
    let mut next_code: u16 = FIRST_CODE;
    codes.push((CLEAR_CODE, width));
    codes.push((b'A' as u16, width));

    // Grow long strings via repeated 'A' runs (produces len 2..=25 entries + KwKwK)
    let mut prev_run_code: u16 = b'A' as u16;
    for step in 0..24u16 {
        // Alternate direct emission and KwKwK (`next_code`) to exercise both paths.
        if step % 3 == 1 {
            codes.push((next_code, width));
            prev_run_code = next_code;
        } else {
            codes.push((prev_run_code, width));
            prev_run_code = next_code;
        }
        next_code += 1;
        if next_code == (1u16 << width) - 1 && width < 12 {
            width += 1;
        }
    }
    let long_code_a = 270u16; // len > 6
    let short_code_a = 258u16; // len == 2

    // Advance into 12-bit mode with varied literals
    let mut sym: u16 = 0;
    while width < 12 {
        codes.push((sym & 0xFF, width));
        sym = sym.wrapping_add(29);
        next_code += 1;
        if next_code == (1u16 << width) - 1 && width < 12 {
            width += 1;
        }
    }

    // Emit many 4-code 12-bit batches mixing literals, inline entries (len 2..=6),
    // and long entries (len > 6) while `next_code` climbs from 2047 all the way to 4096+.
    let mut i = 0u16;
    while i < 600 {
        let c0 = long_code_a + (i % 5);
        let c1 = short_code_a + (i % 4);
        let c2 = i.wrapping_mul(53) & 0xFF;
        let c3 = 260 + (i % 12);
        codes.push((c0, 12));
        codes.push((c1, 12));
        codes.push((c2, 12));
        codes.push((c3, 12));
        next_code = (next_code + 4).min(MAX_TABLE as u16);
        i += 1;
    }
    assert_eq!(next_code as usize, MAX_TABLE);

    // Emit a CLEAR mid-stream and a small 9-bit suffix, then EOI.
    codes.push((CLEAR_CODE, 12));
    codes.push((b'X' as u16, 9));
    codes.push((b'Y' as u16, 9));
    codes.push((258, 9)); // "XY"
    codes.push((EOI_CODE, 9));

    let stream = pack_lzw_codes(&codes);
    let expected = reference_lzw_decode_single_code(&stream, 1 << 20).unwrap();
    assert!(
        expected.len() > 8000,
        "expected substantial 12-bit decoded stream"
    );

    let mut dec = LzwDecoder::new();
    // Exact buffer size
    let mut out_exact = vec![0xABu8; expected.len()];
    let got_exact = dec.decode_complete(&stream, &mut out_exact).unwrap();
    assert_eq!(got_exact, expected.len());
    assert_eq!(out_exact, expected);

    // Generous buffer size exercises the 8-byte stores.
    let mut out_large = vec![0xCDu8; expected.len() + 64];
    let got_large = dec.decode_prefix(&stream, &mut out_large).unwrap();
    assert_eq!(got_large, expected.len());
    assert_eq!(&out_large[..got_large], expected.as_slice());

    // Truncated output sizes right across batch boundaries
    for trunc in [
        1usize,
        15,
        16,
        39,
        40,
        41,
        expected.len() / 2,
        expected.len() - 1,
    ] {
        let mut out_trunc = vec![0xEFu8; trunc];
        let got_trunc = dec.decode_prefix(&stream, &mut out_trunc).unwrap();
        assert_eq!(got_trunc, trunc);
        assert_eq!(out_trunc.as_slice(), &expected[..trunc]);
    }
}

/// Minimal TIFF MSB-first (early-change) LZW encoder for property testing.
fn encode_tiff_lzw(data: &[u8]) -> Vec<u8> {
    use std::collections::HashMap;
    let mut codes: Vec<(u16, u8)> = Vec::with_capacity(data.len() + 2);
    let mut table: HashMap<(u16, u8), u16> = HashMap::new();
    let mut width: u8 = 9;
    let mut next_code: u16 = FIRST_CODE;

    codes.push((CLEAR_CODE, width));
    if let Some((&first, rest)) = data.split_first() {
        let mut prefix = first as u16;
        for &byte in rest {
            if let Some(&existing) = table.get(&(prefix, byte)) {
                prefix = existing;
            } else {
                codes.push((prefix, width));
                table.insert((prefix, byte), next_code);
                next_code += 1;
                // Decoder inserts one code behind the encoder, so early-change bumps
                // width after the encoder inserts `(1 << width) - 1` (next_code == 1 << width).
                if next_code == (1u16 << width) && width < 12 {
                    width += 1;
                } else if next_code == (MAX_TABLE as u16) - 1 {
                    codes.push((CLEAR_CODE, width));
                    table.clear();
                    width = 9;
                    next_code = FIRST_CODE;
                }
                prefix = byte as u16;
            }
        }
        codes.push((prefix, width));
        // If emitting the final `prefix` causes the decoder to insert code `(1 << width) - 2`
        // (reaching `next_code == (1 << width) - 1`), early-change bumps `code_bits` before EOI.
        if next_code == (1u16 << width) - 1 && width < 12 {
            width += 1;
        }
    }
    codes.push((EOI_CODE, width));
    pack_lzw_codes(&codes)
}

#[test]
fn lzw_encoder_eoi_width_bump_at_bit_width_boundaries_and_12bit() {
    // High-entropy stream crossing 9->10, 10->11, 11->12, and 4096-entry table reset.
    let mut long_12bit = Vec::with_capacity(4500);
    let mut s = 0x1234_5678_9ABC_DEF0u64;
    for _ in 0..4500 {
        s = s
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        long_12bit.push((s >> 56) as u8);
    }

    let mut dec = LzwDecoder::new();
    // Prefix lengths account for repeated pairs in this seeded stream.
    // Each group ends one insertion before, at, and one after early change.
    for (len, next_code, width) in [
        (253, 510, 9),
        (254, 511, 10),
        (255, 512, 10),
        (770, 1022, 10),
        (771, 1023, 11),
        (772, 1024, 11),
        (1815, 2046, 11),
        (1816, 2047, 12),
        (1817, 2048, 12),
        (4500, 819, 10), // After the table reset.
    ] {
        let payload = &long_12bit[..len];
        let encoded = encode_tiff_lzw(payload);
        let mut out = vec![0xAAu8; payload.len()];
        let got = dec
            .decode_complete(&encoded, &mut out)
            .unwrap_or_else(|e| panic!("len={} failed: {e:?}", payload.len()));
        assert_eq!(got, payload.len());
        assert_eq!(out.as_slice(), payload, "len={} mismatch", payload.len());

        let (ref_out, _, eoi) = reference_lzw_decode_with_code_ends(&encoded);
        assert_eq!(eoi, (next_code, width), "len={len}");
        assert_eq!(ref_out.as_slice(), payload);
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod proptests {
    use super::*;
    use proptest::prelude::*;

    fn lzw_payload_strategy() -> impl Strategy<Value = Vec<u8>> {
        prop_oneof![
            // Arbitrary byte payloads (short to medium, including 9->10 boundary)
            proptest::collection::vec(any::<u8>(), 0..=512),
            // Repetitive / structured payloads that build long dictionary chains
            (proptest::collection::vec(any::<u8>(), 1..=16), 1usize..=64,).prop_map(
                |(pat, reps)| {
                    let mut out = Vec::with_capacity(pat.len() * reps);
                    for i in 0..reps {
                        for &b in &pat {
                            out.push(b.wrapping_add((i & 3) as u8));
                        }
                    }
                    out
                }
            ),
            // Seeded high-entropy 12-bit-reaching payloads (2100..=2600 bytes)
            (any::<u64>(), 2100usize..=2600).prop_map(|(seed, len)| {
                let mut x = seed;
                (0..len)
                    .map(|_| {
                        x = x
                            .wrapping_mul(6364136223846793005)
                            .wrapping_add(1442695040888963407);
                        (x >> 56) as u8
                    })
                    .collect()
            }),
        ]
    }

    proptest! {
        #[test]
        fn lzw_encode_decode_roundtrip_matches_reference(
            data in lzw_payload_strategy(),
            chunks in proptest::collection::vec((1usize..=64, 1usize..=64), 1..=32),
        ) {
            let encoded = encode_tiff_lzw(&data);
            let mut dec = LzwDecoder::new();
            let mut out = vec![0xAAu8; data.len()];
            let got = dec.decode_complete(&encoded, &mut out)
                .expect("valid TIFF LZW stream must decode");
            prop_assert_eq!(got, data.len());
            prop_assert_eq!(&out, &data);
            let mut sizes = chunks.into_iter().cycle();
            let (streamed, consumed) = fragmented(&encoded, || sizes.next().unwrap()).unwrap();
            prop_assert_eq!(streamed, out);
            prop_assert_eq!(consumed, encoded.len() - 16);

            let ref_out = reference_lzw_decode_single_code(&encoded, data.len().max(1))
                .expect("reference single-code decoder must succeed");
            prop_assert_eq!(&ref_out, &data);
        }

        #[test]
        fn lzw_hostile_random_streams_never_panic_or_oob(
            src in proptest::collection::vec(any::<u8>(), 0..=256),
            out_len in 0usize..=512,
        ) {
            let mut dec = LzwDecoder::new();
            // At most 227 codes fit in 256 bytes, each growing by at
            // most one byte. Leave room for the largest possible expansion.
            let mut complete = vec![0; 227 * 228 / 2];
            let strict = dec.decode_complete(&src, &mut complete)
                .map(|n| &complete[..n]);
            let streamed = fragmented(&src, || (3, 7)).map(|(bytes, _)| bytes);
            prop_assert_eq!(streamed.as_deref().map_err(|e| *e), strict);

            let mut out = vec![0x5Au8; out_len];
            match dec.decode_prefix(&src, &mut out) {
                Ok(n) => prop_assert!(n <= out_len),
                Err(Error::InvalidStream(_)) => {}
                Err(other) => prop_assert!(false, "unexpected error: {other:?}"),
            }
        }
    }
}

#[test]
fn bit_cursor_handles_512mib_and_32bit_boundaries_without_overflow() {
    // 512 MiB = 1 << 29 bytes = 2^32 bits (where `src_len * 8` overflows 32-bit `usize`).
    let half_gib = 1usize << 29;
    let mut cursor = BitCursor::new(half_gib + 16).expect("512 MiB + 16 must fit in u64 bits");
    assert_eq!(cursor.src_bits, (half_gib as u64 + 16) * 8);

    // Position 4 bits before the 2^32-bit boundary and step cleanly across it.
    cursor.bit_pos = (1u64 << 32) - 4;
    assert_eq!(cursor.byte_pos(), half_gib - 1);
    assert_eq!(cursor.bit_off(), 4);
    assert!(cursor.has_fast_chunk(half_gib + 16));
    assert!(cursor.has_bits(12));

    cursor.advance(12);
    assert_eq!(cursor.bit_pos, (1u64 << 32) + 8);
    assert_eq!(cursor.byte_pos(), half_gib + 1);
    assert_eq!(cursor.bit_off(), 0);
    assert!(cursor.has_fast_chunk(half_gib + 16));

    // Advance into the final 7 bytes: fast chunk must become false, tail bits remain bounded.
    cursor.bit_pos = (half_gib as u64 + 9) * 8;
    assert!(!cursor.has_fast_chunk(half_gib + 16));
    assert!(cursor.has_bits(12));
    cursor.bit_pos = (half_gib as u64 + 16) * 8 - 11;
    assert!(!cursor.has_bits(12));
    assert!(cursor.has_bits(11));

    // Near 32-bit usize::MAX (4 GiB - 1 bytes): no overflow in `src_len * 8` or `byte_pos + 8`.
    let max_u32_len = u32::MAX as usize;
    let mut near_max = BitCursor::new(max_u32_len).expect("u32::MAX bytes must fit in u64 bits");
    near_max.bit_pos = ((max_u32_len as u64) - 8) * 8;
    assert!(near_max.has_fast_chunk(max_u32_len));
    near_max.advance(8);
    assert!(!near_max.has_fast_chunk(max_u32_len));
    assert!(near_max.has_bits(12));

    // On 64-bit targets, `usize::MAX * 8` overflows `u64` and must return `None` cleanly.
    #[cfg(target_pointer_width = "64")]
    assert!(BitCursor::new(usize::MAX).is_none());
}

/// Pack 9-bit codes without the 16 trailing zero bytes `pack_lzw_codes` appends.
fn unpadded_9bit(codes: &[u16]) -> Vec<u8> {
    let mut v = pack_lzw_codes(&codes.iter().map(|&c| (c, 9)).collect::<Vec<_>>());
    v.truncate(v.len() - 16);
    v
}

fn assert_tail_preserved(src: &[u8], out_len: usize) {
    const SENTINEL: u8 = 0xA5;
    let mut reference = Vec::new();
    let reference_result = reference_lzw_decode_into(src, out_len, &mut reference);
    let n = reference.len();
    for complete in [false, true] {
        let mut dec = LzwDecoder::new();
        let mut out = vec![SENTINEL; out_len];
        let res = if complete {
            dec.decode_complete(src, &mut out)
        } else {
            dec.decode_prefix(src, &mut out)
        };
        if let Ok(written) = res {
            assert!(reference_result.is_ok());
            assert_eq!(written, n, "complete={complete}");
        }
        assert_eq!(&out[..n], reference.as_slice(), "complete={complete}");
        assert!(
            out[n..].iter().all(|&b| b == SENTINEL),
            "complete={complete} out_len={out_len} n={n}: tail clobbered: {:?}",
            &out[n..out_len.min(n + 16)]
        );
    }
}

#[test]
fn tail_past_decoded_length_is_preserved() {
    let s9 = unpadded_9bit;
    // Empty input.
    for out_len in [0, 1, 8, 64] {
        assert_tail_preserved(&[], out_len);
    }
    // Immediate EOI, with and without a leading CLEAR.
    for out_len in [0, 1, 7, 8, 9, 64] {
        assert_tail_preserved(&s9(&[EOI_CODE]), out_len);
        assert_tail_preserved(&s9(&[CLEAR_CODE, EOI_CODE]), out_len);
    }
    // Short phrases (the 8-byte store path) followed by EOI, into oversized buffers.
    let short = s9(&[
        CLEAR_CODE,
        65,
        66,
        FIRST_CODE,
        FIRST_CODE + 1,
        FIRST_CODE + 2,
        EOI_CODE,
    ]);
    // Error paths: out-of-range code and non-literal after CLEAR, both after short phrases.
    let bad_code = s9(&[CLEAR_CODE, 65, 66, FIRST_CODE, 500]);
    let bad_first = s9(&[CLEAR_CODE, 65, 66, CLEAR_CODE, FIRST_CODE]);
    // Truncated (no EOI).
    let truncated = s9(&[CLEAR_CODE, 65, 66, FIRST_CODE, FIRST_CODE + 1]);
    for out_len in [1, 2, 5, 8, 15, 16, 17, 24, 64, 4096] {
        for src in [&short, &bad_code, &bad_first, &truncated] {
            assert_tail_preserved(src, out_len);
        }
    }
    // Long 12-bit streams with oversized, exact and undersized buffers.
    let payload: Vec<u8> = (0..20_000u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 29) as u8)
        .collect();
    let encoded = encode_tiff_lzw(&payload);
    for out_len in [
        payload.len() + 64,
        payload.len(),
        payload.len() - 3,
        1000,
        41,
    ] {
        assert_tail_preserved(&encoded, out_len);
    }
    // Same stream with a corrupted byte (error path mid-stream).
    let mut corrupt = encoded.clone();
    let mid = corrupt.len() / 2;
    corrupt[mid] ^= 0xFF;
    assert_tail_preserved(&corrupt, payload.len() + 64);
}

#[test]
fn decode_complete_requires_eoi_and_decode_prefix_does_not() {
    let s9 = unpadded_9bit;
    let mut dec = LzwDecoder::new();
    let mut out = [0u8; 16];
    let no_eoi = s9(&[CLEAR_CODE, 65, 66]);
    assert_eq!(dec.decode_prefix(&no_eoi, &mut out), Ok(2));
    assert_eq!(
        dec.decode_complete(&no_eoi, &mut out),
        Err(Error::MissingEoi)
    );
    assert_eq!(dec.decode_complete(&[], &mut out), Err(Error::MissingEoi));
    assert_eq!(dec.decode_prefix(&[], &mut out), Ok(0));
    // A truncated (partial) final code is also missing EOI.
    let full = s9(&[CLEAR_CODE, 65, 66, EOI_CODE]);
    let cut = &full[..full.len() - 1];
    assert_eq!(dec.decode_complete(cut, &mut out), Err(Error::MissingEoi));
    assert_eq!(dec.decode_complete(&full, &mut out), Ok(2));
    // Output overflow: prefix stops at capacity, complete rejects.
    let mut one = [0u8; 1];
    assert_eq!(dec.decode_prefix(&full, &mut one), Ok(1));
    assert!(matches!(
        dec.decode_complete(&full, &mut one),
        Err(Error::OutputOverflow {
            capacity: 1,
            required: 2
        })
    ));
}

const AB_STREAM: [u8; 5] = [0x80, 0x10, 0x48, 0x50, 0x10]; // CLEAR, 'A', 'B', EOI (9-bit)

#[test]
fn one_shot_and_strict_match_complete() {
    let mut out = [0xEE; 4];
    assert_eq!(decode(&AB_STREAM, &mut out), Ok(2));
    assert_eq!(out, [b'A', b'B', 0xEE, 0xEE]);
    let mut out2 = [0xEE; 4];
    assert_eq!(
        LzwDecoder::new().decode_strict(&AB_STREAM, &mut out2),
        Ok(2)
    );
    assert_eq!(out, out2);
    let mut small = [0u8; 1];
    assert_eq!(
        decode(&AB_STREAM, &mut small),
        Err(Error::OutputOverflow {
            capacity: 1,
            required: 2
        })
    );
    assert_eq!(decode(&AB_STREAM[..3], &mut out), Err(Error::MissingEoi));
}

#[test]
fn prefix_short_output_preserves_tail() {
    let mut out = [0xEE; 8];
    assert_eq!(LzwDecoder::new().decode_prefix(&AB_STREAM, &mut out), Ok(2));
    assert_eq!(&out[2..], &[0xEE; 6]);
    assert_eq!(
        LzwDecoder::new().decode_prefix(&AB_STREAM[..3], &mut out),
        Ok(1)
    );
}

#[test]
fn error_is_copy_and_core_error() {
    fn assert_error<E: core::error::Error + Copy>() {}
    assert_error::<Error>();
    let e = Error::OutputTooLarge { len: 5 };
    let f = e;
    assert_eq!(e, f);
}

#[test]
fn bit_cursor_handles_32bit_scale_lengths() {
    // 512 MiB * 8 == 2^32 overflows 32-bit usize but must be exact in u64.
    let c = BitCursor::new(512 << 20).unwrap();
    assert_eq!(c.src_bits, 1u64 << 32);
    let c = BitCursor::new(u32::MAX as usize).unwrap();
    assert_eq!(c.src_bits, u64::from(u32::MAX) * 8);
    assert!(
        !BitCursor {
            bit_pos: c.src_bits - 8,
            ..c
        }
        .has_bits(9)
    );
}

#[cfg(target_pointer_width = "64")]
#[test]
fn oversized_output_is_dedicated_error() {
    // Lazily-mapped zeroed allocation; never touched because the length check fires first.
    let mut big = vec![0u8; u32::MAX as usize + 1];
    let err = LzwDecoder::new().decode_prefix(&AB_STREAM, &mut big);
    assert_eq!(
        err,
        Err(Error::OutputTooLarge {
            len: u32::MAX as usize + 1
        })
    );
    assert!(err.unwrap_err().to_string().contains("exceeds"));
}

#[test]
fn strict_decode_requires_room_for_each_phrase_and_eoi() {
    // CLEAR, A, AA, AAA, EOI
    let stream = [0x80, 0x10, 0x60, 0x50, 0x38, 0x08];
    let mut dec = LzwDecoder::new();
    for (capacity, required) in [1, 3, 3, 6, 6, 6].into_iter().enumerate() {
        let mut out = [0; 6];
        let dst = &mut out[..capacity];
        let overflow = Err(Error::OutputOverflow { capacity, required });
        assert_eq!(dec.decode(&stream, dst), overflow);
        assert_eq!(decode(&stream, dst), overflow);
        dst.fill(0);
        assert_eq!(dec.decode_prefix(&stream, dst), Ok(capacity));
        assert_eq!(dst, &b"AAAAAA"[..capacity]);
    }

    let mut out = [0; 6];
    let truncated = &stream[..5];
    assert_eq!(dec.decode(truncated, &mut out), Err(Error::MissingEoi));
    assert_eq!(decode(truncated, &mut out), Err(Error::MissingEoi));
    assert_eq!(dec.decode_prefix(truncated, &mut out), Ok(6));
    assert_eq!(dec.decode(&stream, &mut out), Ok(6));
    assert_eq!(&out, b"AAAAAA");
}

#[cfg(target_pointer_width = "64")]
#[test]
fn bit_cursor_rejects_first_overflowing_byte_count() {
    let limit = (u64::MAX / 8) as usize;
    assert_eq!(BitCursor::new(limit).unwrap().src_bits, u64::MAX - 7);
    assert_eq!(BitCursor::new(limit + 1), None);
}

/// Reuse one output window, overwriting every published byte before resuming.
fn fragmented(
    src: &[u8],
    mut sizes: impl FnMut() -> (usize, usize),
) -> Result<(Vec<u8>, usize), Error> {
    let mut decoder = StreamingDecoder::new();
    let mut out = Vec::new();
    let mut pos = 0;
    let mut window = [0xee; 64];
    loop {
        let (input, output) = sizes();
        let end = src.len().min(pos + input);
        let p = decoder.push(&src[pos..end], &mut window[..output])?;
        pos += p.consumed;
        assert!(pos <= end && p.written <= output);
        assert!(window[p.written..].iter().all(|&b| b == 0xee));
        out.extend_from_slice(&window[..p.written]);
        window[..p.written].fill(0xee);
        match p.status {
            Status::NeedOutput => assert_eq!(p.written, output),
            Status::NeedInput => {
                assert_eq!(pos, end);
                if pos == src.len() {
                    break;
                }
            }
            Status::EndOfStream => break,
        }
    }
    decoder.finish(EoiPolicy::Strict)?;
    Ok((out, pos))
}

#[test]
fn streaming_kwkwk_clear_and_recycled_windows() {
    // Reuse long entries across windows, then redefine 258 after CLEAR.
    let src = unpadded_9bit(&[
        256, 65, 258, 259, 260, 261, 262, 263, 264, 66, 264, 256, 256, 67, 68, 258, 257,
    ]);
    let mut expected = vec![65; 36];
    expected.extend_from_slice(b"BAAAAAAAACDCD");
    for i in [1, 3, 7, 64] {
        for o in [1, 3, 7, 64] {
            let (out, used) = fragmented(&src, || (i, o)).unwrap();
            assert_eq!(out, expected);
            assert_eq!(used, src.len());
        }
    }
}

#[test]
fn streaming_long_prefixes_across_windows_and_clear() {
    // Build runs through KwKwK, then revisit shorter prefixes, including
    // codes 64 apart. Redefine the same codes with another byte after CLEAR.
    let mut codes = Vec::new();
    let mut expected = Vec::new();
    for byte in *b"AB" {
        codes.extend([CLEAR_CODE, u16::from(byte)]);
        codes.extend(FIRST_CODE..=340);
        expected.extend(core::iter::repeat_n(byte, 84 * 85 / 2));
        for code in [340, 324, 276, 340, 324] {
            codes.push(code);
            expected.extend(core::iter::repeat_n(byte, usize::from(code - 256)));
        }
    }
    codes.push(EOI_CODE);
    let src = unpadded_9bit(&codes);
    // Start the second window with a cold walk of 340 followed by its
    // cached prefix 324. Also split inside that prefix and poison the window.
    for size in [84 * 85 / 2, 84 * 85 / 2 + 100, expected.len() + 1] {
        let mut decoder = StreamingDecoder::new();
        let mut window = vec![0xee; size];
        let mut input = src.as_slice();
        let mut remaining = expected.as_slice();
        loop {
            let p = decoder.push(input, &mut window).unwrap();
            assert_eq!(&window[..p.written], &remaining[..p.written]);
            remaining = &remaining[p.written..];
            input = &input[p.consumed..];
            if p.status == Status::EndOfStream {
                break;
            }
            assert_eq!(p.status, Status::NeedOutput);
            window.fill(0xee);
        }
        assert!(remaining.is_empty() && input.is_empty());
        decoder.finish(EoiPolicy::Strict).unwrap();
    }
}

#[test]
fn streaming_pending_overflow_and_reset() {
    let src = unpadded_9bit(&[256, 65, 258, 259, 257]);
    let mut d = StreamingDecoder::default();
    let mut row = [0; 4];
    let p = d.push(&src, &mut row).unwrap();
    assert_eq!(row, *b"AAAA");
    assert_eq!(
        p,
        Progress {
            consumed: 5,
            written: 4,
            status: Status::NeedOutput
        }
    );
    for policy in [EoiPolicy::Strict, EoiPolicy::Tolerant] {
        assert_eq!(
            d.finish(policy),
            Err(Error::OutputOverflow {
                capacity: 4,
                required: 6
            })
        );
    }
    row.fill(0);
    let drained = d.push(&[], &mut row).unwrap();
    assert_eq!(
        drained,
        Progress {
            consumed: 0,
            written: 2,
            status: Status::NeedInput
        }
    );
    assert_eq!(row, *b"AA\0\0");
    assert_eq!(
        d.push(&src[p.consumed..], &mut []).unwrap().status,
        Status::EndOfStream
    );
    d.finish(EoiPolicy::Strict).unwrap();
    assert_eq!(
        d.push(&src, &mut row).unwrap(),
        Progress {
            consumed: 0,
            written: 0,
            status: Status::EndOfStream
        }
    );
    d.reset();
    d.push(&src, &mut row).unwrap();
    d.reset(); // discard a partial code, pending phrase and dictionary
    assert!(matches!(
        d.push(&unpadded_9bit(&[258]), &mut row),
        Err(Error::InvalidStream(_))
    ));
    d.reset();
    let p = d.push(&unpadded_9bit(&[90, 257]), &mut row).unwrap();
    assert_eq!((p.written, row[0], p.status), (1, 90, Status::EndOfStream));
}

#[test]
fn streaming_exact_horizon_and_overlong_input() {
    for next in [257, 66, 300] {
        let src = unpadded_9bit(&[256, 65, next, 257]);
        let mut d = StreamingDecoder::new();
        let mut row = [0];
        let p = d.push(&src, &mut row).unwrap();
        assert_eq!((p.consumed, p.status, row), (3, Status::NeedOutput, [65]));
        let probe = d.push(&src[p.consumed..], &mut []);
        let whole = LzwDecoder::new().decode_complete_tolerant(&src, &mut row);
        match next {
            257 => {
                let end = probe.unwrap();
                assert_eq!((end.status, end.consumed), (Status::EndOfStream, 1));
                assert_eq!(whole, Ok(1));
            }
            66 => {
                assert_eq!(probe.unwrap().status, Status::NeedOutput);
                assert_eq!(
                    whole,
                    Err(Error::OutputOverflow {
                        capacity: 1,
                        required: 2
                    })
                );
                assert_eq!(d.finish(EoiPolicy::Tolerant), whole.map(|_| ()));
            }
            _ => {
                assert!(matches!(probe, Err(Error::InvalidStream(_))));
                assert_eq!(probe.map(|p| p.written), whole);
            }
        }
    }
}

#[test]
fn streaming_missing_eoi_and_tolerant_complete() {
    let src = unpadded_9bit(&[256, 65, 258, 256]);
    let mut out = [0xee; 8];
    let mut d = StreamingDecoder::new();
    let p = d.push(&src, &mut out).unwrap();
    assert_eq!((p.written, p.status), (3, Status::NeedInput));
    assert_eq!(d.finish(EoiPolicy::Strict), Err(Error::MissingEoi));
    assert_eq!(d.finish(EoiPolicy::Tolerant), Ok(()));
    let mut block = LzwDecoder::new();
    assert_eq!(
        block.decode_complete(&src, &mut out),
        Err(Error::MissingEoi)
    );
    out.fill(0xee);
    assert_eq!(block.decode_complete_tolerant(&src, &mut out), Ok(3));
    assert_eq!(out, [65, 65, 65, 0xee, 0xee, 0xee, 0xee, 0xee]);
    assert_eq!(block.decode_complete_tolerant(&src, &mut out[..3]), Ok(3));
    assert_eq!(
        block.decode_complete_tolerant(&src, &mut out[..2]),
        Err(Error::OutputOverflow {
            capacity: 2,
            required: 3
        })
    );
}
