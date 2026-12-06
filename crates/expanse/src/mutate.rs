//! Phase 6: the set-flavor mutation engine.
//!
//! Insert and remove follow the **least-compressed-form ladder**: a
//! subexpanse only decompresses when its current form overflows, and only
//! recompresses below a **hysteresis band** (32 digits for U → B) so an
//! insert/delete oscillation at a boundary never thrashes allocations:
//!
//! ```text
//! grow:   Null → Immed(1 key) → Immed(n) → LinearLeaf → { level 1: BitmapLeaf → FullExpanse
//!                                                        { level ≥2: BranchL3 → L7 → B → U (cascade)
//! shrink: each conversion runs one index later than its grow twin
//! ```
//!
//! Narrow pointers (level skipping): mutation preserves and splits narrow
//! pointers via `split_skip` and `wrap_skip_level` when keys diverge from
//! skipped prefixes, eliminating single-child branch chains.
//!
//! Population bookkeeping: every edge at level ≤ 7 carries its subtree's
//! `pop0`; the level-8 total lives in the owning tree (`ExpanseSet`), the
//! original's JPM role. Immediates carry their count in the tag.
//!
//! The invariant validator (`validate_subtree`) walks a tree and panics
//! on any structural violation; `docs/TESTING.md` requires a negative
//! control proving it can fail, which lives in the `set` module's tests.

use crate::alloc::NodeAlloc;
use crate::leaf;
use crate::node::{BranchB, BranchL3, BranchL7, BranchU, Edge, LeafBitmap1, LeafBitmapL};
use crate::occ::Cover;
use crate::types::{BRANCH_L3_CAP, BRANCH_L7_CAP, EdgeTag, EdgeType, ImmedType, Key, digit};
pub(crate) use crate::types::{LEAF_CAP, LEAF1_CAP, LEAFB1_DOWN};
#[cfg(not(feature = "std"))]
use core_alloc::vec::Vec;

/// Bitmap branch upgrades to uncompressed at this many populated digits.
pub(crate) const BRANCHB_UP: usize = crate::types::BITMAP_TO_UNCOMPRESSED_THRESHOLD;

/// Reads the `slot`-th packed key (little-endian, `kb` bytes) as a number.
///
/// # Safety
///
/// `keys` must be valid for reads of `(slot + 1) * kb` bytes.
#[inline(always)]
pub(crate) unsafe fn read_packed(keys: *const u8, slot: usize, kb: usize) -> u64 {
    // Width-monomorphized like `leaf::search_fixed`: at a runtime width
    // the copy does not inline, and this sits in the innermost insert
    // loop via `leaf::lower_bound` (issue #1 item 3).
    // SAFETY: forwarded contract; each arm's KB equals `kb`.
    unsafe {
        match kb {
            1 => read_packed_fixed::<1>(keys, slot),
            2 => read_packed_fixed::<2>(keys, slot),
            3 => read_packed_fixed::<3>(keys, slot),
            4 => read_packed_fixed::<4>(keys, slot),
            5 => read_packed_fixed::<5>(keys, slot),
            6 => read_packed_fixed::<6>(keys, slot),
            7 => read_packed_fixed::<7>(keys, slot),
            _ => {
                debug_assert!(false, "packed key width out of range: {kb}");
                0
            }
        }
    }
}

/// Reads the `slot`-th packed key at a compile-time width.
///
/// # Safety
///
/// `keys` must be valid for reads of `(slot + 1) * KB` bytes.
#[inline(always)]
pub(crate) unsafe fn read_packed_fixed<const KB: usize>(keys: *const u8, slot: usize) -> u64 {
    match KB {
        // SAFETY: caller guarantees (slot + 1) * 1 readable bytes.
        1 => unsafe { *keys.add(slot) as u64 },
        // SAFETY: caller guarantees (slot + 1) * 2 readable bytes; unaligned read.
        2 => unsafe { u64::from((keys.add(slot * 2) as *const u16).read_unaligned()) },
        // SAFETY: caller guarantees (slot + 1) * 3 readable bytes; unaligned read.
        3 => unsafe {
            let p = keys.add(slot * 3);
            let low16 = u64::from((p as *const u16).read_unaligned());
            let high8 = u64::from(*p.add(2));
            low16 | (high8 << 16)
        },
        // SAFETY: caller guarantees (slot + 1) * 4 readable bytes; unaligned read.
        4 => unsafe { u64::from((keys.add(slot * 4) as *const u32).read_unaligned()) },
        // SAFETY: caller guarantees (slot + 1) * 5 readable bytes; unaligned read.
        5 => unsafe {
            let p = keys.add(slot * 5);
            let low32 = u64::from((p as *const u32).read_unaligned());
            let high8 = u64::from(*p.add(4));
            low32 | (high8 << 32)
        },
        // SAFETY: caller guarantees (slot + 1) * 6 readable bytes; unaligned read.
        6 => unsafe {
            let p = keys.add(slot * 6);
            let low32 = u64::from((p as *const u32).read_unaligned());
            let high16 = u64::from((p.add(4) as *const u16).read_unaligned());
            low32 | (high16 << 32)
        },
        // SAFETY: caller guarantees (slot + 1) * 7 readable bytes; unaligned read.
        7 => unsafe {
            let p = keys.add(slot * 7);
            let low32 = u64::from((p as *const u32).read_unaligned());
            let mid16 = u64::from((p.add(4) as *const u16).read_unaligned());
            let high8 = u64::from(*p.add(6));
            low32 | (mid16 << 32) | (high8 << 48)
        },
        _ => {
            let mut buf = [0u8; 8];
            // SAFETY: in-bounds per this function's contract; `KB <= 7 < 8`, so
            // the destination has room and the copy width is a constant.
            unsafe { core::ptr::copy_nonoverlapping(keys.add(slot * KB), buf.as_mut_ptr(), KB) };
            u64::from_le_bytes(buf)
        }
    }
}

/// Writes `val`'s low `KB` bytes as the `slot`-th packed key at a compile-time width.
///
/// # Safety
///
/// `keys` must be valid for writes of `(slot + 1) * KB` bytes.
#[inline(always)]
pub(crate) unsafe fn write_packed_fixed<const KB: usize>(keys: *mut u8, slot: usize, val: u64) {
    match KB {
        // SAFETY: caller guarantees (slot + 1) * 1 writable bytes.
        1 => unsafe { *keys.add(slot) = val as u8 },
        // SAFETY: caller guarantees (slot + 1) * 2 writable bytes; unaligned write.
        2 => unsafe { (keys.add(slot * 2) as *mut u16).write_unaligned(val as u16) },
        // SAFETY: caller guarantees (slot + 1) * 3 writable bytes; unaligned write.
        3 => unsafe {
            let p = keys.add(slot * 3);
            (p as *mut u16).write_unaligned(val as u16);
            *p.add(2) = (val >> 16) as u8;
        },
        // SAFETY: caller guarantees (slot + 1) * 4 writable bytes; unaligned write.
        4 => unsafe { (keys.add(slot * 4) as *mut u32).write_unaligned(val as u32) },
        // SAFETY: caller guarantees (slot + 1) * 5 writable bytes; unaligned write.
        5 => unsafe {
            let p = keys.add(slot * 5);
            (p as *mut u32).write_unaligned(val as u32);
            *p.add(4) = (val >> 32) as u8;
        },
        // SAFETY: caller guarantees (slot + 1) * 6 writable bytes; unaligned write.
        6 => unsafe {
            let p = keys.add(slot * 6);
            (p as *mut u32).write_unaligned(val as u32);
            (p.add(4) as *mut u16).write_unaligned((val >> 32) as u16);
        },
        // SAFETY: caller guarantees (slot + 1) * 7 writable bytes; unaligned write.
        7 => unsafe {
            let p = keys.add(slot * 7);
            (p as *mut u32).write_unaligned(val as u32);
            (p.add(4) as *mut u16).write_unaligned((val >> 32) as u16);
            *p.add(6) = (val >> 48) as u8;
        },
        _ => {
            let le = val.to_le_bytes();
            // SAFETY: forwarded contract.
            unsafe {
                core::ptr::copy_nonoverlapping(le.as_ptr(), keys.add(slot * KB), KB);
            }
        }
    }
}

#[inline(always)]
pub(crate) unsafe fn leaf_locate_fixed(
    keys_ptr: *const u8,
    pop: usize,
    kb: u8,
    k: u64,
) -> Result<usize, usize> {
    // SAFETY: forwarded contract.
    unsafe {
        match kb {
            1 => leaf::locate_fixed::<1>(keys_ptr, pop, k),
            2 => leaf::locate_fixed::<2>(keys_ptr, pop, k),
            3 => leaf::locate_fixed::<3>(keys_ptr, pop, k),
            4 => leaf::locate_fixed::<4>(keys_ptr, pop, k),
            5 => leaf::locate_fixed::<5>(keys_ptr, pop, k),
            6 => leaf::locate_fixed::<6>(keys_ptr, pop, k),
            _ => leaf::locate_fixed::<7>(keys_ptr, pop, k),
        }
    }
}

/// Writes `val`'s low `kb` bytes as the `slot`-th packed key.
///
/// # Safety
///
/// `keys` must be valid for writes of `(slot + 1) * kb` bytes.
#[inline(always)]
pub(crate) unsafe fn write_packed(keys: *mut u8, slot: usize, kb: usize, val: u64) {
    // SAFETY: forwarded contract; each arm's KB equals `kb`.
    unsafe {
        match kb {
            1 => write_packed_fixed::<1>(keys, slot, val),
            2 => write_packed_fixed::<2>(keys, slot, val),
            3 => write_packed_fixed::<3>(keys, slot, val),
            4 => write_packed_fixed::<4>(keys, slot, val),
            5 => write_packed_fixed::<5>(keys, slot, val),
            6 => write_packed_fixed::<6>(keys, slot, val),
            7 => write_packed_fixed::<7>(keys, slot, val),
            _ => write_packed_fixed::<8>(keys, slot, val),
        }
    }
}

/// Masks a key down to its low `kb` bytes.
pub(crate) const fn key_low(key: Key, kb: u8) -> u64 {
    if kb >= 8 {
        key
    } else {
        key & ((1u64 << (8 * kb as u32)) - 1)
    }
}

/// A stack-resident buffer for one immediate edge's payload.
///
/// Immediates hold at most [`IMMED_PAYLOAD_BYTES`] single-byte keys (15),
/// plus room for one more while an insert decides whether the form still
/// fits — so 16 slots cover every case and nothing needs the heap. This
/// used to be a `Vec`, i.e. a malloc/free on **every** insert into an
/// immediate: the most common terminal form for sparse and random keys,
/// and the widest part of the insert gap vs stock (issue #1 item 2).
#[derive(Debug)]
pub(crate) struct ImmedBuf<T: Copy + Default> {
    buf: [T; IMMED_BUF_CAP],
    len: usize,
}

/// Slot capacity of [`ImmedBuf`]: the 15-key immediate maximum plus one
/// transient slot for a key being inserted.
const IMMED_BUF_CAP: usize = crate::types::IMMED_PAYLOAD_BYTES + 1;

impl<T: Copy + Default> ImmedBuf<T> {
    pub(crate) fn new() -> Self {
        Self {
            buf: [T::default(); IMMED_BUF_CAP],
            len: 0,
        }
    }

    pub(crate) fn push(&mut self, v: T) {
        debug_assert!(self.len < IMMED_BUF_CAP, "immediate buffer overflow");
        self.buf[self.len] = v;
        self.len += 1;
    }
}

/// Read access to the populated prefix: indexing, `binary_search`,
/// `windows`, iteration and the rest of the slice API come from here,
/// and `&ImmedBuf<T>` coerces to `&[T]` at call sites that want one.
impl<T: Copy + Default> core::ops::Deref for ImmedBuf<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        &self.buf[..self.len]
    }
}

/// Collects the sorted keys of a set-flavor immediate edge.
pub(crate) fn immed_keys(edge: &Edge, im: ImmedType) -> ImmedBuf<u64> {
    let payload = edge.imm_payload();
    let kb = im.key_bytes() as usize;
    let mut out = ImmedBuf::new();
    for slot in 0..im.key_count() as usize {
        let mut buf = [0u8; 8];
        buf[..kb].copy_from_slice(&payload[slot * kb..(slot + 1) * kb]);
        out.push(u64::from_le_bytes(buf));
    }
    out
}

/// Rebuilds a set-flavor immediate edge from sorted keys.
pub(crate) fn write_immed(edge: &mut Edge, kb: u8, keys: &[u64]) {
    let count = keys.len();
    if count == 1 {
        *edge = Edge::new_immed_single_set(kb, keys[0]);
        return;
    }
    let im = ImmedType::new(kb, count as u8).expect("immediate capacity");
    let mut payload = [0u8; 16];
    let kb_usize = kb as usize;
    for (slot, &k) in keys.iter().enumerate() {
        // SAFETY: slot < count <= max_count(kb); (slot + 1) * kb_usize <= 15.
        unsafe { write_packed(payload.as_mut_ptr(), slot, kb_usize, k) };
    }
    let mut w0 = [0u8; 8];
    w0.copy_from_slice(&payload[..8]);
    let mut aux = [0u8; 7];
    aux.copy_from_slice(&payload[8..15]);
    edge.set_imm_bytes(w0);
    edge.set_aux_bytes(aux);
    edge.set_tag(im.as_u8());
}

/// Map immediates keep their keys in the 7 aux bytes (word 0 holds the
/// value or the value-array pointer), so capacity is `7 / key_bytes`.
pub(crate) const fn map_immed_max(kb: u8) -> usize {
    7 / kb as usize
}

/// Collects the sorted keys of a map-flavor immediate edge (aux bytes).
pub(crate) fn immed_map_keys(edge: &Edge, im: ImmedType) -> ImmedBuf<u64> {
    let aux = edge.aux_bytes();
    let kb = im.key_bytes() as usize;
    let mut out = ImmedBuf::new();
    for slot in 0..im.key_count() as usize {
        let mut buf = [0u8; 8];
        buf[..kb].copy_from_slice(&aux[slot * kb..(slot + 1) * kb]);
        out.push(u64::from_le_bytes(buf));
    }
    out
}

/// Fixed-capacity stack buffer for collecting small leaf keys without heap allocation.
pub(crate) struct StackKeys32 {
    pub(crate) buf: [core::mem::MaybeUninit<u64>; 32],
    pub(crate) len: usize,
}

impl StackKeys32 {
    #[inline(always)]
    pub(crate) const fn new() -> Self {
        Self {
            buf: [core::mem::MaybeUninit::uninit(); 32],
            len: 0,
        }
    }

    #[inline(always)]
    pub(crate) fn push(&mut self, k: u64) {
        debug_assert!(self.len < 32);
        self.buf[self.len].write(k);
        self.len += 1;
    }

    #[inline(always)]
    pub(crate) fn as_slice(&self) -> &[u64] {
        // SAFETY: `len` elements have been written via `push`.
        unsafe { core::slice::from_raw_parts(self.buf.as_ptr().cast::<u64>(), self.len) }
    }
}

/// Collects the sorted keys of a linear leaf.
///
/// # Safety
///
/// The edge must reference a live linear leaf of `pop` keys.
pub(crate) unsafe fn leaf_keys(edge: &Edge, kb: u8, pop: usize) -> Vec<u64> {
    let base = edge.node_ptr();
    // Headroom for the callers' mid-buffer insert, filled via `extend`
    // so TrustedLen elides the per-element capacity checks — see
    // `read_map_leaf`.
    let mut out = Vec::with_capacity(pop + 1);
    // SAFETY: leaf holds pop packed keys per contract.
    out.extend((0..pop).map(|slot| unsafe { read_packed(base, slot, kb as usize) }));
    out
}

/// Allocates a linear leaf from sorted keys and points `edge` at it.
pub(crate) fn build_leaf<const OCC: bool>(a: &NodeAlloc, edge: &mut Edge, kb: u8, keys: &[u64]) {
    let ptr = a.alloc_bytes_dispatch::<OCC>(leaf::size_set(kb, keys.len()));
    let base = ptr.as_ptr();
    match kb {
        1 => {
            for (slot, &k) in keys.iter().enumerate() {
                // SAFETY: fresh allocation holds `keys.len()` slots.
                unsafe { write_packed_fixed::<1>(base, slot, k) };
            }
        }
        2 => {
            for (slot, &k) in keys.iter().enumerate() {
                // SAFETY: fresh allocation holds `keys.len()` slots.
                unsafe { write_packed_fixed::<2>(base, slot, k) };
            }
        }
        3 => {
            for (slot, &k) in keys.iter().enumerate() {
                // SAFETY: fresh allocation holds `keys.len()` slots.
                unsafe { write_packed_fixed::<3>(base, slot, k) };
            }
        }
        4 => {
            for (slot, &k) in keys.iter().enumerate() {
                // SAFETY: fresh allocation holds `keys.len()` slots.
                unsafe { write_packed_fixed::<4>(base, slot, k) };
            }
        }
        5 => {
            for (slot, &k) in keys.iter().enumerate() {
                // SAFETY: fresh allocation holds `keys.len()` slots.
                unsafe { write_packed_fixed::<5>(base, slot, k) };
            }
        }
        6 => {
            for (slot, &k) in keys.iter().enumerate() {
                // SAFETY: fresh allocation holds `keys.len()` slots.
                unsafe { write_packed_fixed::<6>(base, slot, k) };
            }
        }
        _ => {
            for (slot, &k) in keys.iter().enumerate() {
                // SAFETY: fresh allocation holds `keys.len()` slots.
                unsafe { write_packed_fixed::<7>(base, slot, k) };
            }
        }
    }
    let tag = match kb {
        1 => EdgeType::Leaf1,
        2 => EdgeType::Leaf2,
        3 => EdgeType::Leaf3,
        4 => EdgeType::Leaf4,
        5 => EdgeType::Leaf5,
        6 => EdgeType::Leaf6,
        _ => EdgeType::Leaf7,
    };
    *edge = Edge::new_node(ptr.as_ptr(), tag.as_u8());
    edge.set_pop0(kb, keys.len() as u64 - 1);
}

/// A branch node's own level, read from its header. Behind a narrow
/// pointer it sits below the edge's slot level; `BranchU` never skips
/// (it has no header), so it is always at its slot level.
///
/// # Safety
///
/// `edge` must reference a live branch node of type `t`.
pub(crate) unsafe fn branch_form_level(edge: &Edge, t: EdgeType, slot_level: u8) -> u8 {
    // SAFETY: live node of the tagged type per contract.
    unsafe {
        match t {
            EdgeType::BranchL3 => (*edge.node_ptr().cast::<BranchL3>()).hdr.level,
            EdgeType::BranchL7 => (*edge.node_ptr().cast::<BranchL7>()).hdr.level,
            EdgeType::BranchB => (*edge.node_ptr().cast::<BranchB>()).level,
            _ => slot_level,
        }
    }
}

/// Class-sized byte length of a bitmap-branch edge subarray.
pub(crate) const fn sub_edges_size(n: usize) -> usize {
    leaf::cap_class(n) * size_of::<Edge>()
}

/// Class-sized byte length of a bitmap-map-leaf value subarray.
pub(crate) const fn sub_vals_size(n: usize) -> usize {
    leaf::cap_class(n) * 8
}

/// Child count of the bitmap branch at `b`, summed from `pop_counts` rather
/// than counted from `bitmap`: the two agree on every well-formed branch
/// (`validate.rs` checks each subexpanse), and the sum is two loads, an add
/// and a multiply where the bitmap needs four 64-bit bit counts, which a
/// build without `popcnt` expands in software (#1686).
///
/// Each lane holds at most 32, so a pair of lanes cannot carry into the next,
/// and the total, at most 256, fits the top lane the multiply gathers it in,
/// whatever the byte order.
///
/// # Safety
///
/// `b` points to a live `BranchB` that no other thread writes.
#[inline(always)]
pub(crate) unsafe fn branch_b_child_count(b: *const BranchB) -> usize {
    // SAFETY: `pop_counts` is 16 bytes inside the live node; the reads are
    // unaligned-tolerant, and the caller excludes concurrent writes.
    let (lo, hi) = unsafe {
        let p = (&raw const (*b).pop_counts).cast::<u64>();
        (p.read_unaligned(), p.add(1).read_unaligned())
    };
    let n = ((lo + hi).wrapping_mul(0x0001_0001_0001_0001) >> 48) as usize;
    // SAFETY: as above; the bitmap is in the same live node.
    debug_assert_eq!(n, unsafe { (*b).bitmap.count() } as usize);
    n
}

/// Highest level (1-based) at which two `level`-byte suffixes differ —
/// the level where a key set diverges (its natural branch point).
pub(crate) fn divergence_level(a: u64, b: u64, level: u8) -> u8 {
    let x = key_low(a ^ b, level);
    debug_assert!(x != 0);
    (63 - x.leading_zeros() as u8) / 8 + 1
}

/// [`decode_value`] in one load, for the read-side walks.
///
/// The digits are `aux[kb..level]`, and `aux[i]` is byte `i` of the
/// little-endian `aux_word` (the tag is byte 7), so they are one shifted,
/// masked field of that word. `kb >= 1` and `level <= 7` keep the shift
/// below 64 and the tag byte outside the mask.
///
/// The mutation paths keep the byte loop: inlining this form into them
/// changed `insert_with_path_flat`'s code generation and cost the set insert
/// arms up to 1.6% although its hot path calls neither.
#[inline(always)]
pub(crate) fn decode_value_word(edge: &Edge, kb: u8, level: u8) -> u64 {
    debug_assert!((1..=7).contains(&kb) && kb <= level && level <= 7);
    let n = u32::from(level - kb);
    (u64::from_le(edge.aux_word()) >> (8 * u32::from(kb))) & ((1u64 << (8 * n)) - 1)
}

/// Reads a skipping edge's decode digits (levels `kb+1..=level`) as one
/// integer, LSB = the digit at level `kb+1`.
pub(crate) fn decode_value(edge: &Edge, kb: u8, level: u8) -> u64 {
    let d = edge.decode_bytes(kb);
    let mut v = 0u64;
    let mut i = (level - kb) as usize;
    while i > 0 {
        i -= 1;
        v = (v << 8) | u64::from(d[i]);
    }
    v
}

/// Writes the decode digits for a child at `kb` under a slot at `level`,
/// taken from `key`'s digits at levels `kb+1..=level`.
pub(crate) fn write_decode(edge: &mut Edge, kb: u8, level: u8, key: u64) {
    let mut dec = [0u8; 7];
    for (i, slot) in dec.iter_mut().enumerate().take((level - kb) as usize) {
        *slot = digit(key, kb + 1 + i as u8);
    }
    edge.set_decode_bytes(kb, &dec[..(level - kb) as usize]);
}

/// Restores a narrow pointer's decode bytes after a form rebuild that
/// reset the aux field (leaf reallocation, bitmap-leaf conversion).
pub(crate) fn restore_decode(edge: &mut Edge, kb: u8, level: u8, saved_aux: &[u8; 7]) {
    if kb < level {
        edge.set_decode_bytes(kb, &saved_aux[kb as usize..level as usize]);
    }
}

/// Materializes one skipped level of a narrow pointer as a one-slot
/// `BranchL3` at `at`, consuming the decode digit there as the branch
/// digit. The branch inherits the decode bytes above `at` (it is itself
/// narrow when `at < slot_level`); the child keeps those below. Used
/// when a full skipping `BranchB` must become a `BranchU` (which has no
/// header and cannot skip): wrapping at `bl + 1` un-skips it in place.
pub(crate) fn wrap_skip_level<const OCC: bool>(
    a: &NodeAlloc,
    edge: &mut Edge,
    at: u8,
    slot_level: u8,
    subtree_pop: u64,
) {
    crate::occ_stats::note_branch_replacement();
    debug_assert!((2..=slot_level).contains(&at));
    let aux = *edge.aux_bytes();
    let t = aux[at as usize - 1];
    let mut child = *edge;
    for i in (at as usize - 1)..(slot_level as usize).min(7) {
        child.clear_aux_byte(i);
    }
    let node = a.alloc_node_zeroed_dispatch::<OCC, BranchL3>();
    // SAFETY: node is freshly allocated zeroed BranchL3 memory.
    unsafe {
        (*node.as_ptr()).hdr.level = at;
        (*node.as_ptr()).hdr.num = 1;
        (*node.as_ptr()).hdr.presence = 1 << (t & 0x0F);
        (*node.as_ptr()).hdr.digits[0] = t;
        (*node.as_ptr()).edges[0] = child;
    }
    *edge = Edge::new_node(node.as_ptr().cast(), EdgeType::BranchL3.as_u8());
    if at < slot_level {
        edge.set_decode_bytes(at, &aux[at as usize..slot_level as usize]);
    }
    edge.set_pop0(at, subtree_pop - 1);
}

/// Splits a narrow pointer where an insert diverges from its skipped
/// prefix: the branch materializes at the **highest** decode level whose
/// digit disagrees with `key`, not one level at a time — the retry then
/// lands in this branch and opens a sibling slot, with no single-child
/// chain along the divergence path.
pub(crate) fn split_skip<const OCC: bool>(
    a: &NodeAlloc,
    edge: &mut Edge,
    key: Key,
    level: u8,
    subtree_pop: u64,
) {
    let aux = *edge.aux_bytes();
    let mut at = level;
    while digit(key, at) == aux[at as usize - 1] {
        at -= 1;
    }
    wrap_skip_level::<OCC>(a, edge, at, level, subtree_pop);
}

/// Bumps the subtree `pop0` of an edge at `level` by `delta` (level 8 has
/// no pop0 field; the tree owner tracks the total).
///
/// # Safety
/// If `level <= 7`, `edge` must be a valid, live, aligned raw pointer to an
/// `Edge`. Above level 7 it is never dereferenced, so it need not be valid:
/// the insert-path cache's root-slot entry, always recorded at level 8,
/// relies on this (see `InsertPath`).
#[inline(always)]
pub(crate) unsafe fn bump_pop0(edge: *mut Edge, level: u8, delta: i64) {
    if level <= 7 {
        // SAFETY: `level <= 7`, where the caller guarantees `edge` is valid,
        // live, and aligned.
        unsafe {
            let pop0 = (*edge).pop0(level) as i64;
            (*edge).set_pop0(level, (pop0 + delta) as u64);
        }
    }
}

/// Bump pop0 with saturation at 0 for OCC mode where branch pop0 is lazy and unmaintained.
///
/// # Safety
/// `edge` must be a valid, live, aligned raw pointer to an `Edge`.
#[inline(always)]
pub(crate) unsafe fn bump_pop0_saturating(edge: *mut Edge, level: u8, delta: i64) {
    if level <= 7 {
        // SAFETY: caller guarantees edge is valid, live, and aligned.
        unsafe {
            let pop0 = (*edge).pop0(level) as i64;
            let new_pop0 = (pop0 + delta).max(0) as u64;
            (*edge).set_pop0(level, new_pop0);
        }
    }
}

/// Dispatch bump_pop0 according to OCC mode: saturating under OCC, unmodified on single-threaded fast path.
///
/// # Safety
/// `edge` must be a valid, live, aligned raw pointer to an `Edge`.
#[inline(always)]
pub(crate) unsafe fn bump_pop0_dispatch<const OCC: bool>(edge: *mut Edge, level: u8, delta: i64) {
    if OCC {
        // SAFETY: caller guarantees edge is valid, live, and aligned.
        unsafe { bump_pop0_saturating(edge, level, delta) };
    } else {
        // SAFETY: caller guarantees edge is valid, live, and aligned.
        unsafe { bump_pop0(edge, level, delta) };
    }
}

/// Inserts a new digit + null child into a linear branch header at its
/// sorted position and returns the slot.
pub(crate) fn linear_insert_slot(
    digits: &mut [u8; 8],
    edges: &mut [Edge],
    num: usize,
    d: u8,
) -> usize {
    let pos = digits[..num].iter().position(|&x| x > d).unwrap_or(num);
    for i in (pos..num).rev() {
        digits[i + 1] = digits[i];
        edges[i + 1] = edges[i];
    }
    digits[pos] = d;
    edges[pos] = Edge::NULL;
    pos
}

/// Inserts a new digit + null child into a BranchL3 header at its sorted position
/// and returns the slot, without slice iterators or loops.
#[inline(always)]
pub(crate) fn linear_insert_slot_l3(
    digits: &mut [u8; 8],
    edges: &mut [Edge; BRANCH_L3_CAP],
    num: usize,
    d: u8,
) -> usize {
    let pos = if num == 0 || digits[0] > d {
        0
    } else if num == 1 || digits[1] > d {
        1
    } else {
        2
    };
    if num == 2 {
        if pos == 0 {
            digits[2] = digits[1];
            digits[1] = digits[0];
            edges[2] = edges[1];
            edges[1] = edges[0];
        } else if pos == 1 {
            digits[2] = digits[1];
            edges[2] = edges[1];
        }
    } else if num == 1 && pos == 0 {
        digits[1] = digits[0];
        edges[1] = edges[0];
    }
    digits[pos] = d;
    edges[pos] = Edge::NULL;
    pos
}

/// Tracks the descent path of edges from the root to the active leaf
/// for fast multi-level sequential bypass.
///
/// `edges[0]` is the level-1 terminal edge the bypass writes; `edges[1..depth]`
/// are its recorded ancestors, each with the level `flush` passes to
/// `bump_pop0`: a branch's own level (the slot level for a `BranchU`). Only
/// entries below `depth` are ever read.
///
/// Every ancestor is an edge slot inside a trie node except the root slot,
/// which lives in the tree's owner: the `Root::Tree` field of an `ExpanseSet`
/// or a `MapCore`, or `promote_leaf`'s local `top` while it builds the trie.
/// That entry must never be dereferenced: a move of the owner leaves it
/// dangling, and even in place the owner's later `&mut self` calls invalidate
/// the borrow it was derived from, and the cache sees neither. Two invariants
/// keep `flush` from dereferencing it:
///
/// 1. A level-8 slot never skips. The root is always a branch whose own level
///    is 8, so its entry is recorded at level 8, and no other entry is: every
///    other slot sits at level 7 or below, and a branch's level never exceeds
///    its slot's. The engines create the root at level 8, branch upgrades and
///    downgrades carry the level over, the bulk builder and set-algebra
///    assembly force a level-8 branch, and the validator rejects a level-8
///    slot that skips.
/// 2. `bump_pop0` ignores levels above 7 (a level-8 edge has no `pop0`).
///
/// `set::tests::warm_insert_path_across_a_move` and its map twin pin both: the
/// recorded levels on every run, and under Miri that no flush dereferences the
/// stale root-slot entry.
///
/// Generic over the level-1 bitmap leaf `L` it caches, the one field in
/// which the set and map engines differ: [`InsertPath`] caches a
/// `LeafBitmap1`, `mutate_map::InsertPathMap` a `LeafBitmapL`.
pub(crate) struct InsertPathOf<L> {
    pub prefix: u64,
    pub edges: [*mut Edge; 8],
    pub levels: [u8; 8],
    pub depth: usize,
    pub leaf: *mut L,
    pub leaf1: *mut u8,
    pub terminal_pop: u16,
    pub pending_pop: usize,
}

// Written out rather than derived: a derive would bound both on `L: Copy`,
// and the cache copies raw pointers to `L`, never an `L`.
impl<L> Clone for InsertPathOf<L> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<L> Copy for InsertPathOf<L> {}

/// The set engine's descent cache.
pub(crate) type InsertPath = InsertPathOf<LeafBitmap1>;

impl<L> InsertPathOf<L> {
    pub(crate) const fn empty() -> Self {
        Self {
            prefix: u64::MAX,
            edges: [core::ptr::null_mut(); 8],
            levels: [0; 8],
            depth: 0,
            leaf: core::ptr::null_mut(),
            leaf1: core::ptr::null_mut(),
            terminal_pop: 0,
            pending_pop: 0,
        }
    }

    #[inline(always)]
    pub(crate) fn record_ancestor(&mut self, edge: *mut Edge, level: u8) {
        if self.depth > 0 && self.depth < 8 {
            self.edges[self.depth] = edge;
            self.levels[self.depth] = level;
            self.depth += 1;
        }
    }

    #[inline(always)]
    pub(crate) unsafe fn flush(&mut self) {
        if self.pending_pop > 0 {
            let delta = self.pending_pop as i64;
            self.pending_pop = 0;
            for i in 1..self.depth {
                // SAFETY: `bump_pop0` dereferences an entry only below level 8,
                // and every such entry is an edge slot inside a live trie node
                // while the cache is warm. The root-slot entry is not valid to
                // dereference (it came from a borrow of the tree's owner, which
                // may since have moved or been reborrowed) but is always
                // recorded at level 8, where `bump_pop0` is a no-op; the two
                // invariants behind that are stated on this type.
                unsafe {
                    bump_pop0(self.edges[i], self.levels[i], delta);
                }
            }
        }
    }

    #[inline(always)]
    pub(crate) fn clear(&mut self) {
        if self.depth != 0 {
            if self.pending_pop > 0 {
                // SAFETY: flushing pending population before clearing path references.
                unsafe {
                    self.flush();
                }
            }
            self.prefix = u64::MAX;
            self.depth = 0;
            self.leaf = core::ptr::null_mut();
            self.leaf1 = core::ptr::null_mut();
            self.terminal_pop = 0;
        }
    }
}

/// Inserts `key` into the subtree at `edge` (covering `level` undecoded
/// bytes); returns `true` if the key was newly inserted.
///
/// # Safety
///
/// The subtree must be well-formed (mutation-engine invariants: no narrow
/// pointers, children one level below parents) and owned by `a`.
pub(crate) unsafe fn insert<const OCC: bool, const NESTED: bool>(
    a: &NodeAlloc,
    edge: &mut Edge,
    key: Key,
    level: u8,
    cover: Cover,
) -> bool {
    // SAFETY: forwarded contract.
    unsafe { insert_with_path::<OCC, NESTED>(a, edge, key, level, &mut InsertPath::empty(), cover) }
}

/// Inserts `key` into the subtree at `edge` while recording the descent path
/// for fast sequential bypass.
///
/// # Safety
///
/// Same contract as [`insert`].
pub(crate) unsafe fn insert_with_path<const OCC: bool, const NESTED: bool>(
    a: &NodeAlloc,
    edge: &mut Edge,
    key: Key,
    level: u8,
    path: &mut InsertPath,
    cover: Cover,
) -> bool {
    if OCC {
        // SAFETY: forwarded contract.
        unsafe { insert_with_path_occ::<true, NESTED>(a, edge, key, level, path, cover) }
    } else {
        let _ = cover;
        // SAFETY: forwarded contract.
        unsafe { insert_with_path_flat(a, edge as *mut Edge, key, level, path) }
    }
}

/// Slices the initialized prefix of the ancestor stack.
///
/// # Safety
/// Caller guarantees that `ancestors[..anc_depth]` were initialized during branch descent.
#[inline(always)]
pub(crate) unsafe fn valid_ancestors(
    ancestors: &[core::mem::MaybeUninit<(*mut Edge, u8)>; 8],
    anc_depth: usize,
) -> &[(*mut Edge, u8)] {
    debug_assert!(anc_depth <= 8);
    // SAFETY: caller guarantees ancestors[..anc_depth] were initialized during branch descent.
    unsafe { core::slice::from_raw_parts(ancestors.as_ptr().cast::<(*mut Edge, u8)>(), anc_depth) }
}

/// Iterative flat descent without function recursion or version checks for single-threaded sets.
#[inline(always)]
unsafe fn insert_with_path_flat(
    a: &NodeAlloc,
    mut edge: *mut Edge,
    key: Key,
    mut level: u8,
    path: &mut InsertPath,
) -> bool {
    let mut ancestors: [core::mem::MaybeUninit<(*mut Edge, u8)>; 8] =
        [core::mem::MaybeUninit::uninit(); 8];
    let mut anc_depth = 0;
    loop {
        debug_assert!((1..=8).contains(&level));
        // SAFETY: edge points to a live valid Edge in the trie.
        let tag = unsafe { (*edge).tag_byte() };
        match tag {
            0x00 => {
                if level == 8 {
                    // No 8-byte leaves/immediates: the top starts as a branch.
                    let node = a.alloc_node_zeroed_plain::<BranchL3>();
                    // SAFETY: node is freshly allocated zeroed BranchL3 memory.
                    unsafe {
                        (*node.as_ptr()).hdr.level = level;
                        *edge = Edge::new_node(node.as_ptr().cast(), EdgeType::BranchL3.as_u8());
                    }
                    path.clear();
                    continue;
                }
                path.clear();
                // SAFETY: write single-key immediate; ancestors array is valid.
                unsafe {
                    *edge = Edge::new_immed_single_set(level, key_low(key, level));
                    for &(anc, al) in valid_ancestors(&ancestors, anc_depth) {
                        bump_pop0(anc, al, 1);
                        path.record_ancestor(anc, al);
                    }
                }
                return true;
            }

            0x01 => {
                debug_assert!(level >= 2);
                // SAFETY: edge points to a live BranchL3 node; raw pointer derivations avoid creating unique references over parent edges.
                unsafe {
                    let b_ptr = (*edge).node_ptr().cast::<BranchL3>();
                    let bl = (*b_ptr).hdr.level;
                    if bl < level && !crate::get::decode_matches(&*edge, key, bl, level) {
                        let pop = (*edge).pop0(bl) + 1;
                        path.clear();
                        split_skip::<false>(a, &mut *edge, key, level, pop);
                        continue;
                    }
                    let d = digit(key, bl);
                    let num = (*b_ptr).hdr.num as usize;
                    let found = if num >= 1 && (*b_ptr).hdr.digits[0] == d {
                        Some(0)
                    } else if num >= 2 && (*b_ptr).hdr.digits[1] == d {
                        Some(1)
                    } else if num >= 3 && (*b_ptr).hdr.digits[2] == d {
                        Some(2)
                    } else {
                        None
                    };
                    if let Some(slot) = found {
                        ancestors[anc_depth].write((edge, bl));
                        anc_depth += 1;
                        edge = &raw mut (*b_ptr).edges[slot];
                        level = bl - 1;
                        continue;
                    }
                    if num == BRANCH_L3_CAP {
                        path.clear();
                        upgrade_l3_to_l7::<false>(a, &mut *edge);
                        continue;
                    }
                    let slot = linear_insert_slot_l3(
                        &mut (*b_ptr).hdr.digits,
                        &mut (*b_ptr).edges,
                        num,
                        d,
                    );
                    (*b_ptr).hdr.num += 1;
                    (*b_ptr).hdr.add_presence(d);
                    ancestors[anc_depth].write((edge, bl));
                    anc_depth += 1;
                    edge = &raw mut (*b_ptr).edges[slot];
                    level = bl - 1;
                    continue;
                }
            }

            0x02 => {
                debug_assert!(level >= 2);
                // SAFETY: edge points to a live BranchL7 node; raw pointer derivations avoid creating unique references over parent edges.
                unsafe {
                    let b_ptr = (*edge).node_ptr().cast::<BranchL7>();
                    let bl = (*b_ptr).hdr.level;
                    if bl < level && !crate::get::decode_matches(&*edge, key, bl, level) {
                        let pop = (*edge).pop0(bl) + 1;
                        path.clear();
                        split_skip::<false>(a, &mut *edge, key, level, pop);
                        continue;
                    }
                    let d = digit(key, bl);
                    if let Some(slot) = (*b_ptr).hdr.find(d) {
                        ancestors[anc_depth].write((edge, bl));
                        anc_depth += 1;
                        edge = &raw mut (*b_ptr).edges[slot];
                        level = bl - 1;
                        continue;
                    }
                    let num = (*b_ptr).hdr.num as usize;
                    if num == BRANCH_L7_CAP {
                        path.clear();
                        upgrade_l7_to_b::<false>(a, &mut *edge);
                        continue;
                    }
                    let slot =
                        linear_insert_slot(&mut (*b_ptr).hdr.digits, &mut (*b_ptr).edges, num, d);
                    (*b_ptr).hdr.num += 1;
                    (*b_ptr).hdr.add_presence(d);
                    ancestors[anc_depth].write((edge, bl));
                    anc_depth += 1;
                    edge = &raw mut (*b_ptr).edges[slot];
                    level = bl - 1;
                    continue;
                }
            }

            0x03 => {
                debug_assert!(level >= 2);
                // SAFETY: edge is a live BranchB edge.
                let bl = unsafe { branch_form_level(&*edge, EdgeType::BranchB, level) };
                // SAFETY: edge is a live BranchB edge.
                if bl < level && !unsafe { crate::get::decode_matches(&*edge, key, bl, level) } {
                    // SAFETY: edge is a live BranchB edge.
                    let pop = unsafe { (*edge).pop0(bl) + 1 };
                    path.clear();
                    // SAFETY: split_skip maintains valid tree invariants.
                    unsafe { split_skip::<false>(a, &mut *edge, key, level, pop) };
                    continue;
                }
                let slot_level = level;
                let d = digit(key, bl);
                // SAFETY: edge points to a live BranchB node.
                let b = unsafe { &mut *(*edge).node_ptr().cast::<BranchB>() };
                if let Some(slot) = b.bitmap.test_and_subexpanse_rank(d) {
                    let sub = b.subarrays[(d >> 5) as usize];
                    ancestors[anc_depth].write((edge, bl));
                    anc_depth += 1;
                    // SAFETY: sub points to valid live subarray; slot is in-bounds.
                    edge = unsafe { sub.add(slot) };
                    level = bl - 1;
                    continue;
                }
                // SAFETY: `b` is a live BranchB this single-threaded walk owns.
                if unsafe { branch_b_child_count(b) } + 1 > BRANCHB_UP {
                    if bl < slot_level {
                        // SAFETY: edge is a live BranchB node.
                        let pop = unsafe { (*edge).pop0(bl) + 1 };
                        path.clear();
                        // SAFETY: wrap_skip_level maintains valid tree invariants.
                        unsafe { wrap_skip_level::<false>(a, &mut *edge, bl + 1, slot_level, pop) };
                        level = slot_level;
                        continue;
                    }
                    path.clear();
                    // SAFETY: upgrade_b_to_u upgrades live BranchB to BranchU.
                    unsafe {
                        upgrade_b_to_u::<false>(a, &mut *edge);
                    }
                    level = slot_level;
                    continue;
                }
                let sub = (d >> 5) as usize;
                let old_n = b.pop_counts[sub] as usize;
                let rank = b.bitmap.subexpanse_rank(d) as usize;
                if old_n > 0 && leaf::cap_class(old_n + 1) == leaf::cap_class(old_n) {
                    // SAFETY: spare class capacity; shift subarray in-place.
                    unsafe {
                        let arr = b.subarrays[sub];
                        core::ptr::copy(arr.add(rank), arr.add(rank + 1), old_n - rank);
                        arr.add(rank).write(Edge::NULL);
                    }
                } else {
                    let new = a
                        .alloc_bytes_plain(sub_edges_size(old_n + 1))
                        .cast::<Edge>();
                    // SAFETY: allocate fresh subarray, copy old entries, write NULL, free old subarray.
                    unsafe {
                        if old_n > 0 {
                            let old = b.subarrays[sub];
                            new.as_ptr().copy_from_nonoverlapping(old, rank);
                            new.as_ptr()
                                .add(rank + 1)
                                .copy_from_nonoverlapping(old.add(rank), old_n - rank);
                            a.free_bytes_plain(
                                core::ptr::NonNull::new(old.cast()).expect("subarray"),
                                sub_edges_size(old_n),
                            );
                        }
                        new.as_ptr().add(rank).write(Edge::NULL);
                    }
                    b.subarrays[sub] = new.as_ptr();
                }
                b.pop_counts[sub] = (old_n + 1) as u16;
                b.bitmap.set(d);
                ancestors[anc_depth].write((edge, bl));
                anc_depth += 1;
                // SAFETY: sub is valid subarray with old_n + 1 edges; rank is in-bounds.
                edge = unsafe { b.subarrays[sub].add(rank) };
                level = bl - 1;
                continue;
            }

            0x04 => {
                debug_assert!(level >= 2);
                let d = digit(key, level);
                // SAFETY: edge is a live BranchU node.
                let b = unsafe { &mut *(*edge).node_ptr().cast::<BranchU>() };
                ancestors[anc_depth].write((edge, level));
                anc_depth += 1;
                edge = &raw mut b.edges[d as usize];
                level -= 1;
                continue;
            }

            0x0C => {
                // SAFETY: edge is a live LeafB1 edge.
                if level > 1 && !unsafe { crate::get::decode_matches(&*edge, key, 1, level) } {
                    // SAFETY: edge is a live LeafB1 edge.
                    let pop = unsafe { (*edge).pop0(1) + 1 };
                    path.clear();
                    // SAFETY: split_skip maintains tree invariants.
                    unsafe { split_skip::<false>(a, &mut *edge, key, level, pop) };
                    continue;
                }
                a.assert_bracketed();
                // SAFETY: edge points to a live LeafBitmap1 node.
                let node = unsafe { &mut *(*edge).node_ptr().cast::<LeafBitmap1>() };
                if !node.bitmap.set(digit(key, 1)) {
                    return false;
                }
                // SAFETY: edge is a live LeafB1 edge.
                let pop = unsafe { (*edge).pop0(1) as usize + 2 };
                if pop == 256 && level == 1 {
                    // SAFETY: edge holds a live LeafBitmap1 node pointer.
                    let ptr = core::ptr::NonNull::new(unsafe {
                        (*edge).node_ptr().cast::<LeafBitmap1>()
                    });
                    // SAFETY: free the LeafBitmap1 and convert to FullExpanse.
                    unsafe {
                        a.free_node_plain(ptr.expect("leaf ptr"));
                        *edge = Edge::NULL;
                        (*edge).set_tag(EdgeType::FullExpanse.as_u8());
                        (*edge).set_pop0(1, 255);
                    }
                    path.clear();
                } else {
                    // SAFETY: pop - 1 <= 254 fits in 8 bits.
                    unsafe { (*edge).set_pop0(1, pop as u64 - 1) };
                    if level == 1 {
                        path.prefix = key >> 8;
                        // SAFETY: edge is a live LeafB1 edge.
                        path.leaf = unsafe { (*edge).node_ptr().cast::<LeafBitmap1>() };
                        path.leaf1 = core::ptr::null_mut();
                        path.terminal_pop = pop as u16;
                        path.edges[0] = edge;
                        path.levels[0] = 1;
                        path.depth = 1;
                        path.pending_pop = 0;
                    }
                }
                // SAFETY: ancestors contains valid parent edges.
                unsafe {
                    for &(anc, al) in valid_ancestors(&ancestors, anc_depth) {
                        bump_pop0(anc, al, 1);
                        path.record_ancestor(anc, al);
                    }
                }
                return true;
            }

            0x05 => {
                // SAFETY: edge is a live Leaf1 linear leaf.
                let pop = unsafe { (*edge).pop0(1) as usize + 1 };
                // SAFETY: edge is a live Leaf1 linear leaf.
                if level > 1 && !unsafe { crate::get::decode_matches(&*edge, key, 1, level) } {
                    // SAFETY: split_skip maintains valid tree invariants.
                    unsafe { split_skip::<false>(a, &mut *edge, key, level, pop as u64) };
                    continue;
                }
                let k = key & 0xFF;
                // SAFETY: edge points to live linear leaf allocation.
                let base = unsafe { (*edge).node_ptr() };
                let pos = if pop > 0 {
                    // SAFETY: base has at least pop keys; reading slot pop - 1 is in-bounds.
                    let last = unsafe { *base.add(pop - 1) as u64 };
                    if k > last {
                        pop
                    } else if k == last {
                        return false;
                    } else {
                        // SAFETY: base holds pop sorted 1-byte keys.
                        match unsafe { leaf::locate_fixed::<1>(base, pop, k) } {
                            Ok(_) => return false,
                            Err(p) => p,
                        }
                    }
                } else {
                    0
                };
                let cap = LEAF1_CAP;
                if pop < cap && leaf::cap_class(pop + 1) == leaf::cap_class(pop) {
                    a.assert_bracketed();
                    // SAFETY: base has spare class capacity; set_insert_at_fixed shifts in-place.
                    unsafe {
                        leaf::set_insert_at_fixed::<1>(base, pop, pos, k);
                        (*edge).set_pop0(1, pop as u64);
                    }
                    if level == 1 {
                        path.prefix = key >> 8;
                        path.leaf = core::ptr::null_mut();
                        path.leaf1 = base;
                        path.terminal_pop = (pop + 1) as u16;
                        path.edges[0] = edge;
                        path.levels[0] = 1;
                        path.depth = 1;
                        path.pending_pop = 0;
                    } else {
                        path.clear();
                    }
                    // SAFETY: ancestors contains valid parent edges.
                    unsafe {
                        for &(anc, al) in valid_ancestors(&ancestors, anc_depth) {
                            bump_pop0(anc, al, 1);
                            path.record_ancestor(anc, al);
                        }
                    }
                    return true;
                }
                let old_ptr = base;
                let old_size = leaf::size_set(1, pop);
                // SAFETY: edge is a live linear leaf edge.
                let saved_aux = unsafe { *(*edge).aux_bytes() };
                if pop < cap {
                    let new = a.alloc_bytes_plain(leaf::size_set(1, pop + 1));
                    // SAFETY: copy pop keys around pos into new, set new node, free old allocation.
                    unsafe {
                        leaf::set_realloc_insert_fixed::<1>(base, new.as_ptr(), pop, pos, k);
                        *edge = Edge::new_node(new.as_ptr(), (*edge).tag_byte());
                        (*edge).set_aux_bytes(saved_aux);
                        (*edge).set_pop0(1, pop as u64);
                        a.free_bytes_plain(
                            core::ptr::NonNull::new(old_ptr).expect("leaf ptr"),
                            old_size,
                        );
                    }
                    if level == 1 {
                        path.prefix = key >> 8;
                        path.leaf = core::ptr::null_mut();
                        path.leaf1 = new.as_ptr();
                        path.terminal_pop = (pop + 1) as u16;
                        path.edges[0] = edge;
                        path.levels[0] = 1;
                        path.depth = 1;
                        path.pending_pop = 0;
                    } else {
                        path.clear();
                    }
                    // SAFETY: ancestors contains valid parent edges.
                    unsafe {
                        for &(anc, al) in valid_ancestors(&ancestors, anc_depth) {
                            bump_pop0(anc, al, 1);
                            path.record_ancestor(anc, al);
                        }
                    }
                    return true;
                }
                path.clear();
                // SAFETY: edge is a live linear leaf edge of pop keys.
                let mut keys = unsafe { leaf_keys(&*edge, 1, pop) };
                keys.insert(pos, k);
                if level > 1 {
                    // SAFETY: edge is a live linear leaf edge.
                    let prefix = unsafe { decode_value(&*edge, 1, level) } << 8;
                    for k in &mut keys {
                        *k |= prefix;
                    }
                }
                let ptr = a.alloc_node_zeroed_plain::<LeafBitmap1>();
                // SAFETY: populate fresh LeafBitmap1 and install into edge.
                unsafe {
                    for &k in &keys {
                        (*ptr.as_ptr()).bitmap.set(k as u8);
                    }
                    *edge = Edge::new_node(ptr.as_ptr().cast(), EdgeType::LeafB1.as_u8());
                    (*edge).set_pop0(1, keys.len() as u64 - 1);
                    restore_decode(&mut *edge, 1, level, &saved_aux);
                }
                if level == 1 {
                    path.prefix = key >> 8;
                    path.leaf = ptr.as_ptr();
                    path.leaf1 = core::ptr::null_mut();
                    path.terminal_pop = keys.len() as u16;
                    path.edges[0] = edge;
                    path.levels[0] = 1;
                    path.depth = 1;
                    path.pending_pop = 0;
                }
                // SAFETY: free old linear leaf and update ancestors.
                unsafe {
                    a.free_bytes_plain(
                        core::ptr::NonNull::new(old_ptr).expect("leaf ptr"),
                        old_size,
                    );
                    for &(anc, al) in valid_ancestors(&ancestors, anc_depth) {
                        bump_pop0(anc, al, 1);
                        path.record_ancestor(anc, al);
                    }
                }
                return true;
            }

            0x06..=0x0B => {
                path.clear();
                let kb = tag - 0x04;
                debug_assert!(kb <= level);
                // SAFETY: edge is a live linear leaf edge.
                let pop = unsafe { (*edge).pop0(kb) as usize + 1 };
                // SAFETY: edge is a live linear leaf edge.
                if kb < level && !unsafe { crate::get::decode_matches(&*edge, key, kb, level) } {
                    // SAFETY: split_skip maintains valid tree invariants.
                    unsafe { split_skip::<false>(a, &mut *edge, key, level, pop as u64) };
                    continue;
                }
                let k = key_low(key, kb);
                // SAFETY: edge points to live linear leaf allocation.
                let base = unsafe { (*edge).node_ptr() };
                let pos = if pop > 0 {
                    // SAFETY: base has at least pop keys; reading slot pop - 1 is in-bounds.
                    let last = unsafe { read_packed(base, pop - 1, kb as usize) };
                    if k > last {
                        pop
                    } else if k == last {
                        return false;
                    } else {
                        // SAFETY: base holds pop sorted keys of kb bytes.
                        match unsafe { leaf_locate_fixed(base, pop, kb, k) } {
                            Ok(_) => return false,
                            Err(p) => p,
                        }
                    }
                } else {
                    0
                };
                let cap = LEAF_CAP;
                if pop < cap && leaf::cap_class(pop + 1) == leaf::cap_class(pop) {
                    a.assert_bracketed();
                    // SAFETY: base has spare class capacity; set_insert_at shifts in-place.
                    unsafe {
                        leaf::set_insert_at(base, kb, pop, pos, k);
                        (*edge).set_pop0(kb, pop as u64);
                    }
                    path.clear();
                    // SAFETY: ancestors contains valid parent edges.
                    unsafe {
                        for &(anc, al) in valid_ancestors(&ancestors, anc_depth) {
                            bump_pop0(anc, al, 1);
                            path.record_ancestor(anc, al);
                        }
                    }
                    return true;
                }
                let old_ptr = base;
                let old_size = leaf::size_set(kb, pop);
                // SAFETY: edge is a live linear leaf edge.
                let saved_aux = unsafe { *(*edge).aux_bytes() };
                if pop < cap {
                    let new = a.alloc_bytes_plain(leaf::size_set(kb, pop + 1));
                    // SAFETY: copy pop keys around pos into new, set new node, free old allocation.
                    unsafe {
                        leaf::set_realloc_insert(base, new.as_ptr(), kb, pop, pos, k);
                        *edge = Edge::new_node(new.as_ptr(), (*edge).tag_byte());
                        (*edge).set_aux_bytes(saved_aux);
                        (*edge).set_pop0(kb, pop as u64);
                        a.free_bytes_plain(
                            core::ptr::NonNull::new(old_ptr).expect("leaf ptr"),
                            old_size,
                        );
                    }
                    path.clear();
                    // SAFETY: ancestors contains valid parent edges.
                    unsafe {
                        for &(anc, al) in valid_ancestors(&ancestors, anc_depth) {
                            bump_pop0(anc, al, 1);
                            path.record_ancestor(anc, al);
                        }
                    }
                    return true;
                }
                // SAFETY: edge is a live linear leaf edge of pop keys.
                let mut keys = unsafe { leaf_keys(&*edge, kb, pop) };
                keys.insert(pos, k);
                if kb < level {
                    // SAFETY: edge is a live linear leaf edge.
                    let prefix = unsafe { decode_value(&*edge, kb, level) } << (8 * u32::from(kb));
                    for k in &mut keys {
                        *k |= prefix;
                    }
                }
                if keys.len() <= cap {
                    // SAFETY: build_leaf allocates a fresh linear leaf of keys.len() keys.
                    unsafe {
                        build_leaf::<false>(a, &mut *edge, kb, &keys);
                        restore_decode(&mut *edge, kb, level, &saved_aux);
                    }
                } else if kb == 1 {
                    let ptr = a.alloc_node_zeroed_plain::<LeafBitmap1>();
                    // SAFETY: populate fresh LeafBitmap1 and install into edge.
                    unsafe {
                        for &k in &keys {
                            (*ptr.as_ptr()).bitmap.set(k as u8);
                        }
                        *edge = Edge::new_node(ptr.as_ptr().cast(), EdgeType::LeafB1.as_u8());
                        (*edge).set_pop0(1, keys.len() as u64 - 1);
                        restore_decode(&mut *edge, 1, level, &saved_aux);
                    }
                } else {
                    let d = divergence_level(keys[0], keys[keys.len() - 1], level);
                    if d == 1 {
                        let ptr = a.alloc_node_zeroed_plain::<LeafBitmap1>();
                        // SAFETY: populate fresh LeafBitmap1 and install into edge.
                        unsafe {
                            for &k in &keys {
                                (*ptr.as_ptr()).bitmap.set(k as u8);
                            }
                            *edge = Edge::new_node(ptr.as_ptr().cast(), EdgeType::LeafB1.as_u8());
                            (*edge).set_pop0(1, keys.len() as u64 - 1);
                            write_decode(&mut *edge, 1, level, keys[0]);
                        }
                        if level == 1 {
                            path.prefix = key >> 8;
                            path.leaf = ptr.as_ptr();
                            path.leaf1 = core::ptr::null_mut();
                            path.terminal_pop = keys.len() as u16;
                            path.edges[0] = edge;
                            path.levels[0] = 1;
                            path.depth = 1;
                            path.pending_pop = 0;
                        }
                    } else {
                        let bl = d;
                        let ptr = a.alloc_node_zeroed_plain::<BranchL3>();
                        // SAFETY: initialize fresh BranchL3 and re-insert keys.
                        unsafe {
                            (*ptr.as_ptr()).hdr.level = bl;
                            *edge = Edge::new_node(ptr.as_ptr().cast(), EdgeType::BranchL3.as_u8());
                            if bl < level {
                                write_decode(&mut *edge, bl, level, keys[0]);
                            }
                            for &k in &keys {
                                let ins = insert_with_path_flat(a, edge, k, level, path);
                                debug_assert!(ins);
                            }
                            (*edge).set_pop0(bl, keys.len() as u64 - 1);
                        }
                    }
                }
                // SAFETY: free old linear leaf and update ancestors.
                unsafe {
                    a.free_bytes_plain(
                        core::ptr::NonNull::new(old_ptr).expect("leaf ptr"),
                        old_size,
                    );
                    for &(anc, al) in valid_ancestors(&ancestors, anc_depth) {
                        bump_pop0(anc, al, 1);
                        path.record_ancestor(anc, al);
                    }
                }
                return true;
            }

            0x7F => return false,

            _ => {
                let im = ImmedType::from_u8(tag).expect("valid immediate tag");
                debug_assert_eq!(im.key_bytes(), level);
                path.clear();
                let kb = im.key_bytes();
                let k = key_low(key, kb);
                let n = im.key_count() as usize;
                let kb_usize = kb as usize;
                if n == 1 {
                    let mask = if kb >= 8 {
                        u64::MAX
                    } else {
                        (1u64 << (kb * 8)) - 1
                    };
                    // SAFETY: live 1-key immediate edge; read word0.
                    let existing_k = unsafe { (*edge).word0() } & mask;
                    if existing_k == k {
                        return false;
                    }
                    if ImmedType::max_count(kb) >= 2 {
                        let (k0, k1) = if k < existing_k {
                            (k, existing_k)
                        } else {
                            (existing_k, k)
                        };
                        let mut new_payload = [0u8; 15];
                        // SAFETY: new_payload has 15 bytes; 2 keys fit per max_count >= 2.
                        unsafe {
                            write_packed(new_payload.as_mut_ptr(), 0, kb_usize, k0);
                            write_packed(new_payload.as_mut_ptr(), 1, kb_usize, k1);
                        }
                        let mut w0 = [0u8; 8];
                        w0.copy_from_slice(&new_payload[..8]);
                        let mut aux = [0u8; 7];
                        aux.copy_from_slice(&new_payload[8..]);
                        let new_im = ImmedType::new(kb, 2).expect("immediate capacity");
                        // SAFETY: edge is live; ancestors array is valid.
                        unsafe {
                            (*edge).set_imm_bytes(w0);
                            (*edge).set_aux_bytes(aux);
                            (*edge).set_tag(new_im.as_u8());
                            for &(anc, al) in valid_ancestors(&ancestors, anc_depth) {
                                bump_pop0(anc, al, 1);
                                path.record_ancestor(anc, al);
                            }
                        }
                        return true;
                    }
                }
                // SAFETY: live immediate edge.
                let payload = unsafe { (*edge).imm_payload() };
                // SAFETY: payload has 15 bytes; n keys of kb bytes.
                let pos = match unsafe { leaf::locate(payload.as_ptr(), n, kb, k) } {
                    Ok(_) => return false,
                    Err(p) => p,
                };
                if n < ImmedType::max_count(kb) as usize {
                    let mut new_payload = payload;
                    if pos < n {
                        new_payload.copy_within(pos * kb_usize..n * kb_usize, (pos + 1) * kb_usize);
                    }
                    // SAFETY: new_payload has 15 bytes; pos <= n; (n + 1) * kb_usize <= 15.
                    unsafe {
                        write_packed(new_payload.as_mut_ptr(), pos, kb_usize, k);
                    }
                    let mut w0 = [0u8; 8];
                    w0.copy_from_slice(&new_payload[..8]);
                    let mut aux = [0u8; 7];
                    aux.copy_from_slice(&new_payload[8..15]);
                    let new_im = ImmedType::new(kb, (n + 1) as u8).expect("immediate capacity");
                    // SAFETY: edge is a live valid edge; ancestors array is valid.
                    unsafe {
                        (*edge).set_imm_bytes(w0);
                        (*edge).set_aux_bytes(aux);
                        (*edge).set_tag(new_im.as_u8());
                        for &(anc, al) in valid_ancestors(&ancestors, anc_depth) {
                            bump_pop0(anc, al, 1);
                            path.record_ancestor(anc, al);
                        }
                    }
                    return true;
                }
                // Overflow immediate capacity -> build linear leaf.
                let ptr = a.alloc_bytes_plain(leaf::size_set(kb, n + 1));
                let base = ptr.as_ptr();
                // SAFETY: ptr is freshly allocated with size for n + 1 keys; payload has n keys.
                unsafe {
                    if pos > 0 {
                        core::ptr::copy_nonoverlapping(payload.as_ptr(), base, pos * kb_usize);
                    }
                    write_packed(base, pos, kb_usize, k);
                    if pos < n {
                        core::ptr::copy_nonoverlapping(
                            payload.as_ptr().add(pos * kb_usize),
                            base.add((pos + 1) * kb_usize),
                            (n - pos) * kb_usize,
                        );
                    }
                    *edge = Edge::new_node(base, EdgeType::Leaf1 as u8 + (kb - 1));
                    (*edge).set_pop0(kb, n as u64);
                    for &(anc, al) in valid_ancestors(&ancestors, anc_depth) {
                        bump_pop0(anc, al, 1);
                        path.record_ancestor(anc, al);
                    }
                }
                return true;
            }
        }
    }
}

/// Fallback version-bracketed recursive descent for OCC-enabled concurrent sets.
unsafe fn insert_with_path_occ<const OCC: bool, const NESTED: bool>(
    a: &NodeAlloc,
    edge_ptr: *mut Edge,
    key: Key,
    mut level: u8,
    path: &mut InsertPath,
    cover: Cover,
) -> bool {
    // The shared walk only: a plain tree takes the plain body, which
    // edits edges in place (#1086).
    const { assert!(OCC, "the raw-pointer walk serves shared trees only") };
    // The sequential-insert bypass caches raw edge pointers across
    // operations; under OCC every store must sit inside the bracket of the
    // node that contains it, which a cached pointer cannot name. Keep the
    // path inert on this monomorph (#568 PR 3).
    if OCC {
        path.clear();
    }
    loop {
        debug_assert!((1..=8).contains(&level));
        // A local copy of the published edge (#1086): a covered write edits
        // the copy and publishes it with one `Edge::store_at` before its
        // bracket closes, so no `&mut Edge` spans the shared slot and every
        // store is the atomic word pair readers load.
        // SAFETY: `edge_ptr` is the live edge this frame owns per contract.
        let mut cur = unsafe { Edge::load_at::<OCC>(edge_ptr) };
        let edge = &mut cur;
        let tag = edge.tag().expect("valid edge tag");
        match tag {
            EdgeTag::Structural(EdgeType::Null) => {
                if level == 8 {
                    // No 8-byte leaves/immediates: the top starts as a branch.
                    let node = a.alloc_node_zeroed_dispatch::<OCC, BranchL3>();
                    // SAFETY: node is freshly allocated zeroed BranchL3 memory.
                    unsafe {
                        (*node.as_ptr()).hdr.level = level;
                    }
                    cover.begin_if::<OCC, NESTED>(a);
                    *edge = Edge::new_node(node.as_ptr().cast(), EdgeType::BranchL3.as_u8());
                    // SAFETY: the frame's live edge; its bracket is open.
                    unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                    cover.end_if::<OCC, NESTED>(a);
                    path.clear();
                    continue;
                }
                path.clear();
                cover.begin_if::<OCC, NESTED>(a);
                write_immed(edge, level, &[key_low(key, level)]);
                // SAFETY: the frame's live edge; its bracket is open.
                unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                cover.end_if::<OCC, NESTED>(a);
                return true;
            }

            EdgeTag::Immed(im) => {
                debug_assert_eq!(im.key_bytes(), level);
                path.clear();
                let kb = im.key_bytes();
                let k = key_low(key, kb);
                let n = im.key_count() as usize;
                let kb_usize = kb as usize;
                let payload = edge.imm_payload();
                if n == 1 {
                    // SAFETY: payload has 15 bytes; slot 0 is in-bounds.
                    let existing_k = unsafe { read_packed(payload.as_ptr(), 0, kb_usize) };
                    if existing_k == k {
                        return false;
                    }
                    if ImmedType::max_count(kb) >= 2 {
                        let mut new_payload = [0u8; 16];
                        let (k0, k1) = if k < existing_k {
                            (k, existing_k)
                        } else {
                            (existing_k, k)
                        };
                        // SAFETY: new_payload has 16 bytes; 2 keys of kb <= 7 bytes fit per max_count >= 2.
                        unsafe {
                            write_packed(new_payload.as_mut_ptr(), 0, kb_usize, k0);
                            write_packed(new_payload.as_mut_ptr(), 1, kb_usize, k1);
                        }
                        let mut w0 = [0u8; 8];
                        w0.copy_from_slice(&new_payload[..8]);
                        let mut aux = [0u8; 7];
                        aux.copy_from_slice(&new_payload[8..15]);
                        let new_im = ImmedType::new(kb, 2).expect("immediate capacity");
                        cover.begin_if::<OCC, NESTED>(a);
                        edge.set_imm_bytes(w0);
                        edge.set_aux_bytes(aux);
                        edge.set_tag(new_im.as_u8());
                        // SAFETY: the frame's live edge; its bracket is open.
                        unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                        cover.end_if::<OCC, NESTED>(a);
                        return true;
                    }
                }
                // SAFETY: payload has 16 bytes; n keys of kb bytes.
                let pos = match unsafe { leaf::locate(payload.as_ptr(), n, kb, k) } {
                    Ok(_) => return false,
                    Err(p) => p,
                };
                if n < ImmedType::max_count(kb) as usize {
                    let mut new_payload = payload;
                    if pos < n {
                        new_payload.copy_within(pos * kb_usize..n * kb_usize, (pos + 1) * kb_usize);
                    }
                    // SAFETY: new_payload has 16 bytes; pos <= n; (n + 1) * kb_usize <= 15.
                    unsafe {
                        write_packed(new_payload.as_mut_ptr(), pos, kb_usize, k);
                    }
                    let mut w0 = [0u8; 8];
                    w0.copy_from_slice(&new_payload[..8]);
                    let mut aux = [0u8; 7];
                    aux.copy_from_slice(&new_payload[8..15]);
                    let new_im = ImmedType::new(kb, (n + 1) as u8).expect("immediate capacity");
                    cover.begin_if::<OCC, NESTED>(a);
                    edge.set_imm_bytes(w0);
                    edge.set_aux_bytes(aux);
                    edge.set_tag(new_im.as_u8());
                    // SAFETY: the frame's live edge; its bracket is open.
                    unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                    cover.end_if::<OCC, NESTED>(a);
                    return true;
                }
                // Overflow immediate capacity -> build linear leaf.
                let mut keys = StackKeys32::new();
                for i in 0..pos {
                    // SAFETY: i < pos <= n <= 7; payload has 15 bytes.
                    let ki = unsafe { read_packed(payload.as_ptr(), i, kb_usize) };
                    keys.push(ki);
                }
                keys.push(k);
                for i in pos..n {
                    // SAFETY: i < n <= 7; payload has 15 bytes.
                    let ki = unsafe { read_packed(payload.as_ptr(), i, kb_usize) };
                    keys.push(ki);
                }
                cover.begin_if::<OCC, NESTED>(a);
                build_leaf::<OCC>(a, edge, kb, keys.as_slice());
                // SAFETY: the frame's live edge; its bracket is open.
                unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                cover.end_if::<OCC, NESTED>(a);
                return true;
            }

            EdgeTag::Structural(
                t @ (EdgeType::Leaf1
                | EdgeType::Leaf2
                | EdgeType::Leaf3
                | EdgeType::Leaf4
                | EdgeType::Leaf5
                | EdgeType::Leaf6
                | EdgeType::Leaf7),
            ) => {
                path.clear();
                let kb = t.leaf_key_bytes().expect("leaf tag");
                debug_assert!(kb <= level);
                let pop = edge.pop0(kb) as usize + 1;
                if kb < level && !crate::get::decode_matches(edge, key, kb, level) {
                    // The key diverges inside the skipped prefix: expose one
                    // decode digit as a branch level and retry (a chain forms
                    // only along the divergence path).
                    cover.begin_if::<OCC, NESTED>(a);
                    split_skip::<OCC>(a, edge, key, level, pop as u64);
                    // SAFETY: the frame's live edge; its bracket is open.
                    unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                    cover.end_if::<OCC, NESTED>(a);
                    continue;
                }
                let k = key_low(key, kb);
                let base = edge.node_ptr();
                let pos = if pop > 0 {
                    // SAFETY: pop > 0 guarantees slot pop - 1 is in-bounds.
                    let last = unsafe { read_packed(base, pop - 1, kb as usize) };
                    if k > last {
                        pop
                    } else if k == last {
                        return false;
                    } else {
                        // SAFETY: live leaf of `pop` keys per contract.
                        match unsafe { leaf::locate(base, pop, kb, k) } {
                            Ok(_) => return false,
                            Err(p) => p,
                        }
                    }
                } else {
                    0
                };
                let cap = if kb == 1 { LEAF1_CAP } else { LEAF_CAP };
                if pop < cap && leaf::cap_class(pop + 1) == leaf::cap_class(pop) {
                    // Fast path: spare class capacity — shift in place, no
                    // reallocation, no key materialization. Linear leaves
                    // carry no version: the parent's bracket covers the shift.
                    cover.begin_if::<OCC, NESTED>(a);
                    a.assert_bracketed_by(cover.addr(a));
                    // SAFETY: class capacity spare per the check.
                    unsafe {
                        if OCC {
                            leaf::shared_keys::set_insert_at(base, kb, pop, pos, k);
                        } else {
                            leaf::set_insert_at(base, kb, pop, pos, k);
                        }
                    };
                    edge.set_pop0(kb, pop as u64);
                    // SAFETY: the frame's live edge; its bracket is open.
                    unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                    cover.end_if::<OCC, NESTED>(a);
                    path.clear();
                    return true;
                }
                let old_ptr = base;
                let old_size = leaf::size_set(kb, pop);
                let saved_aux = *edge.aux_bytes();
                if pop < cap {
                    // Class-crossing grow that stays this leaf: direct copy
                    // with a gap — the set twin of the map-flavor fix, which
                    // measured -13.27% on churn and up to -25% on inserts.
                    // Form and kb are unchanged, so aux (decode + pop0) is
                    // preserved wholesale and no key widening is needed.
                    let new = a.alloc_bytes_dispatch::<OCC>(leaf::size_set(kb, pop + 1));
                    // SAFETY: live source leaf of `pop` keys; fresh
                    // destination sized for `pop + 1`; `pos <= pop`.
                    unsafe { leaf::set_realloc_insert(base, new.as_ptr(), kb, pop, pos, k) };
                    cover.begin_if::<OCC, NESTED>(a);
                    *edge = Edge::new_node(new.as_ptr(), edge.tag_byte());
                    edge.set_aux_bytes(saved_aux);
                    edge.set_pop0(kb, pop as u64);
                    // SAFETY: the frame's live edge; its bracket is open.
                    unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                    cover.end_if::<OCC, NESTED>(a);
                    // SAFETY: unlinked above; freed with its allocation size.
                    unsafe {
                        a.free_bytes_dispatch::<OCC>(
                            core::ptr::NonNull::new(old_ptr).expect("leaf ptr"),
                            old_size,
                        );
                    }
                    path.clear();
                    return true;
                }
                // Slow path (form conversion). A skipping leaf's keys are
                // widened to full `level`-byte suffixes with its decode
                // prefix, so the conversions below can place the replacement
                // form at the true divergence level.
                // SAFETY: live leaf of `pop` keys per contract.
                let mut keys = unsafe { leaf_keys(edge, kb, pop) };
                keys.insert(pos, k);
                if kb < level {
                    let prefix = decode_value(edge, kb, level) << (8 * u32::from(kb));
                    for k in &mut keys {
                        *k |= prefix;
                    }
                }
                // Every replacement form is published under the parent's
                // bracket; the branch cascade below is built on a private
                // edge first, so no bracket nests on the same word.
                if keys.len() <= cap {
                    cover.begin_if::<OCC, NESTED>(a);
                    build_leaf::<OCC>(a, edge, kb, &keys);
                    restore_decode(edge, kb, level, &saved_aux);
                    // SAFETY: the frame's live edge; its bracket is open.
                    unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                    cover.end_if::<OCC, NESTED>(a);
                } else if kb == 1 {
                    // Level-1 overflow: linear leaf → bitmap leaf (any narrow
                    // pointer carries over).
                    let ptr = a.alloc_node_zeroed_dispatch::<OCC, LeafBitmap1>();
                    // SAFETY: ptr is freshly allocated zeroed LeafBitmap1 memory.
                    unsafe {
                        for &k in &keys {
                            (*ptr.as_ptr()).bitmap.set(k as u8);
                        }
                    }
                    cover.begin_if::<OCC, NESTED>(a);
                    *edge = Edge::new_node(ptr.as_ptr().cast(), EdgeType::LeafB1.as_u8());
                    edge.set_pop0(1, keys.len() as u64 - 1);
                    restore_decode(edge, 1, level, &saved_aux);
                    // SAFETY: the frame's live edge; its bracket is open.
                    unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                    cover.end_if::<OCC, NESTED>(a);
                } else {
                    let d = divergence_level(keys[0], keys[keys.len() - 1], level);
                    if d == 1 {
                        // Narrow-pointer synthesis: every key shares its
                        // digits at levels 2..=kb, so the whole set fits one
                        // bitmap leaf whose decode bytes hold the shared
                        // prefix — no single-child branch chain.
                        let ptr = a.alloc_node_zeroed_dispatch::<OCC, LeafBitmap1>();
                        // SAFETY: ptr is freshly allocated zeroed LeafBitmap1 memory.
                        unsafe {
                            for &k in &keys {
                                (*ptr.as_ptr()).bitmap.set(k as u8);
                            }
                        }
                        cover.begin_if::<OCC, NESTED>(a);
                        *edge = Edge::new_node(ptr.as_ptr().cast(), EdgeType::LeafB1.as_u8());
                        edge.set_pop0(1, keys.len() as u64 - 1);
                        write_decode(edge, 1, level, keys[0]);
                        // SAFETY: the frame's live edge; its bracket is open.
                        unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                        cover.end_if::<OCC, NESTED>(a);
                        path.clear();
                    } else {
                        // Cascade: an empty branch at the divergence level (a
                        // narrow pointer when that sits below the slot; the
                        // root edge has no room for decode bytes, so level-8
                        // slots always branch in place), then re-insert. The
                        // branch is built on a private edge and published
                        // once, so readers never see it empty and no bracket
                        // nests on the parent's word.
                        let bl = if level <= 7 { d } else { level };
                        let node = a.alloc_node_zeroed_dispatch::<OCC, BranchL3>();
                        // SAFETY: node is freshly allocated zeroed BranchL3 memory.
                        unsafe {
                            (*node.as_ptr()).hdr.level = bl;
                        }
                        let mut tmp =
                            Edge::new_node(node.as_ptr().cast(), EdgeType::BranchL3.as_u8());
                        if bl < level {
                            write_decode(&mut tmp, bl, level, keys[0]);
                        }
                        // The subtree is private until the store below, so
                        // its re-inserts bracket a scratch word: not the
                        // parent's (it would flicker for nothing) and not
                        // the new node's own (an upgrade inside the cascade
                        // marks that node obsolete, which needs it even).
                        let mut scratch = 0u32;
                        let private = Cover::Node(&raw mut scratch);
                        for &k in &keys {
                            // SAFETY: freshly built branch subtree owned by `a`.
                            let ins = unsafe {
                                insert_with_path::<OCC, NESTED>(
                                    a, &mut tmp, k, level, path, private,
                                )
                            };
                            debug_assert!(ins);
                        }
                        // pop0 encodes pop-1 and cannot express the transient
                        // empty branch, so the per-insert bumps land one high;
                        // pin the true population once the cascade settles.
                        tmp.set_pop0(bl, keys.len() as u64 - 1);
                        cover.begin_if::<OCC, NESTED>(a);
                        *edge = tmp;
                        // SAFETY: the frame's live edge; its bracket is open.
                        unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                        cover.end_if::<OCC, NESTED>(a);
                    }
                }
                // SAFETY: the old leaf allocation is no longer referenced.
                unsafe {
                    a.free_bytes_dispatch::<OCC>(
                        core::ptr::NonNull::new(old_ptr).expect("leaf ptr"),
                        old_size,
                    );
                }
                return true;
            }

            EdgeTag::Structural(EdgeType::LeafB1) => {
                if level > 1 && !crate::get::decode_matches(edge, key, 1, level) {
                    // Diverges inside the skipped prefix: branch out one
                    // level and retry.
                    let pop = edge.pop0(1) + 1;
                    path.clear();
                    cover.begin_if::<OCC, NESTED>(a);
                    split_skip::<OCC>(a, edge, key, level, pop);
                    // SAFETY: the frame's live edge; its bracket is open.
                    unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                    cover.end_if::<OCC, NESTED>(a);
                    continue;
                }
                // The parent branch's bracket covers this leaf's payload
                // for concurrent readers (bitmap leaves carry no live
                // version).
                cover.begin_if::<OCC, NESTED>(a);
                a.assert_bracketed_by(cover.addr(a));
                // SAFETY: live LeafBitmap1 per contract; reached through the
                // raw pointer, since readers read this bitmap concurrently
                // (#1086).
                let node = edge.node_ptr().cast::<LeafBitmap1>();
                // SAFETY: as above; the parent's bracket is open.
                if !unsafe {
                    crate::bits::shared_bitmap::set::<OCC>(&raw mut (*node).bitmap, digit(key, 1))
                } {
                    // SAFETY: the frame's live edge; its bracket is open.
                    unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                    cover.end_if::<OCC, NESTED>(a);
                    return false;
                }
                let pop = edge.pop0(1) as usize + 2; // old pop + the new key
                if pop == 256 && level == 1 {
                    // Full-expanse edges cover their entire current expanse,
                    // so the conversion only applies to non-skipping leaves.
                    let ptr = core::ptr::NonNull::new(edge.node_ptr().cast::<LeafBitmap1>());
                    // SAFETY: node no longer referenced after the tag swap.
                    unsafe { a.free_node_dispatch::<OCC, _>(ptr.expect("leaf ptr")) };
                    *edge = Edge::NULL;
                    edge.set_tag(EdgeType::FullExpanse.as_u8());
                    edge.set_pop0(1, 255);
                    path.clear();
                } else {
                    edge.set_pop0(1, pop as u64 - 1);
                    path.clear();
                }
                // SAFETY: the frame's live edge; its bracket is open.
                unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                cover.end_if::<OCC, NESTED>(a);
                return true;
            }

            EdgeTag::Structural(EdgeType::FullExpanse) => return false,

            EdgeTag::Structural(t @ (EdgeType::BranchL3 | EdgeType::BranchL7)) => {
                debug_assert!(level >= 2);
                // SAFETY: live branch per contract.
                let bl = unsafe { branch_form_level(edge, t, level) };
                if bl < level && !crate::get::decode_matches(edge, key, bl, level) {
                    // Diverges inside the skipped prefix: branch out one
                    // level and retry.
                    let pop = edge.pop0(bl) + 1;
                    path.clear();
                    cover.begin_if::<OCC, NESTED>(a);
                    split_skip::<OCC>(a, edge, key, level, pop);
                    // SAFETY: the frame's live edge; its bracket is open.
                    unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                    cover.end_if::<OCC, NESTED>(a);
                    continue;
                }
                let d = digit(key, bl);
                let is_l3 = matches!(t, EdgeType::BranchL3);
                // SAFETY: live branch node per contract; header/edges layouts
                // are identical prefixes apart from the edge-array length.
                let (hdr_find, num) = unsafe {
                    if is_l3 {
                        let b = &*edge.node_ptr().cast::<BranchL3>();
                        let num = b.hdr.num as usize;
                        let found = if num >= 1 && b.hdr.digits[0] == d {
                            Some(0)
                        } else if num >= 2 && b.hdr.digits[1] == d {
                            Some(1)
                        } else if num >= 3 && b.hdr.digits[2] == d {
                            Some(2)
                        } else {
                            None
                        };
                        (found, num)
                    } else {
                        let b = &*edge.node_ptr().cast::<BranchL7>();
                        (b.hdr.find(d), b.hdr.num as usize)
                    }
                };
                if let Some(slot) = hdr_find {
                    // SAFETY: slot < num ≤ capacity; child subtree well-formed.
                    // The descent is not bracketed here: the child frame
                    // brackets its own stores with this node's version
                    // (`inner`), and this node's version is left even while
                    // the child works, so readers on other slots proceed.
                    let inserted = unsafe {
                        if is_l3 {
                            let b = edge.node_ptr().cast::<BranchL3>();
                            let inner = Cover::Node(&raw mut (*b).hdr.version);
                            inner.nest_begin::<OCC, NESTED>(a);
                            let r = insert_with_path_occ::<OCC, NESTED>(
                                a,
                                (&raw mut (*b).edges).cast::<Edge>().add(slot),
                                key,
                                bl - 1,
                                path,
                                inner,
                            );
                            inner.nest_end::<OCC, NESTED>(a);
                            r
                        } else {
                            let b = edge.node_ptr().cast::<BranchL7>();
                            let inner = Cover::Node(&raw mut (*b).hdr.version);
                            inner.nest_begin::<OCC, NESTED>(a);
                            let r = insert_with_path_occ::<OCC, NESTED>(
                                a,
                                (&raw mut (*b).edges).cast::<Edge>().add(slot),
                                key,
                                bl - 1,
                                path,
                                inner,
                            );
                            inner.nest_end::<OCC, NESTED>(a);
                            r
                        }
                    };
                    if inserted {
                        // The population lives in this node's incoming edge,
                        // which the parent's word covers.
                        cover.begin_if::<OCC, NESTED>(a);
                        // SAFETY: edge is a valid live edge.
                        unsafe { bump_pop0(edge, bl, 1) };
                        // SAFETY: the frame's live edge; its bracket is open.
                        unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                        cover.end_if::<OCC, NESTED>(a);
                        path.record_ancestor(edge_ptr, level);
                    }
                    return inserted;
                }
                let cap = if is_l3 { BRANCH_L3_CAP } else { BRANCH_L7_CAP };
                if num == cap {
                    path.clear();
                    // The rebuild rewrites this node's incoming edge: the
                    // parent's word covers it.
                    cover.begin_if::<OCC, NESTED>(a);
                    // SAFETY: upgrade rebuilds the node; subtree stays owned.
                    unsafe {
                        if is_l3 {
                            upgrade_l3_to_l7::<OCC>(a, edge);
                        } else {
                            upgrade_l7_to_b::<OCC>(a, edge);
                        }
                    }
                    // SAFETY: the frame's live edge; its bracket is open.
                    unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                    cover.end_if::<OCC, NESTED>(a);
                    continue;
                }
                // Open the new slot under this node's own bracket, close it,
                // then let the child frame fill the slot under the same word.
                // SAFETY: live branch; slot arithmetic bounded by capacity.
                let inserted = unsafe {
                    if is_l3 {
                        let b = edge.node_ptr().cast::<BranchL3>();
                        let inner = Cover::Node(&raw mut (*b).hdr.version);
                        inner.nest_begin::<OCC, NESTED>(a);
                        inner.begin_if::<OCC, NESTED>(a);
                        let slot = if OCC {
                            crate::node::linear_insert_at_shared(
                                &raw mut (*b).hdr,
                                (&raw mut (*b).edges).cast::<Edge>(),
                                num,
                                d,
                                Edge::NULL,
                            )
                        } else {
                            let slot = linear_insert_slot_l3(
                                &mut (*b).hdr.digits,
                                &mut (*b).edges,
                                num,
                                d,
                            );
                            (*b).hdr.num += 1;
                            (*b).hdr.add_presence(d);
                            slot
                        };
                        inner.end_if::<OCC, NESTED>(a);
                        let r = insert_with_path_occ::<OCC, NESTED>(
                            a,
                            (&raw mut (*b).edges).cast::<Edge>().add(slot),
                            key,
                            bl - 1,
                            path,
                            inner,
                        );
                        inner.nest_end::<OCC, NESTED>(a);
                        r
                    } else {
                        let b = edge.node_ptr().cast::<BranchL7>();
                        let inner = Cover::Node(&raw mut (*b).hdr.version);
                        inner.nest_begin::<OCC, NESTED>(a);
                        inner.begin_if::<OCC, NESTED>(a);
                        let slot = if OCC {
                            crate::node::linear_insert_at_shared(
                                &raw mut (*b).hdr,
                                (&raw mut (*b).edges).cast::<Edge>(),
                                num,
                                d,
                                Edge::NULL,
                            )
                        } else {
                            let slot =
                                linear_insert_slot(&mut (*b).hdr.digits, &mut (*b).edges, num, d);
                            (*b).hdr.num += 1;
                            (*b).hdr.add_presence(d);
                            slot
                        };
                        inner.end_if::<OCC, NESTED>(a);
                        let r = insert_with_path_occ::<OCC, NESTED>(
                            a,
                            (&raw mut (*b).edges).cast::<Edge>().add(slot),
                            key,
                            bl - 1,
                            path,
                            inner,
                        );
                        inner.nest_end::<OCC, NESTED>(a);
                        r
                    }
                };
                debug_assert!(inserted);
                cover.begin_if::<OCC, NESTED>(a);
                // SAFETY: edge is a valid live edge.
                unsafe { bump_pop0(edge, bl, 1) };
                // SAFETY: the frame's live edge; its bracket is open.
                unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                cover.end_if::<OCC, NESTED>(a);
                path.record_ancestor(edge_ptr, level);
                return true;
            }

            EdgeTag::Structural(EdgeType::BranchB) => {
                debug_assert!(level >= 2);
                // SAFETY: live branch per contract.
                let bl = unsafe { branch_form_level(edge, EdgeType::BranchB, level) };
                if bl < level && !crate::get::decode_matches(edge, key, bl, level) {
                    let pop = edge.pop0(bl) + 1;
                    path.clear();
                    cover.begin_if::<OCC, NESTED>(a);
                    split_skip::<OCC>(a, edge, key, level, pop);
                    // SAFETY: the frame's live edge; its bracket is open.
                    unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                    cover.end_if::<OCC, NESTED>(a);
                    continue;
                }
                let slot_level = level;
                let d = digit(key, bl);
                // Live BranchB per contract, reached through the raw pointer: readers
                // read its bitmap and arrays while this writer changes them (#1086).
                let b = edge.node_ptr().cast::<BranchB>();
                // SAFETY: live BranchB; readers read it concurrently, so every access goes through the raw pointer (#1086).
                let inner = Cover::Node(unsafe { &raw mut (*b).version });
                // SAFETY: live BranchB; readers read it concurrently, so every access goes through the raw pointer (#1086).
                if let Some(slot) = unsafe {
                    crate::bits::shared_bitmap::test_and_subexpanse_rank::<OCC>(
                        &raw const (*b).bitmap,
                        d,
                    )
                } {
                    // SAFETY: live BranchB; readers read it concurrently, so every access goes through the raw pointer (#1086).
                    let sub = unsafe { (*b).subarrays[(d >> 5) as usize] };
                    inner.nest_begin::<OCC, NESTED>(a);
                    // SAFETY: bitmap/subarray consistency invariant. The
                    // descent is not bracketed (see the L3 arm).
                    let inserted = unsafe {
                        insert_with_path_occ::<OCC, NESTED>(
                            a,
                            sub.add(slot),
                            key,
                            bl - 1,
                            path,
                            inner,
                        )
                    };
                    inner.nest_end::<OCC, NESTED>(a);
                    if inserted {
                        cover.begin_if::<OCC, NESTED>(a);
                        // SAFETY: edge is a valid live edge.
                        unsafe { bump_pop0(edge, bl, 1) };
                        // SAFETY: the frame's live edge; its bracket is open.
                        unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                        cover.end_if::<OCC, NESTED>(a);
                        path.record_ancestor(edge_ptr, level);
                    }
                    return inserted;
                }
                // SAFETY: live BranchB; readers read it concurrently, so every access goes through the raw pointer (#1086).
                if unsafe { crate::bits::shared_bitmap::count::<OCC>(&raw const (*b).bitmap) }
                    as usize
                    + 1
                    > BRANCHB_UP
                {
                    if bl < slot_level {
                        // BranchU has no header level, so it cannot skip:
                        // materialize the level just above the form and retry.
                        let pop = edge.pop0(bl) + 1;
                        path.clear();
                        cover.begin_if::<OCC, NESTED>(a);
                        wrap_skip_level::<OCC>(a, edge, bl + 1, slot_level, pop);
                        // SAFETY: the frame's live edge; its bracket is open.
                        unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                        cover.end_if::<OCC, NESTED>(a);
                        level = slot_level;
                        continue;
                    }
                    path.clear();
                    cover.begin_if::<OCC, NESTED>(a);
                    // SAFETY: upgrade rebuilds the node; subtree stays owned
                    // (the guard above ensures it sits at its slot level).
                    unsafe {
                        upgrade_b_to_u::<OCC>(a, edge);
                    }
                    // SAFETY: the frame's live edge; its bracket is open.
                    unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                    cover.end_if::<OCC, NESTED>(a);
                    level = slot_level;
                    continue;
                }
                // Grow this subexpanse's packed array by one slot at the rank
                // (bracketed by this node's word: the shift/realloc and the
                // bitmap set mutate state a reader may be traversing; the
                // descent that follows is not).
                let sub = (d >> 5) as usize;
                // SAFETY: live BranchB; readers read it concurrently, so every access goes through the raw pointer (#1086).
                let old_n = unsafe { (*b).pop_counts[sub] } as usize;
                // SAFETY: live BranchB; readers read it concurrently, so every access goes through the raw pointer (#1086).
                let rank = unsafe {
                    crate::bits::shared_bitmap::subexpanse_rank::<OCC>(&raw const (*b).bitmap, d)
                } as usize;
                inner.nest_begin::<OCC, NESTED>(a);
                inner.begin_if::<OCC, NESTED>(a);
                if old_n > 0 && leaf::cap_class(old_n + 1) == leaf::cap_class(old_n) {
                    // Fast path: spare class capacity — shift in place.
                    // SAFETY: the subarray holds cap_class(old_n) slots.
                    unsafe {
                        let arr = (*b).subarrays[sub];
                        if OCC {
                            crate::node::edges_shift_up_shared(arr, rank, old_n - rank);
                            Edge::store_at::<true>(arr.add(rank), Edge::NULL);
                        } else {
                            core::ptr::copy(arr.add(rank), arr.add(rank + 1), old_n - rank);
                            arr.add(rank).write(Edge::NULL);
                        }
                    }
                } else {
                    let new = a
                        .alloc_bytes_dispatch::<OCC>(sub_edges_size(old_n + 1))
                        .cast::<Edge>();
                    // SAFETY: copying old_n live edges around the inserted
                    // slot into cap_class(old_n + 1) slots; the empty case
                    // touches no old pointer.
                    unsafe {
                        if old_n > 0 {
                            let old = (*b).subarrays[sub];
                            new.as_ptr().copy_from_nonoverlapping(old, rank);
                            new.as_ptr()
                                .add(rank + 1)
                                .copy_from_nonoverlapping(old.add(rank), old_n - rank);
                            a.free_bytes_dispatch::<OCC>(
                                core::ptr::NonNull::new(old.cast()).expect("subarray"),
                                sub_edges_size(old_n),
                            );
                        }
                        new.as_ptr().add(rank).write(Edge::NULL);
                    }
                    // SAFETY: live BranchB; readers read it concurrently, so every access goes through the raw pointer (#1086).
                    unsafe {
                        crate::bits::shared_word::store_ptr::<OCC, Edge>(
                            (&raw mut (*b).subarrays).cast::<*mut Edge>().add(sub),
                            new.as_ptr(),
                        );
                    }
                }
                // SAFETY: live BranchB; readers read it concurrently, so every access goes through the raw pointer (#1086).
                unsafe {
                    if OCC {
                        crate::node::set_pop_count_at(b, sub, (old_n + 1) as u16);
                    } else {
                        (*b).pop_counts[sub] = (old_n + 1) as u16;
                    }
                }
                // SAFETY: live BranchB; readers read it concurrently, so every access goes through the raw pointer (#1086).
                unsafe { crate::bits::shared_bitmap::set::<OCC>(&raw mut (*b).bitmap, d) };
                inner.end_if::<OCC, NESTED>(a);
                inner.nest_end::<OCC, NESTED>(a);
                inner.nest_begin::<OCC, NESTED>(a);
                // SAFETY: fresh null child slot within the subarray.
                let inserted = unsafe {
                    insert_with_path_occ::<OCC, NESTED>(
                        a,
                        (*b).subarrays[sub].add(rank),
                        key,
                        bl - 1,
                        path,
                        inner,
                    )
                };
                inner.nest_end::<OCC, NESTED>(a);
                debug_assert!(inserted);
                cover.begin_if::<OCC, NESTED>(a);
                // SAFETY: edge is a valid live edge.
                unsafe { bump_pop0(edge, bl, 1) };
                // SAFETY: the frame's live edge; its bracket is open.
                unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                cover.end_if::<OCC, NESTED>(a);
                path.record_ancestor(edge_ptr, level);
                return true;
            }

            EdgeTag::Structural(EdgeType::BranchU) => {
                debug_assert!(level >= 2);
                let d = digit(key, level);
                // SAFETY: live BranchU per contract (never skipping).
                let b = edge.node_ptr().cast::<BranchU>();
                // SAFETY: as above; a field projection, no reference.
                let inner = Cover::Node(unsafe { &raw mut (*b).version });
                // SAFETY: live branch; `d` indexes its 256 slots.
                let was_null = OCC && unsafe { (*b).edges[d as usize].is_null() };
                inner.nest_begin::<OCC, NESTED>(a);
                // SAFETY: child subtree well-formed (or null) per contract;
                // the child frame brackets its stores with `inner`.
                let inserted = unsafe {
                    insert_with_path_occ::<OCC, NESTED>(
                        a,
                        (&raw mut (*b).edges).cast::<Edge>().add(d as usize),
                        key,
                        level - 1,
                        path,
                        inner,
                    )
                };
                if was_null && inserted {
                    // SAFETY: the exclusive walk is the branch's one writer.
                    unsafe { branch_u_note_fill::<OCC>(b) };
                }
                inner.nest_end::<OCC, NESTED>(a);
                if inserted {
                    cover.begin_if::<OCC, NESTED>(a);
                    // SAFETY: edge is a valid live edge.
                    unsafe { bump_pop0(edge, level, 1) };
                    // SAFETY: the frame's live edge; its bracket is open.
                    unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                    cover.end_if::<OCC, NESTED>(a);
                    path.record_ancestor(edge_ptr, level);
                }
                return inserted;
            }
        }
    }
}

/// L3 → L7: copy the three children into a bigger node.
///
/// # Safety
///
/// `edge` must reference a live, full `BranchL3` owned by `a`.
pub(crate) unsafe fn upgrade_l3_to_l7<const OCC: bool>(a: &NodeAlloc, edge: &mut Edge) {
    crate::occ_stats::note_branch_replacement();
    // SAFETY: live BranchL3 per contract.
    let old = unsafe { &*edge.node_ptr().cast::<BranchL3>() };
    let new = a.alloc_node_zeroed_dispatch::<OCC, BranchL7>();
    // SAFETY: new is freshly allocated zeroed BranchL7 memory; old is live BranchL3.
    unsafe {
        core::ptr::addr_of_mut!((*new.as_ptr()).hdr).write(old.hdr);
        core::ptr::copy_nonoverlapping(
            old.edges.as_ptr(),
            (*new.as_ptr()).edges.as_mut_ptr(),
            BRANCH_L3_CAP,
        );
    }
    let aux = *edge.aux_bytes();
    // The old node is about to become unreachable: make its version
    // permanently odd before the slot changes and before it is retired, so
    // a reader still covered by it restarts (`occ::version_obsolete_if`).
    // SAFETY: live node owned by `a`; its shared borrow above is not used
    // again, and this node's own bracket is not open here.
    unsafe {
        crate::occ::version_obsolete_if::<OCC>(
            &raw mut (*edge.node_ptr().cast::<BranchL3>()).hdr.version,
        );
    }
    // SAFETY: old node no longer referenced.
    unsafe {
        a.free_node_dispatch::<OCC, BranchL3>(
            core::ptr::NonNull::new(edge.node_ptr().cast::<BranchL3>()).unwrap(),
        )
    };
    *edge = Edge::new_node(new.as_ptr().cast(), EdgeType::BranchL7.as_u8());
    edge.set_aux_bytes(aux);
}

/// L7 → BranchB: distribute the seven children into bitmap subarrays.
///
/// # Safety
///
/// `edge` must reference a live, full `BranchL7` owned by `a`.
pub(crate) unsafe fn upgrade_l7_to_b<const OCC: bool>(a: &NodeAlloc, edge: &mut Edge) {
    crate::occ_stats::note_branch_replacement();
    // SAFETY: live BranchL7 per contract.
    let old = unsafe { &*edge.node_ptr().cast::<BranchL7>() };
    let new = a.alloc_node_zeroed_dispatch::<OCC, BranchB>();
    // SAFETY: new is freshly allocated zeroed BranchB memory; old is live BranchL7.
    unsafe {
        (*new.as_ptr()).level = old.hdr.level;
        // Count digits per subexpanse first, then pack per-subexpanse arrays.
        for i in 0..old.hdr.num as usize {
            (*new.as_ptr()).pop_counts[(old.hdr.digits[i] >> 5) as usize] += 1;
        }
        for sub in 0..8 {
            let n = (*new.as_ptr()).pop_counts[sub] as usize;
            if n > 0 {
                (*new.as_ptr()).subarrays[sub] = a
                    .alloc_bytes_dispatch::<OCC>(sub_edges_size(n))
                    .cast::<Edge>()
                    .as_ptr();
            }
        }
        let mut filled = [0usize; 8];
        for i in 0..old.hdr.num as usize {
            let d = old.hdr.digits[i];
            let sub = (d >> 5) as usize;
            (*new.as_ptr()).bitmap.set(d);
            // SAFETY: filled[sub] < pop_counts[sub] slots just allocated.
            (*new.as_ptr()).subarrays[sub]
                .add(filled[sub])
                .write(old.edges[i]);
            filled[sub] += 1;
        }
    }
    let aux = *edge.aux_bytes();
    // The old node is about to become unreachable: make its version
    // permanently odd before the slot changes and before it is retired, so
    // a reader still covered by it restarts (`occ::version_obsolete_if`).
    // SAFETY: live node owned by `a`; its shared borrow above is not used
    // again, and this node's own bracket is not open here.
    unsafe {
        crate::occ::version_obsolete_if::<OCC>(
            &raw mut (*edge.node_ptr().cast::<BranchL7>()).hdr.version,
        );
    }
    // SAFETY: old node no longer referenced.
    unsafe {
        a.free_node_dispatch::<OCC, BranchL7>(
            core::ptr::NonNull::new(edge.node_ptr().cast::<BranchL7>()).unwrap(),
        )
    };
    *edge = Edge::new_node(new.as_ptr().cast(), EdgeType::BranchB.as_u8());
    edge.set_aux_bytes(aux);
}

/// BranchB → BranchU: flatten the subarrays into 256 direct slots.
///
/// # Safety
///
/// `edge` must reference a live **non-skipping** `BranchB` owned by `a`
/// (`BranchU` has no header level; callers wrap a skipping node first).
pub(crate) unsafe fn upgrade_b_to_u<const OCC: bool>(a: &NodeAlloc, edge: &mut Edge) {
    crate::occ_stats::note_branch_replacement();
    let new = a.alloc_node_zeroed_dispatch::<OCC, BranchU>();
    // SAFETY: live BranchB; subexpanse `sub`'s subarray holds one child per
    // set bit of its word, so `src` stays within it.
    unsafe {
        let old = &*edge.node_ptr().cast::<BranchB>();
        let u = &mut *new.as_ptr();
        // Each subexpanse's subarray holds its children in digit order, so
        // walk its 32 bits and the subarray together.
        let mut children = 0usize;
        for sub in 0..8 {
            let mut bits = (old.bitmap.words[sub / 2] >> ((sub % 2) * 32)) as u32;
            let mut src = old.subarrays[sub].cast_const();
            while bits != 0 {
                let dig = (sub << 5) | bits.trailing_zeros() as usize;
                u.edges[dig] = *src;
                src = src.add(1);
                bits &= bits - 1;
                children += 1;
            }
        }
        branch_u_init_count::<OCC>(new.as_ptr(), children);
        for sub in 0..8 {
            let n = old.pop_counts[sub] as usize;
            if n > 0 {
                a.free_bytes_dispatch::<OCC>(
                    core::ptr::NonNull::new(old.subarrays[sub].cast()).unwrap(),
                    sub_edges_size(n),
                );
            }
        }
    }
    let mut aux = *edge.aux_bytes();
    // The new branch's slot bound (#1679) starts at 0, whatever the
    // `BranchB` edge held in that byte: the bound must never exceed the new
    // branch's non-null slots, and only a `BranchU` edge's byte is kept
    // meaningful. At level 7 the byte is `pop0`'s and is kept.
    // SAFETY: the live `BranchB`, freed only below.
    if unsafe { (*edge.node_ptr().cast::<BranchB>()).level }
        <= crate::node::BRANCH_U_EDGE_BOUND_MAX_LEVEL
    {
        aux[crate::node::BRANCH_U_EDGE_BOUND_BYTE] = 0;
    }
    // The old node is about to become unreachable: make its version
    // permanently odd before the slot changes and before it is retired, so
    // a reader still covered by it restarts (`occ::version_obsolete_if`).
    // SAFETY: live node owned by `a`; its shared borrow above is not used
    // again, and this node's own bracket is not open here.
    unsafe {
        crate::occ::version_obsolete_if::<OCC>(
            &raw mut (*edge.node_ptr().cast::<BranchB>()).version,
        );
    }
    // SAFETY: old node no longer referenced.
    unsafe {
        a.free_node_dispatch::<OCC, BranchB>(
            core::ptr::NonNull::new(edge.node_ptr().cast::<BranchB>()).unwrap(),
        )
    };
    *edge = Edge::new_node(new.as_ptr().cast(), EdgeType::BranchU.as_u8());
    edge.set_aux_bytes(aux);
}

/// One decompression step of a full expanse at `level` above 1: a `BranchU`
/// whose 256 children are full expanses one level down. The node is private
/// to the caller until it stores the edge.
///
/// Out of line: a removal reaches it only when its key sits in a full
/// expanse. Inlined, the allocation and the 256-edge fill are part of the
/// removal walk's body, and what the allocator does for a `BranchU` then
/// decides code on the walk's other paths.
#[inline(never)]
fn full_expanse_branch_u<const OCC: bool>(a: &NodeAlloc, level: u8) -> core::ptr::NonNull<BranchU> {
    debug_assert!((2..=8).contains(&level));
    let ptr = a.alloc_node_zeroed_dispatch::<OCC, BranchU>();
    // SAFETY: ptr is freshly allocated zeroed BranchU memory.
    unsafe {
        for child in &mut (*ptr.as_ptr()).edges {
            child.set_tag(EdgeType::FullExpanse.as_u8());
            child.set_pop0(level - 1, pow256(level - 1) - 1);
        }
        branch_u_init_count::<OCC>(ptr.as_ptr(), crate::types::BRANCH_FANOUT);
    }
    ptr
}

/// Removes `key` from the subtree at `edge`; returns `true` if removed.
///
/// `cover` is the version word of the node whose slot `edge` is (the tree
/// word at the top). Every store this frame makes to `*edge`, or to the
/// leaf / immediate / subarray payload it points at, is bracketed by
/// `cover`; a branch child's frame is entered *unbracketed* with this node's
/// own word as its cover, so a node's word is odd only while one frame
/// stores into that node.
///
/// # Safety
///
/// Same contract as [`insert`].
pub(crate) unsafe fn remove<const OCC: bool, const NESTED: bool>(
    a: &NodeAlloc,
    edge: &mut Edge,
    key: Key,
    level: u8,
    cover: Cover,
) -> bool {
    // The plain walk only: it edits edges through `&mut`, which a shared
    // tree's readers would alias (#1086); a shared tree takes the copy.
    const { assert!(!OCC, "the plain walk serves unshared trees only") };
    // One `popcnt` check per operation, here at walk entry (see
    // `get::test_set`); the walk's recursion stays inside the clone chosen.
    #[cfg(all(target_arch = "x86_64", not(target_feature = "popcnt")))]
    if crate::bits::popcnt_rt::available() {
        // SAFETY: forwarded contract; `available()` reported `popcnt`.
        return unsafe { remove_popcnt::<NESTED>(a, edge, key, level, cover) };
    }
    #[cfg(all(target_arch = "x86_64", not(target_feature = "popcnt")))]
    // SAFETY: forwarded contract.
    unsafe {
        remove_swar::<NESTED>(a, edge, key, level, cover)
    }
    // No dispatch on this target: the body runs here, and its recursion
    // calls back into this function, as before the dispatch existed.
    #[cfg(not(all(target_arch = "x86_64", not(target_feature = "popcnt"))))]
    // SAFETY: forwarded contract.
    unsafe {
        remove_body::<false, NESTED, false>(a, edge, key, level, cover)
    }
}

/// One recursive step of the plain walk, staying in the clone `POP` names.
///
/// # Safety
///
/// Same contract as [`remove`].
#[inline(always)]
unsafe fn remove_step<const OCC: bool, const NESTED: bool, const POP: bool>(
    a: &NodeAlloc,
    edge: &mut Edge,
    key: Key,
    level: u8,
    cover: Cover,
) -> bool {
    const { assert!(!OCC, "the plain walk serves unshared trees only") };
    #[cfg(all(target_arch = "x86_64", not(target_feature = "popcnt")))]
    if POP {
        // SAFETY: forwarded contract; `POP` is set only inside the popcnt
        // clone, which runs only where `popcnt_rt::available()` held.
        return unsafe { remove_popcnt::<NESTED>(a, edge, key, level, cover) };
    }
    #[cfg(all(target_arch = "x86_64", not(target_feature = "popcnt")))]
    // SAFETY: forwarded contract.
    unsafe {
        remove_swar::<NESTED>(a, edge, key, level, cover)
    }
    #[cfg(not(all(target_arch = "x86_64", not(target_feature = "popcnt"))))]
    // SAFETY: forwarded contract.
    unsafe {
        remove::<OCC, NESTED>(a, edge, key, level, cover)
    }
}

/// The portable clone of the plain walk.
///
/// # Safety
///
/// Same contract as [`remove`].
#[cfg(all(target_arch = "x86_64", not(target_feature = "popcnt")))]
#[inline(never)]
unsafe fn remove_swar<const NESTED: bool>(
    a: &NodeAlloc,
    edge: &mut Edge,
    key: Key,
    level: u8,
    cover: Cover,
) -> bool {
    // SAFETY: forwarded contract.
    unsafe { remove_body::<false, NESTED, false>(a, edge, key, level, cover) }
}

/// The plain walk compiled with `popcnt`: the `inline(always)` body adopts
/// the feature, so its bitmap ranks and counts lower to `popcnt`.
///
/// # Safety
///
/// Same contract as [`remove`]; the CPU must support `popcnt`.
#[cfg(all(target_arch = "x86_64", not(target_feature = "popcnt")))]
#[target_feature(enable = "popcnt")]
unsafe fn remove_popcnt<const NESTED: bool>(
    a: &NodeAlloc,
    edge: &mut Edge,
    key: Key,
    level: u8,
    cover: Cover,
) -> bool {
    // SAFETY: forwarded contract; `popcnt` support is the caller's.
    unsafe { remove_body::<false, NESTED, true>(a, edge, key, level, cover) }
}

/// The plain walk's body, shared by both clones.
///
/// # Safety
///
/// Same contract as [`remove`].
#[inline(always)]
unsafe fn remove_body<const OCC: bool, const NESTED: bool, const POP: bool>(
    a: &NodeAlloc,
    edge: &mut Edge,
    key: Key,
    level: u8,
    cover: Cover,
) -> bool {
    // The plain walk only: it edits edges through `&mut`, which a shared
    // tree's readers would alias (#1086); a shared tree takes the copy.
    const { assert!(!OCC, "the plain walk serves unshared trees only") };
    debug_assert!((1..=8).contains(&level));
    let tag = edge.tag().expect("valid edge tag");
    match tag {
        EdgeTag::Structural(EdgeType::Null) => false,

        EdgeTag::Immed(im) => {
            let kb = im.key_bytes();
            debug_assert_eq!(kb, level);
            let k = key_low(key, kb);
            let n = im.key_count() as usize;
            let payload = edge.imm_payload();
            if n == 1 {
                // SAFETY: single-key immediate payload has 1 key of kb bytes.
                let existing_k = unsafe { read_packed(payload.as_ptr(), 0, kb as usize) };
                if existing_k == k {
                    // The immediate is the parent's slot: its word covers it.
                    cover.begin_if::<OCC, NESTED>(a);
                    *edge = Edge::NULL;
                    cover.end_if::<OCC, NESTED>(a);
                    return true;
                }
                return false;
            }
            // SAFETY: payload holds n packed keys of kb bytes.
            let pos = match unsafe { leaf::locate(payload.as_ptr(), n, kb, k) } {
                Ok(p) => p,
                Err(_) => return false,
            };
            let mut new_payload = payload;
            let kb_usize = kb as usize;
            new_payload.copy_within((pos + 1) * kb_usize..n * kb_usize, pos * kb_usize);
            new_payload[((n - 1) * kb_usize)..].fill(0);
            let new_im = ImmedType::new(kb, (n - 1) as u8).expect("immediate capacity");
            let mut w0 = [0u8; 8];
            w0.copy_from_slice(&new_payload[..8]);
            let mut aux = [0u8; 7];
            aux.copy_from_slice(&new_payload[8..15]);
            cover.begin_if::<OCC, NESTED>(a);
            edge.set_imm_bytes(w0);
            edge.set_aux_bytes(aux);
            edge.set_tag(new_im.as_u8());
            cover.end_if::<OCC, NESTED>(a);
            true
        }

        EdgeTag::Structural(
            t @ (EdgeType::Leaf1
            | EdgeType::Leaf2
            | EdgeType::Leaf3
            | EdgeType::Leaf4
            | EdgeType::Leaf5
            | EdgeType::Leaf6
            | EdgeType::Leaf7),
        ) => {
            let kb = t.leaf_key_bytes().expect("leaf tag");
            debug_assert!(kb <= level);
            if kb < level && !crate::get::decode_matches(edge, key, kb, level) {
                return false;
            }
            let pop = edge.pop0(kb) as usize + 1;
            let k = key_low(key, kb);
            let base = edge.node_ptr();
            // SAFETY: live leaf of `pop` keys per contract.
            let pos = match unsafe { leaf::locate(base, pop, kb, k) } {
                Ok(pos) => pos,
                Err(_) => return false,
            };
            if pop > ImmedType::max_count(level) as usize
                && leaf::cap_class(pop - 1) == leaf::cap_class(pop)
            {
                // Fast path: stays a leaf in the same class — shift left
                // in place. Linear leaves carry no version; the parent's
                // word (`cover`) brackets the shift and the edge store.
                cover.begin_if::<OCC, NESTED>(a);
                a.assert_bracketed_by(cover.addr(a));
                // SAFETY: pos < pop; same-class allocation.
                unsafe { leaf::set_remove_at(base, kb, pop, pos) };
                edge.set_pop0(kb, pop as u64 - 2);
                cover.end_if::<OCC, NESTED>(a);
                return true;
            }
            if pop >= 2 && pop > ImmedType::max_count(level) as usize {
                // Class-crossing shrink that stays this leaf (the
                // hysteresis band keeps it one below the immediate
                // boundary): direct copy with the slot elided — the set
                // twin of the map-flavor fix. The copy fills a private
                // allocation; only the slot rewrite is published.
                let new = a.alloc_bytes_dispatch::<OCC>(leaf::size_set(kb, pop - 1));
                // SAFETY: live source leaf of `pop >= 2` keys; fresh
                // destination sized for `pop - 1`; `pos < pop`.
                unsafe { leaf::set_realloc_remove(base, new.as_ptr(), kb, pop, pos) };
                let saved_aux = *edge.aux_bytes();
                cover.begin_if::<OCC, NESTED>(a);
                *edge = Edge::new_node(new.as_ptr(), edge.tag_byte());
                edge.set_aux_bytes(saved_aux);
                edge.set_pop0(kb, pop as u64 - 2);
                cover.end_if::<OCC, NESTED>(a);
                // SAFETY: unlinked above; freed with its allocation size.
                unsafe {
                    a.free_bytes_dispatch::<OCC>(
                        core::ptr::NonNull::new(base).expect("leaf ptr"),
                        leaf::size_set(kb, pop),
                    );
                }
                return true;
            }
            // Slow path (conversion to immediate or null).
            let old_ptr = base;
            let old_size = leaf::size_set(kb, pop);
            if pop == 1 {
                cover.begin_if::<OCC, NESTED>(a);
                *edge = Edge::NULL;
                cover.end_if::<OCC, NESTED>(a);
                // SAFETY: old leaf allocation no longer referenced.
                unsafe {
                    a.free_bytes_dispatch::<OCC>(
                        core::ptr::NonNull::new(old_ptr).expect("leaf ptr"),
                        old_size,
                    );
                }
                return true;
            }
            let rem_pop = pop - 1;
            let dv = if kb < level {
                decode_value(edge, kb, level)
            } else {
                0
            };
            let mut entries = [0u64; 16];
            let mut idx = 0;
            for slot in 0..pop {
                if slot == pos {
                    continue;
                }
                // SAFETY: live leaf of `pop` keys per contract.
                let low_k = unsafe { read_packed(base, slot, kb as usize) };
                let k = (dv << (8 * u32::from(kb))) | low_k;
                entries[idx] = k;
                idx += 1;
            }
            cover.begin_if::<OCC, NESTED>(a);
            write_immed(edge, level, &entries[..rem_pop]);
            cover.end_if::<OCC, NESTED>(a);
            // SAFETY: old leaf allocation no longer referenced.
            unsafe {
                a.free_bytes_dispatch::<OCC>(
                    core::ptr::NonNull::new(old_ptr).expect("leaf ptr"),
                    old_size,
                );
            }
            true
        }

        EdgeTag::Structural(EdgeType::LeafB1) => {
            if level > 1 && !crate::get::decode_matches(edge, key, 1, level) {
                return false;
            }
            let d = digit(key, 1);
            let node = edge.node_ptr().cast::<LeafBitmap1>();
            // SAFETY: live LeafBitmap1 per contract.
            if !unsafe { crate::bits::shared_bitmap::test::<OCC>(&raw const (*node).bitmap, d) } {
                return false;
            }
            // The bitmap leaf carries no version: the parent's word covers
            // its payload and the edge (see mutate_map's twin).
            cover.begin_if::<OCC, NESTED>(a);
            a.assert_bracketed_by(cover.addr(a));
            // SAFETY: live LeafBitmap1 per contract; `d` is present.
            let cleared =
                unsafe { crate::bits::shared_bitmap::clear::<OCC>(&raw mut (*node).bitmap, d) };
            debug_assert!(cleared);
            let pop = edge.pop0(1) as usize; // old pop - 1
            // Hysteresis: convert back to a linear leaf when pop drops below the floor.
            if pop < LEAFB1_DOWN {
                let mut keys = StackKeys32::new();
                // SAFETY: live LeafBitmap1 per contract.
                let bitmap = unsafe { &raw const (*node).bitmap };
                // SAFETY: as above.
                let mut dg = unsafe { crate::bits::shared_bitmap::next_set::<OCC>(bitmap, 0) };
                while let Some(dig) = dg {
                    keys.push(u64::from(dig));
                    dg = if dig == 255 {
                        None
                    } else {
                        // SAFETY: as above.
                        unsafe { crate::bits::shared_bitmap::next_set::<OCC>(bitmap, dig + 1) }
                    };
                }
                let saved_aux = *edge.aux_bytes();
                let dv = if level > 1 {
                    decode_value(edge, 1, level)
                } else {
                    0
                };
                // SAFETY: node no longer referenced after rebuild.
                unsafe {
                    a.free_node_dispatch::<OCC, _>(core::ptr::NonNull::new(node).unwrap());
                }
                if keys.len < ImmedType::max_count(level) as usize {
                    // Absorb any decode bytes into full slot-level keys.
                    let mut full = StackKeys32::new();
                    for &low in keys.as_slice() {
                        full.push((dv << 8) | low);
                    }
                    write_immed(edge, level, full.as_slice());
                } else {
                    build_leaf::<OCC>(a, edge, 1, keys.as_slice());
                    restore_decode(edge, 1, level, &saved_aux);
                }
            } else {
                edge.set_pop0(1, pop as u64 - 1);
            }
            cover.end_if::<OCC, NESTED>(a);
            true
        }

        EdgeTag::Structural(EdgeType::FullExpanse) => {
            // Materialize one decompression step, then retry the removal.
            // The materialized node is private until the slot store, which
            // the parent's word covers.
            if level == 1 {
                let node = a.alloc_node_zeroed_dispatch::<OCC, LeafBitmap1>();
                // SAFETY: node is freshly allocated zeroed LeafBitmap1 memory.
                unsafe {
                    for d in 0..=255u8 {
                        (*node.as_ptr()).bitmap.set(d);
                    }
                }
                cover.begin_if::<OCC, NESTED>(a);
                *edge = Edge::new_node(node.as_ptr().cast(), EdgeType::LeafB1.as_u8());
                edge.set_pop0(1, 255);
                cover.end_if::<OCC, NESTED>(a);
            } else {
                let ptr = full_expanse_branch_u::<OCC>(a, level);
                cover.begin_if::<OCC, NESTED>(a);
                *edge = Edge::new_node(ptr.as_ptr().cast(), EdgeType::BranchU.as_u8());
                edge.set_pop0(level, pow256(level) - 1);
                cover.end_if::<OCC, NESTED>(a);
            }
            // SAFETY: freshly materialized well-formed subtree.
            unsafe { remove_step::<OCC, NESTED, POP>(a, edge, key, level, cover) }
        }

        EdgeTag::Structural(t @ (EdgeType::BranchL3 | EdgeType::BranchL7)) => {
            // SAFETY: live branch per contract.
            let bl = unsafe { branch_form_level(edge, t, level) };
            if bl < level && !crate::get::decode_matches(edge, key, bl, level) {
                return false;
            }
            let d = digit(key, bl);
            let is_l3 = matches!(t, EdgeType::BranchL3);
            // SAFETY: live branch per contract. The descent is not
            // bracketed: the child frame brackets its own stores with this
            // node's word (`inner`); the slot removal below is this frame's
            // own store into the node and takes the same word.
            let (removed, child_null) = unsafe {
                if is_l3 {
                    let b = edge.node_ptr().cast::<BranchL3>();
                    let Some(slot) = (*b).hdr.find(d) else {
                        return false;
                    };
                    let inner = Cover::Node(&raw mut (*b).hdr.version);
                    inner.nest_begin::<OCC, NESTED>(a);
                    let r = remove_step::<OCC, NESTED, POP>(
                        a,
                        &mut (*b).edges[slot],
                        key,
                        bl - 1,
                        inner,
                    );
                    inner.nest_end::<OCC, NESTED>(a);
                    let child_null = r && (*b).edges[slot].is_null();
                    if child_null {
                        inner.nest_begin::<OCC, NESTED>(a);
                        inner.begin_if::<OCC, NESTED>(a);
                        linear_remove_slot(
                            &mut (*b).hdr.digits,
                            &mut (*b).edges,
                            (*b).hdr.num as usize,
                            slot,
                        );
                        (*b).hdr.num -= 1;
                        (*b).hdr.refresh_presence();
                        inner.end_if::<OCC, NESTED>(a);
                        inner.nest_end::<OCC, NESTED>(a);
                    }
                    (r, child_null)
                } else {
                    let b = edge.node_ptr().cast::<BranchL7>();
                    let Some(slot) = (*b).hdr.find(d) else {
                        return false;
                    };
                    let inner = Cover::Node(&raw mut (*b).hdr.version);
                    inner.nest_begin::<OCC, NESTED>(a);
                    let r = remove_step::<OCC, NESTED, POP>(
                        a,
                        &mut (*b).edges[slot],
                        key,
                        bl - 1,
                        inner,
                    );
                    inner.nest_end::<OCC, NESTED>(a);
                    let child_null = r && (*b).edges[slot].is_null();
                    if child_null {
                        inner.nest_begin::<OCC, NESTED>(a);
                        inner.begin_if::<OCC, NESTED>(a);
                        linear_remove_slot(
                            &mut (*b).hdr.digits,
                            &mut (*b).edges,
                            (*b).hdr.num as usize,
                            slot,
                        );
                        (*b).hdr.num -= 1;
                        (*b).hdr.refresh_presence();
                        inner.end_if::<OCC, NESTED>(a);
                        inner.nest_end::<OCC, NESTED>(a);
                    }
                    (r, child_null)
                }
            };
            if !removed {
                return false;
            }
            if child_null {
                // SAFETY: node rebuilds below keep the subtree owned.
                unsafe {
                    let num = if is_l3 {
                        (*edge.node_ptr().cast::<BranchL3>()).hdr.num as usize
                    } else {
                        (*edge.node_ptr().cast::<BranchL7>()).hdr.num as usize
                    };
                    // This node's incoming edge is the parent's slot: its
                    // word covers the stores below. The node's own bracket
                    // is closed, as `free_branch_node`'s obsolete mark needs.
                    cover.begin_if::<OCC, NESTED>(a);
                    if num == 0 {
                        // Last key of the subtree: pop0 cannot express an
                        // empty branch, so free it instead of bumping.
                        free_branch_node::<OCC>(a, edge, is_l3);
                        *edge = Edge::NULL;
                        cover.end_if::<OCC, NESTED>(a);
                        return true;
                    }
                    bump_pop0_dispatch::<OCC>(edge, bl, -1);
                    if !is_l3 && num < BRANCH_L3_CAP {
                        // Hysteresis: L7 → L3 one index below the L3 capacity.
                        downgrade_l7_to_l3::<OCC>(a, edge);
                    }
                    cover.end_if::<OCC, NESTED>(a);
                }
            } else {
                cover.begin_if::<OCC, NESTED>(a);
                // SAFETY: edge is a valid live edge.
                unsafe { bump_pop0_dispatch::<OCC>(edge, bl, -1) };
                cover.end_if::<OCC, NESTED>(a);
            }
            true
        }

        EdgeTag::Structural(EdgeType::BranchB) => {
            // SAFETY: live branch per contract.
            let bl = unsafe { branch_form_level(edge, EdgeType::BranchB, level) };
            if bl < level && !crate::get::decode_matches(edge, key, bl, level) {
                return false;
            }
            let d = digit(key, bl);
            let b = edge.node_ptr().cast::<BranchB>();
            // SAFETY: live BranchB per contract.
            let Some(rank) = (unsafe {
                crate::bits::shared_bitmap::test_and_subexpanse_rank::<OCC>(
                    &raw const (*b).bitmap,
                    d,
                )
            }) else {
                return false;
            };
            let sub = (d >> 5) as usize;
            // SAFETY: the node is live for the frame.
            let inner = Cover::Node(unsafe { &raw mut (*b).version });
            inner.nest_begin::<OCC, NESTED>(a);
            // SAFETY: bitmap/subarray consistency invariant. The descent is
            // not bracketed; the child frame takes `inner` for its stores.
            let removed = unsafe {
                remove_step::<OCC, NESTED, POP>(
                    a,
                    &mut *(*b).subarrays[sub].add(rank),
                    key,
                    bl - 1,
                    inner,
                )
            };
            inner.nest_end::<OCC, NESTED>(a);
            if !removed {
                return false;
            }
            // SAFETY: child slot checked/live per invariant.
            let child_null = unsafe { (*(*b).subarrays[sub].add(rank)).is_null() };
            if child_null {
                // SAFETY: shrink of the packed subarray — in place when
                // the class holds, reallocating across class boundaries.
                // A reader may be inside the subarray: bracketed by this
                // node's word.
                let digits = unsafe {
                    let old_n = (*b).pop_counts[sub] as usize;
                    inner.nest_begin::<OCC, NESTED>(a);
                    inner.begin_if::<OCC, NESTED>(a);
                    let old = (*b).subarrays[sub];
                    if old_n == 1 {
                        (*b).subarrays[sub] = core::ptr::null_mut();
                        a.free_bytes_dispatch::<OCC>(
                            core::ptr::NonNull::new(old.cast()).unwrap(),
                            sub_edges_size(old_n),
                        );
                    } else if leaf::cap_class(old_n - 1) == leaf::cap_class(old_n) {
                        core::ptr::copy(old.add(rank + 1), old.add(rank), old_n - 1 - rank);
                    } else {
                        let new = a
                            .alloc_bytes_dispatch::<OCC>(sub_edges_size(old_n - 1))
                            .cast::<Edge>();
                        new.as_ptr().copy_from_nonoverlapping(old, rank);
                        new.as_ptr()
                            .add(rank)
                            .copy_from_nonoverlapping(old.add(rank + 1), old_n - 1 - rank);
                        (*b).subarrays[sub] = new.as_ptr();
                        a.free_bytes_dispatch::<OCC>(
                            core::ptr::NonNull::new(old.cast()).unwrap(),
                            sub_edges_size(old_n),
                        );
                    }
                    (*b).pop_counts[sub] = (old_n - 1) as u16;
                    crate::bits::shared_bitmap::clear::<OCC>(&raw mut (*b).bitmap, d);
                    inner.end_if::<OCC, NESTED>(a);
                    inner.nest_end::<OCC, NESTED>(a);
                    crate::bits::shared_bitmap::count::<OCC>(&raw const (*b).bitmap) as usize
                };
                cover.begin_if::<OCC, NESTED>(a);
                if digits == 0 {
                    // SAFETY: empty node no longer referenced; marked
                    // obsolete first (its own bracket is closed).
                    unsafe {
                        crate::occ::version_obsolete_if::<OCC>(&raw mut (*b).version);
                        a.free_node_dispatch::<OCC, _>(core::ptr::NonNull::new(b).unwrap());
                    }
                    *edge = Edge::NULL;
                    cover.end_if::<OCC, NESTED>(a);
                    return true;
                }
                // SAFETY: edge is a valid live edge.
                unsafe { bump_pop0_dispatch::<OCC>(edge, bl, -1) };
                if branch_b_below_floor(digits) {
                    // Hysteresis: B → L7 at `BRANCHB_TO_L7_DOWN` = L7 cap − 1.
                    // SAFETY: rebuild keeps the subtree owned.
                    unsafe { downgrade_b_to_l7::<OCC>(a, edge) };
                }
                cover.end_if::<OCC, NESTED>(a);
            } else {
                cover.begin_if::<OCC, NESTED>(a);
                // SAFETY: edge is a valid live edge.
                unsafe { bump_pop0_dispatch::<OCC>(edge, bl, -1) };
                cover.end_if::<OCC, NESTED>(a);
            }
            true
        }

        EdgeTag::Structural(EdgeType::BranchU) => {
            let d = digit(key, level);
            let b = edge.node_ptr().cast::<BranchU>();
            // SAFETY: the node is live for the frame.
            let inner = Cover::Node(unsafe { &raw mut (*b).version });
            inner.nest_begin::<OCC, NESTED>(a);
            // SAFETY: live BranchU per contract; child subtree well-formed
            // (or null). The descent is not bracketed; the child frame
            // takes `inner` for its stores into this node's slot.
            let removed = unsafe {
                remove_step::<OCC, NESTED, POP>(
                    a,
                    &mut (*b).edges[d as usize],
                    key,
                    level - 1,
                    inner,
                )
            };
            inner.nest_end::<OCC, NESTED>(a);
            if !removed {
                return false;
            }
            // SAFETY: live BranchU per contract.
            let child_is_null = unsafe { (*b).edges[d as usize].is_null() };
            if child_is_null {
                // SAFETY: the exclusive walk is the branch's one writer, and
                // the child's frame just nulled this slot.
                unsafe {
                    branch_u_note_null::<OCC>(b);
                    branch_u_check_count::<OCC>(b);
                }
                let mut masks = core::mem::MaybeUninit::<[u32; 8]>::uninit();
                // The plain walk below level 7 decides from the bound its
                // edge carries, and lowers `pop0` in the same store (#1679).
                let edge_bound = !OCC && level <= crate::node::BRANCH_U_EDGE_BOUND_MAX_LEVEL;
                // SAFETY: live BranchU per contract; this walk is its one
                // writer and the slot is null.
                let digits = unsafe {
                    if edge_bound {
                        branch_u_edge_after_null(edge, b, level, &mut masks)
                    } else {
                        crate::mutate::branch_u_digits_after_null::<OCC>(b, &mut masks)
                    }
                };
                cover.begin_if::<OCC, NESTED>(a);
                if digits == 0 {
                    // SAFETY: empty node no longer referenced; marked
                    // obsolete first (its own bracket is closed).
                    unsafe {
                        crate::occ::version_obsolete_if::<OCC>(&raw mut (*b).version);
                        a.free_node_dispatch::<OCC, _>(core::ptr::NonNull::new(b).unwrap());
                    }
                    *edge = Edge::NULL;
                    cover.end_if::<OCC, NESTED>(a);
                    return true;
                }
                if !edge_bound {
                    // SAFETY: edge is a valid live edge.
                    unsafe { bump_pop0_dispatch::<OCC>(edge, level, -1) };
                }
                if crate::mutate::branch_u_below_floor(digits) {
                    // Hysteresis: U → B at `BRANCHU_TO_B_DOWN` = U threshold − 32.
                    // SAFETY: rebuild keeps the subtree owned; a count at or
                    // below the floor left the slot masks initialised.
                    unsafe { downgrade_u_to_b::<OCC>(a, edge, level, masks.assume_init_ref()) };
                }
                cover.end_if::<OCC, NESTED>(a);
            } else {
                cover.begin_if::<OCC, NESTED>(a);
                // SAFETY: edge is a valid live edge.
                unsafe { bump_pop0_dispatch::<OCC>(edge, level, -1) };
                cover.end_if::<OCC, NESTED>(a);
            }
            true
        }
    }
}

/// [`remove`] for a shared tree (#1086): the same walk over a raw edge
/// pointer, whose stores into published memory are the atomic words readers
/// load. A separate copy, so the plain monomorph `remove` keeps its code.
///
/// Removes `key` from the subtree at `edge`; returns `true` if removed.
///
/// `cover` is the version word of the node whose slot `edge` is (the tree
/// word at the top). Every store this frame makes to `*edge`, or to the
/// leaf / immediate / subarray payload it points at, is bracketed by
/// `cover`; a branch child's frame is entered *unbracketed* with this node's
/// own word as its cover, so a node's word is odd only while one frame
/// stores into that node.
///
/// # Safety
///
/// Same contract as [`insert`].
// Out of line: the plain tree walks' callers reach this shared copy
// through `by_mode!`, and inlined beside them it moved their code (#1086,
// AGENTS.md §2.1 invariant 5).
#[inline(never)]
pub(crate) unsafe fn remove_occ<const OCC: bool, const NESTED: bool>(
    a: &NodeAlloc,
    edge_ptr: *mut Edge,
    key: Key,
    level: u8,
    cover: Cover,
) -> bool {
    // The shared walk only: a plain tree takes the plain body, which
    // edits edges in place (#1086).
    const { assert!(OCC, "the raw-pointer walk serves shared trees only") };
    debug_assert!((1..=8).contains(&level));
    // A local copy of the published edge; see `insert_with_path_occ`.
    // SAFETY: `edge_ptr` is the live edge this frame owns per contract.
    let mut cur = unsafe { Edge::load_at::<OCC>(edge_ptr) };
    let edge = &mut cur;
    let tag = edge.tag().expect("valid edge tag");
    match tag {
        EdgeTag::Structural(EdgeType::Null) => false,

        EdgeTag::Immed(im) => {
            let kb = im.key_bytes();
            debug_assert_eq!(kb, level);
            let k = key_low(key, kb);
            let n = im.key_count() as usize;
            let payload = edge.imm_payload();
            if n == 1 {
                // SAFETY: single-key immediate payload has 1 key of kb bytes.
                let existing_k = unsafe { read_packed(payload.as_ptr(), 0, kb as usize) };
                if existing_k == k {
                    // The immediate is the parent's slot: its word covers it.
                    cover.begin_if::<OCC, NESTED>(a);
                    *edge = Edge::NULL;
                    // SAFETY: the frame's live edge; its bracket is open.
                    unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                    cover.end_if::<OCC, NESTED>(a);
                    return true;
                }
                return false;
            }
            // SAFETY: payload holds n packed keys of kb bytes.
            let pos = match unsafe { leaf::locate(payload.as_ptr(), n, kb, k) } {
                Ok(p) => p,
                Err(_) => return false,
            };
            let mut new_payload = payload;
            let kb_usize = kb as usize;
            new_payload.copy_within((pos + 1) * kb_usize..n * kb_usize, pos * kb_usize);
            new_payload[((n - 1) * kb_usize)..].fill(0);
            let new_im = ImmedType::new(kb, (n - 1) as u8).expect("immediate capacity");
            let mut w0 = [0u8; 8];
            w0.copy_from_slice(&new_payload[..8]);
            let mut aux = [0u8; 7];
            aux.copy_from_slice(&new_payload[8..15]);
            cover.begin_if::<OCC, NESTED>(a);
            edge.set_imm_bytes(w0);
            edge.set_aux_bytes(aux);
            edge.set_tag(new_im.as_u8());
            // SAFETY: the frame's live edge; its bracket is open.
            unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
            cover.end_if::<OCC, NESTED>(a);
            true
        }

        EdgeTag::Structural(
            t @ (EdgeType::Leaf1
            | EdgeType::Leaf2
            | EdgeType::Leaf3
            | EdgeType::Leaf4
            | EdgeType::Leaf5
            | EdgeType::Leaf6
            | EdgeType::Leaf7),
        ) => {
            let kb = t.leaf_key_bytes().expect("leaf tag");
            debug_assert!(kb <= level);
            if kb < level && !crate::get::decode_matches(edge, key, kb, level) {
                return false;
            }
            let pop = edge.pop0(kb) as usize + 1;
            let k = key_low(key, kb);
            let base = edge.node_ptr();
            // SAFETY: live leaf of `pop` keys per contract.
            let pos = match unsafe { leaf::locate(base, pop, kb, k) } {
                Ok(pos) => pos,
                Err(_) => return false,
            };
            if pop > ImmedType::max_count(level) as usize
                && leaf::cap_class(pop - 1) == leaf::cap_class(pop)
            {
                // Fast path: stays a leaf in the same class — shift left
                // in place. Linear leaves carry no version; the parent's
                // word (`cover`) brackets the shift and the edge store.
                cover.begin_if::<OCC, NESTED>(a);
                a.assert_bracketed_by(cover.addr(a));
                // SAFETY: pos < pop; same-class allocation.
                unsafe { leaf::shared_keys::set_remove_at(base, kb, pop, pos) };
                edge.set_pop0(kb, pop as u64 - 2);
                // SAFETY: the frame's live edge; its bracket is open.
                unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                cover.end_if::<OCC, NESTED>(a);
                return true;
            }
            if pop >= 2 && pop > ImmedType::max_count(level) as usize {
                // Class-crossing shrink that stays this leaf (the
                // hysteresis band keeps it one below the immediate
                // boundary): direct copy with the slot elided — the set
                // twin of the map-flavor fix. The copy fills a private
                // allocation; only the slot rewrite is published.
                let new = a.alloc_bytes_dispatch::<OCC>(leaf::size_set(kb, pop - 1));
                // SAFETY: live source leaf of `pop >= 2` keys; fresh
                // destination sized for `pop - 1`; `pos < pop`.
                unsafe { leaf::set_realloc_remove(base, new.as_ptr(), kb, pop, pos) };
                let saved_aux = *edge.aux_bytes();
                cover.begin_if::<OCC, NESTED>(a);
                *edge = Edge::new_node(new.as_ptr(), edge.tag_byte());
                edge.set_aux_bytes(saved_aux);
                edge.set_pop0(kb, pop as u64 - 2);
                // SAFETY: the frame's live edge; its bracket is open.
                unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                cover.end_if::<OCC, NESTED>(a);
                // SAFETY: unlinked above; freed with its allocation size.
                unsafe {
                    a.free_bytes_dispatch::<OCC>(
                        core::ptr::NonNull::new(base).expect("leaf ptr"),
                        leaf::size_set(kb, pop),
                    );
                }
                return true;
            }
            // Slow path (conversion to immediate or null).
            let old_ptr = base;
            let old_size = leaf::size_set(kb, pop);
            if pop == 1 {
                cover.begin_if::<OCC, NESTED>(a);
                *edge = Edge::NULL;
                // SAFETY: the frame's live edge; its bracket is open.
                unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                cover.end_if::<OCC, NESTED>(a);
                // SAFETY: old leaf allocation no longer referenced.
                unsafe {
                    a.free_bytes_dispatch::<OCC>(
                        core::ptr::NonNull::new(old_ptr).expect("leaf ptr"),
                        old_size,
                    );
                }
                return true;
            }
            let rem_pop = pop - 1;
            let dv = if kb < level {
                decode_value(edge, kb, level)
            } else {
                0
            };
            let mut entries = [0u64; 16];
            let mut idx = 0;
            for slot in 0..pop {
                if slot == pos {
                    continue;
                }
                // SAFETY: live leaf of `pop` keys per contract.
                let low_k = unsafe { read_packed(base, slot, kb as usize) };
                let k = (dv << (8 * u32::from(kb))) | low_k;
                entries[idx] = k;
                idx += 1;
            }
            cover.begin_if::<OCC, NESTED>(a);
            write_immed(edge, level, &entries[..rem_pop]);
            // SAFETY: the frame's live edge; its bracket is open.
            unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
            cover.end_if::<OCC, NESTED>(a);
            // SAFETY: old leaf allocation no longer referenced.
            unsafe {
                a.free_bytes_dispatch::<OCC>(
                    core::ptr::NonNull::new(old_ptr).expect("leaf ptr"),
                    old_size,
                );
            }
            true
        }

        EdgeTag::Structural(EdgeType::LeafB1) => {
            if level > 1 && !crate::get::decode_matches(edge, key, 1, level) {
                return false;
            }
            let d = digit(key, 1);
            let node = edge.node_ptr().cast::<LeafBitmap1>();
            // SAFETY: live LeafBitmap1 per contract.
            if !unsafe { crate::bits::shared_bitmap::test::<OCC>(&raw const (*node).bitmap, d) } {
                return false;
            }
            // The bitmap leaf carries no version: the parent's word covers
            // its payload and the edge (see mutate_map's twin).
            cover.begin_if::<OCC, NESTED>(a);
            a.assert_bracketed_by(cover.addr(a));
            // SAFETY: live LeafBitmap1 per contract; `d` is present.
            let cleared =
                unsafe { crate::bits::shared_bitmap::clear::<OCC>(&raw mut (*node).bitmap, d) };
            debug_assert!(cleared);
            let pop = edge.pop0(1) as usize; // old pop - 1
            // Hysteresis: convert back to a linear leaf when pop drops below the floor.
            if pop < LEAFB1_DOWN {
                let mut keys = StackKeys32::new();
                // SAFETY: live LeafBitmap1 per contract.
                let bitmap = unsafe { &raw const (*node).bitmap };
                // SAFETY: as above.
                let mut dg = unsafe { crate::bits::shared_bitmap::next_set::<OCC>(bitmap, 0) };
                while let Some(dig) = dg {
                    keys.push(u64::from(dig));
                    dg = if dig == 255 {
                        None
                    } else {
                        // SAFETY: as above.
                        unsafe { crate::bits::shared_bitmap::next_set::<OCC>(bitmap, dig + 1) }
                    };
                }
                let saved_aux = *edge.aux_bytes();
                let dv = if level > 1 {
                    decode_value(edge, 1, level)
                } else {
                    0
                };
                // SAFETY: node no longer referenced after rebuild.
                unsafe {
                    a.free_node_dispatch::<OCC, _>(core::ptr::NonNull::new(node).unwrap());
                }
                if keys.len < ImmedType::max_count(level) as usize {
                    // Absorb any decode bytes into full slot-level keys.
                    let mut full = StackKeys32::new();
                    for &low in keys.as_slice() {
                        full.push((dv << 8) | low);
                    }
                    write_immed(edge, level, full.as_slice());
                } else {
                    build_leaf::<OCC>(a, edge, 1, keys.as_slice());
                    restore_decode(edge, 1, level, &saved_aux);
                }
            } else {
                edge.set_pop0(1, pop as u64 - 1);
            }
            // SAFETY: the frame's live edge; its bracket is open.
            unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
            cover.end_if::<OCC, NESTED>(a);
            true
        }

        EdgeTag::Structural(EdgeType::FullExpanse) => {
            // Materialize one decompression step, then retry the removal.
            // The materialized node is private until the slot store, which
            // the parent's word covers.
            if level == 1 {
                let node = a.alloc_node_zeroed_dispatch::<OCC, LeafBitmap1>();
                // SAFETY: node is freshly allocated zeroed LeafBitmap1 memory.
                unsafe {
                    for d in 0..=255u8 {
                        (*node.as_ptr()).bitmap.set(d);
                    }
                }
                cover.begin_if::<OCC, NESTED>(a);
                *edge = Edge::new_node(node.as_ptr().cast(), EdgeType::LeafB1.as_u8());
                edge.set_pop0(1, 255);
                // SAFETY: the frame's live edge; its bracket is open.
                unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                cover.end_if::<OCC, NESTED>(a);
            } else {
                let ptr = full_expanse_branch_u::<OCC>(a, level);
                cover.begin_if::<OCC, NESTED>(a);
                *edge = Edge::new_node(ptr.as_ptr().cast(), EdgeType::BranchU.as_u8());
                edge.set_pop0(level, pow256(level) - 1);
                // SAFETY: the frame's live edge; its bracket is open.
                unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                cover.end_if::<OCC, NESTED>(a);
            }
            // SAFETY: freshly materialized well-formed subtree.
            unsafe { remove_occ::<OCC, NESTED>(a, edge_ptr, key, level, cover) }
        }

        EdgeTag::Structural(t @ (EdgeType::BranchL3 | EdgeType::BranchL7)) => {
            // SAFETY: live branch per contract.
            let bl = unsafe { branch_form_level(edge, t, level) };
            if bl < level && !crate::get::decode_matches(edge, key, bl, level) {
                return false;
            }
            let d = digit(key, bl);
            let is_l3 = matches!(t, EdgeType::BranchL3);
            // SAFETY: live branch per contract. The descent is not
            // bracketed: the child frame brackets its own stores with this
            // node's word (`inner`); the slot removal below is this frame's
            // own store into the node and takes the same word.
            let (removed, child_null) = unsafe {
                if is_l3 {
                    let b = edge.node_ptr().cast::<BranchL3>();
                    let Some(slot) = (*b).hdr.find(d) else {
                        return false;
                    };
                    let inner = Cover::Node(&raw mut (*b).hdr.version);
                    inner.nest_begin::<OCC, NESTED>(a);
                    let r = remove_occ::<OCC, NESTED>(
                        a,
                        (&raw mut (*b).edges).cast::<Edge>().add(slot),
                        key,
                        bl - 1,
                        inner,
                    );
                    inner.nest_end::<OCC, NESTED>(a);
                    let child_null = r && (*b).edges[slot].is_null();
                    if child_null {
                        inner.nest_begin::<OCC, NESTED>(a);
                        inner.begin_if::<OCC, NESTED>(a);
                        crate::node::linear_remove_at_shared(
                            &raw mut (*b).hdr,
                            (&raw mut (*b).edges).cast::<Edge>(),
                            (*b).hdr.num as usize,
                            slot,
                        );
                        inner.end_if::<OCC, NESTED>(a);
                        inner.nest_end::<OCC, NESTED>(a);
                    }
                    (r, child_null)
                } else {
                    let b = edge.node_ptr().cast::<BranchL7>();
                    let Some(slot) = (*b).hdr.find(d) else {
                        return false;
                    };
                    let inner = Cover::Node(&raw mut (*b).hdr.version);
                    inner.nest_begin::<OCC, NESTED>(a);
                    let r = remove_occ::<OCC, NESTED>(
                        a,
                        (&raw mut (*b).edges).cast::<Edge>().add(slot),
                        key,
                        bl - 1,
                        inner,
                    );
                    inner.nest_end::<OCC, NESTED>(a);
                    let child_null = r && (*b).edges[slot].is_null();
                    if child_null {
                        inner.nest_begin::<OCC, NESTED>(a);
                        inner.begin_if::<OCC, NESTED>(a);
                        crate::node::linear_remove_at_shared(
                            &raw mut (*b).hdr,
                            (&raw mut (*b).edges).cast::<Edge>(),
                            (*b).hdr.num as usize,
                            slot,
                        );
                        inner.end_if::<OCC, NESTED>(a);
                        inner.nest_end::<OCC, NESTED>(a);
                    }
                    (r, child_null)
                }
            };
            if !removed {
                return false;
            }
            if child_null {
                // SAFETY: node rebuilds below keep the subtree owned.
                unsafe {
                    let num = if is_l3 {
                        (*edge.node_ptr().cast::<BranchL3>()).hdr.num as usize
                    } else {
                        (*edge.node_ptr().cast::<BranchL7>()).hdr.num as usize
                    };
                    // This node's incoming edge is the parent's slot: its
                    // word covers the stores below. The node's own bracket
                    // is closed, as `free_branch_node`'s obsolete mark needs.
                    cover.begin_if::<OCC, NESTED>(a);
                    if num == 0 {
                        // Last key of the subtree: pop0 cannot express an
                        // empty branch, so free it instead of bumping.
                        free_branch_node::<OCC>(a, edge, is_l3);
                        *edge = Edge::NULL;
                        // The frame's live edge; its bracket is open.
                        Edge::store_at::<OCC>(edge_ptr, *edge);
                        cover.end_if::<OCC, NESTED>(a);
                        return true;
                    }
                    bump_pop0_dispatch::<OCC>(edge, bl, -1);
                    if !is_l3 && num < BRANCH_L3_CAP {
                        // Hysteresis: L7 → L3 one index below the L3 capacity.
                        downgrade_l7_to_l3::<OCC>(a, edge);
                    }
                    // The frame's live edge; its bracket is open.
                    Edge::store_at::<OCC>(edge_ptr, *edge);
                    cover.end_if::<OCC, NESTED>(a);
                }
            } else {
                cover.begin_if::<OCC, NESTED>(a);
                // SAFETY: edge is a valid live edge.
                unsafe { bump_pop0_dispatch::<OCC>(edge, bl, -1) };
                // SAFETY: the frame's live edge; its bracket is open.
                unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                cover.end_if::<OCC, NESTED>(a);
            }
            true
        }

        EdgeTag::Structural(EdgeType::BranchB) => {
            // SAFETY: live branch per contract.
            let bl = unsafe { branch_form_level(edge, EdgeType::BranchB, level) };
            if bl < level && !crate::get::decode_matches(edge, key, bl, level) {
                return false;
            }
            let d = digit(key, bl);
            let b = edge.node_ptr().cast::<BranchB>();
            // SAFETY: live BranchB per contract.
            let Some(rank) = (unsafe {
                crate::bits::shared_bitmap::test_and_subexpanse_rank::<OCC>(
                    &raw const (*b).bitmap,
                    d,
                )
            }) else {
                return false;
            };
            let sub = (d >> 5) as usize;
            // SAFETY: the node is live for the frame.
            let inner = Cover::Node(unsafe { &raw mut (*b).version });
            inner.nest_begin::<OCC, NESTED>(a);
            // SAFETY: bitmap/subarray consistency invariant. The descent is
            // not bracketed; the child frame takes `inner` for its stores.
            let removed = unsafe {
                remove_occ::<OCC, NESTED>(a, (*b).subarrays[sub].add(rank), key, bl - 1, inner)
            };
            inner.nest_end::<OCC, NESTED>(a);
            if !removed {
                return false;
            }
            // SAFETY: child slot checked/live per invariant.
            let child_null = unsafe { (*(*b).subarrays[sub].add(rank)).is_null() };
            if child_null {
                // SAFETY: shrink of the packed subarray — in place when
                // the class holds, reallocating across class boundaries.
                // A reader may be inside the subarray: bracketed by this
                // node's word.
                let digits = unsafe {
                    let old_n = (*b).pop_counts[sub] as usize;
                    inner.nest_begin::<OCC, NESTED>(a);
                    inner.begin_if::<OCC, NESTED>(a);
                    let old = (*b).subarrays[sub];
                    if old_n == 1 {
                        crate::bits::shared_word::store_ptr::<true, Edge>(
                            (&raw mut (*b).subarrays).cast::<*mut Edge>().add(sub),
                            core::ptr::null_mut(),
                        );
                        a.free_bytes_dispatch::<OCC>(
                            core::ptr::NonNull::new(old.cast()).unwrap(),
                            sub_edges_size(old_n),
                        );
                    } else if leaf::cap_class(old_n - 1) == leaf::cap_class(old_n) {
                        crate::node::edges_shift_down_shared(old, rank, old_n - 1 - rank);
                    } else {
                        let new = a
                            .alloc_bytes_dispatch::<OCC>(sub_edges_size(old_n - 1))
                            .cast::<Edge>();
                        new.as_ptr().copy_from_nonoverlapping(old, rank);
                        new.as_ptr()
                            .add(rank)
                            .copy_from_nonoverlapping(old.add(rank + 1), old_n - 1 - rank);
                        crate::bits::shared_word::store_ptr::<true, Edge>(
                            (&raw mut (*b).subarrays).cast::<*mut Edge>().add(sub),
                            new.as_ptr(),
                        );
                        a.free_bytes_dispatch::<OCC>(
                            core::ptr::NonNull::new(old.cast()).unwrap(),
                            sub_edges_size(old_n),
                        );
                    }
                    crate::node::set_pop_count_at(b, sub, (old_n - 1) as u16);
                    crate::bits::shared_bitmap::clear::<OCC>(&raw mut (*b).bitmap, d);
                    inner.end_if::<OCC, NESTED>(a);
                    inner.nest_end::<OCC, NESTED>(a);
                    crate::bits::shared_bitmap::count::<OCC>(&raw const (*b).bitmap) as usize
                };
                cover.begin_if::<OCC, NESTED>(a);
                if digits == 0 {
                    // SAFETY: empty node no longer referenced; marked
                    // obsolete first (its own bracket is closed).
                    unsafe {
                        crate::occ::version_obsolete_if::<OCC>(&raw mut (*b).version);
                        a.free_node_dispatch::<OCC, _>(core::ptr::NonNull::new(b).unwrap());
                    }
                    *edge = Edge::NULL;
                    // SAFETY: the frame's live edge; its bracket is open.
                    unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                    cover.end_if::<OCC, NESTED>(a);
                    return true;
                }
                // SAFETY: edge is a valid live edge.
                unsafe { bump_pop0_dispatch::<OCC>(edge, bl, -1) };
                if branch_b_below_floor(digits) {
                    // Hysteresis: B → L7 at `BRANCHB_TO_L7_DOWN` = L7 cap − 1.
                    // SAFETY: rebuild keeps the subtree owned.
                    unsafe { downgrade_b_to_l7::<OCC>(a, edge) };
                }
                // SAFETY: the frame's live edge; its bracket is open.
                unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                cover.end_if::<OCC, NESTED>(a);
            } else {
                cover.begin_if::<OCC, NESTED>(a);
                // SAFETY: edge is a valid live edge.
                unsafe { bump_pop0_dispatch::<OCC>(edge, bl, -1) };
                // SAFETY: the frame's live edge; its bracket is open.
                unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                cover.end_if::<OCC, NESTED>(a);
            }
            true
        }

        EdgeTag::Structural(EdgeType::BranchU) => {
            let d = digit(key, level);
            let b = edge.node_ptr().cast::<BranchU>();
            // SAFETY: the node is live for the frame.
            let inner = Cover::Node(unsafe { &raw mut (*b).version });
            inner.nest_begin::<OCC, NESTED>(a);
            // SAFETY: live BranchU per contract; child subtree well-formed
            // (or null). The descent is not bracketed; the child frame
            // takes `inner` for its stores into this node's slot.
            let removed = unsafe {
                remove_occ::<OCC, NESTED>(
                    a,
                    (&raw mut (*b).edges).cast::<Edge>().add(d as usize),
                    key,
                    level - 1,
                    inner,
                )
            };
            inner.nest_end::<OCC, NESTED>(a);
            if !removed {
                return false;
            }
            // SAFETY: live BranchU per contract.
            let child_is_null = unsafe { (*b).edges[d as usize].is_null() };
            if child_is_null {
                // SAFETY: the exclusive walk is the branch's one writer, and
                // the child's frame just nulled this slot.
                unsafe {
                    branch_u_note_null::<OCC>(b);
                    branch_u_check_count::<OCC>(b);
                }
                let mut masks = core::mem::MaybeUninit::<[u32; 8]>::uninit();
                // SAFETY: live BranchU per contract; this walk is its one
                // writer and the slot is null.
                let digits =
                    unsafe { crate::mutate::branch_u_digits_after_null::<OCC>(b, &mut masks) };
                cover.begin_if::<OCC, NESTED>(a);
                if digits == 0 {
                    // SAFETY: empty node no longer referenced; marked
                    // obsolete first (its own bracket is closed).
                    unsafe {
                        crate::occ::version_obsolete_if::<OCC>(&raw mut (*b).version);
                        a.free_node_dispatch::<OCC, _>(core::ptr::NonNull::new(b).unwrap());
                    }
                    *edge = Edge::NULL;
                    // SAFETY: the frame's live edge; its bracket is open.
                    unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                    cover.end_if::<OCC, NESTED>(a);
                    return true;
                }
                // SAFETY: edge is a valid live edge.
                unsafe { bump_pop0_dispatch::<OCC>(edge, level, -1) };
                if crate::mutate::branch_u_below_floor(digits) {
                    // Hysteresis: U → B at `BRANCHU_TO_B_DOWN` = U threshold − 32.
                    // SAFETY: rebuild keeps the subtree owned; a count at or
                    // below the floor left the slot masks initialised.
                    unsafe { downgrade_u_to_b::<OCC>(a, edge, level, masks.assume_init_ref()) };
                }
                // SAFETY: the frame's live edge; its bracket is open.
                unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                cover.end_if::<OCC, NESTED>(a);
            } else {
                cover.begin_if::<OCC, NESTED>(a);
                // SAFETY: edge is a valid live edge.
                unsafe { bump_pop0_dispatch::<OCC>(edge, level, -1) };
                // SAFETY: the frame's live edge; its bracket is open.
                unsafe { Edge::store_at::<OCC>(edge_ptr, *edge) };
                cover.end_if::<OCC, NESTED>(a);
            }
            true
        }
    }
}

pub(crate) fn linear_remove_slot(
    digits: &mut [u8; 8],
    edges: &mut [Edge],
    num: usize,
    slot: usize,
) {
    for i in slot..num - 1 {
        digits[i] = digits[i + 1];
        edges[i] = edges[i + 1];
    }
    digits[num - 1] = 0;
    edges[num - 1] = Edge::NULL;
}

/// # Safety
///
/// `edge` must reference a live linear-branch node of the flavor named by
/// `is_l3`, no longer referenced afterwards.
pub(crate) unsafe fn free_branch_node<const OCC: bool>(
    a: &NodeAlloc,
    edge: &mut Edge,
    is_l3: bool,
) {
    crate::occ_stats::note_branch_replacement();
    // SAFETY: forwarded contract; the node becomes unreachable, so it is
    // marked obsolete first (see `occ::version_obsolete_if`) — its own
    // bracket is closed by the time a caller decides to free it.
    unsafe {
        if is_l3 {
            let p = edge.node_ptr().cast::<BranchL3>();
            crate::occ::version_obsolete_if::<OCC>(&raw mut (*p).hdr.version);
            a.free_node_dispatch::<OCC, _>(core::ptr::NonNull::new(p).unwrap());
        } else {
            let p = edge.node_ptr().cast::<BranchL7>();
            crate::occ::version_obsolete_if::<OCC>(&raw mut (*p).hdr.version);
            a.free_node_dispatch::<OCC, _>(core::ptr::NonNull::new(p).unwrap());
        }
    }
}

/// # Safety
///
/// `edge` must reference a live `BranchL7` with ≤ 3 children, owned by `a`.
pub(crate) unsafe fn downgrade_l7_to_l3<const OCC: bool>(a: &NodeAlloc, edge: &mut Edge) {
    crate::occ_stats::note_branch_replacement();
    // SAFETY: live BranchL7 per contract.
    let old = unsafe { &*edge.node_ptr().cast::<BranchL7>() };
    let new = a.alloc_node_zeroed_dispatch::<OCC, BranchL3>();
    // SAFETY: new is freshly allocated zeroed BranchL3 memory; old is live BranchL7.
    unsafe {
        core::ptr::addr_of_mut!((*new.as_ptr()).hdr).write(old.hdr);
        core::ptr::copy_nonoverlapping(
            old.edges.as_ptr(),
            (*new.as_ptr()).edges.as_mut_ptr(),
            BRANCH_L3_CAP,
        );
    }
    let aux = *edge.aux_bytes();
    // The old node is about to become unreachable: make its version
    // permanently odd before the slot changes and before it is retired, so
    // a reader still covered by it restarts (`occ::version_obsolete_if`).
    // SAFETY: live node owned by `a`; its shared borrow above is not used
    // again, and this node's own bracket is not open here.
    unsafe {
        crate::occ::version_obsolete_if::<OCC>(
            &raw mut (*edge.node_ptr().cast::<BranchL7>()).hdr.version,
        );
    }
    // SAFETY: old node no longer referenced.
    unsafe {
        a.free_node_dispatch::<OCC, _>(
            core::ptr::NonNull::new(edge.node_ptr().cast::<BranchL7>()).unwrap(),
        )
    };
    *edge = Edge::new_node(new.as_ptr().cast(), EdgeType::BranchL3.as_u8());
    edge.set_aux_bytes(aux);
}

/// # Safety
///
/// `edge` must reference a live `BranchB` with ≤ 7 digits, owned by `a`.
pub(crate) unsafe fn downgrade_b_to_l7<const OCC: bool>(a: &NodeAlloc, edge: &mut Edge) {
    crate::occ_stats::note_branch_replacement();
    // SAFETY: live BranchB per contract (level read below).
    let b_level = unsafe { (*edge.node_ptr().cast::<BranchB>()).level };
    let new = a.alloc_node_zeroed_dispatch::<OCC, BranchL7>();
    // SAFETY: live BranchB; reads bounded by bitmap/pop_counts invariant.
    unsafe {
        let old = &*edge.node_ptr().cast::<BranchB>();
        (*new.as_ptr()).hdr.level = b_level;
        let mut d = old.bitmap.next_set(0);
        while let Some(dig) = d {
            let sub = (dig >> 5) as usize;
            let rank = old.bitmap.subexpanse_rank(dig) as usize;
            let num = (*new.as_ptr()).hdr.num as usize;
            (*new.as_ptr()).hdr.digits[num] = dig;
            (*new.as_ptr()).edges[num] = *old.subarrays[sub].add(rank);
            (*new.as_ptr()).hdr.num += 1;
            (*new.as_ptr()).hdr.add_presence(dig);
            d = if dig == 255 {
                None
            } else {
                old.bitmap.next_set(dig + 1)
            };
        }
        for sub in 0..8 {
            let n = old.pop_counts[sub] as usize;
            if n > 0 {
                a.free_bytes_dispatch::<OCC>(
                    core::ptr::NonNull::new(old.subarrays[sub].cast()).unwrap(),
                    sub_edges_size(n),
                );
            }
        }
    }
    let aux = *edge.aux_bytes();
    // The old node is about to become unreachable: make its version
    // permanently odd before the slot changes and before it is retired, so
    // a reader still covered by it restarts (`occ::version_obsolete_if`).
    // SAFETY: live node owned by `a`; its shared borrow above is not used
    // again, and this node's own bracket is not open here.
    unsafe {
        crate::occ::version_obsolete_if::<OCC>(
            &raw mut (*edge.node_ptr().cast::<BranchB>()).version,
        );
    }
    // SAFETY: old node no longer referenced.
    unsafe {
        a.free_node_dispatch::<OCC, _>(
            core::ptr::NonNull::new(edge.node_ptr().cast::<BranchB>()).unwrap(),
        )
    };
    *edge = Edge::new_node(new.as_ptr().cast(), EdgeType::BranchL7.as_u8());
    edge.set_aux_bytes(aux);
}

/// Whether an uncompressed branch holding `digits` non-null slots is at or
/// below its demotion floor ([`crate::types::BRANCHU_TO_B_DOWN`]), where it
/// becomes a bitmap branch ([`downgrade_u_to_b`]). The one statement of that
/// rule: the exclusive walks' U → B demotion, the validator, and the
/// optimistic removal that declines to null a slot past the floor
/// (`sync::null_branch_u_slot`, Refs #1079) all ask it here, so the three
/// cannot drift apart.
#[inline(always)]
pub(crate) const fn branch_u_below_floor(digits: usize) -> bool {
    digits <= crate::types::BRANCHU_TO_B_DOWN
}

/// Whether a bitmap branch holding `digits` digits is at or below its
/// demotion floor ([`crate::types::BRANCHB_TO_L7_DOWN`]), where it becomes a
/// linear branch ([`downgrade_b_to_l7`]). The `BranchB` twin of
/// [`branch_u_below_floor`]: the exclusive walks' B → L7 demotion and the
/// optimistic removal that declines to take a digit out of a `BranchB` past
/// the floor (`sync::branch_b_takes_empty`, Refs #1610) both ask it here.
#[inline(always)]
pub(crate) const fn branch_b_below_floor(digits: usize) -> bool {
    digits <= crate::types::BRANCHB_TO_L7_DOWN
}

/// Every non-null slot of a `BranchU`'s edge array, counted out of line so
/// the removal walks that call it rarely do not carry the loop. The count is
/// taken per 32-slot subexpanse, and each subexpanse's membership mask is
/// written to `masks`: a removal that then demotes the branch builds the
/// `BranchB` from them ([`downgrade_u_to_b`]) instead of reading the 256
/// slots a second time.
#[cold]
#[inline(never)]
pub(crate) fn branch_u_slot_masks(
    edges: &[Edge; crate::types::BRANCH_FANOUT],
    masks: &mut core::mem::MaybeUninit<[u32; 8]>,
) -> usize {
    let mut out = [0u32; 8];
    let mut digits = 0usize;
    for (m, block) in out.iter_mut().zip(edges.as_chunks::<32>().0) {
        let mut mask = 0u32;
        for (i, child) in block.iter().enumerate() {
            mask |= u32::from(!child.is_null()) << i;
        }
        *m = mask;
        digits += mask.count_ones() as usize;
    }
    masks.write(out);
    digits
}

/// The non-null slots of the `BranchU` at `b` after a removal has nulled one
/// of them, for the exclusive removal walks (#1679): `0` when the branch is empty, the
/// exact count when it is at or below the demotion floor, and a count above
/// the floor otherwise. The caller asks only whether the branch is now empty
/// and whether it is below its floor ([`branch_u_below_floor`]), and both
/// answers read the same from that count as from the exact one.
///
/// The branch's header bound ([`BranchU::digits_lower`]) held at most its
/// non-null slots before the null, so one less holds after it. While that
/// stays above the floor, no slot is read. Otherwise every slot is counted
/// and the exact count becomes the bound, so a dense branch drained one
/// slot at a time is counted once on its first removal and once more when
/// it reaches its floor, where a count that stopped one block past the
/// floor would be repeated every 16 removals.
///
/// Whenever the returned count is at or below the floor, zero included, the
/// slots were counted and `masks` holds their per-subexpanse membership,
/// which [`downgrade_u_to_b`] takes. Otherwise `masks` may be left
/// uninitialised.
///
/// The bound is the writer's own word: no reader loads it, so on a shared
/// tree it is stored outside the branch's version bracket. A reader that
/// came to depend on it would need that store moved inside the bracket.
///
/// # Safety
///
/// `b` is a live `BranchU` with write provenance, the caller is its one
/// writer, and the slot this removal emptied is already null.
#[inline(always)]
pub(crate) unsafe fn branch_u_digits_after_null<const OCC: bool>(
    b: *mut BranchU,
    masks: &mut core::mem::MaybeUninit<[u32; 8]>,
) -> usize {
    // SAFETY: caller contract.
    let lower = (unsafe { BranchU::digits_lower::<OCC>(b) } as usize).saturating_sub(1);
    let digits = if branch_u_below_floor(lower) {
        // SAFETY: caller contract; the slots are inside the live branch.
        unsafe { branch_u_slot_masks(&(*b).edges, masks) }
    } else {
        lower
    };
    debug_assert!(
        // SAFETY: as above.
        digits <= unsafe { (*b).edges.iter().filter(|e| !e.is_null()).count() },
        "a BranchU's digits_lower exceeds its non-null slots"
    );
    // SAFETY: caller contract; `digits` is at most the non-null slots.
    unsafe { BranchU::set_digits_lower::<OCC>(b, digits as u32) };
    digits
}

/// [`branch_u_digits_after_null`] for the plain removal walks, from the bound
/// the parent edge carries ([`Edge::branch_u_bound`]) instead of the
/// branch's header, which these walks then never read (#1679). Returns the
/// same count, under the same contract for `masks`, and also writes the
/// edge: unless the branch is now empty, its `pop0` falls by one and its
/// bound becomes the returned count, in one store. On an empty branch the
/// edge is left as it was, for the caller to null.
///
/// Only the plain walks call it: a shared tree's removal cannot write the
/// edge of the branch whose slot it nulls (`sync::null_branch_u_slot`), and
/// a tree is shared only from empty and never unshared, so a plain walk
/// never meets a bound that a shared removal left high.
///
/// # Safety
///
/// `edge` points to the live `BranchU` `b`, at `level` in
/// `2..=BRANCH_U_EDGE_BOUND_MAX_LEVEL`; the caller is the plain tree's one
/// writer; the slot this removal emptied is already null.
#[inline(always)]
pub(crate) unsafe fn branch_u_edge_after_null(
    edge: &mut Edge,
    b: *mut BranchU,
    level: u8,
    masks: &mut core::mem::MaybeUninit<[u32; 8]>,
) -> usize {
    let lower = edge.branch_u_bound().saturating_sub(1);
    if !branch_u_below_floor(lower) {
        debug_assert!(
            // SAFETY: caller contract.
            lower <= unsafe { (*b).edges.iter().filter(|e| !e.is_null()).count() },
            "a BranchU edge's slot bound exceeds its non-null slots"
        );
        edge.branch_u_dec_pop0_and_bound(level);
        return lower;
    }
    // SAFETY: caller contract; the slots are inside the live branch.
    let digits = unsafe { branch_u_slot_masks(&(*b).edges, masks) };
    if digits != 0 {
        edge.branch_u_dec_pop0_set_bound(level, digits);
    }
    digits
}

/// The header count word of the `ablation-branchu-header-count` feature
/// (#1202): the count of a `BranchU`'s non-null slots in the low bits, and
/// [`BRANCH_U_COUNT_VALID`] once the count is exact. Only shared-tree code
/// (`OCC = true`) reads or keeps it: a branch built on a shared tree starts
/// valid, and one built before its tree was shared is made valid under its
/// version lock the first time `sync::null_branch_u_slot` meets it. The
/// plain walks never touch the word, so a plain tree pays nothing for it.
#[cfg(feature = "ablation-branchu-header-count")]
pub(crate) const BRANCH_U_COUNT_VALID: u32 = 1 << 31;

/// Starts the count of a `BranchU` the caller just built and has not yet
/// published, with `n` non-null slots. A no-op on a plain walk (`OCC =
/// false`) and without the feature.
///
/// # Safety
///
/// `b` is a live, unpublished `BranchU` holding exactly `n` non-null slots.
#[inline(always)]
pub(crate) unsafe fn branch_u_init_count<const OCC: bool>(b: *mut BranchU, n: usize) {
    #[cfg(feature = "ablation-branchu-header-count")]
    if OCC {
        // SAFETY: caller contract; `n` is at most the fanout.
        unsafe { BranchU::set_child_count::<OCC>(b, BRANCH_U_COUNT_VALID | n as u32) };
    }
    #[cfg(not(feature = "ablation-branchu-header-count"))]
    let _ = (b, n);
}

/// Records that a slot of the `BranchU` at `b` went from null to non-null,
/// if the branch keeps a valid count. A no-op on a plain walk and without
/// the feature, so neither build compiles anything here.
///
/// # Safety
///
/// `b` is a live `BranchU` whose one writer the caller is (for
/// [`BranchU::set_child_count`]), and exactly one of its slots just changed
/// from null to non-null.
#[inline(always)]
pub(crate) unsafe fn branch_u_note_fill<const OCC: bool>(b: *mut BranchU) {
    #[cfg(feature = "ablation-branchu-header-count")]
    if OCC {
        // SAFETY: caller contract.
        let w = unsafe { BranchU::child_count::<OCC>(b) };
        if w & BRANCH_U_COUNT_VALID != 0 {
            debug_assert!(((w & !BRANCH_U_COUNT_VALID) as usize) < crate::types::BRANCH_FANOUT);
            // SAFETY: caller contract.
            unsafe { BranchU::set_child_count::<OCC>(b, w + 1) };
        }
    }
    #[cfg(not(feature = "ablation-branchu-header-count"))]
    let _ = b;
}

/// Records that a slot of the `BranchU` at `b` went from non-null to null,
/// if the branch keeps a valid count. A no-op on a plain walk and without
/// the feature.
///
/// # Safety
///
/// As [`branch_u_note_fill`], for a slot that just became null.
#[inline(always)]
pub(crate) unsafe fn branch_u_note_null<const OCC: bool>(b: *mut BranchU) {
    #[cfg(feature = "ablation-branchu-header-count")]
    if OCC {
        // SAFETY: caller contract.
        let w = unsafe { BranchU::child_count::<OCC>(b) };
        if w & BRANCH_U_COUNT_VALID != 0 {
            debug_assert!(
                w & !BRANCH_U_COUNT_VALID > 0,
                "a counted BranchU slot was nulled at zero"
            );
            // SAFETY: caller contract.
            unsafe { BranchU::set_child_count::<OCC>(b, w - 1) };
        }
    }
    #[cfg(not(feature = "ablation-branchu-header-count"))]
    let _ = b;
}

/// Checks, in debug builds with the feature, that a valid header count of
/// the `BranchU` at `b` equals its non-null slots. The caller holds the
/// branch's version lock or runs with the writer gate closed, so neither
/// side can move under the check.
///
/// # Safety
///
/// As [`BranchU::child_count`], with the branch not changing for the call.
#[inline(always)]
pub(crate) unsafe fn branch_u_check_count<const OCC: bool>(b: *mut BranchU) {
    #[cfg(all(debug_assertions, feature = "ablation-branchu-header-count"))]
    if OCC {
        // SAFETY: caller contract; every slot is inside the live branch and
        // is read through the shared load.
        unsafe {
            let w = BranchU::child_count::<OCC>(b);
            if w & BRANCH_U_COUNT_VALID != 0 {
                let edges = (&raw mut (*b).edges).cast::<Edge>();
                let census = (0..crate::types::BRANCH_FANOUT)
                    .filter(|&i| !Edge::load_at::<OCC>(edges.add(i)).is_null())
                    .count();
                debug_assert_eq!(
                    (w & !BRANCH_U_COUNT_VALID) as usize,
                    census,
                    "a BranchU's header child count differs from its non-null slots"
                );
            }
        }
    }
    #[cfg(not(all(debug_assertions, feature = "ablation-branchu-header-count")))]
    let _ = b;
}

/// # Safety
///
/// `edge` must reference a live `BranchU` with ≤ `BRANCHB_UP - 1` non-null
/// children, owned by `a`, and `masks[sub]` must be the membership of its
/// slots `32 * sub ..` (as [`branch_u_digits_after_null`] leaves them).
pub(crate) unsafe fn downgrade_u_to_b<const OCC: bool>(
    a: &NodeAlloc,
    edge: &mut Edge,
    level: u8,
    masks: &[u32; 8],
) {
    crate::occ_stats::note_branch_replacement();
    let new = a.alloc_node_zeroed_dispatch::<OCC, BranchB>();
    // SAFETY: live BranchU per contract.
    unsafe {
        let old = &*edge.node_ptr().cast::<BranchU>();
        let nb = new.as_ptr();
        (*nb).level = level;
        // Each 32-slot subexpanse's membership mask, taken by the count that
        // decided this demotion, is the subexpanse's half of a bitmap word
        // and its population sizes the subarray, so only the non-null slots
        // are read here.
        for (sub, block) in old.edges.as_chunks::<32>().0.iter().enumerate() {
            let mask = masks[sub];
            debug_assert_eq!(
                mask,
                block
                    .iter()
                    .enumerate()
                    .fold(0u32, |m, (i, c)| m | (u32::from(!c.is_null()) << i)),
                "a BranchU's slot masks differ from its slots"
            );
            if mask == 0 {
                continue;
            }
            let n = mask.count_ones() as usize;
            let arr = a
                .alloc_bytes_dispatch::<OCC>(sub_edges_size(n))
                .cast::<Edge>()
                .as_ptr();
            if mask == u32::MAX {
                arr.copy_from_nonoverlapping(block.as_ptr(), 32);
            } else {
                let mut rest = mask;
                let mut filled = 0usize;
                while rest != 0 {
                    arr.add(filled)
                        .write(block[(rest.trailing_zeros() & 31) as usize]);
                    filled += 1;
                    rest &= rest - 1;
                }
            }
            (*nb).subarrays[sub] = arr;
            (*nb).pop_counts[sub] = n as u16;
            (*nb).bitmap.words[sub >> 1] |= u64::from(mask) << (32 * (sub & 1));
        }
    }
    let aux = *edge.aux_bytes();
    // The old node is about to become unreachable: make its version
    // permanently odd before the slot changes and before it is retired, so
    // a reader still covered by it restarts (`occ::version_obsolete_if`).
    // SAFETY: live node owned by `a`; its shared borrow above is not used
    // again, and this node's own bracket is not open here.
    unsafe {
        crate::occ::version_obsolete_if::<OCC>(
            &raw mut (*edge.node_ptr().cast::<BranchU>()).version,
        );
    }
    // SAFETY: old node no longer referenced.
    unsafe {
        a.free_node_dispatch::<OCC, _>(
            core::ptr::NonNull::new(edge.node_ptr().cast::<BranchU>()).unwrap(),
        )
    };
    *edge = Edge::new_node(new.as_ptr().cast(), EdgeType::BranchB.as_u8());
    edge.set_aux_bytes(aux);
}

pub(crate) const fn pow256(level: u8) -> u64 {
    1u64 << (8 * level as u32)
}

/// Frees an entire subtree, returning `edge` to null.
///
/// # Safety
///
/// Same contract as [`insert`]; nothing may reference the subtree after.
pub(crate) unsafe fn free_subtree<const OCC: bool, const MAP: bool>(
    a: &NodeAlloc,
    edge: &mut Edge,
) {
    let Some(tag) = edge.tag() else { return };
    // SAFETY: live nodes per this function's contract, freed exactly once,
    // children freed before their parent node.
    unsafe {
        match tag {
            EdgeTag::Structural(EdgeType::Null | EdgeType::FullExpanse) => {
                debug_assert!(!(MAP && matches!(tag, EdgeTag::Structural(EdgeType::FullExpanse))));
            }
            EdgeTag::Immed(im) => {
                // Multi-key map immediates own a class-sized value array in word 0.
                if MAP && im.key_count() > 1 {
                    a.free_bytes_dispatch::<OCC>(
                        core::ptr::NonNull::new(edge.node_ptr()).unwrap(),
                        crate::mutate_map::map_immed_val_size(im.key_count() as usize),
                    );
                }
            }
            EdgeTag::Structural(
                t @ (EdgeType::Leaf1
                | EdgeType::Leaf2
                | EdgeType::Leaf3
                | EdgeType::Leaf4
                | EdgeType::Leaf5
                | EdgeType::Leaf6
                | EdgeType::Leaf7),
            ) => {
                let kb = t.leaf_key_bytes().expect("leaf tag");
                let pop = edge.pop0(kb) as usize + 1;
                let size = if MAP {
                    leaf::size_map(kb, pop)
                } else {
                    leaf::size_set(kb, pop)
                };
                a.free_bytes_dispatch::<OCC>(
                    core::ptr::NonNull::new(edge.node_ptr()).unwrap(),
                    size,
                );
            }
            EdgeTag::Structural(EdgeType::LeafB1) => {
                if MAP {
                    let node = &*edge.node_ptr().cast::<LeafBitmapL>();
                    for sub in 0..8 {
                        let n = node.bitmap.subexpanse_count(sub) as usize;
                        if n > 0 {
                            a.free_bytes_dispatch::<OCC>(
                                core::ptr::NonNull::new(node.values[sub].cast()).unwrap(),
                                sub_vals_size(n),
                            );
                        }
                    }
                    a.free_node_dispatch::<OCC, _>(
                        core::ptr::NonNull::new(edge.node_ptr().cast::<LeafBitmapL>()).unwrap(),
                    );
                } else {
                    a.free_node_dispatch::<OCC, _>(
                        core::ptr::NonNull::new(edge.node_ptr().cast::<LeafBitmap1>()).unwrap(),
                    );
                }
            }
            EdgeTag::Structural(EdgeType::BranchL3) => {
                let bp = edge.node_ptr().cast::<BranchL3>();
                if OCC {
                    for i in 0..(*bp).hdr.num as usize {
                        free_child_shared::<MAP>(a, &raw mut (*bp).edges[i]);
                    }
                } else {
                    let b = &mut *bp;
                    for i in 0..b.hdr.num as usize {
                        free_child::<MAP>(a, &mut b.edges[i]);
                    }
                }
                a.free_node_dispatch::<OCC, _>(
                    core::ptr::NonNull::new(edge.node_ptr().cast::<BranchL3>()).unwrap(),
                );
            }
            EdgeTag::Structural(EdgeType::BranchL7) => {
                let bp = edge.node_ptr().cast::<BranchL7>();
                if OCC {
                    for i in 0..(*bp).hdr.num as usize {
                        free_child_shared::<MAP>(a, &raw mut (*bp).edges[i]);
                    }
                } else {
                    let b = &mut *bp;
                    for i in 0..b.hdr.num as usize {
                        free_child::<MAP>(a, &mut b.edges[i]);
                    }
                }
                a.free_node_dispatch::<OCC, _>(
                    core::ptr::NonNull::new(edge.node_ptr().cast::<BranchL7>()).unwrap(),
                );
            }
            EdgeTag::Structural(EdgeType::BranchB) => {
                let bp = edge.node_ptr().cast::<BranchB>();
                for sub in 0..8 {
                    let n = (*bp).pop_counts[sub] as usize;
                    let sa = (*bp).subarrays[sub];
                    for i in 0..n {
                        if OCC {
                            free_child_shared::<MAP>(a, sa.add(i));
                        } else {
                            free_child::<MAP>(a, &mut *sa.add(i));
                        }
                    }
                    if n > 0 {
                        a.free_bytes_dispatch::<OCC>(
                            core::ptr::NonNull::new(sa.cast()).unwrap(),
                            sub_edges_size(n),
                        );
                    }
                }
                a.free_node_dispatch::<OCC, _>(
                    core::ptr::NonNull::new(edge.node_ptr().cast::<BranchB>()).unwrap(),
                );
            }
            EdgeTag::Structural(EdgeType::BranchU) => {
                let bp = edge.node_ptr().cast::<BranchU>();
                if OCC {
                    for i in 0..256 {
                        free_child_shared::<MAP>(a, &raw mut (*bp).edges[i]);
                    }
                } else {
                    let b = &mut *bp;
                    for child in &mut b.edges {
                        free_child::<MAP>(a, child);
                    }
                }
                a.free_node_dispatch::<OCC, _>(
                    core::ptr::NonNull::new(edge.node_ptr().cast::<BranchU>()).unwrap(),
                );
            }
        }
    }
    *edge = Edge::NULL;
}

/// [`free_subtree`] of a shared tree's child edge at `child`: through a
/// local copy of the edge, so no reference into a retired node is formed and
/// nothing is stored into it while pinned readers may still read it (#1086).
///
/// # Safety
///
/// As [`free_subtree`]; `child` is an edge slot inside a node being freed.
#[inline(always)]
unsafe fn free_child_shared<const MAP: bool>(a: &NodeAlloc, child: *mut Edge) {
    // SAFETY: caller contract.
    unsafe {
        let mut c = Edge::load_at::<true>(child);
        if owns_heap::<MAP>(&c) {
            free_subtree::<true, MAP>(a, &mut c);
        }
    }
}

/// [`free_subtree`] of a plain tree's child edge, skipped when the edge owns
/// no heap block: the slot lies inside a node about to be freed, so it is
/// neither read again nor worth resetting to null.
///
/// # Safety
///
/// As [`free_subtree`]; `child` is an edge slot inside a node being freed.
#[inline(always)]
unsafe fn free_child<const MAP: bool>(a: &NodeAlloc, child: &mut Edge) {
    if owns_heap::<MAP>(child) {
        // SAFETY: caller contract.
        unsafe { free_subtree::<false, MAP>(a, child) };
    }
}

/// False only for an edge [`free_subtree`] frees nothing for: the null edge,
/// any tag at or above the immediate range on a set (immediates, the full
/// expanse and unassigned bytes), and on a map a one-key immediate, whose
/// value sits in the edge. Every other tag answers true and is decoded by
/// [`free_subtree`] as before, so the test is a filter and never a second
/// decoder. Most child edges of a random-key tree are immediates, and the
/// test keeps a whole teardown from paying a call and a tag decode for each.
#[inline(always)]
pub(crate) const fn owns_heap<const MAP: bool>(edge: &Edge) -> bool {
    let t = edge.tag_byte();
    // Immediate tags are `key_bytes << 4 | (key_count - 1)` with
    // `key_bytes >= 1`; structural tags are below 0x10, or 0x7F.
    !(t == EdgeType::Null as u8 || (t >= 0x10 && (!MAP || t & 0x0F == 0)))
}

/// Frees an entire subtree that was **never published** to the tree or seen by any reader.
///
/// Under concurrent OCC mode, this recycles all allocated blocks directly to the freelists
/// without going through EBR queues, preventing memory retention during speculative aborts.
///
/// # Safety
///
/// `edge` must represent an unpublished subtree created by this writer, not yet freed, and
/// nothing may reference it afterwards.
#[cfg(all(target_pointer_width = "64", feature = "std"))]
pub(crate) unsafe fn free_subtree_unpublished<const MAP: bool>(a: &NodeAlloc, edge: &mut Edge) {
    let Some(tag) = edge.tag() else { return };
    // SAFETY: unpublished nodes created by this thread, freed exactly once,
    // children freed before their parent node.
    unsafe {
        match tag {
            EdgeTag::Structural(EdgeType::Null | EdgeType::FullExpanse) => {
                debug_assert!(!(MAP && matches!(tag, EdgeTag::Structural(EdgeType::FullExpanse))));
            }
            EdgeTag::Immed(im) => {
                // Multi-key map immediates own a class-sized value array in word 0.
                if MAP && im.key_count() > 1 {
                    a.free_bytes_unpublished(
                        core::ptr::NonNull::new(edge.node_ptr()).unwrap(),
                        crate::mutate_map::map_immed_val_size(im.key_count() as usize),
                    );
                }
            }
            EdgeTag::Structural(
                t @ (EdgeType::Leaf1
                | EdgeType::Leaf2
                | EdgeType::Leaf3
                | EdgeType::Leaf4
                | EdgeType::Leaf5
                | EdgeType::Leaf6
                | EdgeType::Leaf7),
            ) => {
                let kb = t.leaf_key_bytes().expect("leaf tag");
                let pop = edge.pop0(kb) as usize + 1;
                let size = if MAP {
                    leaf::size_map(kb, pop)
                } else {
                    leaf::size_set(kb, pop)
                };
                a.free_bytes_unpublished(core::ptr::NonNull::new(edge.node_ptr()).unwrap(), size);
            }
            EdgeTag::Structural(EdgeType::LeafB1) => {
                if MAP {
                    let node = &*edge.node_ptr().cast::<LeafBitmapL>();
                    for sub in 0..8 {
                        let n = node.bitmap.subexpanse_count(sub) as usize;
                        if n > 0 {
                            a.free_bytes_unpublished(
                                core::ptr::NonNull::new(node.values[sub].cast()).unwrap(),
                                sub_vals_size(n),
                            );
                        }
                    }
                    a.free_node_unpublished(
                        core::ptr::NonNull::new(edge.node_ptr().cast::<LeafBitmapL>()).unwrap(),
                    );
                } else {
                    a.free_node_unpublished(
                        core::ptr::NonNull::new(edge.node_ptr().cast::<LeafBitmap1>()).unwrap(),
                    );
                }
            }
            EdgeTag::Structural(EdgeType::BranchL3) => {
                let b = &mut *edge.node_ptr().cast::<BranchL3>();
                for i in 0..b.hdr.num as usize {
                    free_subtree_unpublished::<MAP>(a, &mut b.edges[i]);
                }
                a.free_node_unpublished(
                    core::ptr::NonNull::new(edge.node_ptr().cast::<BranchL3>()).unwrap(),
                );
            }
            EdgeTag::Structural(EdgeType::BranchL7) => {
                let b = &mut *edge.node_ptr().cast::<BranchL7>();
                for i in 0..b.hdr.num as usize {
                    free_subtree_unpublished::<MAP>(a, &mut b.edges[i]);
                }
                a.free_node_unpublished(
                    core::ptr::NonNull::new(edge.node_ptr().cast::<BranchL7>()).unwrap(),
                );
            }
            EdgeTag::Structural(EdgeType::BranchB) => {
                let b = &mut *edge.node_ptr().cast::<BranchB>();
                for sub in 0..8 {
                    let n = b.pop_counts[sub] as usize;
                    for i in 0..n {
                        free_subtree_unpublished::<MAP>(a, &mut *b.subarrays[sub].add(i));
                    }
                    if n > 0 {
                        a.free_bytes_unpublished(
                            core::ptr::NonNull::new(b.subarrays[sub].cast()).unwrap(),
                            sub_edges_size(n),
                        );
                    }
                }
                a.free_node_unpublished(
                    core::ptr::NonNull::new(edge.node_ptr().cast::<BranchB>()).unwrap(),
                );
            }
            EdgeTag::Structural(EdgeType::BranchU) => {
                let b = &mut *edge.node_ptr().cast::<BranchU>();
                for child in &mut b.edges {
                    free_subtree_unpublished::<MAP>(a, child);
                }
                a.free_node_unpublished(
                    core::ptr::NonNull::new(edge.node_ptr().cast::<BranchU>()).unwrap(),
                );
            }
        }
    }
    *edge = Edge::NULL;
}

#[cfg(test)]
mod tests {
    #[cfg(debug_assertions)]
    use super::*;
    #[cfg(debug_assertions)]
    use core::ptr::NonNull;
    #[cfg(debug_assertions)]
    use std::sync::Arc;

    #[cfg(debug_assertions)]
    struct TestAllocGuard<'a> {
        alloc: &'a NodeAlloc,
        ptr: NonNull<u8>,
        size: usize,
    }

    #[cfg(debug_assertions)]
    impl Drop for TestAllocGuard<'_> {
        fn drop(&mut self) {
            // SAFETY: ptr was allocated with size on alloc and is freed once on drop/unwind.
            unsafe { self.alloc.free_bytes(self.ptr, self.size) };
        }
    }

    /// Negative control (§2.3, #479): exercises `a.assert_bracketed()` at
    /// `insert_with_path_flat` (case 0x05, Leaf1 in-place shift).
    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "node interior mutated outside any version bracket")]
    fn negative_control_flat_leaf1_inplace_panics_unbracketed() {
        let alloc = NodeAlloc::new();
        alloc.defer_to(Arc::new(crate::occ::Collector::new()));

        let size = leaf::size_set(1, 3);
        let ptr = alloc.alloc_bytes(size);
        let _guard = TestAllocGuard {
            alloc: &alloc,
            ptr,
            size,
        };

        // SAFETY: freshly allocated leaf has capacity for 3 entries.
        unsafe {
            let p = ptr.as_ptr();
            *p.add(0) = 0x02;
            *p.add(1) = 0x05;
            *p.add(2) = 0x09;
        }
        let mut edge = Edge::new_node(ptr.as_ptr(), EdgeType::Leaf1.as_u8());
        edge.set_pop0(1, 2); // pop0 = 2 => pop = 3

        let mut path = InsertPath::empty();
        // SAFETY: edge is a valid Leaf1 node.
        unsafe { insert_with_path_flat(&alloc, &mut edge, 0x07, 1, &mut path) };
    }

    /// Positive companion: covered Leaf1 in-place mutation succeeds quietly.
    #[test]
    #[cfg(debug_assertions)]
    fn positive_control_flat_leaf1_inplace_quiet_when_covered() {
        let alloc = NodeAlloc::new();
        alloc.defer_to(Arc::new(crate::occ::Collector::new()));

        let size = leaf::size_set(1, 3);
        let ptr = alloc.alloc_bytes(size);
        let _guard = TestAllocGuard {
            alloc: &alloc,
            ptr,
            size,
        };

        // SAFETY: freshly allocated leaf has capacity for 3 entries.
        unsafe {
            let p = ptr.as_ptr();
            *p.add(0) = 0x02;
            *p.add(1) = 0x05;
            *p.add(2) = 0x09;
        }
        let mut edge = Edge::new_node(ptr.as_ptr(), EdgeType::Leaf1.as_u8());
        edge.set_pop0(1, 2); // pop0 = 2 => pop = 3

        let mut path = InsertPath::empty();
        alloc.bracket_enter_any();
        // SAFETY: edge is a valid Leaf1 node.
        let inserted = unsafe { insert_with_path_flat(&alloc, &mut edge, 0x07, 1, &mut path) };
        alloc.bracket_leave_any();
        assert!(inserted);
    }

    /// Negative control (§2.3, #479): exercises `a.assert_bracketed()` at
    /// `insert_with_path_flat` (case 0x06..=0x0B, Leaf2..Leaf7 in-place shift).
    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "node interior mutated outside any version bracket")]
    fn negative_control_flat_leaf2_inplace_panics_unbracketed() {
        let alloc = NodeAlloc::new();
        alloc.defer_to(Arc::new(crate::occ::Collector::new()));

        let size = leaf::size_set(2, 3);
        let ptr = alloc.alloc_bytes(size);
        let _guard = TestAllocGuard {
            alloc: &alloc,
            ptr,
            size,
        };

        // SAFETY: freshly allocated leaf has capacity for 3 2-byte entries.
        unsafe {
            let p = ptr.as_ptr();
            write_packed(p, 0, 2, 0x0102);
            write_packed(p, 1, 2, 0x0105);
            write_packed(p, 2, 2, 0x0109);
        }
        let mut edge = Edge::new_node(ptr.as_ptr(), EdgeType::Leaf2.as_u8());
        edge.set_pop0(2, 2); // pop0 = 2 => pop = 3

        let mut path = InsertPath::empty();
        // SAFETY: edge is a valid Leaf2 node.
        unsafe { insert_with_path_flat(&alloc, &mut edge, 0x0107, 2, &mut path) };
    }

    /// Positive companion: covered Leaf2 in-place mutation succeeds quietly.
    #[test]
    #[cfg(debug_assertions)]
    fn positive_control_flat_leaf2_inplace_quiet_when_covered() {
        let alloc = NodeAlloc::new();
        alloc.defer_to(Arc::new(crate::occ::Collector::new()));

        let size = leaf::size_set(2, 3);
        let ptr = alloc.alloc_bytes(size);
        let _guard = TestAllocGuard {
            alloc: &alloc,
            ptr,
            size,
        };

        // SAFETY: freshly allocated leaf has capacity for 3 2-byte entries.
        unsafe {
            let p = ptr.as_ptr();
            write_packed(p, 0, 2, 0x0102);
            write_packed(p, 1, 2, 0x0105);
            write_packed(p, 2, 2, 0x0109);
        }
        let mut edge = Edge::new_node(ptr.as_ptr(), EdgeType::Leaf2.as_u8());
        edge.set_pop0(2, 2); // pop0 = 2 => pop = 3

        let mut path = InsertPath::empty();
        alloc.bracket_enter_any();
        // SAFETY: edge is a valid Leaf2 node.
        let inserted = unsafe { insert_with_path_flat(&alloc, &mut edge, 0x0107, 2, &mut path) };
        alloc.bracket_leave_any();
        assert!(inserted);
    }

    /// Structural attribution pinning (§5, Refs #813): asserts that every `anc_depth += 1`
    /// in the flat insert descent is paired with an immediately preceding `ancestors[anc_depth].write(`.
    #[test]
    fn structural_ancestor_writes_are_paired_with_increments() {
        let lines: Vec<&str> = include_str!("mutate.rs")
            .lines()
            .take_while(|line| !line.starts_with("#[cfg(test)]"))
            .collect();
        let write_pat = "ancestors[anc_depth].write(";
        let inc_pat = "anc_depth += 1;";
        // Strip comments before matching (§5 item 2d). A predicate that tests only the
        // start of a trimmed line treats a block-commented statement and a trailing
        // `// ancestors[anc_depth].write(` decoy as live code, so the census stays at 7
        // while the guarded write is disabled — the scanner passes with the code it
        // guards dead. This stripper fails closed: a mis-parse moves the counts and
        // turns the test red rather than silently green.
        let mut in_block = false;
        let code: Vec<String> = lines
            .iter()
            .map(|line| {
                let mut rest: &str = line;
                let mut out = String::new();
                loop {
                    if in_block {
                        match rest.find("*/") {
                            Some(end) => {
                                in_block = false;
                                rest = &rest[end + 2..];
                            }
                            None => break,
                        }
                    } else {
                        match (rest.find("//"), rest.find("/*")) {
                            (Some(l), Some(b)) if l < b => {
                                out.push_str(&rest[..l]);
                                break;
                            }
                            (Some(l), None) => {
                                out.push_str(&rest[..l]);
                                break;
                            }
                            (_, Some(b)) => {
                                out.push_str(&rest[..b]);
                                in_block = true;
                                rest = &rest[b + 2..];
                            }
                            (None, None) => {
                                out.push_str(rest);
                                break;
                            }
                        }
                    }
                }
                out
            })
            .collect();
        let writes = code.iter().filter(|l| l.contains(write_pat)).count();
        let incs = code.iter().filter(|l| l.contains(inc_pat)).count();
        assert_eq!(
            writes, 7,
            "expected exactly 7 ancestor write sites in mutate.rs, found {writes}"
        );
        assert_eq!(
            incs, 7,
            "expected exactly 7 anc_depth increments in mutate.rs, found {incs}"
        );
        for (i, line) in code.iter().enumerate() {
            if line.contains(inc_pat) {
                let start = i.saturating_sub(4);
                let window = &code[start..i];
                assert!(
                    window.iter().any(|prev| prev.contains(write_pat)),
                    "anc_depth += 1 at line {} is not preceded by active {} within 4 lines",
                    i + 1,
                    write_pat
                );
            }
        }
    }
}

#[cfg(test)]
mod owns_heap_tests {
    use super::*;

    /// Whether [`free_subtree`] frees anything for an edge whose tag byte is
    /// `t`, read off its own decode: structural nodes other than null and the
    /// full expanse own a block, and so does a map immediate of two or more
    /// keys (its value array).
    fn decode_frees(t: u8, map: bool) -> bool {
        match EdgeTag::from_u8(t) {
            None | Some(EdgeTag::Structural(EdgeType::Null | EdgeType::FullExpanse)) => false,
            Some(EdgeTag::Structural(_)) => true,
            Some(EdgeTag::Immed(im)) => map && im.key_count() > 1,
        }
    }

    /// The teardown filter skips an edge only where the walk would free
    /// nothing, and skips every immediate it can: on all 256 tag bytes, for
    /// both flavors.
    #[test]
    fn owns_heap_skips_exactly_the_edges_that_own_nothing() {
        let mut skipped = [0usize; 2];
        for t in 0..=u8::MAX {
            let mut e = Edge::NULL;
            e.set_tag(t);
            let (set, map) = (owns_heap::<false>(&e), owns_heap::<true>(&e));
            assert!(
                set || !decode_frees(t, false),
                "set: tag {t:#04x} owns a block"
            );
            assert!(
                map || !decode_frees(t, true),
                "map: tag {t:#04x} owns a block"
            );
            if let Some(EdgeTag::Immed(im)) = EdgeTag::from_u8(t) {
                assert!(!set, "set: immediate tag {t:#04x} not skipped");
                assert_eq!(map, im.key_count() > 1, "map: immediate tag {t:#04x}");
            }
            skipped[0] += usize::from(!set);
            skipped[1] += usize::from(!map);
        }
        assert!(!owns_heap::<false>(&Edge::NULL) && !owns_heap::<true>(&Edge::NULL));
        assert!(skipped[0] > skipped[1] && skipped[1] > 1, "{skipped:?}");
    }

    /// Keys whose low bytes cluster, so the trees hold single-key and
    /// multi-key immediates beside leaves and branches.
    fn teardown_keys() -> Vec<u64> {
        let mut x = 0x9E37_79B9_7F4A_7C15_u64;
        let mut keys = Vec::new();
        for i in 0..20_000u64 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            keys.push(x);
            if i % 3 == 0 {
                keys.push(x ^ 1);
            }
            if i % 7 == 0 {
                keys.push(x ^ 3);
            }
        }
        // Groups of 512 keys under one 48-bit prefix: too many for a leaf, so
        // a branch splits them on the second-lowest byte and each child holds
        // two one-byte keys, a multi-key immediate.
        for g in 1..=8u64 {
            for sub in 0..256u64 {
                for j in 1..=2u64 {
                    keys.push((g << 56) | (sub << 8) | j);
                }
            }
        }
        keys
    }

    /// A plain clear frees every block on both flavors, with the filter in
    /// the walk: no allocation and no byte is left live.
    #[test]
    fn plain_clear_with_skipped_immediates_frees_every_block() {
        let keys = teardown_keys();
        let mut map = crate::map::ExpanseMap::new();
        let mut set = crate::set::ExpanseSet::new();
        for &k in &keys {
            map.insert(k, k.rotate_left(7));
            set.insert(k);
        }
        let live = (map.live_allocs(), set.live_allocs());
        map.clear_plain();
        set.clear_plain();
        assert!(live.0 > 1 && live.1 > 1, "{live:?}");
        assert_eq!((map.live_allocs(), map.mem_used()), (0, 0));
        assert_eq!((set.live_allocs(), set.mem_used()), (0, 0));
    }
}

/// The plain removal walks' `BranchU` slot bound in the parent edge
/// (`node::BRANCH_U_EDGE_BOUND_BYTE`, #1679).
#[cfg(all(test, feature = "std"))]
mod branch_u_edge_bound_tests {
    use super::*;
    use crate::map::ExpanseMap;
    use crate::node::BRANCH_U_EDGE_BOUND_MAX_LEVEL;
    use crate::set::ExpanseSet;

    /// One `BranchU` edge below level 7: the branch's level, the bound its
    /// edge carries, and the branch's non-null slots.
    struct UEdge {
        level: u8,
        bound: usize,
        digits: usize,
    }

    /// Every `BranchU` edge at or below `BRANCH_U_EDGE_BOUND_MAX_LEVEL`
    /// under `edge`, a slot at `level`, and every `BranchB` edge there that
    /// sits in a slot of its own level.
    ///
    /// # Safety
    /// `edge` is a live, well-formed edge of a tree nothing else mutates.
    unsafe fn collect(edge: *mut Edge, level: u8, us: &mut Vec<UEdge>, bs: &mut Vec<*mut Edge>) {
        // SAFETY: caller contract.
        let e = unsafe { &*edge };
        let Some(EdgeTag::Structural(t)) = e.tag() else {
            return;
        };
        if !matches!(
            t,
            EdgeType::BranchL3 | EdgeType::BranchL7 | EdgeType::BranchB | EdgeType::BranchU
        ) {
            return;
        }
        // SAFETY: a live branch edge.
        let bl = unsafe { branch_form_level(e, t, level) };
        // SAFETY: each arm reads the live node of its tag.
        unsafe {
            match t {
                EdgeType::BranchU => {
                    let b = e.node_ptr().cast::<BranchU>();
                    // A `BranchU` never skips: its slot is at its own level.
                    assert_eq!(bl, level);
                    if bl <= BRANCH_U_EDGE_BOUND_MAX_LEVEL {
                        us.push(UEdge {
                            level: bl,
                            bound: e.branch_u_bound(),
                            digits: (*b).edges.iter().filter(|c| !c.is_null()).count(),
                        });
                    }
                    for i in 0..crate::types::BRANCH_FANOUT {
                        collect(&raw mut (*b).edges[i], bl - 1, us, bs);
                    }
                }
                EdgeType::BranchB => {
                    let b = e.node_ptr().cast::<BranchB>();
                    if bl == level && bl <= BRANCH_U_EDGE_BOUND_MAX_LEVEL {
                        bs.push(edge);
                    }
                    for sub in 0..8 {
                        for i in 0..(*b).pop_counts[sub] as usize {
                            collect((*b).subarrays[sub].add(i), bl - 1, us, bs);
                        }
                    }
                }
                EdgeType::BranchL3 => {
                    let b = e.node_ptr().cast::<BranchL3>();
                    for i in 0..(*b).hdr.num as usize {
                        collect(&raw mut (*b).edges[i], bl - 1, us, bs);
                    }
                }
                _ => {
                    let b = e.node_ptr().cast::<BranchL7>();
                    for i in 0..(*b).hdr.num as usize {
                        collect(&raw mut (*b).edges[i], bl - 1, us, bs);
                    }
                }
            }
        }
    }

    fn map_edges(map: &ExpanseMap) -> (Vec<UEdge>, Vec<*mut Edge>) {
        let (mut us, mut bs) = (Vec::new(), Vec::new());
        // SAFETY: the map is borrowed for the walk and is not shared.
        unsafe {
            let top = map.root_top_ptr();
            if !top.is_null() {
                collect(top, 8, &mut us, &mut bs);
            }
        }
        (us, bs)
    }

    fn set_edges(set: &ExpanseSet) -> Vec<UEdge> {
        let (mut us, mut bs) = (Vec::new(), Vec::new());
        // SAFETY: as in `map_edges`.
        unsafe {
            let top = set.root_top_ptr();
            if !top.is_null() {
                collect(top, 8, &mut us, &mut bs);
            }
        }
        us
    }

    /// Up to two keys under each of 256 level-6 digits, below a shared
    /// two-byte prefix: one `BranchU` at level 6.
    fn key(d: u64, j: u64) -> u64 {
        (0x12 << 56) | (d << 40) | j
    }

    /// The single level-6 `BranchU`, if the tree still has one.
    fn the_branch(us: &[UEdge]) -> Option<&UEdge> {
        assert!(us.len() <= 1, "one BranchU below level 7 at most");
        us.first()
    }

    /// A drain through the plain map removal: the first removal that empties
    /// a slot counts the slots and stores the exact count in the edge, each
    /// later one lowers it by one, the branch is demoted when the floor is
    /// reached, and the tree validates after every removal (the validator
    /// rejects an edge bound above the live slots).
    #[test]
    fn map_drain_tracks_the_edge_bound_to_the_floor_and_empty() {
        let mut map = ExpanseMap::new();
        for d in 0..256 {
            for j in 0..2 {
                map.insert(key(d, j), d);
            }
        }
        let (us, _) = map_edges(&map);
        let u = the_branch(&us).expect("precondition: a level-6 BranchU");
        assert_eq!(
            (u.level, u.bound, u.digits),
            (6, 0, 256),
            "a new branch's bound is 0"
        );
        let mut demoted = None;
        for d in 0..256u64 {
            assert_eq!(map.remove(key(d, 0)), Some(d));
            // Removing one of a digit's two keys nulls no slot.
            let (us, _) = map_edges(&map);
            if let Some(u) = the_branch(&us) {
                assert_eq!(u.digits, 256 - d as usize);
                assert_eq!(u.bound, if d == 0 { 0 } else { u.digits }, "digit {d}");
            }
            assert_eq!(map.remove(key(d, 1)), Some(d));
            map.validate();
            let (us, _) = map_edges(&map);
            match the_branch(&us) {
                Some(u) => {
                    assert_eq!(u.digits, 255 - d as usize);
                    assert_eq!(u.bound, u.digits, "digit {d}: the bound tracks the slots");
                }
                None if demoted.is_none() => demoted = Some(255 - d as usize),
                None => {}
            }
        }
        assert_eq!(demoted, Some(crate::types::BRANCHU_TO_B_DOWN));
        assert!(map.is_empty());
    }

    /// The set twin of the map drain.
    #[test]
    fn set_drain_tracks_the_edge_bound_to_the_floor_and_empty() {
        let mut set = ExpanseSet::new();
        for d in 0..256 {
            for j in 0..2 {
                set.insert(key(d, j));
            }
        }
        let us = set_edges(&set);
        let u = the_branch(&us).expect("precondition: a level-6 BranchU");
        assert_eq!((u.level, u.bound, u.digits), (6, 0, 256));
        let mut demoted = None;
        for d in 0..256u64 {
            assert!(set.remove(key(d, 0)));
            assert!(set.remove(key(d, 1)));
            set.validate();
            let us = set_edges(&set);
            match the_branch(&us) {
                Some(u) => assert_eq!(u.bound, u.digits, "digit {d}"),
                None if demoted.is_none() => demoted = Some(255 - d as usize),
                None => {}
            }
        }
        assert_eq!(demoted, Some(crate::types::BRANCHU_TO_B_DOWN));
        assert!(set.is_empty());
    }

    /// Inserts between the removals fill slots without moving the bound, so
    /// it falls below the live slots and stays a lower bound: the tree
    /// validates after every step, and the branch is still demoted exactly
    /// at the floor.
    #[test]
    fn map_refills_leave_the_edge_bound_a_lower_bound() {
        let mut map = ExpanseMap::new();
        for d in 0..256 {
            map.insert(key(d, 0), d);
        }
        let mut live = [true; 256];
        let mut x = 0x2545_F491_4F6C_DD1Du64;
        let mut below = 0usize;
        let mut demoted_at = None;
        for step in 0..4_000u32 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let d = (x % 256) as usize;
            if (x >> 32).is_multiple_of(4) {
                if !live[d] {
                    map.insert(key(d as u64, 0), d as u64);
                    live[d] = true;
                }
            } else if live[d] {
                assert_eq!(map.remove(key(d as u64, 0)), Some(d as u64), "step {step}");
                live[d] = false;
            }
            map.validate_defensive()
                .unwrap_or_else(|e| panic!("step {step}: {e}"));
            let n = live.iter().filter(|&&l| l).count();
            let (us, _) = map_edges(&map);
            match the_branch(&us) {
                Some(u) => {
                    assert_eq!(u.digits, n);
                    assert!(u.bound <= n, "step {step}");
                    below += usize::from(u.bound < n);
                }
                None if demoted_at.is_none() => demoted_at = Some(n),
                None => {}
            }
            if n < 100 {
                break;
            }
        }
        assert!(below > 0, "a refill left the bound below the live slots");
        assert_eq!(demoted_at, Some(crate::types::BRANCHU_TO_B_DOWN));
        for d in 0..256u64 {
            assert_eq!(
                map.get(key(d, 0)),
                live[d as usize].then_some(d),
                "digit {d}"
            );
        }
    }

    /// A `BranchB` promoted to a `BranchU` starts the new edge's bound at 0,
    /// whatever byte the `BranchB` edge held there: the promotion copies the
    /// other aux bytes, and a byte left from elsewhere could exceed the new
    /// branch's slots.
    #[test]
    fn promotion_starts_the_edge_bound_at_zero() {
        let mut map = ExpanseMap::new();
        for d in 0..100 {
            map.insert(key(d, 0), d);
        }
        // A second level-7 digit, so the level-6 branch sits in a slot of
        // its own level rather than behind a narrow pointer, whose byte 6
        // is a decode digit.
        map.insert(key(0, 0) | (1 << 48), 0);
        let (us, bs) = map_edges(&map);
        assert!(
            us.is_empty() && bs.len() == 1,
            "precondition: one level-6 BranchB in a level-6 slot"
        );
        // SAFETY: the map's own live edge, not shared; byte 6 of a `BranchB`
        // edge in a level-6 slot is outside its `pop0` and decodes nothing.
        unsafe {
            let e = &mut *bs[0].cast::<Edge>();
            let mut aux = *e.aux_bytes();
            aux[crate::node::BRANCH_U_EDGE_BOUND_BYTE] = 0xFF;
            e.set_aux_bytes(aux);
        }
        map.validate();
        for d in 100..256 {
            map.insert(key(d, 0), d);
        }
        let (us, _) = map_edges(&map);
        let u = the_branch(&us).expect("promoted to a BranchU");
        assert_eq!((u.bound, u.digits), (0, 256));
        map.validate();
        assert_eq!(map.remove(key(0, 0)), Some(0));
        let (us, _) = map_edges(&map);
        assert_eq!(
            the_branch(&us).map(|u| (u.bound, u.digits)),
            Some((255, 255))
        );
    }
}
