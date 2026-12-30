//! Phase 4: the read-only lookup engine.
//!
//! [`test_set`] (set-flavor presence, the future `ExpanseSet`; compat:
//! Judy1) and [`get_map`] (map-flavor retrieval, the future `ExpanseMap`;
//! compat: JudyL) walk a subtree from an edge, decoding one
//! key digit per branch level. The walk is an iterative tag-dispatched
//! state machine: zero allocation, zero locks, at most one or two cache
//! lines touched per node (the Phase 3 geometry guarantee).
//!
//! `level` semantics: a call `lookup(edge, key, level)` means `edge` covers
//! an expanse of `level` undecoded low key bytes; digits at levels above
//! `level` were consumed (and validated) by the caller. A branch-tagged edge
//! sits *at* `level` and consumes `digit(key, level)`; leaf and immediate
//! tags state their own remaining-byte count.
//!
//! Narrow pointers: a leaf child (linear or bitmap) may sit below its
//! parent with skipped digits, validated against the edge's decode bytes
//! (`decode[i]` = the key digit at level `child_level + 1 + i`); the
//! mutation engines synthesize these for last-byte-divergent key sets.
//! Branch children **do** skip levels: a branch stores its own level in
//! its header (`BranchHeader.level` / `BranchB.level`), which
//! `mutate::branch_form_level` reads on every branch step. The original
//! resolves the same problem with per-level tag variants instead, which
//! keeps the level in a byte the walk has already loaded — see
//! `docs/ARCHITECTURE.md` §6 for why that trade is still open here.
//!
//! Two standing restrictions remain:
//!
//! - **immediate edges never skip** (their key bytes occupy the decode
//!   region; an immediate's `key_bytes` *is* its level, as in the original
//!   design), and a full-expanse edge covers its whole current expanse;
//! - **`BranchU` never skips** — it has no header to carry a level, so a
//!   skipping `BranchB` is wrapped one level above its form before it can
//!   be upgraded.
//!
//! Linear leaves (`Leaf1..Leaf7`) are header-less packed allocations whose
//! population comes from the parent edge's `pop0` — see `leaf`.

use crate::leaf;
use crate::node::{BranchB, BranchL3, BranchL7, BranchU, Edge, LeafBitmap1, LeafBitmapL};
use crate::types::{ImmedType, Key, digit};

/// Precomputed key masks for 1-key immediate edges per byte width (1..=7).
const IMM_MASKS: [u64; 8] = [
    0,
    0x0000_0000_0000_00FF,
    0x0000_0000_0000_FFFF,
    0x0000_0000_00FF_FFFF,
    0x0000_0000_FFFF_FFFF,
    0x0000_00FF_FFFF_FFFF,
    0x0000_FFFF_FFFF_FFFF,
    0x00FF_FFFF_FFFF_FFFF,
];

/// Validates the skipped digits of a narrow pointer: the edge's decode bytes
/// for a child at `child_level` must equal the key digits at levels
/// `child_level + 1 ..= level`.
#[inline(always)]
pub(crate) fn decode_matches(edge: &Edge, key: Key, child_level: u8, level: u8) -> bool {
    debug_assert!(child_level <= level && level <= 7);
    let count = (level - child_level) as usize;
    if count == 0 {
        return true;
    }
    let mask = IMM_MASKS[count] << ((child_level as u32) << 3);
    ((key ^ edge.aux_word()) & mask) == 0
}

/// Matches `key` against the packed keys of an immediate edge and returns the
/// slot of the match, if any. `payload` holds `im.key_count()` keys of
/// `im.key_bytes()` bytes each, sorted, each key little-endian.
#[inline(always)]
fn immed_find(im: ImmedType, payload: &[u8], key: Key) -> Option<usize> {
    // Width-monomorphized like `leaf::search_fixed`. At a runtime width
    // the slice comparison lowers to a `memcmp` **call** — through a PLT
    // stub, once per stored key — and this is the terminal form roughly
    // two thirds of random-key lookups land on, i.e. the hottest
    // comparison in the library (issue #1).
    match im.key_bytes() {
        1 => immed_find_fixed::<1>(im, payload, key),
        2 => immed_find_fixed::<2>(im, payload, key),
        3 => immed_find_fixed::<3>(im, payload, key),
        4 => immed_find_fixed::<4>(im, payload, key),
        5 => immed_find_fixed::<5>(im, payload, key),
        6 => immed_find_fixed::<6>(im, payload, key),
        _ => immed_find_fixed::<7>(im, payload, key),
    }
}

/// Scans an immediate's packed keys at a compile-time width.
///
/// The single-key case — the common terminal for sparse and random keys —
/// collapses to a masked integer compare with no loop at all.
#[inline(always)]
fn immed_find_fixed<const KB: usize>(im: ImmedType, payload: &[u8], key: Key) -> Option<usize> {
    let n = im.key_count() as usize;
    let needle = crate::mutate::key_low(key, KB as u8);
    let ptr = payload.as_ptr();
    // SAFETY: payload holds at least n * KB readable bytes per ImmedType invariant and i < n.
    (0..n).find(|&i| unsafe { crate::mutate::read_packed_fixed::<KB>(ptr, i) } == needle)
}

/// Where a map lookup found its key: the key's slot among the `pop` sorted
/// keys of the leaf (or multi-key immediate, or root leaf) that holds it, and
/// those keys' value array. A found key's neighbour in that leaf is then one
/// read away ([`LeafPos::neighbour`]), where a second search would descend
/// from the root again. Forms whose neighbour is not a slot away (a
/// one-key immediate, a bitmap leaf) report [`LeafPos::NONE`].
///
/// Valid only while the tree it was read from is not mutated.
#[derive(Clone, Copy)]
pub(crate) struct LeafPos {
    /// `pop` keys of `kb` bytes, packed as `leaf::search` reads them, or
    /// full `u64` keys when `kb == 8` (a `MapCore` root leaf).
    pub(crate) keys: *const u8,
    /// The `pop` values, parallel to `keys`.
    pub(crate) vals: *const u64,
    pub(crate) slot: usize,
    pub(crate) pop: usize,
    pub(crate) kb: u8,
}

impl LeafPos {
    /// No neighbour information: [`Self::neighbour`] answers `None`.
    pub(crate) const NONE: Self = Self {
        keys: core::ptr::null(),
        vals: core::ptr::null(),
        slot: 0,
        pop: 0,
        kb: 0,
    };

    /// The entry after (`FWD`) or before the found key `key` in the same
    /// leaf, as `(key, value)`; `None` when the found key is that leaf's last
    /// (first) entry or the position is [`Self::NONE`]. `None` therefore
    /// means "not in this leaf", never "no such entry".
    ///
    /// # Safety
    ///
    /// `self` came from a lookup of `key` in a tree that has not been
    /// mutated since.
    #[inline(always)]
    pub(crate) unsafe fn neighbour<const FWD: bool>(self, key: Key) -> Option<(Key, u64)> {
        let s = if FWD {
            self.slot + 1
        } else {
            self.slot.wrapping_sub(1)
        };
        if s >= self.pop {
            return None;
        }
        // SAFETY: `s < pop`, and per the contract `keys` and `vals` hold
        // `pop` live entries of the leaf the lookup found `key` in.
        unsafe {
            let k = if self.kb == 8 {
                *self.keys.cast::<u64>().add(s)
            } else {
                // The leaf holds every key sharing `key`'s bytes above its
                // `kb` low bytes, so the neighbour differs only there.
                (key & !IMM_MASKS[self.kb as usize])
                    | crate::mutate::read_packed(self.keys, s, self.kb as usize)
            };
            Some((k, *self.vals.add(s)))
        }
    }
}

/// What a map lookup does with the value it found and the found key's
/// [`LeafPos`]. A trait rather than a closure so that every implementation
/// marks `found` `#[inline(always)]`: the walk calls it from several leaf
/// arms, and a closure there was left out of line, costing every lookup a
/// call.
pub(crate) trait OnFound<R> {
    /// The lookup's result for a found key.
    fn found(self, value: u64, pos: LeafPos) -> R;
}

/// [`OnFound`] for [`get_map`]: the value alone.
#[derive(Clone, Copy)]
struct ValueOnly;

impl OnFound<Option<u64>> for ValueOnly {
    #[inline(always)]
    fn found(self, value: u64, _: LeafPos) -> Option<u64> {
        Some(value)
    }
}

/// The shared descent; `MAP` selects map flavor (values) over set flavor.
///
/// # Safety
///
/// Every pointer-tagged edge reachable from `edge` must point to a live,
/// well-formed node of the type its tag names, with subarray/value pointers
/// consistent with their bitmaps and counts (the tree invariants that the
/// mutation engine maintains and `docs/TESTING.md`'s validator checks).
/// The shared descent body. `#[inline(always)]` is load-bearing twice
/// over: it fuses the walk into the public entries (portable path), and
/// it lets the `#[target_feature(enable = "popcnt")]` entry clones adopt
/// the feature for every bitmap rank inside (a featureless callee may
/// inline into a feature-enabled caller; the reverse is forbidden).
///
/// **Dispatch lives at the PUBLIC SIGNATURES, and both prior placements
/// were measured and regressed.** Per-operation clones of the bitmap
/// ranks: every arm up (map_get/clustered +9.4%) — each fused rank
/// became a real call. Walk-granularity clones returning the internal
/// `Lookup`: a ~30-instruction wrapper per lookup, because the caller's
/// `Lookup -> Option<u64>` remap after the call blocks the sibling-call
/// optimization. Cloning at the public signature puts the remap INSIDE
/// the clone, so the dispatcher is load + test + tail-jump.
///
#[inline(always)]
unsafe fn walk_set_impl(edge: &Edge, key: Key, level: u8) -> bool {
    let (mut edge, mut level) = (edge, level);
    loop {
        debug_assert!((1..=8).contains(&level));
        let tag = edge.tag_byte();

        match tag {
            0x00 => return false, // EdgeType::Null

            0x01 => {
                descent_visit!(Edge);
                // SAFETY: pointer-tagged edge → live BranchL3.
                let b = unsafe { &*edge.node_ptr().cast::<BranchL3>() };
                let bl = b.hdr.level;
                if bl < level && !decode_matches(edge, key, bl, level) {
                    return false;
                }
                let d = digit(key, bl);
                let num = b.hdr.num as usize;
                let slot = if b.hdr.digits[0] == d {
                    0
                } else if num > 1 && b.hdr.digits[1] == d {
                    1
                } else if num > 2 && b.hdr.digits[2] == d {
                    2
                } else {
                    return false;
                };
                // SAFETY: `slot < 3` accesses a valid child edge pointer.
                edge = unsafe { &*b.edges.as_ptr().add(slot) };
                level = bl - 1;
            }

            0x02 => {
                descent_visit!(Edge);
                // SAFETY: pointer-tagged edge → live BranchL7.
                let b = unsafe { &*edge.node_ptr().cast::<BranchL7>() };
                let bl = b.hdr.level;
                if bl < level && !decode_matches(edge, key, bl, level) {
                    return false;
                }
                let d = digit(key, bl);
                let Some(slot) = b.hdr.find(d) else {
                    return false;
                };
                debug_assert!(slot < b.edges.len());
                // SAFETY: `slot < 7` accesses a valid child edge pointer.
                edge = unsafe { &*b.edges.as_ptr().add(slot) };
                level = bl - 1;
            }

            0x03 => {
                descent_visit!(Edge);
                // SAFETY: pointer-tagged edge → live BranchB.
                let b = unsafe { &*edge.node_ptr().cast::<BranchB>() };
                let bl = b.level;
                if bl < level && !decode_matches(edge, key, bl, level) {
                    return false;
                }
                let d = digit(key, bl);
                let Some((sub, slot)) = b.bitmap.test_and_subexpanse_rank_with_sub(d) else {
                    return false;
                };
                descent_visit!(BranchBSubarray);
                // SAFETY: `sub < 8` accesses a valid subarray pointer; the bit is set,
                // so the subexpanse subarray is non-null and holds at least `subexpanse_rank + 1` edges.
                let sub_ptr = unsafe { *b.subarrays.as_ptr().add(sub) };
                // SAFETY: slot is the verified rank inside the live subexpanse subarray.
                edge = unsafe { &*sub_ptr.add(slot) };
                level = bl - 1;
            }

            0x04 => {
                descent_visit!(Edge);
                let mut b_ptr = edge.node_ptr().cast::<BranchU>();
                loop {
                    let d = digit(key, level);
                    // SAFETY: pointer-tagged edge → live BranchU with 256 edges.
                    let next_edge = unsafe { &*(*b_ptr).edges.as_ptr().add(d as usize) };
                    level -= 1;
                    let next_tag = next_edge.tag_byte();
                    if next_tag == 0x04 {
                        descent_visit!(Edge);
                        b_ptr = next_edge.node_ptr().cast::<BranchU>();
                    } else {
                        edge = next_edge;
                        break;
                    }
                }
            }

            0x0C => {
                if level > 1 && !decode_matches(edge, key, 1, level) {
                    return false;
                }
                descent_visit!(Leaf);
                let d = (key & 0xFF) as u8;
                // SAFETY: pointer-tagged edge → live LeafBitmap1.
                let l = unsafe { &*edge.node_ptr().cast::<LeafBitmap1>() };
                return l.bitmap.test(d);
            }

            0x05..=0x0B => {
                let lf = tag - 0x04;
                if level > lf && !decode_matches(edge, key, lf, level) {
                    return false;
                }
                descent_visit!(Leaf);
                let pop = edge.pop0(lf) as usize + 1;
                let base = edge.node_ptr();
                // SAFETY: set leaves are `pop * lf` readable key bytes.
                return (unsafe { leaf::search(base, pop, lf, key) }).is_some();
            }

            0x7F => {
                return true;
            }

            // Single-key immediate fast-paths (Immed1_1 ..= Immed7_1):
            // The lower nibble (count - 1) is 0, so tag & 0x0F == 0.
            // Direct 1-cycle XOR + mask lookup bypasses ImmedType::from_u8 validation.
            0x10 | 0x20 | 0x30 | 0x40 | 0x50 | 0x60 | 0x70 => {
                let kb = (tag >> 4) as usize;
                return ((key ^ edge.word0()) & IMM_MASKS[kb]) == 0;
            }

            _ => {
                let Some(im) = ImmedType::from_u8(tag) else {
                    debug_assert!(false, "invalid edge tag {:#04x}", tag);
                    return false;
                };
                debug_assert_eq!(
                    im.key_bytes(),
                    level,
                    "an immediate's key size is its level"
                );
                let payload = edge.imm_payload();
                return immed_find(im, &payload, key).is_some();
            }
        }
    }
}

#[inline(always)]
unsafe fn walk_map_impl<R: Copy, F: OnFound<R>>(
    edge: &Edge,
    key: Key,
    level: u8,
    miss: R,
    found: F,
) -> R {
    let (mut edge, mut level) = (edge, level);
    loop {
        debug_assert!((1..=8).contains(&level));
        let tag = edge.tag_byte();

        match tag {
            0x00 => return miss,

            0x01 => {
                descent_visit!(Edge);
                // SAFETY: pointer-tagged edge → live BranchL3.
                let b = unsafe { &*edge.node_ptr().cast::<BranchL3>() };
                let bl = b.hdr.level;
                if bl < level && !decode_matches(edge, key, bl, level) {
                    return miss;
                }
                let d = digit(key, bl);
                let num = b.hdr.num as usize;
                let slot = if b.hdr.digits[0] == d {
                    0
                } else if num > 1 && b.hdr.digits[1] == d {
                    1
                } else if num > 2 && b.hdr.digits[2] == d {
                    2
                } else {
                    return miss;
                };
                // SAFETY: `slot < 3` accesses a valid child edge pointer.
                edge = unsafe { &*b.edges.as_ptr().add(slot) };
                level = bl - 1;
            }

            0x02 => {
                descent_visit!(Edge);
                // SAFETY: pointer-tagged edge → live BranchL7.
                let b = unsafe { &*edge.node_ptr().cast::<BranchL7>() };
                let bl = b.hdr.level;
                if bl < level && !decode_matches(edge, key, bl, level) {
                    return miss;
                }
                let d = digit(key, bl);
                let Some(slot) = b.hdr.find(d) else {
                    return miss;
                };
                debug_assert!(slot < b.edges.len());
                // SAFETY: `slot < 7` accesses a valid child edge pointer.
                edge = unsafe { &*b.edges.as_ptr().add(slot) };
                level = bl - 1;
            }

            0x03 => {
                descent_visit!(Edge);
                // SAFETY: pointer-tagged edge → live BranchB.
                let b = unsafe { &*edge.node_ptr().cast::<BranchB>() };
                let bl = b.level;
                if bl < level && !decode_matches(edge, key, bl, level) {
                    return miss;
                }
                let d = digit(key, bl);
                let Some((sub, slot)) = b.bitmap.test_and_subexpanse_rank_with_sub(d) else {
                    return miss;
                };
                descent_visit!(BranchBSubarray);
                // SAFETY: `sub < 8` accesses a valid subarray pointer.
                let sub_ptr = unsafe { *b.subarrays.as_ptr().add(sub) };
                // SAFETY: slot is the verified rank inside the live subexpanse subarray.
                edge = unsafe { &*sub_ptr.add(slot) };
                level = bl - 1;
            }

            0x04 => {
                descent_visit!(Edge);
                let mut b_ptr = edge.node_ptr().cast::<BranchU>();
                loop {
                    let d = digit(key, level);
                    // SAFETY: pointer-tagged edge → live BranchU with 256 edges.
                    let next_edge = unsafe { &*(*b_ptr).edges.as_ptr().add(d as usize) };
                    level -= 1;
                    let next_tag = next_edge.tag_byte();
                    if next_tag == 0x04 {
                        descent_visit!(Edge);
                        b_ptr = next_edge.node_ptr().cast::<BranchU>();
                    } else {
                        edge = next_edge;
                        break;
                    }
                }
            }

            0x0C => {
                if level > 1 && !decode_matches(edge, key, 1, level) {
                    return miss;
                }
                descent_visit!(Leaf);
                let d = (key & 0xFF) as u8;
                // SAFETY: pointer-tagged edge → live LeafBitmapL.
                let l = unsafe { &*edge.node_ptr().cast::<LeafBitmapL>() };
                let Some((sub, slot)) = l.bitmap.test_and_subexpanse_rank_with_sub(d) else {
                    return miss;
                };
                descent_visit!(Leaf);
                // SAFETY: `sub < 8` accesses a valid values subarray pointer.
                let vals = unsafe { *l.values.as_ptr().add(sub) };
                // SAFETY: the bit is set, so the value subarray is non-null and holds at least `slot + 1` values.
                return found.found(unsafe { *vals.add(slot) }, LeafPos::NONE);
            }

            0x05..=0x0B => {
                let lf = tag - 0x04;
                if level > lf && !decode_matches(edge, key, lf, level) {
                    return miss;
                }
                descent_visit!(Leaf);
                let pop = edge.pop0(lf) as usize + 1;
                let base = edge.node_ptr();
                // SAFETY: map leaves are one live allocation of `pop` values followed by the packed keys.
                let keys = unsafe { base.add(leaf::map_keys_offset(pop)) };
                // SAFETY: keys spans pop * lf readable bytes.
                let Some(slot) = (unsafe { leaf::search(keys, pop, lf, key) }) else {
                    return miss;
                };
                let vals = base.cast::<u64>();
                // SAFETY: slot < pop values live at the base.
                let v = unsafe { *vals.add(slot) };
                return found.found(
                    v,
                    LeafPos {
                        keys: keys.cast_const(),
                        vals: vals.cast_const(),
                        slot,
                        pop,
                        kb: lf,
                    },
                );
            }

            0x7F => {
                unreachable!("full-expanse edges are set-flavor only");
            }

            0x10 | 0x20 | 0x30 | 0x40 | 0x50 | 0x60 | 0x70 => {
                let kb = (tag >> 4) as usize;
                return if ((key ^ edge.aux_word()) & IMM_MASKS[kb]) == 0 {
                    found.found(edge.word0(), LeafPos::NONE)
                } else {
                    miss
                };
            }

            _ => {
                let Some(im) = ImmedType::from_u8(tag) else {
                    debug_assert!(false, "invalid edge tag {:#04x}", tag);
                    return miss;
                };
                debug_assert_eq!(
                    im.key_bytes(),
                    level,
                    "an immediate's key size is its level"
                );
                let kb_usize = im.key_bytes() as usize;
                let n = im.key_count() as usize;
                debug_assert!(kb_usize * n <= 7, "map immediates keep keys in aux");
                let Some(slot) = immed_find(im, edge.aux_bytes(), key) else {
                    return miss;
                };
                descent_visit!(Leaf);
                let vals = edge.node_ptr().cast::<u64>().cast_const();
                // SAFETY: multi-key map immediates store a pointer to a live array of `key_count` values in word 0.
                let v = unsafe { *vals.add(slot) };
                return found.found(
                    v,
                    LeafPos {
                        keys: edge.aux_bytes().as_ptr(),
                        vals,
                        slot,
                        pop: n,
                        kb: im.key_bytes(),
                    },
                );
            }
        }
    }
}

/// Tests membership of `key` in a set-flavor subtree (`ExpanseSet`;
/// compat: Judy1) rooted at `edge`, which covers `level` undecoded key
/// bytes.
///
/// # Safety
///
/// The tree reachable from `edge` must satisfy the structural invariants
/// described on the module: every pointer-tagged edge references a live,
/// well-formed node of its tagged type.
#[inline(always)]
#[must_use]
pub unsafe fn test_set(edge: &Edge, key: Key, level: u8) -> bool {
    #[cfg(all(target_arch = "x86_64", not(target_feature = "popcnt")))]
    // SAFETY: contracts forwarded; `available()` gates the popcnt clone.
    unsafe {
        // BOTH arms are outlined tail calls with identical signatures, so
        // the dispatcher owns no frame. The asymmetric form (portable
        // body inlined here, clone called) was checked in the emitted
        // asm and pushes seven registers BEFORE the dispatch test — the
        // popcnt path paid the portable path's prologue.
        if crate::bits::popcnt_rt::available() {
            test_set_popcnt(edge, key, level)
        } else {
            test_set_swar(edge, key, level)
        }
    }
    #[cfg(not(all(target_arch = "x86_64", not(target_feature = "popcnt"))))]
    {
        // No dispatch on this target: the walk fuses directly.
        // SAFETY: forwarded caller contract.
        unsafe { walk_set_impl(edge, key, level) }
    }
}

/// The portable half of [`test_set`]'s dispatch pair. `inline(never)`
/// keeps it out of the dispatcher, preserving the frameless
/// load+test+jmp shape there.
///
/// # Safety
///
/// Same contract as [`test_set`].
#[cfg(all(target_arch = "x86_64", not(target_feature = "popcnt")))]
#[inline(never)]
pub(crate) unsafe fn test_set_swar(edge: &Edge, key: Key, level: u8) -> bool {
    // SAFETY: forwarded caller contract.
    unsafe { walk_set_impl(edge, key, level) }
}

/// [`test_set`] compiled with `popcnt`, result-shaping included — see
/// `walk_set_impl` for why the boundary sits at the public signature.
///
/// # Safety
///
/// Same contract as [`test_set`]; the CPU must support `popcnt`.
#[cfg(all(target_arch = "x86_64", not(target_feature = "popcnt")))]
#[target_feature(enable = "popcnt")]
pub(crate) unsafe fn test_set_popcnt(edge: &Edge, key: Key, level: u8) -> bool {
    // SAFETY: contract forwarded; the `inline(always)` body adopts the
    // feature, bitmap ranks included.
    unsafe { walk_set_impl(edge, key, level) }
}

/// Tests membership and returns `c_int` (1 or 0) for direct compat tail-calls.
///
/// # Safety
///
/// Same contract as [`test_set`].
#[inline(always)]
#[must_use]
pub unsafe fn test_set_c_int(edge: &Edge, key: Key, level: u8) -> core::ffi::c_int {
    #[cfg(all(target_arch = "x86_64", not(target_feature = "popcnt")))]
    // SAFETY: contracts forwarded; `available()` gates the popcnt clone.
    unsafe {
        if crate::bits::popcnt_rt::available() {
            test_set_popcnt_c_int(edge, key, level)
        } else {
            test_set_swar_c_int(edge, key, level)
        }
    }
    #[cfg(not(all(target_arch = "x86_64", not(target_feature = "popcnt"))))]
    {
        // SAFETY: forwarded caller contract.
        unsafe { walk_set_impl(edge, key, level) as core::ffi::c_int }
    }
}

#[cfg(all(target_arch = "x86_64", not(target_feature = "popcnt")))]
#[inline(never)]
unsafe fn test_set_swar_c_int(edge: &Edge, key: Key, level: u8) -> core::ffi::c_int {
    // SAFETY: forwarded caller contract.
    unsafe { walk_set_impl(edge, key, level) as core::ffi::c_int }
}

#[cfg(all(target_arch = "x86_64", not(target_feature = "popcnt")))]
#[target_feature(enable = "popcnt")]
unsafe fn test_set_popcnt_c_int(edge: &Edge, key: Key, level: u8) -> core::ffi::c_int {
    // SAFETY: contract forwarded.
    unsafe { walk_set_impl(edge, key, level) as core::ffi::c_int }
}

/// Retrieves the value of `key` from a map-flavor subtree (`ExpanseMap`;
/// compat: JudyL) rooted at `edge`, which covers `level` undecoded key
/// bytes.
///
/// # Safety
///
/// Same contract as [`test_set`].
#[inline(always)]
#[must_use]
pub unsafe fn get_map(edge: &Edge, key: Key, level: u8) -> Option<u64> {
    #[cfg(all(target_arch = "x86_64", not(target_feature = "popcnt")))]
    // SAFETY: contracts forwarded — see `test_set` for the shape.
    unsafe {
        if crate::bits::popcnt_rt::available() {
            get_map_popcnt(edge, key, level)
        } else {
            get_map_swar(edge, key, level)
        }
    }
    #[cfg(not(all(target_arch = "x86_64", not(target_feature = "popcnt"))))]
    {
        // SAFETY: forwarded caller contract.
        unsafe { walk_map_impl(edge, key, level, None, ValueOnly) }
    }
}

/// The portable half of [`get_map`]'s dispatch pair — see
/// [`test_set_swar`].
///
/// # Safety
///
/// Same contract as [`get_map`].
#[cfg(all(target_arch = "x86_64", not(target_feature = "popcnt")))]
#[inline(never)]
unsafe fn get_map_swar(edge: &Edge, key: Key, level: u8) -> Option<u64> {
    // SAFETY: forwarded caller contract.
    unsafe { walk_map_impl(edge, key, level, None, ValueOnly) }
}

/// [`get_map`] compiled with `popcnt` — see [`test_set_popcnt`].
///
/// # Safety
///
/// Same contract as [`get_map`]; the CPU must support `popcnt`.
#[cfg(all(target_arch = "x86_64", not(target_feature = "popcnt")))]
#[target_feature(enable = "popcnt")]
unsafe fn get_map_popcnt(edge: &Edge, key: Key, level: u8) -> Option<u64> {
    // SAFETY: contract forwarded.
    unsafe { walk_map_impl(edge, key, level, None, ValueOnly) }
}

/// [`get_map`] that also hands the found key's [`LeafPos`] to `found`,
/// whose result it returns; `miss` when `key` is absent. Nothing is read for
/// the position unless `found` uses it, so a caller that only needs the
/// neighbour on some hits pays for it on those alone. The result is a plain
/// `R` rather than an `Option`, so a two-word `R` comes back in registers.
///
/// # Safety
///
/// Same contract as [`get_map`].
#[inline(always)]
pub(crate) unsafe fn get_map_near<R: Copy, F: OnFound<R>>(
    edge: &Edge,
    key: Key,
    level: u8,
    miss: R,
    found: F,
) -> R {
    #[cfg(all(target_arch = "x86_64", not(target_feature = "popcnt")))]
    // SAFETY: contracts forwarded — see `test_set` for the shape.
    unsafe {
        if crate::bits::popcnt_rt::available() {
            get_map_near_popcnt(edge, key, level, miss, found)
        } else {
            get_map_near_swar(edge, key, level, miss, found)
        }
    }
    #[cfg(not(all(target_arch = "x86_64", not(target_feature = "popcnt"))))]
    {
        // SAFETY: forwarded caller contract.
        unsafe { walk_map_impl(edge, key, level, miss, found) }
    }
}

/// The portable half of [`get_map_near`]'s dispatch pair.
///
/// # Safety
///
/// Same contract as [`get_map`].
#[cfg(all(target_arch = "x86_64", not(target_feature = "popcnt")))]
#[inline(never)]
unsafe fn get_map_near_swar<R: Copy, F: OnFound<R>>(
    edge: &Edge,
    key: Key,
    level: u8,
    miss: R,
    found: F,
) -> R {
    // SAFETY: forwarded caller contract.
    unsafe { walk_map_impl(edge, key, level, miss, found) }
}

/// [`get_map_near`] compiled with `popcnt`.
///
/// # Safety
///
/// Same contract as [`get_map`]; the CPU must support `popcnt`.
#[cfg(all(target_arch = "x86_64", not(target_feature = "popcnt")))]
#[target_feature(enable = "popcnt")]
unsafe fn get_map_near_popcnt<R: Copy, F: OnFound<R>>(
    edge: &Edge,
    key: Key,
    level: u8,
    miss: R,
    found: F,
) -> R {
    // SAFETY: contract forwarded.
    unsafe { walk_map_impl(edge, key, level, miss, found) }
}

// ---------------------------------------------------------------------------
// Batched descent (#430): overlapping dependent misses ACROSS independent lookups.
//
// A single descent is a dependent load chain — level n+1's address is not
// known until level n's load returns — so nothing inside one lookup can hide
// its own misses. That is exactly what `docs/HARDWARE.md` §1.5 records for
// software prefetch, and the finding stands. It does not extend to N
// *independent* lookups: their chains have no dependency between them, so
// advancing several of them one level at a time lets their misses be
// outstanding together.
//
// Two properties of the driver below are the whole mechanism:
//
//  * **Lanes are stepped round-robin, one level per visit.** Between issuing
//    lane i's node load and consuming its result, the driver runs W-1 other
//    lanes, so up to W miss chains are in flight instead of one.
//  * **A retired lane is refilled from the key stream, not left idle.** The
//    earlier chunked form (#294) ran fixed groups of 8 to completion, so a
//    group's parallelism decayed from 8 toward 1 as its shallow lanes
//    finished and the group could not advance until its deepest lane
//    terminated. Refilling holds the width until the input is exhausted; only
//    the final drain runs narrow. `map::tests::batch_lane_occupancy_profile`
//    measures the difference in lanes-in-flight on a real trie.
//
// The prefetch hint here is a different case from §1.5's: the distance is
// W-1 lane visits of real work, which *is* predetermined, so the Intel
// Optimization Manual §6.2 precondition that ruled out the in-descent hint is
// satisfied. Whether it earns its µop is a wall-clock question — see
// `docs/BENCHMARKING.md`.
//
// **This path is separate from `walk_set_impl` / `walk_map_impl` by
// construction.** AGENTS.md §6 makes any regression on the single-key arms a
// blocker, and two attempts to add structure to the shared dispatch site
// (#433, #441) regressed every arm that decodes a tag, inserts and churn
// included. Nothing here is reachable from the scalar walk, so nothing here
// can spend that budget. See `docs/ALGORITHMS.md`.

/// Default interleave width for the batched entries.
///
/// **Measured: the batched descent does not win where it was designed to.**
/// The sweep in `benches/batch_lookup.rs` ran on the reference host and
/// every width loses to the scalar descent on the cold-DRAM arm — the
/// closest is `W = 2` at 1.015x, BCa 95% CI [1.014, 1.016], which still
/// excludes parity. Interleaving pays when there are several serialised
/// DRAM misses to overlap; this descent has roughly one, because the
/// ladder resolves the upper levels out of cache.
///
/// **The cost is branch misprediction, not memory.** The sweep is
/// non-monotonic with a ~40% discontinuity between `W = 2` and `W = 3`.
/// Hardware counters on the reference host, pinned to one P-core, locate
/// it exactly:
///
/// | counter | `W = 2` | `W = 3` |
/// |---|---|---|
/// | cycles | 1.989e9 | 2.733e9 (+37.4%) |
/// | instructions | 3.149e9 | 3.232e9 (+2.7%) |
/// | L1-dcache-loads | 7.022e8 | 7.024e8 (+0.04%) |
/// | L1-dcache-load-misses | 2.868e7 | 3.181e7 (+10.9%) |
/// | branch-misses | 2.403e7 | **4.998e7 (+108%)** |
///
/// Mispredictions double while instructions and L1 traffic stay flat.
/// The 744M extra cycles over 26M extra mispredicts is ~28.6 cycles
/// each — a pipeline flush, plus a little L2 from the L1 delta.
///
/// The source is this driver's own retirement branch: `step` returns
/// `None` to continue or `Some` to retire, at a depth that varies per
/// key. Two interleaved streams stay inside the predictor's reach;
/// three do not. So the interleaving that was meant to overlap memory
/// stalls instead introduces control-flow the front end cannot follow,
/// and it costs more than the stalls it hides.
///
/// Three other explanations were tested and refuted: codegen (emitted
/// `get_batch_width::<W>` grows smoothly on both x86-64 — 793, 768, 792,
/// 800, 834 instructions for W = 1, 2, 3, 4, 8 — and AArch64, with a
/// frame growing a uniform 32 bytes per lane); chunk alignment (`CHUNK`
/// is 1024, so the drain runs once per chunk at any width); and the
/// benchmark's miss distribution (the cliff survives replacing the
/// fixed-XOR misses with rejection sampling, 0.987 then 1.411).
///
/// Making this path win is a redesign — branchless retirement, or
/// fixed-depth stepping that retires lanes predictably — not a width
/// choice. `8` is retained as the historical default rather than tuned
/// to `2`, since no width wins on cold DRAM and the ordering reflects
/// predictor behaviour rather than the mechanism this was built for.
///
/// Per-width intervals: `results/baseline_batch_lookup.json`.
/// *(measured: reference host, commit `65fe26b0`, run 33153486450.)*
pub const BATCH_WIDTH: usize = 8;

/// Group width of the no-hint level-synchronous batched descent
/// ([`ExpanseMap::get_batch_lockstep`](crate::map::ExpanseMap::get_batch_lockstep),
/// [`ExpanseSet::contains_batch_lockstep`](crate::set::ExpanseSet::contains_batch_lockstep)).
pub const LOCKSTEP_GROUP: usize = 64;

/// Minimum batch slice length at which [`get_map_batch`] / [`test_set_batch`]
/// (and [`ExpanseMap::get_batch`](crate::map::ExpanseMap::get_batch) /
/// [`ExpanseSet::contains_batch`](crate::set::ExpanseSet::contains_batch))
/// switch from the round-robin [`BATCH_WIDTH`] driver to the level-synchronous
/// [`LOCKSTEP_GROUP`] driver.
///
/// Chosen as `2 * BATCH_WIDTH` (`16`), informed by `#1929` and tested directly
/// by `switch_calls_16`: for `keys.len() <= BATCH_WIDTH` the round-robin driver
/// performs zero mid-walk refills and stays depth-coherent inside a 256 B stack
/// frame, whereas `[14, 18]` keys is the cold-DRAM active-lane band reaching
/// `12..16` L1D fill buffers without software prefetches and `2 * BATCH_WIDTH`
/// is where full-wave round-robin refills desynchronize depths
/// (`scripts/batch_lockstep_dispatch_bounds.py`).
pub const LOCKSTEP_MIN_KEYS: usize = 2 * BATCH_WIDTH;

/// One in-flight descent: the edge reached so far, the key being descended,
/// and the number of undecoded low key bytes that edge covers.
///
/// Deliberately narrow — the driver keeps `W` of these live, and the
/// per-lane result lives in the caller's output slice rather than here.
#[derive(Clone, Copy)]
struct Lane {
    edge: *const Edge,
    key: Key,
    level: u8,
}

/// Issues a T0 read hint for `ptr`. A hint is architecturally a no-op that
/// may be dropped by the implementation, so this is never load-bearing for
/// correctness.
#[inline(always)]
fn prefetch_read(ptr: *const u8) {
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    // SAFETY: _mm_prefetch is a non-faulting hint instruction; it reads
    // nothing observable and tolerates an unmapped address.
    unsafe {
        core::arch::x86_64::_mm_prefetch::<{ core::arch::x86_64::_MM_HINT_T0 }>(ptr.cast::<i8>());
    }
    #[cfg(not(all(target_arch = "x86_64", not(miri))))]
    {
        let _ = ptr;
    }
}

/// True for the tags whose edge addresses a heap node worth a read hint.
/// `0x00` (Null) has no node and `0x7F` (full expanse) has no payload.
#[inline(always)]
fn tag_has_node(tag: u8) -> bool {
    (0x01..=0x0C).contains(&tag)
}

/// Advances `lane` by one branch level of a set-flavor descent.
///
/// Returns `Some(found)` when the descent terminated and `None` when the
/// lane advanced and must be stepped again. One call issues at most one
/// dependent node load, which is what makes round-robin stepping overlap
/// misses across lanes.
///
/// # Safety
///
/// Same contract as [`test_set`]: `lane.edge` must reference a live,
/// well-formed edge of the tree reachable from the caller's root.
#[inline(always)]
unsafe fn step_set<const PF: u8>(lane: &mut Lane, last: &mut *const u8) -> Option<bool> {
    // SAFETY: caller contract — `lane.edge` is a live edge in the trie.
    let edge = unsafe { &*lane.edge };
    let tag = edge.tag_byte();
    let key = lane.key;
    let level = lane.level;

    match tag {
        0x00 => Some(false), // EdgeType::Null

        0x01 => {
            // SAFETY: pointer-tagged edge → live BranchL3.
            let b = unsafe { &*edge.node_ptr().cast::<BranchL3>() };
            let bl = b.hdr.level;
            if bl < level && !decode_matches(edge, key, bl, level) {
                return Some(false);
            }
            let d = digit(key, bl);
            let num = b.hdr.num as usize;
            let slot = if b.hdr.digits[0] == d {
                0
            } else if num > 1 && b.hdr.digits[1] == d {
                1
            } else if num > 2 && b.hdr.digits[2] == d {
                2
            } else {
                return Some(false);
            };
            // SAFETY: `slot < 3` accesses a valid child edge pointer.
            let next = unsafe { &*b.edges.as_ptr().add(slot) };
            advance::<PF, false>(lane, next, bl - 1, last);
            None
        }

        0x02 => {
            // SAFETY: pointer-tagged edge → live BranchL7.
            let b = unsafe { &*edge.node_ptr().cast::<BranchL7>() };
            let bl = b.hdr.level;
            if bl < level && !decode_matches(edge, key, bl, level) {
                return Some(false);
            }
            let d = digit(key, bl);
            let Some(slot) = b.hdr.find(d) else {
                return Some(false);
            };
            debug_assert!(slot < b.edges.len());
            // SAFETY: `slot < 7` accesses a valid child edge pointer.
            let next = unsafe { &*b.edges.as_ptr().add(slot) };
            advance::<PF, false>(lane, next, bl - 1, last);
            None
        }

        0x03 => {
            // SAFETY: pointer-tagged edge → live BranchB.
            let b = unsafe { &*edge.node_ptr().cast::<BranchB>() };
            let bl = b.level;
            if bl < level && !decode_matches(edge, key, bl, level) {
                return Some(false);
            }
            let d = digit(key, bl);
            let Some((sub, slot)) = b.bitmap.test_and_subexpanse_rank_with_sub(d) else {
                return Some(false);
            };
            // SAFETY: `sub < 8` accesses a valid subarray pointer; the bit is
            // set, so the subexpanse subarray is non-null and holds at least
            // `slot + 1` edges.
            let sub_ptr = unsafe { *b.subarrays.as_ptr().add(sub) };
            // SAFETY: slot is the verified rank inside the live subarray.
            let next = unsafe { &*sub_ptr.add(slot) };
            advance::<PF, false>(lane, next, bl - 1, last);
            None
        }

        0x04 => {
            // One BranchU level per visit — the scalar walk chains
            // consecutive `BranchU` levels inside its own loop, which is the
            // right shape there and the wrong one here: each level is a
            // separate dependent load, so yielding after each is what lets
            // the other lanes issue theirs.
            let b_ptr = edge.node_ptr().cast::<BranchU>();
            let d = digit(key, level);
            // SAFETY: pointer-tagged edge → live BranchU with 256 edges.
            let next = unsafe { &*(*b_ptr).edges.as_ptr().add(d as usize) };
            advance::<PF, false>(lane, next, level - 1, last);
            None
        }

        0x0C => {
            if level > 1 && !decode_matches(edge, key, 1, level) {
                return Some(false);
            }
            let d = (key & 0xFF) as u8;
            // SAFETY: pointer-tagged edge → live LeafBitmap1.
            let l = unsafe { &*edge.node_ptr().cast::<LeafBitmap1>() };
            Some(l.bitmap.test(d))
        }

        0x05..=0x0B => {
            let lf = tag - 0x04;
            if level > lf && !decode_matches(edge, key, lf, level) {
                return Some(false);
            }
            let pop = edge.pop0(lf) as usize + 1;
            let base = edge.node_ptr();
            // SAFETY: set leaves are `pop * lf` readable key bytes.
            Some(unsafe { leaf::search(base, pop, lf, key) }.is_some())
        }

        0x7F => Some(true),

        0x10 | 0x20 | 0x30 | 0x40 | 0x50 | 0x60 | 0x70 => {
            let kb = (tag >> 4) as usize;
            Some(((key ^ edge.word0()) & IMM_MASKS[kb]) == 0)
        }

        _ => {
            let Some(im) = ImmedType::from_u8(tag) else {
                debug_assert!(false, "invalid edge tag {:#04x}", tag);
                return Some(false);
            };
            debug_assert_eq!(
                im.key_bytes(),
                level,
                "an immediate's key size is its level"
            );
            let payload = edge.imm_payload();
            Some(immed_find(im, &payload, key).is_some())
        }
    }
}

/// Advances `lane` by one branch level of a map-flavor descent.
///
/// Returns `Some(value)` when the descent terminated (`None` inside the
/// `Some` for a miss) and `None` when the lane advanced.
///
/// # Safety
///
/// Same contract as [`step_set`].
#[inline(always)]
unsafe fn step_map<const PF: u8>(lane: &mut Lane, last: &mut *const u8) -> Option<Option<u64>> {
    // SAFETY: caller contract — `lane.edge` is a live edge in the trie.
    let edge = unsafe { &*lane.edge };
    let tag = edge.tag_byte();
    let key = lane.key;
    let level = lane.level;

    match tag {
        0x00 => Some(None),

        0x01 => {
            // SAFETY: pointer-tagged edge → live BranchL3.
            let b = unsafe { &*edge.node_ptr().cast::<BranchL3>() };
            let bl = b.hdr.level;
            if bl < level && !decode_matches(edge, key, bl, level) {
                return Some(None);
            }
            let d = digit(key, bl);
            let num = b.hdr.num as usize;
            let slot = if b.hdr.digits[0] == d {
                0
            } else if num > 1 && b.hdr.digits[1] == d {
                1
            } else if num > 2 && b.hdr.digits[2] == d {
                2
            } else {
                return Some(None);
            };
            // SAFETY: `slot < 3` accesses a valid child edge pointer.
            let next = unsafe { &*b.edges.as_ptr().add(slot) };
            advance::<PF, true>(lane, next, bl - 1, last);
            None
        }

        0x02 => {
            // SAFETY: pointer-tagged edge → live BranchL7.
            let b = unsafe { &*edge.node_ptr().cast::<BranchL7>() };
            let bl = b.hdr.level;
            if bl < level && !decode_matches(edge, key, bl, level) {
                return Some(None);
            }
            let d = digit(key, bl);
            let Some(slot) = b.hdr.find(d) else {
                return Some(None);
            };
            debug_assert!(slot < b.edges.len());
            // SAFETY: `slot < 7` accesses a valid child edge pointer.
            let next = unsafe { &*b.edges.as_ptr().add(slot) };
            advance::<PF, true>(lane, next, bl - 1, last);
            None
        }

        0x03 => {
            // SAFETY: pointer-tagged edge → live BranchB.
            let b = unsafe { &*edge.node_ptr().cast::<BranchB>() };
            let bl = b.level;
            if bl < level && !decode_matches(edge, key, bl, level) {
                return Some(None);
            }
            let d = digit(key, bl);
            let Some((sub, slot)) = b.bitmap.test_and_subexpanse_rank_with_sub(d) else {
                return Some(None);
            };
            // SAFETY: `sub < 8` accesses a valid subarray pointer.
            let sub_ptr = unsafe { *b.subarrays.as_ptr().add(sub) };
            // SAFETY: slot is the verified rank inside the live subarray.
            let next = unsafe { &*sub_ptr.add(slot) };
            advance::<PF, true>(lane, next, bl - 1, last);
            None
        }

        0x04 => {
            let b_ptr = edge.node_ptr().cast::<BranchU>();
            let d = digit(key, level);
            // SAFETY: pointer-tagged edge → live BranchU with 256 edges.
            let next = unsafe { &*(*b_ptr).edges.as_ptr().add(d as usize) };
            advance::<PF, true>(lane, next, level - 1, last);
            None
        }

        0x0C => {
            if level > 1 && !decode_matches(edge, key, 1, level) {
                return Some(None);
            }
            let d = (key & 0xFF) as u8;
            // SAFETY: pointer-tagged edge → live LeafBitmapL.
            let l = unsafe { &*edge.node_ptr().cast::<LeafBitmapL>() };
            let Some((sub, slot)) = l.bitmap.test_and_subexpanse_rank_with_sub(d) else {
                return Some(None);
            };
            // SAFETY: `sub < 8` accesses a valid values subarray pointer.
            let vals = unsafe { *l.values.as_ptr().add(sub) };
            // SAFETY: the bit is set, so the value subarray is non-null and
            // holds at least `slot + 1` values.
            Some(Some(unsafe { *vals.add(slot) }))
        }

        0x05..=0x0B => {
            let lf = tag - 0x04;
            if level > lf && !decode_matches(edge, key, lf, level) {
                return Some(None);
            }
            let pop = edge.pop0(lf) as usize + 1;
            let base = edge.node_ptr();
            // SAFETY: map leaves are one live allocation of `pop` values
            // followed by the packed keys.
            let keys = unsafe { base.add(leaf::map_keys_offset(pop)) };
            // SAFETY: keys spans `pop * lf` readable bytes.
            let Some(slot) = (unsafe { leaf::search(keys, pop, lf, key) }) else {
                return Some(None);
            };
            // SAFETY: `slot < pop` values live at the base.
            Some(Some(unsafe { *base.cast::<u64>().add(slot) }))
        }

        0x7F => unreachable!("full-expanse edges are set-flavor only"),

        0x10 | 0x20 | 0x30 | 0x40 | 0x50 | 0x60 | 0x70 => {
            let kb = (tag >> 4) as usize;
            if ((key ^ edge.aux_word()) & IMM_MASKS[kb]) == 0 {
                Some(Some(edge.word0()))
            } else {
                Some(None)
            }
        }

        _ => {
            let Some(im) = ImmedType::from_u8(tag) else {
                debug_assert!(false, "invalid edge tag {:#04x}", tag);
                return Some(None);
            };
            debug_assert_eq!(
                im.key_bytes(),
                level,
                "an immediate's key size is its level"
            );
            debug_assert!(
                im.key_bytes() as usize * im.key_count() as usize <= 7,
                "map immediates keep keys in aux"
            );
            let Some(slot) = immed_find(im, edge.aux_bytes(), key) else {
                return Some(None);
            };
            let vals = edge.node_ptr().cast::<u64>();
            // SAFETY: multi-key map immediates store a pointer to a live
            // array of `key_count` values in word 0.
            Some(Some(unsafe { *vals.add(slot) }))
        }
    }
}

/// Read-hint mode of a batched descent: no hint.
#[doc(hidden)]
pub const PF_NONE: u8 = 0;
/// Read-hint mode: one hint on the child node's first line, x86-64 only —
/// the mode the round-robin driver has used since #294.
#[doc(hidden)]
pub const PF_NODE: u8 = 1;
/// Read-hint mode: hints on the lines the next step will read
/// (`hint_next_lines`), on x86-64 and AArch64.
#[doc(hidden)]
pub const PF_LINE: u8 = 2;
/// [`PF_LINE`], skipped when the child node is the previous hint's node —
/// the sorted batch, whose consecutive lanes step into the same node.
#[doc(hidden)]
pub const PF_LINE_DEDUP: u8 = 3;
/// Lockstep driver only: per group, [`PF_NONE`] when the group's first and
/// last keys share every byte above the low two (a sorted or clustered
/// group, whose lanes walk the same resident nodes), else [`PF_LINE`].
#[doc(hidden)]
pub const PF_ADAPTIVE: u8 = 4;
/// Lockstep driver only: as [`PF_ADAPTIVE`], but a group under one level-2
/// subtree runs the single-key walk instead of the lockstep sweep.
#[doc(hidden)]
pub const PF_ADAPTIVE_SCALAR: u8 = 5;
/// Lockstep driver only: a group under one level-2 subtree runs the
/// single-key walk, as under [`PF_ADAPTIVE_SCALAR`]; every other group runs
/// the lockstep sweep with no hints, as under [`PF_NONE`].
#[doc(hidden)]
pub const PF_SCALAR_NOHINT: u8 = 6;

/// Issues a read hint for `ptr` on x86-64 and AArch64. Like
/// [`prefetch_read`], a hint is architecturally a no-op that may be dropped,
/// so this is never load-bearing for correctness.
#[inline(always)]
fn prefetch_line(ptr: *const u8) {
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    // SAFETY: _mm_prefetch is a non-faulting hint instruction; it reads
    // nothing observable and tolerates an unmapped address.
    unsafe {
        core::arch::x86_64::_mm_prefetch::<{ core::arch::x86_64::_MM_HINT_T0 }>(ptr.cast::<i8>());
    }
    #[cfg(all(target_arch = "aarch64", not(miri)))]
    // SAFETY: PRFM is a hint: it never faults, writes nothing, and changes no
    // architectural state other than cache contents.
    unsafe {
        core::arch::asm!(
            "prfm pldl1keep, [{0}]",
            in(reg) ptr,
            options(nostack, preserves_flags, readonly)
        );
    }
    #[cfg(not(any(
        all(target_arch = "x86_64", not(miri)),
        all(target_arch = "aarch64", not(miri))
    )))]
    {
        let _ = ptr;
    }
}

/// Hints the cache lines the next step of a lane standing on `next` (at
/// `level`, descending `key`) will read.
///
/// [`PF_NODE`] hints the child node's first line, which is the wrong line
/// for the two node forms a uniform-random descent crosses most: a
/// `BranchU` step reads only `edges[digit]`, and `edges` starts at offset 64
/// (`node.rs` asserts it), so the header line it hints is never read by a
/// lookup; and a `BranchB` step reads `level`, at offset 116 on the second
/// line, before anything else. A map leaf's keys start at
/// `map_keys_offset(pop)`, past its values. This hints those lines instead,
/// computed from the edge and the key alone, with no load of the child.
#[inline(always)]
fn hint_next_lines<const MAP: bool>(next: &Edge, key: Key, level: u8) {
    let tag = next.tag_byte();
    let p = next.node_ptr().cast_const();
    match tag {
        // `edges` starts at the second line; the step reads one edge.
        0x04 => prefetch_line(p.wrapping_add(64 + 16 * digit(key, level) as usize)),
        // BranchL7 spans two lines; BranchB reads `level` (offset 116) first,
        // and its bitmap and `subarrays` straddle both.
        0x02 | 0x03 => {
            prefetch_line(p);
            prefetch_line(p.wrapping_add(64));
        }
        0x01 => prefetch_line(p),
        0x0C => {
            prefetch_line(p);
            if MAP {
                // LeafBitmapL: `values[sub]` spans offsets 32..96.
                prefetch_line(p.wrapping_add(64));
            }
        }
        0x05..=0x0B => {
            let lf = tag - 0x04;
            let pop = next.pop0(lf) as usize + 1;
            let keys = if MAP {
                p.wrapping_add(leaf::map_keys_offset(pop))
            } else {
                p
            };
            let span = pop * lf as usize;
            // The search's probes land across the key span; cover up to four
            // lines of it.
            prefetch_line(keys);
            if span > 64 {
                prefetch_line(keys.wrapping_add(64));
            }
            if span > 128 {
                prefetch_line(keys.wrapping_add(128));
            }
            if span > 192 {
                prefetch_line(keys.wrapping_add(192));
            }
            if MAP {
                prefetch_line(p);
            }
        }
        _ => {}
    }
}

/// Points `lane` at `next` and issues the read hint `PF` selects.
///
/// Under the round-robin driver the hint is issued now and consumed W-1 lane
/// visits later, which is the predetermined distance `docs/HARDWARE.md`
/// §1.5's in-descent case could not supply. `last` carries the previous
/// hinted node for [`PF_LINE_DEDUP`] and is untouched by the other modes.
#[inline(always)]
fn advance<const PF: u8, const MAP: bool>(
    lane: &mut Lane,
    next: &Edge,
    level: u8,
    last: &mut *const u8,
) {
    match PF {
        PF_NODE => {
            if tag_has_node(next.tag_byte()) {
                prefetch_read(next.node_ptr());
            }
        }
        PF_LINE => hint_next_lines::<MAP>(next, lane.key, level),
        PF_LINE_DEDUP => {
            // Same node as the previous hint: its lines are already
            // requested (or resident). Comparing the node, not the hinted
            // line, also skips a BranchU whose edge line differs; on a
            // uniform-random batch two consecutive lanes share a lower
            // BranchU rarely, on a sorted one they share it on purpose.
            let node = next.node_ptr().cast_const();
            if node != *last {
                *last = node;
                hint_next_lines::<MAP>(next, lane.key, level);
            }
        }
        _ => {}
    }
    lane.edge = next as *const Edge;
    lane.level = level;
}

/// Round-robin driver shared by both flavors.
///
/// `step` advances one lane by one level, returning `Some(result)` on
/// termination. The driver keeps `W` lanes occupied from `keys` until the
/// stream is exhausted, writing each lane's result to its own output slot,
/// then drains.
macro_rules! batch_driver {
    ($w:ident, $root:ident, $keys:ident, $out:ident, $level:ident, $step:ident) => {{
        let n = $keys.len();
        debug_assert_eq!(n, $out.len());
        const { assert!($w > 0, "an interleave width of 0 makes no progress") };
        if n == 0 {
            return;
        }

        let root_ptr = $root as *const Edge;
        let mut lanes = [Lane {
            edge: root_ptr,
            key: 0,
            level: $level,
        }; $w];
        // Output slot each occupied lane is serving.
        let mut slots = [0usize; $w];

        // `PF_NODE` never reads or writes it.
        let mut unused_last: *const u8 = core::ptr::null();
        let mut live = 0usize;
        let mut next = 0usize;
        while live < $w && next < n {
            lanes[live].key = $keys[next];
            slots[live] = next;
            live += 1;
            next += 1;
        }

        while live > 0 {
            let mut i = 0;
            while i < live {
                // SAFETY: forwarded caller contract — every lane holds a live
                // edge reachable from `root`.
                match unsafe { $step::<PF_NODE>(&mut lanes[i], &mut unused_last) } {
                    None => i += 1,
                    Some(result) => {
                        $out[slots[i]] = result;
                        if next < n {
                            // Refill in place: the width, and so the number of
                            // miss chains in flight, is held constant.
                            lanes[i] = Lane {
                                edge: root_ptr,
                                key: $keys[next],
                                level: $level,
                            };
                            slots[i] = next;
                            next += 1;
                            i += 1;
                        } else {
                            // Drain: compact the last live lane into this slot
                            // and re-step this index.
                            live -= 1;
                            lanes[i] = lanes[live];
                            slots[i] = slots[live];
                        }
                    }
                }
            }
        }
    }};
}

/// Level-synchronous ("lockstep") driver shared by both flavors.
///
/// The round-robin driver above refills a retired lane at once, so after the
/// first retirements its lanes stand at different depths: consecutive
/// `step` calls decode different tags, and whether a call retires its lane
/// depends on which lane it is. On the reference host that driver's branch
/// misses doubled from `W = 2` to `W = 3` with instructions and L1 traffic
/// flat (`docs/BENCHMARKING.md`, "Measured: the batched descent").
///
/// This driver takes the batch `G` keys at a time and advances the whole
/// group one level per sweep, so at sweep `k` every live lane is `k` levels
/// down: the tag sequence the dispatch sees within a sweep is the trie's
/// shape at that depth, the same for most lanes. A lane that terminates is
/// not refilled; its result is stored unconditionally (an unfinished lane's
/// placeholder is overwritten by its final store) and the live list is
/// compacted by index arithmetic, so retirement adds no branch of its own.
/// The cost is that the group drains to its deepest lane before the next
/// group starts — the chunked form #294 replaced, without its branches.
macro_rules! lockstep_driver {
    ($g:ident, $pf:ident, $root:ident, $keys:ident, $out:ident, $level:ident, $step:ident, $scalar:ident, $placeholder:expr) => {{
        let n = $keys.len();
        debug_assert_eq!(n, $out.len());
        const { assert!($g > 0, "a group of 0 makes no progress") };
        let root_ptr = $root as *const Edge;
        let mut last: *const u8 = core::ptr::null();
        let mut lanes = [Lane {
            edge: root_ptr,
            key: 0,
            level: $level,
        }; $g];
        let mut live_idx = [0usize; $g];
        let mut base = 0usize;
        while base < n {
            let m = if n - base < $g { n - base } else { $g };
            let keys_g = &$keys[base..base + m];
            let out_g = &mut $out[base..base + m];
            if ($pf == PF_ADAPTIVE_SCALAR || $pf == PF_SCALAR_NOHINT)
                && (keys_g[0] ^ keys_g[m - 1]) >> 16 == 0
            {
                // A group under one level-2 subtree (see `PF_ADAPTIVE`): its
                // descents share every node above the leaf, so there is no
                // miss chain to overlap and the lockstep bookkeeping is pure
                // cost. Run the single-key walk over it instead — the walk
                // itself, unchanged and not modified here.
                let mut i = 0;
                while i < m {
                    // SAFETY: forwarded caller contract.
                    out_g[i] = unsafe { $scalar($root, keys_g[i], $level) };
                    i += 1;
                }
                base += m;
                continue;
            }
            let mut i = 0;
            while i < m {
                lanes[i] = Lane {
                    edge: root_ptr,
                    key: keys_g[i],
                    level: $level,
                };
                live_idx[i] = i;
                i += 1;
            }
            if $pf == PF_ADAPTIVE_SCALAR {
                lockstep_sweep!(
                    PF_LINE,
                    m,
                    lanes,
                    live_idx,
                    out_g,
                    last,
                    $step,
                    $placeholder
                );
            } else if $pf == PF_SCALAR_NOHINT {
                // The groups the single-key walk did not take: no hints, the
                // `PF_NONE` sweep itself.
                lockstep_sweep!(
                    PF_NONE,
                    m,
                    lanes,
                    live_idx,
                    out_g,
                    last,
                    $step,
                    $placeholder
                );
            } else if $pf == PF_ADAPTIVE {
                // A group whose first and last keys agree above the two low
                // bytes sits under one level-2 subtree (for sorted input,
                // every key between them does too): the first lane brings
                // the shared nodes in and every hint after it re-requests a
                // resident line. Hint only groups that spread out. One
                // compare per group, outside the sweep.
                if (keys_g[0] ^ keys_g[m - 1]) >> 16 == 0 {
                    lockstep_sweep!(
                        PF_NONE,
                        m,
                        lanes,
                        live_idx,
                        out_g,
                        last,
                        $step,
                        $placeholder
                    );
                } else {
                    lockstep_sweep!(
                        PF_LINE,
                        m,
                        lanes,
                        live_idx,
                        out_g,
                        last,
                        $step,
                        $placeholder
                    );
                }
            } else {
                lockstep_sweep!($pf, m, lanes, live_idx, out_g, last, $step, $placeholder);
            }
            base += m;
        }
    }};
}

/// The sweep loop of [`lockstep_driver`]: advances the `m` lanes of one
/// group one level per pass until every lane has terminated.
macro_rules! lockstep_sweep {
    ($pf:ident, $m:ident, $lanes:ident, $live_idx:ident, $out_g:ident, $last:ident, $step:ident, $placeholder:expr) => {{
        let mut live = $m;
        while live > 0 {
            let mut kept = 0usize;
            let mut j = 0;
            while j < live {
                // SAFETY: `j < live <= m <= G`, and `live_idx[..live]` holds
                // lane indices below `m`, written by the init loop or by the
                // compaction below (which only copies them).
                let l = unsafe { *$live_idx.get_unchecked(j) };
                // SAFETY: `l < m <= G` (above); the lane holds a live edge
                // reachable from `root` — forwarded caller contract.
                let r = unsafe { $step::<$pf>($lanes.get_unchecked_mut(l), &mut $last) };
                let done = r.is_some();
                // SAFETY: `l < m == out_g.len()`.
                unsafe {
                    *$out_g.get_unchecked_mut(l) = match r {
                        Some(v) => v,
                        None => $placeholder,
                    };
                }
                // SAFETY: `kept <= j < G`.
                unsafe { *$live_idx.get_unchecked_mut(kept) = l };
                kept += usize::from(!done);
                j += 1;
            }
            live = kept;
        }
    }};
}

/// Set-flavor lockstep descent: groups of `G`, read-hint mode `PF`.
///
/// Kept `#[inline(never)]` so length-dispatched callers (`test_set_batch`,
/// `ExpanseSet::contains_batch`) do not merge this driver's 2,048 B (`G = 64`)
/// stack frame with `walk_set_batch::<8>`'s 256 B frame under ThinLTO.
///
/// # Safety
///
/// Same contract as [`test_set`].
#[doc(hidden)]
#[inline(never)]
pub unsafe fn test_set_batch_lockstep<const G: usize, const PF: u8>(
    root: &Edge,
    keys: &[Key],
    out: &mut [bool],
    level: u8,
) {
    lockstep_driver!(G, PF, root, keys, out, level, step_set, test_set, false)
}

/// Map-flavor lockstep descent: groups of `G`, read-hint mode `PF`.
///
/// Kept `#[inline(never)]` for the same frame-isolation reason as
/// [`test_set_batch_lockstep`].
///
/// # Safety
///
/// Same contract as [`get_map`].
#[doc(hidden)]
#[inline(never)]
pub unsafe fn get_map_batch_lockstep<const G: usize, const PF: u8>(
    root: &Edge,
    keys: &[Key],
    out: &mut [Option<u64>],
    level: u8,
) {
    lockstep_driver!(G, PF, root, keys, out, level, step_map, get_map, None)
}

/// Set-flavor batched descent at an explicit interleave width.
///
/// # Safety
///
/// Same contract as [`test_set`].
#[inline(always)]
unsafe fn walk_set_batch<const W: usize>(root: &Edge, keys: &[Key], out: &mut [bool], level: u8) {
    batch_driver!(W, root, keys, out, level, step_set)
}

/// Map-flavor batched descent at an explicit interleave width.
///
/// # Safety
///
/// Same contract as [`get_map`].
#[inline(always)]
unsafe fn walk_map_batch<const W: usize>(
    root: &Edge,
    keys: &[Key],
    out: &mut [Option<u64>],
    level: u8,
) {
    batch_driver!(W, root, keys, out, level, step_map)
}

/// Tests membership for a slice of `keys` in a set-flavor subtree rooted at
/// `edge`.
///
/// Calls shorter than [`LOCKSTEP_MIN_KEYS`] run the round-robin [`BATCH_WIDTH`]
/// descent; calls of [`LOCKSTEP_MIN_KEYS`] or more keys run the no-hint
/// level-synchronous descent at group size [`LOCKSTEP_GROUP`] (unless built
/// with `ablation-roundrobin-batch`, which forces round-robin at all lengths).
///
/// # Safety
///
/// Same contract as [`test_set`].
#[inline]
pub unsafe fn test_set_batch(edge: &Edge, keys: &[Key], out: &mut [bool], level: u8) {
    #[cfg(not(feature = "ablation-roundrobin-batch"))]
    if keys.len() >= LOCKSTEP_MIN_KEYS {
        // SAFETY: forwarded caller contract.
        unsafe {
            test_set_batch_lockstep::<LOCKSTEP_GROUP, PF_SCALAR_NOHINT>(edge, keys, out, level);
        }
        return;
    }
    // SAFETY: forwarded caller contract.
    unsafe { test_set_batch_w::<BATCH_WIDTH>(edge, keys, out, level) }
}

/// [`test_set_batch`] at an explicit interleave width.
///
/// Exposed so `benches/batch_lookup.rs` can sweep `W` against one build;
/// [`BATCH_WIDTH`] is the width the shipping entries use. `W = 1` is the
/// batched driver reduced to one lane, which is the sweep's own control and
/// not the same code as the scalar [`test_set`].
///
/// # Safety
///
/// Same contract as [`test_set`].
#[inline]
pub unsafe fn test_set_batch_w<const W: usize>(
    edge: &Edge,
    keys: &[Key],
    out: &mut [bool],
    level: u8,
) {
    // SAFETY: forwarded caller contract.
    unsafe { walk_set_batch::<W>(edge, keys, out, level) }
}

/// Retrieves values for a slice of `keys` from a map-flavor subtree rooted at
/// `edge`.
///
/// Calls shorter than [`LOCKSTEP_MIN_KEYS`] run the round-robin [`BATCH_WIDTH`]
/// descent; calls of [`LOCKSTEP_MIN_KEYS`] or more keys run the no-hint
/// level-synchronous descent at group size [`LOCKSTEP_GROUP`] (unless built
/// with `ablation-roundrobin-batch`, which forces round-robin at all lengths).
///
/// # Safety
///
/// Same contract as [`get_map`].
#[inline]
pub unsafe fn get_map_batch(edge: &Edge, keys: &[Key], out: &mut [Option<u64>], level: u8) {
    #[cfg(not(feature = "ablation-roundrobin-batch"))]
    if keys.len() >= LOCKSTEP_MIN_KEYS {
        // SAFETY: forwarded caller contract.
        unsafe {
            get_map_batch_lockstep::<LOCKSTEP_GROUP, PF_SCALAR_NOHINT>(edge, keys, out, level);
        }
        return;
    }
    // SAFETY: forwarded caller contract.
    unsafe { get_map_batch_w::<BATCH_WIDTH>(edge, keys, out, level) }
}

/// [`get_map_batch`] at an explicit interleave width — see
/// [`test_set_batch_w`].
///
/// # Safety
///
/// Same contract as [`get_map`].
#[inline]
pub unsafe fn get_map_batch_w<const W: usize>(
    edge: &Edge,
    keys: &[Key],
    out: &mut [Option<u64>],
    level: u8,
) {
    // SAFETY: forwarded caller contract.
    unsafe { walk_map_batch::<W>(edge, keys, out, level) }
}

/// Counts the levels a map-flavor descent of `key` takes before it
/// terminates — the length of the dependent load chain the batched driver
/// interleaves, and so the per-key input to
/// `map::tests::batch_lane_occupancy_profile`, which turns a workload's
/// chain lengths into the number of chains in flight at a given width.
///
/// Test-only: this is an instrument, not a lookup, and it is deliberately
/// absent from the shipping paths.
///
/// # Safety
///
/// Same contract as [`get_map`].
#[cfg(test)]
pub(crate) unsafe fn descent_steps_map(edge: &Edge, key: Key, level: u8) -> u32 {
    let mut lane = Lane {
        edge: edge as *const Edge,
        key,
        level,
    };
    let mut steps = 0;
    let mut last = core::ptr::null();
    // SAFETY: forwarded caller contract; `step_map` maintains it across
    // advances.
    while unsafe { step_map::<PF_NONE>(&mut lane, &mut last) }.is_none() {
        steps += 1;
        assert!(steps < 64, "descent did not terminate");
    }
    steps + 1
}

/// Locates the **writable value slot** of `key` in a map-flavor subtree —
/// the pointer the compat layer's `JudyLIns`/`JudyLGet`/`JudyLFirst`
/// family hands to C callers, valid until the next structural mutation
/// (the classic JudyL slot contract).
///
/// The walk descends through raw pointers (node pointers and stored
/// subarray pointers), never deriving the returned slot from a shared
/// reference, so writes through it are sound.
///
/// # Safety
///
/// Same tree contract as [`get_map`]; `edge` must point at the live root
/// edge of a map-flavor subtree owned by the caller.
pub(crate) unsafe fn locate_slot(
    edge: *mut Edge,
    key: Key,
    level: u8,
) -> Option<core::ptr::NonNull<u64>> {
    #[cfg(all(target_arch = "x86_64", not(target_feature = "popcnt")))]
    // SAFETY: contracts forwarded — see `test_set` for the shape.
    unsafe {
        if crate::bits::popcnt_rt::available() {
            locate_slot_popcnt(edge, key, level)
        } else {
            locate_slot_swar(edge, key, level)
        }
    }
    #[cfg(not(all(target_arch = "x86_64", not(target_feature = "popcnt"))))]
    // SAFETY: contract forwarded.
    unsafe {
        locate_slot_impl(edge, key, level)
    }
}

/// [`locate_slot`] for a caller that wants no frame of its own: once the
/// runtime check has found `popcnt` it goes straight to the walk, and until then
/// (or without it) to [`locate_slot`], which makes the check.
///
/// # Safety
///
/// Same contract as [`locate_slot`].
#[inline(always)]
pub(crate) unsafe fn locate_slot_entry(
    edge: *mut Edge,
    key: Key,
    level: u8,
) -> Option<core::ptr::NonNull<u64>> {
    #[cfg(all(target_arch = "x86_64", not(target_feature = "popcnt")))]
    if crate::bits::popcnt_rt::detected() {
        // SAFETY: contract forwarded; the check found `popcnt`.
        return unsafe { locate_slot_popcnt(edge, key, level) };
    }
    // SAFETY: contract forwarded.
    unsafe { locate_slot(edge, key, level) }
}

/// The portable half of [`locate_slot`]'s dispatch pair — see
/// [`test_set_swar`].
///
/// # Safety
///
/// Same contract as [`locate_slot`].
#[cfg(all(target_arch = "x86_64", not(target_feature = "popcnt")))]
#[inline(never)]
unsafe fn locate_slot_swar(
    edge: *mut Edge,
    key: Key,
    level: u8,
) -> Option<core::ptr::NonNull<u64>> {
    // SAFETY: contract forwarded.
    unsafe { locate_slot_impl(edge, key, level) }
}

/// `locate_slot` compiled with `popcnt` — same dispatch story as
/// [`walk_popcnt`], for the C-ABI walk.
///
/// # Safety
///
/// Same contract as [`locate_slot`]; the CPU must support `popcnt`.
#[cfg(all(target_arch = "x86_64", not(target_feature = "popcnt")))]
#[target_feature(enable = "popcnt")]
unsafe fn locate_slot_popcnt(
    edge: *mut Edge,
    key: Key,
    level: u8,
) -> Option<core::ptr::NonNull<u64>> {
    // SAFETY: contract forwarded; the `inline(always)` body adopts the
    // feature.
    unsafe { locate_slot_impl(edge, key, level) }
}

/// The portable body — see [`locate_slot`].
///
/// # Safety
///
/// Same contract as [`locate_slot`].
#[inline(always)]
unsafe fn locate_slot_impl(
    edge: *mut Edge,
    key: Key,
    level: u8,
) -> Option<core::ptr::NonNull<u64>> {
    let (mut edge, mut level) = (edge, level);
    loop {
        debug_assert!((1..=8).contains(&level));
        // SAFETY: live edge per contract.
        let tag = unsafe { (*edge).tag_byte() };

        match tag {
            0x00 => return None, // Null

            0x01 => {
                // SAFETY: live branch per contract; the child edge pointer
                // derives from the raw node pointer.
                unsafe {
                    let b = (*edge).node_ptr().cast::<BranchL3>();
                    let bl = (*b).hdr.level;
                    if bl < level && !decode_matches(&*edge, key, bl, level) {
                        return None;
                    }
                    let d = digit(key, bl);
                    let slot = (*b).hdr.find(d)?;
                    edge = &raw mut (*b).edges[slot];
                    level = bl - 1;
                }
            }

            0x02 => {
                // SAFETY: live branch per contract; the child edge pointer
                // derives from the raw node pointer.
                unsafe {
                    let b = (*edge).node_ptr().cast::<BranchL7>();
                    let bl = (*b).hdr.level;
                    if bl < level && !decode_matches(&*edge, key, bl, level) {
                        return None;
                    }
                    let d = digit(key, bl);
                    let slot = (*b).hdr.find(d)?;
                    edge = &raw mut (*b).edges[slot];
                    level = bl - 1;
                }
            }

            0x03 => {
                // SAFETY: live BranchB per contract; child from the stored
                // subarray pointer.
                unsafe {
                    let b = (*edge).node_ptr().cast::<BranchB>();
                    let bl = (*b).level;
                    if bl < level && !decode_matches(&*edge, key, bl, level) {
                        return None;
                    }
                    let d = digit(key, bl);
                    let (sub, rank) = (*b).bitmap.test_and_subexpanse_rank_with_sub(d)?;
                    let sub_ptr = *(*b).subarrays.as_ptr().add(sub);
                    edge = sub_ptr.add(rank);
                    level = bl - 1;
                }
            }

            0x04 => {
                // SAFETY: pointer-tagged edge → live BranchU.
                let mut b_ptr = unsafe { (*edge).node_ptr().cast::<BranchU>() };
                loop {
                    let d = digit(key, level);
                    // SAFETY: live BranchU per contract; edges array has 256 edges.
                    let next_edge = unsafe { &raw mut (*b_ptr).edges[d as usize] };
                    level -= 1;
                    // SAFETY: read tag byte of live child edge.
                    let next_tag = unsafe { (*next_edge).tag_byte() };
                    if next_tag == 0x04 {
                        // SAFETY: pointer-tagged edge → live BranchU.
                        b_ptr = unsafe { (*next_edge).node_ptr().cast::<BranchU>() };
                    } else {
                        edge = next_edge;
                        break;
                    }
                }
            }

            0x0C => {
                // SAFETY: reads of the live edge/leaf per contract; the
                // slot pointer derives from the stored subarray pointer.
                unsafe {
                    if level > 1 && !decode_matches(&*edge, key, 1, level) {
                        return None;
                    }
                    let d = (key & 0xFF) as u8;
                    let node = (*edge).node_ptr().cast::<LeafBitmapL>();
                    let (sub, rank) = (*node).bitmap.test_and_subexpanse_rank_with_sub(d)?;
                    let vals = *(*node).values.as_ptr().add(sub);
                    return core::ptr::NonNull::new(vals.add(rank));
                }
            }

            0x05..=0x0B => {
                let kb = tag - 0x04;
                // SAFETY: reads of the live edge/leaf per contract.
                unsafe {
                    if level > kb && !decode_matches(&*edge, key, kb, level) {
                        return None;
                    }
                    let pop = (*edge).pop0(kb) as usize + 1;
                    let base = (*edge).node_ptr();
                    let keys = base.add(leaf::map_keys_offset(pop));
                    let slot = leaf::search(keys, pop, kb, key)?;
                    return core::ptr::NonNull::new(base.cast::<u64>().add(slot));
                }
            }

            0x7F => {
                unreachable!("full-expanse edges are set-flavor only")
            }

            0x10 | 0x20 | 0x30 | 0x40 | 0x50 | 0x60 | 0x70 => {
                let kb = (tag >> 4) as usize;
                // SAFETY: live edge per contract; read aux_word for key match.
                if ((key ^ unsafe { (*edge).aux_word() }) & IMM_MASKS[kb]) == 0 {
                    // Word 0 (offset 0 of the edge) is the value itself.
                    return core::ptr::NonNull::new(edge.cast::<u64>());
                } else {
                    return None;
                }
            }

            _ => {
                let im = ImmedType::from_u8(tag)?;
                debug_assert_eq!(im.key_bytes(), level);
                // SAFETY: live map immediate per contract; keys live in the aux bytes.
                let slot = immed_find(im, unsafe { (*edge).aux_bytes() }, key)?;
                // SAFETY: live value array of key_count values.
                return core::ptr::NonNull::new(unsafe {
                    (*edge).node_ptr().cast::<u64>().add(slot)
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{BRANCH_L3_CAP, BRANCH_L7_CAP, EdgeType};
    use std::collections::{BTreeMap, BTreeSet};

    struct XorShift(u64);
    impl XorShift {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
    }

    /// Differentially probes a set-flavor tree against its BTreeSet model:
    /// every model key, systematic perturbations of each, and a seeded
    /// random sweep masked to the tree's expanse.
    fn probe_set(root: &Edge, level: u8, model: &BTreeSet<u64>, expanse_mask: u64) {
        let probes = build_probes(model.iter().copied(), expanse_mask);
        for key in probes {
            // SAFETY: tests build well-formed trees over live locals.
            let got = unsafe { test_set(root, key, level) };
            assert_eq!(got, model.contains(&key), "key={key:#018x}");
        }
    }

    /// Differential probe for map-flavor trees against a BTreeMap model.
    fn probe_map(root: &Edge, level: u8, model: &BTreeMap<u64, u64>, expanse_mask: u64) {
        let probes = build_probes(model.keys().copied(), expanse_mask);
        for key in probes {
            // SAFETY: tests build well-formed trees over live locals.
            let got = unsafe { get_map(root, key, level) };
            assert_eq!(got, model.get(&key).copied(), "key={key:#018x}");
        }
    }

    fn build_probes(present: impl Iterator<Item = u64>, expanse_mask: u64) -> BTreeSet<u64> {
        let mut probes = BTreeSet::new();
        for k in present {
            probes.insert(k);
            probes.insert(k.wrapping_add(1) & expanse_mask);
            probes.insert(k.wrapping_sub(1) & expanse_mask);
            for byte in 0..8 {
                probes.insert((k ^ (0xFF << (byte * 8))) & expanse_mask);
                probes.insert((k ^ (0x01 << (byte * 8))) & expanse_mask);
            }
        }
        let mut rng = XorShift(0xFEED_FACE_0123_4567);
        for _ in 0..if cfg!(miri) { 50 } else { 500 } {
            probes.insert(rng.next() & expanse_mask);
        }
        probes.insert(0);
        probes.insert(expanse_mask);
        probes
    }

    fn bitmap1_from(keys: impl Iterator<Item = u8>) -> LeafBitmap1 {
        let mut leaf = LeafBitmap1::new();
        for k in keys {
            leaf.bitmap.set(k);
        }
        leaf
    }

    #[test]
    fn null_and_leafb1_direct() {
        let model: BTreeSet<u64> = [0x00u64, 0x07, 0x1F, 0x20, 0x80, 0xFF].into();
        let mut leaf = bitmap1_from(model.iter().map(|&k| k as u8));
        let root = Edge::new_node((&raw mut leaf).cast(), EdgeType::LeafB1.as_u8());
        probe_set(&root, 1, &model, 0xFF);
        probe_set(&Edge::NULL, 1, &BTreeSet::new(), 0xFF);
    }

    #[test]
    fn immediates_set_flavor() {
        // 1-byte keys, the full 15-key capacity.
        let keys1: Vec<u64> = (0..15u64).map(|i| i * 17).collect();
        let mut edge = Edge::NULL;
        let im = ImmedType::new(1, 15).unwrap();
        edge.set_tag(im.as_u8());
        let mut payload = [0u8; 15];
        for (slot, &k) in keys1.iter().enumerate() {
            payload[slot] = k as u8;
        }
        edge.set_imm_bytes(payload[..8].try_into().unwrap());
        edge.set_aux_bytes(payload[8..].try_into().unwrap());
        let model: BTreeSet<u64> = keys1.iter().copied().collect();
        probe_set(&edge, 1, &model, 0xFF);

        // 3-byte keys, 5 of them (payload spans word 0 into aux).
        let keys3: Vec<u64> = vec![0x000001, 0x0000FF, 0x00AB12, 0x7F0000, 0xFFFFFF];
        let im = ImmedType::new(3, 5).unwrap();
        let mut edge = Edge::NULL;
        edge.set_tag(im.as_u8());
        let mut payload = [0u8; 15];
        for (slot, &k) in keys3.iter().enumerate() {
            payload[slot * 3..slot * 3 + 3].copy_from_slice(&k.to_le_bytes()[..3]);
        }
        edge.set_imm_bytes(payload[..8].try_into().unwrap());
        edge.set_aux_bytes(payload[8..].try_into().unwrap());
        let model: BTreeSet<u64> = keys3.iter().copied().collect();
        probe_set(&edge, 3, &model, 0xFF_FFFF);

        // 7-byte keys, 2 of them.
        let keys7: Vec<u64> = vec![0x00DE_AD00_BEEF_0001, 0x00FF_FFFF_FFFF_FFFF];
        let im = ImmedType::new(7, 2).unwrap();
        let mut edge = Edge::NULL;
        edge.set_tag(im.as_u8());
        let mut payload = [0u8; 15];
        for (slot, &k) in keys7.iter().enumerate() {
            payload[slot * 7..slot * 7 + 7].copy_from_slice(&k.to_le_bytes()[..7]);
        }
        edge.set_imm_bytes(payload[..8].try_into().unwrap());
        edge.set_aux_bytes(payload[8..].try_into().unwrap());
        let model: BTreeSet<u64> = keys7.iter().copied().collect();
        probe_set(&edge, 7, &model, 0x00FF_FFFF_FFFF_FFFF);
    }

    #[test]
    fn linear_branches_over_bitmap_leaves() {
        // Level-2 expanse (16-bit keys): BranchL3 and BranchL7 over
        // LeafBitmap1 children, exercising header digit search.
        let digits_hi: [u8; 7] = [0x00, 0x13, 0x42, 0x77, 0xA0, 0xC3, 0xFF];
        let lows: [&[u8]; 7] = [
            &[0x00],
            &[0x01, 0x02, 0x03],
            &[0xFF],
            &[0x10, 0x20, 0x30, 0x40],
            &[0x00, 0xFF],
            &[0x55],
            &[0xFE, 0xFF],
        ];
        let mut leaves: Vec<LeafBitmap1> = lows
            .iter()
            .map(|ls| bitmap1_from(ls.iter().copied()))
            .collect();
        let mut model = BTreeSet::new();
        for (i, &hi) in digits_hi.iter().enumerate() {
            for &lo in lows[i] {
                model.insert((u64::from(hi) << 8) | u64::from(lo));
            }
        }

        // One base raw pointer for every element: re-indexing `leaves[i]`
        // per wire-up would mint a fresh `&mut` of the Vec each time and
        // invalidate the previously derived raw pointers (Miri catches
        // this as a Stacked Borrows violation).
        let base = leaves.as_mut_ptr();

        // BranchL7 with all 7 children.
        let mut b7 = BranchL7::new(2);
        b7.hdr.num = 7;
        b7.hdr.digits[..7].copy_from_slice(&digits_hi);
        b7.hdr.refresh_presence();
        // Index form kept: `i` is also the pointer offset `base.add(i)`.
        #[allow(clippy::needless_range_loop)]
        for i in 0..7 {
            // SAFETY: `base.add(i)` stays inside the 7-element allocation.
            let leaf = unsafe { base.add(i) };
            b7.edges[i] = Edge::new_node(leaf.cast(), EdgeType::LeafB1.as_u8());
        }
        let root = Edge::new_node((&raw mut b7).cast(), EdgeType::BranchL7.as_u8());
        assert_eq!(BRANCH_L7_CAP, 7);
        probe_set(&root, 2, &model, 0xFFFF);

        // BranchL3 with the first 3 children only.
        let mut b3 = BranchL3::new(2);
        b3.hdr.num = 3;
        b3.hdr.digits[..3].copy_from_slice(&digits_hi[..3]);
        b3.hdr.refresh_presence();
        let mut model3 = BTreeSet::new();
        for (i, &hi) in digits_hi.iter().take(3).enumerate() {
            // SAFETY: `base.add(i)` stays inside the 7-element allocation.
            let leaf = unsafe { base.add(i) };
            b3.edges[i] = Edge::new_node(leaf.cast(), EdgeType::LeafB1.as_u8());
            for &lo in lows[i] {
                model3.insert((u64::from(hi) << 8) | u64::from(lo));
            }
        }
        let root = Edge::new_node((&raw mut b3).cast(), EdgeType::BranchL3.as_u8());
        assert_eq!(BRANCH_L3_CAP, 3);
        probe_set(&root, 2, &model3, 0xFFFF);
    }

    #[test]
    fn bitmap_branch_over_leaves_and_immediates() {
        // Level-2 expanse: BranchB with populated digits spread across all
        // eight 32-digit subexpanses, children = bitmap leaves + immediates.
        let hi_digits: [u8; 10] = [0x00, 0x1F, 0x20, 0x3F, 0x55, 0x7A, 0x9C, 0xBB, 0xDD, 0xFF];
        let mut model = BTreeSet::new();
        let mut leaves: Vec<LeafBitmap1> = Vec::new();
        let mut child_jps: Vec<Edge> = Vec::new();
        for (i, &hi) in hi_digits.iter().enumerate() {
            if i % 2 == 0 {
                // Bitmap-leaf child with a few low bytes.
                let lows = [hi ^ 0x0F, hi ^ 0xF0, 0x00];
                leaves.push(bitmap1_from(lows.iter().copied()));
                for &lo in &lows {
                    model.insert((u64::from(hi) << 8) | u64::from(lo));
                }
            } else {
                // Immediate child: two 1-byte keys.
                let (a, b) = (hi ^ 0x01, hi ^ 0x80);
                let im = ImmedType::new(1, 2).unwrap();
                let mut edge = Edge::NULL;
                edge.set_tag(im.as_u8());
                let (lo, hi_b) = if a <= b { (a, b) } else { (b, a) };
                edge.set_imm_bytes([lo, hi_b, 0, 0, 0, 0, 0, 0]);
                child_jps.push(edge);
                model.insert((u64::from(hi) << 8) | u64::from(lo));
                model.insert((u64::from(hi) << 8) | u64::from(hi_b));
            }
        }
        // Wire leaf pointers now that `leaves` will no longer reallocate.
        let mut leaf_iter = leaves.iter_mut();
        let mut imm_iter = child_jps.iter();
        let mut b = BranchB::new(2);
        let mut per_sub: [Vec<Edge>; 8] = Default::default();
        for (i, &hi) in hi_digits.iter().enumerate() {
            b.bitmap.set(hi);
            let edge = if i % 2 == 0 {
                let leaf = leaf_iter.next().unwrap();
                Edge::new_node((&raw mut *leaf).cast(), EdgeType::LeafB1.as_u8())
            } else {
                *imm_iter.next().unwrap()
            };
            per_sub[(hi >> 5) as usize].push(edge);
        }
        for (sub, edges) in per_sub.iter_mut().enumerate() {
            if !edges.is_empty() {
                b.pop_counts[sub] = edges.len() as u16;
                b.subarrays[sub] = edges.as_mut_ptr();
            }
        }
        let root = Edge::new_node((&raw mut b).cast(), EdgeType::BranchB.as_u8());
        probe_set(&root, 2, &model, 0xFFFF);
    }

    #[test]
    fn uncompressed_branch_full_expanse_and_deep_chain() {
        // Level-3 expanse: BranchU at level 3 → children per top digit:
        // a full-expanse subexpanse, a BranchU level 2 → bitmap leaf, and
        // a narrow pointer skipping level 2 straight to a bitmap leaf.
        let mut model = BTreeSet::new();

        let mut leaf_a = bitmap1_from([0x01u8, 0x80].into_iter());
        model.insert(0x05_33_01);
        model.insert(0x05_33_80);
        let mut mid = BranchU::new();
        mid.edges[0x33] = Edge::new_node((&raw mut leaf_a).cast(), EdgeType::LeafB1.as_u8());

        // Narrow pointer: keys 0x77_C4_xx — LeafB1 child of the level-3
        // root with decode byte for level 2 = 0xC4.
        let mut leaf_b = bitmap1_from([0x00u8, 0x42, 0xFF].into_iter());
        let mut skip_jp = Edge::new_node((&raw mut leaf_b).cast(), EdgeType::LeafB1.as_u8());
        skip_jp.set_decode_bytes(1, &[0xC4]);
        for lo in [0x00u64, 0x42, 0xFF] {
            model.insert(0x77_C4_00 | lo);
        }

        let mut root_u = BranchU::new();
        root_u.edges[0x05] = Edge::new_node((&raw mut mid).cast(), EdgeType::BranchU.as_u8());
        root_u.edges[0x77] = skip_jp;
        // Full expanse under top digit 0xAA: all 65536 keys present.
        root_u.edges[0xAA] = {
            let mut edge = Edge::NULL;
            edge.set_tag(EdgeType::FullExpanse.as_u8());
            edge
        };
        for k in 0xAA_0000u64..=0xAA_FFFF {
            if k % 977 == 0 || k == 0xAA_0000 || k == 0xAA_FFFF {
                model.insert(k);
            }
        }

        let root = Edge::new_node((&raw mut root_u).cast(), EdgeType::BranchU.as_u8());
        let probes = build_probes(model.iter().copied(), 0xFF_FFFF);
        for key in probes {
            // SAFETY: well-formed hand-built tree over live locals.
            let got = unsafe { test_set(&root, key, 3) };
            let expected = model.contains(&key) || (key >> 16) == 0xAA;
            assert_eq!(got, expected, "key={key:#08x}");
        }
        // Narrow-pointer mismatch: right leaf digits, wrong skipped byte.
        // SAFETY: same tree.
        unsafe {
            assert!(test_set(&root, 0x77_C4_42, 3));
            assert!(!test_set(&root, 0x77_C5_42, 3));
            assert!(!test_set(&root, 0x77_00_42, 3));
        }
    }

    #[test]
    fn linear_leaves_via_allocator() {
        use crate::alloc::NodeAlloc;

        let a = NodeAlloc::new();

        // Set flavor, level-3 expanse: BranchL7 → Leaf2 under digit 0x21,
        // and Leaf1 under digit 0x9E with a one-byte narrow skip (0x44).
        let keys2: Vec<u64> = vec![0x0000, 0x00FF, 0x1234, 0xFFFE, 0xFFFF];
        let leaf2_size = leaf::size_set(2, keys2.len());
        let leaf2 = a.alloc_bytes(leaf2_size);
        for (slot, k) in keys2.iter().enumerate() {
            // SAFETY: in-bounds write into the fresh `leaf2_size` block.
            unsafe {
                leaf2
                    .as_ptr()
                    .add(slot * 2)
                    .copy_from_nonoverlapping(k.to_le_bytes().as_ptr(), 2);
            }
        }
        let mut e2 = Edge::new_node(leaf2.as_ptr(), EdgeType::Leaf2.as_u8());
        e2.set_pop0(2, keys2.len() as u64 - 1);

        let keys1: Vec<u64> = vec![0x00, 0x7B, 0xFF];
        let leaf1_size = leaf::size_set(1, keys1.len());
        let leaf1 = a.alloc_bytes(leaf1_size);
        for (slot, k) in keys1.iter().enumerate() {
            // SAFETY: in-bounds write into the fresh `leaf1_size` block.
            unsafe { *leaf1.as_ptr().add(slot) = *k as u8 };
        }
        let mut e1 = Edge::new_node(leaf1.as_ptr(), EdgeType::Leaf1.as_u8());
        e1.set_pop0(1, keys1.len() as u64 - 1);
        e1.set_decode_bytes(1, &[0x44]);

        let mut b7 = BranchL7::new(3);
        b7.hdr.num = 2;
        b7.hdr.digits[..2].copy_from_slice(&[0x21, 0x9E]);
        b7.hdr.refresh_presence();
        b7.edges[0] = e2;
        b7.edges[1] = e1;
        let root = Edge::new_node((&raw mut b7).cast(), EdgeType::BranchL7.as_u8());

        let mut set_model = BTreeSet::new();
        for &k in &keys2 {
            set_model.insert(0x21_0000 | k);
        }
        for &k in &keys1 {
            set_model.insert(0x9E_4400 | k);
        }
        probe_set(&root, 3, &set_model, 0xFF_FFFF);
        // Skip byte must be validated.
        // SAFETY: well-formed allocator-built tree.
        unsafe {
            assert!(test_set(&root, 0x9E_447B, 3));
            assert!(!test_set(&root, 0x9E_457B, 3));
        }

        // Map flavor: a standalone level-5 map leaf (values then keys).
        let mkeys: Vec<u64> = vec![0x00_0000_0001, 0x12_3456_789A, 0xFF_FFFF_FFFF];
        let msize = leaf::size_map(5, mkeys.len());
        let mleaf = a.alloc_bytes(msize);
        for (slot, k) in mkeys.iter().enumerate() {
            // SAFETY: in-bounds writes: values first, packed keys after.
            unsafe {
                *mleaf.as_ptr().cast::<u64>().add(slot) = 1000 + slot as u64;
                mleaf
                    .as_ptr()
                    .add(leaf::map_keys_offset(mkeys.len()) + slot * 5)
                    .copy_from_nonoverlapping(k.to_le_bytes().as_ptr(), 5);
            }
        }
        let mut me = Edge::new_node(mleaf.as_ptr(), EdgeType::Leaf5.as_u8());
        me.set_pop0(5, mkeys.len() as u64 - 1);
        let mut map_model = BTreeMap::new();
        for (slot, &k) in mkeys.iter().enumerate() {
            map_model.insert(k, 1000 + slot as u64);
        }
        probe_map(&me, 5, &map_model, 0xFF_FFFF_FFFF);

        // Everything freed: the accounting and Miri's leak check agree.
        // SAFETY: freeing exactly the three allocations made above.
        unsafe {
            a.free_bytes(leaf2, leaf2_size);
            a.free_bytes(leaf1, leaf1_size);
            a.free_bytes(mleaf, msize);
        }
        assert_eq!(a.bytes_in_use(), 0);
        assert_eq!(a.live_allocs(), 0);
    }

    #[test]
    fn map_flavor_leaves_and_immediates() {
        // Level-2 expanse map: BranchL3 → LeafBitmapL, single-key
        // immediate (value in word 0), multi-key immediate (value array).
        let mut model = BTreeMap::new();

        // LeafBitmapL under digit 0x10 with values spread over subexpanses.
        let mut leaf = LeafBitmapL::new();
        let mut per_sub_vals: [Vec<u64>; 8] = Default::default();
        for &(lo, val) in &[
            (0x00u8, 111u64),
            (0x1Fu8, 222),
            (0x20u8, 333),
            (0x9Au8, 444),
            (0xFFu8, 555),
        ] {
            leaf.bitmap.set(lo);
            per_sub_vals[(lo >> 5) as usize].push(val);
            model.insert(0x10_00u64 | u64::from(lo), val);
        }
        for (sub, vals) in per_sub_vals.iter_mut().enumerate() {
            if !vals.is_empty() {
                leaf.values[sub] = vals.as_mut_ptr();
            }
        }

        // Single-key map immediate under digit 0x80: key byte in aux,
        // value in word 0.
        let mut imm1 = Edge::NULL;
        imm1.set_tag(ImmedType::new(1, 1).unwrap().as_u8());
        imm1.set_aux_bytes([0x77, 0, 0, 0, 0, 0, 0]);
        imm1.set_imm_bytes(0xDEAD_BEEF_u64.to_le_bytes());
        model.insert(0x80_77, 0xDEAD_BEEF);

        // Three-key map immediate under digit 0xC0: keys in aux, values in
        // a pointed-to array.
        let mut vals3 = [10u64, 20, 30];
        let mut imm3 = Edge::new_node(
            vals3.as_mut_ptr().cast(),
            ImmedType::new(1, 3).unwrap().as_u8(),
        );
        imm3.set_aux_bytes([0x05, 0x50, 0xAA, 0, 0, 0, 0]);
        model.insert(0xC0_05, 10);
        model.insert(0xC0_50, 20);
        model.insert(0xC0_AA, 30);

        let mut b3 = BranchL3::new(2);
        b3.hdr.num = 3;
        b3.hdr.digits[..3].copy_from_slice(&[0x10, 0x80, 0xC0]);
        b3.hdr.refresh_presence();
        b3.edges[0] = Edge::new_node((&raw mut leaf).cast(), EdgeType::LeafB1.as_u8());
        b3.edges[1] = imm1;
        b3.edges[2] = imm3;
        let root = Edge::new_node((&raw mut b3).cast(), EdgeType::BranchL3.as_u8());
        probe_map(&root, 2, &model, 0xFFFF);
    }
}
