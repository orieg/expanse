//! Dependent node visits counted on the real lookup descent (Refs #1249).
//!
//! Two independent records of one probe's descent exist: the validator walker
//! (`probe_visits`, `validate.rs`) and the `descent-visits` counters bumped
//! inside `get` / `contains` themselves. These tests
//!
//! 1. pin the real descent's exact `(edges, branch_b_subarrays, leaf_loads)`
//!    on small constructed trees of each node form, hit and miss;
//! 2. assert the real descent and the walker agree on every probe of the
//!    `instructions.rs` lookup distributions, hits and misses, maps and sets
//!    — the walker-drift gate #1249 names;
//! 3. assert the real descent's hit sums equal the structural census.
//!
//! The feature's counters are per thread, so these tests are safe under the
//! default parallel test runner.

#![cfg(feature = "descent-visits")]
#![cfg(not(miri))]

use expanse_trie::descent_visits::{self, DescentVisits};
use expanse_trie::map::ExpanseMap;
use expanse_trie::set::ExpanseSet;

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

const fn dv(edges_followed: u64, branch_b_subarrays: u64, leaf_loads: u64) -> DescentVisits {
    DescentVisits {
        edges_followed,
        branch_b_subarrays,
        leaf_loads,
    }
}

fn walker(v: expanse_trie::validate::ProbeVisits) -> DescentVisits {
    dv(
        v.edges_followed as u64,
        v.branch_b_subarrays as u64,
        v.leaf_loads as u64,
    )
}

/// The real descent's visits for `map.get(k)`, checked against the walker.
fn map_real(map: &ExpanseMap, k: u64) -> (Option<u64>, DescentVisits) {
    let w = map.probe_visits(k);
    let (got, real) = descent_visits::measure(|| map.get(k));
    assert_eq!(
        got, w.value,
        "get and the walker disagree on the value of {k:#x}"
    );
    assert_eq!(
        real,
        walker(w),
        "real descent and walker disagree on {k:#x}"
    );
    (got, real)
}

fn set_real(set: &ExpanseSet, k: u64) -> (bool, DescentVisits) {
    let w = set.probe_visits(k);
    let (got, real) = descent_visits::measure(|| set.contains(k));
    assert_eq!(got, w.found, "contains and the walker disagree on {k:#x}");
    assert_eq!(
        real,
        walker(w),
        "real descent and walker disagree on {k:#x}"
    );
    (got, real)
}

// -------------------------------------------------------------------------
// 1. Exact counts per node form
// -------------------------------------------------------------------------

#[test]
fn root_leaf_is_one_leaf_load() {
    let mut map = ExpanseMap::new();
    let mut set = ExpanseSet::new();
    for i in 1..=10u64 {
        map.insert(i * 10, i);
        set.insert(i * 10);
    }
    assert_eq!(map.stats().node_counts.branch_l3, 0);
    for i in 1..=10u64 {
        assert_eq!(map_real(&map, i * 10), (Some(i), dv(0, 0, 1)));
        assert_eq!(set_real(&set, i * 10), (true, dv(0, 0, 1)));
    }
    assert_eq!(map_real(&map, 999), (None, dv(0, 0, 1)));
    assert_eq!(set_real(&set, 999), (false, dv(0, 0, 1)));
}

#[test]
fn empty_container_visits_nothing() {
    let map = ExpanseMap::new();
    let set = ExpanseSet::new();
    assert_eq!(map_real(&map, 7), (None, dv(0, 0, 0)));
    assert_eq!(set_real(&set, 7), (false, dv(0, 0, 0)));
}

#[test]
fn branch_u_over_single_key_immediates() {
    let mut map = ExpanseMap::new();
    let mut set = ExpanseSet::new();
    for i in 0..200u64 {
        map.insert(i << 56, i);
        set.insert(i << 56);
    }
    assert_eq!(map.stats().node_counts.branch_u, 1);
    assert_eq!(map.stats().node_counts.immed, 200);
    for i in 0..200u64 {
        assert_eq!(map_real(&map, i << 56), (Some(i), dv(1, 0, 0)));
        assert_eq!(set_real(&set, i << 56), (true, dv(1, 0, 0)));
    }
    assert_eq!(map_real(&map, 250 << 56), (None, dv(1, 0, 0)));
    assert_eq!(set_real(&set, 250 << 56), (false, dv(1, 0, 0)));
}

#[test]
fn nested_branch_u_counts_each_level() {
    let mut map = ExpanseMap::new();
    for i in 0..200u64 {
        for j in 0..200u64 {
            map.insert((i << 56) | (j << 48), j);
        }
    }
    assert_eq!(map.stats().node_counts.branch_u, 201, "one top, 200 below");
    for (i, j) in [(0u64, 0u64), (17, 199), (199, 3)] {
        assert_eq!(
            map_real(&map, (i << 56) | (j << 48)),
            (Some(j), dv(2, 0, 0))
        );
    }
    assert_eq!(map_real(&map, (5 << 56) | (250 << 48)), (None, dv(2, 0, 0)));
}

#[test]
fn branch_l3_over_linear_leaves() {
    let mut map = ExpanseMap::new();
    let mut set = ExpanseSet::new();
    for i in 0..3u64 {
        for j in 1..=15u64 {
            map.insert((i << 56) | j, j);
            set.insert((i << 56) | j);
        }
    }
    assert_eq!(map.stats().node_counts.branch_l3, 1);
    assert_eq!(map.stats().node_counts.leaf_linear, 3);
    assert_eq!(map_real(&map, (2 << 56) | 9), (Some(9), dv(1, 0, 1)));
    assert_eq!(set_real(&set, (2 << 56) | 9), (true, dv(1, 0, 1)));
    // A digit the branch does not hold: the branch only.
    assert_eq!(map_real(&map, (5 << 56) | 1), (None, dv(1, 0, 0)));
    assert_eq!(set_real(&set, (5 << 56) | 1), (false, dv(1, 0, 0)));
    // A held digit, absent low byte: the branch, then the leaf.
    assert_eq!(map_real(&map, 999), (None, dv(1, 0, 1)));
    assert_eq!(set_real(&set, 999), (false, dv(1, 0, 1)));
}

#[test]
fn branch_l7_over_linear_leaves() {
    let mut map = ExpanseMap::new();
    for i in 0..6u64 {
        for j in 1..=10u64 {
            map.insert((i << 56) | j, j);
        }
    }
    assert_eq!(map.stats().node_counts.branch_l7, 1);
    assert_eq!(map_real(&map, (4 << 56) | 1), (Some(1), dv(1, 0, 1)));
    assert_eq!(map_real(&map, (7 << 56) | 1), (None, dv(1, 0, 0)));
}

#[test]
fn branch_b_adds_its_subarray_load() {
    let mut map = ExpanseMap::new();
    let mut set = ExpanseSet::new();
    for i in 0..16u64 {
        for j in 1..=3u64 {
            map.insert((i << 56) | j, 100 + j);
            set.insert((i << 56) | j);
        }
    }
    assert_eq!(map.stats().node_counts.branch_b, 1);
    assert_eq!(map_real(&map, (9 << 56) | 1), (Some(101), dv(1, 1, 1)));
    assert_eq!(set_real(&set, (9 << 56) | 1), (true, dv(1, 1, 1)));
    // Bitmap miss: no subarray load, no leaf.
    assert_eq!(map_real(&map, (20 << 56) | 1), (None, dv(1, 0, 0)));
    assert_eq!(set_real(&set, (20 << 56) | 1), (false, dv(1, 0, 0)));
    // Bitmap hit, leaf miss: subarray and leaf.
    assert_eq!(map_real(&map, 999), (None, dv(1, 1, 1)));
    assert_eq!(set_real(&set, 999), (false, dv(1, 1, 1)));
}

#[test]
fn bitmap_leaf_map_hit_loads_the_value_subarray() {
    let mut map = ExpanseMap::new();
    let mut set = ExpanseSet::new();
    let prefix = 0x0102_0304_0506_0700u64;
    for j in 0..40u64 {
        map.insert(prefix | j, j);
        set.insert(prefix | j);
    }
    assert_eq!(map.stats().node_counts.leaf_bitmap, 1);
    let (got, hit) = map_real(&map, prefix | 7);
    assert_eq!(got, Some(7));
    assert_eq!((hit.branch_b_subarrays, hit.leaf_loads), (0, 2));
    let (_, miss) = map_real(&map, prefix | 200);
    assert_eq!((miss.branch_b_subarrays, miss.leaf_loads), (0, 1));
    assert_eq!(miss.edges_followed, hit.edges_followed);
    // A set's bitmap leaf holds no values: one load, hit or miss.
    let (found, shit) = set_real(&set, prefix | 7);
    assert!(found);
    assert_eq!((shit.branch_b_subarrays, shit.leaf_loads), (0, 1));
    let (found, smiss) = set_real(&set, prefix | 200);
    assert!(!found);
    assert_eq!((smiss.branch_b_subarrays, smiss.leaf_loads), (0, 1));
}

#[test]
fn decode_mismatch_stops_before_the_child() {
    use expanse_trie::node::{BranchU, Edge, LeafBitmap1};

    let mut leaf = LeafBitmap1::new();
    leaf.bitmap.set(0x42);
    let mut skip = Edge::new_node((&raw mut leaf).cast(), 0x0C);
    skip.set_decode_bytes(1, &[0xC4]);
    let mut root_u = BranchU::new();
    root_u.edges[0x77] = skip;
    let root = Edge::new_node((&raw mut root_u).cast(), 0x04);

    for (key, found, want) in [
        (0x77_C4_42u64, true, dv(1, 0, 1)),
        (0x77_C4_43, false, dv(1, 0, 1)),
        // Skipped digit differs: the leaf is never entered.
        (0x77_C5_42, false, dv(1, 0, 0)),
    ] {
        // SAFETY: `root` and everything it reaches are live locals of a
        // well-formed three-level subtree.
        let (got, real) =
            descent_visits::measure(|| unsafe { expanse_trie::get::test_set(&root, key, 3) });
        // SAFETY: as above.
        let w = unsafe { expanse_trie::validate::walk_set_probe_visits(&root, key, 3) };
        assert_eq!(got, found, "{key:#x}");
        assert_eq!(real, want, "{key:#x}");
        assert_eq!(real, walker(w), "{key:#x}");
    }
}

// -------------------------------------------------------------------------
// 2. Real descent == walker over the instructions.rs lookup distributions
// -------------------------------------------------------------------------

const POP: usize = 50_000;

fn keys(dist: &str) -> Vec<u64> {
    let mut rng = XorShift(0x0DDB_1A5E_5EED_0001);
    let mut out = Vec::with_capacity(POP);
    match dist {
        "sequential" => out.extend(0..POP as u64),
        "random" => out.extend((0..POP).map(|_| rng.next())),
        "clustered" => {
            let mut base = 0;
            for i in 0..POP as u64 {
                if i % 256 == 0 {
                    base = rng.next() & !0xFF;
                }
                out.push(base + (i % 256));
            }
        }
        "small" => out.extend((0..POP as u64).map(|i| (i % 12) | ((i / 12) << 32))),
        "dense_leaf" => {
            for _ in 0..(POP / 32) {
                let prefix = rng.next() & !0xFF;
                for j in 0..32 {
                    out.push(prefix | j);
                }
            }
        }
        "linear_leaf" => {
            for _ in 0..(POP / 15) {
                let prefix = rng.next() & !0xFF;
                for j in 0..15 {
                    out.push(prefix | j);
                }
            }
        }
        "sparse" => out.extend((0..POP as u64).map(|i| i << 40)),
        other => panic!("unknown distribution {other}"),
    }
    out
}

/// Absent keys shaped like the population: the generator's own next draws,
/// or a key one step off a present one, rejected on membership.
fn absent(dist: &str, present: &std::collections::HashSet<u64>, n: usize) -> Vec<u64> {
    let mut rng = XorShift(0x5EED_F2E5_0000_0002);
    let mut out = Vec::with_capacity(n);
    let mut i = 0u64;
    while out.len() < n {
        let k = match dist {
            "sequential" => POP as u64 + i,
            "random" => rng.next(),
            "sparse" => (POP as u64 + i) << 40,
            "small" => (i % 16) | ((i / 16) << 32),
            // Clustered and leaf shapes: a random present-like prefix, or a
            // low byte past a run.
            _ => {
                let r = rng.next();
                if i & 1 == 0 { r } else { (r & !0xFF) | 0xF0 }
            }
        };
        i += 1;
        if !present.contains(&k) {
            out.push(k);
        }
    }
    out
}

const DISTS: [&str; 7] = [
    "sequential",
    "random",
    "clustered",
    "small",
    "dense_leaf",
    "linear_leaf",
    "sparse",
];

#[test]
fn real_descent_matches_walker_and_census_on_maps() {
    for dist in DISTS {
        let ks = keys(dist);
        let mut map = ExpanseMap::new();
        for &k in &ks {
            map.insert(k, !k);
        }
        let mut sum = DescentVisits::default();
        for &k in &ks {
            let (got, v) = map_real(&map, k);
            assert_eq!(got, Some(!k), "{dist}");
            sum.edges_followed += v.edges_followed;
            sum.branch_b_subarrays += v.branch_b_subarrays;
            sum.leaf_loads += v.leaf_loads;
        }
        let census = map.probe_visits_census();
        assert_eq!(census.total_keys, ks.len(), "{dist}");
        assert_eq!(
            sum,
            dv(
                census.sum_edges_followed as u64,
                census.sum_branch_b_subarrays as u64,
                census.sum_leaf_loads as u64
            ),
            "{dist}: real hit sums differ from the structural census"
        );
        let present: std::collections::HashSet<u64> = ks.iter().copied().collect();
        for k in absent(dist, &present, 5_000) {
            assert_eq!(map_real(&map, k).0, None, "{dist}");
        }
    }
}

#[test]
fn real_descent_matches_walker_and_census_on_sets() {
    for dist in DISTS {
        let ks = keys(dist);
        let mut set = ExpanseSet::new();
        for &k in &ks {
            set.insert(k);
        }
        let mut sum = DescentVisits::default();
        for &k in &ks {
            let (got, v) = set_real(&set, k);
            assert!(got, "{dist}");
            sum.edges_followed += v.edges_followed;
            sum.branch_b_subarrays += v.branch_b_subarrays;
            sum.leaf_loads += v.leaf_loads;
        }
        let census = set.probe_visits_census();
        assert_eq!(
            sum,
            dv(
                census.sum_edges_followed as u64,
                census.sum_branch_b_subarrays as u64,
                census.sum_leaf_loads as u64
            ),
            "{dist}: real hit sums differ from the structural census"
        );
        let present: std::collections::HashSet<u64> = ks.iter().copied().collect();
        for k in absent(dist, &present, 5_000) {
            assert!(!set_real(&set, k).0, "{dist}");
        }
    }
}

/// The cross-check above is only as strong as the node forms the
/// distributions reach. Pin that they reach every form the counters
/// distinguish, so a generator change that loses one fails here.
#[test]
fn cross_check_distributions_reach_every_counted_form() {
    let mut seen_bb = false;
    let mut seen_bitmap_hit = false;
    let mut seen_immed = false;
    let mut seen_branch_u = false;
    for dist in DISTS {
        let mut map = ExpanseMap::new();
        for k in keys(dist) {
            map.insert(k, k);
        }
        let s = map.stats();
        seen_bb |= s.node_counts.branch_b > 0;
        seen_bitmap_hit |= s.node_counts.leaf_bitmap > 0;
        seen_immed |= s.node_counts.immed > 0;
        seen_branch_u |= s.node_counts.branch_u > 0;
    }
    assert!(seen_bb, "no distribution builds a BranchB");
    assert!(seen_bitmap_hit, "no distribution builds a bitmap leaf");
    assert!(seen_immed, "no distribution builds an immediate");
    assert!(seen_branch_u, "no distribution builds a BranchU");
}

/// The counters see only the calling thread's descents.
#[test]
fn another_threads_probes_do_not_count() {
    descent_visits::reset();
    let theirs = std::thread::spawn(|| {
        let mut map = ExpanseMap::new();
        for i in 0..200u64 {
            map.insert(i << 56, i);
        }
        descent_visits::reset();
        for i in 0..200u64 {
            assert_eq!(map.get(i << 56), Some(i));
        }
        descent_visits::take()
    })
    .join()
    .unwrap();
    assert_eq!(theirs, dv(200, 0, 0), "one BranchU entered per probe");
    assert_eq!(descent_visits::take(), DescentVisits::default());
}
