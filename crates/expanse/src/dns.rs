//! A map keyed by domain names in wire form.
//!
//! [`ExpanseDnsMap`] stores a `u64` under each name and answers the three
//! lookups a name index is asked for: the name itself, the closest stored
//! ancestor of a name, and the greatest stored name at or before a name in
//! canonical order.
//!
//! # Stored key
//!
//! A name arrives as an absolute, uncompressed wire name: each label behind
//! its length octet, leftmost label first, closed by the root label. It is
//! stored in an [`ExpanseStrMap`] under one key, written in a single pass
//! ([`encode_wire_name`]):
//!
//! - labels in reverse order, so that a name's ancestors are prefixes of it;
//! - ASCII letters folded to lower case;
//! - each label followed by the separator `0x01`;
//! - a label octet in `0x00..=0x02` written as the pair `0x02, octet + 2`.
//!
//! The key holds no `0x00`, which the string map requires, and `0x01` occurs
//! in it only as a separator. Byte order of the keys is the canonical name
//! order of RFC 4034 §6.1: labels compared from the rightmost, as lower-case
//! octet strings, a name before the names below it. The root name is the
//! empty key.
//!
//! The lookups take the wire name and encode it into a buffer on the stack,
//! so a caller holds nothing but the name it received.

use crate::strmap::{ExpanseStrMap, NulFreeStr};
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
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    {
        fold_label_sse2(src, rest)
    }
    #[cfg(all(target_arch = "aarch64", not(miri)))]
    {
        fold_label_neon(src, rest)
    }
    #[cfg(any(miri, not(any(target_arch = "x86_64", target_arch = "aarch64"))))]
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
        any(target_arch = "x86_64", target_arch = "aarch64")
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

#[cfg(all(target_arch = "x86_64", not(miri)))]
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
struct KeyBuf {
    /// The key is `key[..len]`.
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
            // A name of 255 octets has at most 127 labels, so this is in bounds.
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

    #[inline(always)]
    fn key(&self, w: Written) -> &NulFreeStr {
        // SAFETY: `encode` writes no 0x00: a label octet below 0x03 becomes
        // the pair (0x02, octet + 2), every other octet is copied or folded
        // to lower case, and the separator is 0x01.
        unsafe { NulFreeStr::new_unchecked(self.bytes(w)) }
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
    inner: ExpanseStrMap,
}

impl ExpanseDnsMap {
    /// An empty map.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: ExpanseStrMap::new(),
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

    /// Heap bytes the map's nodes hold.
    #[must_use]
    pub fn mem_used(&self) -> usize {
        self.inner.mem_used()
    }

    /// The string map the names are stored in, under the key of the
    /// [module docs](self).
    #[must_use]
    pub fn as_inner(&self) -> &ExpanseStrMap {
        &self.inner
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
        Ok(self.inner.insert(buf.key(w), value))
    }

    /// Removes `name` and returns its value. A byte string that is not a
    /// wire name names nothing and removes nothing.
    pub fn remove(&mut self, name: &[u8]) -> Option<u64> {
        let mut buf = KeyBuf::new();
        let w = buf.encode(name).ok()?;
        self.inner.remove(buf.key(w))
    }

    /// The value stored under `name`. A byte string that is not a wire name
    /// names nothing, so the answer is `None`.
    #[must_use]
    #[inline]
    pub fn get(&self, name: &[u8]) -> Option<u64> {
        let mut buf = KeyBuf::new();
        let w = buf.encode(name).ok()?;
        self.inner.get(buf.key(w))
    }

    /// The closest stored ancestor of `name`, the name itself included, as
    /// `(offset, value)`: `&name[offset..]` is the ancestor's wire name and
    /// `value` what is stored under it. An offset of 0 is an exact match.
    ///
    /// One descent of the map, whatever the number of labels
    /// ([`ExpanseStrMap::get_longest_prefix`]).
    #[must_use]
    #[inline]
    pub fn closest_encloser(&self, name: &[u8]) -> Option<(usize, u64)> {
        let mut buf = KeyBuf::new();
        let w = buf.encode(name).ok()?;
        let Some((len, value)) = self.inner.get_longest_prefix(buf.key(w), SEP) else {
            // The root is an ancestor of every name, and its key is empty.
            // SAFETY: the empty string holds no NUL.
            let root = unsafe { NulFreeStr::new_unchecked(&[]) };
            return self.inner.get(root).map(|v| (name.len() - 1, v));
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
        self.inner.prev_at_or_before_value(buf.key(w))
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

        let mut ancestors = 0;
        for _ in 0..(if cfg!(miri) { 300 } else { 20_000 }) {
            let probe = gen_name(&mut rng);
            let key = model_key(&probe);
            assert_eq!(zone.get(&probe), model.get(&key).copied(), "{probe:?}");
            assert_eq!(
                zone.predecessor(&probe),
                model.range(..=key.clone()).next_back().map(|(_, v)| *v),
                "{probe:?}"
            );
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

        for w in &names {
            let key = model_key(w);
            assert_eq!(zone.remove(w), model.remove(&key));
        }
        assert!(zone.is_empty());
    }
}
