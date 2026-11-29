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

/// A stored key and where each label of its name ended up.
struct Encoded {
    /// The key is `key[..len]`; nothing past `len` is initialised, so that a
    /// lookup does not pay for clearing a buffer sized for the longest name.
    key: [MaybeUninit<u8>; DNS_KEY_MAX],
    len: usize,
    /// Offset in the wire name of each label, leftmost first.
    starts: [u8; LABELS_MAX],
    labels: usize,
}

impl Encoded {
    #[inline(always)]
    fn bytes(&self) -> &[u8] {
        // SAFETY: `encode` initialises `key[..len]` before it sets `len`, one
        // `write` per index from 0 upward, and `len <= DNS_KEY_MAX` because a
        // name of at most 255 octets yields at most 2 key bytes per label
        // octet and one per label. `MaybeUninit<u8>` has `u8`'s layout.
        unsafe { core::slice::from_raw_parts(self.key.as_ptr().cast::<u8>(), self.len) }
    }

    #[inline(always)]
    fn key(&self) -> &NulFreeStr {
        // SAFETY: `encode` writes no 0x00: a label octet below 0x03 becomes
        // the pair (0x02, octet + 2), every other octet is copied or folded
        // to lower case, and the separator is 0x01.
        unsafe { NulFreeStr::new_unchecked(self.bytes()) }
    }
}

/// Parses `wire` and writes its stored key.
#[inline(always)]
fn encode(wire: &[u8]) -> Result<Encoded, WireNameError> {
    let mut e = Encoded {
        key: [const { MaybeUninit::uninit() }; DNS_KEY_MAX],
        len: 0,
        starts: [0; LABELS_MAX],
        labels: 0,
    };
    if wire.len() > WIRE_NAME_MAX {
        return Err(WireNameError::TooLong);
    }
    // Forward: where each label starts.
    let mut at = 0;
    loop {
        let Some(&n) = wire.get(at) else {
            return Err(WireNameError::Truncated);
        };
        if n == 0 {
            break;
        }
        if n as usize > LABEL_MAX {
            return Err(WireNameError::BadLabel);
        }
        // A name of 255 octets has at most 127 labels, so this is in bounds.
        e.starts[e.labels] = at as u8;
        e.labels += 1;
        at += 1 + n as usize;
    }
    if at + 1 != wire.len() {
        return Err(WireNameError::Truncated);
    }
    // Backward: the labels, rightmost first.
    let mut len = 0;
    for i in (0..e.labels).rev() {
        let start = e.starts[i] as usize;
        let label = &wire[start + 1..start + 1 + wire[start] as usize];
        for &b in label {
            if b > ESC {
                e.key[len].write(b.to_ascii_lowercase());
                len += 1;
            } else {
                e.key[len].write(ESC);
                e.key[len + 1].write(b + ESC);
                len += 2;
            }
        }
        e.key[len].write(SEP);
        len += 1;
    }
    e.len = len;
    Ok(e)
}

/// Writes the stored key of the wire name `wire` into `out` and returns its
/// length. See the [module docs](self) for the key's form.
///
/// # Errors
///
/// [`WireNameError`] when `wire` is not an absolute, uncompressed name.
pub fn encode_wire_name(wire: &[u8], out: &mut [u8; DNS_KEY_MAX]) -> Result<usize, WireNameError> {
    let e = encode(wire)?;
    out[..e.len].copy_from_slice(e.bytes());
    Ok(e.len)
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
        let e = encode(name)?;
        Ok(self.inner.insert(e.key(), value))
    }

    /// Removes `name` and returns its value. A byte string that is not a
    /// wire name names nothing and removes nothing.
    pub fn remove(&mut self, name: &[u8]) -> Option<u64> {
        let e = encode(name).ok()?;
        self.inner.remove(e.key())
    }

    /// The value stored under `name`. A byte string that is not a wire name
    /// names nothing, so the answer is `None`.
    #[must_use]
    #[inline]
    pub fn get(&self, name: &[u8]) -> Option<u64> {
        let e = encode(name).ok()?;
        self.inner.get(e.key())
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
        let e = encode(name).ok()?;
        let Some((len, value)) = self.inner.get_longest_prefix(e.key(), SEP) else {
            // The root is an ancestor of every name, and its key is empty.
            // SAFETY: the empty string holds no NUL.
            let root = unsafe { NulFreeStr::new_unchecked(&[]) };
            return self.inner.get(root).map(|v| (name.len() - 1, v));
        };
        if len == e.len {
            return Some((0, value));
        }
        // The prefix holds the rightmost labels: one separator each.
        let kept = e.bytes()[..len].iter().filter(|&&b| b == SEP).count();
        let offset = if kept == 0 {
            name.len() - 1
        } else {
            e.starts[e.labels - kept] as usize
        };
        Some((offset, value))
    }

    /// The value of the greatest stored name at or before `name` in canonical
    /// order (RFC 4034 §6.1), `name` itself included.
    #[must_use]
    #[inline]
    pub fn predecessor(&self, name: &[u8]) -> Option<u64> {
        let e = encode(name).ok()?;
        let mut found = [0u8; DNS_KEY_MAX];
        match self.inner.prev_at_or_before_into(e.key(), &mut found)? {
            // SAFETY: the map is borrowed shared for the call, so the slot is
            // a live, aligned, initialised `u64` that nothing mutates.
            Ok((_, slot)) => Some(unsafe { slot.as_ptr().read() }),
            Err(_) => unreachable!("a stored key fits DNS_KEY_MAX"),
        }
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
            let len = 1 + (rng.next() % 3) as usize;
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
