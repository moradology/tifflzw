#![doc = include_str!("../README.md")]
#![no_std]
#![warn(missing_docs)]

#[cfg(test)]
extern crate std;

use core::fmt;

#[cfg(kani)]
mod kani_proofs;

mod streaming;
pub use streaming::{EoiPolicy, Progress, Status, StreamingDecoder};

/// Error returned when decoding a TIFF LZW stream fails.
///
/// Include a wildcard arm when matching errors because future releases may add variants.
///
/// ```compile_fail,E0004
/// use tifflzw::Error;
/// fn handle(error: Error) {
///     match error {
///         Error::InvalidStream(_) | Error::OutputOverflow { .. } | Error::MissingEoi
///         | Error::OutputTooLarge { .. } | Error::InputTooLarge { .. } => {}
///     }
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The LZW bitstream is malformed (e.g. out-of-range code or non-literal after CLEAR).
    InvalidStream(&'static str),
    /// Decoded output exceeded the caller-supplied output buffer.
    OutputOverflow {
        /// Output buffer capacity provided by the caller.
        capacity: usize,
        /// Minimum decoded byte count required by the stream.
        required: usize,
    },
    /// The stream ended (or was truncated) without an `EOI` code.
    ///
    /// Returned by [`decode`], [`LzwDecoder::decode`] and its strict aliases.
    MissingEoi,
    /// The caller-supplied output buffer is larger than `u32::MAX` bytes (4 GiB - 1).
    ///
    /// Dictionary entries store 32-bit output offsets, so larger buffers are rejected up
    /// front. Decode into several smaller buffers instead.
    OutputTooLarge {
        /// Length of the rejected output buffer.
        len: usize,
    },
    /// The input is too large for its bit length to be tracked.
    ///
    /// Bit positions are tracked in `u64`, so this cannot occur on any real platform
    /// (including 32-bit and `wasm32`, where inputs `>= 512 MiB` are handled correctly);
    /// it exists as a defensive guard against `len * 8` overflow.
    InputTooLarge {
        /// Length of the rejected input buffer.
        len: usize,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidStream(msg) => write!(f, "invalid TIFF LZW stream: {msg}"),
            Self::OutputOverflow { capacity, required } => {
                write!(
                    f,
                    "TIFF LZW output overflow: buffer {capacity} bytes, need at least {required}"
                )
            }
            Self::MissingEoi => f.write_str("TIFF LZW stream ended without EOI code"),
            Self::OutputTooLarge { len } => {
                write!(
                    f,
                    "TIFF LZW output buffer of {len} bytes exceeds the 4 GiB - 1 limit"
                )
            }
            Self::InputTooLarge { len } => {
                write!(
                    f,
                    "TIFF LZW input of {len} bytes is too large to address by bit"
                )
            }
        }
    }
}

impl core::error::Error for Error {}

const CLEAR_CODE: u16 = 256;
const EOI_CODE: u16 = 257;
const FIRST_CODE: u16 = 258;
const MAX_TABLE: usize = 4096;

/// Overflow-safe MSB-first bit cursor over a byte slice of length `src_len`.
///
/// Tracks absolute bit position in `u64` so 32-bit / `wasm32` inputs `>= 512 MiB` never
/// overflow `usize` when computing `src_len * 8` or advancing the bit position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BitCursor {
    bit_pos: u64,
    src_bits: u64,
}

impl BitCursor {
    #[inline(always)]
    fn new(src_len: usize) -> Option<Self> {
        let src_bits = u64::try_from(src_len).ok()?.checked_mul(8)?;
        Some(Self {
            bit_pos: 0,
            src_bits,
        })
    }

    #[inline(always)]
    fn byte_pos(self) -> usize {
        (self.bit_pos >> 3) as usize
    }

    #[inline(always)]
    fn bit_off(self) -> u32 {
        (self.bit_pos & 7) as u32
    }

    /// True when at least 8 full bytes remain from `self.byte_pos()`, safe for an unaligned
    /// `u64` load at `src_ptr.add(self.byte_pos())`.
    #[inline(always)]
    fn has_fast_chunk(self, src_len: usize) -> bool {
        (self.bit_pos >> 3).saturating_add(8) <= src_len as u64
    }

    /// True when at least `code_bits` remain before `src_bits`.
    #[inline(always)]
    fn has_bits(self, code_bits: u32) -> bool {
        self.bit_pos.saturating_add(u64::from(code_bits)) <= self.src_bits
    }

    #[inline(always)]
    fn advance(&mut self, bits: u32) {
        self.bit_pos += u64::from(bits);
    }
}

struct DictionaryCursor {
    next_code: u16,
    code_bits: u32,
    max_code: u16,
}

impl DictionaryCursor {
    fn reset() -> Self {
        Self {
            next_code: FIRST_CODE,
            code_bits: 9,
            max_code: (1 << 9) - 1,
        }
    }

    #[inline(always)]
    fn insert<const GROW_WIDTH: bool, T>(&mut self, entries: &mut [T; MAX_TABLE], entry: T) {
        entries[self.next_code as usize] = entry;
        self.next_code += 1;
        if GROW_WIDTH && self.next_code == self.max_code && self.code_bits < 12 {
            self.code_bits += 1;
            self.max_code = (1 << self.code_bits) - 1;
        }
    }
}

#[inline(always)]
const fn extend_entry(prev: u64, suffix: u8, offset: usize) -> u64 {
    let len = prev >> 48;
    if len < 6 {
        (prev + (1 << 48)) | ((suffix as u64) << (len * 8))
    } else {
        ((len + 1) << 48) | ((offset as u64) << 16) | (prev & 0xff)
    }
}

/// Store the `len <= 6` low bytes of `value` at `out_pos`, keeping the following bytes,
/// and advance `ahead` to describe `out[out_pos + len..][..8]`.
///
/// # Safety
/// `out_len - out_pos >= 16`, `1 <= len <= 6`, and `ahead` holds `out[out_pos..][..8]`.
#[inline(always)]
unsafe fn store_short(out_ptr: *mut u8, out_pos: usize, value: u64, len: usize, ahead: &mut u64) {
    let shift = (len * 8) as u32;
    let mask = (1u64 << shift) - 1;
    // SAFETY: Caller guarantees 16 writable bytes at `out_ptr.add(out_pos)`.
    unsafe {
        (out_ptr.add(out_pos) as *mut u64)
            .write_unaligned(((value & mask) | (*ahead & !mask)).to_le());
        let next = u64::from_le((out_ptr.add(out_pos + 8) as *const u64).read_unaligned());
        *ahead = (*ahead >> shift) | (next << (64 - shift));
    }
}

/// # Safety
/// `src` must have eight readable bytes and `bit_off` must be in 0..=7.
#[inline(always)]
unsafe fn read_batch_12(src: *const u8, bit_off: u32) -> [u16; 4] {
    // SAFETY: The caller guarantees eight readable bytes, with no alignment requirement.
    let aligned = u64::from_be_bytes(unsafe { src.cast::<[u8; 8]>().read_unaligned() }) << bit_off;
    [
        (aligned >> 52) as u16,
        ((aligned >> 40) & 0xFFF) as u16,
        ((aligned >> 28) & 0xFFF) as u16,
        ((aligned >> 16) & 0xFFF) as u16,
    ]
}

/// Read a `code_bits`-wide big-endian LZW code from the tail of `src_ptr[..src_len]`.
///
/// # Safety
/// `src_ptr` must be valid for reads of `src_len` bytes, `bits.src_bits` must equal
/// `(src_len as u64) * 8`, and `code_bits` must be in `9..=12`.
#[inline(always)]
unsafe fn read_code_slow(
    src_ptr: *const u8,
    src_len: usize,
    bits: &mut BitCursor,
    code_bits: u32,
) -> Option<u16> {
    if !bits.has_bits(code_bits) {
        return None;
    }
    let byte_pos = bits.byte_pos();
    let bit_off = bits.bit_off();
    let mut chunk: u64 = 0;
    let avail = (src_len - byte_pos).min(8);
    for k in 0..avail {
        // SAFETY: `k < avail <= src_len - byte_pos`, so `byte_pos + k < src_len`.
        chunk |= (unsafe { *src_ptr.add(byte_pos + k) } as u64) << (56 - k * 8);
    }
    bits.advance(code_bits);
    Some(((chunk << bit_off) >> (64 - code_bits)) as u16)
}

/// Reusable flat-table state for high-throughput MSB-first TIFF LZW decoding.
///
/// For libtiff compatibility, even strict decoding accepts a leading literal
/// without `CLEAR` (256). Once entry 4095 is defined, the decoder keeps using
/// the full 12-bit dictionary without adding entries until the next `CLEAR`.
///
/// Compact 8-byte dictionary entries (`[u64; 4096]` = 32 KiB, 100% L1d-resident on Zen 4 & M5):
/// - Bits `48..64`: decoded string length (`1..=4096`).
/// - If `len <= 6`: bits `0..48` hold the exact 1..6 decoded bytes inline (little-endian),
///   emitted with a single unaligned 8-byte store (zero loads from `out`, zero prefix chasing).
/// - If `len > 6`: bits `0..8` hold `first_byte`, bits `16..48` hold the `u32` byte offset in `out`
///   where this string was previously written, emitted via a linear non-overlapping copy.
/// - In both cases, `entry as u8` is always `first_byte`.
///
/// The decoder is a plain value (not thread-local): create one per thread, or reuse one across
/// strips and tiles. Decoding never allocates.
#[derive(Clone)]
pub struct LzwDecoder {
    entries: [u64; MAX_TABLE],
    #[cfg(kani)]
    prefix: Option<kani_proofs::Prefix>,
    #[cfg(kani)]
    fast_long_kwkwk: bool,
    #[cfg(kani)]
    fast_long_normal: bool,
}

impl fmt::Debug for LzwDecoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LzwDecoder").finish_non_exhaustive()
    }
}

impl LzwDecoder {
    /// Create a reusable decoder with all 256 literal entries initialised.
    #[must_use]
    pub const fn new() -> Self {
        let mut entries = [0u64; MAX_TABLE];
        let mut i = 0;
        while i < 256 {
            entries[i] = (1u64 << 48) | (i as u64);
            i += 1;
        }
        Self {
            entries,
            #[cfg(kani)]
            prefix: None,
            #[cfg(kani)]
            fast_long_kwkwk: false,
            #[cfg(kani)]
            fast_long_normal: false,
        }
    }

    /// Decode a prefix of a TIFF MSB-first (early-change) LZW stream into `out`.
    ///
    /// Stops at the first of: `out` is full, an `EOI` code, or the end of `src`. A stream
    /// without `EOI` is accepted. Returns the number of bytes `n` written; `out[n..]` is left
    /// untouched, on success and on error.
    ///
    /// # Short output
    ///
    /// `Ok(n)` with `n < out.len()` is **not** an error here: it means the stream ended (via
    /// `EOI` or running out of input) after `n` bytes. Compare `n` with the expected size if
    /// you need a full buffer. Bytes of `out` at index `n` and beyond keep their previous
    /// contents (the decoder never zeroes or scribbles on the tail, even though it uses
    /// 8-byte stores internally).
    ///
    /// # Errors
    ///
    /// [`Error::InvalidStream`] for malformed data, [`Error::OutputTooLarge`] if
    /// `out.len() > u32::MAX`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use tifflzw::LzwDecoder;
    /// // Codes (9 bits): CLEAR, 'A', 'B', EOI
    /// let stream = [0x80, 0x10, 0x48, 0x50, 0x10];
    /// let mut out = [0xEEu8; 4];
    /// let n = LzwDecoder::new().decode_prefix(&stream, &mut out).unwrap();
    /// assert_eq!((n, &out[..n]), (2, &b"AB"[..]));
    /// assert_eq!(out[2], 0xEE); // tail untouched
    /// ```
    #[inline]
    pub fn decode_prefix(&mut self, src: &[u8], out: &mut [u8]) -> Result<usize, Error> {
        self.decode_impl::<true, true>(src, out)
    }

    /// Decode a complete TIFF MSB-first (early-change) LZW stream into `out`.
    ///
    /// The stream must end with an `EOI` code: returns [`Error::MissingEoi`] if `src` ends
    /// (or is truncated) before `EOI`, and [`Error::OutputOverflow`] if the decoded data does
    /// not fit in `out`. Returns the number of bytes `n` written; `out[n..]` is left untouched,
    /// on success and on error.
    ///
    /// `Ok(n)` may still be smaller than `out.len()` when `EOI` arrives early; check `n`
    /// if the output size is known. [`Error::OutputTooLarge`] is returned if
    /// `out.len() > u32::MAX`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use tifflzw::{Error, LzwDecoder};
    /// let stream = [0x80, 0x10, 0x48, 0x50, 0x10];
    /// let mut out = [0u8; 8];
    /// assert_eq!(LzwDecoder::new().decode(&stream, &mut out), Ok(2));
    /// // Truncated before EOI:
    /// assert_eq!(
    ///     LzwDecoder::new().decode(&stream[..4], &mut out),
    ///     Err(Error::MissingEoi)
    /// );
    /// ```
    #[inline]
    pub fn decode(&mut self, src: &[u8], out: &mut [u8]) -> Result<usize, Error> {
        self.decode_impl::<false, false>(src, out)
    }

    /// Decode the entire stream in one pass, accepting input exhaustion without EOI.
    ///
    /// As in [`Self::decode_complete`], malformed codes and output overflow are errors,
    /// even after the buffer fills. A partial final code is ignored. Check the returned
    /// length against the expected size because truncation can look like a missing EOI.
    #[inline]
    pub fn decode_complete_tolerant(&mut self, src: &[u8], out: &mut [u8]) -> Result<usize, Error> {
        self.decode_impl::<false, true>(src, out)
    }

    /// Alias for [`Self::decode`].
    #[inline]
    pub fn decode_complete(&mut self, src: &[u8], out: &mut [u8]) -> Result<usize, Error> {
        self.decode(src, out)
    }

    /// Alias for [`Self::decode`].
    ///
    /// Requires an `EOI` code and rejects output that does not fit in `out`.
    ///
    /// ```
    /// # use tifflzw::LzwDecoder;
    /// let stream = [0x80, 0x10, 0x48, 0x50, 0x10];
    /// let mut out = [0u8; 2];
    /// assert_eq!(LzwDecoder::new().decode_strict(&stream, &mut out), Ok(2));
    /// assert_eq!(&out, b"AB");
    /// ```
    #[inline]
    pub fn decode_strict(&mut self, src: &[u8], out: &mut [u8]) -> Result<usize, Error> {
        self.decode(src, out)
    }

    #[inline(never)]
    fn decode_impl<const ALLOW_PREFIX: bool, const ALLOW_MISSING_EOI: bool>(
        &mut self,
        src: &[u8],
        out: &mut [u8],
    ) -> Result<usize, Error> {
        let src_len = src.len();
        let src_ptr = src.as_ptr();
        let mut bits = BitCursor::new(src_len).ok_or(Error::InputTooLarge { len: src_len })?;

        let out_len = out.len();
        if u32::try_from(out_len).is_err() {
            return Err(Error::OutputTooLarge { len: out_len });
        }
        let excess = |got| {
            if ALLOW_PREFIX {
                Ok(out_len)
            } else {
                Err(Error::OutputOverflow {
                    capacity: out_len,
                    required: got,
                })
            }
        };
        let out_ptr = out.as_mut_ptr();

        let mut out_pos: usize = 0;

        // Original contents of `out[out_pos..out_pos + 8]`, valid whenever `out_len - out_pos >= 16`.
        // Short phrases are emitted with one 8-byte store; merging these bytes into the store's
        // tail means nothing at or past `out_pos` is ever modified, so `out[n..]` is preserved.
        // Tracking them in a register (instead of re-reading `out`) avoids a load that partially
        // overlaps the previous store, which would defeat store-to-load forwarding.
        let mut ahead: u64 = 0;
        macro_rules! reload_ahead {
            () => {
                if out_len - out_pos >= 8 {
                    // SAFETY: `out_len - out_pos >= 8` guarantees 8 readable bytes at `out_ptr.add(out_pos)`.
                    ahead = u64::from_le(unsafe {
                        (out_ptr.add(out_pos) as *const u64).read_unaligned()
                    });
                }
            };
        }
        let mut cursor = DictionaryCursor::reset();
        let mut prev_out_pos: usize = 0;
        // Every phrase has a positive packed length, so zero means awaiting a literal.
        let mut prev_entry: u64 = 0;

        #[cfg(kani)]
        if let Some(prefix) = self.prefix.take() {
            cursor.next_code = prefix.next_code;
            prev_entry = self.entries[(cursor.next_code - 1) as usize];
            prev_out_pos = prefix.prev_out_pos;
            out_pos = prefix.out_pos;
        }
        reload_ahead!();

        let entries = &mut self.entries;

        // The 12-bit batch has a fixed code width and can skip dictionary insertion once full.
        macro_rules! emit_normal {
            ($code:expr, insert: $insert_table:expr, grow_width: $variable_width:expr) => {{
                // SAFETY: Caller verified `$code < cursor.next_code <= MAX_TABLE == entries.len()`.
                let entry = unsafe { *entries.get_unchecked($code as usize) };
                let len = (entry >> 48) as usize;
                let first = entry as u8;
                let mut refresh = true;
                if len <= 6 {
                    if out_len - out_pos >= 16 {
                        // SAFETY: `out_len - out_pos >= 16`, `1 <= len <= 6`, and `ahead` is valid.
                        unsafe { store_short(out_ptr, out_pos, entry, len, &mut ahead) };
                        refresh = false;
                    } else {
                        let avail = (out_len - out_pos).min(len);
                        let bytes = entry.to_le_bytes();
                        // SAFETY: `avail <= len <= 6 <= 8` and `out_pos + avail <= out_len`; `bytes` is on the stack so ranges do not overlap.
                        unsafe {
                            core::ptr::copy_nonoverlapping(
                                bytes.as_ptr(),
                                out_ptr.add(out_pos),
                                avail,
                            );
                        }
                        if avail < len {
                            return excess(out_pos.saturating_add(len));
                        }
                    }
                } else if out_len - out_pos >= len {
                    let off = ((entry >> 16) & 0xFFFF_FFFF) as usize;
                    #[cfg(kani)]
                    assert!(off + len <= out_pos && out_pos + len <= out_len);
                    // SAFETY: Dictionary entry `off..off+len` was previously written before `out_pos` (non-overlapping) and `out_pos + len <= out_len`.
                    unsafe {
                        core::ptr::copy_nonoverlapping(
                            out_ptr.add(off),
                            out_ptr.add(out_pos),
                            len,
                        );
                    }
                } else {
                    let avail = out_len - out_pos;
                    let off = ((entry >> 16) & 0xFFFF_FFFF) as usize;
                    #[cfg(kani)]
                    assert!(off + avail <= out_pos && out_pos + avail <= out_len);
                    // SAFETY: Dictionary entry `off..off+avail` was previously written before `out_pos` (non-overlapping) and `out_pos + avail == out_len`.
                    unsafe {
                        core::ptr::copy_nonoverlapping(
                            out_ptr.add(off),
                            out_ptr.add(out_pos),
                            avail,
                        );
                    }
                    return excess(out_pos.saturating_add(len));
                }
                if $insert_table && (cursor.next_code as usize) < MAX_TABLE {
                    let new_entry = extend_entry(prev_entry, first, prev_out_pos);
                    cursor.insert::<$variable_width, _>(entries, new_entry);
                }
                prev_out_pos = out_pos;
                prev_entry = entry;
                out_pos += len;
                if refresh {
                    reload_ahead!();
                }
            }};
        }

        // Fast inner loop: guaranteed `byte_pos + 8 <= src_len` and `out_len - out_pos >= 16`
        // so bit reading is completely branchless and inline 8-byte stores need zero bounds checks.
        // Crucially, literals `0..256` and dictionary entries `258..cursor.next_code` share the EXACT
        // same `entries[code]` fast path, eliminating the 50/50 unpredictable `code < 256` branch
        // misprediction storm on high-entropy `LZW_P1` blocks!
        'main: while bits.has_fast_chunk(src_len) && out_len - out_pos >= 16 {
            // Specialized 4-code 12-bit batch fast path: 4 * 12 + (<=7) = 55 <= 64 bits, so a
            // single `u64::from_be_bytes` load feeds 4 codes with zero refill branches, constant
            // shifts, and no `cursor.code_bits` growth checks.
            if cursor.code_bits == 12 && prev_entry != 0 {
                while bits.has_fast_chunk(src_len) && out_len - out_pos >= 40 {
                    let byte_pos = bits.byte_pos();
                    let bit_off = bits.bit_off();
                    // SAFETY: has_fast_chunk guarantees eight readable bytes.
                    let [c0, c1, c2, c3] = unsafe { read_batch_12(src_ptr.add(byte_pos), bit_off) };

                    if c0 < cursor.next_code
                        && (c0 & !1) != CLEAR_CODE
                        && c1 < cursor.next_code
                        && (c1 & !1) != CLEAR_CODE
                        && c2 < cursor.next_code
                        && (c2 & !1) != CLEAR_CODE
                        && c3 < cursor.next_code
                        && (c3 & !1) != CLEAR_CODE
                    {
                        if (cursor.next_code as usize) == MAX_TABLE {
                            emit_normal!(c0, insert: false, grow_width: false);
                            emit_normal!(c1, insert: false, grow_width: false);
                            emit_normal!(c2, insert: false, grow_width: false);
                            emit_normal!(c3, insert: false, grow_width: false);
                        } else {
                            emit_normal!(c0, insert: true, grow_width: false);
                            emit_normal!(c1, insert: true, grow_width: false);
                            emit_normal!(c2, insert: true, grow_width: false);
                            emit_normal!(c3, insert: true, grow_width: false);
                        }
                        bits.advance(48);
                        continue;
                    }
                    break;
                }
                if !bits.has_fast_chunk(src_len) || out_len - out_pos < 16 {
                    break 'main;
                }
            }

            let byte_pos = bits.byte_pos();
            let bit_off = bits.bit_off();
            // SAFETY: Loop guard ensures `byte_pos + 8 <= src_len`, so 8 readable bytes exist at `src_ptr.add(byte_pos)`.
            let chunk = u64::from_be_bytes(unsafe {
                (src_ptr.add(byte_pos) as *const [u8; 8]).read_unaligned()
            });
            let code = ((chunk << bit_off) >> (64 - cursor.code_bits)) as u16;
            bits.advance(cursor.code_bits);

            if code < cursor.next_code && (code & !1) != CLEAR_CODE {
                #[cfg(kani)]
                {
                    // Record dispatch before a partial copy can return early.
                    self.fast_long_normal |= (entries[code as usize] >> 48) > 6;
                }
                emit_normal!(code, insert: prev_entry != 0, grow_width: true);
                continue;
            }

            if code == CLEAR_CODE {
                cursor = DictionaryCursor::reset();
                prev_entry = 0;
                continue;
            }

            if code == EOI_CODE {
                return Ok(out_pos);
            }

            if prev_entry == 0 {
                return Err(Error::InvalidStream(
                    "first code after CLEAR must be literal",
                ));
            }
            if code == cursor.next_code {
                let first = prev_entry as u8;
                let prev_len = prev_entry >> 48;
                let new_len = (prev_len as usize) + 1;
                let new_entry = extend_entry(prev_entry, first, out_pos);

                let short = new_len <= 6;
                if short {
                    // SAFETY: Main loop guard guarantees `out_len - out_pos >= 16`, `1 <= new_len <= 6`, and `ahead` is valid.
                    unsafe { store_short(out_ptr, out_pos, new_entry, new_len, &mut ahead) };
                } else if out_len - out_pos >= new_len {
                    #[cfg(kani)]
                    {
                        self.fast_long_kwkwk = true;
                        assert!(prev_out_pos + prev_len as usize <= out_pos);
                        assert!(out_pos + new_len <= out_len);
                    }
                    // SAFETY: `prev_out_pos + prev_len <= out_pos` (non-overlapping) and `out_pos + prev_len + 1 <= out_len`.
                    unsafe {
                        core::ptr::copy_nonoverlapping(
                            out_ptr.add(prev_out_pos),
                            out_ptr.add(out_pos),
                            prev_len as usize,
                        );
                        *out_ptr.add(out_pos + prev_len as usize) = first;
                    }
                } else {
                    let avail = out_len - out_pos;
                    let copy_prev = avail.min(prev_len as usize);
                    #[cfg(kani)]
                    {
                        self.fast_long_kwkwk = true;
                        assert!(prev_out_pos + copy_prev <= out_pos && out_pos + avail <= out_len);
                    }
                    // SAFETY: `prev_out_pos + copy_prev <= out_pos` (non-overlapping) and `out_pos + avail == out_len`.
                    unsafe {
                        core::ptr::copy_nonoverlapping(
                            out_ptr.add(prev_out_pos),
                            out_ptr.add(out_pos),
                            copy_prev,
                        );
                        if avail > prev_len as usize {
                            *out_ptr.add(out_pos + prev_len as usize) = first;
                        }
                    }
                    return excess(out_pos.saturating_add(new_len));
                }

                if (cursor.next_code as usize) < MAX_TABLE {
                    cursor.insert::<true, _>(entries, new_entry);
                }
                prev_out_pos = out_pos;
                prev_entry = new_entry;
                out_pos += new_len;
                if !short {
                    reload_ahead!();
                }
                continue;
            }

            return Err(Error::InvalidStream("out-of-range LZW code"));
        }

        // Tail loop (last <= 8 input bytes or last <= 16 output bytes)
        while bits.has_bits(cursor.code_bits) && (!ALLOW_PREFIX || out_pos < out_len) {
            // SAFETY: `src_ptr` is valid for `src_len` bytes and `cursor.code_bits` is in `9..=12`.
            let Some(code) =
                (unsafe { read_code_slow(src_ptr, src_len, &mut bits, cursor.code_bits) })
            else {
                break;
            };
            if code == EOI_CODE {
                return Ok(out_pos);
            }
            if code == CLEAR_CODE {
                cursor = DictionaryCursor::reset();
                prev_entry = 0;
                continue;
            }
            if prev_entry == 0 && code >= 256 {
                return Err(Error::InvalidStream(
                    "first code after CLEAR must be literal",
                ));
            }
            if code < cursor.next_code {
                emit_normal!(code, insert: prev_entry != 0, grow_width: true);
            } else if code == cursor.next_code {
                let first = prev_entry as u8;
                let prev_len = prev_entry >> 48;
                let new_len = (prev_len as usize) + 1;
                let avail = (out_len - out_pos).min(new_len);
                let copy_prev = avail.min(prev_len as usize);
                #[cfg(kani)]
                assert!(prev_out_pos + copy_prev <= out_pos && out_pos + avail <= out_len);
                // SAFETY: `prev_out_pos + copy_prev <= out_pos` (non-overlapping) and `out_pos + avail <= out_len`.
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        out_ptr.add(prev_out_pos),
                        out_ptr.add(out_pos),
                        copy_prev,
                    );
                    if avail > prev_len as usize {
                        *out_ptr.add(out_pos + prev_len as usize) = first;
                    }
                }
                if avail < new_len {
                    return excess(out_pos.saturating_add(new_len));
                }
                let new_entry = extend_entry(prev_entry, first, out_pos);
                if (cursor.next_code as usize) < MAX_TABLE {
                    cursor.insert::<true, _>(entries, new_entry);
                }
                prev_out_pos = out_pos;
                prev_entry = new_entry;
                out_pos += new_len;
                reload_ahead!();
            } else {
                return Err(Error::InvalidStream("out-of-range LZW code"));
            }
        }

        // Input exhausted (or `out` full in prefix mode) without `EOI`.
        if ALLOW_MISSING_EOI {
            Ok(out_pos)
        } else {
            Err(Error::MissingEoi)
        }
    }
}

/// One-shot strict decode using a temporary [`LzwDecoder`].
///
/// Equivalent to [`LzwDecoder::decode`]: `src` must end with an `EOI` code
/// ([`Error::MissingEoi`] otherwise) and the output must fit in `out`
/// ([`Error::OutputOverflow`] otherwise). Returns the number of bytes written; `Ok(n)` with
/// `n < out.len()` is possible if `EOI` arrives early, and `out[n..]` is left untouched.
///
/// This builds a 32 KiB decoder on the stack per call; reuse an [`LzwDecoder`] when
/// decoding many strips. For lenient decoding use [`LzwDecoder::decode_prefix`].
///
/// ```
/// let stream = [0x80, 0x10, 0x48, 0x50, 0x10];
/// let mut out = [0u8; 2];
/// assert_eq!(tifflzw::decode(&stream, &mut out), Ok(2));
/// assert_eq!(&out, b"AB");
/// ```
pub fn decode(src: &[u8], out: &mut [u8]) -> Result<usize, Error> {
    LzwDecoder::new().decode(src, out)
}

impl Default for LzwDecoder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests;
