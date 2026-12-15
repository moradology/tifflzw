use super::{BitCursor, LzwDecoder, extend_entry, read_code_slow, store_short};

fn word(bytes: &[u8; 24], pos: usize) -> u64 {
    u64::from_le_bytes(bytes[pos..pos + 8].try_into().unwrap())
}

#[kani::proof]
#[kani::unwind(9)]
fn kani_store_short_preserves_tail_and_ahead() {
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

#[kani::proof]
#[kani::unwind(9)]
fn kani_read_code_slow_bounds() {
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
        assert!(code < (1u16 << code_bits));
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
fn kani_decode_small_hostile() {
    // Four codes suffice for two literals, a dictionary reference and EOI.
    // Evaluate the 256 literal initializers at compile time.
    let mut decoder = const { LzwDecoder::new() };
    let src: [u8; 5] = kani::any();
    let mut out: [u8; 24] = kani::any();
    let before = out;
    let res = decoder.decode(&src, &mut out);
    kani::cover!(res.is_ok());
    kani::cover!(matches!(res, Ok(4)));
    if let Ok(n) = res {
        assert!(n <= out.len());
        // An arbitrary index checks the entire tail without unrolling 24 iterations.
        let i: usize = kani::any();
        if n <= i && i < out.len() {
            assert!(out[i] == before[i]);
        }
    }
}
