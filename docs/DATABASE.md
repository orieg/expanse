# Expanse for Database Engine Subsystems: Architecture & Implementation Patterns

This document details the architectural principles, algorithmic mechanics, and concrete implementation patterns for integrating **Expanse** into modern database storage engines, analytical query processors, full-text search systems, and distributed transaction managers.

---

## 1. Architectural Overview & Value Proposition

Modern relational databases (RDBMS), analytical OLAP engines, full-text search systems, and distributed key-value stores rely on core in-memory data structures that dictate engine throughput, memory amplification, and concurrency scaling.

Expanse provides modern, clean-room 64-bit digital trie primitives designed for contemporary microarchitectures (64-byte cache lines, hardware POPCNT/TZCNT, SIMD vectorization, and optimistic concurrency control):

```
┌──────────────────────────────────────────────────────────────────────────────────────────────────┐
│                                 DATABASE ENGINE SUBSYSTEMS                                       │
├────────────────────────┬────────────────────────┬────────────────────────┬───────────────────────┤
│ Search & OLAP          │ Transaction / Storage  │ Columnar & Time-Series │ Index & Execution     │
├────────────────────────┼────────────────────────┼────────────────────────┼───────────────────────┤
│ Inverted Index Postings│ MVCC Visibility Maps   │ High-Cardinality Dictionaries │ Secondary Index / MemTable│
│ Boolean Set Filters    │ Active Transaction IDs │ Symbol & Label Tables  │ Range Scans & Paging  │
│ Fast Skip-Lists (WAND) │ Vacuum / Ghost Cleanup │ Prefix-Compressed Paths│ Off-Heap Shared IPC   │
├────────────────────────┼────────────────────────┼────────────────────────┼───────────────────────┤
│ ExpanseSet (Judy1)     │ SyncExpanseSet (OCC)   │ ExpanseStrMap (JudySL) │ ExpanseMap (JudyL)    │
│ 0.07–0.36 B/docID      │ 0-RWLock Nanosecond    │ Cross-Chunk 8B Folding │ O(depth) Rebalance-Free│
└────────────────────────┴────────────────────────┴────────────────────────┴───────────────────────┘
```

### 1.1 Structural Advantage Over Traditional DB Primitives

| Subsystem Requirement | Traditional DB Primitives | Expanse Structural Primitives | Expanse Advantage |
|---|---|---|---|
| **Posting Lists / Doc-ID Sets** | Roaring Bitmaps, Elias-Fano, PFOR-DELTA | `ExpanseSet` (Judy1) | **0.07–0.36 B/docID** on clustered keys (set: presence only); bitwise operations directly over trie nodes without 8 KiB buffer inflation. |
| **MVCC Read Visibility** | RWLock-guarded Arrays, HashSets, Snapshot Bitmaps | `SyncExpanseSet` / `SyncExpanseMap` | **Zero reader locks (OCC + EBR)**; single-digit nanosecond point lookups under heavy concurrent vacuum/commit churn. |
| **String & Symbol Dictionaries** | Hash Tables (`std::unordered_map`), Radix Trees | `ExpanseStrMap` (JudySL) / `ExpanseBytesMap` | **Cross-chunk prefix compression**; string byte-lexicographical order matches integer order; zero copy. |
| **MemTables & Secondary Indexes** | SkipLists (RocksDB), B-Trees, ART (Adaptive Radix Tree) | `ExpanseMap` (JudyL) | **Deterministic $O(\text{depth})$ bounds** ($\le 8$ levels); zero tree rebalancing; contiguous 64-byte SIMD leaf scans. |
| **Multi-Worker Shared Analytics** *(roadmap — not yet implemented)* | Serialized Arrow IPC buffers, Shared Hash Grids | Position-Independent / Off-Heap Trie Layout | *(target)* Zero-copy shared-memory queries across spawned worker processes (`mmap`/`shm_open`). No `RelOffset` / position-independent layout exists in code today; the trie uses absolute in-process allocations. |

---

## 2. Inverted Indexes & Posting Lists (Search / OLAP Engines)

Inverted indexes in search engines (Lucene, Tantivy, Quickwit) and OLAP engines (ClickHouse, Apache Pinot, StarRocks) index document identifiers (`doc_id` / `row_id`) associated with each term or attribute value.

```
 Term: "database"
   │
   ▼
 ┌───────────────┐
 │ ExpanseSet    │ ───► [Root: 16-byte Edge]
 └───────┬───────┘
         │
         ├── (Sparse: doc_id 42, 105) ──► Immediate Edges (0 bytes heap overhead)
         │
         ├── (Clustered: 10000..10024) ─► LinearLeaf (1-byte remainders, SIMD searched)
         │
         └── (Dense: 200000..200255) ──► BitmapLeaf (256-bit mask, 0.125 B/docID)
```

### 2.1 Memory Packing: ExpanseSet vs Roaring Bitmap

Roaring Bitmaps partition 32-bit integers into chunks of $2^{16}$ (64K) and choose between three container types:
1. `ArrayContainer`: 2 bytes per integer (used when cardinality $< 4096$).
2. `BitmapContainer`: Fixed 8 KiB (8,192 bytes) bitset representing 65,536 integers (0.125 bytes/key at saturation).
3. `RunContainer`: 4 bytes per contiguous run (run start + run length).

**The Inefficiency in Database Workloads:**
- When posting lists contain clustered document IDs with moderate gaps (e.g., matching multi-tenant shards or timestamp-correlated partition keys), Roaring Bitmaps frequently straddle the boundary between `ArrayContainer` and `BitmapContainer`, allocating full 8 KiB containers for sparse populations or paying 2 bytes/docID.
- 64-bit document IDs in distributed databases require multi-level Roaring containers (`Roaring64Map`), introducing additional pointer indirection and hash-map dispatch per 32-bit top half.

**ExpanseSet 64-bit Native Trie Packing:**
`ExpanseSet` operates natively over full 64-bit integer expanses. It continuously compacts node geometries via an adaptive 8-level ladder:
- **Immediate Tagged Edges**: Doc-IDs are stored directly inside the parent edge descriptor for ultra-sparse terms (0 bytes heap overhead).
- **Narrow Pointers & Level Skips**: Common 56-bit or 48-bit prefix chains are folded into parent edge decode bytes, collapsing single-child trie branches into single edges.
- **Class-Sized Linear Leaves**: Doc-ID remainders are packed into contiguous byte-aligned arrays (1, 2, 3, or 4 bytes per key remainder) sized to exact power-of-two slab size classes.
- **256-Bit Bitmap Leaves**: At Level 1, dense runs of 256 keys are represented as 32-byte 256-bit words (`Bitmap256`), yielding **0.07–0.36 bytes per docID** on realistic database cluster distributions. These are set (presence) figures; a map carrying an 8-byte value per key measures 8.56–8.61 B/key on the same dense and clustered keys at 1M *(measured: deterministic `mem_used()` accounting, host-independent; `bytes_per_key` example, workload `example_bytes_per_key`; gated copy `docs/visualizer_data.json` → `memory_budget`)*.

Against Roaring the measured picture is mixed, and mostly a loss. The search suite compares live heap per docID with `roaring::RoaringTreemap` *(measured: reference host — Intel i9-12900F, commit `29f86ddc`; workload: `domain_search_memory`; [`benchmarks/search_inverted_index/results/baseline_memory.json`](benchmarks/search_inverted_index/results/baseline_memory.json))*:

| Distribution, N = 10⁶ | `ExpanseSet` (bits/docID) | `RoaringTreemap` (bits/docID) | Expanse vs Roaring |
|---|--:|--:|---|
| dense | 1.10 | 1.06 | ~tie (1.04×) |
| clustered | 4.06 | 2.59 | 1.6× larger |
| sparse | 7.21 | 2.60 | 2.8× larger |
| shard | 1.22 | 1.07 | 1.14× larger |

Roaring is more compact on most cells, including every small-N cell the suite tabulates; Expanse wins `shard` at N = 10⁵ (7.48 vs 10.73 bits/docID) (suite [README, Pillar 3](benchmarks/search_inverted_index/README.md)). On uniform-random 64-bit keys the set measures **8.21 B/key** at 1M, and **16.31 B/key** on the isolated-key `i << 40` distribution, one 16-byte edge per key *(measured: deterministic `mem_used()` accounting; workload: `example_bytes_per_key`; `docs/visualizer_data.json` → `memory_budget`)*.

### 2.2 Bitwise Set Algebra Directly Over Compressed Trie Nodes

Search engines evaluate boolean queries (`AND`, `OR`, `AND NOT`, `XOR`) by intersecting and unioning posting lists. Traditional posting list decoders decompress compressed byte streams into temporary CPU buffers before performing vector operations.

`ExpanseSet` executes bitwise algebra **directly over compressed trie edges and bitmap leaves** without full bitmap decompression:

```
  Posting List A (ExpanseSet)               Posting List B (ExpanseSet)
  ┌────────────────────────┐                ┌────────────────────────┐
  │ Branch / Bitmap Node   │                │ Branch / Bitmap Node   │
  └───────────┬────────────┘                └───────────┬────────────┘
              │                                         │
              └───────────────────┬─────────────────────┘
                                  │
                                  ▼
                     [ Trie-Edge Intersection ]
                                  │
          ┌───────────────────────┼───────────────────────┐
          ▼                       ▼                       ▼
   [ FullExpanse ∩ Node ]   [ Disjoint Edges ]    [ BitmapLeaf ∩ BitmapLeaf ]
   Result = Node            Result = Null         4 x u64 word AND
   (Zero alloc, O(1))       (Zero alloc, O(1))    + POPCNT per word
```

#### Node-Level Algebra Rules:
1. **FullExpanse Fast-Paths**:

   $`\text{FullExpanse} \cap \text{Node} = \text{Node}`$

   $`\text{FullExpanse} \cup \text{Node} = \text{FullExpanse}`$

   $`\text{FullExpanse} \setminus \text{Node} = \neg \text{Node}`$

2. **Disjoint Subexpanse Pruning**: If two edges at level $L$ have non-overlapping digit masks or diverging decode prefixes, the intersection yields `Null` in a single scalar check without descending into child subtrees.
3. **Word-Parallel Bitmap Leaf Algebra**: Level-1 bitmap leaves (32 bytes = 4 $\times$ `u64`) are intersected as four scalar `u64` ANDs, with a `popcnt` per word for the result population (`Bitmap256::and` / `count_and`, `crates/expanse/src/bits.rs`). The source uses no SIMD intrinsics here; whether the compiler vectorizes the four words is not established.

### 2.3 Skip-Scan Acceleration via $O(\text{depth})$ `next_at_or_after(doc_id)`

In search engines implementing WAND (Weak AND) or Block-Max WAND, query evaluation requires skipping ahead in a posting list to find the next candidate document: `next_doc(target_id)`.

In comparison-based structures (B-Trees) or linked skip-lists, forward skipping incurs $O(\log N)$ branch comparisons or multiple pointer dereferences. In `ExpanseSet`, `next_at_or_after(doc_id)` executes in deterministic $O(\text{depth})$ time ($\le 8$ digit steps):

```rust
use expanse_trie::set::ExpanseSet;

/// Evaluates Boolean AND between two posting lists using O(depth) skip-scans
pub fn intersect_postings(a: &ExpanseSet, b: &ExpanseSet) -> ExpanseSet {
    let mut result = ExpanseSet::new();
    let mut cursor = match a.first() {
        Some(first) => first,
        None => return result,
    };

    while let Some(doc_a) = a.next_at_or_after(cursor) {
        if b.contains(doc_a) {
            result.insert(doc_a);
            cursor = match doc_a.checked_add(1) {
                Some(next) => next,
                None => break,
            };
        } else {
            // Fast skip-scan in list B to jump past unmatchable range
            match b.next_at_or_after(doc_a) {
                Some(doc_b) => cursor = doc_b,
                None => break,
            }
        }
    }
    result
}
```

Measured skip-scan and Boolean-query costs against Roaring, wins and losses, are in the search suite ([`benchmarks/search_inverted_index/`](benchmarks/search_inverted_index/README.md)): the stateless `next_at_or_after` above loses every WAND cell, and the stateful cursor (#340) beats or ties Roaring on the dense cells and trails on sparse deep skips.

---

## 3. MVCC Visibility Maps & Active Transaction Tracking

In Multi-Version Concurrency Control (MVCC) engines (PostgreSQL, CockroachDB, InnoDB, TiKV), table rows are annotated with transaction IDs:
- `xmin`: Creation Transaction ID.
- `xmax`: Deletion / Replacement Transaction ID.

To determine whether a tuple is visible to a reading transaction $T_{\text{read}}$, the database checks:
1. Is `xmin` committed and $`\le T_{\text{read}}.\text{snapshot\_max}`$?
2. Is `xmin` absent from $`T_{\text{read}}.\text{active\_xids}`$ (in-flight transactions at snapshot creation)?
3. Is `xmax` absent, aborted, or $`> T_{\text{read}}.\text{snapshot\_max}`$, or present in $`T_{\text{read}}.\text{active\_xids}`$?

```
 Writer Threads (Txn Begin / Commit / Abort / Vacuum)
       │
       ▼
 ┌─────────────────────────────────────────────────────────┐
 │ SyncExpanseSet (Active XID Tracking)                   │
 │   • Write: per-node version locks (multi-writer OLC);   │
 │     fallback mutex for structural cases                 │
 │   • Memory: Intrusive Epoch-Based Reclamation (EBR)     │
 └────────────────────────────┬────────────────────────────┘
                              │
           ┌───────────────────┴───────────────────┐
           ▼ (Optimistic Walk)                      ▼ (Optimistic Walk)
     Reader Query Thread 1                   Reader Query Thread 2
     • Pins EBR Epoch                        • Pins EBR Epoch
     • Samples node version words            • Samples node version words
     • Validates Hand-Over-Hand              • Validates Hand-Over-Hand
     • Waits while a bracket it samples      • Waits while a bracket it samples
       is open (blocking, not lock-free)       is open (blocking, not lock-free)
     • No lock on the common read path       • No lock on the common read path
```

### 3.1 Eliminating Reader-Writer Locks with `SyncExpanseSet`

Under high OLTP transaction churn, maintaining the active transaction list using global `std::sync::RwLock` or spinlock-guarded hash tables creates severe read-path serialization:
- Every `SELECT` query acquires a read-lock on the shared transaction table to build its snapshot.
- Transaction commits and rollbacks block all readers to modify the active array.

`SyncExpanseSet` takes the reader lock off the common path using **optimistic lock coupling** (Leis et al., DaMoN 2016) coupled with **Epoch-Based Reclamation (EBR)** (`docs/ARCHITECTURE.md` §4.1–§4.2):
- **Optimistic Read Protocol**: Readers register a per-thread handle (`set.reader()`, one per thread) and pin the active epoch. Point lookups (`contains(xid)`) walk the trie hand-over-hand without taking a mutex on the common path. The protocol is **blocking, not lock-free**: a reader waits while a bracket it samples is open, and after a bounded number of restarts it falls back to the writer mutex.
- **Node-Level Version Words**: Every branch node carries a 32-bit (`u32`) version word; a writer holds it odd while it stores into that node and releases it even. The tree-level `SeqVersion` that covers the root state is a separate `AtomicU64`.
- **Concurrent Writers**: Multi-writer OLC (#568) lets writers on disjoint subtrees proceed in parallel, each locking only the direct parent of the node it changes; structural cases and retry exhaustion fall back to a mutex.
- **Safe Memory Reclamation**: When concurrent vacuum or transaction completion shrinks or deletes trie nodes, memory frees are deferred through the EBR collector until all active readers exit their epoch pins.

> **Soundness of the `Sync*` wrappers ([#1086](https://github.com/orieg/expanse/issues/1086)).** Concurrent use of the `Sync*` wrappers used to reach two classes of undefined behaviour from safe code: optimistic plain loads that raced covered writers' stores, and references formed over shared engine state by covered writers. Both are closed on the 64-bit and 32-bit wrappers: shared accesses are atomic words, writers edit through raw pointers, and the 32-bit writer copies a leaf rather than editing it in place (`docs/ARCHITECTURE.md` §4.2). The nightly Miri census (`scripts/miri_ub_sites.py`) records every workload clean, which is an observation at its seed range rather than a proof; a deterministic check that every optimistic answer is validated is still open ([#1189](https://github.com/orieg/expanse/issues/1189)).

### 3.2 High-Throughput MVCC Snapshot Engine Implementation

```rust
use expanse_trie::sync::{SetReader, SyncExpanseSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// Optimistic MVCC Snapshot Manager for High-Churn OLTP Engines.
///
/// Each reading thread registers one `SetReader` (`engine.reader()`) and
/// reuses it: `SyncExpanseSet::reader` registers an epoch slot with the
/// collector, which is not a per-lookup cost to pay.
pub struct MvccEngine {
    active_xids: Arc<SyncExpanseSet>,
    next_xid: AtomicU64,
    oldest_active_xid: AtomicU64,
}

impl MvccEngine {
    pub fn new() -> Self {
        Self {
            active_xids: Arc::new(SyncExpanseSet::new()),
            next_xid: AtomicU64::new(1),
            oldest_active_xid: AtomicU64::new(1),
        }
    }

    /// Transaction Begin: Allocate XID and register as active
    pub fn begin_txn(&self) -> u64 {
        let xid = self.next_xid.fetch_add(1, Ordering::Relaxed);
        self.active_xids.insert(xid);
        xid
    }

    /// Transaction Commit or Abort: Remove from active set
    pub fn end_txn(&self, xid: u64) {
        self.active_xids.remove(xid);
    }

    /// Registers a reader handle for the calling thread; keep it for the
    /// thread's lifetime (`Send`, not `Sync`: one handle per thread).
    pub fn reader(&self) -> SetReader<'_> {
        self.active_xids.reader()
    }

    /// Reader Visibility Check: Returns true if row with creation xmin is visible
    #[inline(always)]
    pub fn is_visible(&self, reader: &SetReader<'_>, xmin: u64, snapshot_xid: u64) -> bool {
        // 1. Transaction created after reader snapshot is not visible
        if xmin > snapshot_xid {
            return false;
        }
        // 2. Optimistic check: if xmin was active at snapshot time, not visible
        !reader.contains(xmin)
    }
}
```

**Measured Concurrency Benchmark** *(measured: reference host — Intel i9-12900F, runs [34881026495](https://github.com/orieg/expanse/actions/runs/34881026495) and [34882381735](https://github.com/orieg/expanse/actions/runs/34882381735), commit `76432c5c`; `benches/concurrency.rs` through `docs/benchmarks/concurrency/scripts/mixed_concurrency.py`, 18 interleaved rounds of 500 ms windows per cell, bounded keyspaces, `docs/benchmarks/concurrency/results/baseline_concurrent_mixed.json` and its second run; workload: `core_concurrency`)*:
- **Read-only** OCC access scales at 16 threads in both runs: `SyncExpanseMap` **361 M ops/s, C(16) = 9.44 [9.43, 9.46]** on u64 keys, with no third-party arm of that key type in the harness; on byte-string keys `SyncExpanseBytesMap` **126 M ops/s (11.03–11.08×)** and `SyncExpanseStrMap` **73.3–75.6 M ops/s (10.63–10.99×)** against `DashMap` at 129–130 M ops/s (8.39–8.46×); `SyncExpanseSet` measured 562 and 415 M ops/s, a level the two runs do not agree on. The `Mutex<Expanse*>` baselines fall to **0.13×–0.30×**.
- **Write-mixed is the weak regime.** At 50/50, `SyncExpanseMap` and `SyncExpanseSet`, which admit concurrent writers (`docs/ARCHITECTURE.md` §4.2), scale to C(16) = **2.23** and **1.93–1.98** with no baseline of their key type here, while the string, bytes and blob wrappers — single-writer at `76432c5c`; their multi-writer paths landed afterwards under #929 and these cells have not been re-measured — fall: `SyncExpanseStrMap` and `SyncExpanseBytesMap` to **0.65×** where `DashMap` scales **7.77×–7.80×** on the same keys (workload: `core_concurrency`). The blob arm's 50/50 cell from that run timed an insert that failed once the arena reached its cap, and is withdrawn (#1280). The 50/50 figure is a **mixed-operation rate** — every thread picks a read or a write per operation in one loop — not a read-scaling result.

---

## 4. High-Cardinality String & Symbol Dictionaries

In columnar engines (DuckDB, ClickHouse, Apache Arrow, Velox) and time-series metric databases (Prometheus, InfluxDB), string and label columns exhibit high cardinality with extensive common prefixes (e.g., URLs, REST paths, device identifiers, hierarchical metric names).

Traditional hash table dictionaries (`std::unordered_map`, Swiss Tables) store full string copies and suffer from:
1. **Memory Inflation**: Long shared prefixes (e.g., `https://api.service.internal/v2/telemetry/metrics/...`) are replicated across every dictionary entry.
2. **Cache Misses & Collision Chains**: Hash tables scatter pointers randomly across memory, thrashing L1/L2 CPU caches.
3. **Loss of Sort Order**: Hash dictionaries require a full secondary sort pass to evaluate lexicographical range queries (`WHERE path >= '/v1/users' AND path < '/v1/users_z'`).

```
 String Key: "users/admin/permissions"
              │
              ├── Chunk 0 (8B): "users/ad"  ──► ExpanseMap Level 1
              │                                   │
              ├── Chunk 1 (8B): "min/perm"  ──► ExpanseMap Level 2
              │                                   │
              └── Chunk 2 (8B): "issions\0" ──► StrSuffix Leaf -> Dict ID: 1042
```

### 4.1 `ExpanseStrMap` (JudySL) Architecture for Dictionaries

`ExpanseStrMap` implements a meta-trie of word-map nodes chunking strings into **8-byte big-endian words**:
- **Numeric Order Equals Lexicographical Order**: Because 8-byte chunks are packed big-endian (`u64::from_be_bytes`), standard 64-bit integer sorting in the underlying `ExpanseMap` preserves byte-for-byte ASCII/UTF-8 lexicographical sort order.
- **Cross-Chunk Tail Collapse**: Unbranched terminal string paths are collapsed directly into `StrSuffix` leaves, eliminating redundant intermediate branch allocations.

### 4.2 Zero-Copy Columnar String Dictionary Block

```rust
use expanse_trie::strmap::{ExpanseStrMap, NulFreeStr};

/// Columnar Dictionary Encoder for Arrow / DuckDB String Vectors
pub struct ColumnarStringDictionary {
    /// String-to-ID forward map (JudySL)
    forward_dict: ExpanseStrMap,
    /// ID-to-String offset storage
    reverse_storage: Vec<u8>,
    reverse_offsets: Vec<u32>,
    next_id: u64,
}

impl ColumnarStringDictionary {
    pub fn new() -> Self {
        Self {
            forward_dict: ExpanseStrMap::new(),
            reverse_storage: Vec::with_capacity(65536),
            reverse_offsets: Vec::with_capacity(4096),
            next_id: 0,
        }
    }

    /// Encodes a string slice into a compact 32-bit dictionary symbol ID.
    /// Keys are NUL-free by construction (`NulFreeStr`); a string carrying a
    /// NUL byte is not representable in a JudySL-style map.
    pub fn encode_or_insert(&mut self, text: &str) -> u32 {
        let bytes = text.as_bytes();
        let key = NulFreeStr::new(bytes).expect("dictionary strings carry no NUL byte");
        if let Some(id) = self.forward_dict.get(key) {
            return id as u32;
        }

        let new_id = self.next_id as u32;
        self.next_id += 1;

        // Store reverse string representation
        let offset = self.reverse_storage.len() as u32;
        self.reverse_offsets.push(offset);
        self.reverse_storage.extend_from_slice(bytes);

        // Insert into forward trie
        self.forward_dict.insert(key, new_id as u64);
        new_id
    }

    /// Evaluates prefix range query: finds all symbol IDs starting with prefix.
    // NB: `ExpanseStrMap::next_at_or_after` / `next_after` take `&self` and a
    // `&NulFreeStr`, and return `Option<(Vec<u8>, NonNull<u64>)>` — the second
    // element is a pointer to the value slot, so the stored id is read by
    // dereferencing it.
    pub fn find_prefix_range(&self, prefix: &str) -> Vec<u32> {
        let mut results = Vec::new();
        let prefix_bytes = prefix.as_bytes();
        let Some(prefix_key) = NulFreeStr::new(prefix_bytes) else {
            return results; // no stored key contains a NUL byte
        };

        let mut cursor = self.forward_dict.next_at_or_after(prefix_key);
        while let Some((matched_bytes, slot)) = cursor {
            if !matched_bytes.starts_with(prefix_bytes) {
                break; // Left prefix range in lexicographical order
            }
            // SAFETY: `slot` points at the live value slot for `matched_bytes`.
            let symbol_id = unsafe { *slot.as_ptr() };
            results.push(symbol_id as u32);
            let matched = NulFreeStr::new(&matched_bytes).expect("stored keys carry no NUL byte");
            cursor = self.forward_dict.next_after(matched);
        }
        results
    }
}
```

**Prefix Compression Efficiency on URL / Metric Datasets**: no committed benchmark measures dictionary memory or iteration rate on a URL or metric-name dataset, so this document carries no figure for it. The string-key comparisons that are measured are in [`benchmarks/hot_comparison/`](benchmarks/hot_comparison/README.md).

### 4.3 Interned Set Domain: Shared Dictionary & Posting-List Sets

When managing inverted indexes, tag filters, or multi-attribute query engines, elements in posting lists are identified by strings or byte slices (term IDs, entity UUIDs, tag names). Operating directly on raw strings within set algebra would duplicate string lookups and thrash memory.

`ExpanseDomainDict` (issue #611) owns a single shared prefix-compressed dictionary (`ExpanseStrMap`) paired with a stable reverse slab arena (`BlobArena`), vending first-class `DomainSet` values:

```rust
use expanse_trie::domain::{DomainError, DomainMismatch, DomainSet, ExpanseDomainDict};

let mut dict = ExpanseDomainDict::new();
let mut set_a = dict.new_set();
let mut set_b = dict.new_set();

// Intern identities and insert into sets
dict.insert(&mut set_a, b"user:8f3c1e")?;
dict.insert(&mut set_b, b"user:8f3c1e")?;
dict.insert(&mut set_b, b"user:999999")?;

// Pure set algebra without touching &mut dict or locking workers:
let set_c = set_a.intersection(&set_b)?;
assert_eq!(set_c.len(), 1);
assert_eq!(set_a.intersection_len(&set_b)?, 1);

// Zero-copy resolution back to borrowed identity slices:
for id in dict.resolve(&set_c)? {
    assert_eq!(id, b"user:8f3c1e");
}
```

**Key Invariants & Design Principles**:
1. **First-Class Value Semantics**: `DomainSet` values are standalone containers managed by standard Rust RAII. Sets are never locked inside an internal table, eliminating manual cleanup leaks in multi-predicate query pipelines.
2. **Pure `&self` Algebra**: Set algebra operations (`intersection`, `union`, `difference`, `intersection_many`) take immutable references and execute pure calculations requiring zero locks on the dictionary.
3. **Prefix Compression & Order Preservation**: Keys are stored in an 8-byte-chunked digital trie, compressing common prefixes. Arbitrary binary slices (including NUL-carrying UUIDs) are escaped via order-preserving byte-stuffing (`0x00 -> [0x01, 0x01]`, `0x01 -> [0x01, 0x02]`), strictly preventing silent NUL truncation while preserving lexicographical order.
4. **Stable Slab Reverse Storage**: Payloads are stored in `BlobArena` using 64-bit global offsets. Memory addresses never move on chunk allocation, and reverse resolution yields uniform borrowed `&[u8]` slices directly from stable chunks.
5. **Memory Accounting Honesty (AGENTS.md §8)**: Introspection accurately distinguishes between dictionary storage (`dict.dictionary_mem_used()`) and individual posting list sets (`set.mem_used()`).

#### Benchmark Suite: Set Algebra & Interned Set Domain

Suite, methodology and reproduction: [`docs/benchmarks/set_algebra/`](benchmarks/set_algebra/README.md),
which also routes to the four algebra harnesses owned by other suites.

Set materialization evolution (#348 direct emission vs v1 merge-insert), $k$-way aggregate algebra (#610 multi-way walk vs pairwise cascade vs Roaring MultiOps), and the interned set domain (#611). Panels 1-2 come from `benches/search_boolean.rs` and panel 3 from `benches/domain.rs` — two harnesses, separate runs, **not a paired comparison**, so no ratio across them is valid *(workloads differ: search_boolean vs domain_interned_set)*.

> **Host and commit are unresolved for every panel, and the figure is not re-measured.** The dataset recorded a single host field and a single commit covering all five sections across both harnesses, and these cells appear in no committed benchmark artifact, so no section's host can be recovered. The earlier tag on this figure — naming Apple Silicon and the reference x86-64 host together at one commit — asserted an attribution the data does not support and has been withdrawn rather than reassigned (§8.10). Re-measuring the `domain` arms on the reference host is what resolves it.

<p align="center">
  <img src="benchmarks/set_algebra/results/bench_domain_algebra.svg" alt="Set Algebra and Interned Set Domain Benchmark Suite" width="100%">
</p>

1. **Direct Emission Materialization (#348)**: Lockstep trie traversal emits the result tree directly without visiting intermediate keys or performing per-element insertions, delivering **30.3× to 37.6× speedups** over the pre-#348 ordered-merge path (`v1`) across dense and clustered key distributions.
2. **$k$-Way Aggregate Walk (#610)**: For $k$-way intersections ($k=5, N=100\text{k}$), simultaneous multi-set traversal prunes subtrees as soon as any operand has an empty expanse and builds zero intermediate trees, achieving a **1,029× speedup** over chained pairwise folds (550 ns vs 566 µs) and outperforming `roaring::MultiOps` (620 ns).
3. **DomainSet Provenance Check (#611)**: Domain brand validation (`self.domain_id == other.domain_id`) is a single predictable branch outside the descent loop. Its cost is **population-dependent, and is not zero** *(measured: reference host — Intel i9-12900F, 8 P-cores + 8 E-cores, 24 logical CPUs, 30 MiB L3, Linux 6.8, rustc 1.98.1, commit `fcca1c0d`; 5 independent whole-harness runs, bench lock held, P-core pin; paired ratio per repetition, 95% percentile bootstrap over repetitions; [`docs/benchmarks/set_algebra/results/bench_domain_algebra.json`](benchmarks/set_algebra/results/bench_domain_algebra.json))*:

   | Arm | Raw `ExpanseSet` | `DomainSet` | Ratio (95% CI) | Verdict |
   |---|---|---|---|---|
   | `intersection()` N=10k | 1860.2 ns | 1897.1 ns | 1.0199 [1.0165, 1.0226] | **+2.0% overhead** |
   | `intersection_len()` N=10k | 288.9 ns | 289.2 ns | 1.0013 [1.0009, 1.0015] | **+0.1% overhead** |
   | `intersection()` N=100k | 10925.2 ns | 10926.9 ns | 1.0002 [0.9970, 1.0034] | not resolved |
   | `intersection_len()` N=100k | 1657.3 ns | 1648.3 ns | 0.9946 [0.9835, 1.0019] | not resolved |

   At N=100k the check is genuinely unresolvable — the base algebra cost dominates it — which is the regime the withdrawn `+0.00 ns` figure was taken in. **It does not generalise**: at N=10k the same check costs a reproducible 2.0% [1.65%, 2.26%] on `intersection()` over five independent runs (re-measured after #701, which pinned the harness's allocator policy; the earlier `intersection_len()` N=10k cell, published as a resolved overhead of about 5%, reads 0.1% since #638 changed the cardinality walk, and is superseded). The claim was therefore not merely over-precise; it was stated at the one population where the effect hides. No instruction-count measurement of these arms exists — `domain` is a wall-clock target with no arm in any Callgrind harness.

4. **Batched Ingestion (#611)**: Chunk amortisation (`dict.insert_batch(&mut set, chunk)`) is **a marginal gain, not a multiple** *(measured: reference host — Intel i9-12900F, 8 P-cores + 8 E-cores, 24 logical CPUs, 30 MiB L3, Linux 6.8, rustc 1.98.1, commit `fcca1c0d`; 5 independent whole-harness runs, bench lock held, P-core pin; paired ratio per repetition, 95% percentile bootstrap over repetitions; [`docs/benchmarks/set_algebra/results/bench_domain_algebra.json`](benchmarks/set_algebra/results/bench_domain_algebra.json))*:

   | Keys | Scalar | Batch-128 | Speedup (95% CI) |
   |---|---|---|---|
   | Text, N=10k | 11.42 M keys/s | 11.73 M keys/s | 1.028× [1.026, 1.029] |
   | Text, N=50k | 10.91 M keys/s | 11.14 M keys/s | 1.021× [1.017, 1.025] |
   | Binary UUID, N=10k | 5.79 M keys/s | 5.84 M keys/s | 1.009× [1.005, 1.013] |
   | Binary UUID, N=50k | 5.97 M keys/s | 6.02 M keys/s | 1.008× [1.007, 1.009] |

   The previously published **>3× speedup** (4.62 M keys/s text, 3.98 M keys/s UUID) is **refuted**: measured throughput is ~2.5× *higher* than published while the speedup is ~3× *lower*, so the published pair cannot have come from this harness on a comparable host. The pre-registered H2/H3 hypotheses in the suite methodology predicted batching would win, and it does — by ~1–3%, not by a multiple. The direction was right and the magnitude was wrong.

5. **Zero-Copy Slab Resolution (#611)**: Direct slice projection from stable `BlobArena` chunk slabs measures **608.9 M keys/s (1.642 ns/key)** at N=10k and **615.8 M keys/s (1.624 ns/key)** at N=100k, with zero heap allocations during traversal *(measured: reference host — Intel i9-12900F, 8 P-cores + 8 E-cores, 24 logical CPUs, 30 MiB L3, Linux 6.8, rustc 1.98.1, commit `fcca1c0d`; 5 independent whole-harness runs, bench lock held, P-core pin; paired ratio per repetition, 95% percentile bootstrap over repetitions; [`docs/benchmarks/set_algebra/results/bench_domain_algebra.json`](benchmarks/set_algebra/results/bench_domain_algebra.json))*. The previously published **16.4 M keys/s (61 ns/key)** is **refuted** — it is ~37× too slow. Note that the measured *total* scan time at N=10k is 16.4 µs, and `1 / 16.4 M = 61 ns`: the published pair is consistent with a criterion total-time reading transcribed as a per-key throughput, from which the second figure was then derived. That reconstruction is inference from the coincidence of values, not an established fact.

### 4.4 Key Encoding for Low-Cardinality & Composite Keys (#1257)

In database storage engines, string dictionaries and secondary indexes often index composite keys (such as `prefix ‖ name ‖ '/' ‖ id` or decimal order identifiers `t%03d:orders:%010d`). When keys contain low-cardinality byte ranges (e.g. ASCII decimal digits `0..=9`), each byte takes only 10 of 256 possible values. Because 100 keys under a common prefix exceed `LEAF_CAP` (32), the trie cascades into a `BranchB` containing ten 10-key leaves in 12-slot size classes, costing 17.60–17.97 B/key for 8-byte values ([#1257](https://github.com/orieg/expanse/issues/1257); the 17.97 measured with design B, [#1586](https://github.com/orieg/expanse/issues/1586), at c1b604ad, `docs/ARCHITECTURE.md` §3.6).

Database index and dictionary designers can eliminate this overhead without any engine layout changes by structuring key encodings around Expanse's byte-expanse invariants:

1. **Base-32 Digits (`0x01..=0x20`)**:
   By encoding low-cardinality fields with 5 bits per digit (values 1..=32, one byte per digit), a range of keys differing only in the lowest-order digit byte holds at most 32 keys. This fits exactly into a single linear leaf at `LEAF_CAP` = 32 rather than cascading into branches of single-key 16-byte edges (which occurs with 128- or 255-valued byte alphabets) or fragmenting across smaller leaves (as occurs with 16-value hex).
2. **Align Key Length to 7 (mod 8) Bytes**:
   `ExpanseStrMap` chunks keys into 8-byte big-endian words (`CHUNK_BYTES` = 8). The terminal chunk ends with the terminating NUL byte (`\0`), placing data bytes at word levels 2 and up. When the total key length is chosen per prefix/name such that `key.len() % CHUNK_BYTES == CHUNK_BYTES - 1`, the lowest-order id byte lands at word level 2 of the final chunk, where each leaf key costs only 2 bytes beside its 8-byte value slot. Unaligned lengths spill the trailing byte into a separate chunk (cascading into single-key edges) or into a separate suffix leaf.
   The alignment contract is anchored to the public `expanse_trie::strmap::CHUNK_BYTES` constant.

**Measured Outcomes on Current Layout:**
On the downstream composite benchmark of #1257 (10⁷ keys, 8-byte values, evaluated against an application requirement of ≤ 13.2 B/key):
- Aligned base-32 encoding (`b32x4a7`) measures **10.88 B/key** uniform and **10.70 B/key** skewed, meeting the ≤ 13.2 B/key bar on the unchanged production layout *(measured: current, class 10, and leaf cap on every encoding whose bytes take at most 128 values; projected: product leaf; engine sources of c5a6f6886, built with this change's census tooling; workload: `example_leaf_layout_census`; [`results/leaf_layout_census_encodings.json`](../results/leaf_layout_census_encodings.json), totals in `results/leaf_layout_census_encodings_{class10,cap128}.json`, model output in [`results/leaf_layout_model_encodings.txt`](../results/leaf_layout_model_encodings.txt))*.
- Transcoding fixed-width decimal order fields (`orders_b32a7`) similarly reduces memory from 17.97 B/key to **10.71 B/key** *(measured on all three builds; engine at 45eb0f6ac, whose engine sources are those of c5a6f6886; workload: `example_leaf_layout_census`; [`results/leaf_layout_census_encodings.json`](../results/leaf_layout_census_encodings.json) and its `_class10` / `_cap128` totals)*.
- Full-width 64-bit ids (`b32full`) measure **10.93 B/key** uniform and **10.71 B/key** skewed *(measured on all three builds; engine at 45eb0f6ac, whose engine sources are those of c5a6f6886; workload: `example_leaf_layout_census`; [`results/leaf_layout_census_encodings.json`](../results/leaf_layout_census_encodings.json) and its `_class10` / `_cap128` totals)*.
- W3 concurrent lookup benchmarks show aligned base-32 keys introduce no lookup latency penalty (hit throughput 1.03–1.16×, hit latency 0.88–0.96×).

**Canonical Reference:**
For the complete evaluation of engine leaf layout candidates (class-10 ladder, adaptive leaf cap, grouped leaf, product leaf), cost model checks, and write amplification analysis, see [`docs/ARCHITECTURE.md` §3.6](ARCHITECTURE.md#36-low-cardinality-key-bytes-leaf-layout-evaluation-1257--evaluation-no-layout-change-shipped).

---

## 5. Secondary Indexes & Ordered Key Range Scans

Database MemTables (LSM-trees in RocksDB, Pebble, LevelDB) and in-memory secondary indexes (InnoDB, SQLite, DuckDB) require:
1. Fast point lookups ($`O(1)`$ or small deterministic $`O(\log N)`$).
2. High-throughput ordered inserts with minimal rebalancing overhead.
3. Cache-friendly forward and backward range iteration.

Traditional B-Trees incur cache-line straddles and structural node split/merge rebalancing overhead. SkipLists pay high pointer overhead (16–32 bytes per node) and random memory access penalties. *(For secondary indexes with composite or low-cardinality string keys, see the key-encoding guidance in §4.4 and [`docs/ARCHITECTURE.md` §3.6](ARCHITECTURE.md#36-low-cardinality-key-bytes-leaf-layout-evaluation-1257--evaluation-no-layout-change-shipped).)*

```
 B-Tree (Traditional)                  ExpanseMap (Digital Trie)
 ┌──────────────────────┐              ┌──────────────────────┐
 │ Node Page (4 KiB)    │              │ 16-byte Tagged Edge  │
 │  • Keys: [K0..Kn]    │              └──────────┬───────────┘
 │  • Pointers: [P0..Pn]│                         │
 │  • Split / Merge lock│                         ▼
 └──────────────────────┘              ┌──────────────────────┐
 (Rebalancing overhead)                │ 64-byte Linear Leaf  │
                                       │  • Keys: 8-aligned   │
                                       │  • Values: 8-aligned │
                                       │  • SIMD Searchable   │
                                       └──────────────────────┘
                                       (Zero rebalancing, O(depth))
```

### 5.1 `ExpanseMap` (JudyL) Replacing In-Memory MemTables

`ExpanseMap` partitions 64-bit integer keys by expanse into 256-ary digital branches:
- **No Tree Rebalancing**: Keys are indexed by their binary representation. Inserting or deleting keys never triggers tree rotations or split/merge cascading.
- **Deterministic Traversal Depth**: Key lookup visits at most 8 levels (often 2–4 levels due to narrow pointer level-skipping).
- **Contiguous 64-Byte Cache-Resident Leaves**: Linear leaves keep values and keys tightly packed in a single 64-byte aligned allocation. Vectorized SIMD search (`_mm_cmpeq_epi8` / `_mm_cmpeq_epi16` / NEON) locates keys in 1–3 CPU instructions.

### 5.2 Fast Range Scans & Skip-Expanses

`ExpanseMap` accelerates range scans (`range()`, `iter_from()`) by skipping unpopulated subtrees:
- When scanning from key $K_{\text{start}}$ to $K_{\text{end}}$, `BitmapBranch` nodes test active subexpanses using a single 256-bit bitmask.
- Trailing-zero counts (`trailing_zeros`, which lowers to `TZCNT`/`BSF` on x86-64) locate the next populated digit in a bitmap word without a per-digit loop; full ordered iteration is faster than `BTreeMap::iter()` for dense keys but still slower on sparse keys (see §7.1†) — the trie's most durable advantage remains **point and prefix lookups**.

```rust
use expanse_trie::map::ExpanseMap;

/// In-Memory LSM MemTable implementation using ExpanseMap
pub struct ExpanseMemTable {
    index: ExpanseMap,
    size_bytes: usize,
}

impl ExpanseMemTable {
    pub fn new() -> Self {
        Self {
            index: ExpanseMap::new(),
            size_bytes: 0,
        }
    }

    #[inline(always)]
    pub fn put(&mut self, key: u64, value_ptr: u64) {
        self.index.insert(key, value_ptr);
        self.size_bytes = self.index.mem_used();
    }

    #[inline(always)]
    pub fn get(&self, key: u64) -> Option<u64> {
        self.index.get(key)
    }

    /// High-performance range scan: returns all key-value pairs in [start, end].
    // `ExpanseMap::range` yields a lazy `MapRange<'_>` iterator (Item = (u64, u64)),
    // so materialize it with `.collect()` when a `Vec` is wanted.
    pub fn scan_range(&self, start: u64, end: u64) -> Vec<(u64, u64)> {
        self.index.range(start..=end).collect()
    }

    /// Fast count pushdown: O(depth) rank query without scanning items
    pub fn count_in_range(&self, start: u64, end: u64) -> u64 {
        self.index.count_range(start..=end)
    }
}
```

Reading `mem_used()` on every `put` is affordable here because `mem_used` is the allocator's byte count, with no walk. Since design B (#1586, [`METHODOLOGY.md` §47](benchmarks/concurrency/METHODOLOGY.md)) that holds for the string maps too. Every node shell and suffix leaf of an `ExpanseStrMap` is a block of the map's one allocator, so `ExpanseStrMap::mem_used` reads a counter. `SyncExpanseStrMap::mem_used` and `SyncExpanseOrderedBytesMap::mem_used` sum the allocator's per-writer counters without excluding writers:
- the result is exact once every write has finished;
- while writers run, it can differ by the bytes of the operations in flight;
- no writer waits for it.

Before design B the reading walked every entry with every writer excluded. With one reading per second, 4 writers and 2·10⁷ keys, no insert then completed for a fraction of wall time of [0.3619, 0.3743] on `routes` keys and [0.9994, 1.0000] on `short` keys *(measured on the code before design B: reference host, run [39685648391](https://github.com/orieg/expanse/actions/runs/39685648391) at `ac7c1237`, BCa 95% over 5 rounds; [`METHODOLOGY.md` §44.11](benchmarks/concurrency/METHODOLOGY.md), artifact [`baseline_strmap_poll_stall.json`](benchmarks/concurrency/results/baseline_strmap_poll_stall.json))*. With design B the largest insert at the same cell is 0.11–0.17 ms, the same as with a lock-free `len()` poller, against 0.5–2 s on the code before it *(measured: reference host, runs [40002326686](https://github.com/orieg/expanse/actions/runs/40002326686) at `3cbe77d6` and [40057817142](https://github.com/orieg/expanse/actions/runs/40057817142) at `6dc24a74`, BCa 95% over 5 rounds; [`METHODOLOGY.md` §47.10](benchmarks/concurrency/METHODOLOGY.md), artifacts [`gate_1586_strmap_poll_stall.json`](benchmarks/concurrency/results/gate_1586_strmap_poll_stall.json) and [`gate_1586_strmap_poll_stall_base_6dc24a74.json`](benchmarks/concurrency/results/gate_1586_strmap_poll_stall_base_6dc24a74.json))*. The change costs shared string inserts about 5% of throughput with one writer and about 3–4% with eight *(measured: reference host, runs [40081486902](https://github.com/orieg/expanse/actions/runs/40081486902) and [40085444157](https://github.com/orieg/expanse/actions/runs/40085444157) at `af4810f6`; [`METHODOLOGY.md` §47.13](benchmarks/concurrency/METHODOLOGY.md))*.

`mem_held()` still runs with writers excluded on the concurrent string maps. Read it on a map that writers no longer use, such as one frozen or rotated out at a flush, or take a resident-memory bytes-per-key ratio from one reading and budget on `len()` between readings.

### 5.3 RocksDB Pluggable MemTable (`ExpanseMemTableRep` / `rocksdb-expanse`)

Expanse provides an official pluggable MemTable implementation for RocksDB (`integrations/rocksdb/`):

```cpp
#include <rocksdb/db.h>
#include <rocksdb/options.h>
#include "expanse_memtable.h"

rocksdb::Options options;
// 1.42x higher key density vs a fair skiplist baseline (measured); fewer
// SSTable flushes is inferred (target); prefixscan 3.14x / 3.07x in two runs
// at 7cd5140e (measured) -- see "Architectural Benefits in RocksDB" below
options.memtable_factory = rocksdb::NewExpanseMemTableRepFactory(
    /*leaf_capacity=*/64,
    /*enable_prefix_trie=*/true
);
```

### 5.4 Embedded Telemetry MemTable & BLE Asset-Tracker (`ESP-IDF` / `FreeRTOS`)

On resource-constrained 32-bit microcontrollers (ESP32-C3 / ESP32-C6 / ESP32-P4), Expanse provides zero-allocation immediate edges and compact linear leaves (`trie32.rs` / `ExpanseMap32`) residing entirely within fast internal DRAM (`MALLOC_CAP_INTERNAL | MALLOC_CAP_8BIT`), eliminating heap fragmentation and multi-word pointer overhead.

```
 ESP32 FreeRTOS Ingestion Architecture
 ┌────────────────────────┐      ┌────────────────────────┐
 │ ISR / Sensor Task (1k) │      │ BLE Sighting Task (1k) │
 └───────────┬────────────┘      └───────────┬────────────┘
             │ xQueueSend                    │ xQueueSend
             ▼                               ▼
 ┌────────────────────────────────────────────────────────┐
 │ Single Owner / Ingest Task (Worker Loop)               │
 │  • expanse_memtable_insert(mt, timestamp, val)         │
 │  • expanse_ble_tracker_record(tracker, &record)        │
 │  • Thread-safe reader queries via FreeRTOS Recursive   │
 │    Mutex: aggregate_range(), flush_range(), get()      │
 └────────────────────────────────────────────────────────┘
```

#### Memory Envelope Sizing Matrix (Derived from `scripts/embedded_envelope.py`, base commit `f48dcc6e`)

| Workload ($N$) | Expanse (32-bit Trie) | `std::unordered_map` (reserve) | `std::map` (Red-Black Tree) | Flat RingBuffer | Expanse Advantage vs `std::map` |
|---|---|---|---|---|---|
| **Sensor TSDB 1kHz ($N=2\text{k}$)** | **8.64 KiB** (4.42 B/key) | 56.25 KiB (~28 B/key) | 62.50 KiB (32.0 B/key) | 15.62 KiB (8 B/entry) | **7.23× lower RAM** (ordered) |
| **Sensor TSDB 10Hz ($N=2\text{k}$)** | **16.60 KiB** (~8.50 B/key) | 56.25 KiB (~28 B/key) | 62.50 KiB (32.0 B/key) | 15.62 KiB (8 B/entry) | **3.77× lower RAM** (ordered) |
| **CAN Dispatch ($N=500$)** | **4.81 KiB** (9.86 B/key) | 14.06 KiB (~28 B/key) | 15.62 KiB (32.0 B/key) | 3.91 KiB (8 B/entry) | **3.25× lower RAM** (ordered) |
| **Sparse Events ($N=5\text{k}$)** | **65.53 KiB** (13.42 B/key) | 140.62 KiB (~28 B/key) | 156.25 KiB (32.0 B/key) | 39.06 KiB (8 B/entry) | **2.38× lower RAM** (ordered) |
| **BLE Tracker ($N=2\text{k}$)** | **119.07 KiB** (Slab + Dual Trie) | 103.12 KiB (~52 B/entry) | 109.38 KiB (56.0 B/entry) | 54.68 KiB (28 B/entry) | **Parity footprint + $O(\text{expired})$ TTL** |

*(Density constants sourced from `bytes_per_key_32.rs` at commit `f48dcc6e`; note that 10 Hz stride-100 sensor timestamps amortize to ~8.50 B/key and CAN-bus 29-bit IDs are measured at $`N=500`$. BLE tracker evaluates 28-byte symmetric tracking payloads across all arms, modeling Expanse's 28B record + 4B monotonic sec + 2B freelist + 0.125B bitmap and dual-index tries).*

*All five density constants are measured by `bytes_per_key_32.rs`; the
uniform-random one is read at $`N=5{,}000`$ and its PRNG defines it, so a
different key stream is a different number (§8.10.2). The sparse CAN row is
denser than the dense and sequential rows relative to its key count because
small subexpanses pay most for the bitmap subarrays' rounding to multiples of
four.*

#### C Component Storage Engines (`components/expanse/`)

1. **Telemetry MemTable (`expanse_memtable.h`)**:
   - Backed by `ExpanseMap32`, providing $O(\text{depth})$ ordered ingestion, sliding-window range aggregations (`aggregate_range`), and batched ascending range flushes (`flush_range`) without tree rebalancing or dynamic node reallocation.
2. **BLE Asset-Tracker Registry (`expanse_ble_tracker.h`)**:
   - Dual-index architecture (`by_mac` + `by_time`) managing a 28-byte packed slab (`expanse_ble_record_t`).
   - 32-bit FNV-1a MAC hash with full 48-bit MAC verification; deterministic `EXPANSE_BLE_ERR_COLLISION` return on hash collision with differing MACs.
   - Composite 32-bit time key: `rel_sec: 19 bits | slab_idx: 13 bits`, providing ~6.06 days active window with automatic epoch rebasing during stale eviction.
   - $O(\text{expired})$ TTL range pruning via `expanse_ble_tracker_expire_stale(tracker, cutoff_ms)` without scanning live entries.

![Embedded Storage Engines: sensor TSDB density, BLE tracker footprint, ingest+flush wall clock](./benchmarks/embedded/results/bench_embedded.svg)

*(Panel 1 derived by `scripts/embedded_envelope.py`; panels 2-4 measured on the reference bench host with BCa 95% CIs recorded in `docs/benchmarks/embedded/results.json` — panel 4 shows both the batched `remove_range` eviction and the per-key loop it replaces. Regenerate with `python3 docs/benchmarks/embedded/scripts/generate_charts.py`. The on-device chart is rendered separately by `python3 docs/benchmarks/embedded/scripts/generate_charts.py --on-device` from `docs/benchmarks/embedded/esp32.json`, because those arms are CPU cycles on a microcontroller and these are host wall-clock nanoseconds — the two do not belong on one canvas (§8.12). **ESP32-C3/C6 remain unharvested**: the on-device run below is on the Xtensa ESP32 and says nothing about the RISC-V parts.)*

#### On-device measurements (ESP32, Xtensa) — Expanse against comparison twins

![On-device ESP32: ingest in key order and shuffled, range scan, and memory per key, each against the twin baselines](./benchmarks/embedded/results/bench_esp32_ondevice.svg)

*(measured: ESP32-D0WD-V3 rev v3.1, 2 cores, 160 MHz, ESP-IDF `v6.0-dev-2980-gab149384e1`,
Xtensa Rust 1.97.0.0, `-O2`; engine `0.5.0-dev (v0.5.0-155-gbec51c48)`, commit `bec51c48`;
10 repetitions per arm on every one of the 61 arms, artifact
[`docs/benchmarks/embedded/results/esp32.json`](benchmarks/embedded/results/esp32.json))*

**Correction.** Re-harvested at `bec51c48` after #694 carried a running rank through the C ABI range walk. In a paired capture across that one change — its merge parent against it, equal-length version strings, one sitting — the aggregate arm moved from 461.45 to 371.10 cycles per key (−19.6%) against a twin floor of 5.3% on that cell and a layout floor of 4.45% on arms the change cannot reach; the earlier range-scan headline is superseded, and the pairing is recorded in [`docs/design/32-bit-embedded.md` §8.1.8](design/32-bit-embedded.md) with its artifacts under [`results/pairing_694/`](benchmarks/embedded/results/pairing_694/). Every other headline below is re-stated from this harvest; the ingest and BLE cells moved only within the layout floor of this part (§8.1.3).

**Pairing across #625 (`22908c15`) against its base `28dd572e`, same board, same harness build.**
The engine is the only thing that differs between the two arms: #625 added a
monotone-append short circuit on linear-leaf inserts and a cached descent to the
last-inserted expanse (`Finger32`), and nothing else on any measured path.

| Arm (N=2000, pop=2000 unless noted) | base `28dd572e` | #625 | Change | vs twin drift (7.73% max this pairing) |
|---|---|---|---|---|
| `esp32_tsdb_ingest` | 3,524.6 | **3,049.9** | **-13.5%** | 1.7× drift |
| `esp32_tsdb_ingest` (N=500) | 3,598.9 | **3,176.0** | **-11.8%** | 1.5× drift |
| `esp32_churn_insert_delete` (N=8000) | 3,804.8 | **3,605.1** | **-5.2%** | inside twin drift |
| `esp32_ble_sighting_record` (N=500) | 7,739.1 | **7,192.5** | **-7.1%** | inside twin drift |
| `esp32_ble_sighting_record` | 7,305.4 | **6,949.1** | **-4.9%** | inside twin drift |
| `esp32_ble_ttl_eviction_sparse` | 2,481.8 | **2,303.8** | **-7.2%** | inside twin drift |
| `esp32_tsdb_aggregate_500_shuffled` (pop 500) | 311.0 | **342.6** | **+10.2%** | 1.3× drift; read path untouched — unattributed |
| `esp32_ble_ttl_eviction` (pop 500) | 2,685.7 | **4,179.1** | **+55.6%** | layout-dominated — see below |
| `esp32_ble_ttl_eviction_sparse` (pop 500) | 3,435.3 | **5,094.2** | **+48.3%** | layout-dominated — see below |

Memory is unmoved except for the container itself: `ExpanseMap32` carries the
finger (about 36 bytes), visible as +7% on the churn arm's 460-byte footprint
and under +2% everywhere else.

**Two cells are not a verdict on this change.** The pop=500 eviction arms read
+48% and +56% here, and read −1.6% and −5.4% for the *same engine source* in
an earlier build of #625 — two builds differing only in code the measured
path never runs moved them by 57%. They are layout-dominated on this part and
published as measured, not attributed
(`design/32-bit-embedded.md` §8.1.3). The shuffled aggregate at pop 500 sits
1.3× outside drift on a read path this change does not touch, at 311→343
cycles; it is likewise unattributed. The ingest result, by contrast,
reproduced across five builds of #625.

Each arm is 10 repetitions and the median leads. The mean does not survive this
part: one repetition in ten whose timed window catches a FreeRTOS tick or a
flash-cache miss storm moves it further than any code change this suite
measures. Across the twin arms in this pairing the run-to-run spread is 0.06% at the
median and 7.73% at worst, against far larger swings on the mean. The harvester records
min, median, mean and the BCa interval, and flags any arm whose slowest
repetition exceeds its median by 2x with a warning marker.

**Attribution is per arm, against the twins beside it.** The twin containers
are byte-identical C across the two builds, and in this sitting their drift was
0.07% at the median but ranged to 19.9% on the smallest-count arms. A single
global floor would therefore either hide the real ingest result or wave through
the aggregate noise, so each Expanse delta above is compared against the largest
twin drift on its own arm. On this part an "untouched path" is not a reliable
control in the absolute; it is only a control for the arm it sits in.

**The twins and why they are not strawmen.** Three comparison containers run
alongside Expanse ([`components/expanse/test/twin_containers.h`](../components/expanse/test/twin_containers.h)):
a reserved open-addressing hash table with backward-shift deletion (the
`unordered_map` equivalent), a sorted array with binary search and `memmove`
insert (the ordered equivalent, and on a microcontroller a *better* choice than
a red-black tree because it scans contiguously), and a fixed ring buffer. Each
is designed to win somewhere, and each does.

Symmetry is enforced, not assumed: every arm takes and releases the same
FreeRTOS recursive mutex inside the same operations (§8.16), the BLE arms store
the identical 28-byte record, the hash and sorted twins are pre-sized for the
population, and all arms receive the identical key sequence. Two Unity cases
assert the twins return exactly what Expanse returns — same aggregate, same
lookups, same retired set — so a broken baseline fails the gate instead of
publishing a comparison. That gate caught one: the tracker retires on second
granularity, inclusive (a consequence of the `rel_sec:19 | idx:13` composite
key), so a twin using the obvious `last_seen_ms < cutoff_ms` retired 250
records where Expanse retired 300.

**Where Expanse loses, at N=2000:**

- **Ingest with keys already in order: 2.08× slower than the sorted array**
  (3,142 vs 1,514 cycles/op) and 2.35× slower than the hash and ring. Monotonic
  arrival is the sorted array's best case — every insert appends and it never
  memmoves — but the loss is real and it is the common telemetry shape.
- **Range scan: 7.17× slower than the sorted array** (377 vs 53 cycles per key
  walked). It is slower than every twin, including the hash (145) and the ring
  (72), which have no order to exploit and must scan the whole container to
  answer at all. An ordered structure losing to a full scan is the part that is
  still wrong. Part of that gap is the harness rather than the engine: Expanse
  is called back once per key across the C ABI while every twin folds inline,
  and the `sorted_array_dispatch_*` control measures that dispatch at **+23.9
  cycles per key** in this harvest (46.3 inlined → 70.2 indirect; it read +26.4 at `49b3b6c1`). Adjusting for it is arithmetic on a warm-measured delta and
  cold-measured arms, so the adjusted figure is derived, not measured; see
  `docs/benchmarks/embedded/METHODOLOGY.md` §3.
- **BLE TTL eviction: 26.5× slower per entry at dense expiry** (2,205 vs 83
  cycles) and 2.12× slower at sparse expiry (2,247 vs 1,058). The by-time index
  behaves as designed — Expanse's pass cost tracks the *expired* count while
  the sweeps track the *tracked* count — but on this part the crossover is not
  reached at either regime measured.
- **BLE sighting record: 2.31× slower than the hash** (7,886 vs 3,410). This arm
  moves by several percent between links of unchanged code (§8.1.3); the ratio is
  read against that.

**Where Expanse wins:**

- **Ingest with keys shuffled: 8.99× faster than the sorted array** (4,080 vs
  36,687 cycles/op). Same container in both ingest rows — only arrival order
  differs — which is why the in-order result must not be read as a general
  verdict. Expanse's own cost moves 30% between the two orders; the sorted
  array's moves 24.2×.
- **Memory: 1.46× denser than the sorted array and 3.3× denser than the hash**
  (5.65 vs 8.25 vs 18.50 B/key, all three from the same fill
  *(workload: esp32_tsdb_ingest)*). The sorted array stores two bare 4-byte
  arrays with no per-entry overhead, so beating it on density is compression
  working, not accounting.
- **BLE point lookup: 1.67× faster than the hash** (2,127 vs 3,548) and 52×
  faster than the linear scan.

| Benchmark | Arm | N ops | Cycles/op (median of 10) | Mean [BCa 95% CI] | Heap delta (B) |
|---|---|---|---|---|---|
| `esp32_tsdb_ingest` | `expanse_memtable` | 2000 | **3,141.9** | 3,142.6 [3,141.5, 3,145.3] | 11,300 |
| `esp32_tsdb_ingest` | `hash_open_addressing` | 2000 | **1,336.8** | 1,336.6 [1,336.4, 1,336.8] | 36,996 |
| `esp32_tsdb_ingest` | `ring_buffer` | 2000 | **1,337.9** | 1,337.6 [1,337.3, 1,337.9] | 16,512 |
| `esp32_tsdb_ingest` | `sorted_array` | 2000 | **1,513.7** | 1,513.7 [1,513.4, 1,513.9] | 16,508 |
| `esp32_tsdb_ingest_shuffled` | `expanse_memtable` | 2000 | **4,080.4** | 4,080.0 [4,075.0, 4,085.1] | 11,358 |
| `esp32_tsdb_ingest_shuffled` | `hash_open_addressing` | 2000 | **1,336.9** | 1,336.7 [1,336.3, 1,336.9] | 36,996 |
| `esp32_tsdb_ingest_shuffled` | `sorted_array` | 2000 | **36,687.1** | 36,687.2 [36,686.9, 36,687.5] | 16,508 |
| `esp32_tsdb_aggregate_500` | `expanse_memtable` | 501 | **377.4** | 377.9 [377.4, 378.8] | 11,300 |
| `esp32_tsdb_aggregate_500` | `hash_open_addressing` | 501 | **144.6** | 144.9 [144.6, 145.3] | 36,996 |
| `esp32_tsdb_aggregate_500` | `ring_buffer` | 501 | **71.8** | 71.8 [71.8, 71.8] | 16,512 |
| `esp32_tsdb_aggregate_500` | `sorted_array` | 501 | **52.7** | 52.7 [52.7, 52.7] | 16,508 |
| `esp32_tsdb_aggregate_500_shuffled` | `expanse_memtable` | 501 | **370.5** | 370.9 [370.3, 371.7] | 11,358 |
| `esp32_tsdb_aggregate_500_shuffled` | `hash_open_addressing` | 501 | **143.3** | 143.3 [142.6, 144.1] | 36,996 |
| `esp32_tsdb_aggregate_500_shuffled` | `sorted_array` | 501 | **54.6** | 54.6 [54.6, 54.6] | 16,508 |
| `esp32_churn_insert_delete` | `expanse_memtable` | 8000 | **3,661.6** | 3,662.3 [3,661.5, 3,663.3] | 501 |
| `esp32_ble_sighting_record` | `expanse_slab` | 2000 | **7,886.4** | 7,886.7 [7,886.0, 7,887.7] | 111,973 |
| `esp32_ble_sighting_record` | `hash_open_addressing` | 2000 | **3,410.4** | 3,410.6 [3,410.4, 3,411.0] | 118,908 |
| `esp32_ble_sighting_record` | `linear_scan` | 2000 | **112,430.0** | 112,429.9 [112,429.7, 112,430.2] | 57,460 |
| `esp32_ble_point_lookup` | `expanse_slab` | 2000 | **2,127.1** | 2,127.2 [2,126.8, 2,127.4] | 111,973 |
| `esp32_ble_point_lookup` | `hash_open_addressing` | 2000 | **3,548.0** | 3,548.2 [3,547.9, 3,548.6] | 118,908 |
| `esp32_ble_point_lookup` | `linear_scan` | 2000 | **111,552.5** | 111,552.5 [111,552.2, 111,552.8] | 57,460 |
| `esp32_ble_ttl_eviction` (55% expired) | `expanse_slab` | 1100 | **2,205.3** | 2,207.6 [2,205.1, 2,211.2] | 111,973 |
| `esp32_ble_ttl_eviction` (55% expired) | `hash_open_addressing` | 1100 | **97.4** | 97.5 [97.4, 97.9] | 118,908 |
| `esp32_ble_ttl_eviction` (55% expired) | `linear_scan` | 1100 | **83.4** | 83.5 [83.4, 83.7] | 57,460 |
| `esp32_ble_ttl_eviction_sparse` (5% expired) | `expanse_slab` | 100 | **2,247.1** | 2,250.5 [2,238.4, 2,271.3] | 111,973 |
| `esp32_ble_ttl_eviction_sparse` (5% expired) | `hash_open_addressing` | 100 | **1,057.7** | 1,058.9 [1,057.7, 1,061.3] | 118,908 |
| `esp32_ble_ttl_eviction_sparse` (5% expired) | `linear_scan` | 100 | **1,390.6** | 1,391.8 [1,390.6, 1,394.3] | 57,460 |

**How to read this chart — and what it cannot tell you.**

It answers *"can this part do my job, and what will it cost me?"* Sizing is
what it is for: one 160 MHz core sustains roughly **52k memtable inserts/s**,
**71k point lookups/s**, or **23k BLE sighting records/s**, so a 1 kHz sensor
spends about 1.9% of a core on ingest. If your event rate is inside those with
margin, this fits; within 2–3×, budget carefully, because the figures include
the component's FreeRTOS mutex and leave nothing for your application.

Two comparisons here are internal to the run at a shared workload identity:
aggregation over a 2000-key table against the same 500 keys over a 500-key one,
and insert in order against insert shuffled.

**Caveats that bound all of the above.** The component's FreeRTOS recursive
mutex is inside every timed window for every arm — symmetric, but it means
these are costs of the component API as shipped, not of the bare engine, and it
compresses the ratios (the twins' ~1,340-cycle floor is substantially lock).
Arms run in sequence within a repetition and share a heap, so allocation cost
carries between them. Every figure is one board, one silicon revision, one
clock, and the medians of ten repetitions in a single boot.

The projected density matrix above is **not** converted by this run: its cells
are modelled bytes-per-key from `scripts/embedded_envelope.py`, while
`heap_used_bytes` here is a whole-arm internal-heap delta including TLSF
per-allocation overhead. Backfilling one from the other would be a category
error (§8.10).

**Stack.** The suite's high-water mark is **4904 B** used of 8192 (3288 B
free), covering the twin arms' frames as well as the engine's descent; the
engine-only figure, measured before the twins existed, was 4388 B. Both exceed
ESP-IDF's 3584 B default for the main task, which overflows into adjacent DRAM
and corrupts the heap's TLSF free-list metadata.
`integrations/esp32/sdkconfig.defaults` sets it.

**Fragmentation after churn.** Eight cycles of 500 inserts followed by 500
removals moved free-pool fragmentation by **-0.0008** and left **460 B**
resident, so the memtable gives its memory back and does not walk the heap
toward an allocation failure over a long deployment.

**Measured host-side wall-clock outcomes, reported per §8.7** *(measured: reference host — Intel i9-12900F, 24 threads, 30 MiB L3, Linux 6.8, run [33567182415](https://github.com/orieg/expanse/actions/runs/33567182415), commit `13ee3d92`; BCa 95% CIs, artifact `docs/benchmarks/embedded/results.json`)*:

- **Ingest** (`ExpanseMap32`, per event incl. flush share, $N=2\text{k}$): **40.5 ns** vs `BTreeMap` 28.0 ns and reserved `HashMap` 2.8 ns — 1.45× and 14.4× slower. The hash-map concession was pre-registered (#556 §3.2); the `BTreeMap` gap was not pre-registered and remains an open finding, though the #577 write-path work cut it from the 3.5× first measured at commit `a191bae0`: in-place leaf mutation was a 2.63× ingest improvement (conservative cross-run CI bound [2.61, 2.65]); the descent fusion added a further 1.7% [1.011, 1.023]. The competitor arms drift between runs (this run's `BTreeMap` ingest is 7% slower than the previous one's), so the ratio moves more than the Expanse arm did.
- **CAN dispatch lookup** ($N=500$, per op): **11.5 ns** vs `HashMap` 1.4 ns and `BTreeMap` 7.0 ns — the pre-registered lookup concession, plus an unregistered 1.64× gap to the ordered competitor. Unchanged by #584 (read path untouched); #586's `branch_child` inlining, which the read walk shares, took it from 12.8 ns (an 11.0% improvement; conservative cross-run CI bound on the ratio [1.107, 1.114]).
- **TTL eviction — the pre-registered $O(\text{expired})$ regime wins on this host, through the batched path.** Steady state (25 of 2k expired — the regime the claim is about): `remove_range` ([#589](https://github.com/orieg/expanse/pull/589), #578) evicts in **1.04 µs** vs the full sweep's **3.2 µs** — **3.1× faster**, conservative CI-bounded ratio [3.07, 3.09]; the per-key `first`/`remove` loop, kept as its own arm, is at 3.0 µs (0.92× of the sweep, from 1.16× slower before its `first()` stopped paying a second descent). Bulk (600 of 2k expired, symmetric cutoffs) is still a loss: `remove_range` **24.4 µs**, per-key loop 68 µs, vs sweep **7.0 µs** (3.50× slower batched; 11.3× before #578). *Correction:* the bulk batched figure first published from run 33559804575 (23.6 µs) was measured on a path that skipped freeing the emptied level-1 bitmap nodes — the `pop0` underflow fixed in [#590](https://github.com/orieg/expanse/pull/590), silent in a release build — so it was slightly optimistic; the 24.4 µs here is the corrected path (CIs of the two runs are disjoint). The steady-state figure was on a linear-leaf path and is unaffected. The sweep walks a ~68 KiB flat table that is L2-resident on this host at ~1.6 ns/entry; its cost scales with $N$ while the dual-trie's scales with the expired count — and with batching that constant is now small enough to win the steady regime even here, while the bulk regime's per-record hash-keyed `by_mac` removal (inherently random access) keeps it behind the sweep. Whether the bulk story flips on cache-light silicon is what the pending hardware harvest measures.

**Architectural Benefits in RocksDB LSM Storage** *(memory density: deterministic seeded byte accounting against the fair variable-height skiplist baseline, at the [#372](https://github.com/orieg/expanse/issues/372) fix commit — Apple M1, 8 cores, Apple clang 21, `-O3`, load-immune, reproduced twice. Throughput cells: **re-measured** against the fair variable-height skiplist baseline at commit `7cd5140e`, pin `0-15`, five rounds with BCa 95% intervals and paired per-round ratio intervals, in **two independent runs** — reference host, runs [35547165132](https://github.com/orieg/expanse/actions/runs/35547165132) and [35547235205](https://github.com/orieg/expanse/actions/runs/35547235205), artifacts [`docs/benchmarks/rocksdb_memtable/results/baseline_rocksdb.json`](benchmarks/rocksdb_memtable/results/baseline_rocksdb.json) and [`…_run2.json`](benchmarks/rocksdb_memtable/results/baseline_rocksdb_run2.json). The baseline reports 18.7 B/entry, not the retracted 146.7 B/entry fat-node strawman, so these cells stand on the same footing as the density figure. The earlier `6cb64b45` figures are superseded)*:

![RocksDB MemTable Benchmark: ExpanseMemTable vs SkipList vs VectorRep](./benchmarks/rocksdb_memtable/results/bench_rocksdb.svg)

1. **1.42× Higher In-Memory Key Density**: leaf blocks store entry pointers in contiguous 64-byte aligned spans at **13.2 B/entry vs 18.7 B/entry** for a fair variable-height skiplist (1.26 MB vs 1.79 MB for 100k entries). *The earlier "11.1×" headline is retracted*: its 146.7 B/entry baseline came from a strawman node embedding all 16 tower pointers statically, where a real `InlineSkipList`-style node costs 8 B (key ptr) + height×8 B. **Honest framing:** `VectorRep` (unordered append vector) measures *denser than Expanse* in the same table — **10.5 vs 13.2 B/entry**; the Expanse edge is specifically over the ordered skiplist.
2. **Fewer L0 SSTable Flushes** *(inferred (target) — not measured; no `db_bench` artifact)*: higher density should fit more user data per memtable budget and reduce flush frequency, but the effect scales with the 1.42× density edge and has not been measured.
3. **Faster Sequential Scans** against the fair variable-height baseline, five rounds with BCa 95% bootstrap intervals per run, run 1 then run 2: `prefixscan` **3.1426x** [3.1061, 3.2269] and **3.0744x** [3.0480, 3.1095], point lookup **1.4915x** [1.4901, 1.4939] and **1.4985x** [1.4913, 1.5073], range seek **1.5318x** [1.5225, 1.5377] and **1.5348x** [1.5268, 1.5414], insert **1.4734x** [1.4414, 1.4856] and **1.4757x** [1.4609, 1.4859]. Every lower bound clears 1.0 in both runs. `VectorRep` scans faster still but cannot serve ordered seeks. *(measured: reference host — Intel i9-12900F, 24 threads, 30 MiB L3, `Linux-6.8.0-136-generic-x86_64-with-glibc2.35`, pin `0-15`, commit `7cd5140e`, runs [35547165132](https://github.com/orieg/expanse/actions/runs/35547165132) and [35547235205](https://github.com/orieg/expanse/actions/runs/35547235205); artifacts [`docs/benchmarks/rocksdb_memtable/results/baseline_rocksdb.json`](benchmarks/rocksdb_memtable/results/baseline_rocksdb.json) and [`…_run2.json`](benchmarks/rocksdb_memtable/results/baseline_rocksdb_run2.json))* The earlier `6cb64b45` figures — `3.331x`, `1.457x`, `1.512x`, `1.406x` — are superseded by these. Of the five vs-SkipList rows only point lookup and batch scan (item 4) move clear of them in **both** runs, up and down respectively; the rest are reported and not claimed as changed (suite `METHODOLOGY.md` §6.2).
   - **An earlier single-round run is superseded.** A single-round run at commit `7644c2b6` reported `prefixscan` at 3.82x (188.2 vs 49.3 Mops/s), with no interval. Neither five-round interval above ([3.1061, 3.2269] and [3.0480, 3.1095]) contains it, and the suite README carries only the two `7cd5140e` runs, so the 3.82x figure is superseded rather than reconciled.
4. **Zero-Copy Batch Scan Extraction, and the suite's one confirmed loss.** `ScanBatch` extracts keys and values with no redundant varint re-parsing at **119.69 Mops/s** [115.64, 123.42] in run 1 and **126.37 Mops/s** [125.21, 127.97] in run 2, against the fair skiplist's **56.29** [49.27, 58.67] and **59.35** [58.33, 60.17] *(workload: rocksdb_memtable_single_threaded)*. **The ratio fell against the superseded `6cb64b45` figure — `2.524x` [2.421, 2.644] → 2.1376x [2.0452, 2.3111] and 2.1301x [2.0820, 2.1930] — and it is the only cell both runs move clear of the old interval.** The skiplist arm rose in both runs; the `ScanBatch` arm's own rise clears the old interval in run 2 only, so the confirmed reading is that the baseline rose and the ratio fell. No mechanism is attributed: no counter was collected, and the re-measurement spans an engine change, a process-boundary change and an estimator change at once (suite `METHODOLOGY.md` §6.1, §6.3). The standalone **111.8 Mops/s** figure at `7d87dff7` is superseded by the cells here.

See [`docs/benchmarks/rocksdb_memtable/`](benchmarks/rocksdb_memtable/README.md) for full benchmarks and methodology, and [`integrations/rocksdb/`](../integrations/rocksdb/README.md) for integration options and build instructions.

### 5.5 SQLite Virtual Tables (`expanse_map` / `expanse_strmap`) — first version

[`crates/expanse-sqlite`](../crates/expanse-sqlite/src/lib.rs) registers two SQLite virtual-table modules, from Rust (`expanse_sqlite::register_all(&conn)`) or as a run-time loadable extension (`.load libexpanse_sqlite`, built with `--no-default-features --features loadable`):

```sql
CREATE VIRTUAL TABLE ids    USING expanse_map;                          -- key INTEGER, value INTEGER
CREATE VIRTUAL TABLE routes USING expanse_strmap(ip_prefix, gateway_id); -- TEXT key, value of any type
SELECT gateway_id FROM routes WHERE ip_prefix >= '192.168.' AND ip_prefix < '192.169.';
```

- **Storage.** `expanse_map` keeps `i64 -> i64` in an `ExpanseMap`, keyed by `key ^ (1 << 63)` so the trie's unsigned order is SQL's signed order. `expanse_strmap` keeps a TEXT key (no NUL character) in an `ExpanseStrMap`, whose value word is a handle into a slab of SQL values, so the value column keeps its storage class.
- **Planning.** `xBestIndex` uses `=` on the key as a point lookup, and one lower and one upper bound (`>`, `>=`, `<`, `<=`) as a range seek; `ORDER BY key` in either direction needs no sort. A bound under a collation other than `BINARY`, or of a storage class the key cannot hold (a REAL bound on the integer key), does not narrow the scan. No constraint is omitted: SQLite re-checks every one, so the scan returns a superset and the rows are right whatever the plan. `expanse_sqlite_rows_visited(table)` counts the rows the scans positioned on, which is how a test sees a scan wider than its plan.
- **Limits.** Rows live in memory, per connection, for the life of the table; nothing reaches the database file. There are no transactions: `ROLLBACK` does not undo a write, and a multi-row statement that fails part-way keeps the rows it wrote. A duplicate key fails the statement; `INSERT OR REPLACE` and `OR IGNORE` are not honoured. The loadable build needs a host SQLite at least as new as 3.45.3.
- **Seams.** The ordered maps sit behind two traits (`backend.rs`); the `ablation-btree-backend` feature swaps both for `BTreeMap` under the identical SQL layer. `xBestIndex` is a pure function (`plan.rs`), and each table kind's SQL-value encoding is one type (`store.rs`).
- **Verification.** A differential test runs every statement against the virtual table and a plain SQLite table with the same schema, over seeded random inserts, updates (the key included), deletes, point lookups and bounded scans in both directions, and compares rows, change counts, error classes and the whole table after each statement. CI job `test-sqlite` runs it over both backends and loads the extension through `sqlite3_load_extension` (`docs/CI.md`). The crate is detached from the workspace: rusqlite 0.43 requires Rust 1.89, above the workspace's 1.88.
- **Not measured.** No throughput, latency or memory figure exists for these tables, against SQLite's own B-tree tables or otherwise *(pending: no benchmark harness yet, tracked in #180)*. The issue's motivation (fewer page allocations, cheaper point and prefix queries) is a hypothesis until one does.

---

## 6. Zero-Copy Shared-Memory Analytics (Multi-Process IPC) — *(roadmap / target, not yet implemented)*

> **Status:** This section describes a *planned* capability. As of commit 6c63826a there is **no** `RelOffset` type, no `shm_open`/`MAP_SHARED` path, and no position-independent (base-relative) layout anywhere in the codebase — the trie allocates with absolute in-process pointers via its arena allocator, and the only file-backed path is `ExpanseBlobMap::load_from_file`, which does a full `std::fs::read` + index rebuild (it is *not* an mmap). Everything below is a design target.

In modern parallel query engines (ClickHouse multi-worker processes, PostgreSQL parallel query workers, DuckDB execution pipelines), intermediate query artifacts (hash aggregate tables, bitmap filter masks, semi-join filters) must be shared across worker processes.

Traditional IPC mechanisms serialize data structures to byte streams (Arrow IPC, FlatBuffers, Protobuf) or rely on high-overhead shared memory lock managers.

```
 Worker Process 1 (Builder)               Worker Process 2 (Reader)
 ┌────────────────────────┐              ┌────────────────────────┐
 │ Shared Memory Mmap     │              │ Shared Memory Mmap     │
 │  • Base-Relative Offset│ ◄──────────► │  • Base-Relative Offset│
 │  • Cache-Line Aligned  │              │  • Zero Deserialization│
 └────────────────────────┘              └────────────────────────┘
```

### 6.1 Position-Independent Base-Relative Trie Layout *(target)*

The intended design: by utilizing base-relative offset pointers (a planned `RelOffset<T> = u32` or `u64`) instead of absolute virtual memory addresses (`*const T`), an Expanse digital trie built in a shared memory region (`shm_open`, `mmap`, or POSIX hugepages) would be completely position-independent. None of these types or code paths exist yet:
1. **Builder Worker**: Ingests partition data, builds the `ExpanseSet` or `ExpanseMap` directly inside an off-heap arena.
2. **Reader Workers**: Map the shared memory file descriptor into arbitrary virtual addresses across worker processes (`mmap(MAP_SHARED)`).
3. **Zero-Copy Instant Access**: Reader workers immediately execute point queries, range scans, and rank counts without executing a single byte of deserialization or allocation.

---

## 7. Comparative Benchmark & Decision Matrix

> **Provenance.** The §7.2 YCSB throughput and latency figures are measured on the reference host (Intel i9-12900F, 24 threads, 30 MiB L3, Ubuntu 22.04 / kernel 6.8, commit `21a382f3`, runs [35419627251](https://github.com/orieg/expanse/actions/runs/35419627251) and [35419631571](https://github.com/orieg/expanse/actions/runs/35419631571), pinned CPUs `0,2,4,6,8,10,12,14`, 8 paired rounds with BCa 95% bootstrap intervals, Refs #1005). The RocksDB figures in §5 are measured on the reference host at commit `7cd5140e`, in two runs ([35547165132](https://github.com/orieg/expanse/actions/runs/35547165132), [35547235205](https://github.com/orieg/expanse/actions/runs/35547235205)), as published in the suite [README](benchmarks/rocksdb_memtable/README.md). The §7.1 matrix below keeps **approximate latency ranges** for cross-engine orientation (not host-tagged point measurements); memory-overhead (B/key) columns for Expanse structures with committed harnesses (`ExpanseSet`, `ExpanseMap`, `ExpanseBlobMap`) derive from deterministic allocator accounting (`JudyLMemUsed` / `TrackingAlloc`). External entries are approximate ranges or definitional baselines; none carries a pending-measurement marker. The ART baseline #387 tracked has landed with a committed suite — see [`docs/benchmarks/art_comparison/`](benchmarks/art_comparison/README.md). Where §7.1's qualitative ordering conflicts with a §7.2/§5.3 measurement, the measured section governs.
>
> ✅ **Re-measured in #1005.** The standardized single-threaded YCSB suite re-measurement across 8 paired rounds on the reference host confirms `ExpanseBlobMap` throughput of 17.94–34.79 Mops/s across Workloads A–D/F on shuffled keys, leading `BTreeMap` by 1.28×–2.01× on A–D and 1.03× [1.025, 1.035] on F (up to 2.28× on sorted D) and leading RocksDB `SkipMap` by 4.77×–5.88×. In Workload E, dense clustered keys reverse the sparse-key loss: at 1M sorted `ExpanseBlobMap` leads `BTreeMap` 1.027× [1.026, 1.029] and at 10M sorted 1.157× [1.155, 1.158]. Latency percentiles under 64-op window means show p95 of 64.5 ns on A and 72.4 ns on F, refuting the historical 38 µs tail.

### 7.1 Expanse vs Industry Primitives Matrix

| Engine Primitive | Memory Overhead (Clustered) | Point Lookup Latency | Ordered Range Scan | Concurrency Protocol |
|---|---:|---:|---|---|
| **`ExpanseSet` (Judy1)** | **0.07–0.36 B/key** (set, presence only) | **3.6–35.8 ns** | $O(\text{depth})$ Skip-Scan | Optimistic OCC (`SyncExpanseSet`) |
| **Roaring Bitmap** | 0.125–0.65 B/key | ~16.4–24.2 ns | Container Iteration | External RWLock / Mutex |
| **`ExpanseMap` (JudyL)** | **8.56–16.7 B/key** | **7.1–50.8 ns** | $O(\text{depth})$ skip-scan† | Optimistic OCC (`SyncExpanseMap`) |
| **`ExpanseBlobMap`** | **171.4–192.4 B/key** (128B blob) | **~41–125 ns** | **Predicate Filter Scan** | Thread-Isolated / Partitioned |
| **`std::collections::BTreeMap`** | ~32.0–48.0 B/key (192B blob) | ~34.0–62.0 ns | Standard Iteration | External RWLock / Mutex |
| **`hashbrown::HashMap` (Swiss Table)**| ~18.0–24.0 B/key | ~9.5–18.0 ns | ❌ Unordered ($O(N \log N)$ sort) | Read-Locked / Sharded |
| **ART (Adaptive Radix Tree)** | 40.13–55.62 B/key *(measured: reference host, harness 07b8413e, art_memory; up to 58.50 projected)* | 17.9–66.8 ns *(measured: reference host, harness 07b8413e, art_lookup_hit)* | Ordered Walk | Node Version Locks (Rowex) |
| **SkipList (RocksDB MemTable)** | ~32.0–64.0 B/key (208B blob) | ~45.0–90.0 ns | Pointer Walk | Lock-Free CAS Linked List |

† **Range scan (measured):** full in-order iteration (`ExpanseMap::iter()`, a stack-based zero-allocation iterator since [#245](https://github.com/orieg/expanse/pull/245), with a single-key-immediate fast path since [#270](https://github.com/orieg/expanse/issues/270)) takes [0.737, 0.742]× (sequential), [0.751, 0.758]× (clustered) and [0.558, 0.562]× (random) the time of `BTreeMap::iter()` at 1M keys. **Sparse-key iteration is slower** ([1.074, 1.088]×), and at 10k keys iteration is slower on every distribution ([1.092, 6.456]×). Point lookup, 2.7×–13.1× faster than `BTreeMap` at 1M keys, remains the engine's other advantage (workload: `core_compare`) *(measured: reference host — Intel i9-12900F, 24 threads, commit `82eb56af`, two runs, `results/baseline_compare.json` and `results/baseline_compare_run2.json`, `benches/compare.rs`; [`docs/BENCHMARKING.md`](BENCHMARKING.md#vs-stdlib--3rd-party-collections))*.

The gap to hashbrown's single probe on uniform-random keys depends on the population: after [#1705](https://github.com/orieg/expanse/pull/1705), `ExpanseMap` takes [1.117, 1.134]× the time of `std::collections::HashMap` (a hashbrown Swiss table with std's default SipHash-1-3 hasher, `RandomState`) at 10k keys and [1.940, 2.051]× at 1M (workload: `core_compare`) *(measured: reference host, commit `4659016f`, two runs, `results/baseline_compare_adversarial.json` and `results/baseline_compare_adversarial_run2.json`; the 1M run intervals do not overlap, [docs/BENCHMARKING.md](BENCHMARKING.md#vs-stdlib--3rd-party-collections))*. The earlier figures, [1.142, 1.164]× and [3.315, 3.375]× at `82eb56af`, predate #1705 and are superseded. At 1M, about 23.5 of the roughly 55 extra cycles per probe are L2-miss stall cycles (`cycle_activity.stalls_l2_miss`, a different harness (workload: `example_perf_point_lookup`) at `fbf4fd0ff`, `results/counters_point_lookup_stalls_fbf4fd0ff_probes4096_run{1,2}.json`); the rest is not attributed.

### 7.2 Standardized YCSB Workload Analysis ($N = 100,000$, $\theta = 0.99$, 128B Blobs)

The Yahoo! Cloud Serving Benchmark evaluates engine behaviour under real-world access distributions across analytical caches, session stores, time-series appends, and read-modify-write transactional workloads *(measured: reference host — Intel i9-12900F, 24 threads, 30 MiB L3, Ubuntu 22.04 / kernel 6.8, commit `21a382f3`, runs [35419627251](https://github.com/orieg/expanse/actions/runs/35419627251) and [35419631571](https://github.com/orieg/expanse/actions/runs/35419631571), pinned CPUs `0,2,4,6,8,10,12,14`, 8 paired rounds with BCa 95% bootstrap intervals, Refs #1005)*:

```
Workload Comparison (Throughput in Mops/sec, N = 100,000, 128B Blobs, Shuffled):
────────────────────────────────────────────────────────────────────────────────────────────────────
Workload                     ExpanseMap (u64)    ExpanseBlobMap (128B)    BTreeMap (128B)    SkipMap (RocksDB)
────────────────────────────────────────────────────────────────────────────────────────────────────
A (50% Read, 50% Update)         38.73 Mops/s         17.94 Mops/s          14.04 Mops/s        3.09 Mops/s
B (95% Read, 5% Update)          47.41 Mops/s         30.27 Mops/s          15.63 Mops/s        5.15 Mops/s
C (100% Read)                    48.94 Mops/s         31.84 Mops/s          15.86 Mops/s        5.68 Mops/s
D (95% Read Latest, 5% Ins)      65.83 Mops/s         34.79 Mops/s          17.79 Mops/s        7.29 Mops/s
E (95% Range Scan, 5% Ins)        0.87 Mops/s          0.70 Mops/s           1.58 Mops/s        0.33 Mops/s
F (50% Read, 50% RMW)            33.45 Mops/s         15.48 Mops/s          15.05 Mops/s        2.75 Mops/s
────────────────────────────────────────────────────────────────────────────────────────────────────
```

Under sorted ascending insertion order, throughputs remain consistent: Workload A 37.77 / 17.05 / 13.27 / 3.28; Workload B 47.45 / 29.22 / 14.62 / 5.69; Workload C 48.67 / 31.43 / 14.90 / 6.42; Workload D 66.07 / 35.39 / 15.58 / 7.83; Workload E 0.94 / 0.78 / 1.87 / 0.40; Workload F 33.36 / 15.42 / 13.79 / 2.89.

> **Workload E range scan behavior: sparse keys vs dense clustered inversion.**
> On uniform-random sparse keys (`workload_ycsb`), `BTreeMap` leads `ExpanseBlobMap` **2.26×** on shuffled (1.58 / 0.70 Mops/s; paired ratio 0.442 [0.441, 0.443]) and **2.40×** on sorted (1.87 / 0.78 Mops/s; paired ratio 0.416 [0.415, 0.417]). The cause is structural: uniform-random 64-bit keys yield ~1.43 records per leaf, requiring ~27.6 leaf transitions per 55-record scan where a B-tree walks contiguous leaf arrays.
>
> On dense clustered keys (`benches/ycsb_dense.rs`, workload: `workload_ycsb_dense`), key clustering amortizes leaf transitions (~322 records per leaf, 0.003 transitions/record), **inverting the result in Expanse's favor**:
> - At $N=1\text{M}$ sorted: `ExpanseBlobMap` leads `BTreeMap` **1.027×** [1.026, 1.029] (2.197 vs 2.138 Mops/s; workload: `workload_ycsb_dense`).
> - At $N=10\text{M}$ sorted: `ExpanseBlobMap` leads `BTreeMap` **1.157×** [1.155, 1.158] (1.723 vs 1.490 Mops/s; workload: `workload_ycsb_dense`).
> - `ExpanseMap (u64)` leads `BTreeMap` across all dense populations (workload: `workload_ycsb_dense`): 4.88–4.90 Mops/s at 100k (1.22×–1.50×), 4.42–4.46 Mops/s at 1M (2.09×–2.89×), and 3.03–3.83 Mops/s at 10M (2.57×–2.98×).

> **Per-operation latency percentiles** are measured under 64-op window means (calibrated bracket ~23.5 ns, residual overhead <0.37 ns/op).
> The historical p95–p99.9 tail of ~38–41 µs (e.g. 37,755 ns on A and 38,224 ns on F from commit `43b46f38`) was an artifact of uncalibrated single-op brackets and unmasked write errors. Under window-mean sampling with valid writes, `ExpanseBlobMap` p95 is **64.5 ns** on Workload A and **72.4 ns** on Workload F, with slow windows (>8× median) counting only ~7–8 out of 3,125 windows per round. The unmeasured slab allocation stall hypothesis is formally retracted.

**Key Architectural Insights for Database Engineers:**
1. **Workload D (Read Latest)**: `ExpanseBlobMap` measures **1.955×** [1.937, 1.971] on shuffled keys (34.79 vs 17.79 Mops/s) and **2.275×** [2.207, 2.331] on sorted keys (35.39 vs 15.58 Mops/s; workload: `workload_ycsb`, BCa 95% intervals over paired rounds). The earlier uncalibrated ~5.7× and 5.02× criterion medians on non-read-latest D with rejected writes are retracted.
2. **Against the RocksDB `SkipMap` model**: `ExpanseBlobMap` measures **4.77× to 5.88×** `crossbeam_skiplist::SkipMap`'s throughput across Workloads A, B, C, D, F on shuffled keys (A: 5.808 [5.693, 5.958], B: 5.883 [5.830, 5.938], C: 5.604 [5.481, 5.703], D: 4.774 [4.755, 4.797], F: 5.634 [5.604, 5.694]) and **4.53× to 5.33×** on sorted keys (A: 5.203, B: 5.142, C: 4.899, D: 4.526, F: 5.331). The earlier 8.14×–11.14× criterion medians are retracted.
3. **Concurrency Scaling**: every `Sync*` wrapper now has a multi-writer path: Stage B OLC (#568) on `SyncExpanseSet` and `SyncExpanseMap` takes per-node version locks down disjoint key expanses, and #929 added per-node writes to `SyncExpanseStrMap`, CAS bucket publication to `SyncExpanseBytesMap` and per-writer arenas to `SyncExpanseBlobMap` (`docs/ARCHITECTURE.md` §4.1–§4.2). The §3.2 write-mixed cells were measured at `76432c5c`, before the #929 paths, and are not re-measured here. See the #1086 caveat in §3.1.

### 7.3 Architectural Selection Guide

```
 What is your database subsystem requirement?
  │
  ├── 1. Document ID / Row ID Indexing, Filter Masks, Inverted Lists
  │      └── Single-Threaded / Batch:  Use `ExpanseSet` (Judy1)
  │      └── Highly Concurrent OLTP:    Use `SyncExpanseSet` (OCC; see #1086, §3.1)
  │
  ├── 2. 64-bit Key-Value Index, MemTable, Secondary Index, Sequence Tracking
  │      └── Single-Threaded / Batch:  Use `ExpanseMap` (JudyL)
  │      └── Concurrent Read / Write:  Use `SyncExpanseMap` (OCC; see #1086, §3.1)
  │
  ├── 3. String / Text Dictionaries, URLs, Hierarchical Metric Names
  │      └── NUL-Terminated / Text:    Use `ExpanseStrMap` (JudySL)
  │      └── Arbitrary Binary Blobs:   Use `ExpanseBytesMap` (JudyHS)
  │
  ├── 4. Cross-Process Analytics / Worker IPC  [roadmap — see §6, not yet implemented]
  │      └── Shared Off-Heap Mmap:     (target) Position-Independent Base-Relative Layout
  │
  └── 5. When a trie is the wrong tool
         └── Unordered point lookups on random or hashed keys:  a hash table
         └── String keys where ordered scans or memory dominate: HOT or Masstree
         └── Memory-critical random integer keys:               measure at your N
```

Branch 5 is decided by a workload property, not a product list: a trie is paid for in order and shared prefixes, and a workload that uses neither pays for them without using them. The evidence behind each leaf, with its workload and interval:

- **Random or hashed point lookups.** `hashbrown` beats trie descent on uniform-random keys; the gap is small while the set is cache-resident and closes on sequential keys (workload: `core_compare`; README [§2](../README.md#2-expansemap-vs-hashbrownhashmap--btreemap)). Content fingerprints and hashed identifiers are this case whatever the application.
- **String scans and memory.** HOT wins ordered scans in every string cell measured and holds strings in less memory; Masstree wins most string scans and inserts (workloads: `hot_str_ptr`, `masstree_str_map`; README [§3](../README.md#3-trie-competitors-art-hot-and-masstree)). Expanse still wins several string point-lookup cells, so a lookup-dominated string workload belongs on branch 3.
- **Random-key memory.** Expanse's bytes/key is a sawtooth in expanse occupancy λ = N / 2¹⁶, HOT and Masstree are flat, and a growing hash table steps with its load factor, so which is smaller changes with the population ([ARCHITECTURE.md §3.5](ARCHITECTURE.md#35-per-key-memory-is-a-sawtooth-in-expanse-occupancy-and-leaf_cap-sets-the-tooth)). Measure at the population you will run.

---

## 8. Summary

Expanse provides modern database engines with a unified, high-performance family of digital trie data structures:
- **Search & Inverted Indexes**: 0.07–0.36 B/docID on dense and clustered keys (set: presence only); against Roaring, memory and Boolean-query cost are mixed and mostly losses — see §2.1 and the search suite.
- **MVCC Engine Visibility**: Reader validation without a lock on the common path, scaling on bounded-keyspace read workloads at 16 threads — `SyncExpanseMap` 361 M ops/s (C(16) = 9.44 [9.43, 9.46]), `SyncExpanseBytesMap` 126 M ops/s (11.03–11.08×), `SyncExpanseStrMap` 73.3–75.6 M ops/s (10.63–10.99×) (workload: `core_concurrency`) — while the `Mutex<Expanse*>` baselines of the blob and string key types fall to 0.13×–0.30× *(measured: reference host — Intel i9-12900F, runs [34881026495](https://github.com/orieg/expanse/actions/runs/34881026495) and [34882381735](https://github.com/orieg/expanse/actions/runs/34882381735), commit `76432c5c`, `docs/benchmarks/concurrency/results/baseline_concurrent_mixed.json`)*. Write-mixed workloads are the weak regime — see §3.2; the current 50/50 cells are in `docs/benchmarks/concurrency/README.md` §12. The wrappers carry an open soundness issue, #1086 (§3.1).
- **Columnar Symbol Dictionaries**: Deduplicated string storage on shared-prefix strings via 8-byte big-endian chunk decomposition and tail collapse.
- **MemTables & Secondary Indexes**: Rebalance-free $O(\text{depth})$ ordered key indexing with fast point/prefix lookups (full ordered iteration is faster than a B-tree for dense keys, still slower on sparse keys — see §7.1†).
- **Shared Memory IPC** *(roadmap — not implemented; see §6)*: Zero-deserialization analytical query sharing across multi-worker engine processes.
