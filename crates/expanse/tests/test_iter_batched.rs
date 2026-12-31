//! Parity of the buffered-batch iterators (#1871) with the existing ones.
//!
//! `ExpanseSet::iter_batched` / `ExpanseMap::iter_batched` must yield exactly
//! the sequence `iter()` yields, at every batch size, over every node form
//! the forward walker visits (root leaf, immediates, linear and bitmap
//! leaves, `BranchB`, `BranchU`, full expanses) and every `docs/TESTING.md`
//! distribution class. The coverage of node forms is asserted from
//! `stats().node_counts`, so a fixture that stops producing a form fails
//! here rather than silently narrowing the parity claim.
//!
//! Not run under Miri: proptest resolves its regression-file path via
//! `getcwd`, which Miri's isolation forbids. The fixed fixtures are
//! integration-sized and the walk itself is `RawIter`, which Miri already
//! covers through the in-crate suites.

#![cfg(not(miri))]

use expanse_trie::map::ExpanseMap;
use expanse_trie::set::ExpanseSet;
use expanse_trie::validate::NodeCounts;
use proptest::prelude::*;
use std::collections::BTreeSet;

/// Deterministic xorshift64 so fixtures are reproducible.
fn xorshift(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

/// Named key sets, one per distribution class and node-form target.
fn fixtures() -> Vec<(&'static str, Vec<u64>)> {
    let mut s = 0x9E37_79B9_7F4A_7C15u64;
    let mut out: Vec<(&'static str, Vec<u64>)> = Vec::new();
    out.push(("empty", Vec::new()));
    out.push(("one", vec![42]));
    // A handful of keys: the root leaf.
    out.push(("root_leaf", (0..20u64).map(|i| i * 1_000_003).collect()));
    // One key per top-level expanse: single-key immediates under a branch.
    out.push(("sparse_immed", (0..300u64).map(|i| i << 40).collect()));
    // Pairs and triples sharing seven bytes: multi-key immediates.
    out.push((
        "immed_multi",
        (0..400u64)
            .flat_map(|i| {
                let base = i << 32;
                [base, base + 1, base + 2]
            })
            .collect(),
    ));
    // Dense runs: bitmap leaves and, for sets, full expanses.
    out.push(("sequential", (0..70_000u64).collect()));
    // Every third key: bitmap leaves that are not full.
    out.push(("strided", (0..30_000u64).map(|i| i * 3).collect()));
    // Clusters sharing high bytes: linear leaves under `BranchB`.
    out.push((
        "clustered",
        (0..64u64)
            .flat_map(|c| (0..40u64).map(move |i| (c << 24) + i * 97))
            .collect(),
    ));
    // Uniform random: `BranchU` near the root, linear leaves below.
    out.push(("random", (0..100_000).map(|_| xorshift(&mut s)).collect()));
    // Sparse in the top bytes only.
    out.push((
        "sparse",
        (0..5_000)
            .map(|_| xorshift(&mut s) & 0xFFFF_0000_0000_0000)
            .collect(),
    ));
    // A full expanse that ends at `u64::MAX`: the wrap at the end of the walk.
    out.push(("top_full", (u64::MAX - 3000..=u64::MAX).collect()));
    // The extremes together.
    out.push(("extremes", vec![0, 1, u64::MAX - 1, u64::MAX]));
    out
}

fn add_counts(acc: &mut NodeCounts, c: &NodeCounts) {
    acc.immed += c.immed;
    acc.leaf_linear += c.leaf_linear;
    acc.leaf_bitmap += c.leaf_bitmap;
    acc.branch_b += c.branch_b;
    acc.branch_u += c.branch_u;
    acc.full_expanse += c.full_expanse;
}

/// Every batch size the parity check exercises: 1 (a refill per key), a
/// size that never divides a leaf, the default, and one wider than a leaf.
macro_rules! check_set_all_n {
    ($set:expr, $want:expr, $name:expr) => {{
        check_set_n::<1>($set, $want, $name);
        check_set_n::<3>($set, $want, $name);
        check_set_n::<16>($set, $want, $name);
        check_set_n::<64>($set, $want, $name);
        let got: Vec<u64> = $set.iter_batched().collect();
        assert_eq!(&got, $want, "{}: iter_batched default", $name);
    }};
}

macro_rules! check_map_all_n {
    ($map:expr, $want:expr, $name:expr) => {{
        check_map_n::<1>($map, $want, $name);
        check_map_n::<3>($map, $want, $name);
        check_map_n::<16>($map, $want, $name);
        check_map_n::<64>($map, $want, $name);
        // A full bitmap subexpanse is copied 32 keys at a time when the
        // buffer has room: 40 and 97 leave less than 32 behind it.
        check_map_n::<40>($map, $want, $name);
        check_map_n::<97>($map, $want, $name);
        let got: Vec<(u64, u64)> = $map.iter_batched().collect();
        assert_eq!(&got, $want, "{}: iter_batched default", $name);
    }};
}

fn check_set_n<const N: usize>(set: &ExpanseSet, want: &[u64], name: &str) {
    let mut it = set.iter_batched_n::<N>();
    let got: Vec<u64> = it.by_ref().collect();
    assert_eq!(got, want, "{name}: N = {N}");
    // Fused: exhausted stays exhausted.
    for _ in 0..3 {
        assert_eq!(it.next(), None, "{name}: N = {N} not fused");
    }
}

fn check_map_n<const N: usize>(map: &ExpanseMap, want: &[(u64, u64)], name: &str) {
    let mut it = map.iter_batched_n::<N>();
    let got: Vec<(u64, u64)> = it.by_ref().collect();
    assert_eq!(got, want, "{name}: N = {N}");
    for _ in 0..3 {
        assert_eq!(it.next(), None, "{name}: N = {N} not fused");
    }
}

fn value_of(k: u64) -> u64 {
    k.rotate_left(17) ^ 0xA5A5_5A5A_A5A5_5A5A
}

/// Set parity on every fixture, and the fixtures reach every node form.
#[test]
fn set_iter_batched_matches_iter_on_every_node_form() {
    let mut forms = NodeCounts::default();
    let mut checked = 0usize;
    for (name, keys) in fixtures() {
        let mut set = ExpanseSet::new();
        for &k in &keys {
            set.insert(k);
        }
        let want: Vec<u64> = set.iter().collect();
        let model: Vec<u64> = keys
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        assert_eq!(want, model, "{name}: reference iter disagrees with model");
        check_set_all_n!(&set, &want, name);
        add_counts(&mut forms, &set.stats().node_counts);
        checked += 1;
    }
    assert!(checked >= 12);
    assert!(forms.immed > 0, "no immediate reached: {forms:?}");
    assert!(forms.leaf_linear > 0, "no linear leaf reached: {forms:?}");
    assert!(forms.leaf_bitmap > 0, "no bitmap leaf reached: {forms:?}");
    assert!(forms.branch_b > 0, "no BranchB reached: {forms:?}");
    assert!(forms.branch_u > 0, "no BranchU reached: {forms:?}");
    assert!(forms.full_expanse > 0, "no full expanse reached: {forms:?}");
}

/// Map parity on every fixture, and the fixtures reach every map node form.
#[test]
fn map_iter_batched_matches_iter_on_every_node_form() {
    let mut forms = NodeCounts::default();
    for (name, keys) in fixtures() {
        let mut map = ExpanseMap::new();
        for &k in &keys {
            map.insert(k, value_of(k));
        }
        let want: Vec<(u64, u64)> = map.iter().collect();
        assert_eq!(want.len() as u64, map.len(), "{name}");
        check_map_all_n!(&map, &want, name);
        add_counts(&mut forms, &map.stats().node_counts);
    }
    assert!(forms.immed > 0, "no immediate reached: {forms:?}");
    assert!(forms.leaf_linear > 0, "no linear leaf reached: {forms:?}");
    assert!(forms.leaf_bitmap > 0, "no bitmap leaf reached: {forms:?}");
    assert!(forms.branch_b > 0, "no BranchB reached: {forms:?}");
    assert!(forms.branch_u > 0, "no BranchU reached: {forms:?}");
}

/// Parity after removals, so the walk crosses demoted and emptied nodes.
#[test]
fn iter_batched_matches_iter_after_removals() {
    for (name, keys) in fixtures() {
        let mut set = ExpanseSet::new();
        let mut map = ExpanseMap::new();
        for &k in &keys {
            set.insert(k);
            map.insert(k, value_of(k));
        }
        let mut model: BTreeSet<u64> = keys.iter().copied().collect();
        for (i, &k) in keys.iter().enumerate() {
            if i % 3 != 0 {
                set.remove(k);
                map.remove(k);
                model.remove(&k);
            }
        }
        let want_s: Vec<u64> = set.iter().collect();
        let model: Vec<u64> = model.into_iter().collect();
        assert_eq!(
            want_s, model,
            "{name}: set after removals differs from the model"
        );
        check_set_all_n!(&set, &want_s, name);
        let want_m: Vec<(u64, u64)> = map.iter().collect();
        check_map_all_n!(&map, &want_m, name);
    }
}

/// Union cardinality by a `Peekable` merge, the composed-operation shape
/// #1871 targets (`expanse_or_count` in the search benches).
fn or_count<I: Iterator<Item = u64>>(a: I, b: I) -> u64 {
    let mut ia = a.peekable();
    let mut ib = b.peekable();
    let mut count = 0u64;
    loop {
        match (ia.peek(), ib.peek()) {
            (Some(&x), Some(&y)) => {
                if x <= y {
                    ia.next();
                }
                if y <= x {
                    ib.next();
                }
                count += 1;
            }
            (Some(_), None) => {
                ia.next();
                count += 1;
            }
            (None, Some(_)) => {
                ib.next();
                count += 1;
            }
            (None, None) => break,
        }
    }
    count
}

/// Intersection cardinality by a sorted lockstep merge, matching
/// `expanse_and_merge` in `benches/search_common/mod.rs`.
fn and_merge<I: Iterator<Item = u64>>(mut ia: I, mut ib: I) -> u64 {
    let mut count = 0u64;
    let (mut x, mut y) = (ia.next(), ib.next());
    while let (Some(xv), Some(yv)) = (x, y) {
        match xv.cmp(&yv) {
            core::cmp::Ordering::Equal => {
                count += 1;
                x = ia.next();
                y = ib.next();
            }
            core::cmp::Ordering::Less => x = ia.next(),
            core::cmp::Ordering::Greater => y = ib.next(),
        }
    }
    count
}

/// Difference cardinality (`|a \ b|`) by walking `a` and probing `b.contains`,
/// matching `expanse_andnot_count` in `benches/search_common/mod.rs`.
fn andnot_count<I: Iterator<Item = u64>>(ia: I, b: &ExpanseSet) -> u64 {
    let mut count = 0u64;
    for x in ia {
        if !b.contains(x) {
            count += 1;
        }
    }
    count
}

/// Union cardinality driving `SetIterBatched::peek`, `fill_buf`, and `consume`
/// directly (matching `expanse_or_count` in `benches/search_common/mod.rs`).
fn or_count_direct_peek(a: &ExpanseSet, b: &ExpanseSet) -> u64 {
    let mut ia = a.iter_batched();
    let mut ib = b.iter_batched();
    let mut count = 0u64;
    loop {
        match (ia.peek(), ib.peek()) {
            (Some(x), Some(y)) => {
                if x == y {
                    let _ = ia.next();
                    let _ = ib.next();
                } else if x < y {
                    let _ = ia.next();
                } else {
                    let _ = ib.next();
                }
                count += 1;
            }
            (Some(_), None) => {
                loop {
                    let s = ia.fill_buf();
                    if s.is_empty() {
                        break;
                    }
                    let n = s.len();
                    count += n as u64;
                    ia.consume(n);
                }
                break;
            }
            (None, Some(_)) => {
                loop {
                    let s = ib.fill_buf();
                    if s.is_empty() {
                        break;
                    }
                    let n = s.len();
                    count += n as u64;
                    ib.consume(n);
                }
                break;
            }
            (None, None) => break,
        }
    }
    count
}

/// The composed union over two batched iterators matches the composed union
/// over the existing ones and the native kernel.
#[test]
fn composed_or_over_batched_matches_existing_and_native() {
    let fx = fixtures();
    for (na, ka) in &fx {
        for (nb, kb) in fx.iter().step_by(3) {
            let a: ExpanseSet = ka.iter().copied().collect();
            let b: ExpanseSet = kb.iter().copied().collect();
            let plain = or_count(a.iter(), b.iter());
            let batched = or_count(a.iter_batched(), b.iter_batched());
            let direct = or_count_direct_peek(&a, &b);
            assert_eq!(batched, plain, "{na} | {nb}");
            assert_eq!(direct, plain, "{na} | {nb}: direct peek");
            assert_eq!(batched, a.union_len(&b), "{na} | {nb}: native");
        }
    }
}

/// The composed intersection and difference over batched iterators match
/// both the `iter()` composed forms and the native structural kernels.
#[test]
fn composed_and_and_andnot_over_batched_match_existing_and_native() {
    let fx = fixtures();
    for (na, ka) in &fx {
        for (nb, kb) in fx.iter().step_by(3) {
            let a: ExpanseSet = ka.iter().copied().collect();
            let b: ExpanseSet = kb.iter().copied().collect();
            let plain_and = and_merge(a.iter(), b.iter());
            let batched_and = and_merge(a.iter_batched(), b.iter_batched());
            assert_eq!(batched_and, plain_and, "{na} & {nb}");
            assert_eq!(batched_and, a.intersection_len(&b), "{na} & {nb}: native");

            let plain_diff = andnot_count(a.iter(), &b);
            let batched_diff = andnot_count(a.iter_batched(), &b);
            assert_eq!(batched_diff, plain_diff, "{na} \\ {nb}");
            assert_eq!(batched_diff, a.difference_len(&b), "{na} \\ {nb}: native");
        }
    }
}

/// Keys biased toward the structure's interesting regions, as in
/// `proptest_model.rs`.
fn key_strategy() -> impl Strategy<Value = u64> {
    prop_oneof![
        2 => 0u64..256,
        3 => (0u64..2).prop_flat_map(|c| {
            let base = if c == 0 { 0xAABB_CCDD_EE00 } else { 0x1122_3344_5500 };
            (0u64..512).prop_map(move |i| base + i)
        }),
        2 => (0u64..4096).prop_map(|i| 0x7777_0000_0000 + i),
        2 => (0u64..64).prop_map(|i| i << 40),
        1 => prop_oneof![Just(0u64), Just(u64::MAX), any::<u64>()],
    ]
}

proptest! {
    #[test]
    fn prop_set_iter_batched_matches_iter(
        keys in prop::collection::vec(key_strategy(), 0..3000),
        removes in prop::collection::vec(key_strategy(), 0..500),
    ) {
        let mut set = ExpanseSet::new();
        for &k in &keys { set.insert(k); }
        for &k in &removes { set.remove(k); }
        let want: Vec<u64> = set.iter().collect();
        prop_assert_eq!(&set.iter_batched().collect::<Vec<_>>(), &want);
        prop_assert_eq!(&set.iter_batched_n::<1>().collect::<Vec<_>>(), &want);
        prop_assert_eq!(&set.iter_batched_n::<5>().collect::<Vec<_>>(), &want);
        prop_assert_eq!(&set.iter_batched_n::<33>().collect::<Vec<_>>(), &want);
    }

    #[test]
    fn prop_map_iter_batched_matches_iter(
        keys in prop::collection::vec(key_strategy(), 0..3000),
        removes in prop::collection::vec(key_strategy(), 0..500),
    ) {
        let mut map = ExpanseMap::new();
        for &k in &keys { map.insert(k, value_of(k)); }
        for &k in &removes { map.remove(k); }
        let want: Vec<(u64, u64)> = map.iter().collect();
        prop_assert_eq!(&map.iter_batched().collect::<Vec<_>>(), &want);
        prop_assert_eq!(&map.iter_batched_n::<1>().collect::<Vec<_>>(), &want);
        prop_assert_eq!(&map.iter_batched_n::<5>().collect::<Vec<_>>(), &want);
        prop_assert_eq!(&map.iter_batched_n::<33>().collect::<Vec<_>>(), &want);
    }

    #[test]
    fn prop_composed_or_over_batched_matches_native(
        ka in prop::collection::vec(key_strategy(), 0..1500),
        kb in prop::collection::vec(key_strategy(), 0..1500),
    ) {
        let a: ExpanseSet = ka.iter().copied().collect();
        let b: ExpanseSet = kb.iter().copied().collect();
        let batched = or_count(a.iter_batched(), b.iter_batched());
        let direct = or_count_direct_peek(&a, &b);
        prop_assert_eq!(batched, or_count(a.iter(), b.iter()));
        prop_assert_eq!(direct, a.union_len(&b));
        prop_assert_eq!(batched, a.union_len(&b));
    }

    #[test]
    fn prop_composed_and_andnot_over_batched_match_native(
        ka in prop::collection::vec(key_strategy(), 0..1500),
        kb in prop::collection::vec(key_strategy(), 0..1500),
    ) {
        let a: ExpanseSet = ka.iter().copied().collect();
        let b: ExpanseSet = kb.iter().copied().collect();
        let batched_and = and_merge(a.iter_batched(), b.iter_batched());
        prop_assert_eq!(batched_and, and_merge(a.iter(), b.iter()));
        prop_assert_eq!(batched_and, a.intersection_len(&b));

        let batched_diff = andnot_count(a.iter_batched(), &b);
        prop_assert_eq!(batched_diff, andnot_count(a.iter(), &b));
        prop_assert_eq!(batched_diff, a.difference_len(&b));
    }
}
