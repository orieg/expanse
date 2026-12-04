//! Optimistic removals keep every `BranchU` above its demotion floor
//! (Refs #1079).
//!
//! An optimistic removal whose child empties nulls that child's slot in a
//! `BranchU` parent in place. Before #1079 it did so unconditionally, and a
//! branch could sit at or below `BRANCHU_TO_B_DOWN` (160 digits) where the
//! plain engine would have demoted it to a `BranchB`; `validate()` rejected
//! the tree. Every such store now goes through one routine,
//! `sync::null_branch_u_slot`, which falls back to the exclusive remove
//! (`BranchSplitKind::DemoteU`) when the store would reach the floor, and the
//! exclusive remove demotes the branch.
//!
//! This file holds the wrapper-level reproductions for the map and the set,
//! a drain that validates after every removal, and the structural census of
//! the routine's call sites. The bytes map and the string map keep their
//! reproductions beside their private validators (`bytesmap::tests`,
//! `strmap::tests`).
// Kept as its own attribute, in this exact form, for the nightly Miri shard
// census (`scripts/check_miri_shards.py`). Each test builds and validates
// trees of hundreds of keys after every step; the Miri-visible regression
// test lives in the Tier-1 filter instead
// (`sync::tests::map_wrapper_survives_the_root_promotion_under_miri`).
#![cfg(not(miri))]
#![cfg(all(feature = "std", target_pointer_width = "64"))]

use expanse_trie::map::ExpanseMap;
use expanse_trie::set::ExpanseSet;
use expanse_trie::sync::{SyncExpanseMap, SyncExpanseSet};

fn splitmix64(i: u64) -> u64 {
    let mut z = i.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// The issue's reproduction on the map wrapper: 400 keys put the root at a
/// `BranchU` (203 distinct top digits), and removing every other key leaves
/// 145, at or below the demotion floor. Red on `main` before #1079, which
/// left the root uncompressed below its floor.
#[test]
fn sync_map_remove_keeps_branch_u_above_its_floor() {
    let map = SyncExpanseMap::new();
    for i in 0..400u64 {
        map.insert(splitmix64(i), i);
    }
    map.with_locked(|m| m.validate_defensive())
        .expect("precondition: valid before the removals");
    assert_eq!(
        map.with_locked(|m| m.stats().node_counts.branch_u),
        1,
        "precondition: the root is an uncompressed branch"
    );
    for i in (0..400u64).step_by(2) {
        assert_eq!(map.remove(splitmix64(i)), Some(i));
    }
    map.with_locked(|m| m.validate_defensive())
        .expect("the removals left a valid tree");
    assert_eq!(
        map.with_locked(|m| m.stats().node_counts.branch_u),
        0,
        "the root crossed its floor and was demoted"
    );
    for i in 0..400u64 {
        let want = (i % 2 != 0).then_some(i);
        assert_eq!(map.get(splitmix64(i)), want, "key {i}");
    }
    // The plain engine on the same sequence is the control: it demotes.
    let mut plain = ExpanseMap::new();
    for i in 0..400u64 {
        plain.insert(splitmix64(i), i);
    }
    for i in (0..400u64).step_by(2) {
        plain.remove(splitmix64(i));
    }
    plain.validate();
}

/// As above, on the set wrapper (`set.rs` reported the same message).
#[test]
fn sync_set_remove_keeps_branch_u_above_its_floor() {
    let set = SyncExpanseSet::new();
    for i in 0..400u64 {
        set.insert(splitmix64(i));
    }
    set.with_locked(|s| s.validate_defensive())
        .expect("precondition: valid before the removals");
    assert_eq!(
        set.with_locked(|s| s.stats().node_counts.branch_u),
        1,
        "precondition: the root is an uncompressed branch"
    );
    for i in (0..400u64).step_by(2) {
        assert!(set.remove(splitmix64(i)));
    }
    set.with_locked(|s| s.validate_defensive())
        .expect("the removals left a valid tree");
    assert_eq!(
        set.with_locked(|s| s.stats().node_counts.branch_u),
        0,
        "the root crossed its floor and was demoted"
    );
    for i in 0..400u64 {
        assert_eq!(set.contains(splitmix64(i)), i % 2 != 0, "key {i}");
    }
    let mut plain = ExpanseSet::new();
    for i in 0..400u64 {
        plain.insert(splitmix64(i));
    }
    for i in (0..400u64).step_by(2) {
        plain.remove(splitmix64(i));
    }
    plain.validate();
}

/// Keys that put a `BranchU` below the top of the tree: two top digits (a
/// linear root branch), 200 level-7 digits under each (a `BranchU` apiece),
/// and two keys under each level-7 digit (a two-key immediate). 800 keys.
/// The exclusive map removal reads a `BranchU`'s live slots from a lower
/// bound kept in its header (#1679), and inserts never move that bound. A
/// root of 256 one-key digits is drained with refills between the removals,
/// so the bound falls below the live slots; the tree validates after every
/// step (the validator rejects a bound above the live slots and a branch at
/// or below its floor), and the branch is demoted once 160 digits remain.
#[test]
fn map_remove_lower_bound_survives_refills() {
    let mut map = ExpanseMap::new();
    let key = |d: u64| (d << 56) | 0x00AB_CDEF;
    for d in 0..256u64 {
        map.insert(key(d), d);
    }
    assert_eq!(
        map.stats().node_counts.branch_u,
        1,
        "precondition: an uncompressed root"
    );
    let mut live: Vec<bool> = vec![true; 256];
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    let mut demoted_at = None;
    let mut refills = 0u32;
    for step in 0..2_000u32 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let d = (x % 256) as usize;
        // Three removals for every refill, so the population drains. The
        // choice reads bits above the digit: `x % 4` would only ever pick a
        // refill for a digit that is a multiple of 4, which is never removed.
        if (x >> 32).is_multiple_of(4) {
            if !live[d] {
                refills += 1;
                map.insert(key(d as u64), d as u64);
                live[d] = true;
            }
        } else if live[d] {
            assert_eq!(map.remove(key(d as u64)), Some(d as u64), "step {step}");
            live[d] = false;
        }
        map.validate_defensive()
            .unwrap_or_else(|e| panic!("step {step}: {e}"));
        let n = live.iter().filter(|&&l| l).count();
        if demoted_at.is_none() && map.stats().node_counts.branch_u == 0 {
            demoted_at = Some(n);
        }
        if n < 100 {
            break;
        }
    }
    assert!(refills > 0, "the drain refilled no removed digit");
    assert_eq!(
        demoted_at,
        Some(expanse_trie::types::BRANCHU_TO_B_DOWN),
        "the root is demoted when the removal reaches the floor"
    );
    for d in 0..256u64 {
        assert_eq!(map.get(key(d)), live[d as usize].then_some(d), "digit {d}");
    }
}

/// The set twin of `map_remove_lower_bound_survives_refills`: the exclusive
/// set removal reads the same header bound, so the same drain with refills
/// validates after every step and demotes the root at the floor.
#[test]
fn set_remove_lower_bound_survives_refills() {
    let mut set = ExpanseSet::new();
    let key = |d: u64| (d << 56) | 0x00AB_CDEF;
    for d in 0..256u64 {
        set.insert(key(d));
    }
    assert_eq!(
        set.stats().node_counts.branch_u,
        1,
        "precondition: an uncompressed root"
    );
    let mut live: Vec<bool> = vec![true; 256];
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    let mut demoted_at = None;
    let mut refills = 0u32;
    for step in 0..2_000u32 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let d = (x % 256) as usize;
        // Three removals for every refill, so the population drains. The
        // choice reads bits above the digit: `x % 4` would only ever pick a
        // refill for a digit that is a multiple of 4, which is never removed.
        if (x >> 32).is_multiple_of(4) {
            if !live[d] {
                refills += 1;
                set.insert(key(d as u64));
                live[d] = true;
            }
        } else if live[d] {
            assert!(set.remove(key(d as u64)), "step {step}");
            live[d] = false;
        }
        set.validate_defensive()
            .unwrap_or_else(|e| panic!("step {step}: {e}"));
        let n = live.iter().filter(|&&l| l).count();
        if demoted_at.is_none() && set.stats().node_counts.branch_u == 0 {
            demoted_at = Some(n);
        }
        if n < 100 {
            break;
        }
    }
    assert!(refills > 0, "the drain refilled no removed digit");
    assert_eq!(
        demoted_at,
        Some(expanse_trie::types::BRANCHU_TO_B_DOWN),
        "the root is demoted when the removal reaches the floor"
    );
    for d in 0..256u64 {
        assert_eq!(set.contains(key(d)), live[d as usize], "digit {d}");
    }
}

fn deep_keys() -> Vec<u64> {
    let mut keys = Vec::new();
    for top in [0x11u64, 0x22] {
        for d7 in 0..200u64 {
            for low in [0x01u64, 0x02] {
                keys.push((top << 56) | (d7 << 48) | (0x0033_4455_6677 << 8) | low);
            }
        }
    }
    keys
}

/// Fisher–Yates with the file's splitmix64, so the drain order is fixed.
fn shuffled(mut keys: Vec<u64>, seed: u64) -> Vec<u64> {
    for i in (1..keys.len()).rev() {
        let j = (splitmix64(seed ^ i as u64) % (i as u64 + 1)) as usize;
        keys.swap(i, j);
    }
    keys
}

/// Drains a tree with a `BranchU` at level 7 under each of two top digits,
/// in a shuffled order, validating after every removal: every crossing of
/// the floor, in both branches, is checked at the step it happens, and the
/// tree ends empty. Red before #1079 at the first removal that left a
/// branch at its floor.
#[test]
fn sync_map_deep_drain_validates_after_every_removal() {
    let keys = deep_keys();
    let map = SyncExpanseMap::new();
    for (i, &k) in keys.iter().enumerate() {
        map.insert(k, i as u64);
    }
    map.with_locked(|m| m.validate_defensive())
        .expect("precondition: valid after the fill");
    assert_eq!(
        map.with_locked(|m| m.stats().node_counts.branch_u),
        2,
        "precondition: an uncompressed branch under each top digit"
    );
    let order = shuffled(keys.clone(), 0x1079);
    for (step, &k) in order.iter().enumerate() {
        assert!(map.remove(k).is_some(), "remove of {k:#x}");
        if let Err(e) = map.with_locked(|m| m.validate_defensive()) {
            panic!("step {step}: after removing {k:#x}: {e}");
        }
    }
    assert_eq!(map.len(), 0);
}

/// The set twin of the deep drain.
#[test]
fn sync_set_deep_drain_validates_after_every_removal() {
    let keys = deep_keys();
    let set = SyncExpanseSet::new();
    for &k in &keys {
        set.insert(k);
    }
    set.with_locked(|s| s.validate_defensive())
        .expect("precondition: valid after the fill");
    assert_eq!(
        set.with_locked(|s| s.stats().node_counts.branch_u),
        2,
        "precondition: an uncompressed branch under each top digit"
    );
    let order = shuffled(keys.clone(), 0x0107_95e7);
    for (step, &k) in order.iter().enumerate() {
        assert!(set.remove(k), "remove of {k:#x}");
        if let Err(e) = set.with_locked(|s| s.validate_defensive()) {
            panic!("step {step}: after removing {k:#x}: {e}");
        }
    }
    assert_eq!(set.len(), 0);
}

/// Strips `//` line comments and `/* */` block comments, leaving string
/// literals intact, so the census below counts code and not prose (AGENTS.md
/// §5: a structural scanner must turn red when the code it guards is
/// commented out). The same routine as `test_fallback_attribution.rs`'s,
/// with the same stated gaps: a character literal holding a quote or a
/// slash is read as ordinary text, and a raw string literal is treated as an
/// ordinary one. None of the scanned files holds such a literal on a line
/// the census counts.
fn strip_comments(src: &str) -> String {
    let b = src.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0usize;
    let mut in_str = false;
    let mut in_line = false;
    let mut block = 0usize;
    while i < b.len() {
        let c = b[i];
        let next = b.get(i + 1).copied();
        if in_line {
            if c == b'\n' {
                in_line = false;
                out.push(c);
            }
            i += 1;
        } else if block > 0 {
            if c == b'*' && next == Some(b'/') {
                block -= 1;
                i += 2;
            } else if c == b'/' && next == Some(b'*') {
                block += 1;
                i += 2;
            } else {
                if c == b'\n' {
                    out.push(c);
                }
                i += 1;
            }
        } else if in_str {
            if c == b'\\' {
                out.push(c);
                if let Some(n) = next {
                    out.push(n);
                }
                i += 2;
                continue;
            }
            if c == b'"' {
                in_str = false;
            }
            out.push(c);
            i += 1;
        } else if c == b'/' && next == Some(b'/') {
            in_line = true;
            i += 2;
        } else if c == b'/' && next == Some(b'*') {
            block = 1;
            i += 2;
        } else {
            if c == b'"' {
                in_str = true;
            }
            out.push(c);
            i += 1;
        }
    }
    String::from_utf8(out).expect("stripping ASCII delimiters preserves UTF-8 boundaries")
}

/// The code of a source file up to its unit-test module, comments stripped.
fn production_code(src: &str) -> String {
    let prod = match src.find("\nmod tests {") {
        Some(pos) => &src[..pos],
        None => src,
    };
    strip_comments(prod)
}

/// The structural census of #1079's fix, one assertion per clause, each
/// shown to turn red on its own mutation (recorded in the PR).
///
/// 1. Six optimistic null stores into a `BranchU` — three in
///    `olc_remove_set`, three in `olc_remove_map_body!` — each call the one
///    routine. Commenting a call out drops the count.
/// 2. The routine holds the only optimistic store of a null edge through
///    `edge_ptr`: a site that stores directly, bypassing the density check,
///    raises the count.
/// 3. The routine is the only producer of the `DemoteU` fallback.
/// 4. The routine decides the floor with the shared predicate
///    (`mutate::branch_u_below_floor`), and so do the exclusive walks' U → B
///    demotions (two per walk file) and the validator; no file compares
///    against `BRANCHU_TO_B_DOWN` by hand outside the predicate itself.
#[test]
fn branch_u_null_stores_route_through_one_routine() {
    let sync = production_code(include_str!("../src/sync.rs"));
    let mutate = production_code(include_str!("../src/mutate.rs"));
    let mutate_map = production_code(include_str!("../src/mutate_map.rs"));
    let validate = production_code(include_str!("../src/validate.rs"));

    // Clause 1: the call sites. Every call passes the ancestor frame.
    assert_eq!(
        sync.matches("null_branch_u_slot(&parent,").count(),
        6,
        "the six optimistic BranchU null stores must each call null_branch_u_slot"
    );

    // Clause 2: no store of a null edge bypasses the routine.
    assert_eq!(
        sync.matches("Edge::store_at::<true>(edge_ptr, Edge::NULL)")
            .count(),
        1,
        "only null_branch_u_slot may store a null edge into a BranchU slot optimistically"
    );

    // Clause 3: one producer of the DemoteU fallback.
    assert_eq!(
        sync.matches("branch_split(BranchSplitKind::DemoteU)")
            .count(),
        1,
        "only null_branch_u_slot may return the DemoteU fallback"
    );

    // Clause 4: one predicate for the floor.
    let pred = "mutate::branch_u_below_floor(";
    assert_eq!(
        sync.matches(pred).count(),
        1,
        "sync.rs: the routine's floor test"
    );
    assert_eq!(
        mutate.matches(pred).count(),
        2,
        "mutate.rs: both walks' U -> B demotion"
    );
    assert_eq!(
        mutate_map.matches(pred).count(),
        2,
        "mutate_map.rs: both walks' U -> B demotion"
    );
    assert_eq!(
        validate.matches(pred).count(),
        1,
        "validate.rs: the BranchU floor check"
    );
    // The predicate's own body is the one hand comparison against the floor.
    let by_hand = |code: &str| {
        code.matches("<= BRANCHU_TO_B_DOWN").count()
            + code.matches("<= crate::types::BRANCHU_TO_B_DOWN").count()
    };
    for (name, code, allowed) in [
        ("sync.rs", &sync, 0),
        ("mutate.rs", &mutate, 1),
        ("mutate_map.rs", &mutate_map, 0),
        ("validate.rs", &validate, 0),
    ] {
        assert_eq!(
            by_hand(code),
            allowed,
            "{name}: compare against the floor through branch_u_below_floor, not by hand"
        );
    }
}

/// The census of #1610's optimistic `BranchB` removal, the twin of the one
/// above, one assertion per clause.
///
/// 1. The six sites that fall back on an emptied child (three per walk) each
///    call `sync::empty_branch_b_slot`, and each call is guarded by the floor
///    test `sync::branch_b_takes_empty` within the eight lines above it.
/// 2. The floor test asks the shared predicate (`mutate::branch_b_below_floor`),
///    as do the exclusive walks' B → L7 demotions (two per walk file) and the
///    validator; no file compares against `BRANCHB_TO_L7_DOWN` by hand
///    outside the predicate itself.
#[test]
fn branch_b_empty_child_routes_through_one_routine() {
    let sync = production_code(include_str!("../src/sync.rs"));
    let mutate = production_code(include_str!("../src/mutate.rs"));
    let mutate_map = production_code(include_str!("../src/mutate_map.rs"));
    let validate = production_code(include_str!("../src/validate.rs"));

    // Clause 1: the call sites, each behind the floor test.
    let call = "empty_branch_b_slot(&parent,";
    let guard = "branch_b_takes_empty(&parent)";
    assert_eq!(
        sync.matches(call).count(),
        6,
        "the six optimistic BranchB emptyings must each call empty_branch_b_slot"
    );
    assert_eq!(
        sync.matches(guard).count(),
        6,
        "each optimistic BranchB emptying must be guarded by branch_b_takes_empty"
    );
    let lines: Vec<&str> = sync.lines().collect();
    for (i, l) in lines.iter().enumerate() {
        if l.contains(call) {
            let from = i.saturating_sub(8);
            assert!(
                lines[from..i].iter().any(|p| p.contains(guard)),
                "the call at production line {} has no branch_b_takes_empty in the eight lines above",
                i + 1
            );
        }
    }

    // Clause 2: one predicate for the floor.
    let pred = "branch_b_below_floor(";
    assert_eq!(
        sync.matches("mutate::branch_b_below_floor(").count(),
        2,
        "sync.rs: the floor test and the routine's debug check"
    );
    assert_eq!(
        mutate.matches("branch_b_below_floor(digits)").count(),
        2,
        "mutate.rs: both walks' B -> L7 demotion"
    );
    assert_eq!(
        mutate_map.matches(pred).count(),
        2,
        "mutate_map.rs: both walks' B -> L7 demotion"
    );
    assert_eq!(
        validate.matches(pred).count(),
        1,
        "validate.rs: the BranchB floor check"
    );
    let by_hand = |code: &str| {
        code.matches("<= BRANCHB_TO_L7_DOWN").count()
            + code.matches("<= crate::types::BRANCHB_TO_L7_DOWN").count()
    };
    for (name, code, allowed) in [
        ("sync.rs", &sync, 0),
        ("mutate.rs", &mutate, 1),
        ("mutate_map.rs", &mutate_map, 0),
        ("validate.rs", &validate, 0),
    ] {
        assert_eq!(
            by_hand(code),
            allowed,
            "{name}: compare against the floor through branch_b_below_floor, not by hand"
        );
    }
}

/// The census of the `ablation-branchu-header-count` maintenance (#1202):
/// every change of a `BranchU` slot between null and non-null that a shared
/// tree can make updates the header child count through one of three
/// helpers, and each clause below turns red on its own mutation (recorded
/// in the PR). Plain trees keep no count, so the flat walks and
/// `algebra_build.rs` call none. The count is checked at run time too, by
/// the validator and by the debug cross-check after every null; this census
/// is what catches a new site that neither test happens to reach.
///
/// 1. Fills: the OCC insert walks of `mutate.rs` and `mutate_map.rs`, and
///    the two optimistic null-slot inserts of `sync.rs`.
/// 2. Nulls: the exclusive removals (two per walk file) and
///    `null_branch_u_slot`, the one optimistic null store (clause 2 above).
/// 3. Counts started: `upgrade_b_to_u` and `full_expanse_branch_u`, the
///    full-expanse materialisation both removal walks call, in `mutate.rs`,
///    and `null_branch_u_slot`'s first count of a branch built before its
///    tree was shared.
#[test]
fn branch_u_count_changes_route_through_the_helpers() {
    let sync = production_code(include_str!("../src/sync.rs"));
    let mutate = production_code(include_str!("../src/mutate.rs"));
    let mutate_map = production_code(include_str!("../src/mutate_map.rs"));
    let algebra_build = production_code(include_str!("../src/algebra_build.rs"));

    let fill = "branch_u_note_fill::<";
    let null = "branch_u_note_null::<";
    let init = "branch_u_init_count::<";
    for (name, code, fills, nulls, inits) in [
        ("mutate.rs", &mutate, 1, 2, 2),
        ("mutate_map.rs", &mutate_map, 1, 2, 0),
        ("sync.rs", &sync, 2, 1, 1),
        ("algebra_build.rs", &algebra_build, 0, 0, 0),
    ] {
        assert_eq!(
            code.matches(fill).count(),
            fills,
            "{name}: BranchU null-slot fills"
        );
        assert_eq!(
            code.matches(null).count(),
            nulls,
            "{name}: BranchU slot nulls"
        );
        assert_eq!(code.matches(init).count(), inits, "{name}: BranchU builds");
    }
}
