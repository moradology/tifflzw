//! Exercise one decoder across independent strips, including calls after errors.
#![no_main]

use arbitrary::{Arbitrary, Unstructured};
use libfuzzer_sys::fuzz_target;
use tifflzw::{Error, LzwDecoder};

const MAX_OUTPUT: usize = 16 * 1024;

#[derive(Arbitrary)]
struct Strip<'a> {
    kind: u8,
    capacity: u8,
    prefix_first: bool,
    data: &'a [u8],
}

// Generate valid streams directly from code choices. Repeating 254 builds
// increasingly long next-code (KwKwK) phrases. 255 resets at any bit offset.
fn encode(choices: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut pending = 0u32;
    let mut bits = 0;
    let mut emit = |code: u16, width: u32| {
        pending = (pending << width) | u32::from(code);
        bits += width;
        while bits >= 8 {
            bits -= 8;
            bytes.push((pending >> bits) as u8);
        }
    };

    emit(256, 9);
    let mut next = 258;
    let mut width = 9;
    let mut have_previous = false;
    for &choice in choices {
        if choice == 255 {
            emit(256, width);
            next = 258;
            width = 9;
            have_previous = false;
            continue;
        }
        let code = match choice {
            254 if have_previous && next < 4096 => next,
            240..=254 if next > 258 => next - 1 - u16::from(254 - choice) % (next - 258),
            _ => u16::from(choice),
        };
        emit(code, width);
        if have_previous && next < 4096 {
            next += 1;
            if matches!(next, 511 | 1023 | 2047) {
                width += 1;
            }
        }
        have_previous = true;
    }
    emit(257, width);
    if bits > 0 {
        bytes.push((pending << (8 - bits)) as u8);
    }
    bytes
}

// Read one bit at a time. Each dictionary entry is a prefix code and a
// suffix byte, so expansion never reads from the destination buffer.
fn reference(src: &[u8], capacity: usize, out: &mut Vec<u8>) -> Result<usize, Error> {
    out.clear();
    let mut bits = src
        .iter()
        .flat_map(|byte| (0..8).rev().map(move |i| (byte >> i) & 1));
    let mut phrases: Vec<(usize, u8)> = Vec::new();
    let mut previous = None;
    let mut reversed = Vec::new();
    loop {
        let next = 258 + phrases.len();
        // TIFF switches one code early, up to a maximum width of 12.
        let width = ((next + 1).ilog2() + 1).min(12);
        let mut code = 0;
        for _ in 0..width {
            code = code * 2 + usize::from(bits.next().ok_or(Error::MissingEoi)?);
        }
        reversed.clear();
        let mut link = match code {
            256 => {
                phrases.clear();
                previous = None;
                continue;
            }
            257 => return Ok(out.len()),
            _ if code < next => code,
            _ if code == next => {
                // KwKwK is the previous phrase followed by its first byte.
                let (prefix, first) = previous.ok_or(Error::InvalidStream("missing prefix"))?;
                reversed.push(first);
                prefix
            }
            _ => return Err(Error::InvalidStream("invalid code")),
        };
        while link >= 258 {
            let (prefix, suffix) = phrases[link - 258];
            reversed.push(suffix);
            link = prefix;
        }
        let first = link as u8;
        reversed.push(first);
        let required = out.len() + reversed.len();
        // Keep even a partial final phrase for checking error writes.
        out.extend(reversed.iter().rev().take(capacity - out.len()));
        if required > capacity {
            return Err(Error::OutputOverflow { capacity, required });
        }
        if let Some((prefix, _)) = previous
            && next < 4096
        {
            phrases.push((prefix, first));
        }
        previous = Some((code, first));
    }
}

fn check(reused: &mut LzwDecoder, strip: Strip<'_>) {
    let encoded;
    let (src, valid): (&[u8], bool) = match strip.kind {
        // Even tiny inputs can reach 12-bit batches, table resets and long runs.
        255 => (include_bytes!("../../tests/fixtures/widths.lzw"), true),
        254 => (include_bytes!("../../tests/fixtures/runs.lzw"), true),
        k if k % 2 == 0 => (strip.data, false),
        _ => {
            encoded = encode(strip.data);
            if strip.kind % 8 == 7 {
                // Drop the end of EOI to exercise missing-EOI after valid data.
                (&encoded[..encoded.len() - 1], false)
            } else {
                (&encoded, true)
            }
        }
    };
    let mut expected = Vec::new();
    let capacity = match strip.capacity % 6 {
        0 => 0,
        1 => 1 + usize::from(strip.capacity / 6),
        2 => MAX_OUTPUT,
        size => {
            // Size relative to decoded bytes, even for raw or malformed strips.
            let _ = reference(src, MAX_OUTPUT, &mut expected);
            match size {
                3 => expected.len(),
                4 => expected.len() + 1,
                _ => expected.len().saturating_sub(1),
            }
        }
    };
    let strict = reference(src, capacity, &mut expected);
    if valid {
        assert!(matches!(strict, Ok(_) | Err(Error::OutputOverflow { .. })));
    }
    let written = expected.len();
    // A prefix stops as soon as the buffer fills, even before a bad next
    // code, and accepts input exhaustion. Strict mode still requires EOI.
    let prefix = if written == capacity || strict == Err(Error::MissingEoi) {
        Ok(written)
    } else {
        strict
    };

    // A nonuniform tail exposes shifted stores. Include guard bytes beyond
    // the supplied slice, even for a zero-length destination.
    let initial: Vec<_> = (0..capacity + 8).map(|i| i as u8 ^ 0xa5).collect();
    expected.extend_from_slice(&initial[written..]);
    for is_prefix in [strip.prefix_first, !strip.prefix_first] {
        let run = |decoder: &mut LzwDecoder| {
            let mut actual = initial.clone();
            let result = if is_prefix {
                decoder.decode_prefix(src, &mut actual[..capacity])
            } else {
                decoder.decode(src, &mut actual[..capacity])
            };
            assert_eq!(actual, expected, "prefix={is_prefix}, capacity={capacity}");
            result
        };
        let result = run(reused);
        assert_eq!(result, run(&mut LzwDecoder::new()));
        let oracle = if is_prefix { prefix } else { strict };
        if !matches!(
            (result, oracle),
            (Err(Error::InvalidStream(_)), Err(Error::InvalidStream(_)))
        ) {
            assert_eq!(result, oracle);
        }
    }
}

fuzz_target!(|bytes: &[u8]| {
    let mut input = Unstructured::new(&bytes[..bytes.len().min(16 * 1024)]);
    let mut reused = LzwDecoder::new();
    for _ in 0..16 {
        if input.is_empty() {
            break;
        }
        let Ok(strip) = Strip::arbitrary(&mut input) else {
            break;
        };
        check(&mut reused, strip);
    }
});
