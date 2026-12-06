//! Fuzz target: `ExpanseDnsMap` against a `BTreeMap` model
//! (`docs/TESTING.md` layer 4).
//!
//! The map takes a domain name in wire form, rewrites it into a stored key
//! (labels reversed, case folded, octets `0x00..=0x02` escaped) and keeps
//! the keys in a trie of its own, eight key bytes a level, with a leaf block
//! per group of at most fifteen names that share a chunk. Three things can
//! therefore go wrong that no other target reaches: the key writer (a vector
//! path for short clean names, a word path, an octet path for escaped
//! names), the leaf-block and child-node transitions, and the key reader
//! that `predecessor_name` rebuilds a wire name with.
//!
//! The model does not use the map's key. It is a `BTreeMap` keyed by the
//! name's labels, rightmost first, each lower-cased, as a `Vec<Vec<u8>>`.
//! `Vec`'s ordering compares element by element and puts a prefix first, and
//! a label is compared as an octet string, so this is the canonical order of
//! RFC 4034 section 6.1 by construction: labels from the rightmost, as
//! lower-case octets, a name before the names below it. The labels are read
//! from the wire name by `parse` below, written from RFC 1035 section 3.1,
//! and never by `encode_wire_name`.
//!
//! Every op is fed both names built from label templates (which cluster)
//! and arbitrary byte strings, each optionally with letter case flipped and
//! one octet overwritten. A byte string that is not a wire name must be
//! refused by `insert` with the error `parse` names and must read as absent
//! everywhere else.
//!
//! Run: `cargo +nightly fuzz run dnsmap_ops`

#![no_main]

use arbitrary::Arbitrary;
use expanse_trie::dns::{ExpanseDnsMap, WIRE_NAME_MAX, WireNameError};
use libfuzzer_sys::fuzz_target;
use std::collections::BTreeMap;
use std::ops::Bound;

/// The model's key: the labels, rightmost first, lower-cased.
type Canon = Vec<Vec<u8>>;

/// Label text the templates draw on. Mixed case on purpose.
const WORDS: &[&[u8]] = &[
    b"com",
    b"net",
    b"example",
    b"www",
    b"mail",
    b"ns1",
    b"a",
    b"b",
    b"EXAMPLE",
    b"Www",
    b"xn--p1ai",
    b"_tcp",
    b"*",
];

/// Parents the clustered names hang under, leftmost label first. Their
/// stored keys are 0, 4, 8, 12 and 16 bytes long, so the names below them
/// start at both ends of a chunk and in the middle of one.
const ZONES: &[&[&[u8]]] = &[
    &[],
    &[b"com"],
    &[b"abc", b"com"],
    &[b"example", b"com"],
    &[b"sub", b"example", b"com"],
    &[b"\x00\x01\x02", b"net"],
];

/// One label, 1 to 63 octets.
#[derive(Arbitrary, Debug)]
enum Label {
    /// Arbitrary octets, cut to 63.
    Raw(Vec<u8>),
    /// A dictionary word.
    Word(u8),
    /// `h0` .. `h63`: siblings, so that a parent gets more names than a
    /// leaf block holds.
    Host(u8),
    /// One octet of any value: the escaped octets and the letters included.
    Octet(u8),
    /// A run of one octet in `0x00..=0x02`, each of which is two key bytes.
    Low(u8, u8),
    /// A run of one octet.
    Run(u8, u8),
    /// 63 octets, the longest label.
    Max(u8),
}

impl Label {
    fn octets(&self) -> Vec<u8> {
        match self {
            Label::Raw(v) if v.is_empty() => vec![b'x'],
            Label::Raw(v) => v[..v.len().min(63)].to_vec(),
            Label::Word(i) => WORDS[*i as usize % WORDS.len()].to_vec(),
            Label::Host(i) => format!("h{}", i % 64).into_bytes(),
            Label::Octet(b) => vec![*b],
            Label::Low(b, n) => vec![b % 3; *n as usize % 63 + 1],
            Label::Run(b, n) => vec![*b; *n as usize % 63 + 1],
            Label::Max(b) => vec![*b; 63],
        }
    }
}

/// Appends `label` behind its length octet.
fn push_label(wire: &mut Vec<u8>, label: &[u8]) {
    wire.push(label.len() as u8);
    wire.extend_from_slice(label);
}

/// The wire name of `labels`, leftmost first, dropping the labels that
/// would take it past 255 octets.
fn wire_of<L: AsRef<[u8]>>(labels: &[L]) -> Vec<u8> {
    let mut wire = Vec::new();
    for l in labels {
        let l = l.as_ref();
        if wire.len() + 1 + l.len() + 1 > WIRE_NAME_MAX {
            break;
        }
        push_label(&mut wire, l);
    }
    wire.push(0);
    wire
}

/// A byte string handed to the map: most are wire names, some are not.
#[derive(Arbitrary, Debug)]
enum Name {
    /// The root name, one zero octet.
    Root,
    /// Any labels.
    Labels(Vec<Label>),
    /// One label under a fixed parent.
    Under(u8, Label),
    /// Two labels under a fixed parent.
    Under2(u8, Label, Label),
    /// A name of exactly 255 octets in four labels (63, 63, 63, 61).
    Longest(u8, u8),
    /// A name of exactly 255 octets in 127 one-octet labels.
    Deepest(u8, u8),
    /// A well-formed name of 256 octets: one too many.
    Overlong(u8),
    /// Any bytes at all.
    Bytes(Vec<u8>),
}

impl Name {
    fn wire(&self) -> Vec<u8> {
        let under = |zone: u8, own: &[Vec<u8>]| -> Vec<u8> {
            let mut labels: Vec<Vec<u8>> = own.to_vec();
            let zone = ZONES[zone as usize % ZONES.len()];
            labels.extend(zone.iter().map(|l| l.to_vec()));
            wire_of(&labels)
        };
        match self {
            Name::Root => vec![0],
            Name::Labels(ls) => wire_of(&ls.iter().map(Label::octets).collect::<Vec<_>>()),
            Name::Under(z, l) => under(*z, &[l.octets()]),
            Name::Under2(z, a, b) => under(*z, &[a.octets(), b.octets()]),
            Name::Longest(a, b) => {
                wire_of(&[vec![*a; 63], vec![*b; 63], vec![*a; 63], vec![*b; 61]])
            }
            Name::Deepest(a, b) => {
                let labels: Vec<Vec<u8>> = (0..127)
                    .map(|i| {
                        vec![if i % 2 == 0 {
                            *a
                        } else {
                            b.wrapping_add(i as u8)
                        }]
                    })
                    .collect();
                wire_of(&labels)
            }
            Name::Overlong(a) => {
                let mut wire = Vec::new();
                for n in [63, 63, 63, 62] {
                    push_label(&mut wire, &vec![*a; n]);
                }
                wire.push(0);
                wire
            }
            Name::Bytes(v) => v.clone(),
        }
    }
}

/// A [`Name`], then two edits to its bytes.
#[derive(Arbitrary, Debug)]
struct Probe {
    name: Name,
    /// Bit `i % 64` flips the case of an ASCII letter at offset `i`. A
    /// length octet that is a letter's code (65 and up) is no length a
    /// well-formed name holds, so flipping one only changes a malformed
    /// string into another.
    flip: u64,
    /// Overwrites one octet: turns a name into its neighbour, or into a
    /// string with a bad length, a pointer, or no root label.
    patch: Option<(u16, u8)>,
}

impl Probe {
    fn wire(&self) -> Vec<u8> {
        let mut wire = self.name.wire();
        for (i, b) in wire.iter_mut().enumerate() {
            if b.is_ascii_alphabetic() && self.flip >> (i % 64) & 1 == 1 {
                *b ^= 0x20;
            }
        }
        if let Some((at, b)) = self.patch
            && !wire.is_empty()
        {
            let at = at as usize % wire.len();
            wire[at] = b;
        }
        wire
    }
}

/// Where each label of the wire name `wire` starts (its length octet),
/// leftmost first, or why `wire` is no absolute uncompressed name.
///
/// RFC 1035 section 3.1: a sequence of labels, each a length octet of at
/// most 63 and that many octets, ended by the zero length octet of the
/// root, 255 octets or fewer in all. Of several faults the one reported is
/// the length, then the first fault from the left; that precedence is the
/// map's, pinned here.
fn parse(wire: &[u8]) -> Result<Vec<usize>, WireNameError> {
    if wire.len() > 255 {
        return Err(WireNameError::TooLong);
    }
    let mut starts = Vec::new();
    let mut at = 0;
    loop {
        match wire.get(at) {
            None => return Err(WireNameError::Truncated),
            Some(0) => break,
            Some(&n) if n > 63 => return Err(WireNameError::BadLabel),
            Some(&n) => {
                starts.push(at);
                at += 1 + n as usize;
            }
        }
    }
    if at + 1 != wire.len() {
        // Octets after the root label.
        return Err(WireNameError::Truncated);
    }
    Ok(starts)
}

/// The model key of a parsed name.
fn canon(wire: &[u8], starts: &[usize]) -> Canon {
    starts
        .iter()
        .rev()
        .map(|&s| wire[s + 1..s + 1 + wire[s] as usize].to_ascii_lowercase())
        .collect()
}

/// The wire name of a model key: the canonical form the map hands back.
fn wire_of_canon(key: &Canon) -> Vec<u8> {
    let mut wire = Vec::new();
    for l in key.iter().rev() {
        push_label(&mut wire, l);
    }
    wire.push(0);
    wire
}

/// The model's greatest entry at or before `key`.
fn at_or_before<'a>(model: &'a BTreeMap<Canon, u64>, key: &Canon) -> Option<(&'a Canon, u64)> {
    model
        .range::<Canon, _>((Bound::Unbounded, Bound::Included(key)))
        .next_back()
        .map(|(k, v)| (k, *v))
}

#[derive(Arbitrary, Debug)]
enum Op {
    Insert(Probe, u64),
    /// Inserts up to 40 `h<i>` siblings under one parent: past the fifteen
    /// names a leaf block holds, in one op.
    Fill(u8, u8, u8),
    Remove(Probe),
    Get(Probe),
    ClosestEncloser(Probe),
    Predecessor(Probe),
    PredecessorName(Probe),
    ShrinkToFit,
    Audit,
}

fuzz_target!(|ops: Vec<Op>| {
    if ops.len() > 512 {
        return;
    }
    let mut map = ExpanseDnsMap::new();
    let mut model: BTreeMap<Canon, u64> = BTreeMap::new();
    let empty_bytes = map.mem_used();

    for op in &ops {
        match op {
            Op::Insert(p, v) => {
                let wire = p.wire();
                match parse(&wire) {
                    Ok(starts) => {
                        let want = model.insert(canon(&wire, &starts), *v);
                        assert_eq!(map.insert(&wire, *v), Ok(want), "insert {wire:02x?}");
                    }
                    Err(e) => {
                        assert_eq!(map.insert(&wire, *v), Err(e), "insert {wire:02x?}");
                    }
                }
                assert_eq!(map.len(), model.len() as u64, "len after insert");
            }
            Op::Fill(zone, from, n) => {
                let zone = ZONES[*zone as usize % ZONES.len()];
                for i in 0..(*n as u64 % 41) {
                    let host = format!("h{}", (*from as u64 + i) % 64).into_bytes();
                    let mut labels = vec![host];
                    labels.extend(zone.iter().map(|l| l.to_vec()));
                    let wire = wire_of(&labels);
                    let starts = parse(&wire).expect("a template name is well formed");
                    let want = model.insert(canon(&wire, &starts), i);
                    assert_eq!(map.insert(&wire, i), Ok(want), "fill {wire:02x?}");
                }
            }
            Op::Remove(p) => {
                let wire = p.wire();
                let want = parse(&wire)
                    .ok()
                    .and_then(|starts| model.remove(&canon(&wire, &starts)));
                assert_eq!(map.remove(&wire), want, "remove {wire:02x?}");
                assert_eq!(map.len(), model.len() as u64, "len after remove");
            }
            Op::Get(p) => {
                let wire = p.wire();
                let want = parse(&wire)
                    .ok()
                    .and_then(|starts| model.get(&canon(&wire, &starts)).copied());
                assert_eq!(map.get(&wire), want, "get {wire:02x?}");
            }
            Op::ClosestEncloser(p) => {
                let wire = p.wire();
                let want = parse(&wire).ok().and_then(|starts| {
                    let key = canon(&wire, &starts);
                    // The name's own labels first, then one fewer from the
                    // left each time, down to the root.
                    (0..=key.len()).rev().find_map(|kept| {
                        let value = *model.get(&key[..kept])?;
                        let offset = if kept == 0 {
                            wire.len() - 1
                        } else {
                            starts[key.len() - kept]
                        };
                        Some((offset, value))
                    })
                });
                assert_eq!(
                    map.closest_encloser(&wire),
                    want,
                    "closest_encloser {wire:02x?}"
                );
            }
            Op::Predecessor(p) => {
                let wire = p.wire();
                let want = parse(&wire)
                    .ok()
                    .and_then(|starts| at_or_before(&model, &canon(&wire, &starts)))
                    .map(|(_, v)| v);
                assert_eq!(map.predecessor(&wire), want, "predecessor {wire:02x?}");
            }
            Op::PredecessorName(p) => {
                let wire = p.wire();
                let want = parse(&wire)
                    .ok()
                    .and_then(|starts| at_or_before(&model, &canon(&wire, &starts)))
                    .map(|(k, v)| (wire_of_canon(k), v));
                let mut out = [0xA5u8; WIRE_NAME_MAX];
                let got = map
                    .predecessor_name(&wire, &mut out)
                    .map(|(len, v)| (out[..len].to_vec(), v));
                assert_eq!(got, want, "predecessor_name {wire:02x?}");
            }
            Op::ShrinkToFit => {
                // Gives idle pages back; nothing live moves or is counted
                // differently.
                let used = map.mem_used();
                map.shrink_to_fit();
                assert_eq!(map.mem_used(), used, "shrink_to_fit changed mem_used");
                assert_eq!(map.shrink_to_fit(), 0, "a second shrink_to_fit found pages");
            }
            Op::Audit => {
                assert_eq!(map.len(), model.len() as u64);
                assert_eq!(map.is_empty(), model.is_empty());
                if model.is_empty() {
                    assert_eq!(map.mem_used(), empty_bytes, "an empty map holds blocks");
                }
            }
        }
    }

    // Every model entry reads back under its canonical name, is its own
    // predecessor and its own closest encloser, and the map hands the same
    // name back. In canonical order, so the walk is also the order check:
    // each name's predecessor is itself and not a later name.
    let mut out = [0u8; WIRE_NAME_MAX];
    for (key, &v) in &model {
        let wire = wire_of_canon(key);
        assert_eq!(map.get(&wire), Some(v), "final get {wire:02x?}");
        assert_eq!(
            map.closest_encloser(&wire),
            Some((0, v)),
            "final encloser {wire:02x?}"
        );
        let (len, got) = map
            .predecessor_name(&wire, &mut out)
            .expect("a stored name is at or before itself");
        assert_eq!((&out[..len], got), (&wire[..], v), "final predecessor_name");
    }
    // Drain: the removal path, and the freeing of emptied nodes and blocks.
    let keys: Vec<Canon> = model.keys().cloned().collect();
    for (i, key) in keys.iter().enumerate() {
        let wire = wire_of_canon(key);
        assert_eq!(map.remove(&wire), model.remove(key), "drain {wire:02x?}");
        // What is left still answers in order: the next name's predecessor
        // is itself, and the removed name's is whatever the model says.
        if i % 8 == 0 {
            let want = at_or_before(&model, key).map(|(_, v)| v);
            assert_eq!(map.predecessor(&wire), want, "predecessor after drain step");
        }
    }
    assert!(map.is_empty());
    assert_eq!(map.len(), 0);
    assert_eq!(map.mem_used(), empty_bytes, "leak after drain");
    assert_eq!(map.get(&[0]), None);
    assert_eq!(map.predecessor(&[0]), None);
});
