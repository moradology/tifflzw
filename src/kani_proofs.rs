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

#[kani::proof]
#[kani::unwind(9)]
fn kani_long_entry_copy() {
    // Literal A, six KwKwK codes (258..=263), then reuse 263. EOI
    // terminates the stream before the fast reader's padding becomes data.
    let src = [
        32, 192, 160, 112, 72, 44, 26, 15, 7, 128, 128, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    let mut decoder = const { LzwDecoder::new() };
    let mut out = [0u8; 48];
    let capacity: usize = kani::any();
    // Keep partial copies and leave 20 bytes free at the last code for the fast loop.
    kani::assume((28..=35).contains(&capacity) || capacity == out.len());
    let n = decoder.decode_prefix(&src, &mut out[..capacity]).unwrap();
    assert!(n == capacity.min(35));
    kani::cover!(decoder.fast_long_kwkwk);
    kani::cover!(decoder.fast_long_normal);
    if capacity == out.len() {
        assert!(decoder.fast_long_kwkwk && decoder.fast_long_normal);
    }
    let i: usize = kani::any();
    kani::assume(i < out.len());
    assert!(out[i] == if i < n { b'A' } else { 0 });
}
