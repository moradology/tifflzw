import Std

namespace TifflzwProofs.Lzw

abbrev Word := BitVec 64

/-! Little-endian output. Bit zero is the low bit of the first byte at out_pos. -/

def shortMask (len : Nat) : Word := (1#64 <<< (8 * len)) - 1#64

theorem shortMask_bit (len i : Nat) (lo : 1 ≤ len) (hi : len ≤ 6) (h : i < 64) :
    (shortMask len).getLsbD i = decide (i < 8 * len) := by
  have mask : shortMask len = BitVec.setWidth 64 (BitVec.allOnes (8 * len)) := by
    have casesLen : len = 1 ∨ len = 2 ∨ len = 3 ∨ len = 4 ∨ len = 5 ∨ len = 6 := by omega
    rcases casesLen with rfl | rfl | rfl | rfl | rfl | rfl <;> decide
  rw [mask, BitVec.getLsbD_setWidth, BitVec.getLsbD_allOnes]
  simp [h]

theorem store_short (value ahead : Word) (len i : Nat)
    (lo : 1 ≤ len) (hi : len ≤ 6) (h : i < 64) :
    ((value &&& shortMask len) ||| (ahead &&& ~~~(shortMask len))).getLsbD i =
      if i < 8 * len then value.getLsbD i else ahead.getLsbD i := by
  rw [BitVec.getLsbD_or, BitVec.getLsbD_and, BitVec.getLsbD_and, BitVec.getLsbD_not,
      shortMask_bit len i lo hi h]
  by_cases low : i < 8 * len <;> simp [low, h]

theorem advance_ahead (ahead nextWord : Word) (len i : Nat)
    (lo : 1 ≤ len) (hi : len ≤ 6) (h : i < 64) :
    (0 < 8 * len ∧ 8 * len < 64) ∧
    ((ahead >>> (8 * len)) ||| (nextWord <<< (64 - 8 * len))).getLsbD i =
      if i < 64 - 8 * len then ahead.getLsbD (8 * len + i)
      else nextWord.getLsbD (i - (64 - 8 * len)) := by
  refine ⟨by omega, ?_⟩
  rw [BitVec.getLsbD_or, BitVec.getLsbD_ushiftRight, BitVec.getLsbD_shiftLeft]
  by_cases low : i < 64 - 8 * len
  · simp [h, low]
  · rw [BitVec.getLsbD_of_ge ahead (8 * len + i) (by omega)]
    simp [h, low]

/-! Big-endian input. The specification indexes both the code and the original
chunk from the most significant bit, before alignment. -/

def Slice12 (chunk : Word) (start : Nat) (code : Word) : Prop :=
  start + 12 ≤ 64 ∧ code.toNat < 4096 ∧ ∀ j : Nat, j < 12 →
    code.getLsbD (11 - j) = chunk.getLsbD (63 - (start + j))

theorem aligned_bit (chunk : Word) (bitOff base j : Nat)
    (hoff : bitOff ≤ 7) (hb : 16 ≤ base) (ht : base ≤ 52) (hj : j < 12) :
    ((chunk <<< bitOff) >>> base).getLsbD (11 - j) =
      chunk.getLsbD (63 - (bitOff + (52 - base) + j)) := by
  rw [BitVec.getLsbD_ushiftRight, BitVec.getLsbD_shiftLeft]
  have top : base + (11 - j) < 64 := by omega
  have bottom : ¬ base + (11 - j) < bitOff := by omega
  have index : base + (11 - j) - bitOff = 63 - (bitOff + (52 - base) + j) := by omega
  simp [top, bottom, index]

theorem masked_slice (chunk : Word) (bitOff base : Nat)
    (hoff : bitOff ≤ 7) (hb : 16 ≤ base) (ht : base ≤ 52) :
    Slice12 chunk (bitOff + (52 - base)) (((chunk <<< bitOff) >>> base) &&& 0xFFF#64) := by
  refine ⟨by omega, ?_, ?_⟩
  · rw [BitVec.toNat_and]
    exact Nat.lt_of_le_of_lt Nat.and_le_right (by decide)
  · intro j hj
    have mask : (0xFFF#64).getLsbD (11 - j) = true := by
      rw [show 0xFFF#64 = BitVec.setWidth 64 (BitVec.allOnes 12) by decide,
          BitVec.getLsbD_setWidth, BitVec.getLsbD_allOnes]
      simp [show 11 - j < 64 by omega, show 11 - j < 12 by omega]
    rw [BitVec.getLsbD_and, mask, Bool.and_true]
    exact aligned_bit chunk bitOff base j hoff hb ht hj

theorem batch (chunk : Word) (bitOff : Nat) (hoff : bitOff ≤ 7) :
    let aligned := chunk <<< bitOff
    (4 * 12 + bitOff ≤ 55 ∧ 55 ≤ (64 : Nat)) ∧
    Slice12 chunk bitOff (aligned >>> 52) ∧
    Slice12 chunk (bitOff + 12) ((aligned >>> 40) &&& 0xFFF#64) ∧
    Slice12 chunk (bitOff + 24) ((aligned >>> 28) &&& 0xFFF#64) ∧
    Slice12 chunk (bitOff + 36) ((aligned >>> 16) &&& 0xFFF#64) := by
  refine ⟨by omega, ⟨by omega, ?_, ?_⟩, masked_slice chunk bitOff 40 hoff (by decide) (by decide),
    masked_slice chunk bitOff 28 hoff (by decide) (by decide),
    masked_slice chunk bitOff 16 hoff (by decide) (by decide)⟩
  · exact BitVec.toNat_ushiftRight_lt (chunk <<< bitOff) 52 (by decide)
  · intro j hj
    exact aligned_bit chunk bitOff 52 j hoff (by decide) (by decide) hj

theorem batch_space (capacity pos a b c d : Nat) (room : capacity - pos ≥ 40)
    (ha : 1 ≤ a ∧ a ≤ 6) (hb : 1 ≤ b ∧ b ≤ 6)
    (hc : 1 ≤ c ∧ c ≤ 6) (hd : 1 ≤ d ∧ d ≤ 6) :
    capacity - pos ≥ 16 ∧ capacity - (pos + a) ≥ 16 ∧
    capacity - (pos + a + b) ≥ 16 ∧ capacity - (pos + a + b + c) ≥ 16 ∧
    capacity - (pos + a + b + c + d) ≥ 16 := by
  omega

/-! Dictionary state after CLEAR. max_code is derived from the width. The
fixed-width batch only runs at width 12, where the growth test is false. -/

structure DictionaryCursor where
  nextCode : Nat
  codeBits : Nat

def reset : DictionaryCursor := ⟨258, 9⟩

-- Called only when nextCode < 4096.
def insert (c : DictionaryCursor) : DictionaryCursor :=
  let n := c.nextCode + 1
  ⟨n, if n = (1 <<< c.codeBits) - 1 ∧ c.codeBits < 12 then c.codeBits + 1
      else c.codeBits⟩

def Width (c : DictionaryCursor) : Prop :=
  (c.codeBits = 9 ∧ 258 ≤ c.nextCode ∧ c.nextCode < 511) ∨
  (c.codeBits = 10 ∧ 511 ≤ c.nextCode ∧ c.nextCode < 1023) ∨
  (c.codeBits = 11 ∧ 1023 ≤ c.nextCode ∧ c.nextCode < 2047) ∨
  (c.codeBits = 12 ∧ 2047 ≤ c.nextCode ∧ c.nextCode ≤ 4096)

theorem insert_width (c : DictionaryCursor) (hw : Width c) (room : c.nextCode < 4096) :
    Width (insert c) := by
  unfold Width at hw ⊢
  rcases hw with ⟨h, lo, hi⟩ | ⟨h, lo, hi⟩ | ⟨h, lo, hi⟩ | ⟨h, lo, hi⟩
  · simp only [insert, h, show ((1 : Nat) <<< 9) - 1 = 511 by decide]
    split <;> omega
  · simp only [insert, h, show ((1 : Nat) <<< 10) - 1 = 1023 by decide]
    split <;> omega
  · simp only [insert, h, show ((1 : Nat) <<< 11) - 1 = 2047 by decide]
    split <;> omega
  · simp only [insert, h]
    split <;> omega

-- Only the length and (for non-inline strings) offset fields are observed.
structure Entry where
  len : Nat
  off : Nat

def extendEntry (prev : Entry) (offset : Nat) : Entry :=
  ⟨prev.len + 1, if prev.len < 6 then 0 else offset⟩

abbrev Table := Nat → Entry

def put (t : Table) (slot : Nat) (e : Entry) : Table :=
  fun k => if k = slot then e else t k

def Active (c : DictionaryCursor) (k : Nat) : Prop :=
  k < 256 ∨ (258 ≤ k ∧ k < c.nextCode)

structure DecoderState where
  prevCode : Option Nat
  prevOutPos : Nat
  outPos : Nat
  cursor : DictionaryCursor
  table : Table

-- CLEAR forgets all nonliteral entries and preserves the output position.
def cleared (pos : Nat) : DecoderState :=
  ⟨none, pos, pos, reset, fun _ => ⟨1, 0⟩⟩

-- Histories record completed phrases. A truncated copy ends decoding.
inductive History : DecoderState → Prop where
  | initial : History (cleared 0)
  | clearCode {s} (prior : History s) : History (cleared s.outPos)
  | literal {pos} (prior : History (cleared pos)) (code : Nat) (lit : code < 256) :
      History ⟨some code, pos, pos + 1, reset, fun _ => ⟨1, 0⟩⟩
  | normal {s} (prior : History s) (p code : Nat) (prev : s.prevCode = some p)
      (current : Active s.cursor code) (room : s.cursor.nextCode < 4096) :
      History ⟨some code, s.outPos, s.outPos + (s.table code).len, insert s.cursor,
        put s.table s.cursor.nextCode (extendEntry (s.table p) s.prevOutPos)⟩
  | kwkwk {s} (prior : History s) (p code : Nat) (prev : s.prevCode = some p)
      (special : code = s.cursor.nextCode) (fits : code < 4096) :
      History ⟨some code, s.outPos, s.outPos + ((s.table p).len + 1), insert s.cursor,
        put s.table s.cursor.nextCode (extendEntry (s.table p) s.outPos)⟩
  | full {s} (prior : History s) (code : Nat) (prev : s.prevCode ≠ none)
      (current : Active s.cursor code) (frozen : s.cursor.nextCode = 4096) :
      History ⟨some code, s.outPos, s.outPos + (s.table code).len, s.cursor, s.table⟩

-- A literal has length one. Each insertion can increase the maximum by one.
def Valid (c : DictionaryCursor) (pos : Nat) (t : Table) : Prop :=
  ∀ k, Active c k →
    1 ≤ (t k).len ∧ (t k).len + 257 ≤ c.nextCode ∧
    (6 < (t k).len → (t k).off + (t k).len ≤ pos)

theorem insert_valid {c : DictionaryCursor} {pos : Nat} {t : Table}
    (valid : Valid c pos t) (p offset endPos : Nat) (prev : Active c p)
    (forward : pos ≤ endPos) (written : offset + ((t p).len + 1) ≤ endPos) :
    Valid (insert c) endPos (put t c.nextCode (extendEntry (t p) offset)) := by
  intro k active
  by_cases fresh : k = c.nextCode
  · obtain ⟨_, bound, _⟩ := valid p prev
    have lookup : put t c.nextCode (extendEntry (t p) offset) k =
        extendEntry (t p) offset := by simp [put, fresh]
    rw [lookup]
    simp only [extendEntry, insert]
    refine ⟨by omega, by omega, ?_⟩
    intro long
    simpa [show ¬ (t p).len < 6 by omega] using written
  · have old : Active c k := by
      unfold Active at active ⊢
      simp only [insert] at active
      omega
    obtain ⟨lo, bound, span⟩ := valid k old
    have lookup : put t c.nextCode (extendEntry (t p) offset) k = t k := by simp [put, fresh]
    simp only [lookup, insert]
    exact ⟨lo, by omega, fun long => Nat.le_trans (span long) forward⟩

def Previous (s : DecoderState) : Prop :=
  ∀ p, s.prevCode = some p →
    Active s.cursor p ∧ s.prevOutPos + (s.table p).len = s.outPos

theorem cleared_invariant (pos : Nat) :
    Width (cleared pos).cursor ∧ Valid (cleared pos).cursor pos (cleared pos).table ∧
    Previous (cleared pos) := by
  have width : Width reset := Or.inl ⟨rfl, by decide, by decide⟩
  refine ⟨width, ?_, ?_⟩
  · intro k _
    simp [cleared, reset]
  · intro p h
    cases h

theorem invariant {s : DecoderState} (history : History s) :
    Width s.cursor ∧ Valid s.cursor s.outPos s.table ∧ Previous s := by
  induction history with
  | initial => exact cleared_invariant 0
  | @clearCode s _ _ => exact cleared_invariant s.outPos
  | @literal pos _ code lit _ =>
    obtain ⟨width, valid, _⟩ := cleared_invariant (pos + 1)
    refine ⟨width, valid, ?_⟩
    intro p h
    change some code = some p at h
    have eq := Option.some.inj h
    subst p
    exact ⟨Or.inl lit, rfl⟩
  | @normal s _ p code prev current room ih =>
    obtain ⟨width, valid, previous⟩ := ih
    obtain ⟨active, span⟩ := previous p prev
    have positive := (valid code current).1
    refine ⟨insert_width _ width room,
      insert_valid valid p s.prevOutPos (s.outPos + (s.table code).len) active
        (by omega) (by omega), ?_⟩
    intro k h
    change some code = some k at h
    have eq := Option.some.inj h
    subst k
    unfold Width at width
    unfold Active at current
    have old : code ≠ s.cursor.nextCode := by omega
    constructor
    · change Active (insert s.cursor) code
      unfold Active
      simp only [insert]
      omega
    · simp [put, old]
  | @kwkwk s _ p code prev special fits ih =>
    obtain ⟨width, valid, previous⟩ := ih
    have active := (previous p prev).1
    subst code
    refine ⟨insert_width _ width fits,
      insert_valid valid p s.outPos (s.outPos + ((s.table p).len + 1)) active
        (by omega) (by omega), ?_⟩
    intro k h
    change some s.cursor.nextCode = some k at h
    have eq := Option.some.inj h
    subst k
    constructor
    · unfold Width at width
      exact Or.inr ⟨by omega, Nat.lt_succ_self _⟩
    · simp [put, extendEntry]
  | @full s _ code _ current _ ih =>
    refine ⟨ih.1, ?_, ?_⟩
    · intro k active
      obtain ⟨lo, bound, span⟩ := ih.2.1 k active
      exact ⟨lo, bound, fun long => Nat.le_trans (span long) (Nat.le_add_right _ _)⟩
    · intro k h
      change some code = some k at h
      have eq := Option.some.inj h
      subst k
      exact ⟨current, rfl⟩

theorem cursor_bounds {s : DecoderState} (history : History s) :
    258 ≤ s.cursor.nextCode ∧ s.cursor.nextCode ≤ 4096 ∧
    9 ≤ s.cursor.codeBits ∧ s.cursor.codeBits ≤ 12 ∧
    ∀ code : Nat, code < s.cursor.nextCode → code < 4096 := by
  have hw := (invariant history).1
  unfold Width at hw
  refine ⟨by omega, by omega, by omega, by omega, ?_⟩
  intro code lt
  omega

theorem entry_bounds {s : DecoderState} (history : History s)
    (code : Nat) (active : Active s.cursor code) :
    1 ≤ (s.table code).len ∧ (s.table code).len ≤ 4096 ∧
    (6 < (s.table code).len → (s.table code).off + (s.table code).len ≤ s.outPos) := by
  obtain ⟨lo, bound, span⟩ := (invariant history).2.1 code active
  have limit := (cursor_bounds history).2.1
  exact ⟨lo, by omega, span⟩

/-- Both full and truncated normal copies end before the destination starts. -/
theorem emit_normal_copy {s : DecoderState} (history : History s)
    (code avail : Nat) (active : Active s.cursor code) (long : 6 < (s.table code).len) :
    (s.table code).off + min avail (s.table code).len ≤ s.outPos := by
  have span := (entry_bounds history code active).2.2 long
  omega

/-- KwKwK copies the previous phrase. The suffix is a separate byte write. -/
theorem kwkwk_copy {s : DecoderState} (history : History s)
    (code p avail : Nat) (prev : s.prevCode = some p)
    (special : code = s.cursor.nextCode) (fits : code < 4096) :
    s.prevOutPos + min avail (s.table p).len ≤ s.outPos ∧
    (extendEntry (s.table p) s.outPos).len ≤ 4096 := by
  obtain ⟨_, valid, previous⟩ := invariant history
  obtain ⟨active, span⟩ := previous p prev
  have bound := (valid p active).2.1
  simp only [extendEntry]
  omega

end TifflzwProofs.Lzw
