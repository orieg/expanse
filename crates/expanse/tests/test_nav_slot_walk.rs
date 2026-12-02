//! The slot walks behind `JudyLNext`/`JudyLFirst`
//! (`ExpanseMap::next_after_slot`, `next_at_or_after_slot`) and
//! `JudyLPrev`/`JudyLLast` (`prev_before_slot`, `prev_at_or_before_slot`):
//! each follows the target's own digits and resumes where the path breaks
//! off, at a larger (next) or smaller (prev) digit of the branch it broke
//! off at (a missing digit, or a child with nothing on the searched side of
//! the target) or inside an edge whose decoded prefix differs from the
//! target's. Each population below reaches those exits: dense 256-key runs
//! (bitmap leaves), sparse keys (immediates under bitmap branches),
//! mid-density runs (sorted leaves), linear branches over sorted leaves, and
//! runs sharing a prefix that differs from a probe's above or below. Every answer
//! is checked against a `BTreeMap`, and every slot against `get_slot_ptr`.

use expanse_trie::ExpanseMap;
use std::collections::BTreeMap;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// Keys per population: Miri interprets each insert and probe, so its run
/// is sized down; the native `test` job runs the full size.
const N: u64 = if cfg!(miri) { 1_000 } else { 20_000 };
/// Random probes per population, sized as `N`.
const RANDOM_PROBES: usize = if cfg!(miri) { 200 } else { 2_000 };

fn populations() -> Vec<(&'static str, Vec<u64>)> {
    let mut r = Rng(0x9E37_79B9_7F4A_7C15);
    let mut out = vec![
        ("sequential", (0..N).collect::<Vec<_>>()),
        ("random", (0..N).map(|_| r.next()).collect()),
        (
            "clustered",
            (0..N)
                .scan(0u64, |base, i| {
                    if i % 256 == 0 {
                        *base = r.next() & !0xFF;
                    }
                    Some(*base + (i % 256))
                })
                .collect(),
        ),
        (
            "sorted_leaves",
            (0..N)
                .map(|i| ((i / 40) << 16) | ((i % 40) * 997))
                .collect(),
        ),
        // Runs that share a long prefix, so branches below the top carry
        // decoded bytes a probe can be above or below.
        (
            "prefixed_runs",
            (0..64u64)
                .flat_map(|run| {
                    let base = (run * 0x0101_0101) << 24;
                    (0..50u64).map(move |i| base | (i * 3))
                })
                .collect(),
        ),
        ("small", (0..5).map(|_| r.next()).collect()),
        ("ends", vec![0, 1, 2, u64::MAX - 1, u64::MAX]),
    ];
    // Linear branches (three digits each) below the top, over sorted
    // leaves: a probe past a leaf's last key resumes at the next digit of
    // its branch.
    out.push((
        "linear_branches",
        (0..64u64)
            .flat_map(|top| {
                [3u64, 7, 11].into_iter().flat_map(move |sub| {
                    (0..20u64).map(move |low| (top << 56) | (sub << 48) | (low * 5))
                })
            })
            .collect(),
    ));
    // Single-key immediates under a linear branch.
    out.push((
        "linear_immediates",
        (0..6u64).map(|i| (i << 56) | 0x1234).collect(),
    ));
    out
}

fn probes(m: &BTreeMap<u64, u64>, r: &mut Rng) -> Vec<u64> {
    let mut p: Vec<u64> = vec![0, 1, u64::MAX, u64::MAX - 1];
    let stride = (m.len() / 4_000).max(1);
    for &k in m.keys().step_by(stride) {
        p.extend([k.wrapping_sub(1), k, k.wrapping_add(1)]);
    }
    p.extend((0..RANDOM_PROBES).map(|_| r.next()));
    p
}

fn check(map: &ExpanseMap, m: &BTreeMap<u64, u64>, probe: u64, tag: &str) {
    let want_le = m.range(..=probe).next_back().map(|(&k, _)| k);
    let got_le = map.prev_at_or_before_slot(probe);
    assert_eq!(
        got_le.map(|(k, _)| k),
        want_le,
        "{tag}: at-or-before {probe:#x}"
    );
    let want_lt = probe
        .checked_sub(1)
        .and_then(|p| m.range(..=p).next_back().map(|(&k, _)| k));
    let got_lt = map.prev_before_slot(probe);
    assert_eq!(got_lt.map(|(k, _)| k), want_lt, "{tag}: before {probe:#x}");
    let want_ge = m.range(probe..).next().map(|(&k, _)| k);
    let got_ge = map.next_at_or_after_slot(probe);
    assert_eq!(
        got_ge.map(|(k, _)| k),
        want_ge,
        "{tag}: at-or-after {probe:#x}"
    );
    let want_gt = probe
        .checked_add(1)
        .and_then(|p| m.range(p..).next().map(|(&k, _)| k));
    let got_gt = map.next_after_slot(probe);
    assert_eq!(got_gt.map(|(k, _)| k), want_gt, "{tag}: after {probe:#x}");
    for (k, slot) in got_le.into_iter().chain(got_lt).chain(got_ge).chain(got_gt) {
        assert_eq!(Some(slot), map.get_slot_ptr(k), "{tag}: slot of {k:#x}");
        // SAFETY: a returned slot is live until the next mutation.
        assert_eq!(unsafe { *slot.as_ptr() }, m[&k], "{tag}: value of {k:#x}");
    }
}

#[test]
fn slot_walks_match_a_model() {
    let mut r = Rng(0xD1B5_4A32_D192_ED03);
    for (tag, keys) in populations() {
        let mut map = ExpanseMap::new();
        let mut m = BTreeMap::new();
        for &k in &keys {
            let v = k.rotate_left(17) ^ 0xA5A5;
            map.insert(k, v);
            m.insert(k, v);
        }
        for p in probes(&m, &mut r) {
            check(&map, &m, p, tag);
        }
    }
}

#[test]
fn slot_walks_on_an_empty_map_find_nothing() {
    let map = ExpanseMap::new();
    for p in [0, 1, 42, u64::MAX] {
        assert!(map.prev_at_or_before_slot(p).is_none());
        assert!(map.prev_before_slot(p).is_none());
        assert!(map.next_at_or_after_slot(p).is_none());
        assert!(map.next_after_slot(p).is_none());
    }
}
