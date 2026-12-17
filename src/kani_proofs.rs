use super::{
    BitCursor, DictionaryCursor, LzwDecoder, MAX_TABLE, extend_entry, read_batch_12,
    read_code_slow, store_short,
};

fn word(bytes: &[u8], pos: usize) -> u64 {
    u64::from_le_bytes(bytes[pos..pos + 8].try_into().unwrap())
}

#[kani::proof]
#[kani::unwind(9)]
fn kani_store_short_preserves_lookahead() {
    let value: u64 = kani::any();
    let len: usize = kani::any();
    let out_pos: usize = kani::any();
    kani::assume((1..=6).contains(&len) && out_pos <= 8);
    let mut out: [u8; 24] = kani::any();
    let before = out;
    let mut ahead = word(&out, out_pos);

    // SAFETY: At least 16 bytes remain, len is 1..=6, and ahead was loaded above.
    unsafe { store_short(out.as_mut_ptr(), out_pos, value, len, &mut ahead) };

    let end = out_pos + len;
    let value_bytes = value.to_le_bytes();
    // An arbitrary index checks all 24 bytes without unrolling memcmp.
    let i: usize = kani::any();
    if i < out.len() {
        let expected = if out_pos <= i && i < end {
            value_bytes[i - out_pos]
        } else {
            before[i]
        };
        assert!(out[i] == expected);
    }
    assert!(ahead == word(&out, end));
}

// Independent MSB-first oracle, reading one bit at a time.
fn reference_code(src: &[u8], start: usize, width: usize) -> u16 {
    let mut code = 0u16;
    for bit in start..start + width {
        code = (code << 1) | u16::from((src[bit / 8] >> (7 - bit % 8)) & 1);
    }
    code
}

#[kani::proof]
#[kani::unwind(13)]
fn kani_read_code_slow_exact() {
    let src: [u8; 10] = kani::any();
    let src_len: usize = kani::any();
    kani::assume(src_len <= src.len());
    // End the slice at the allocation boundary so even a one-byte overread is OOB.
    let src = &src[src.len() - src_len..];
    let mut bits = BitCursor::new(src_len).unwrap();
    let bit_pos: u64 = kani::any();
    let code_bits: u32 = kani::any();
    kani::assume(bit_pos <= bits.src_bits && (9..=12).contains(&code_bits));
    bits.bit_pos = bit_pos;

    // SAFETY: The slice and cursor share a length and the width is 9..=12.
    let code = unsafe { read_code_slow(src.as_ptr(), src_len, &mut bits, code_bits) };
    let end = bit_pos + u64::from(code_bits);
    assert!(code.is_some() == (end <= bits.src_bits));
    if let Some(code) = code {
        assert!(code == reference_code(src, bit_pos as usize, code_bits as usize));
        assert!(bits.bit_pos == end);
    } else {
        assert!(bits.bit_pos == bit_pos);
    }
}

#[kani::proof]
fn kani_extend_entry_packing() {
    let prev_len: u64 = kani::any();
    let prev_payload: u64 = kani::any();
    let first: u8 = kani::any();
    let prev_out_pos: usize = kani::any();
    kani::assume((1..=4095).contains(&prev_len) && prev_out_pos <= u32::MAX as usize);
    let prev = (prev_len << 48) | (prev_payload & 0xFFFF_FFFF_FF00) | u64::from(first);
    let entry = extend_entry(prev, kani::any(), prev_out_pos);
    let new_len = prev_len + 1;
    assert!(entry >> 48 == new_len);
    assert!(entry as u8 == first);
    if new_len > 6 {
        assert!(((entry >> 16) & 0xFFFF_FFFF) as usize == prev_out_pos);
    }
}

#[kani::proof]
#[kani::unwind(9)]
fn kani_decode_bounded_safety() {
    // Four codes suffice for two literals, a dictionary reference and EOI.
    // Evaluate the 256 literal initializers at compile time.
    let mut decoder = const { LzwDecoder::new() };
    let src: [u8; 5] = kani::any();
    let mut out: [u8; 24] = kani::any();
    let before = out;
    let capacity: usize = kani::any();
    kani::assume(capacity <= out.len());
    let res = decoder.decode(&src, &mut out[..capacity]);
    kani::cover!(res.is_ok());
    kani::cover!(matches!(res, Ok(4)));
    if let Ok(n) = res {
        assert!(n <= capacity);
        // An arbitrary index checks the entire tail without unrolling 24 iterations.
        let i: usize = kani::any();
        if n <= i && i < out.len() {
            assert!(out[i] == before[i]);
        }
    }
}

#[kani::proof]
#[kani::unwind(13)]
fn kani_batch_12bit_four_codes() {
    let src: [u8; 8] = kani::any();
    let offset: u32 = kani::any();
    kani::assume(offset <= 7);
    assert!(offset + 4 * 12 <= 55 && offset + 4 * 12 <= 64);
    // SAFETY: Eight readable bytes and an intra-byte offset.
    let codes = unsafe { read_batch_12(src.as_ptr(), offset) };
    for i in 0..4 {
        assert!(codes[i] == reference_code(&src, offset as usize + 12 * i, 12));
    }

    // The minimum permitted window is the worst case for headroom.
    let mut out = [0u8; 40];
    let mut pos = 0;
    let mut ahead = word(&out, pos);
    for _ in 0..4 {
        let len: usize = kani::any();
        kani::assume((1..=6).contains(&len));
        assert!(out.len() - pos >= 16);
        // SAFETY: The window fits, len is bounded, and each store advances ahead.
        unsafe { store_short(out.as_mut_ptr(), pos, kani::any(), len, &mut ahead) };
        pos += len;
    }
    assert!(out.len() - pos >= 16);
}

// A four-code stream cannot fill even the nine-bit dictionary. Exercise
// production insertion immediately before and at each early-change threshold.
#[kani::proof]
fn kani_width_growth() {
    let width: u32 = kani::any();
    kani::assume((9..=12).contains(&width));
    let limit = (1u16 << width) - 1;
    let mut cursor = DictionaryCursor {
        next_code: limit - 2,
        code_bits: width,
        max_code: limit,
    };
    let mut entries = [0u64; MAX_TABLE];
    cursor.insert::<true, _>(&mut entries, 1);
    assert!(cursor.code_bits == width && cursor.next_code == limit - 1);
    cursor.insert::<true, _>(&mut entries, 2);
    assert!(cursor.next_code == limit);
    if width == 12 {
        assert!(cursor.code_bits == 12 && cursor.max_code == 4095);
        cursor.insert::<true, _>(&mut entries, 3);
        assert!(cursor.next_code == 4096);
        assert!(cursor.code_bits == 12 && cursor.max_code == 4095);
    } else {
        assert!(cursor.code_bits == width + 1);
        assert!(cursor.max_code == 2 * limit + 1);
    }
}

// State after the literal A and next-code references 258..=272. These
// 16 nine-bit codes end on a byte boundary, so the suffix starts at bit 0.
#[derive(Clone)]
pub(super) struct Prefix {
    pub(super) next_code: u16,
    pub(super) prev_out_pos: usize,
    pub(super) out_pos: usize,
}

const fn long_prefix() -> LzwDecoder {
    let mut decoder = LzwDecoder::new();
    let mut entry = decoder.entries[b'A' as usize];
    let mut pos = 1;
    let mut code = super::FIRST_CODE;
    while code <= 272 {
        entry = extend_entry(entry, b'A', pos);
        decoder.entries[code as usize] = entry;
        pos += (entry >> 48) as usize;
        code += 1;
    }
    decoder.prefix = Some(Prefix {
        next_code: code,
        prev_out_pos: pos - 16,
        out_pos: pos,
    });
    decoder
}

const PREFIX_LEN: usize = 136; // 1 + ... + 16

fn check_long_copy<const CAP: usize>() {
    // 273 (KwKwK), 273 (normal lookup of the newly inserted entry), EOI.
    // Pad to keep even EOI in the fast reader, avoiding the tail byte loop.
    let codes = (273u64 << 55) | (273u64 << 46) | (257u64 << 37);
    let mut src = [0u8; 10];
    src[..8].copy_from_slice(&codes.to_be_bytes());
    let mut decoder = const { long_prefix() };
    let mut out = const {
        let mut bytes = [0u8; CAP];
        let mut i = 0;
        while i < PREFIX_LEN {
            bytes[i] = b'A';
            i += 1;
        }
        bytes
    };
    let n = decoder.decode_prefix(&src, &mut out).unwrap();
    assert!(n == CAP.min(PREFIX_LEN + 34));
    assert!(decoder.fast_long_kwkwk);
    if CAP == PREFIX_LEN + 16 {
        assert!(!decoder.fast_long_normal);
        kani::cover!(decoder.fast_long_kwkwk && n == CAP);
    } else {
        assert!(decoder.fast_long_normal);
        kani::cover!(decoder.fast_long_kwkwk && decoder.fast_long_normal);
    }
    let i: usize = kani::any();
    kani::assume(i < CAP);
    assert!(out[i] == if i < n { b'A' } else { 0 });
}

// Keep each output allocation concrete and end truncated copies at its
// boundary. Only the checked byte index is symbolic. Unwind one extra
// iteration beyond the number of codes consumed in each case.
#[kani::proof]
#[kani::unwind(4)]
fn kani_long_entry_copy() {
    check_long_copy::<{ PREFIX_LEN + 34 + 16 }>();
}

#[kani::proof]
#[kani::unwind(2)]
fn kani_long_entry_kwkwk_truncated() {
    check_long_copy::<{ PREFIX_LEN + 16 }>();
}

#[kani::proof]
#[kani::unwind(3)]
fn kani_long_entry_normal_truncated() {
    check_long_copy::<{ PREFIX_LEN + 17 + 16 }>();
}
