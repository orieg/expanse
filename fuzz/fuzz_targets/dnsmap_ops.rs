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
//! The traversal reads (`first_name`, `successor_name`, `for_each`) and
//! `clear` are checked against the same model: the first entry, the least
//! entry strictly after a name, and the whole map in order.
//!
//! The C ABI (`expanse_dnsmap_*`, `crates/expanse-capi/src/dnsmap.rs`) is
//! driven beside the Rust type: a second map behind a C handle takes every
//! mutation, and every read through it must return what the model says,
//! with the status and out-parameters the Rust map implies and the same
//! `mem_used`. The C side is [`CMap`] and the lines marked `C ABI`;
//! deleting them leaves the Rust half intact. The C surface has no
//! traversal or `clear` entry point on this branch, so a `clear` is
//! mirrored there by removing every name.
//!
//! Run: `cargo +nightly fuzz run dnsmap_ops`

#![no_main]

use arbitrary::Arbitrary;
use core::ffi::c_void;
use expanse::dnsmap::{
    ExpanseDnsInsertStatus, expanse_dnsmap_closest_encloser, expanse_dnsmap_free,
    expanse_dnsmap_get, expanse_dnsmap_insert, expanse_dnsmap_len, expanse_dnsmap_mem_used,
    expanse_dnsmap_new, expanse_dnsmap_predecessor, expanse_dnsmap_predecessor_name,
    expanse_dnsmap_remove, expanse_dnsmap_shrink_to_fit,
};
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

/// The model's least entry strictly after `key`.
fn after<'a>(model: &'a BTreeMap<Canon, u64>, key: &Canon) -> Option<(&'a Canon, u64)> {
    model
        .range::<Canon, _>((Bound::Excluded(key), Bound::Unbounded))
        .next()
        .map(|(k, v)| (k, *v))
}

/// A map behind the C ABI, freed on drop (a panic included).
struct CMap(*mut ExpanseDnsMap);

impl Drop for CMap {
    fn drop(&mut self) {
        // SAFETY: the handle came from `expanse_dnsmap_new` and is freed once.
        unsafe { expanse_dnsmap_free(self.0) }
    }
}

/// `(pointer, length)` of a name argument. An empty name goes as null, the
/// form the C contract allows only with a zero length.
fn arg(name: &[u8]) -> (*const c_void, usize) {
    if name.is_empty() {
        (core::ptr::null(), 0)
    } else {
        (name.as_ptr().cast(), name.len())
    }
}

impl CMap {
    fn new() -> Self {
        let h = expanse_dnsmap_new();
        assert!(!h.is_null());
        CMap(h)
    }

    fn len(&self) -> u64 {
        // SAFETY: live handle.
        unsafe { expanse_dnsmap_len(self.0) }
    }

    fn mem_used(&self) -> usize {
        // SAFETY: live handle.
        unsafe { expanse_dnsmap_mem_used(self.0) }
    }

    fn shrink_to_fit(&mut self) -> usize {
        // SAFETY: live handle.
        unsafe { expanse_dnsmap_shrink_to_fit(self.0) }
    }

    /// The status of an insert, and the old value written through
    /// `old_out` (`None` unless the status is `Replaced`).
    fn insert(&mut self, name: &[u8], v: u64) -> (ExpanseDnsInsertStatus, Option<u64>) {
        let (p, n) = arg(name);
        let mut old = 0xA5A5_A5A5_A5A5_A5A5u64;
        // SAFETY: live handle, `name` readable for `n` bytes, `old` writable.
        let st = unsafe { expanse_dnsmap_insert(self.0, p, n, v, &mut old) };
        if st != ExpanseDnsInsertStatus::Replaced {
            assert_eq!(
                old, 0xA5A5_A5A5_A5A5_A5A5,
                "C insert wrote old_out on {st:?}"
            );
        }
        (st, (st == ExpanseDnsInsertStatus::Replaced).then_some(old))
    }

    fn get(&self, name: &[u8]) -> Option<u64> {
        let (p, n) = arg(name);
        let mut v = 0u64;
        // SAFETY: live handle, readable name, writable out.
        let hit = unsafe { expanse_dnsmap_get(self.0, p, n, &mut v) };
        // SAFETY: as above; a null `value_out` is a membership test.
        let member = unsafe { expanse_dnsmap_get(self.0, p, n, core::ptr::null_mut()) };
        assert_eq!(hit, member, "C get: membership test disagrees");
        hit.then_some(v)
    }

    fn remove(&mut self, name: &[u8]) -> Option<u64> {
        let (p, n) = arg(name);
        let mut v = 0u64;
        // SAFETY: live handle, readable name, writable out.
        let hit = unsafe { expanse_dnsmap_remove(self.0, p, n, &mut v) };
        hit.then_some(v)
    }

    fn closest_encloser(&self, name: &[u8]) -> Option<(usize, u64)> {
        let (p, n) = arg(name);
        let (mut off, mut v) = (usize::MAX, 0u64);
        // SAFETY: live handle, readable name, writable outs.
        let hit = unsafe { expanse_dnsmap_closest_encloser(self.0, p, n, &mut off, &mut v) };
        if !hit {
            assert_eq!(off, usize::MAX, "C closest_encloser wrote on a miss");
        }
        hit.then_some((off, v))
    }

    fn predecessor(&self, name: &[u8]) -> Option<u64> {
        let (p, n) = arg(name);
        let mut v = 0u64;
        // SAFETY: live handle, readable name, writable out.
        let hit = unsafe { expanse_dnsmap_predecessor(self.0, p, n, &mut v) };
        hit.then_some(v)
    }

    fn predecessor_name(&self, name: &[u8]) -> Option<(Vec<u8>, u64)> {
        let (p, n) = arg(name);
        let mut out = [0x5Au8; WIRE_NAME_MAX];
        let (mut len, mut v) = (usize::MAX, 0u64);
        // SAFETY: live handle, readable name, `out` writable for
        // WIRE_NAME_MAX bytes and not overlapping `name`, writable outs.
        let hit = unsafe {
            expanse_dnsmap_predecessor_name(self.0, p, n, out.as_mut_ptr(), &mut len, &mut v)
        };
        if !hit {
            assert_eq!(len, usize::MAX, "C predecessor_name wrote on a miss");
            return None;
        }
        assert!(len <= WIRE_NAME_MAX, "C predecessor_name length {len}");
        Some((out[..len].to_vec(), v))
    }
}

/// The C status `insert` must return for a Rust insert result.
fn status_of(r: Result<Option<u64>, WireNameError>) -> (ExpanseDnsInsertStatus, Option<u64>) {
    match r {
        Ok(None) => (ExpanseDnsInsertStatus::Inserted, None),
        Ok(Some(old)) => (ExpanseDnsInsertStatus::Replaced, Some(old)),
        Err(WireNameError::Truncated) => (ExpanseDnsInsertStatus::Truncated, None),
        Err(WireNameError::BadLabel) => (ExpanseDnsInsertStatus::BadLabel, None),
        Err(WireNameError::TooLong) => (ExpanseDnsInsertStatus::TooLong, None),
        Err(_) => (ExpanseDnsInsertStatus::Invalid, None),
    }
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
    /// `first_name`.
    FirstName,
    /// `successor_name`: the least name strictly after the probe.
    SuccessorName(Probe),
    /// `for_each` against the model, in order.
    ForEach,
    /// A walk by `first_name`, then `successor_name` from each name found,
    /// removing every `n`-th name visited on the way (`0` removes none).
    /// The walk keeps no state but the last name, so it must still visit
    /// every name after it.
    Walk(u8),
    /// `clear`.
    Clear,
    ShrinkToFit,
    Audit,
}

fuzz_target!(|ops: Vec<Op>| {
    if ops.len() > 512 {
        return;
    }
    let mut map = ExpanseDnsMap::new();
    let mut cmap = CMap::new();
    let mut model: BTreeMap<Canon, u64> = BTreeMap::new();
    let empty_bytes = map.mem_used();
    assert_eq!(cmap.mem_used(), empty_bytes, "C ABI: a new map's mem_used");

    for op in &ops {
        match op {
            Op::Insert(p, v) => {
                let wire = p.wire();
                let want = match parse(&wire) {
                    Ok(starts) => Ok(model.insert(canon(&wire, &starts), *v)),
                    Err(e) => Err(e),
                };
                assert_eq!(map.insert(&wire, *v), want, "insert {wire:02x?}");
                // C ABI
                assert_eq!(
                    cmap.insert(&wire, *v),
                    status_of(want),
                    "C insert {wire:02x?}"
                );
                assert_eq!(map.len(), model.len() as u64, "len after insert");
                assert_eq!(cmap.len(), model.len() as u64, "C len after insert");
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
                    // C ABI
                    assert_eq!(
                        cmap.insert(&wire, i),
                        status_of(Ok(want)),
                        "C fill {wire:02x?}"
                    );
                }
            }
            Op::Remove(p) => {
                let wire = p.wire();
                let want = parse(&wire)
                    .ok()
                    .and_then(|starts| model.remove(&canon(&wire, &starts)));
                assert_eq!(map.remove(&wire), want, "remove {wire:02x?}");
                // C ABI
                assert_eq!(cmap.remove(&wire), want, "C remove {wire:02x?}");
                assert_eq!(map.len(), model.len() as u64, "len after remove");
                assert_eq!(cmap.len(), model.len() as u64, "C len after remove");
            }
            Op::Get(p) => {
                let wire = p.wire();
                let want = parse(&wire)
                    .ok()
                    .and_then(|starts| model.get(&canon(&wire, &starts)).copied());
                assert_eq!(map.get(&wire), want, "get {wire:02x?}");
                // C ABI
                assert_eq!(cmap.get(&wire), want, "C get {wire:02x?}");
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
                // C ABI
                assert_eq!(
                    cmap.closest_encloser(&wire),
                    want,
                    "C closest_encloser {wire:02x?}"
                );
            }
            Op::Predecessor(p) => {
                let wire = p.wire();
                let want = parse(&wire)
                    .ok()
                    .and_then(|starts| at_or_before(&model, &canon(&wire, &starts)))
                    .map(|(_, v)| v);
                assert_eq!(map.predecessor(&wire), want, "predecessor {wire:02x?}");
                // C ABI
                assert_eq!(cmap.predecessor(&wire), want, "C predecessor {wire:02x?}");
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
                // C ABI
                assert_eq!(
                    cmap.predecessor_name(&wire),
                    want,
                    "C predecessor_name {wire:02x?}"
                );
            }
            Op::FirstName => {
                let want = model.iter().next().map(|(k, v)| (wire_of_canon(k), *v));
                let mut out = [0xA5u8; WIRE_NAME_MAX];
                let got = map
                    .first_name(&mut out)
                    .map(|(len, v)| (out[..len].to_vec(), v));
                assert_eq!(got, want, "first_name");
            }
            Op::SuccessorName(p) => {
                let wire = p.wire();
                let want = parse(&wire)
                    .ok()
                    .and_then(|starts| after(&model, &canon(&wire, &starts)))
                    .map(|(k, v)| (wire_of_canon(k), v));
                let mut out = [0xA5u8; WIRE_NAME_MAX];
                let got = map
                    .successor_name(&wire, &mut out)
                    .map(|(len, v)| (out[..len].to_vec(), v));
                assert_eq!(got, want, "successor_name {wire:02x?}");
            }
            Op::ForEach => {
                let mut seen = Vec::with_capacity(model.len());
                map.for_each(|name, v| seen.push((name.to_vec(), v)));
                let want: Vec<(Vec<u8>, u64)> =
                    model.iter().map(|(k, v)| (wire_of_canon(k), *v)).collect();
                assert_eq!(seen, want, "for_each");
            }
            Op::Walk(every) => {
                let mut out = [0u8; WIRE_NAME_MAX];
                let mut at = map
                    .first_name(&mut out)
                    .map(|(len, v)| (out[..len].to_vec(), v));
                let mut cursor: Option<Canon> = None;
                let mut visited = 0usize;
                loop {
                    let want = match &cursor {
                        None => model.iter().next().map(|(k, v)| (k.clone(), *v)),
                        Some(c) => after(&model, c).map(|(k, v)| (k.clone(), v)),
                    };
                    let want_wire = want.as_ref().map(|(k, v)| (wire_of_canon(k), *v));
                    assert_eq!(at, want_wire, "walk step {visited}");
                    let Some((key, _)) = want else { break };
                    let wire = wire_of_canon(&key);
                    visited += 1;
                    if *every != 0 && visited % (*every as usize) == 0 {
                        let v = model.remove(&key);
                        assert_eq!(map.remove(&wire), v, "walk remove {wire:02x?}");
                        // C ABI
                        assert_eq!(cmap.remove(&wire), v, "C walk remove {wire:02x?}");
                    }
                    at = map
                        .successor_name(&wire, &mut out)
                        .map(|(len, v)| (out[..len].to_vec(), v));
                    cursor = Some(key);
                }
                assert_eq!(map.len(), model.len() as u64, "len after walk");
            }
            Op::Clear => {
                map.clear();
                assert!(map.is_empty(), "clear left names");
                assert_eq!(map.mem_used(), 0, "clear kept blocks");
                assert_eq!(
                    map.shrink_to_fit(),
                    0,
                    "shrink_to_fit after clear found pages"
                );
                let mut out = [0u8; WIRE_NAME_MAX];
                assert_eq!(map.first_name(&mut out), None, "first_name after clear");
                // C ABI: no clear entry point, so every name is removed.
                for (k, v) in &model {
                    assert_eq!(
                        cmap.remove(&wire_of_canon(k)),
                        Some(*v),
                        "C clear by remove"
                    );
                }
                assert_eq!(cmap.len(), 0, "C len after clear by remove");
                model.clear();
            }
            Op::ShrinkToFit => {
                // Gives idle pages back; nothing live moves or is counted
                // differently.
                let used = map.mem_used();
                map.shrink_to_fit();
                assert_eq!(map.mem_used(), used, "shrink_to_fit changed mem_used");
                assert_eq!(map.shrink_to_fit(), 0, "a second shrink_to_fit found pages");
                // C ABI
                let cused = cmap.mem_used();
                cmap.shrink_to_fit();
                assert_eq!(cmap.mem_used(), cused, "C shrink_to_fit changed mem_used");
                assert_eq!(
                    cmap.shrink_to_fit(),
                    0,
                    "C second shrink_to_fit found pages"
                );
            }
            Op::Audit => {
                assert_eq!(map.len(), model.len() as u64);
                assert_eq!(map.is_empty(), model.is_empty());
                if model.is_empty() {
                    assert_eq!(map.mem_used(), empty_bytes, "an empty map holds blocks");
                }
                // C ABI
                assert_eq!(cmap.len(), model.len() as u64, "C len");
            }
        }
    }

    // Every model entry reads back under its canonical name, is its own
    // predecessor and its own closest encloser, and the map hands the same
    // name back. In canonical order, so the walk is also the order check:
    // each name's predecessor is itself and not a later name.
    // The whole map, in order, by `for_each` and by a `successor_name` walk.
    let want: Vec<(Vec<u8>, u64)> = model.iter().map(|(k, v)| (wire_of_canon(k), *v)).collect();
    let mut seen = Vec::with_capacity(want.len());
    map.for_each(|name, v| seen.push((name.to_vec(), v)));
    assert_eq!(seen, want, "final for_each");
    let mut out = [0u8; WIRE_NAME_MAX];
    let mut walked = Vec::with_capacity(want.len());
    let mut at = map
        .first_name(&mut out)
        .map(|(len, v)| (out[..len].to_vec(), v));
    while let Some((wire, v)) = at {
        at = map
            .successor_name(&wire, &mut out)
            .map(|(len, v)| (out[..len].to_vec(), v));
        walked.push((wire, v));
    }
    assert_eq!(walked, want, "final successor_name walk");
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
        // C ABI
        assert_eq!(cmap.get(&wire), Some(v), "final C get {wire:02x?}");
        assert_eq!(
            cmap.closest_encloser(&wire),
            Some((0, v)),
            "final C encloser"
        );
        assert_eq!(
            cmap.predecessor_name(&wire),
            Some((wire.clone(), v)),
            "final C predecessor_name"
        );
    }
    // The two maps took the same mutations, so they hold the same blocks.
    assert_eq!(
        cmap.mem_used(),
        map.mem_used(),
        "C and Rust mem_used differ"
    );
    // Drain: the removal path, and the freeing of emptied nodes and blocks.
    let keys: Vec<Canon> = model.keys().cloned().collect();
    for (i, key) in keys.iter().enumerate() {
        let wire = wire_of_canon(key);
        let v = model.remove(key);
        assert_eq!(map.remove(&wire), v, "drain {wire:02x?}");
        // C ABI
        assert_eq!(cmap.remove(&wire), v, "C drain {wire:02x?}");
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
    // C ABI
    assert_eq!(cmap.len(), 0, "C len after drain");
    assert_eq!(cmap.mem_used(), empty_bytes, "C leak after drain");
    // A null handle reads as an empty map and refuses every write.
    let root = [0u8];
    // SAFETY: every entry point below takes a null handle; `root` is
    // readable for one byte.
    unsafe {
        let null = core::ptr::null_mut::<ExpanseDnsMap>();
        assert_eq!(expanse_dnsmap_len(null), 0);
        assert_eq!(
            expanse_dnsmap_insert(null, root.as_ptr().cast(), 1, 1, core::ptr::null_mut()),
            ExpanseDnsInsertStatus::Invalid
        );
        assert!(!expanse_dnsmap_get(
            null,
            root.as_ptr().cast(),
            1,
            core::ptr::null_mut()
        ));
    }
    assert_eq!(map.get(&[0]), None);
    assert_eq!(map.predecessor(&[0]), None);
});
