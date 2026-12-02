//! BIND 9's qp-trie (`lib/dns/qp.c`) through libdns, for the `bind_qp` arms
//! of `docs/benchmarks/dns_names/METHODOLOGY.md` amendment A4.
//!
//! BIND's trie holds no key bytes: a leaf is a pointer and a 32-bit integer,
//! and the trie asks its caller for the leaf's key. The shim
//! (`c/bind_shim.c`) allocates one record per name from the trie's memory
//! context, holding the name in wire form, and stores the name's index as the
//! leaf's integer. Lookups take a `dns_name_t` prepared beforehand
//! ([`BindNames`]), which is what libdns's callers hold.
//!
//! Every lookup is two calls with no inlining across them: the shim's entry
//! point, then libdns's exported function.

use crate::dns_common::World;
use crate::wire_from_key_nul;
use std::os::raw::{c_int, c_void};

unsafe extern "C" {
    fn exp_bind_new() -> *mut c_void;
    fn exp_bind_insert(t: *mut c_void, wire: *const u8, len: usize, index: u32) -> c_int;
    fn exp_bind_compact(t: *mut c_void);
    fn exp_bind_len(t: *mut c_void) -> usize;
    fn exp_bind_inuse(t: *mut c_void) -> usize;
    fn exp_bind_trie_bytes(t: *mut c_void) -> usize;
    fn exp_bind_chunks(t: *mut c_void) -> usize;
    fn exp_bind_record_bytes(t: *mut c_void) -> usize;
    fn exp_bind_free(t: *mut c_void) -> usize;

    fn exp_names_new(n: usize, wire_bytes: usize) -> *mut c_void;
    fn exp_names_set(ns: *mut c_void, i: usize, wire: *const u8, len: usize) -> *const c_void;
    fn exp_names_free(ns: *mut c_void);

    fn exp_bind_key(name: *const c_void, out: *mut u8) -> usize;
    fn exp_bind_key_max() -> usize;

    fn exp_bind_getname(t: *mut c_void, name: *const c_void, out: *mut u32) -> c_int;
    fn exp_bind_getkey(t: *mut c_void, key: *const u8, keylen: usize, out: *mut u32) -> c_int;
    fn exp_bind_ancestor(t: *mut c_void, name: *const c_void, out: *mut u32) -> c_int;
    fn exp_bind_predecessor(t: *mut c_void, name: *const c_void, out: *mut u32) -> c_int;
}

/// A prepared `dns_name_t`, borrowed from the [`BindNames`] that owns it.
#[derive(Clone, Copy)]
pub struct BindName<'a>(*const c_void, std::marker::PhantomData<&'a BindNames>);

/// Names in the form libdns's lookups take, built once outside any timed
/// window: one `dns_name_t` each over a shared block of wire bytes.
pub struct BindNames {
    raw: *mut c_void,
    ptrs: Vec<*const c_void>,
}

impl BindNames {
    /// Prepares the names `wires` holds in wire form.
    pub fn from_wires(wires: &[Vec<u8>]) -> Self {
        let total: usize = wires.iter().map(Vec::len).sum();
        // SAFETY: allocates; no preconditions.
        let raw = unsafe { exp_names_new(wires.len(), total) };
        let ptrs = wires
            .iter()
            .enumerate()
            // SAFETY: `raw` is live, `i` is below the count it was sized for,
            // and `w` is valid for its length; the shim copies the bytes.
            .map(|(i, w)| unsafe { exp_names_set(raw, i, w.as_ptr(), w.len()) })
            .collect();
        Self { raw, ptrs }
    }

    /// Prepares the names the `key_nul` keys encode.
    pub fn from_keys_nul<K: AsRef<[u8]>>(keys: &[K]) -> Self {
        let wires: Vec<Vec<u8>> = keys.iter().map(|k| wire_from_key_nul(k.as_ref())).collect();
        Self::from_wires(&wires)
    }

    /// Number of names.
    pub fn len(&self) -> usize {
        self.ptrs.len()
    }

    /// Whether there is no name.
    pub fn is_empty(&self) -> bool {
        self.ptrs.is_empty()
    }

    /// The `i`-th name.
    #[inline(always)]
    pub fn get(&self, i: usize) -> BindName<'_> {
        BindName(self.ptrs[i], std::marker::PhantomData)
    }

    /// Every name, in order.
    pub fn iter(&self) -> impl Iterator<Item = BindName<'_>> {
        self.ptrs
            .iter()
            .map(|&p| BindName(p, std::marker::PhantomData))
    }

    /// The trie keys of the names, for [`BindTrie::get_key`]: the conversion
    /// `dns_qp_getname` makes on every call, done once here.
    pub fn keys(&self) -> BindKeys {
        // SAFETY: reads a constant.
        let max = unsafe { exp_bind_key_max() };
        let mut buf = vec![0u8; max];
        let mut blob = Vec::new();
        let mut spans = Vec::with_capacity(self.len());
        for &p in &self.ptrs {
            // SAFETY: `p` is a prepared name and `buf` holds `max` bytes,
            // the size of BIND's key type.
            let len = unsafe { exp_bind_key(p, buf.as_mut_ptr()) };
            spans.push((blob.len(), len));
            blob.extend_from_slice(&buf[..len]);
        }
        // BIND's key parameter is a fixed-size array type; the padding keeps
        // any read up to that size inside this allocation.
        blob.resize(blob.len() + max, 0);
        BindKeys { blob, spans }
    }
}

impl Drop for BindNames {
    fn drop(&mut self) {
        // SAFETY: `raw` came from `exp_names_new` and is freed once.
        unsafe { exp_names_free(self.raw) }
    }
}

/// Trie keys computed beforehand, one per name.
pub struct BindKeys {
    blob: Vec<u8>,
    spans: Vec<(usize, usize)>,
}

impl BindKeys {
    /// Number of keys.
    pub fn len(&self) -> usize {
        self.spans.len()
    }

    /// Whether there is no key.
    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    /// (pointer, length) of the `i`-th key.
    #[inline(always)]
    fn span(&self, i: usize) -> (*const u8, usize) {
        let (at, len) = self.spans[i];
        (self.blob[at..].as_ptr(), len)
    }
}

/// BIND 9's single-threaded qp-trie holding the suite's names, the name's
/// index as the value.
pub struct BindTrie(*mut c_void);

impl BindTrie {
    /// An empty trie on a memory context of its own.
    pub fn new() -> Self {
        // SAFETY: allocates; no preconditions.
        Self(unsafe { exp_bind_new() })
    }

    /// Stores `index` under the name `wire` holds; returns whether it was new.
    pub fn insert(&mut self, wire: &[u8], index: u32) -> bool {
        // SAFETY: `self.0` is live and `wire` is valid for its length; the
        // shim copies it and checks it is an absolute uncompressed name.
        unsafe { exp_bind_insert(self.0, wire.as_ptr(), wire.len(), index) == 1 }
    }

    /// Compacts the trie, as BIND's own lookup benchmark does after a load.
    pub fn compact(&mut self) {
        // SAFETY: `self.0` is live and exclusively borrowed.
        unsafe { exp_bind_compact(self.0) }
    }

    /// Number of names.
    pub fn len(&self) -> usize {
        // SAFETY: `self.0` is live.
        unsafe { exp_bind_len(self.0) }
    }

    /// Whether the trie holds no name.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Bytes the trie's memory context holds: its chunks and metadata and
    /// the name records, as the sizes requested of the context.
    pub fn inuse(&self) -> usize {
        // SAFETY: `self.0` is live.
        unsafe { exp_bind_inuse(self.0) }
    }

    /// The trie's own count of its chunks and metadata, name records excluded.
    pub fn trie_bytes(&self) -> usize {
        // SAFETY: `self.0` is live.
        unsafe { exp_bind_trie_bytes(self.0) }
    }

    /// Bytes requested of the context for the name records alone; the rest
    /// of [`BindTrie::inuse`] is the trie.
    pub fn record_bytes(&self) -> usize {
        // SAFETY: `self.0` is live.
        unsafe { exp_bind_record_bytes(self.0) }
    }

    /// Chunks the trie has allocated.
    pub fn chunks(&self) -> usize {
        // SAFETY: `self.0` is live.
        unsafe { exp_bind_chunks(self.0) }
    }

    /// Frees the trie; returns the bytes its context still held after every
    /// record was returned, which a caller checks is zero.
    pub fn free(self) -> usize {
        let raw = self.0;
        std::mem::forget(self);
        // SAFETY: `raw` came from `exp_bind_new` and is freed once.
        unsafe { exp_bind_free(raw) }
    }

    /// Exact lookup by name (`dns_qp_getname`).
    #[inline(always)]
    pub fn get(&self, name: BindName<'_>) -> Option<u64> {
        let mut out = 0u32;
        // SAFETY: `self.0` is live, `name` is a prepared name, and the call
        // reads the trie without mutating it.
        let found = unsafe { exp_bind_getname(self.0, name.0, &mut out) };
        (found == 1).then_some(u64::from(out))
    }

    /// Exact lookup by a key computed beforehand (`dns_qp_getkey`).
    #[inline(always)]
    pub fn get_key(&self, keys: &BindKeys, i: usize) -> Option<u64> {
        let (key, len) = keys.span(i);
        let mut out = 0u32;
        // SAFETY: as `get`; `key` is valid for `len` bytes and is followed by
        // padding the size of BIND's key type.
        let found = unsafe { exp_bind_getkey(self.0, key, len, &mut out) };
        (found == 1).then_some(u64::from(out))
    }

    /// The name itself or its closest ancestor in the trie, in one call
    /// (`dns_qp_lookup`).
    #[inline(always)]
    pub fn ancestor(&self, name: BindName<'_>) -> Option<u64> {
        let mut out = 0u32;
        // SAFETY: as `get`.
        let found = unsafe { exp_bind_ancestor(self.0, name.0, &mut out) };
        (found == 1).then_some(u64::from(out))
    }

    /// The greatest name at or before `name` (`dns_qp_lookup` with an
    /// iterator, then `dns_qpiter_current`). For a name below the smallest
    /// one in the trie the iterator rests on another leaf, so the result is
    /// meaningful only where a predecessor exists.
    #[inline(always)]
    pub fn predecessor(&self, name: BindName<'_>) -> Option<u64> {
        let mut out = 0u32;
        // SAFETY: as `get`.
        let found = unsafe { exp_bind_predecessor(self.0, name.0, &mut out) };
        (found == 1).then_some(u64::from(out))
    }
}

impl Default for BindTrie {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for BindTrie {
    fn drop(&mut self) {
        // SAFETY: `self.0` came from `exp_bind_new` and is freed once.
        unsafe { exp_bind_free(self.0) };
    }
}

/// The wire form of every name of the population, in generator order.
pub fn population_wires(w: &World) -> Vec<Vec<u8>> {
    w.keys_nul.iter().map(|k| wire_from_key_nul(k)).collect()
}

/// A `BindTrie` over the population, built in `order`, compacted and checked:
/// population and every name reading back its index.
pub fn build_bind(w: &World, wires: &[Vec<u8>], order: &[usize]) -> BindTrie {
    let mut t = BindTrie::new();
    fill_bind(&mut t, w, wires, order);
    t
}

/// Inserts the population in `order`, compacts and checks.
pub fn fill_bind(t: &mut BindTrie, w: &World, wires: &[Vec<u8>], order: &[usize]) {
    assert!(w.n <= u32::MAX as usize);
    for &i in order {
        assert!(t.insert(&wires[i], i as u32), "bind_qp: duplicate name");
    }
    t.compact();
    assert_eq!(t.len(), w.n, "bind_qp population");
    let names = BindNames::from_wires(wires);
    let lost = (0..w.n)
        .filter(|&i| t.get(names.get(i)) != Some(i as u64))
        .count();
    assert_eq!(lost, 0, "bind_qp lost names");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dns_common::key_nul;
    use std::collections::BTreeMap;

    #[test]
    fn bind_agrees_with_btreemap() {
        let w = World::new(2_000);
        let wires = population_wires(&w);
        let order = w.build_order("shuffled");
        let trie = build_bind(&w, &wires, &order);
        let btree: BTreeMap<&[u8], u64> = (0..w.n)
            .map(|i| (w.keys_nul[i].as_slice(), i as u64))
            .collect();

        // Exact lookup, by name and by key.
        let probes = w.get_probes(&w.new_sld, false);
        let names = BindNames::from_keys_nul(&probes);
        let keys = names.keys();
        let mut hits = 0;
        for (i, k) in probes.iter().enumerate() {
            let want = btree.get(k.as_slice()).copied();
            assert_eq!(trie.get(names.get(i)), want);
            assert_eq!(trie.get_key(&keys, i), want);
            hits += usize::from(want.is_some());
        }
        assert_eq!(hits, w.hit_idx.len());

        // Predecessor: BIND's order is the byte order of `key_nul`.
        let mut answered = 0;
        for misses in [&w.new_sld, &w.under_sld] {
            let probes = w.miss_probes(misses, key_nul);
            let names = BindNames::from_keys_nul(&probes);
            for (i, k) in probes.iter().enumerate() {
                let want = btree.range(..=k.as_slice()).next_back().map(|(_, v)| *v);
                // A probe below the smallest name has no predecessor; BIND's
                // iterator then rests on another leaf, which is not checked.
                if want.is_some() {
                    assert_eq!(trie.predecessor(names.get(i)), want);
                }
                answered += usize::from(want.is_some());
            }
        }
        assert!(answered > 0);

        // Closest encloser: the loop every arm runs, and the one-call form.
        for p in w.encloser_probes(key_nul) {
            let cuts: Vec<&[u8]> = p.cuts[..p.tries]
                .iter()
                .map(|&c| &p.key[..c as usize])
                .collect();
            let names = BindNames::from_keys_nul(&cuts);
            let found = names.iter().position(|n| trie.get(n).is_some());
            assert_eq!(found, Some(p.tries - 1));
            assert_eq!(trie.get(names.get(p.tries - 1)), Some(p.answer));
            assert_eq!(trie.ancestor(names.get(0)), Some(p.answer));
        }
    }

    #[test]
    fn freed_trie_returns_every_byte() {
        let w = World::new(1_000);
        let wires = population_wires(&w);
        let mut t = BindTrie::new();
        fill_bind(&mut t, &w, &wires, &w.build_order("sorted"));
        let stored: usize = wires.iter().map(Vec::len).sum();
        assert!(t.inuse() > t.record_bytes() && t.record_bytes() > stored);
        assert_eq!(t.free(), 0);
    }
}
