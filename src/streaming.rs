use super::{CLEAR_CODE, DictionaryCursor, EOI_CODE, Error, FIRST_CODE, MAX_TABLE};

/// Why [`StreamingDecoder::push`] stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Status {
    /// All supplied input was consumed. Supply more bytes or call [`StreamingDecoder::finish`].
    NeedInput,
    /// The output filled. Resume with fresh space and any unconsumed input.
    NeedOutput,
    /// EOI was consumed. Bytes following its final byte remain unconsumed.
    EndOfStream,
}

/// Counts for a single successful [`StreamingDecoder::push`] call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// Bytes taken from the input, including any bits buffered for the next code.
    pub consumed: usize,
    /// Bytes produced at the start of the output slice.
    pub written: usize,
    /// Reason for returning.
    pub status: Status,
}

/// How to handle input exhaustion at the end of a stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum EoiPolicy {
    /// Require an explicit end-of-information code.
    Strict,
    /// Accept a missing EOI, ignoring any partial final code.
    Tolerant,
}

// Four bytes per phrase. Prefix links always point to older codes within this
// CLEAR epoch. The cached first byte lets us insert before expanding, even for KwKwK.
#[derive(Clone, Copy, Default)]
struct Entry {
    prefix: u16,
    suffix: u8,
    first: u8,
}

// Direct-mapped by code. Hits refer only to complete phrases written by
// this push since the last CLEAR. Collisions just cost a longer prefix walk.
#[derive(Clone, Copy, Default)]
struct CachedPhrase {
    code: u16,
    start: usize,
    len: u16,
}

const CACHE_SIZE: usize = 64;
const PREFIX_DISTANCE: usize = 16;

/// Incremental TIFF LZW decoder with about 20 KiB of inline storage.
///
/// The dictionary owns its history. Output may be modified or discarded after
/// every call. Use [`crate::LzwDecoder`] for faster whole-block decoding.
pub struct StreamingDecoder {
    entries: [Entry; MAX_TABLE],
    cursor: DictionaryCursor,
    previous: Option<u16>,
    bits: u32,
    available: u32,
    phrase: [u8; MAX_TABLE],
    start: usize,
    total: usize,
    ended: bool,
}

impl Default for StreamingDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamingDecoder {
    /// Create a decoder ready for the first byte of a strip or tile.
    pub fn new() -> Self {
        let mut entries = [Entry::default(); MAX_TABLE];
        for (i, entry) in entries[..256].iter_mut().enumerate() {
            entry.first = i as u8;
        }
        Self {
            entries,
            cursor: DictionaryCursor::reset(),
            previous: None,
            bits: 0,
            available: 0,
            phrase: [0; MAX_TABLE],
            start: MAX_TABLE,
            total: 0,
            ended: false,
        }
    }

    /// Discard buffered input and output and begin a new independent stream.
    pub fn reset(&mut self) {
        self.cursor = DictionaryCursor::reset();
        self.previous = None;
        self.bits = 0;
        self.available = 0;
        self.start = MAX_TABLE;
        self.total = 0;
        self.ended = false;
    }

    /// Decode until input runs out, output fills, or EOI is encountered.
    ///
    /// Advance input by exactly [`Progress::consumed`]. Pending phrase bytes
    /// can be drained even with empty input. A nonempty output stops exactly
    /// when full, without inspecting later codes. To validate an exact size,
    /// push the remaining input with empty output: [`Status::NeedOutput`] then
    /// means more decoded bytes exist. After EOI, further calls return
    /// [`Status::EndOfStream`] with zero counts until [`Self::reset`].
    ///
    /// On [`Error::InvalidStream`], discard the current result and reset before reuse.
    pub fn push(&mut self, input: &[u8], output: &mut [u8]) -> Result<Progress, Error> {
        let mut cache = [CachedPhrase::default(); CACHE_SIZE];
        let mut consumed = 0;
        let mut written = 0;
        let status = loop {
            if self.ended {
                break Status::EndOfStream;
            }
            if self.start < MAX_TABLE {
                let n = (MAX_TABLE - self.start).min(output.len() - written);
                output[written..written + n]
                    .copy_from_slice(&self.phrase[self.start..self.start + n]);
                self.start += n;
                written += n;
                if written == output.len() {
                    break Status::NeedOutput;
                }
            }

            // Keep only the low 'available' bits logically live. Reading just
            // enough bytes for one code leaves at most seven bits after it.
            let width = self.cursor.code_bits;
            while self.available < width && consumed < input.len() {
                self.bits = (self.bits << 8) | u32::from(input[consumed]);
                self.available += 8;
                consumed += 1;
            }
            if self.available < width {
                break Status::NeedInput;
            }
            self.available -= width;
            let code = ((self.bits >> self.available) & ((1 << width) - 1)) as u16;
            match code {
                EOI_CODE => self.ended = true,
                CLEAR_CODE => {
                    cache.fill(CachedPhrase::default());
                    self.cursor = DictionaryCursor::reset();
                    self.previous = None;
                }
                _ => {
                    self.update_dictionary(code)?;
                    if code < CLEAR_CODE && written < output.len() {
                        output[written] = code as u8;
                        written += 1;
                        if written == output.len() {
                            break Status::NeedOutput;
                        }
                    } else {
                        self.expand(code, &output[..written], &mut cache);
                    }
                }
            }
        };
        self.total = self.total.saturating_add(written);
        Ok(Progress {
            consumed,
            written,
            status,
        })
    }

    fn update_dictionary(&mut self, code: u16) -> Result<(), Error> {
        if let Some(prefix) = self.previous {
            let next = self.cursor.next_code;
            if code > next {
                return Err(Error::InvalidStream("out-of-range LZW code"));
            }
            if (next as usize) < MAX_TABLE {
                let first = self.entries[prefix as usize].first;
                let suffix = if code == next {
                    first
                } else {
                    self.entries[code as usize].first
                };
                self.cursor.insert::<true, _>(
                    &mut self.entries,
                    Entry {
                        prefix,
                        suffix,
                        first,
                    },
                );
            }
        } else if code >= FIRST_CODE {
            return Err(Error::InvalidStream(
                "first code after CLEAR must be literal",
            ));
        }
        self.previous = Some(code);
        Ok(())
    }

    fn expand(&mut self, code: u16, history: &[u8], cache: &mut [CachedPhrase; CACHE_SIZE]) {
        // Build backwards so the pending suffix is contiguous. At most
        // MAX_TABLE - FIRST_CODE links plus one literal fit in a phrase.
        let mut link = code;
        let mut ancestor = 0;
        while link >= FIRST_CODE {
            let hit = cache[link as usize % CACHE_SIZE];
            if hit.code == link {
                let end = self.start;
                self.start -= usize::from(hit.len);
                self.phrase[self.start..end]
                    .copy_from_slice(&history[hit.start..hit.start + usize::from(hit.len)]);
                break;
            }
            let entry = self.entries[link as usize];
            self.start -= 1;
            self.phrase[self.start] = entry.suffix;
            link = entry.prefix;
            if self.start == MAX_TABLE - PREFIX_DISTANCE {
                ancestor = link;
            }
        }
        if link < FIRST_CODE {
            self.start -= 1;
            self.phrase[self.start] = link as u8;
        }
        // After a window boundary, related phrases may share a long prefix
        // without extending one another. Keep a second entry a few links
        // back so those siblings can also skip most of the walk.
        let len = MAX_TABLE - self.start;
        if ancestor >= FIRST_CODE {
            cache[ancestor as usize % CACHE_SIZE] = CachedPhrase {
                code: ancestor,
                start: history.len(),
                len: (len - PREFIX_DISTANCE) as u16,
            };
        }
        // The next code is read only after the pending phrase drains.
        cache[code as usize % CACHE_SIZE] = CachedPhrase {
            code,
            start: history.len(),
            len: len as u16,
        };
    }

    /// Check termination after passing all input and draining pending output.
    ///
    /// Pending bytes yield [`Error::OutputOverflow`] under either policy, with
    /// cumulative counts saturated at `usize::MAX`. Strict mode returns
    /// [`Error::MissingEoi`] unless EOI was consumed. This check does not reset
    /// the decoder or inspect input the caller has yet to supply.
    pub fn finish(&mut self, policy: EoiPolicy) -> Result<(), Error> {
        if self.start < MAX_TABLE {
            return Err(Error::OutputOverflow {
                capacity: self.total,
                required: self.total.saturating_add(MAX_TABLE - self.start),
            });
        }
        if !self.ended && policy == EoiPolicy::Strict {
            return Err(Error::MissingEoi);
        }
        Ok(())
    }
}
