//! The slot walks behind `JudyLNext`/`JudyLFirst`
//! (`ExpanseMap::next_after_slot`, `next_at_or_after_slot`) and
//! `JudyLPrev`/`JudyLLast` (`prev_before_slot`, `prev_at_or_before_slot`):
//! each follows the target's own digits and resumes where the path breaks
//! off, at a larger (next) or smaller (prev) digit of the branch it broke
//! off at (a missing digit, or a child with nothing on the searched side of
//! the target) or inside an edge whose decoded prefix differs from the
//! target's. Each population below reaches those exits: dense 256-key runs
//! (bitmap leaves), sparse keys (immediates under bitmap branches),
//! mid-density runs (sorted leaves), linear branches over sorted leaves,
//! runs sharing a prefix that differs from a probe's above or below, and
//! sorted leaves probed at the largest remainder their key width holds (a
//! target whose low bytes are all ones, `u64::MAX` among them). Every answer
//! is checked against a `BTreeMap`, and every slot against `get_slot_ptr`.
//!
//! The set flavour of the forward walk (`ExpanseSet::next_after`, behind
//! `Judy1Next`) is checked against a `BTreeSet` over the same populations,
//! which also reach the set's own terminal forms: full expanses, set bitmap
//! leaves and set immediates, which pack more keys than a map's.

use expanse_trie::{ExpanseMap, ExpanseSet};
use std::collections::{BTreeMap, BTreeSet};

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

/// The keys of a sorted population whose neighbourhoods are probed.
///
/// Several populations do not scale with `N`, so under Miri probing every
/// key was most of the run. There, a population of more than 100 keys is
/// sampled at every 7th key (7 divides none of the periods the populations
/// are built with: 3, 20, 40, 50, 60, 256), plus the last key and the first
/// key of every run of keys sharing their upper five bytes: the probe just
/// below a run's start is the one that leaves its leaf on the low side.
/// The native `test` job samples as it did before.
fn sampled(keys: &[u64]) -> Vec<u64> {
    if !cfg!(miri) || keys.len() <= 100 {
        let stride = (keys.len() / 4_000).max(1);
        return keys.iter().copied().step_by(stride).collect();
    }
    let run = |i: usize| keys.get(i).map(|k| k >> 24);
    (0..keys.len())
        .filter(|&i| {
            let starts_run =
                run(i) == run(i + 1) && i.checked_sub(1).is_none_or(|p| run(p) != run(i));
            i % 7 == 0 || i + 1 == keys.len() || starts_run
        })
        .map(|i| keys[i])
        .collect()
}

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
        // Sorted leaves under an all-ones prefix: `u64::MAX` and every probe
        // with all-ones low bytes ends in a leaf at the largest remainder its
        // key width holds, where "the first key above the target" does not
        // exist in that width.
        (
            "all_ones_prefix",
            (0..N.min(3_000))
                .map(|_| 0xFFFF_FFFF_FF00_0000 | (r.next() & 0x00FF_FFFF))
                .collect(),
        ),
        // The same in the middle of the key space, at several leaf widths:
        // groups of 1..=40 keys below a random prefix of 5, 6 or 7 bytes.
        (
            "all_ones_tails",
            (0..300u64)
                .flat_map(|g| {
                    let bytes = 1 + g % 3;
                    let prefix = (r.next() | 1) << (8 * bytes);
                    let mask = (1u64 << (8 * bytes)) - 1;
                    let n = 1 + g % 40;
                    (0..n).map(move |i| prefix | ((i * 0x9E37_79B1) & mask & !1))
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
    let keys: Vec<u64> = m.keys().copied().collect();
    for k in sampled(&keys) {
        p.extend([k.wrapping_sub(1), k, k.wrapping_add(1)]);
        // The largest key sharing `k`'s upper 7, 6, 5 and 4 bytes.
        p.extend([k | 0xFF, k | 0xFFFF, k | 0xFF_FFFF, k | 0xFFFF_FFFF]);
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

#[test]
fn set_next_walk_matches_a_model() {
    let mut r = Rng(0x2545_F491_4F6C_DD1D);
    // Runs of 60 keys in one low byte below a random 7-byte prefix, two of
    // every three removed afterwards: the removals demote each run's bitmap
    // leaf to a sorted leaf behind a narrow pointer (one key byte below a
    // level-7 slot), which insertion alone does not build in a set.
    let runs: Vec<u64> = (0..if cfg!(miri) { 16 } else { 64 })
        .flat_map(|g| {
            let prefix = (g << 56) | (r.next() & 0x00FF_FFFF_FFFF_FF00);
            (0..60u64).map(move |i| prefix | ((i * 0x9E37_79B1) & 0xFF))
        })
        .collect();
    let mut all = populations();
    all.push(("demoted_runs", runs));
    for (tag, keys) in all {
        let mut set = ExpanseSet::new();
        let mut m = BTreeMap::new();
        for &k in &keys {
            set.insert(k);
            m.insert(k, 0);
        }
        if tag == "demoted_runs" {
            for (i, &k) in keys.iter().enumerate() {
                if i % 3 != 0 {
                    set.remove(k);
                    m.remove(&k);
                }
            }
        }
        let model: BTreeSet<u64> = m.keys().copied().collect();
        let mut ps = probes(&m, &mut r);
        // Each sampled key with its second byte one lower or higher: in a
        // leaf whose decoded prefix covers that byte, a target that differs
        // from the prefix there while sharing the key's low byte.
        let model_keys: Vec<u64> = model.iter().copied().collect();
        for k in sampled(&model_keys) {
            ps.extend([k.wrapping_sub(1 << 8), k.wrapping_add(1 << 8)]);
        }
        for p in ps {
            let want_gt = p
                .checked_add(1)
                .and_then(|q| model.range(q..).next().copied());
            assert_eq!(set.next_after(p), want_gt, "{tag}: set after {p:#x}");
            let want_ge = model.range(p..).next().copied();
            assert_eq!(
                set.next_at_or_after(p),
                want_ge,
                "{tag}: set at-or-after {p:#x}"
            );
        }
    }
}

#[test]
fn set_next_walk_on_an_empty_set_finds_nothing() {
    let set = ExpanseSet::new();
    for p in [0, 1, 42, u64::MAX] {
        assert!(set.next_after(p).is_none());
    }
}
