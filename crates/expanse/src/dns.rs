//! A map keyed by domain names in wire form.
//!
//! [`ExpanseDnsMap`] stores a `u64` under each name and answers the three
//! lookups a name index is asked for: the name itself, the closest stored
//! ancestor of a name, and the greatest stored name at or before a name in
//! canonical order. It is walked in canonical order, whole
//! ([`ExpanseDnsMap::for_each`]) or a name at a time
//! ([`ExpanseDnsMap::successor_name`]).
//!
//! # Stored key
//!
//! A name arrives as an absolute, uncompressed wire name: each label behind
//! its length octet, leftmost label first, closed by the root label. It is
//! stored under one key, written in a single pass ([`encode_wire_name`]):
//!
//! - labels in reverse order, so that a name's ancestors are prefixes of it;
//! - ASCII letters folded to lower case;
//! - each label followed by the separator `0x01`;
//! - a label octet in `0x00..=0x02` written as the pair `0x02, octet + 2`.
//!
//! The key holds no `0x00`, so it is also a valid
//! [`ExpanseStrMap`](crate::strmap::ExpanseStrMap) key, and `0x01` occurs in
//! it only as a separator. Byte order of the keys is the canonical name
//! order of RFC 4034 §6.1: labels compared from the rightmost, as lower-case
//! octet strings, a name before the names below it. The root name is the
//! empty key.
//!
//! The lookups take the wire name and encode it into a buffer on the stack,
//! so a caller holds nothing but the name it received.
//!
//! # Structure
//!
//! The keys are held in a trie of the map's own, eight key bytes a level,
//! built from the word-map nodes the string map is built from. The names
//! that share a full 8-byte chunk are kept together in one block, as their
//! remainders in order, while there are few of them; a larger group is a
//! node one level down. A zone's names cluster under their parent, so most
//! lookups read the root node and one block.
//! `docs/benchmarks/dns_names/METHODOLOGY.md` A9 has the layout and what it
//! was measured against.
//!
//! # In use
//!
//! The map holds names and one word under each; records live with the
//! caller. `examples/dns_authoritative.rs` is a small authoritative-only
//! responder that answers queries from these three lookups, including the
//! empty non-terminal test [`ExpanseDnsMap::predecessor_name`] makes
//! possible. It is a demonstration, not a server to deploy.

use crate::dns_trie::{DnsTrie, KEY_OUT};
use core::mem::MaybeUninit;

/// Longest wire name: 255 octets, the root label included (RFC 1035 §2.3.4).
pub const WIRE_NAME_MAX: usize = 255;

/// Longest label: 63 octets (RFC 1035 §2.3.4).
pub const LABEL_MAX: usize = 63;

/// Room for the stored key of any wire name. A name of 255 octets holds at
/// most 253 label octets, each of which may be written as two.
pub const DNS_KEY_MAX: usize = 2 * WIRE_NAME_MAX;

/// Most labels a wire name can hold, the root excluded: 127 one-octet labels.
const LABELS_MAX: usize = WIRE_NAME_MAX / 2;

/// The separator that follows every label in a stored key.
const SEP: u8 = 1;

/// The lead octet of an escaped label octet.
const ESC: u8 = 2;

/// Octets [`KeyBuf::encode`] copies at a time.
const WORD: usize = 16;

/// Room for the longest name and the word loaded at its last label.
const PAD: usize = WIRE_NAME_MAX + 1 + WORD;

/// Room for the longest key and the word stored at its last label.
const KEY_ROOM: usize = DNS_KEY_MAX + WORD;

const LOW: u128 = u128::from_le_bytes([0x01; WORD]);
const HIGH: u128 = u128::from_le_bytes([0x80; WORD]);

/// A word whose low `k` lanes are all ones, `k <= WORD`.
#[inline(always)]
const fn lanes(k: usize) -> u128 {
    if k >= WORD {
        !0
    } else {
        (1u128 << (8 * k)) - 1
    }
}

/// Sixteen octets of a label with `A..=Z` folded to lower case, and whether
/// any of the first `rest` of them is below 3 (an octet the key escapes).
/// `rest <= WORD`; the octets past `rest` are folded too and mean nothing.
#[inline(always)]
fn fold_label(src: &[u8; WORD], rest: usize) -> ([u8; WORD], bool) {
    #[cfg(all(all(target_arch = "x86_64", target_feature = "sse2"), not(miri)))]
    {
        fold_label_sse2(src, rest)
    }
    #[cfg(all(target_arch = "aarch64", not(miri)))]
    {
        fold_label_neon(src, rest)
    }
    #[cfg(any(
        miri,
        not(any(
            all(target_arch = "x86_64", target_feature = "sse2"),
            target_arch = "aarch64"
        ))
    ))]
    {
        fold_label_portable(src, rest)
    }
}

/// [`fold_label`] in plain integer arithmetic: the reference the vector
/// forms are tested against, and the form of every other target.
#[cfg_attr(
    all(
        not(test),
        not(miri),
        any(
            all(target_arch = "x86_64", target_feature = "sse2"),
            target_arch = "aarch64"
        )
    ),
    allow(dead_code)
)]
#[inline]
fn fold_label_portable(src: &[u8; WORD], rest: usize) -> ([u8; WORD], bool) {
    let word = u128::from_le_bytes(*src);
    // A lane borrows only if it is below 3 or takes a borrow from a lane
    // that was, and that lane is lower, so the test is exact as an answer
    // for the low `rest` lanes.
    let checked = word | !lanes(rest);
    let escaped = checked.wrapping_sub(3 * LOW) & !checked & HIGH != 0;
    let seven = word & !HIGH;
    // Bit 7 of a lane: set by the first sum when the lane is at least `A`,
    // by the second when it is above `Z`. No sum carries out of its lane.
    let at_least_a = seven + (0x80 - b'A' as u128) * LOW;
    let above_z = seven + (0x80 - (b'Z' as u128 + 1)) * LOW;
    let upper = at_least_a & !above_z & !word & HIGH;
    ((word | (upper >> 2)).to_le_bytes(), escaped)
}

#[cfg(all(all(target_arch = "x86_64", target_feature = "sse2"), not(miri)))]
#[inline(always)]
fn fold_label_sse2(src: &[u8; WORD], rest: usize) -> ([u8; WORD], bool) {
    use core::arch::x86_64::{
        _mm_and_si128, _mm_cmpeq_epi8, _mm_cmpgt_epi8, _mm_loadu_si128, _mm_min_epu8,
        _mm_movemask_epi8, _mm_or_si128, _mm_set1_epi8, _mm_storeu_si128,
    };
    let mut out = [0u8; WORD];
    // SAFETY: SSE2 is guaranteed present by the x86-64 psABI / Rust target
    // spec (docs/HARDWARE.md §1.1). The unaligned load reads exactly 16
    // bytes from a `&[u8; 16]` and the store writes exactly 16 to one.
    let below = unsafe {
        let v = _mm_loadu_si128(src.as_ptr().cast());
        // Signed compares: an octet of 0x80 or more is negative, so it is
        // not above `A - 1` and is left alone.
        let upper = _mm_and_si128(
            _mm_cmpgt_epi8(v, _mm_set1_epi8(b'A' as i8 - 1)),
            _mm_cmpgt_epi8(_mm_set1_epi8(b'Z' as i8 + 1), v),
        );
        let folded = _mm_or_si128(v, _mm_and_si128(upper, _mm_set1_epi8(0x20)));
        _mm_storeu_si128(out.as_mut_ptr().cast(), folded);
        // An unsigned octet is at most 2 exactly when min(octet, 2) is it.
        _mm_movemask_epi8(_mm_cmpeq_epi8(_mm_min_epu8(v, _mm_set1_epi8(2)), v)) as u32
    };
    (out, below & ((1u32 << rest) - 1) != 0)
}

#[cfg(all(target_arch = "aarch64", not(miri)))]
#[inline(always)]
fn fold_label_neon(src: &[u8; WORD], rest: usize) -> ([u8; WORD], bool) {
    use core::arch::aarch64::{
        vandq_u8, vcgtq_u8, vcltq_u8, vdupq_n_u8, vget_lane_u64, vld1q_u8, vorrq_u8,
        vreinterpret_u64_u8, vreinterpretq_u16_u8, vshrn_n_u16, vst1q_u8,
    };
    let mut out = [0u8; WORD];
    // SAFETY: Rust's `aarch64-*` targets baseline NEON (docs/HARDWARE.md
    // §2.1). The load reads exactly 16 bytes from a `&[u8; 16]` and the
    // store writes exactly 16 to one.
    let below = unsafe {
        let v = vld1q_u8(src.as_ptr());
        let upper = vandq_u8(
            vcgtq_u8(v, vdupq_n_u8(b'A' - 1)),
            vcltq_u8(v, vdupq_n_u8(b'Z' + 1)),
        );
        vst1q_u8(
            out.as_mut_ptr(),
            vorrq_u8(v, vandq_u8(upper, vdupq_n_u8(0x20))),
        );
        // Four bits per lane, the AArch64 substitute for a byte mask.
        let narrowed = vshrn_n_u16::<4>(vreinterpretq_u16_u8(vcltq_u8(v, vdupq_n_u8(3))));
        vget_lane_u64::<0>(vreinterpret_u64_u8(narrowed))
    };
    let within = if rest >= WORD {
        !0
    } else {
        (1u64 << (4 * rest)) - 1
    };
    (out, below & within != 0)
}

/// Offset in [`TABLES`] of the byte-shuffle controls' middle. Sixteen bytes
/// read at `UP - k` move a word's bytes up by `k` lanes, and at `UP + k`
/// down by `k`, `k <= 16`, with zeros shifted in: a control byte with its
/// top bit set selects zero.
#[cfg(all(
    any(
        all(target_arch = "x86_64", target_feature = "sse2"),
        target_arch = "aarch64"
    ),
    not(miri)
))]
const UP: usize = 16;

/// Sixteen bytes of [`TABLES`] read at `PAST - k` are zero in the low `k`
/// lanes and all ones in the rest, `k <= 16`.
#[cfg(all(
    any(
        all(target_arch = "x86_64", target_feature = "sse2"),
        target_arch = "aarch64"
    ),
    not(miri)
))]
const PAST: usize = 48 + 16;

/// Sixteen bytes of [`TABLES`] read at `CLOSE - k` are zero in the low `k`
/// lanes, `0xFE` in lane `k` and all ones above it, `k <= 16`: exclusive-or
/// with a word whose lanes from `k` up are all ones leaves the low `k`
/// lanes, the separator in lane `k` and zeros above it.
#[cfg(all(
    any(
        all(target_arch = "x86_64", target_feature = "sse2"),
        target_arch = "aarch64"
    ),
    not(miri)
))]
const CLOSE: usize = 80 + 16;

/// The tables of [`KeyBuf::encode_short`], in one object so that one
/// register addresses them.
#[cfg(all(
    any(
        all(target_arch = "x86_64", target_feature = "sse2"),
        target_arch = "aarch64"
    ),
    not(miri)
))]
static TABLES: [u8; 112] = {
    let mut t = [0u8; 112];
    let mut i = 0;
    while i < 16 {
        t[i] = 0x80;
        t[16 + i] = i as u8;
        t[32 + i] = 0x80;
        t[PAST + i] = 0xFF;
        t[CLOSE + i] = 0xFF;
        i += 1;
    }
    t[CLOSE] = 0xFF ^ SEP;
    t
};

/// Sixteen-byte vectors with a byte shuffle, for [`KeyBuf::encode_short`]:
/// SSSE3 on x86-64, found at run time, and NEON on AArch64, which every
/// target of that architecture has (docs/HARDWARE.md §2.1).
///
/// Every function here has one contract: [`available`] returned `true`. The
/// pointer ones add the usual one, that sixteen bytes (eight for `load8`)
/// are readable or writable there, and `read` and `store` that the pointer
/// is aligned.
#[cfg(all(all(target_arch = "x86_64", target_feature = "sse2"), not(miri)))]
mod v16 {
    use core::arch::x86_64::{
        __m128i, _mm_and_si128, _mm_cmpeq_epi8, _mm_cmpgt_epi8, _mm_cvtsi64_si128, _mm_load_si128,
        _mm_loadl_epi64, _mm_loadu_si128, _mm_min_epu8, _mm_movemask_epi8, _mm_or_si128,
        _mm_set1_epi8, _mm_shuffle_epi8, _mm_store_si128, _mm_xor_si128,
    };

    pub(super) type V = __m128i;

    /// Whether this processor has SSSE3. Without `std` there is no way to
    /// ask, and the answer is the build's.
    #[inline(always)]
    pub(super) fn available() -> bool {
        #[cfg(feature = "std")]
        {
            std::arch::is_x86_feature_detected!("ssse3")
        }
        #[cfg(not(feature = "std"))]
        {
            cfg!(target_feature = "ssse3")
        }
    }

    #[inline]
    #[target_feature(enable = "ssse3")]
    pub(super) unsafe fn load(p: *const u8) -> V {
        // SAFETY: the module's contract; the load is unaligned.
        unsafe { _mm_loadu_si128(p.cast()) }
    }

    /// Eight bytes in the low lanes, zeros above.
    #[inline]
    #[target_feature(enable = "ssse3")]
    pub(super) unsafe fn load8(p: *const u8) -> V {
        // SAFETY: the module's contract; reads eight bytes, unaligned.
        unsafe { _mm_loadl_epi64(p.cast()) }
    }

    #[inline]
    #[target_feature(enable = "ssse3")]
    pub(super) unsafe fn read(p: *const V) -> V {
        // SAFETY: the module's contract.
        unsafe { _mm_load_si128(p) }
    }

    #[inline]
    #[target_feature(enable = "ssse3")]
    pub(super) unsafe fn store(p: *mut V, v: V) {
        // SAFETY: the module's contract.
        unsafe { _mm_store_si128(p, v) }
    }

    /// `x` in the low eight lanes, lane 0 its low byte, zeros above.
    #[inline]
    #[target_feature(enable = "ssse3")]
    pub(super) unsafe fn low64(x: u64) -> V {
        _mm_cvtsi64_si128(x as i64)
    }

    #[inline]
    #[target_feature(enable = "ssse3")]
    pub(super) unsafe fn splat(b: u8) -> V {
        _mm_set1_epi8(b as i8)
    }

    /// Lane `i` of the result is lane `control[i]` of `v`, or zero where
    /// `control[i]` has its top bit set.
    #[inline]
    #[target_feature(enable = "ssse3")]
    pub(super) unsafe fn shuffle(v: V, control: V) -> V {
        _mm_shuffle_epi8(v, control)
    }

    #[inline]
    #[target_feature(enable = "ssse3")]
    pub(super) unsafe fn or(a: V, b: V) -> V {
        _mm_or_si128(a, b)
    }

    #[inline]
    #[target_feature(enable = "ssse3")]
    pub(super) unsafe fn xor(a: V, b: V) -> V {
        _mm_xor_si128(a, b)
    }

    /// Unsigned minimum, lane by lane.
    #[inline]
    #[target_feature(enable = "ssse3")]
    pub(super) unsafe fn min(a: V, b: V) -> V {
        _mm_min_epu8(a, b)
    }

    /// `A..=Z` folded to lower case, lane by lane.
    #[inline]
    #[target_feature(enable = "ssse3")]
    pub(super) unsafe fn fold(v: V) -> V {
        // Signed compares: an octet of 0x80 or more is negative, so it is
        // not above `A - 1` and is left alone.
        let upper = _mm_and_si128(
            _mm_cmpgt_epi8(v, _mm_set1_epi8(b'A' as i8 - 1)),
            _mm_cmpgt_epi8(_mm_set1_epi8(b'Z' as i8 + 1), v),
        );
        _mm_or_si128(v, _mm_and_si128(upper, _mm_set1_epi8(0x20)))
    }

    /// Whether any lane is below 3.
    #[inline]
    #[target_feature(enable = "ssse3")]
    pub(super) unsafe fn any_below_3(v: V) -> bool {
        // An unsigned octet is at most 2 exactly when min(octet, 2) is it.
        _mm_movemask_epi8(_mm_cmpeq_epi8(_mm_min_epu8(v, _mm_set1_epi8(2)), v)) != 0
    }
}

/// See the x86-64 module of the same name: the same functions on NEON.
#[cfg(all(target_arch = "aarch64", not(miri)))]
mod v16 {
    use core::arch::aarch64::{
        uint8x16_t, vandq_u8, vcgtq_u8, vcltq_u8, vcombine_u8, vdup_n_u8, vdupq_n_u8, vdupq_n_u64,
        veorq_u8, vld1_u8, vld1q_u8, vminq_u8, vminvq_u8, vorrq_u8, vqtbl1q_u8,
        vreinterpretq_u8_u64, vsetq_lane_u64, vst1q_u8,
    };

    pub(super) type V = uint8x16_t;

    /// NEON is part of every AArch64 target Rust has.
    #[inline(always)]
    pub(super) fn available() -> bool {
        true
    }

    #[inline(always)]
    pub(super) unsafe fn load(p: *const u8) -> V {
        // SAFETY: the module's contract.
        unsafe { vld1q_u8(p) }
    }

    /// Eight bytes in the low lanes, zeros above.
    #[inline(always)]
    pub(super) unsafe fn load8(p: *const u8) -> V {
        // SAFETY: the module's contract; reads eight bytes.
        unsafe { vcombine_u8(vld1_u8(p), vdup_n_u8(0)) }
    }

    #[inline(always)]
    pub(super) unsafe fn read(p: *const V) -> V {
        // SAFETY: the module's contract.
        unsafe { vld1q_u8(p.cast()) }
    }

    #[inline(always)]
    pub(super) unsafe fn store(p: *mut V, v: V) {
        // SAFETY: the module's contract.
        unsafe { vst1q_u8(p.cast(), v) }
    }

    /// `x` in the low eight lanes, lane 0 its low byte, zeros above.
    #[inline(always)]
    pub(super) unsafe fn low64(x: u64) -> V {
        // SAFETY: NEON is present; lane 0 is in range. AArch64 targets with
        // these intrinsics are little-endian in lane order.
        unsafe { vreinterpretq_u8_u64(vsetq_lane_u64::<0>(x, vdupq_n_u64(0))) }
    }

    #[inline(always)]
    pub(super) unsafe fn splat(b: u8) -> V {
        // SAFETY: NEON is present.
        unsafe { vdupq_n_u8(b) }
    }

    /// Lane `i` of the result is lane `control[i]` of `v`, or zero where
    /// `control[i]` has its top bit set (any index of 16 or more).
    #[inline(always)]
    pub(super) unsafe fn shuffle(v: V, control: V) -> V {
        // SAFETY: NEON is present.
        unsafe { vqtbl1q_u8(v, control) }
    }

    #[inline(always)]
    pub(super) unsafe fn or(a: V, b: V) -> V {
        // SAFETY: NEON is present.
        unsafe { vorrq_u8(a, b) }
    }

    #[inline(always)]
    pub(super) unsafe fn xor(a: V, b: V) -> V {
        // SAFETY: NEON is present.
        unsafe { veorq_u8(a, b) }
    }

    /// Unsigned minimum, lane by lane.
    #[inline(always)]
    pub(super) unsafe fn min(a: V, b: V) -> V {
        // SAFETY: NEON is present.
        unsafe { vminq_u8(a, b) }
    }

    /// `A..=Z` folded to lower case, lane by lane.
    #[inline(always)]
    pub(super) unsafe fn fold(v: V) -> V {
        // SAFETY: NEON is present.
        unsafe {
            let upper = vandq_u8(
                vcgtq_u8(v, vdupq_n_u8(b'A' - 1)),
                vcltq_u8(v, vdupq_n_u8(b'Z' + 1)),
            );
            vorrq_u8(v, vandq_u8(upper, vdupq_n_u8(0x20)))
        }
    }

    /// Whether any lane is below 3.
    #[inline(always)]
    pub(super) unsafe fn any_below_3(v: V) -> bool {
        // SAFETY: NEON is present.
        unsafe { vminvq_u8(v) < 3 }
    }
}

/// Why a byte string is not an absolute, uncompressed wire name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WireNameError {
    /// The name is empty or does not end at its root label.
    Truncated,
    /// A length octet is above 63: a compression pointer or a reserved type.
    BadLabel,
    /// The name is longer than 255 octets.
    TooLong,
}

impl core::fmt::Display for WireNameError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Truncated => "wire name does not end at its root label",
            Self::BadLabel => "wire name holds a label longer than 63 octets or a pointer",
            Self::TooLong => "wire name is longer than 255 octets",
        })
    }
}

#[cfg(feature = "std")]
impl std::error::Error for WireNameError {}

/// The stored key of one name, on the caller's stack.
///
/// Nothing is initialised until [`KeyBuf::encode`] writes it, so a lookup
/// does not pay for clearing buffers sized for the longest name, and the
/// buffers are filled in place and never moved.
#[repr(C, align(16))]
struct KeyBuf {
    /// The key is `key[..len]`. First, so that it is aligned as the struct is.
    key: [MaybeUninit<u8>; KEY_ROOM],
    /// Offset in the wire name of each label, leftmost first: `starts[..labels]`.
    starts: [MaybeUninit<u8>; LABELS_MAX],
}

/// What [`KeyBuf::encode`] wrote: the key's length and the name's label count.
#[derive(Clone, Copy)]
struct Written {
    len: usize,
    labels: usize,
}

impl KeyBuf {
    #[inline(always)]
    const fn new() -> Self {
        Self {
            key: [const { MaybeUninit::uninit() }; KEY_ROOM],
            starts: [const { MaybeUninit::uninit() }; LABELS_MAX],
        }
    }

    /// Parses `wire` and writes its stored key.
    #[inline(always)]
    fn encode(&mut self, wire: &[u8]) -> Result<Written, WireNameError> {
        #[cfg(all(
            any(
                all(target_arch = "x86_64", target_feature = "sse2"),
                target_arch = "aarch64"
            ),
            not(miri)
        ))]
        if v16::available() {
            // SAFETY: `available` says the instructions `encode_short` is
            // compiled with are present on this processor.
            if let Some(len) = unsafe { self.encode_short(wire) } {
                // No escape was written, and only a key with one reads
                // `labels` or `starts`.
                return Ok(Written { len, labels: 0 });
            }
        }
        self.encode_any(wire)
    }

    /// The key of a name that holds nothing to escape; `None` for any other
    /// byte string, which [`KeyBuf::encode_any`] then judges.
    ///
    /// One pass over the name. A name without escapes has a key one byte
    /// shorter than itself, so where each label goes is known when it is
    /// read: up to sixteen of its octets at a time are moved to their place
    /// by a byte shuffle and merged into the key's sixteen-byte words, each
    /// of which is loaded and stored whole.
    ///
    /// Two readings of how the key is read back decided this form. The map
    /// loads the key eight bytes at a time while these stores are still in
    /// the store buffer, and a load is served from there only when one store
    /// covers all of it; a word stored whole covers both of its halves
    /// (blocked store forwards were counted in a scratch probe on the
    /// reference host, unpublished: `docs/benchmarks/dns_names/METHODOLOGY.md`
    /// A7). The second is a
    /// hypothesis no counter isolates: that what this function costs a
    /// lookup in a large map is less its own time than the instructions it
    /// puts between one lookup's cache misses and the next lookup's.
    ///
    /// # Safety
    ///
    /// [`v16::available`] returned `true`.
    #[cfg(all(
        any(
            all(target_arch = "x86_64", target_feature = "sse2"),
            target_arch = "aarch64"
        ),
        not(miri)
    ))]
    #[cfg_attr(
        all(target_arch = "x86_64", target_feature = "sse2"),
        target_feature(enable = "ssse3")
    )]
    #[cfg_attr(target_arch = "aarch64", inline(always))]
    unsafe fn encode_short(&mut self, wire: &[u8]) -> Option<usize> {
        let total = wire.len();
        if !(4..=WIRE_NAME_MAX).contains(&total) {
            return None;
        }
        // SAFETY: for the whole body. The caller's contract is the one every `v16`
        // function has. Every table load reads sixteen bytes that end inside
        // `TABLES`, at the offsets `UP`, `PAST` and `CLOSE` document; every
        // name load reads bytes that the bound beside it puts inside `wire`
        // or inside `head`; every key access is to a sixteen-byte word of
        // `key` at or below the one after the word the key ends in,
        // `(total - 2) / 16 + 1 <= 16`, and `key` is aligned to 16 and
        // longer than 17 such words.
        unsafe {
            let tables = TABLES.as_ptr();
            let key = self.key.as_mut_ptr().cast::<v16::V>();
            // The words the key touches: the labels are merged into them.
            // Three cover a name of 34 octets, stored one by one so that
            // each is one store.
            let zero = v16::splat(0);
            v16::store(key, zero);
            v16::store(key.add(1), zero);
            v16::store(key.add(2), zero);
            if total > 34 {
                let mut word = 3;
                while word <= (total - 2) / 16 + 1 {
                    v16::store(key.add(word), zero);
                    word += 1;
                }
            }

            // Sixteen readable bytes from every label octet: the name
            // itself, or, for a name under sixteen octets, a copy built from
            // two loads that overlap and stored as one word.
            let mut head = MaybeUninit::<v16::V>::uninit();
            let (base, last) = if total >= 16 {
                (wire.as_ptr(), total - 16)
            } else {
                let name = if total >= 8 {
                    let lo = v16::load8(wire.as_ptr());
                    let hi = v16::load8(wire.as_ptr().add(total - 8));
                    let up = v16::load(tables.add(UP - (total - 8)));
                    v16::or(lo, v16::shuffle(hi, up))
                } else {
                    let lo = wire.as_ptr().cast::<u32>().read_unaligned();
                    let hi = wire.as_ptr().add(total - 4).cast::<u32>().read_unaligned();
                    v16::low64(
                        u32::from_le(lo) as u64 | (u32::from_le(hi) as u64) << (8 * (total - 4)),
                    )
                };
                v16::store(head.as_mut_ptr(), name);
                (head.as_ptr().cast::<u8>(), 0)
            };

            // The least value seen in each lane, over every label octet.
            let mut least = v16::splat(0xFF);
            // `k <= 16` octets of a label from `from`, to the key at `pos`;
            // after fewer than sixteen, the separator.
            let mut piece = |from: usize, k: usize, pos: usize| {
                let load = from.min(last);
                let down = v16::load(tables.add(UP + (from - load)));
                // All ones in the lanes past the label's octets: they do not
                // lower `least`, and folding leaves them alone.
                let past = v16::load(tables.add(PAST - k));
                let octets = v16::or(v16::shuffle(v16::load(base.add(load)), down), past);
                least = v16::min(least, octets);
                // Clears the lanes past the octets, but for the separator.
                let piece = v16::xor(v16::fold(octets), v16::load(tables.add(CLOSE - k)));
                let off = pos & 15;
                let here = v16::shuffle(piece, v16::load(tables.add(UP - off)));
                let next = v16::shuffle(piece, v16::load(tables.add(UP + 16 - off)));
                let dst = key.add(pos >> 4);
                v16::store(dst, v16::or(v16::read(dst), here));
                v16::store(dst.add(1), v16::or(v16::read(dst.add(1)), next));
            };

            let mut at = 0;
            loop {
                // `at < total` here: it is 0, or the check below held.
                let n = *wire.get_unchecked(at) as usize;
                if n == 0 {
                    break;
                }
                let mut from = at + 1;
                at = from + n;
                // A length octet that is none, or a label not followed by
                // another length octet.
                if n > LABEL_MAX || at >= total {
                    return None;
                }
                // The label and its separator end `at` bytes into the name,
                // so that far before the key's end.
                let mut pos = total - 1 - at;
                let mut rest = n;
                while rest >= 16 {
                    piece(from, 16, pos);
                    from += 16;
                    pos += 16;
                    rest -= 16;
                }
                piece(from, rest, pos);
            }
            if at + 1 != total || v16::any_below_3(least) {
                return None;
            }
            Some(total - 1)
        }
    }

    /// [`KeyBuf::encode`] for any byte string.
    #[inline(always)]
    fn encode_any(&mut self, wire: &[u8]) -> Result<Written, WireNameError> {
        if wire.len() > WIRE_NAME_MAX {
            return Err(WireNameError::TooLong);
        }
        // Forward: where each label starts.
        let mut labels = 0;
        let mut at = 0;
        loop {
            let Some(&n) = wire.get(at) else {
                return Err(WireNameError::Truncated);
            };
            let n = n as usize;
            if n == 0 {
                break;
            }
            if n > LABEL_MAX {
                return Err(WireNameError::BadLabel);
            }
            // A name of 255 octets has at most 127 labels. A 128th length
            // octet can only be the string's last octet (each label before
            // it took two or more), so its label runs past the end.
            if labels == LABELS_MAX {
                return Err(WireNameError::Truncated);
            }
            self.starts[labels].write(at as u8);
            labels += 1;
            at += 1 + n;
        }
        if at + 1 != wire.len() {
            return Err(WireNameError::Truncated);
        }

        // The name with a word of zeros after it, so that sixteen octets can
        // be loaded from any offset in it whatever is left of the label.
        let mut pad = [MaybeUninit::<u8>::uninit(); PAD];
        // SAFETY: `wire.len() <= WIRE_NAME_MAX`, so the name and the sixteen
        // zeros after it fit `PAD`; the source and `pad` do not overlap.
        unsafe {
            let dst = pad.as_mut_ptr().cast::<u8>();
            core::ptr::copy_nonoverlapping(wire.as_ptr(), dst, wire.len());
            dst.add(wire.len()).write_bytes(0, WORD);
        }
        let word_at = |at: usize| -> [u8; WORD] {
            debug_assert!(at < wire.len());
            // SAFETY: `at < wire.len()`, and `pad[..wire.len() + WORD]` was
            // initialised above, so these sixteen bytes are initialised and
            // in bounds.
            unsafe { pad.as_ptr().add(at).cast::<[u8; WORD]>().read() }
        };

        // Backward: the labels, rightmost first. Up to sixteen octets of a
        // label are loaded, folded to lower case and stored as one word,
        // with no branch on the label's length or content; the store runs
        // past the label and the next one overwrites the excess. An octet to
        // escape only sets `escaped`.
        let mut len = 0;
        let mut escaped = false;
        for i in (0..labels).rev() {
            // SAFETY: `i < labels`, and the forward pass wrote
            // `starts[..labels]`.
            let from = unsafe { self.starts[i].assume_init() } as usize + 1;
            let n = wire[from - 1] as usize;
            let mut done = 0;
            // Whole words of a label of 16 octets or more.
            while n - done >= WORD {
                let (folded, low) = fold_label(&word_at(from + done), WORD);
                escaped |= low;
                self.store(len + done, folded);
                done += WORD;
            }
            // `from + done < wire.len()`: the label is followed by at least
            // the root label.
            let (folded, low) = fold_label(&word_at(from + done), n - done);
            escaped |= low;
            self.store(len + done, folded);
            self.key[len + n].write(SEP);
            len += n + 1;
        }
        if escaped {
            return Ok(self.encode_escaped(wire, labels));
        }
        Ok(Written { len, labels })
    }

    /// Stores sixteen bytes at `key[at..]`.
    #[inline(always)]
    fn store(&mut self, at: usize, word: [u8; WORD]) {
        let dst = &mut self.key[at..at + WORD];
        // SAFETY: `dst` is exactly sixteen bytes of the buffer, borrowed
        // uniquely; the write initialises all of them.
        unsafe { dst.as_mut_ptr().cast::<[u8; WORD]>().write(word) }
    }

    /// The key of a name that holds an octet to escape, octet by octet.
    /// `starts[..labels]` is written.
    #[cold]
    #[inline(never)]
    fn encode_escaped(&mut self, wire: &[u8], labels: usize) -> Written {
        let mut len = 0;
        for i in (0..labels).rev() {
            // SAFETY: as in `encode`.
            let from = unsafe { self.starts[i].assume_init() } as usize + 1;
            let n = wire[from - 1] as usize;
            for &b in &wire[from..from + n] {
                if b > ESC {
                    self.key[len].write(b.to_ascii_lowercase());
                    len += 1;
                } else {
                    self.key[len].write(ESC);
                    self.key[len + 1].write(b + ESC);
                    len += 2;
                }
            }
            self.key[len].write(SEP);
            len += 1;
        }
        Written { len, labels }
    }

    /// Wire offset of label `i`, which `encode` has written.
    #[inline(always)]
    fn start(&self, i: usize) -> usize {
        // SAFETY: callers pass `i < labels` of a `Written` this buffer's
        // `encode` returned, and `encode` writes `starts[..labels]` in order
        // before it reads any of them or returns.
        unsafe { self.starts[i].assume_init() as usize }
    }

    /// The key `encode` wrote.
    #[inline(always)]
    fn bytes(&self, w: Written) -> &[u8] {
        // SAFETY: `w` came from this buffer's `encode`, which stored every
        // byte of `key[..w.len]` before it returned: each label's octets and
        // separator, in one word store per sixteen octets or octet by octet.
        // `w.len <= DNS_KEY_MAX` because a name of at most 255 octets yields
        // at most 2 key bytes per label octet and one per label.
        // `MaybeUninit<u8>` has `u8`'s layout.
        unsafe { core::slice::from_raw_parts(self.key.as_ptr().cast::<u8>(), w.len) }
    }
}

/// Writes the stored key of the wire name `wire` into `out` and returns its
/// length. See the [module docs](self) for the key's form.
///
/// # Errors
///
/// [`WireNameError`] when `wire` is not an absolute, uncompressed name.
pub fn encode_wire_name(wire: &[u8], out: &mut [u8; DNS_KEY_MAX]) -> Result<usize, WireNameError> {
    let mut buf = KeyBuf::new();
    let w = buf.encode(wire)?;
    out[..w.len].copy_from_slice(buf.bytes(w));
    Ok(w.len)
}

/// Writes the wire name whose stored key is `key` into `out` and returns its
/// length: the inverse of [`encode_wire_name`], up to the case it folds.
///
/// `key` is a key the map stores, so its labels fit a wire name. Only
/// `out[..length]` means anything afterwards.
///
/// The key holds the rightmost label first and the name the leftmost, so
/// the key is read from its end, a word at a time: a separator is the one
/// octet equal to `SEP`, and each one found closes the label before it.
/// With nothing escaped a label has the same octets in both forms, and the
/// name is written front to back with no second pass.
fn decode_key(key: &[u8], out: &mut [u8; WIRE_NAME_MAX]) -> usize {
    const ONES: u64 = u64::from_le_bytes([0x01; 8]);
    const LOW7: u64 = u64::from_le_bytes([0x7F; 8]);
    const TOP: u64 = u64::from_le_bytes([0x80; 8]);
    let len = key.len();
    debug_assert!(len == 0 || key[len - 1] == SEP);
    // `hi` is the separator that closes the label being looked for; `pos`
    // is where the next label goes in the name.
    let (mut hi, mut pos) = (len.wrapping_sub(1), 0);
    // The word holding the key's last octet.
    let mut base = len.saturating_sub(1) & !7;
    loop {
        let word = if base + 8 <= len {
            u64::from_le_bytes(*key[base..].first_chunk::<8>().expect("eight octets"))
        } else {
            // The key's last, partial word, zero-filled: zero is neither a
            // separator nor the escape.
            let mut w = [0u8; 8];
            w[..len - base].copy_from_slice(&key[base..]);
            u64::from_le_bytes(w)
        };
        let esc = word ^ (ESC as u64 * ONES);
        if esc.wrapping_sub(ONES) & !esc & TOP != 0 {
            return decode_key_escaped(key, out);
        }
        // Bit 7 of each lane that equals `SEP`, exactly.
        let x = word ^ ONES;
        let mut seps = !(((x & LOW7) + LOW7) | x | LOW7);
        while seps != 0 {
            let lane = 7 - (seps.leading_zeros() as usize >> 3);
            seps &= !(0x80u64 << (8 * lane));
            let at = base + lane;
            if at != hi {
                let label = &key[at + 1..hi];
                out[pos] = label.len() as u8;
                out[pos + 1..pos + 1 + label.len()].copy_from_slice(label);
                pos += 1 + label.len();
                hi = at;
            }
        }
        if base == 0 {
            break;
        }
        base -= 8;
    }
    if len != 0 {
        let label = &key[..hi];
        out[pos] = label.len() as u8;
        out[pos + 1..pos + 1 + label.len()].copy_from_slice(label);
        pos += 1 + label.len();
    }
    out[pos] = 0;
    pos + 1
}

/// [`decode_key`] for a key that holds an escaped octet: label by label,
/// octet by octet, from the name's end, then moved to the front.
#[cold]
#[inline(never)]
fn decode_key_escaped(key: &[u8], out: &mut [u8; WIRE_NAME_MAX]) -> usize {
    // The key holds the rightmost label first, so the name is written from
    // its end and moved to the front once its length is known.
    let mut pos = WIRE_NAME_MAX - 1;
    out[pos] = 0;
    let mut a = 0;
    while a < key.len() {
        let (mut b, mut pairs) = (a, 0);
        while key[b] != SEP {
            let step = 1 + usize::from(key[b] == ESC);
            pairs += step - 1;
            b += step;
        }
        let len = b - a - pairs;
        pos -= len;
        if pairs == 0 {
            out[pos..pos + len].copy_from_slice(&key[a..b]);
        } else {
            let (mut from, mut to) = (a, pos);
            while from < b {
                if key[from] == ESC {
                    out[to] = key[from + 1] - 2;
                    from += 2;
                } else {
                    out[to] = key[from];
                    from += 1;
                }
                to += 1;
            }
        }
        pos -= 1;
        out[pos] = len as u8;
        a = b + 1;
    }
    out.copy_within(pos.., 0);
    WIRE_NAME_MAX - pos
}

/// A map from domain names, given in wire form, to `u64` values.
///
/// See the [module docs](self) for the stored key and its order.
///
/// ```
/// use expanse_trie::dns::ExpanseDnsMap;
///
/// let mut zone = ExpanseDnsMap::new();
/// zone.insert(b"\x07example\x03com\0", 1).unwrap();
/// zone.insert(b"\x03www\x07example\x03com\0", 2).unwrap();
///
/// // Exact lookup folds case.
/// assert_eq!(zone.get(b"\x03WWW\x07Example\x03COM\0"), Some(2));
/// // The closest stored ancestor of a.b.example.com is example.com, which
/// // starts 4 octets into the name asked for.
/// assert_eq!(zone.closest_encloser(b"\x01a\x01b\x07example\x03com\0"), Some((4, 1)));
/// // The greatest name at or before mail.example.com in canonical order.
/// assert_eq!(zone.predecessor(b"\x04mail\x07example\x03com\0"), Some(1));
/// ```
#[derive(Default)]
pub struct ExpanseDnsMap {
    inner: DnsTrie,
}

impl ExpanseDnsMap {
    /// An empty map.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: DnsTrie::new(),
        }
    }

    /// Number of names.
    #[must_use]
    pub fn len(&self) -> u64 {
        self.inner.len()
    }

    /// Whether the map holds no name.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.inner.len() == 0
    }

    /// Heap bytes the map's nodes and blocks hold.
    #[must_use]
    pub fn mem_used(&self) -> usize {
        self.inner.mem_used()
    }

    /// Returns to the system allocator every page and block of the map's
    /// allocator that holds nothing live, and reports the bytes given back.
    ///
    /// The map takes memory from the system a 4 KiB page at a time, one page
    /// per block size, and keeps a page it has emptied. A zone of a few
    /// thousand names is spread over about twenty block sizes, some of which
    /// only the map's growth passed through, so after a build this gives back
    /// whole pages: [`mem_used`](Self::mem_used) does not change, what the
    /// process holds does. Nothing moves, and it costs a walk of the
    /// allocator's pages. Call it after a load or a burst of removals, not
    /// per update.
    ///
    /// ```
    /// use expanse_trie::dns::ExpanseDnsMap;
    ///
    /// let mut zone = ExpanseDnsMap::new();
    /// for i in 0..2_000u64 {
    ///     let host = format!("h{i}");
    ///     let mut name = vec![host.len() as u8];
    ///     name.extend_from_slice(host.as_bytes());
    ///     name.extend_from_slice(b"\x07example\x03com\0");
    ///     zone.insert(&name, i).unwrap();
    /// }
    /// let used = zone.mem_used();
    /// zone.shrink_to_fit();
    /// assert_eq!(zone.mem_used(), used);
    /// assert_eq!(zone.get(b"\x02h7\x07example\x03com\0"), Some(7));
    /// ```
    pub fn shrink_to_fit(&mut self) -> usize {
        self.inner.shrink_to_fit()
    }

    /// Stores `value` under `name` and returns the value it replaces.
    ///
    /// # Errors
    ///
    /// [`WireNameError`] when `name` is not an absolute, uncompressed wire
    /// name; nothing is stored.
    pub fn insert(&mut self, name: &[u8], value: u64) -> Result<Option<u64>, WireNameError> {
        let mut buf = KeyBuf::new();
        let w = buf.encode(name)?;
        Ok(self.inner.insert(buf.bytes(w), value))
    }

    /// Removes `name` and returns its value. A byte string that is not a
    /// wire name names nothing and removes nothing.
    pub fn remove(&mut self, name: &[u8]) -> Option<u64> {
        let mut buf = KeyBuf::new();
        let w = buf.encode(name).ok()?;
        self.inner.remove(buf.bytes(w))
    }

    /// The value stored under `name`. A byte string that is not a wire name
    /// names nothing, so the answer is `None`.
    #[must_use]
    #[inline]
    pub fn get(&self, name: &[u8]) -> Option<u64> {
        let mut buf = KeyBuf::new();
        let w = buf.encode(name).ok()?;
        self.inner.get(buf.bytes(w))
    }

    /// The closest stored ancestor of `name`, the name itself included, as
    /// `(offset, value)`: `&name[offset..]` is the ancestor's wire name and
    /// `value` what is stored under it. An offset of 0 is an exact match.
    ///
    /// One descent of the map records the node reached at each chunk of the
    /// key; the candidates, longest first, are then looked up in those nodes.
    /// No label is searched for from the root again.
    #[must_use]
    #[inline]
    pub fn closest_encloser(&self, name: &[u8]) -> Option<(usize, u64)> {
        let mut buf = KeyBuf::new();
        let w = buf.encode(name).ok()?;
        let Some((len, value)) = self.inner.longest_prefix(buf.bytes(w), SEP) else {
            // The root is an ancestor of every name, and its key is empty.
            return self.inner.get(&[]).map(|v| (name.len() - 1, v));
        };
        if len == w.len {
            return Some((0, value));
        }
        if w.len + 1 == name.len() {
            // Nothing was escaped, so a label takes as many octets in the key
            // as in the name and the prefix is the name's last `len` octets
            // before the root.
            return Some((name.len() - 1 - len, value));
        }
        // The prefix holds the rightmost labels: one separator each.
        let kept = buf.bytes(w)[..len].iter().filter(|&&b| b == SEP).count();
        let offset = if kept == 0 {
            name.len() - 1
        } else {
            buf.start(w.labels - kept)
        };
        Some((offset, value))
    }

    /// The value of the greatest stored name at or before `name` in canonical
    /// order (RFC 4034 §6.1), `name` itself included.
    #[must_use]
    #[inline]
    pub fn predecessor(&self, name: &[u8]) -> Option<u64> {
        let mut buf = KeyBuf::new();
        let w = buf.encode(name).ok()?;
        self.inner.at_or_before(buf.bytes(w))
    }

    /// [`predecessor`](Self::predecessor) with the name it found: writes the
    /// wire name of the greatest stored name at or before `name` to the
    /// front of `out` and returns its length and its value.
    ///
    /// The name is in the canonical form the map stores, ASCII letters in
    /// lower case (RFC 4034 §6.2), whatever case it was inserted in. It is
    /// rebuilt from what the lookup reads, so a caller answering a denial of
    /// existence keeps no table from values back to names.
    ///
    /// ```
    /// use expanse_trie::dns::{ExpanseDnsMap, WIRE_NAME_MAX};
    ///
    /// let mut zone = ExpanseDnsMap::new();
    /// zone.insert(b"\x07Example\x03com\0", 1).unwrap();
    /// let mut owner = [0u8; WIRE_NAME_MAX];
    /// let (len, value) = zone
    ///     .predecessor_name(b"\x04mail\x07example\x03com\0", &mut owner)
    ///     .unwrap();
    /// assert_eq!((&owner[..len], value), (&b"\x07example\x03com\0"[..], 1));
    /// ```
    #[must_use]
    #[inline]
    pub fn predecessor_name(
        &self,
        name: &[u8],
        out: &mut [u8; WIRE_NAME_MAX],
    ) -> Option<(usize, u64)> {
        let mut buf = KeyBuf::new();
        let w = buf.encode(name).ok()?;
        let mut key = [const { MaybeUninit::<u8>::uninit() }; KEY_OUT];
        let (len, value) = self.inner.key_at_or_before(buf.bytes(w), &mut key)?;
        // SAFETY: `key_at_or_before` wrote `key[..len]`, every byte of the
        // stored key it returns the length of; `MaybeUninit<u8>` has `u8`'s
        // layout.
        let key = unsafe { core::slice::from_raw_parts(key.as_ptr().cast::<u8>(), len) };
        Some((decode_key(key, out), value))
    }

    /// The first stored name in canonical order: writes its wire name to
    /// the front of `out` and returns its length and its value. `None` on an
    /// empty map.
    ///
    /// The root name sorts before every other name, so this is the root
    /// when it is stored. With [`successor_name`](Self::successor_name) it
    /// starts a walk of the map that needs no state but the last name seen.
    #[must_use]
    pub fn first_name(&self, out: &mut [u8; WIRE_NAME_MAX]) -> Option<(usize, u64)> {
        let mut key = [0u8; KEY_OUT];
        let (len, value) = self.inner.first_key(&mut key)?;
        Some((decode_key(&key[..len], out), value))
    }

    /// The least stored name strictly after `name` in canonical order
    /// (RFC 4034 §6.1): writes its wire name to the front of `out` and
    /// returns its length and its value. `None` when no stored name is
    /// after `name`, and when `name` is not a wire name.
    ///
    /// `name` need not be stored. This is the mirror of
    /// [`predecessor_name`](Self::predecessor_name), which includes `name`
    /// itself; the name written is in the same form, ASCII letters in lower
    /// case. For a stored `name` it is the next owner name of the zone, the
    /// "next domain name" of an NSEC record, short of the wrap from the last
    /// name back to the first, which is the caller's.
    ///
    /// Each call is a lookup from the root and keeps nothing between calls,
    /// so a walk by repeated calls may insert and remove between them: it
    /// visits every name after the one it holds that is stored when it gets
    /// there. [`for_each`](Self::for_each) visits the whole map with less
    /// work per name.
    ///
    /// ```
    /// use expanse_trie::dns::{ExpanseDnsMap, WIRE_NAME_MAX};
    ///
    /// let mut zone = ExpanseDnsMap::new();
    /// zone.insert(b"\x07example\x03com\0", 1).unwrap();
    /// zone.insert(b"\x03WWW\x07example\x03com\0", 2).unwrap();
    /// let mut next = [0u8; WIRE_NAME_MAX];
    /// let (len, value) = zone
    ///     .successor_name(b"\x04mail\x07example\x03com\0", &mut next)
    ///     .unwrap();
    /// assert_eq!((&next[..len], value), (&b"\x03www\x07example\x03com\0"[..], 2));
    /// assert_eq!(zone.successor_name(b"\x03www\x07example\x03com\0", &mut next), None);
    /// ```
    #[must_use]
    pub fn successor_name(
        &self,
        name: &[u8],
        out: &mut [u8; WIRE_NAME_MAX],
    ) -> Option<(usize, u64)> {
        let mut buf = KeyBuf::new();
        let w = buf.encode(name).ok()?;
        let mut key = [0u8; KEY_OUT];
        let (len, value) = self.inner.key_after(buf.bytes(w), &mut key)?;
        Some((decode_key(&key[..len], out), value))
    }

    /// Calls `f` with every stored name and its value, in canonical order
    /// (RFC 4034 §6.1).
    ///
    /// The name is a wire name in the form the map stores, ASCII letters in
    /// lower case, and the slice is valid for that call only. The map is
    /// borrowed for the whole walk, so `f` cannot change it; a walk that
    /// must is written with [`first_name`](Self::first_name) and
    /// [`successor_name`](Self::successor_name).
    ///
    /// ```
    /// use expanse_trie::dns::ExpanseDnsMap;
    ///
    /// let mut zone = ExpanseDnsMap::new();
    /// zone.insert(b"\x03www\x07example\x03com\0", 2).unwrap();
    /// zone.insert(b"\x07example\x03com\0", 1).unwrap();
    /// zone.insert(b"\x03org\0", 3).unwrap();
    /// let mut seen = Vec::new();
    /// zone.for_each(|name, value| seen.push((name.to_vec(), value)));
    /// assert_eq!(
    ///     seen,
    ///     [
    ///         (b"\x07example\x03com\0".to_vec(), 1),
    ///         (b"\x03www\x07example\x03com\0".to_vec(), 2),
    ///         (b"\x03org\0".to_vec(), 3),
    ///     ]
    /// );
    /// ```
    pub fn for_each(&self, mut f: impl FnMut(&[u8], u64)) {
        let mut name = [0u8; WIRE_NAME_MAX];
        self.inner.for_each(&mut |key: &[u8], value: u64| {
            let len = decode_key(key, &mut name);
            f(&name[..len], value);
        });
    }

    /// Removes every name and leaves an empty map that takes inserts as a
    /// new one does.
    ///
    /// The map's blocks and the pages its allocator would keep for reuse go
    /// back to the system allocator, as after
    /// [`shrink_to_fit`](Self::shrink_to_fit) on a map emptied by removals:
    /// [`mem_used`](Self::mem_used) reads 0 afterwards and a following
    /// `shrink_to_fit` finds nothing to give back. Unlike `Vec::clear`, it
    /// keeps no capacity, so a map refilled after `clear` takes its pages
    /// from the system again. It costs a walk of the whole map; dropping the
    /// map does the same walk and does not need a `clear` first.
    ///
    /// ```
    /// use expanse_trie::dns::ExpanseDnsMap;
    ///
    /// let mut zone = ExpanseDnsMap::new();
    /// zone.insert(b"\x07example\x03com\0", 1).unwrap();
    /// zone.clear();
    /// assert!(zone.is_empty());
    /// assert_eq!(zone.mem_used(), 0);
    /// assert_eq!(zone.get(b"\x07example\x03com\0"), None);
    /// zone.insert(b"\x07example\x03org\0", 2).unwrap();
    /// assert_eq!(zone.len(), 1);
    /// ```
    pub fn clear(&mut self) {
        self.inner.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cmp::Ordering;
    use std::collections::BTreeMap;
    use std::vec::Vec;

    /// Wire form of a dotted name whose labels are raw bytes.
    fn wire(labels: &[&[u8]]) -> Vec<u8> {
        let mut w = Vec::new();
        for l in labels {
            w.push(l.len() as u8);
            w.extend_from_slice(l);
        }
        w.push(0);
        w
    }

    fn labels_of(wire: &[u8]) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        let mut at = 0;
        while wire[at] != 0 {
            let n = wire[at] as usize;
            out.push(wire[at + 1..at + 1 + n].to_ascii_lowercase());
            at += 1 + n;
        }
        out
    }

    /// RFC 4034 §6.1, written from the text: compare labels from the
    /// rightmost, as lower-case octet strings; a name sorts before the names
    /// below it.
    fn canonical(a: &[u8], b: &[u8]) -> Ordering {
        let (la, lb) = (labels_of(a), labels_of(b));
        let mut ia = la.iter().rev();
        let mut ib = lb.iter().rev();
        loop {
            match (ia.next(), ib.next()) {
                (None, None) => return Ordering::Equal,
                (None, Some(_)) => return Ordering::Less,
                (Some(_), None) => return Ordering::Greater,
                (Some(x), Some(y)) => match x.cmp(y) {
                    Ordering::Equal => {}
                    other => return other,
                },
            }
        }
    }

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

    /// Names over a small alphabet that includes the escaped octets, the
    /// separator's value and both cases, so that order and escaping are
    /// exercised and names share ancestors.
    fn gen_name(rng: &mut XorShift) -> Vec<u8> {
        const ALPHABET: [u8; 9] = [0, 1, 2, 3, b'-', b'A', b'a', b'b', 0xFF];
        let mut labels: Vec<Vec<u8>> = Vec::new();
        for _ in 0..rng.next() % 5 {
            // Mostly short labels, so names share ancestors; some long ones,
            // so labels span several words and end at every offset in one.
            let len = if rng.next().is_multiple_of(8) {
                1 + (rng.next() % 20) as usize
            } else {
                1 + (rng.next() % 3) as usize
            };
            labels.push(
                (0..len)
                    .map(|_| ALPHABET[(rng.next() % 9) as usize])
                    .collect(),
            );
        }
        let refs: Vec<&[u8]> = labels.iter().map(Vec::as_slice).collect();
        wire(&refs)
    }

    /// `decode_key` is the inverse of the encoder on names of every length,
    /// with and without octets the key escapes: both of its paths, labels
    /// that end at every offset in a word, and names up to the longest.
    #[test]
    fn decode_key_inverts_the_encoder() {
        let mut rng = XorShift(0xDEC0_DE5E_ED01 | 1);
        let (mut plain, mut escaped, mut long) = (0, 0, 0);
        for round in 0u32..(if cfg!(miri) { 200 } else { 20_000 }) {
            // Every fourth name draws from an alphabet with escaped octets.
            let alphabet: &[u8] = if round.is_multiple_of(4) {
                &[0, 1, 2, 3, b'a', 0xFF]
            } else {
                b"abcxyz0189-_\x03\x7f\xfe"
            };
            let mut labels: Vec<Vec<u8>> = Vec::new();
            let mut room = WIRE_NAME_MAX - 1;
            for _ in 0..rng.next() % 9 {
                let len =
                    1 + (rng.next() % if rng.next().is_multiple_of(5) { 63 } else { 12 }) as usize;
                if len + 1 > room {
                    break;
                }
                room -= len + 1;
                labels.push(
                    (0..len)
                        .map(|_| alphabet[(rng.next() % alphabet.len() as u64) as usize])
                        .collect(),
                );
            }
            let refs: Vec<&[u8]> = labels.iter().map(Vec::as_slice).collect();
            let name = wire(&refs);
            let mut key = [0u8; DNS_KEY_MAX];
            let klen = encode_wire_name(&name, &mut key).unwrap();
            let mut out = [0xEEu8; WIRE_NAME_MAX];
            let len = decode_key(&key[..klen], &mut out);
            assert_eq!(&out[..len], &name[..], "{name:?}");
            if key[..klen].contains(&ESC) {
                escaped += 1;
            } else {
                plain += 1;
                long += usize::from(klen > 64);
            }
        }
        assert!(
            plain > 0 && escaped > 0 && long > 0,
            "{plain} {escaped} {long}"
        );
    }

    /// The longest name, ending in one-octet labels, and a one-label name:
    /// the name buffer filled to its last octet and a key that ends inside
    /// its first word. The keys are exact-size heap copies, so that a read
    /// past one is a read past an allocation for the sanitizer lanes.
    #[test]
    fn decode_key_fills_the_name_buffer_exactly() {
        let long = [b'x'; LABEL_MAX];
        let mut labels: Vec<&[u8]> = vec![&long, &long, &long];
        labels.extend(core::iter::repeat_n(&b"y"[..], 31));
        let name = wire(&labels);
        assert_eq!(name.len(), WIRE_NAME_MAX);
        let mut key = [0u8; DNS_KEY_MAX];
        let klen = encode_wire_name(&name, &mut key).unwrap();
        let exact = key[..klen].to_vec().into_boxed_slice();
        let mut out = [0xEEu8; WIRE_NAME_MAX];
        assert_eq!(decode_key(&exact, &mut out), WIRE_NAME_MAX);
        assert_eq!(out, name[..]);

        // A short name: its only label ends the key.
        let name = wire(&[b"abc"]);
        let klen = encode_wire_name(&name, &mut key).unwrap();
        let exact = key[..klen].to_vec().into_boxed_slice();
        let len = decode_key(&exact, &mut out);
        assert_eq!(&out[..len], &name[..]);
    }

    #[test]
    fn key_form_is_the_documented_one() {
        let mut out = [0u8; DNS_KEY_MAX];
        let n = encode_wire_name(b"\x03WwW\x07example\x03com\0", &mut out).unwrap();
        assert_eq!(&out[..n], b"com\x01example\x01www\x01");
        let n = encode_wire_name(&wire(&[&[0, 1, 2, 3]]), &mut out).unwrap();
        assert_eq!(&out[..n], &[2, 2, 2, 3, 2, 4, 3, 1]);
        assert_eq!(encode_wire_name(b"\0", &mut out), Ok(0));
    }

    #[test]
    fn word_copy_matches_the_octet_rule() {
        // Every octet value at every lane, alone in a label and as the last
        // octet of labels of every length up to three words.
        let mut out = [0u8; DNS_KEY_MAX];
        for len in 1..=24usize {
            for b in 0..=255u8 {
                let mut label = vec![b'M'; len];
                label[len - 1] = b;
                let w = wire(&[&label, b"Tail"]);
                let n = encode_wire_name(&w, &mut out).unwrap();
                let mut want = b"tail\x01".to_vec();
                for &o in &label {
                    if o > ESC {
                        want.push(o.to_ascii_lowercase());
                    } else {
                        want.extend_from_slice(&[ESC, o + ESC]);
                    }
                }
                want.push(SEP);
                assert_eq!(&out[..n], want.as_slice(), "len {len}, octet {b}");
            }
        }
        // Names shorter than a word.
        let n = encode_wire_name(b"\x01A\x02Bc\0", &mut out).unwrap();
        assert_eq!(&out[..n], b"bc\x01a\x01");
    }

    /// The vector form of `fold_label` on this target against the integer
    /// form, on every octet value in every lane and on random words, for
    /// every `rest`.
    #[test]
    fn fold_label_matches_the_portable_form() {
        let mut rng = XorShift(0xF01D_1ABE_5EED | 1);
        let check = |src: [u8; WORD]| {
            for rest in 0..=WORD {
                let (want, want_low) = fold_label_portable(&src, rest);
                let (got, got_low) = fold_label(&src, rest);
                assert_eq!(got, want, "{src:?}");
                assert_eq!(got_low, want_low, "{src:?}, rest {rest}");
                for (i, (&f, &o)) in want.iter().zip(&src).enumerate() {
                    assert_eq!(f, o.to_ascii_lowercase(), "lane {i} of {src:?}");
                }
                assert_eq!(want_low, src[..rest].iter().any(|&b| b < 3));
            }
        };
        for lane in 0..WORD {
            for b in 0..=255u8 {
                let mut src = [b'q'; WORD];
                src[lane] = b;
                check(src);
            }
        }
        for _ in 0..(if cfg!(miri) { 50 } else { 20_000 }) {
            let (a, b) = (rng.next().to_le_bytes(), rng.next().to_le_bytes());
            let mut src = [0u8; WORD];
            src[..8].copy_from_slice(&a);
            src[8..].copy_from_slice(&b);
            // Thin the low octets out so that words with none below 3 occur.
            if rng.next().is_multiple_of(2) {
                for o in &mut src {
                    *o |= 4;
                }
            }
            check(src);
        }
    }

    /// Names of every length, cut into labels at random, against the octet
    /// rule. Where the shuffle path is compiled this is its test: every
    /// length, every label boundary, labels on both sides of sixteen octets,
    /// and octets that send it to the general path.
    #[test]
    fn names_of_every_shape_match_the_octet_rule() {
        let mut rng = XorShift(0x5EED_0F1A_BE15 | 1);
        let mut out = [0u8; DNS_KEY_MAX];
        let mut seen = [false; WIRE_NAME_MAX + 1];
        for round in 0..(if cfg!(miri) { 300 } else { 200_000 }) {
            // Three names in four are short, where the loads overlap or are
            // shifted; the fourth runs up to the longest name.
            let long = round % 4 == 3;
            let budget = 1 + (rng.next() % if long { 253 } else { 44 }) as usize;
            let mut labels: Vec<Vec<u8>> = Vec::new();
            let mut used = 0;
            while used < budget {
                let room = (budget - used).min(if long { LABEL_MAX } else { 20 });
                let len = 1 + (rng.next() % room as u64) as usize;
                // One name in eight holds octets the key escapes; the others
                // draw from every other octet value, upper case included.
                let floor = if round % 8 == 0 { 0u64 } else { 3 };
                labels.push(
                    (0..len)
                        .map(|_| (floor + rng.next() % (256 - floor)) as u8)
                        .collect(),
                );
                used += len + 1;
            }
            let refs: Vec<&[u8]> = labels.iter().map(Vec::as_slice).collect();
            let w = wire(&refs);
            if w.len() > WIRE_NAME_MAX {
                continue;
            }
            seen[w.len()] = true;
            let mut want = Vec::new();
            for l in labels.iter().rev() {
                for &o in l {
                    if o > ESC {
                        want.push(o.to_ascii_lowercase());
                    } else {
                        want.extend_from_slice(&[ESC, o + ESC]);
                    }
                }
                want.push(SEP);
            }
            let n = encode_wire_name(&w, &mut out).unwrap();
            assert_eq!(&out[..n], want.as_slice(), "name {w:?}");
            // A name cut short, or with a byte after its root, is refused.
            assert!(encode_wire_name(&w[..w.len() - 1], &mut out).is_err());
            let mut long = w.clone();
            long.push(0);
            assert!(encode_wire_name(&long, &mut out).is_err());
        }
        if !cfg!(miri) {
            assert!(
                seen[3..=WIRE_NAME_MAX].iter().all(|&s| s),
                "a length was never drawn"
            );
        }
    }

    #[test]
    fn malformed_names_are_refused() {
        let mut out = [0u8; DNS_KEY_MAX];
        for (bad, why) in [
            (&b""[..], WireNameError::Truncated),
            (b"\x03com", WireNameError::Truncated),
            (b"\x03co", WireNameError::Truncated),
            (b"\x03com\0\0", WireNameError::Truncated),
            (b"\x40com\0", WireNameError::BadLabel),
            (b"\xC0\x0C", WireNameError::BadLabel),
        ] {
            assert_eq!(encode_wire_name(bad, &mut out), Err(why), "{bad:?}");
        }
        let long = [1u8; 256];
        assert_eq!(
            encode_wire_name(&long, &mut out),
            Err(WireNameError::TooLong)
        );

        // The longest name, and the name with the most labels, both fit.
        let mut most = Vec::new();
        for _ in 0..127 {
            most.extend_from_slice(&[1, 0]);
        }
        most.push(0);
        assert_eq!(most.len(), WIRE_NAME_MAX);
        assert_eq!(encode_wire_name(&most, &mut out), Ok(127 * 3));
        let mut zone = ExpanseDnsMap::new();
        assert_eq!(zone.insert(&most, 5), Ok(None));
        assert_eq!(zone.get(&most), Some(5));
        assert_eq!(zone.insert(b"\x40", 1), Err(WireNameError::BadLabel));
        assert_eq!(zone.get(b"\x40"), None);
        assert_eq!(zone.len(), 1);
    }

    /// 255 octets holding 127 one-octet labels and then a 128th length
    /// octet in place of the root: one label more than a wire name can
    /// hold, and a label that runs past the end. It is refused as
    /// truncated, never indexed past the label table (found by the
    /// `dnsmap_ops` fuzz target).
    #[test]
    fn a_128th_label_is_truncated_not_out_of_bounds() {
        let mut over = Vec::new();
        for _ in 0..127 {
            over.extend_from_slice(b"\x01a");
        }
        over.push(1);
        assert_eq!(over.len(), WIRE_NAME_MAX);
        let mut out = [0u8; DNS_KEY_MAX];
        assert_eq!(
            encode_wire_name(&over, &mut out),
            Err(WireNameError::Truncated)
        );
        let mut zone = ExpanseDnsMap::new();
        assert_eq!(zone.insert(&over, 1), Err(WireNameError::Truncated));
        assert_eq!(zone.get(&over), None);
        assert_eq!(zone.remove(&over), None);
        assert_eq!(zone.closest_encloser(&over), None);
        assert_eq!(zone.predecessor(&over), None);
        let mut name = [0u8; WIRE_NAME_MAX];
        assert_eq!(zone.successor_name(&over, &mut name), None);
        assert!(zone.is_empty());
    }

    #[test]
    fn agrees_with_a_model_in_canonical_order() {
        let mut rng = XorShift(0x0D05_AA17_5EED | 1);
        let n = if cfg!(miri) { 150 } else { 4_000 };
        let mut zone = ExpanseDnsMap::new();
        // The model is keyed by the lower-case labels, rightmost first, whose
        // derived order is the canonical one (checked against `canonical`).
        let mut model: BTreeMap<Vec<Vec<u8>>, u64> = BTreeMap::new();
        let model_key = |w: &[u8]| -> Vec<Vec<u8>> { labels_of(w).into_iter().rev().collect() };
        let mut names = Vec::new();
        for i in 0..n {
            let w = gen_name(&mut rng);
            assert_eq!(
                zone.insert(&w, i).unwrap(),
                model.insert(model_key(&w), i),
                "{w:?}"
            );
            names.push(w);
        }
        assert_eq!(zone.len(), model.len() as u64);
        for pair in names.windows(2).take(500) {
            assert_eq!(
                model_key(&pair[0]).cmp(&model_key(&pair[1])),
                canonical(&pair[0], &pair[1])
            );
        }

        let (mut ancestors, mut named) = (0, 0);
        for _ in 0..(if cfg!(miri) { 300 } else { 20_000 }) {
            let probe = gen_name(&mut rng);
            let key = model_key(&probe);
            assert_eq!(zone.get(&probe), model.get(&key).copied(), "{probe:?}");
            assert_eq!(
                zone.predecessor(&probe),
                model.range(..=key.clone()).next_back().map(|(_, v)| *v),
                "{probe:?}"
            );
            // The same answer with its name: the model's key, leftmost
            // label first, as a wire name.
            let mut owner = [0u8; WIRE_NAME_MAX];
            let got = zone
                .predecessor_name(&probe, &mut owner)
                .map(|(len, v)| (owner[..len].to_vec(), v));
            let want = model.range(..=key.clone()).next_back().map(|(k, v)| {
                let labels: Vec<&[u8]> = k.iter().rev().map(Vec::as_slice).collect();
                (wire(&labels), *v)
            });
            assert_eq!(got, want, "{probe:?}");
            named += usize::from(matches!(&want, Some((w, _)) if w.len() > 9));
            // The closest encloser: the longest run of rightmost labels stored.
            let want = (0..=key.len()).rev().find_map(|kept| {
                model.get(&key[..kept]).map(|v| {
                    let dropped = key.len() - kept;
                    let offset: usize = labels_of(&probe)[..dropped]
                        .iter()
                        .map(|l| l.len() + 1)
                        .sum();
                    (offset, *v)
                })
            });
            assert_eq!(zone.closest_encloser(&probe), want, "{probe:?}");
            ancestors += usize::from(matches!(want, Some((o, _)) if o > 0));
        }
        assert!(ancestors > 0, "no probe had a proper ancestor");
        assert!(named > 0, "no predecessor's key went past its first chunk");

        for w in &names {
            let key = model_key(w);
            assert_eq!(zone.remove(w), model.remove(&key));
        }
        assert!(zone.is_empty());
    }

    /// The model of the ordered tests: lower-case labels, rightmost first,
    /// whose derived order is the canonical one. It is computed from the
    /// wire name alone, not through the encoder.
    type Model = BTreeMap<Vec<Vec<u8>>, u64>;

    fn model_key(w: &[u8]) -> Vec<Vec<u8>> {
        labels_of(w).into_iter().rev().collect()
    }

    /// The wire name of a model key, which is in lower case.
    fn model_wire(key: &[Vec<u8>]) -> Vec<u8> {
        let labels: Vec<&[u8]> = key.iter().rev().map(Vec::as_slice).collect();
        wire(&labels)
    }

    fn model_after(model: &Model, w: &[u8]) -> Option<(Vec<u8>, u64)> {
        use core::ops::Bound::{Excluded, Unbounded};
        model
            .range((Excluded(model_key(w)), Unbounded))
            .next()
            .map(|(k, v)| (model_wire(k), *v))
    }

    fn successor(zone: &ExpanseDnsMap, w: &[u8]) -> Option<(Vec<u8>, u64)> {
        let mut out = [0xEEu8; WIRE_NAME_MAX];
        zone.successor_name(w, &mut out)
            .map(|(len, v)| (out[..len].to_vec(), v))
    }

    fn first(zone: &ExpanseDnsMap) -> Option<(Vec<u8>, u64)> {
        let mut out = [0xEEu8; WIRE_NAME_MAX];
        zone.first_name(&mut out)
            .map(|(len, v)| (out[..len].to_vec(), v))
    }

    fn traversal(zone: &ExpanseDnsMap) -> Vec<(Vec<u8>, u64)> {
        let mut seen = Vec::new();
        zone.for_each(|name, value| seen.push((name.to_vec(), value)));
        seen
    }

    fn model_traversal(model: &Model) -> Vec<(Vec<u8>, u64)> {
        model.iter().map(|(k, v)| (model_wire(k), *v)).collect()
    }

    /// The whole map by `first_name` and repeated `successor_name`.
    fn walk(zone: &ExpanseDnsMap) -> Vec<(Vec<u8>, u64)> {
        let mut seen = Vec::new();
        let mut at = first(zone);
        while let Some((name, value)) = at {
            at = successor(zone, &name);
            seen.push((name, value));
        }
        seen
    }

    /// Names of the shapes the trie stores differently: more siblings under
    /// one parent than a leaf block holds, at two depths; names of 255
    /// octets, with and without octets the key writes as two; 63-octet
    /// labels; labels of the octets `0x00..=0x02`; labels of `0xFF`, whose
    /// chunk is the greatest a node can hold; upper-case spellings.
    fn shaped_names() -> Vec<Vec<u8>> {
        let mut names = Vec::new();
        for i in 0..40u32 {
            let host = std::format!("{}{i:02}", if i % 2 == 0 { "h" } else { "H" });
            names.push(wire(&[host.as_bytes(), b"Example", b"com"]));
            names.push(wire(&[
                host.as_bytes(),
                b"deep",
                b"zone",
                b"example",
                b"COM",
            ]));
            // Siblings that differ in their first octet under a short parent.
            names.push(wire(&[
                &[b'a' + (i % 26) as u8, b'0' + (i / 26) as u8],
                b"io",
            ]));
        }
        names.push(wire(&[b"example", b"com"]));
        names.push(wire(&[b"com"]));
        let (x, y, z) = ([b'x'; LABEL_MAX], [b'Y'; LABEL_MAX], [b'z'; 61]);
        // 255 octets: three 63-octet labels and one of 61.
        for last in *b"aBc" {
            let mut tail = z;
            tail[60] = last;
            names.push(wire(&[&tail, &x, &y, &x]));
            names.push(wire(&[&x, &y, &x, &tail]));
        }
        names.push(wire(&[&x]));
        names.push(wire(&[&x, &y]));
        // 255 octets, every label octet one the key writes as two: a key of
        // the greatest length, held by a chain of nodes.
        let (e0, e1, e2) = ([0u8; LABEL_MAX], [1u8; LABEL_MAX], [2u8; LABEL_MAX]);
        for last in 0..=3u8 {
            let mut tail = [last; 61];
            tail[0] = 2;
            names.push(wire(&[&tail, &e0, &e1, &e2]));
            names.push(wire(&[&e2, &e1, &e0, &tail]));
        }
        for label in [
            &[0u8][..],
            &[1],
            &[2],
            &[3],
            &[0, 0],
            &[1, 1],
            &[2, 2],
            &[2, 3],
            &[0, 1, 2, 3, 0, 1, 2, 3, 0],
        ] {
            names.push(wire(&[label]));
            names.push(wire(&[label, b"example", b"com"]));
            names.push(wire(&[b"www", label]));
        }
        let ff = [0xFFu8; 16];
        names.push(wire(&[&ff[..8]]));
        names.push(wire(&[&ff[..7]]));
        names.push(wire(&[b"a", &ff[..8]]));
        names.push(wire(&[&ff[..8], &ff[..8]]));
        names.push(wire(&[&ff]));
        for name in &names {
            assert!(name.len() <= WIRE_NAME_MAX);
        }
        assert!(names.iter().any(|n| n.len() == WIRE_NAME_MAX));
        names
    }

    /// A zone and its model: the shaped names, then `random` generated ones.
    fn build_zone(seed: u64, random: usize, root: bool) -> (ExpanseDnsMap, Model, Vec<Vec<u8>>) {
        let mut rng = XorShift(seed | 1);
        let mut names = shaped_names();
        if root {
            names.push(wire(&[]));
        }
        let want = names.len() + random;
        while names.len() < want {
            let w = gen_name(&mut rng);
            if root || w.len() > 1 {
                names.push(w);
            }
        }
        let mut zone = ExpanseDnsMap::new();
        let mut model = Model::new();
        for (i, w) in names.iter().enumerate() {
            assert_eq!(
                zone.insert(w, i as u64).unwrap(),
                model.insert(model_key(w), i as u64),
                "{w:?}"
            );
        }
        assert_eq!(zone.len(), model.len() as u64);
        (zone, model, names)
    }

    /// `for_each` yields the model's sequence, names in lower case; the walk
    /// by `first_name` and `successor_name` yields the same; and
    /// `successor_name` is the model's strictly-greater neighbour for stored
    /// names in either case, absent names, the root, and names after every
    /// stored one, on a zone that holds the root and on one that does not.
    #[test]
    fn traversal_and_successor_agree_with_a_model() {
        let random = if cfg!(miri) { 60 } else { 3_000 };
        for root in [true, false] {
            let (zone, model, names) = build_zone(0x7EA5_0FD0_5EED, random, root);
            let want = model_traversal(&model);
            assert_eq!(traversal(&zone), want);
            assert_eq!(walk(&zone), want);
            assert_eq!(first(&zone), want.first().cloned());
            assert!(
                want.iter()
                    .all(|(n, _)| !n.iter().any(u8::is_ascii_uppercase))
            );
            assert_eq!(want.first().is_some_and(|(n, _)| n == b"\0"), root);

            // The root is before every other name: its successor is the
            // first name that is not the root, stored or not.
            let after_root = want.iter().find(|(n, _)| n != b"\0").cloned();
            assert_eq!(successor(&zone, b"\0"), after_root);

            let mut rng = XorShift(0x5CC5_50A1_5EED | 1);
            let (mut absent, mut ends) = (0, 0);
            let probes = if cfg!(miri) { 150 } else { 20_000 };
            let stored = names.iter().cloned();
            let drawn = (0..probes).map(|_| gen_name(&mut rng));
            for probe in stored.chain(drawn) {
                let want = model_after(&model, &probe);
                assert_eq!(successor(&zone, &probe), want, "{probe:?}");
                let upper = probe.to_ascii_uppercase();
                assert_eq!(successor(&zone, &upper), want, "{upper:?}");
                absent += usize::from(!model.contains_key(&model_key(&probe)));
                ends += usize::from(want.is_none());
            }
            assert!(absent > 0, "no probe was absent");
            assert!(ends > 0, "no probe was the last name");

            // After every stored name: the greatest label there is, at the
            // top and below the last stored name.
            let top = [0xFFu8; LABEL_MAX];
            let last = &want.last().expect("a populated zone").0;
            for probe in [wire(&[&top, &top]), wire(&[&top, &top, &top])] {
                assert!(canonical(&probe, last) == Ordering::Greater);
                assert_eq!(successor(&zone, &probe), None);
            }
            // Not a wire name: it names nothing.
            assert_eq!(successor(&zone, b"\x03co"), None);
        }
    }

    /// A walk by `successor_name` holds no position in the map, so names
    /// may be removed under it: the name it stands on, and names ahead of
    /// it. Each step is the model's answer after the same removals. The walk
    /// ends with the map emptied by those removals and the ones that follow,
    /// where every traversal is empty.
    #[test]
    fn a_successor_walk_survives_removals() {
        let random = if cfg!(miri) { 40 } else { 1_500 };
        let (mut zone, mut model, names) = build_zone(0x0A1C_DE1E_5EED, random, true);
        let mut at = first(&zone).expect("a populated zone");
        assert_eq!(Some(&at), model_traversal(&model).first());
        let (mut steps, mut ahead) = (0usize, 0usize);
        loop {
            match steps % 3 {
                0 => {
                    assert_eq!(zone.remove(&at.0), model.remove(&model_key(&at.0)));
                }
                1 => {
                    if let Some((next, value)) = model_after(&model, &at.0) {
                        assert_eq!(zone.remove(&next), Some(value));
                        model.remove(&model_key(&next));
                        ahead += 1;
                    }
                }
                _ => {}
            }
            steps += 1;
            let want = model_after(&model, &at.0);
            let got = successor(&zone, &at.0);
            assert_eq!(got, want, "after {:?}", at.0);
            match got {
                Some(next) => at = next,
                None => break,
            }
        }
        assert!(ahead > 10, "{ahead} names were removed ahead of the walk");
        assert_eq!(zone.len(), model.len() as u64);
        assert!(!zone.is_empty());
        assert_eq!(traversal(&zone), model_traversal(&model));
        assert_eq!(walk(&zone), model_traversal(&model));

        for w in &names {
            assert_eq!(zone.remove(w), model.remove(&model_key(w)));
        }
        assert!(zone.is_empty());
        assert_eq!(first(&zone), None);
        assert!(traversal(&zone).is_empty());
        for w in names.iter().take(50) {
            assert_eq!(successor(&zone, w), None);
        }
        assert_eq!(successor(&zone, b"\0"), None);
    }

    /// `clear` leaves an empty map: no name, no former name found, nothing
    /// to walk, `mem_used` 0, and nothing left for `shrink_to_fit` to give
    /// back, which is what tells it from a map emptied by removals. The map
    /// then takes the same names again and reads as the model does.
    #[test]
    fn clear_empties_the_map_and_returns_its_pages() {
        let random = if cfg!(miri) { 40 } else { 1_500 };
        let (mut zone, model, names) = build_zone(0xC1EA_4ED0_5EED, random, true);
        assert!(zone.mem_used() > 0);
        zone.clear();
        assert_eq!((zone.len(), zone.is_empty()), (0, true));
        assert_eq!(zone.mem_used(), 0);
        assert_eq!(zone.shrink_to_fit(), 0, "`clear` kept pages for reuse");
        for w in &names {
            assert_eq!(zone.get(w), None, "{w:?}");
            assert_eq!(zone.predecessor(w), None);
            assert_eq!(zone.closest_encloser(w), None);
        }
        assert_eq!(first(&zone), None);
        assert!(traversal(&zone).is_empty());
        assert_eq!(successor(&zone, b"\0"), None);
        assert_eq!(zone.remove(&names[0]), None);

        // An empty map clears to an empty map.
        zone.clear();
        assert_eq!((zone.len(), zone.mem_used()), (0, 0));

        for (i, w) in names.iter().enumerate() {
            zone.insert(w, i as u64).unwrap();
        }
        assert_eq!(zone.len(), model.len() as u64);
        assert_eq!(traversal(&zone), model_traversal(&model));
        for w in &names {
            assert_eq!(zone.get(w), model.get(&model_key(w)).copied());
        }

        // The control for the assertion above: a map emptied by removals
        // keeps its pages until it is asked for them. Miri's allocator
        // carves no pages, so there the release has nothing to report.
        for w in &names {
            zone.remove(w);
        }
        assert_eq!((zone.len(), zone.mem_used()), (0, 0));
        let kept = zone.shrink_to_fit();
        assert!(cfg!(miri) || kept > 0, "removals kept no page: {kept}");
    }

    /// Dropping a cleared map, and a map cleared and filled again, frees
    /// every block: the trie's `Drop` asserts its allocator is empty, and
    /// the sanitizer and Miri lanes see a block that is not returned.
    #[test]
    fn a_cleared_map_drops_clean() {
        let random = if cfg!(miri) { 20 } else { 500 };
        let (mut zone, _, names) = build_zone(0xD40B_C1EA_5EED, random, true);
        zone.clear();
        drop(zone);

        let (mut zone, _, _) = build_zone(0xD40B_C1EA_5EED, random, false);
        zone.clear();
        for (i, w) in names.iter().enumerate().take(names.len() / 2) {
            zone.insert(w, i as u64).unwrap();
        }
        assert!(!zone.is_empty() && zone.mem_used() > 0);
        drop(zone);
    }
}
