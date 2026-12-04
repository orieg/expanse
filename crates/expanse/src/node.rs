//! Phase 3: cache-line-native node layouts.
//!
//! Every node type is sized to exactly one (64 B) or two (128 B) cache
//! lines — or, for the uncompressed branch, a flat 4 KiB page — and aligned
//! to [`CACHE_LINE`], so a single node traversal never straddles an
//! unplanned line boundary. Layout invariants are enforced at compile time
//! with `size_of`/`align_of`/`offset_of` const assertions (the Phase 3
//! gate).
//!
//! "Node type" is meant strictly here, and the distinction became a
//! soundness boundary in `alloc.rs`: the six `#[repr(C, align(64))]`
//! structs below are allocated at [`CACHE_LINE`] because their pointers
//! are cast from raw allocations. **Linear leaves are not among them** —
//! they are packed byte storage addressed by computed offset, with no
//! struct declaration and no alignment requirement beyond `u64`, and are
//! allocated at the weaker `RAW_ALIGN`. Adding an `align(64)` declaration
//! to a type means checking it is allocated via `alloc_node`, not
//! `alloc_bytes`.
//!
//! The 16-byte [`Edge`] — the original literature's "Judy Pointer" (JP);
//! the compat-layer name is reserved for `expanse-capi` — follows the
//! published Judy IV word layout: word 0 is the child pointer (or immediate key payload), word 1 packs a
//! 7-byte auxiliary field plus the 1-byte type tag. The auxiliary field is
//! **level-split**: for a child at level `L`, its low `L` bytes hold
//! `pop0` (subtree population minus one — a level-`L` subtree holds at most
//! `256^L` keys, so `L` bytes always suffice) and the remaining high bytes
//! hold the narrow-pointer *decode* bytes. This is why no branch header
//! needs a wide population field.
//!
//! Linear-branch geometry note: the naive "8-byte header + 4 edges" 64-byte
//! branch is arithmetically impossible (8 + 4×16 = 72 > 64). The exact
//! one-line form is a 16-byte header + 3 edges ([`BranchL3`]); the two-line
//! form is the same header + 7 edges ([`BranchL7`]). The 16-byte header also
//! reserves the version counter the Phase 7 OCC read protocol needs.
//!
//! Linear *leaves* are variable-length allocations (packed key remainders
//! plus, for maps, a parallel value array); their concrete layout lands
//! with the allocator in Phase 5.

use crate::bits::Bitmap256;
use crate::types::{BRANCH_FANOUT, BRANCH_L3_CAP, BRANCH_L7_CAP, CACHE_LINE, EdgeTag, EdgeType};
use core::sync::atomic::{
    AtomicPtr, AtomicU32, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};

/// Word 0 of an edge: a child-node pointer, or 8 of the up-to-15 immediate
/// key-payload bytes.
#[derive(Clone, Copy)]
#[repr(C)]
union Word0 {
    ptr: *mut u8,
    imm: [u8; 8],
}

/// The uniform 16-byte tagged edge descriptor of the trie (known as a
/// "Judy Pointer" / JP in the original literature).
///
/// ```text
/// offset  0: word 0   8 B  child pointer, or immediate key bytes
/// offset  8: aux      7 B  level-split: low L bytes pop0, high bytes decode
/// offset 15: tag      1 B  type tag (see types::EdgeTag)
/// ```
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Edge {
    w0: Word0,
    aux: [u8; 7],
    tag: u8,
}

/// `Edge` as the two words a published copy stores (#1086): word 0 as a
/// pointer, then the `aux`/tag word.
#[derive(Clone, Copy)]
#[repr(C)]
struct EdgeWords {
    w0: *mut u8,
    aux: u64,
}

#[cfg(all(target_pointer_width = "64", feature = "std"))]
const _: () = {
    assert!(size_of::<EdgeWords>() == size_of::<Edge>());
    assert!(align_of::<EdgeWords>() == align_of::<Edge>());
    assert!(core::mem::offset_of!(EdgeWords, aux) == core::mem::offset_of!(Edge, aux));
};

/// Precomputed bitmasks for low `level` bytes (1..=7).
const POP0_MASKS: [u64; 8] = [
    0,
    0x0000_0000_0000_00FF,
    0x0000_0000_0000_FFFF,
    0x0000_0000_00FF_FFFF,
    0x0000_0000_FFFF_FFFF,
    0x0000_00FF_FFFF_FFFF,
    0x0000_FFFF_FFFF_FFFF,
    0x00FF_FFFF_FFFF_FFFF,
];

impl Edge {
    /// The null edge: empty subexpanse.
    pub const NULL: Self = Self {
        w0: Word0 { imm: [0; 8] },
        aux: [0; 7],
        tag: EdgeType::Null as u8,
    };

    /// Builds an edge referring to a child node.
    #[inline]
    #[must_use]
    pub const fn new_node(ptr: *mut u8, tag: u8) -> Self {
        Self {
            w0: Word0 { ptr },
            aux: [0; 7],
            tag,
        }
    }

    /// Builds a 1-key set-flavor immediate edge.
    #[inline]
    #[must_use]
    pub const fn new_immed_single_set(kb: u8, key: u64) -> Self {
        Self {
            w0: Word0 {
                imm: key.to_le_bytes(),
            },
            aux: [0; 7],
            tag: kb << 4,
        }
    }

    /// Builds a 1-key map-flavor immediate edge.
    #[inline(always)]
    #[must_use]
    pub const fn new_immed_single_map(kb: u8, key: u64, val: u64) -> Self {
        let k_bytes = key.to_le_bytes();
        Self {
            w0: Word0 {
                imm: val.to_le_bytes(),
            },
            aux: [
                k_bytes[0], k_bytes[1], k_bytes[2], k_bytes[3], k_bytes[4], k_bytes[5], k_bytes[6],
            ],
            tag: kb << 4,
        }
    }

    /// The raw tag byte.
    #[inline]
    #[must_use]
    pub const fn tag_byte(&self) -> u8 {
        self.tag
    }

    /// The decoded tag, if the byte is a valid encoding.
    #[inline]
    #[must_use]
    pub const fn tag(&self) -> Option<EdgeTag> {
        EdgeTag::from_u8(self.tag)
    }

    /// Overwrites the tag byte.
    #[inline]
    pub const fn set_tag(&mut self, tag: u8) {
        self.tag = tag;
    }

    /// True for the null edge.
    #[inline]
    #[must_use]
    pub const fn is_null(&self) -> bool {
        self.tag == EdgeType::Null as u8
    }

    /// The child-node pointer of a pointer-carrying edge.
    ///
    /// Any 8 bytes are a valid `*mut u8` *value*, so this read is always
    /// defined; but the result carries provenance (and may be dereferenced)
    /// only for edges built with [`Self::new_node`] — which is the only way
    /// pointer-tagged edges are constructed.
    #[inline]
    #[must_use]
    pub fn node_ptr(&self) -> *mut u8 {
        // SAFETY: reading the `ptr` view of the union; every bit pattern is
        // a valid raw-pointer value (validity does not require provenance).
        unsafe { self.w0.ptr }
    }

    /// The 8 word-0 payload bytes of an immediate edge.
    ///
    /// Callers must only use this on immediate-tagged edges (which are built
    /// via [`Self::set_imm_bytes`], so word 0 holds plain bytes, never a
    /// pointer whose bytes would carry provenance).
    #[inline]
    #[must_use]
    pub fn imm_bytes(&self) -> [u8; 8] {
        debug_assert!(matches!(self.tag(), Some(EdgeTag::Immed(_))));
        // SAFETY: reading the `imm` view of the union; immediate edges store
        // plain bytes in word 0.
        unsafe { self.w0.imm }
    }

    /// Stores immediate key-payload bytes into word 0.
    #[inline]
    pub const fn set_imm_bytes(&mut self, bytes: [u8; 8]) {
        self.w0 = Word0 { imm: bytes };
    }

    /// The full 16-byte immediate payload (word 0 followed by the 7 aux
    /// bytes and 1 byte of padding) of a set-flavor immediate edge, which packs
    /// its keys across both regions. Sized to 16 bytes for safe 128-bit SIMD/word loads.
    #[inline]
    #[must_use]
    pub fn imm_payload(&self) -> [u8; 16] {
        let mut out = [0u8; 16];
        let w0 = self.imm_bytes();
        out[..8].copy_from_slice(&w0);
        out[8..15].copy_from_slice(&self.aux);
        out
    }

    /// The 7 aux bytes, where map-flavor immediate edges pack their keys
    /// (word 0 holds the value, or the value-array pointer, instead).
    #[inline]
    #[must_use]
    pub const fn aux_bytes(&self) -> &[u8; 7] {
        &self.aux
    }

    /// Writes the aux bytes wholesale (immediate-edge key storage).
    #[inline]
    pub const fn set_aux_bytes(&mut self, bytes: [u8; 7]) {
        self.aux = bytes;
    }

    /// Clears one aux byte (used when a narrow pointer's top decode digit
    /// is consumed by a wrapping branch).
    #[inline]
    pub(crate) const fn clear_aux_byte(&mut self, i: usize) {
        self.aux[i] = 0;
    }
    /// Subtree population minus one, for a child at `level` (1..=7): reads
    /// the low `level` bytes of the aux field (little-endian).
    #[inline(always)]
    #[must_use]
    pub fn pop0(&self, level: u8) -> u64 {
        debug_assert!((1..=7).contains(&level));
        self.aux_word() & POP0_MASKS[level as usize]
    }

    /// Word 0 read as a little-endian 64-bit word.
    #[inline(always)]
    pub(crate) fn word0(&self) -> u64 {
        // SAFETY: the read takes its provenance from the whole `Edge`,
        // stays inside the 16-byte object, and is 8-byte aligned.
        unsafe { (&raw const *self).cast::<u64>().read() }
    }

    /// The `aux` bytes and the tag byte read as one little-endian word:
    /// `aux[0]` is the low byte, `tag` the high byte.
    ///
    /// `Edge` is `repr(C)` and 8-byte aligned (word 0 is a union over a
    /// pointer), with `aux` at offset 8 and `tag` at 15 — both
    /// const-asserted at the bottom of this file — so the pair is exactly
    /// the second 64-bit word of the struct.
    #[inline(always)]
    pub(crate) fn aux_word(&self) -> u64 {
        // SAFETY: the read takes its provenance from the whole `Edge`
        // (not from the `aux` field alone), stays inside the 16-byte
        // object, and is 8-byte aligned by the struct's own alignment.
        unsafe { (&raw const *self).cast::<u64>().add(1).read() }
    }

    /// The edge as two words: word 0 as a pointer, so a child pointer keeps
    /// its provenance (an immediate's bytes come back as an address-only
    /// pointer), and the `aux`/tag word. What a published copy of an edge
    /// stores, and what [`Self::from_words`] rebuilds it from (#1086). A
    /// transmute rather than two reads through `&self`, so an edge held in
    /// registers is not spilled to memory to be split.
    #[inline(always)]
    pub(crate) fn as_words(&self) -> (*mut u8, u64) {
        // SAFETY: `EdgeWords` has `Edge`'s size, alignment and field offsets
        // (const-asserted below), and every bit pattern is valid for both.
        let w: EdgeWords = unsafe { core::mem::transmute(*self) };
        (w.w0, w.aux)
    }

    /// Rebuilds an edge from the two words [`Self::as_words`] returns.
    #[inline(always)]
    pub(crate) fn from_words(w0: *mut u8, aux: u64) -> Self {
        // SAFETY: as in `as_words`.
        unsafe { core::mem::transmute(EdgeWords { w0, aux }) }
    }

    /// Writes the `aux`/tag word read by [`Self::aux_word`].
    #[inline(always)]
    fn set_aux_word(&mut self, w: u64) {
        // SAFETY: as in `aux_word`; same object, same offset, same
        // alignment, and `Edge` has no padding to invalidate.
        unsafe { (&raw mut *self).cast::<u64>().add(1).write(w) };
    }

    /// Stores `pop0` for a child at `level` (1..=7) into the low `level`
    /// aux bytes. `pop0` must fit in `level` bytes (a level-`level` subtree
    /// holds at most `256^level` keys).
    #[inline(always)]
    pub fn set_pop0(&mut self, level: u8, pop0: u64) {
        debug_assert!((1..=7).contains(&level));
        debug_assert!(level == 7 || pop0 < 1u64 << (level as u32 * 8));
        // Masked read-modify-write of the same word `pop0` reads, so the
        // decode bytes above `level` and the tag byte are preserved.
        let mask = POP0_MASKS[level as usize];
        let w = self.aux_word();
        self.set_aux_word((w & !mask) | (pop0 & mask));
    }

    /// [`Self::set_pop0`] on the edge at `this`, through the raw pointer
    /// (#1086): the shared paths store to edges other threads copy, and a
    /// `&mut Edge` would assert that no one else reads them meanwhile. The
    /// same masked store of the `aux` word; word 0 is not touched.
    ///
    /// # Safety
    ///
    /// `this` points to a live edge whose node this thread holds locked or
    /// otherwise writes exclusively.
    #[cfg(feature = "std")]
    #[inline(always)]
    pub(crate) unsafe fn set_pop0_at(this: *mut Self, level: u8, pop0: u64) {
        debug_assert!((1..=7).contains(&level));
        debug_assert!(level == 7 || pop0 < 1u64 << (level as u32 * 8));
        let mask = POP0_MASKS[level as usize];
        // SAFETY: caller contract; the `aux` word is the edge's second
        // 8-aligned word, as `aux_word` reads it. Readers load it as an
        // atomic word (`Self::load_at::<true>`), so it is stored as one.
        unsafe {
            let a = AtomicU64::from_ptr(this.cast::<u64>().add(1));
            a.store((a.load(Relaxed) & !mask) | (pop0 & mask), Relaxed);
        }
    }

    /// The edge at `p`. `OCC = false` is a plain read; `OCC = true` is the
    /// shared form (#1086, class 1): word 0 loaded with `Acquire`, then the
    /// `aux`/tag word. A writer that publishes a node by storing an edge
    /// ([`Self::store_at`]) stores word 0 last with `Release`, so a reader
    /// that loads the new word 0 sees the node's initialising stores.
    ///
    /// # Safety
    ///
    /// `p` points to a live, 16-aligned edge; with `OCC = true` it carries
    /// write permission (from a node or root pointer, never from `&Edge`),
    /// since the loads form atomic references.
    #[inline(always)]
    pub(crate) unsafe fn load_at<const OCC: bool>(p: *const Self) -> Self {
        if !OCC {
            // SAFETY: caller contract.
            return unsafe { p.read() };
        }
        // SAFETY: caller contract; the two 8-aligned words of the edge.
        unsafe {
            let w = p.cast::<u64>().cast_mut();
            let w0 = AtomicPtr::from_ptr(w.cast::<*mut u8>()).load(Acquire);
            let aux = AtomicU64::from_ptr(w.add(1)).load(Relaxed);
            Self::from_words(w0, aux)
        }
    }

    /// Stores `e` at `p`. `OCC = true` stores the `aux`/tag word, then word
    /// 0 with `Release` (see [`Self::load_at`]).
    ///
    /// # Safety
    ///
    /// As [`Self::load_at`], and the caller is the edge's one writer.
    #[inline(always)]
    pub(crate) unsafe fn store_at<const OCC: bool>(p: *mut Self, e: Self) {
        if !OCC {
            // SAFETY: caller contract.
            unsafe { p.write(e) };
            return;
        }
        let (w0, aux) = e.as_words();
        // SAFETY: caller contract; the two 8-aligned words of the edge.
        unsafe {
            let w = p.cast::<u64>();
            AtomicU64::from_ptr(w.add(1)).store(aux, Relaxed);
            AtomicPtr::from_ptr(w.cast::<*mut u8>()).store(w0, Release);
        }
    }

    /// [`Self::word0`] of the edge at `this`, read through the raw pointer.
    ///
    /// # Safety
    ///
    /// `this` points to a live edge.
    #[cfg(feature = "std")]
    #[inline(always)]
    pub(crate) unsafe fn word0_at(this: *const Self) -> u64 {
        // SAFETY: caller contract; word 0 as the atomic word the shared
        // paths store it as (`Self::store_at::<true>`).
        unsafe { AtomicU64::from_ptr(this.cast::<u64>().cast_mut()).load(Acquire) }
    }

    /// The narrow-pointer decode bytes for a child at `level`: the high
    /// `7 - level` aux bytes. `decode[0]` is the byte nearest the child's
    /// level; unused when the edge skips no levels.
    #[inline]
    #[must_use]
    pub fn decode_bytes(&self, level: u8) -> &[u8] {
        debug_assert!((1..=7).contains(&level));
        &self.aux[level as usize..]
    }

    /// Writes `bytes` into the decode region for a child at `level`.
    /// `bytes.len()` must be at most `7 - level`.
    #[inline]
    pub fn set_decode_bytes(&mut self, level: u8, bytes: &[u8]) {
        debug_assert!((1..=7).contains(&level));
        self.aux[level as usize..level as usize + bytes.len()].copy_from_slice(bytes);
    }
}

impl Default for Edge {
    fn default() -> Self {
        Self::NULL
    }
}

impl core::fmt::Debug for Edge {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Edge")
            .field("tag", &format_args!("{:#04x}", self.tag))
            .field("aux", &self.aux)
            .finish_non_exhaustive()
    }
}

/// Common 16-byte header of linear branches: OCC version counter, child
/// count, 16-bit presence bloom filter, and the sorted digit array.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct BranchHeader {
    /// OCC version counter (odd = mutation in progress). A plain `u32` in the
    /// layout; once published it is stored through `occ::version_cell`'s atomic view.
    pub version: u32,
    /// Number of populated child edges.
    pub num: u8,
    /// The node's own level. Behind a narrow pointer this sits below the
    /// slot level; the edge's decode bytes name the skipped digits.
    pub level: u8,
    /// 16-bit presence filter: bit `(digit & 0x0F)` is set for every present child.
    pub presence: u16,
    /// Sorted decode digits of the populated children; slot 7 is unused
    /// padding so the array is directly searchable as one 64-bit word.
    pub digits: [u8; 8],
}

impl BranchHeader {
    /// An empty header (version 0, no children) at `level`.
    #[must_use]
    pub const fn new(level: u8) -> Self {
        Self {
            version: 0,
            num: 0,
            level,
            presence: 0,
            digits: [0; 8],
        }
    }

    /// Records `digit` in the 16-bit presence filter.
    #[inline(always)]
    pub fn add_presence(&mut self, digit: u8) {
        self.presence |= 1u16 << (digit & 0x0F);
    }

    /// Rebuilds the 16-bit presence filter from active `num` digits.
    #[inline(always)]
    pub fn refresh_presence(&mut self) {
        let mut mask = 0u16;
        let num = self.num as usize;
        let mut i = 0;
        while i < num {
            mask |= 1u16 << (self.digits[i] & 0x0F);
            i += 1;
        }
        self.presence = mask;
    }

    /// Slot of `digit` among the populated children, if present.
    #[inline(always)]
    #[must_use]
    pub fn find(&self, digit: u8) -> Option<usize> {
        if (self.presence & (1u16 << (digit & 0x0F))) == 0 {
            return None;
        }
        let num = self.num as usize;
        crate::bits::find_byte_8(&self.digits, num, digit)
    }

    /// [`Self::find`] on the header at `this`, read by value through the
    /// raw pointer (#1086): the shared paths search a node another thread
    /// may be locking or storing to, and a reference to the header would
    /// assert that nothing else writes its version word meanwhile.
    ///
    /// # Safety
    ///
    /// `this` points to a live header; the caller validates the result.
    #[cfg(all(test, feature = "std"))]
    #[inline(always)]
    #[must_use]
    pub(crate) unsafe fn find_at(this: *const Self, digit: u8) -> Option<usize> {
        // SAFETY: caller contract.
        unsafe { Self::load_at(this) }.find(digit)
    }

    /// The header at `this` as the shared paths read it (#1086, class 1):
    /// the `num`/`level`/`presence` word and the digit word as two atomic
    /// loads, never the `version` word, which other threads lock with an
    /// atomic 32-bit exchange. The copy's `version` is 0.
    ///
    /// Three non-overlapping atomics — `version` (`u32`), meta (`u32`),
    /// digits (`u64`) — so every access to a header location has the same
    /// size on both sides of any race.
    ///
    /// # Safety
    ///
    /// `this` points to a live header, with write permission (see
    /// [`Edge::load_at`]).
    #[inline(always)]
    pub(crate) unsafe fn load_at(this: *const Self) -> Self {
        // SAFETY: caller contract.
        let (meta, digits) = unsafe {
            (
                Self::meta_word(this).load(Relaxed),
                Self::digit_word(this).load(Relaxed),
            )
        };
        Self::from_parts(meta, digits)
    }

    /// Stores the header's `num`, `level`, `presence` and digits from `h`,
    /// leaving `version` alone.
    ///
    /// # Safety
    ///
    /// As [`Self::load_at`], and the caller holds the node's lock.
    #[inline(always)]
    pub(crate) unsafe fn store_at(this: *mut Self, h: Self) {
        let (meta, digits) = h.parts();
        // SAFETY: caller contract.
        unsafe {
            Self::digit_word(this).store(digits, Relaxed);
            Self::meta_word(this).store(meta, Relaxed);
        }
    }

    /// `num`, `level` and `presence` as the one little-endian word at
    /// offset 4, and the digits as the word at offset 8.
    #[inline(always)]
    fn parts(self) -> (u32, u64) {
        (
            u32::from(self.num) | (u32::from(self.level) << 8) | (u32::from(self.presence) << 16),
            u64::from_le_bytes(self.digits),
        )
    }

    #[inline(always)]
    fn from_parts(meta: u32, digits: u64) -> Self {
        Self {
            version: 0,
            num: meta as u8,
            level: (meta >> 8) as u8,
            presence: (meta >> 16) as u16,
            digits: digits.to_le_bytes(),
        }
    }

    /// # Safety
    /// `this` points to a live header with write permission.
    #[inline(always)]
    unsafe fn meta_word<'a>(this: *const Self) -> &'a AtomicU32 {
        // SAFETY: caller contract; `num` heads the 4-aligned word at
        // offset 4 (layout asserted below).
        unsafe { AtomicU32::from_ptr((&raw const (*this).num).cast::<u32>().cast_mut()) }
    }

    /// # Safety
    /// As [`Self::meta_word`].
    #[inline(always)]
    unsafe fn digit_word<'a>(this: *const Self) -> &'a AtomicU64 {
        // SAFETY: caller contract; `digits` is the 8-aligned word at offset 8.
        unsafe { AtomicU64::from_ptr((&raw const (*this).digits).cast::<u64>().cast_mut()) }
    }
}

/// Inserts child `e` under digit `d` into a linear branch of `num`
/// children, in place, for a shared tree (#1086): the header and each moved
/// edge are stored as the atomic words the readers load
/// ([`BranchHeader::store_at`], [`Edge::store_at`]), so the insert forms no
/// reference over the node. `linear_insert_slot` is the unshared form.
///
/// # Safety
///
/// `hdr` and `edges` are the header and edge array of a live linear branch
/// with room for `num + 1` children, whose lock this thread holds.
#[inline(always)]
pub(crate) unsafe fn linear_insert_at_shared(
    hdr: *mut BranchHeader,
    edges: *mut Edge,
    num: usize,
    d: u8,
    e: Edge,
) -> usize {
    // SAFETY: caller contract.
    let mut h = unsafe { BranchHeader::load_at(hdr) };
    let pos = h.digits[..num].iter().position(|&x| x > d).unwrap_or(num);
    let mut i = num;
    while i > pos {
        // SAFETY: `pos < i <= num`, inside the node's edge array.
        unsafe { Edge::store_at::<true>(edges.add(i), Edge::load_at::<true>(edges.add(i - 1))) };
        h.digits[i] = h.digits[i - 1];
        i -= 1;
    }
    h.digits[pos] = d;
    // SAFETY: `pos <= num`, inside the node's edge array.
    unsafe { Edge::store_at::<true>(edges.add(pos), e) };
    h.num += 1;
    h.presence |= 1u16 << (d & 0x0F);
    // SAFETY: caller contract.
    unsafe { BranchHeader::store_at(hdr, h) };
    pos
}

/// `pop_counts[i]` of the `BranchB` at `node`, as the shared paths read it:
/// an atomic 16-bit load, the size its writers store (#1086).
///
/// # Safety
///
/// `node` points to a live `BranchB`, with write permission; `i < 8`.
#[cfg(feature = "std")]
#[inline(always)]
pub(crate) unsafe fn pop_count_at(node: *const BranchB, i: usize) -> usize {
    debug_assert!(i < 8);
    // SAFETY: caller contract.
    unsafe {
        core::sync::atomic::AtomicU16::from_ptr(
            (&raw const (*node).pop_counts)
                .cast::<u16>()
                .add(i)
                .cast_mut(),
        )
        .load(Relaxed) as usize
    }
}

/// Stores `pop_counts[i]` of the `BranchB` at `node` (see [`pop_count_at`]).
///
/// # Safety
///
/// As [`pop_count_at`], and the caller holds the lock that makes it the
/// node's one writer.
#[inline(always)]
pub(crate) unsafe fn set_pop_count_at(node: *mut BranchB, i: usize, v: u16) {
    debug_assert!(i < 8);
    // SAFETY: caller contract.
    unsafe {
        core::sync::atomic::AtomicU16::from_ptr((&raw mut (*node).pop_counts).cast::<u16>().add(i))
            .store(v, Relaxed);
    }
}

/// Moves edges `at..at + n` of `arr` up one place, highest first, each as
/// the atomic words readers load (#1086); the in-place insert into a
/// `BranchB` subarray.
///
/// # Safety
///
/// `arr[at..=at + n]` are live edges of an array whose node this thread
/// holds locked.
#[inline(always)]
pub(crate) unsafe fn edges_shift_up_shared(arr: *mut Edge, at: usize, n: usize) {
    let mut i = at + n;
    while i > at {
        // SAFETY: `at < i <= at + n`, inside the caller's range.
        unsafe { Edge::store_at::<true>(arr.add(i), Edge::load_at::<true>(arr.add(i - 1))) };
        i -= 1;
    }
}

/// Removes child `slot` from a linear branch of `num` children, in place,
/// for a shared tree (#1086): the twin of [`linear_insert_at_shared`] and the
/// shared form of `linear_remove_slot` plus the header's count and presence.
///
/// # Safety
///
/// As [`linear_insert_at_shared`], with `slot < num`.
#[inline(always)]
pub(crate) unsafe fn linear_remove_at_shared(
    hdr: *mut BranchHeader,
    edges: *mut Edge,
    num: usize,
    slot: usize,
) {
    // SAFETY: caller contract.
    let mut h = unsafe { BranchHeader::load_at(hdr) };
    for i in slot..num - 1 {
        // SAFETY: `i + 1 < num`, inside the node's edge array.
        unsafe { Edge::store_at::<true>(edges.add(i), Edge::load_at::<true>(edges.add(i + 1))) };
        h.digits[i] = h.digits[i + 1];
    }
    h.digits[num - 1] = 0;
    // SAFETY: `num - 1` is inside the node's edge array.
    unsafe { Edge::store_at::<true>(edges.add(num - 1), Edge::NULL) };
    h.num -= 1;
    h.refresh_presence();
    // SAFETY: caller contract.
    unsafe { BranchHeader::store_at(hdr, h) };
}

/// Moves edges `at + 1..at + n + 1` of `arr` down one place, lowest first,
/// as atomic words (#1086); the twin of [`edges_shift_up_shared`].
///
/// # Safety
///
/// As [`edges_shift_up_shared`].
#[inline(always)]
pub(crate) unsafe fn edges_shift_down_shared(arr: *mut Edge, at: usize, n: usize) {
    for i in at..at + n {
        // SAFETY: `i + 1 <= at + n`, inside the caller's range.
        unsafe { Edge::store_at::<true>(arr.add(i), Edge::load_at::<true>(arr.add(i + 1))) };
    }
}

/// One-cache-line linear branch: header + up to 3 child edges.
#[derive(Debug)]
#[repr(C, align(64))]
pub struct BranchL3 {
    /// Header (version, count, digits).
    pub hdr: BranchHeader,
    /// Child edges, `hdr.num` of them populated, in digit order.
    pub edges: [Edge; BRANCH_L3_CAP],
}

impl BranchL3 {
    /// An empty branch at `level`.
    #[must_use]
    pub const fn new(level: u8) -> Self {
        Self {
            hdr: BranchHeader::new(level),
            edges: [Edge::NULL; BRANCH_L3_CAP],
        }
    }
}

/// Two-cache-line linear branch: header + up to 7 child edges.
#[derive(Debug)]
#[repr(C, align(64))]
pub struct BranchL7 {
    /// Header (version, count, digits).
    pub hdr: BranchHeader,
    /// Child edges, `hdr.num` of them populated, in digit order.
    pub edges: [Edge; BRANCH_L7_CAP],
}

impl BranchL7 {
    /// An empty branch at `level`.
    #[must_use]
    pub const fn new(level: u8) -> Self {
        Self {
            hdr: BranchHeader::new(level),
            edges: [Edge::NULL; BRANCH_L7_CAP],
        }
    }
}

/// Two-cache-line bitmap branch: 256-bit membership bitmap over eight
/// packed child-edge subarrays (one per 32-digit subexpanse).
///
/// Line 0 holds the bitmap and the first four subarray pointers — a lookup
/// that hits subexpanses 0x00..0x7F touches one line before the child edge.
/// Line 1 holds the remaining pointers, cached per-subexpanse population
/// counts (rank acceleration for `Count`/`ByCount`), and the OCC version.
#[derive(Debug)]
#[repr(C, align(64))]
pub struct BranchB {
    /// Membership bitmap over the 256 possible digits.
    pub bitmap: Bitmap256,
    /// Packed edge subarrays, one per 32-digit subexpanse; null when empty.
    pub subarrays: [*mut Edge; 8],
    /// Cached population count of each subexpanse's subarray.
    pub pop_counts: [u16; 8],
    /// Phase 7 OCC version counter.
    pub version: u32,
    /// The node's own level (see `BranchHeader::level`).
    pub level: u8,
    _pad: [u8; 11],
}

impl BranchB {
    /// An empty branch at `level`.
    #[must_use]
    pub const fn new(level: u8) -> Self {
        Self {
            bitmap: Bitmap256::new(),
            subarrays: [core::ptr::null_mut(); 8],
            pop_counts: [0; 8],
            version: 0,
            level,
            _pad: [0; 11],
        }
    }
}

/// Uncompressed branch: a flat page of 256 child edges, direct-indexed by
/// digit. One header line + 4 KiB of edges; used only above the
/// bitmap-density threshold. The header exists for the Phase 7 per-node
/// OCC version (a `BranchU` never skips, so it carries no level).
#[derive(Debug)]
#[repr(C, align(64))]
pub struct BranchU {
    /// Phase 7 OCC version counter (odd = mutation in progress).
    pub version: u32,
    /// The non-null slots of `edges`, kept exact by every change of a slot
    /// between null and non-null (`ablation-branchu-header-count`, #1202).
    /// On a shared tree it
    /// changes only under this node's version lock or with the writer gate
    /// closed, as the slots do. Reached through [`BranchU::child_count`] and
    /// [`BranchU::set_child_count`] only, so every access has one width.
    /// Absent from the default build, which keeps the pre-#1202 header.
    #[cfg(feature = "ablation-branchu-header-count")]
    child_count: u32,
    /// A lower bound on the non-null slots of `edges` (#1679), for the shared
    /// walks and level 7; below it a plain walk keeps the bound in the edge
    /// ([`BRANCH_U_EDGE_BOUND_BYTE`]). Only a removal that nulls a slot moves
    /// it, so a branch starts at 0 and an insert leaves it a lower bound. A
    /// removal whose bound, one less, stays above the floor skips the count.
    /// Reached through [`BranchU::digits_lower`] and its setter.
    digits_lower: u32,
    #[cfg(feature = "ablation-branchu-header-count")]
    _pad: [u8; 52],
    #[cfg(not(feature = "ablation-branchu-header-count"))]
    _pad: [u8; 56],
    /// One edge per possible digit (null tag = empty subexpanse).
    pub edges: [Edge; BRANCH_FANOUT],
}

impl BranchU {
    /// An empty branch.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            version: 0,
            #[cfg(feature = "ablation-branchu-header-count")]
            child_count: 0,
            digits_lower: 0,
            #[cfg(feature = "ablation-branchu-header-count")]
            _pad: [0; 52],
            #[cfg(not(feature = "ablation-branchu-header-count"))]
            _pad: [0; 56],
            edges: [Edge::NULL; BRANCH_FANOUT],
        }
    }

    /// The branch's child count (see the field).
    ///
    /// # Safety
    /// `b` points to a live `BranchU` and carries write provenance (a node
    /// pointer, never one derived from a shared reference); with `OCC` the
    /// load is atomic, for a count read before the version lock.
    #[cfg(feature = "ablation-branchu-header-count")]
    #[inline(always)]
    pub(crate) unsafe fn child_count<const OCC: bool>(b: *mut BranchU) -> u32 {
        // The shared descents seed their ancestor arrays with null frames
        // and pass only the frames they wrote. A null node here is a caller
        // bug: debug builds panic on it, and release builds read no memory.
        // Feature-only, so the default build pays nothing for the test.
        debug_assert!(!b.is_null(), "BranchU::child_count on a null node");
        if b.is_null() {
            return 0;
        }
        // SAFETY: caller contract; the field is 4-byte aligned in the node.
        unsafe { crate::bits::shared_word::load_u32::<OCC>(&raw mut (*b).child_count) }
    }

    /// Sets the branch's child count.
    ///
    /// # Safety
    /// As [`BranchU::child_count`], and the caller is the branch's one
    /// writer: it holds the version lock, or the writer gate is closed, or
    /// the tree is not shared.
    #[cfg(feature = "ablation-branchu-header-count")]
    #[inline(always)]
    pub(crate) unsafe fn set_child_count<const OCC: bool>(b: *mut BranchU, n: u32) {
        debug_assert!(!b.is_null(), "BranchU::set_child_count on a null node");
        if b.is_null() {
            return;
        }
        // SAFETY: caller contract.
        unsafe { crate::bits::shared_word::store_u32::<OCC>(&raw mut (*b).child_count, n) }
    }

    /// The branch's lower bound on its non-null slots (see the field).
    ///
    /// # Safety
    /// `b` points to a live `BranchU` with write provenance, and the caller
    /// is the branch's one writer: it holds the version lock, or the writer
    /// gate is closed, or the tree is not shared. Readers never load it.
    #[inline(always)]
    pub(crate) unsafe fn digits_lower<const OCC: bool>(b: *mut BranchU) -> u32 {
        // SAFETY: caller contract; the field is 4-byte aligned in the node.
        unsafe { crate::bits::shared_word::load_u32::<OCC>(&raw mut (*b).digits_lower) }
    }

    /// Sets the branch's lower bound on its non-null slots.
    ///
    /// # Safety
    /// As [`BranchU::digits_lower`], and `n` is at most the branch's
    /// non-null slots.
    #[inline(always)]
    pub(crate) unsafe fn set_digits_lower<const OCC: bool>(b: *mut BranchU, n: u32) {
        // SAFETY: caller contract.
        unsafe { crate::bits::shared_word::store_u32::<OCC>(&raw mut (*b).digits_lower, n) }
    }
}

impl Default for BranchU {
    fn default() -> Self {
        Self::new()
    }
}

/// One-cache-line bitmap leaf for key-presence (`ExpanseSet`; compat:
/// Judy1):
/// membership of the final key byte is the bitmap itself.
#[derive(Debug)]
#[repr(C, align(64))]
pub struct LeafBitmap1 {
    /// Membership of each possible final byte.
    pub bitmap: Bitmap256,
    /// Phase 7 OCC version counter.
    pub version: u32,
    _pad: [u8; 28],
}

impl LeafBitmap1 {
    /// An empty leaf.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            bitmap: Bitmap256::new(),
            version: 0,
            _pad: [0; 28],
        }
    }
}

impl Default for LeafBitmap1 {
    fn default() -> Self {
        Self::new()
    }
}

/// Two-cache-line bitmap leaf for maps (`ExpanseMap`; compat: JudyL):
/// the bitmap
/// plus eight value-subarray pointers, one per 32-digit subexpanse; a
/// present key's value slot is found by popcount rank within its subarray.
#[derive(Debug)]
#[repr(C, align(64))]
pub struct LeafBitmapL {
    /// Membership of each possible final byte.
    pub bitmap: Bitmap256,
    /// Packed value subarrays, one per 32-digit subexpanse; null when empty.
    pub values: [*mut u64; 8],
    /// Phase 7 OCC version counter.
    pub version: u32,
    _pad: [u8; 28],
}

impl LeafBitmapL {
    /// An empty leaf.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            bitmap: Bitmap256::new(),
            values: [core::ptr::null_mut(); 8],
            version: 0,
            _pad: [0; 28],
        }
    }
}

impl Default for LeafBitmapL {
    fn default() -> Self {
        Self::new()
    }
}

// ---- Phase 3 gate: layout invariants proven at compile time ----
const _: () = {
    use core::mem::{align_of, offset_of, size_of};
    // The shared header accesses (`BranchHeader::load_at`): `version` is
    // the u32 at 0, `num`/`level`/`presence` the u32 at 4, digits the u64 at 8.
    assert!(offset_of!(BranchHeader, version) == 0);
    assert!(offset_of!(BranchHeader, num) == 4);
    assert!(offset_of!(BranchHeader, level) == 5);
    assert!(offset_of!(BranchHeader, presence) == 6);
    assert!(offset_of!(BranchHeader, digits) == 8);
    assert!(size_of::<BranchHeader>() == 16);

    assert!(size_of::<Edge>() == 16);
    assert!(align_of::<Edge>() == 8);
    assert!(offset_of!(Edge, aux) == 8);
    assert!(offset_of!(Edge, tag) == 15);
    // `Edge::aux_word` reads `aux` + `tag` as one little-endian word, so
    // `aux[0]` must be the low byte. The crate is 64-bit-only already;
    // this widens that gate to endianness.
    assert!(cfg!(target_endian = "little"));

    assert!(size_of::<BranchHeader>() == 16);
    assert!(offset_of!(BranchHeader, digits) == 8);

    assert!(size_of::<BranchL3>() == CACHE_LINE);
    assert!(align_of::<BranchL3>() == CACHE_LINE);
    assert!(offset_of!(BranchL3, edges) == 16);

    assert!(size_of::<BranchL7>() == 2 * CACHE_LINE);
    assert!(align_of::<BranchL7>() == CACHE_LINE);
    assert!(offset_of!(BranchL7, edges) == 16);

    assert!(size_of::<Bitmap256>() == 32);
    assert!(size_of::<BranchB>() == 2 * CACHE_LINE);
    assert!(align_of::<BranchB>() == CACHE_LINE);
    // Line 0: bitmap + first half of the subarray pointers.
    assert!(offset_of!(BranchB, subarrays) == 32);
    // Line 1: second half + rank cache + version.
    assert!(offset_of!(BranchB, pop_counts) == 96);
    assert!(offset_of!(BranchB, version) == 112);

    assert!(size_of::<BranchU>() == 4096 + CACHE_LINE);
    assert!(align_of::<BranchU>() == CACHE_LINE);
    // Header line: the version word, then (under the #1202 ablation) the
    // child count and the removals' lower bound on the same line.
    assert!(offset_of!(BranchU, version) == 0);
    assert!(offset_of!(BranchU, edges) == CACHE_LINE);

    assert!(size_of::<LeafBitmap1>() == CACHE_LINE);
    assert!(size_of::<LeafBitmapL>() == 2 * CACHE_LINE);
    assert!(offset_of!(LeafBitmapL, values) == 32);
};

#[cfg(feature = "ablation-branchu-header-count")]
const _: () = assert!(core::mem::offset_of!(BranchU, child_count) == 4);
#[cfg(feature = "ablation-branchu-header-count")]
const _: () = assert!(core::mem::offset_of!(BranchU, digits_lower) == 8);
#[cfg(not(feature = "ablation-branchu-header-count"))]
const _: () = assert!(core::mem::offset_of!(BranchU, digits_lower) == 4);

impl Edge {
    /// Bit-level equality check (compares word0 and aux_word).
    #[inline(always)]
    #[allow(dead_code)]
    pub(crate) fn bits_eq(&self, other: &Self) -> bool {
        self.word0() == other.word0() && self.aux_word() == other.aux_word()
    }
}

/// The `aux` byte of a `BranchU` edge that holds the plain removal walks'
/// lower bound on the branch's non-null slots (#1679).
///
/// A `BranchU` never skips, so its edge's aux bytes hold `pop0` in the low
/// `L` bytes and nothing above them, `L` the branch's level. At
/// `L <= BRANCH_U_EDGE_BOUND_MAX_LEVEL` the byte is free; at level 7 it is
/// `pop0`'s top byte, and the walks keep [`BranchU::digits_lower`] there.
pub const BRANCH_U_EDGE_BOUND_BYTE: usize = 6;

/// The highest `BranchU` level whose edge carries the bound in
/// [`BRANCH_U_EDGE_BOUND_BYTE`]: one below the level at which `pop0` takes
/// all seven aux bytes.
pub const BRANCH_U_EDGE_BOUND_MAX_LEVEL: u8 = BRANCH_U_EDGE_BOUND_BYTE as u8;

const BRANCH_U_EDGE_BOUND_SHIFT: u32 = 8 * BRANCH_U_EDGE_BOUND_BYTE as u32;

impl Edge {
    /// The plain removal walks' lower bound on the non-null slots of the
    /// `BranchU` this edge points to, for a branch at level
    /// `<= BRANCH_U_EDGE_BOUND_MAX_LEVEL` (#1679).
    ///
    /// Only the plain removal that nulls one of the branch's slots writes it,
    /// in the same store that lowers the edge's `pop0`. Every other edge in
    /// a slot below level 7 keeps the byte 0, and an edge that stops pointing
    /// to a `BranchU` has it cleared ([`crate::mutate::downgrade_u_to_b`]), so
    /// a slot an insert fills, a new branch and a shared tree all leave it a
    /// lower bound. `crate::validate` checks both halves.
    #[inline(always)]
    pub(crate) fn branch_u_bound(&self) -> usize {
        ((self.aux_word() >> BRANCH_U_EDGE_BOUND_SHIFT) & 0xFF) as usize
    }

    /// Lowers this `BranchU` edge's `pop0` and its slot bound
    /// ([`Self::branch_u_bound`]) by one each, in one store of the aux word.
    ///
    /// The caller has removed one key under the branch, which stays
    /// non-empty, so `pop0 >= 1` and neither field borrows from the next.
    #[inline(always)]
    pub(crate) fn branch_u_dec_pop0_and_bound(&mut self, level: u8) {
        debug_assert!((2..=BRANCH_U_EDGE_BOUND_MAX_LEVEL).contains(&level));
        debug_assert!(self.pop0(level) >= 1 && self.branch_u_bound() >= 1);
        let w = self.aux_word();
        self.set_aux_word(w - (1 + (1u64 << BRANCH_U_EDGE_BOUND_SHIFT)));
    }

    /// Lowers this `BranchU` edge's `pop0` by one and sets its slot bound to
    /// `digits`, in one store of the aux word. `digits` is at most the
    /// branch's non-null slots, and at most 255 because a slot was just
    /// nulled.
    #[inline(always)]
    pub(crate) fn branch_u_dec_pop0_set_bound(&mut self, level: u8, digits: usize) {
        debug_assert!((2..=BRANCH_U_EDGE_BOUND_MAX_LEVEL).contains(&level));
        debug_assert!(self.pop0(level) >= 1 && (1..=255).contains(&digits));
        let w = self.aux_word() - 1;
        let mask = 0xFFu64 << BRANCH_U_EDGE_BOUND_SHIFT;
        self.set_aux_word((w & !mask) | ((digits as u64) << BRANCH_U_EDGE_BOUND_SHIFT));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::ImmedType;

    #[test]
    fn null_jp() {
        let jp = Edge::NULL;
        assert!(jp.is_null());
        assert_eq!(jp.tag(), Some(EdgeTag::Structural(EdgeType::Null)));
        assert_eq!(Edge::default().tag_byte(), jp.tag_byte());
    }

    #[test]
    fn node_pointer_roundtrip() {
        let mut backing = BranchL3::new(2);
        let raw = (&raw mut backing).cast::<u8>();
        let jp = Edge::new_node(raw, EdgeType::BranchL3.as_u8());
        assert!(!jp.is_null());
        assert_eq!(jp.node_ptr(), raw);
        assert_eq!(jp.tag(), Some(EdgeTag::Structural(EdgeType::BranchL3)));
    }

    #[test]
    fn imm_bytes_roundtrip() {
        let mut jp = Edge::NULL;
        jp.set_tag(ImmedType::new(2, 3).unwrap().as_u8());
        jp.set_imm_bytes([1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(jp.imm_bytes(), [1, 2, 3, 4, 5, 6, 7, 8]);
    }

    #[test]
    fn pop0_roundtrip_all_levels() {
        for level in 1..=7u8 {
            let max = if level == 7 {
                (1u64 << 56) - 1
            } else {
                (1u64 << (level as u32 * 8)) - 1
            };
            for pop0 in [0u64, 1, max / 2, max] {
                let mut jp = Edge::NULL;
                jp.set_pop0(level, pop0);
                assert_eq!(jp.pop0(level), pop0, "level={level} pop0={pop0}");
            }
        }
    }

    #[test]
    fn pop0_and_decode_do_not_overlap() {
        for level in 1..=6u8 {
            let mut jp = Edge::NULL;
            let max_pop0 = (1u64 << (level as u32 * 8)) - 1;
            jp.set_pop0(level, max_pop0);
            let decode: Vec<u8> = (0..(7 - level)).map(|i| 0xA0 | i).collect();
            jp.set_decode_bytes(level, &decode);
            assert_eq!(jp.pop0(level), max_pop0, "pop0 clobbered at level {level}");
            assert_eq!(jp.decode_bytes(level), &decode[..]);
        }
    }

    #[test]
    fn branch_header_find() {
        let mut hdr = BranchHeader::new(2);
        hdr.digits[..4].copy_from_slice(&[0x03, 0x41, 0x9C, 0xFF]);
        hdr.num = 4;
        hdr.refresh_presence();
        assert_eq!(hdr.find(0x03), Some(0));
        assert_eq!(hdr.find(0x9C), Some(2));
        assert_eq!(hdr.find(0xFF), Some(3));
        assert_eq!(hdr.find(0x42), None);
        hdr.num = 2;
        hdr.refresh_presence();
        assert_eq!(hdr.find(0x9C), None, "count limits the searched digits");
        // Unused slots (zero-filled) must not produce phantom matches.
        let empty = BranchHeader::new(2);
        assert_eq!(empty.find(0x00), None);
    }

    #[test]
    fn empty_nodes() {
        assert!(BranchL3::new(2).edges.iter().all(Edge::is_null));
        assert!(BranchL7::new(2).edges.iter().all(Edge::is_null));
        assert!(BranchU::new().edges.iter().all(Edge::is_null));
        let bb = BranchB::new(2);
        assert!(bb.bitmap.is_empty());
        assert!(bb.subarrays.iter().all(|p| p.is_null()));
        assert!(LeafBitmap1::new().bitmap.is_empty());
        let bl = LeafBitmapL::new();
        assert!(bl.bitmap.is_empty());
        assert!(bl.values.iter().all(|p| p.is_null()));
    }
}
