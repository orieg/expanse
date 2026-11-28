//! C qp-trie arms for the DNS-shaped key suite (`docs/benchmarks/dns_names/`).
//!
//! Bench-only and detached from the root workspace; see `Cargo.toml` for why.
//! The pre-registration is amendment A3 of
//! `docs/benchmarks/dns_names/METHODOLOGY.md`.
//!
//! [`KnotTrie`] wraps the qp-trie of Knot DNS (`third_party/knot`,
//! `src/contrib/qp-trie/`), compiled unmodified by `build.rs`. The wrapper is
//! written against Knot's public header: keys are byte strings the trie
//! copies, values are one pointer-sized word.

#[path = "../../expanse/benches/dns_common/mod.rs"]
pub mod dns_common;

use std::os::raw::{c_int, c_void};

const _: () = assert!(
    size_of::<*mut c_void>() == 8,
    "the arms store a u64 in Knot's pointer-sized value"
);

/// The twins named in every payload of this crate's harnesses.
pub const TWINS: [&str; 3] = [
    "std BTreeMap",
    "qp-trie 0.8.2",
    "Knot DNS 3.6.2 qp-trie (a6dada04)",
];

/// Knot's `KNOT_ENOENT`: `-ENOENT`, which is 2 on Linux and macOS.
const KNOT_ENOENT: c_int = -2;

#[repr(C)]
struct RawTrie {
    _opaque: [u8; 0],
}
#[repr(C)]
struct RawMm {
    _opaque: [u8; 0],
}

unsafe extern "C" {
    fn trie_create(mm: *mut RawMm) -> *mut RawTrie;
    fn trie_free(tbl: *mut RawTrie);
    fn trie_weight(tbl: *const RawTrie) -> usize;
    fn trie_get_try(tbl: *mut RawTrie, key: *const u8, len: u32) -> *mut *mut c_void;
    fn trie_get_ins(tbl: *mut RawTrie, key: *const u8, len: u32) -> *mut *mut c_void;
    fn trie_get_leq(
        tbl: *mut RawTrie,
        key: *const u8,
        len: u32,
        val: *mut *mut *mut c_void,
    ) -> c_int;

    fn exp_knot_counting_mm() -> *mut RawMm;
    fn exp_knot_live_bytes() -> usize;
    fn exp_knot_live_allocs() -> usize;
}

/// Knot DNS's qp-trie holding `u64` values under byte-string keys.
pub struct KnotTrie(*mut RawTrie);

impl KnotTrie {
    /// An empty trie on the C allocator.
    pub fn new() -> Self {
        // SAFETY: a null context selects Knot's default allocator.
        Self::from_raw(unsafe { trie_create(std::ptr::null_mut()) })
    }

    /// An empty trie whose every allocation is recorded by the shim's
    /// counting context ([`counted_bytes`], [`counted_allocs`]). The counters
    /// are process-global: one counted trie at a time.
    pub fn new_counted() -> Self {
        // SAFETY: the shim returns a static, initialised context that
        // outlives every trie.
        Self::from_raw(unsafe { trie_create(exp_knot_counting_mm()) })
    }

    fn from_raw(raw: *mut RawTrie) -> Self {
        assert!(!raw.is_null(), "trie_create failed");
        Self(raw)
    }

    /// Stores `value` under `key`; returns whether the key was new.
    pub fn insert(&mut self, key: &[u8], value: u64) -> bool {
        let before = self.len();
        // SAFETY: `self.0` is a live trie, and `key` is valid for `len` bytes
        // for the call; the trie copies it.
        let slot = unsafe { trie_get_ins(self.0, key.as_ptr(), key_len(key)) };
        assert!(!slot.is_null(), "trie_get_ins failed");
        // SAFETY: a non-null slot points at the key's value word, valid until
        // the next mutation.
        unsafe { *slot = value as usize as *mut c_void };
        self.len() != before
    }

    /// The value stored under `key`.
    #[inline(always)]
    pub fn get(&self, key: &[u8]) -> Option<u64> {
        // SAFETY: `self.0` is a live trie and `key` is valid for `len` bytes.
        // The lookup does not mutate, and `&self` rules out a concurrent one.
        let slot = unsafe { trie_get_try(self.0, key.as_ptr(), key.len() as u32) };
        if slot.is_null() {
            None
        } else {
            // SAFETY: a non-null slot points at an initialised value word.
            Some(unsafe { *slot } as usize as u64)
        }
    }

    /// The value of the greatest key at or before `key`.
    #[inline(always)]
    pub fn get_leq(&self, key: &[u8]) -> Option<u64> {
        let mut slot: *mut *mut c_void = std::ptr::null_mut();
        // SAFETY: as `get`; `slot` is a valid out-pointer for the call.
        let rc = unsafe { trie_get_leq(self.0, key.as_ptr(), key.len() as u32, &mut slot) };
        if rc == 0 || rc == 1 {
            // SAFETY: on an exact match (0) or a previous key (1) Knot sets
            // `slot` to that key's initialised value word.
            Some(unsafe { *slot } as usize as u64)
        } else {
            assert_eq!(rc, KNOT_ENOENT, "trie_get_leq failed");
            None
        }
    }

    /// Number of keys.
    pub fn len(&self) -> usize {
        // SAFETY: `self.0` is a live trie.
        unsafe { trie_weight(self.0) }
    }

    /// Whether the trie holds no key.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Default for KnotTrie {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for KnotTrie {
    fn drop(&mut self) {
        // SAFETY: `self.0` came from `trie_create` and is freed once.
        unsafe { trie_free(self.0) }
    }
}

fn key_len(key: &[u8]) -> u32 {
    u32::try_from(key.len()).expect("key length fits Knot's u32")
}

/// Requested bytes of the allocations a counted trie holds live.
pub fn counted_bytes() -> usize {
    // SAFETY: reads a process-global counter; no preconditions.
    unsafe { exp_knot_live_bytes() }
}

/// Live allocations of a counted trie.
pub fn counted_allocs() -> usize {
    // SAFETY: as `counted_bytes`.
    unsafe { exp_knot_live_allocs() }
}

/// `KnotTrie` over `key_nul`, checked: population and every key reading back
/// its value.
pub fn build_knot(w: &dns_common::World, order: &[usize]) -> KnotTrie {
    let mut t = KnotTrie::new();
    fill_knot(&mut t, w, order);
    t
}

/// Inserts the population in `order` and checks it.
pub fn fill_knot(t: &mut KnotTrie, w: &dns_common::World, order: &[usize]) {
    for &i in order {
        assert!(t.insert(&w.keys_nul[i], i as u64), "knot_qp: duplicate key");
    }
    assert_eq!(t.len(), w.n, "knot_qp population");
    let lost = (0..w.n)
        .filter(|&i| t.get(&w.keys_nul[i]) != Some(i as u64))
        .count();
    assert_eq!(lost, 0, "knot_qp lost keys");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn knot_agrees_with_btreemap_on_get_and_leq() {
        let w = dns_common::World::new(2_000);
        let order = w.build_order("shuffled");
        let knot = build_knot(&w, &order);
        let btree: BTreeMap<&[u8], u64> = (0..w.n)
            .map(|i| (w.keys_nul[i].as_slice(), i as u64))
            .collect();
        let mut hits = 0;
        for k in w.get_probes(&w.new_sld, false) {
            assert_eq!(knot.get(&k), btree.get(k.as_slice()).copied());
            hits += usize::from(knot.get(&k).is_some());
        }
        assert_eq!(hits, w.hit_idx.len());
        let mut answered = 0;
        for misses in [&w.new_sld, &w.under_sld] {
            for k in w.miss_probes(misses, dns_common::key_nul) {
                let want = btree.range(..=k.as_slice()).next_back().map(|(_, v)| *v);
                assert_eq!(knot.get_leq(&k), want);
                answered += usize::from(want.is_some());
            }
        }
        assert!(answered > 0);
    }

    #[test]
    fn counted_trie_returns_every_byte() {
        let w = dns_common::World::new(1_000);
        let order = w.build_order("sorted");
        assert_eq!((counted_bytes(), counted_allocs()), (0, 0));
        let mut t = KnotTrie::new_counted();
        fill_knot(&mut t, &w, &order);
        let keys: usize = w.keys_nul.iter().map(Vec::len).sum();
        assert!(counted_bytes() > keys, "the trie copies its keys");
        assert!(counted_allocs() >= w.n);
        drop(t);
        assert_eq!((counted_bytes(), counted_allocs()), (0, 0));
    }
}
