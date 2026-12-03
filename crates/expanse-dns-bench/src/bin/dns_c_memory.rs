//! DNS-shaped keys: live heap after the build, with Knot DNS's qp-trie.
//!
//! `docs/benchmarks/dns_names/METHODOLOGY.md` amendment A3. The census of
//! `crates/expanse/benches/dns_memory.rs` with `knot_qp` added. Each arm is
//! built alone from the same names. A Rust arm's bytes are read from a
//! `GlobalAlloc` hook that records the requested `Layout::size` of every
//! allocation; `knot_qp` is built on a Knot allocator context whose callbacks
//! record the requested size of every allocation the trie makes, which is the
//! same quantity. The context's counters must be zero before the build and
//! zero again after `trie_free`, or the run fails.
//!
//! Built with the crate's `bind` feature (amendment A4) the census adds
//! `bind_qp`: BIND 9's trie holds no key bytes, so the arm is charged what
//! its memory context holds after the load and the compaction, which is the
//! trie's chunks and metadata and one name record per leaf, as the sizes
//! requested of the context. The context must hold nothing once the trie
//! and the records are freed, or the run fails.
//!
//! Amendment A9 adds `expanse_dns`: `ExpanseDnsMap` built from the wire
//! names, counted as the other Rust arms are, with its `mem_used()` beside
//! `expanse_direct`'s so the two can be compared within one run.
//!
//! Amendment A11 adds `expanse_dns_shrunk`: the same build followed by
//! `ExpanseDnsMap::shrink_to_fit`, which gives the allocator's empty pages
//! back, as `bind_qp`'s row follows BIND's compaction.
//!
//! Nothing is timed. The counts are exact and identical on every run.
//!
//! # Workload shape
//!
//! | Property | Value |
//! |---|---|
//! | `workload_id` | `dns_c_memory` |
//! | `group` | 7 |
//! | `population` | 1k, 10k, 100k and 1M synthetic names (`dns_common::World`); 1k and 10k under `--quick` |
//! | `insertion_order` | both: `sorted` is ascending key order, `shuffled` a Fisher–Yates permutation from the suite PRNG; one row per order |
//! | `probes_and_reuse` | None: a census, no probe |
//! | `hit_rate` | n/a (no lookup) |
//! | `miss_gen_method` | n/a (no lookup) |
//! | `value_dereference` | n/a; every key is read back once after the census, outside it |
//! | `measured_region` | Nothing is timed. The byte window opens on an empty structure and closes when the last insert returns; names, keys and the build order exist before it opens and are not counted |
//! | `arm_symmetry` | Identical names, values and build order; `u64` payload on every arm. Each arm is charged the keys it stores: `BTreeMap` and `qp-trie` own one `Vec<u8>` per key, cloned at its exact length; `knot_qp` copies each key itself; the Expanse arms store key bytes in their nodes, `expanse_dns` after encoding each wire name itself. `expanse_dns_shrunk` (amendment A11) is `expanse_dns` after `shrink_to_fit()`, counted after the map gave its empty pages back, as `bind_qp` is counted after BIND's compaction; `knot_qp` and the other arms have no such step. Requested bytes on every arm: `Layout::size` for the Rust arms, the `len` Knot passes its allocator for `knot_qp`; the 16-byte size header the counting context puts in front of each Knot block is not counted; with the `bind` feature, `bind_qp` is charged `isc_mem_inuse` of its own context, which holds the trie and the per-leaf name records it needs in place of key bytes |
//! | `statistics` | Exact byte and allocation counts, one per cell, no interval |
//! | `verdict` | **PASS** `[verified: CODE READ]`: requested bytes of the build alone, per arm, in both orders; the Knot counters are checked to return to zero. |

#[cfg(feature = "bind")]
use expanse_dns_bench::bind::{BindTrie, fill_bind};
use expanse_dns_bench::dns_common::{ORDERS, QpTrie, World, cli, emit_with_twins, nul_free};
use expanse_dns_bench::{
    KnotTrie, TWINS, counted_allocs, counted_bytes, fill_knot, wire_from_key_nul,
};
use expanse_trie::strmap::{ExpanseStrMap, NulFreeStr};
use expanse_trie::{ExpanseDnsMap, ExpanseOrderedBytesMap};
use serde_json::{Value, json};
use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Counts the bytes every live allocation requested, and the live allocations.
struct TrackingAlloc;
static LIVE_BYTES: AtomicUsize = AtomicUsize::new(0);
static LIVE_ALLOCS: AtomicUsize = AtomicUsize::new(0);

// SAFETY: forwards every operation to the System allocator unchanged and only
// records the requested size of each live allocation.
unsafe impl GlobalAlloc for TrackingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: delegating to the System allocator with the caller's layout.
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            LIVE_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
            LIVE_ALLOCS.fetch_add(1, Ordering::Relaxed);
        }
        ptr
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE_BYTES.fetch_sub(layout.size(), Ordering::Relaxed);
        LIVE_ALLOCS.fetch_sub(1, Ordering::Relaxed);
        // SAFETY: `ptr` was returned by `alloc` above with this `layout`.
        unsafe { System.dealloc(ptr, layout) };
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: `ptr` was returned by this allocator with `layout`, and the
        // caller guarantees `new_size` is valid for its alignment.
        let out = unsafe { System.realloc(ptr, layout, new_size) };
        if !out.is_null() {
            LIVE_BYTES.fetch_sub(layout.size(), Ordering::Relaxed);
            LIVE_BYTES.fetch_add(new_size, Ordering::Relaxed);
        }
        out
    }
}

#[global_allocator]
static GLOBAL: TrackingAlloc = TrackingAlloc;

/// Bytes and allocations `build` left live, and what it built.
fn census<T>(build: impl FnOnce() -> T) -> (T, usize, usize) {
    let (b0, a0) = (
        LIVE_BYTES.load(Ordering::SeqCst),
        LIVE_ALLOCS.load(Ordering::SeqCst),
    );
    let built = build();
    let bytes = LIVE_BYTES.load(Ordering::SeqCst) - b0;
    let allocs = LIVE_ALLOCS.load(Ordering::SeqCst) - a0;
    (built, bytes, allocs)
}

fn row(n: usize, order: &str, arm: &str, bytes: usize, allocs: usize) -> Value {
    json!({
        "population": n,
        "order": order,
        "arm": arm,
        "requested_bytes": bytes,
        "allocations": allocs,
        "bytes_per_name": bytes as f64 / n as f64,
    })
}

/// The row with the map's own byte count beside the allocator's.
fn with_mem_used(mut r: Value, mem_used: usize) -> Value {
    r.as_object_mut()
        .expect("row object")
        .insert("mem_used".into(), json!(mem_used));
    r
}

fn main() {
    let cli = cli();
    let mut rows = Vec::new();
    for &n in &cli.pops {
        let w = World::new(n);
        let stored: usize = w.keys_nul.iter().map(Vec::len).sum();
        let wires: Vec<Vec<u8>> = w.keys_nul.iter().map(|k| wire_from_key_nul(k)).collect();
        for order in ORDERS {
            let build = w.build_order(order);
            let first = rows.len();

            let (m, bytes, allocs) = census(|| {
                let mut m = ExpanseOrderedBytesMap::new();
                for &i in &build {
                    m.insert(&w.keys_nul[i], i as u64);
                }
                m
            });
            assert!((0..n).all(|i| m.get(&w.keys_nul[i]) == Some(i as u64)));
            rows.push(row(n, order, "expanse_ordered", bytes, allocs));
            drop(m);

            let (m, bytes, allocs) = census(|| {
                let mut m = ExpanseStrMap::new();
                for &i in &build {
                    let key = NulFreeStr::new(&w.keys_direct[i]).expect("key_direct is NUL-free");
                    m.insert(key, i as u64);
                }
                m
            });
            assert!((0..n).all(|i| m.get(nul_free(&w.keys_direct[i])) == Some(i as u64)));
            rows.push(with_mem_used(
                row(n, order, "expanse_direct", bytes, allocs),
                m.mem_used(),
            ));
            drop(m);

            let (m, bytes, allocs) = census(|| {
                let mut m = ExpanseDnsMap::new();
                for &i in &build {
                    m.insert(&wires[i], i as u64).expect("a wire name");
                }
                m
            });
            assert_eq!(m.len() as usize, n, "expanse_dns population");
            assert!((0..n).all(|i| m.get(&wires[i]) == Some(i as u64)));
            rows.push(with_mem_used(
                row(n, order, "expanse_dns", bytes, allocs),
                m.mem_used(),
            ));
            drop(m);

            // A11: the same build, then the map's idle pages given back.
            let (m, bytes, allocs) = census(|| {
                let mut m = ExpanseDnsMap::new();
                for &i in &build {
                    m.insert(&wires[i], i as u64).expect("a wire name");
                }
                m.shrink_to_fit();
                m
            });
            assert!((0..n).all(|i| m.get(&wires[i]) == Some(i as u64)));
            rows.push(with_mem_used(
                row(n, order, "expanse_dns_shrunk", bytes, allocs),
                m.mem_used(),
            ));
            drop(m);

            let (m, bytes, allocs) = census(|| {
                let mut m: BTreeMap<Vec<u8>, u64> = BTreeMap::new();
                for &i in &build {
                    m.insert(w.keys_nul[i].clone(), i as u64);
                }
                m
            });
            assert!((0..n).all(|i| m.get(w.keys_nul[i].as_slice()) == Some(&(i as u64))));
            rows.push(row(n, order, "btreemap", bytes, allocs));
            drop(m);

            let (m, bytes, allocs) = census(|| {
                let mut m: QpTrie<Vec<u8>, u64> = QpTrie::new();
                for &i in &build {
                    m.insert(w.keys_nul[i].clone(), i as u64);
                }
                m
            });
            assert!((0..n).all(|i| m.get(&w.keys_nul[i][..]) == Some(&(i as u64))));
            rows.push(row(n, order, "qp_trie", bytes, allocs));
            drop(m);

            // Knot allocates through its own context, not through the Rust
            // hook. Control: the context holds nothing before the build and
            // nothing after the trie is freed.
            assert_eq!(
                (counted_bytes(), counted_allocs()),
                (0, 0),
                "knot_qp: counters not at zero before the build"
            );
            let mut t = KnotTrie::new_counted();
            fill_knot(&mut t, &w, &build);
            let (bytes, allocs) = (counted_bytes(), counted_allocs());
            assert!(
                bytes > stored,
                "knot_qp: fewer bytes than the keys it copies"
            );
            rows.push(row(n, order, "knot_qp", bytes, allocs));
            drop(t);
            assert_eq!(
                (counted_bytes(), counted_allocs()),
                (0, 0),
                "knot_qp: bytes outstanding after trie_free"
            );

            #[cfg(feature = "bind")]
            {
                let mut t = BindTrie::new();
                let empty = t.inuse();
                fill_bind(&mut t, &w, &wires, &build);
                let bytes = t.inuse();
                let wire_bytes: usize = wires.iter().map(Vec::len).sum();
                assert!(
                    bytes > wire_bytes,
                    "bind_qp: fewer bytes than its name records"
                );
                let mut r = row(n, order, "bind_qp", bytes, n + t.chunks());
                let o = r.as_object_mut().expect("row object");
                // `allocations` is the name records plus the trie's chunks;
                // the context's own bookkeeping allocations are not in it.
                o.insert("name_record_bytes".into(), json!(t.record_bytes()));
                o.insert("qp_memusage_bytes".into(), json!(t.trie_bytes()));
                o.insert("chunks".into(), json!(t.chunks()));
                o.insert("empty_context_bytes".into(), json!(empty));
                o.insert("wire_name_bytes".into(), json!(wire_bytes));
                rows.push(r);
                assert_eq!(t.free(), 0, "bind_qp: bytes outstanding after the free");
            }

            for r in &mut rows[first..] {
                r.as_object_mut()
                    .expect("row object")
                    .insert("key_nul_bytes".into(), json!(stored));
            }
        }
    }
    emit_with_twins("dns_c_memory", &cli, "memory", rows, &TWINS);
}
