//! Deletion-vector cells: requested bytes per deleted position, all arms.
//!
//! `docs/benchmarks/search_inverted_index/METHODOLOGY.md` §7.4 item 1. Each
//! arm is built alone from the same positions in the same order. A Rust
//! arm's bytes are read from a `GlobalAlloc` hook that records the requested
//! `Layout::size` of every live allocation; a CRoaring arm's from CRoaring's
//! memory hook, which records the size each call requested and not the hook's
//! own 16-byte header. The hook's counters must read zero before each CRoaring
//! build and zero again after the drop, or the run fails. Beside the bytes,
//! each row carries the arm's portable serialized size (Roaring arms) or
//! `mem_used()` (Expanse arms), and each cell the position fingerprint the
//! runner checks against `scripts/dv_bounds.py` (K1).
//!
//! Nothing is timed. The counts are exact and identical on every run.
//!
//! # Workload shape
//!
//! | Property | Value |
//! |---|---|
//! | `workload_id` | `search_dv_memory` |
//! | `group` | 7 |
//! | `population` | Deleted row positions of one data file of 10⁶ or 10⁷ rows: `sparse` f ∈ {0.1%, 1%, 10%}, `clustered` f ∈ {1%, 10%} × L ∈ {32, 1024}, `prefix` f ∈ {1%, 10%, 50%} (`scripts/dv_bounds.py::gen_positions`, Rust twin in `src/lib.rs`); `--quick`: 10⁶ rows, one cell per shape |
//! | `insertion_order` | both: `sorted` is ascending position order (the order Velox's writer receives deletes in, METHODOLOGY §7.2), `shuffled` a Fisher–Yates permutation from the suite PRNG; one row per order |
//! | `probes_and_reuse` | None: a census, no probe |
//! | `hit_rate` | n/a (no lookup) |
//! | `miss_gen_method` | n/a (no lookup) |
//! | `value_dereference` | n/a (sets carry no value); every arm's count and position sum are read back once after the census, outside it |
//! | `measured_region` | Nothing is timed. The byte window opens on an empty structure and closes when the build (and `run_optimize` for `_run` arms, `shrink_to_fit` for `_shrunk` rows) returns; positions and the build order exist before it opens and are not counted |
//! | `arm_symmetry` | Identical positions and build order on every arm; one insert per position on every arm. Requested bytes on every arm: `Layout::size` for the Rust arms (`ExpanseSet`, `ExpanseSet32`, `RoaringTreemap`, `RoaringBitmap`), the `size` CRoaring passes its memory hook for the four CRoaring arms; the hook's 16-byte header is not counted. `_run` arms call `run_optimize()` once after the build; no arm calls `shrink_to_fit` except the `_shrunk` rows, which are extra rows and never replace a built arm. 32-bit arms hold the same positions as `u32` (every cell is below 2³²) |
//! | `statistics` | Exact byte and allocation counts, one per cell, no interval |
//! | `verdict` | **PASS** `[verified: CODE READ]`: requested bytes of the build alone, per arm, in both orders; the CRoaring counters are checked to return to zero. |

use expanse_croaring_bench::{
    C32, C64, Cli, DvSet, ExpSet, ExpSet32, ORDERS, Rs32, RsTreemap, build_order, cell_key, cli,
    croaring_live_allocs, croaring_live_bytes, deleted_count, emit, fingerprint,
    install_counting_hook, positions,
};
use serde_json::{Value, json};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Counts the bytes every live Rust allocation requested, and the live allocations.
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
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: delegating to the System allocator with the caller's layout.
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            LIVE_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
            LIVE_ALLOCS.fetch_add(1, Ordering::Relaxed);
        }
        ptr
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE_BYTES.fetch_sub(layout.size(), Ordering::Relaxed);
        LIVE_ALLOCS.fetch_sub(1, Ordering::Relaxed);
        // SAFETY: `ptr` was returned by this allocator with this `layout`.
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

/// Which counter an arm's bytes are read from.
#[derive(Clone, Copy)]
enum Counter {
    Rust,
    CRoaring,
}

fn read(c: Counter) -> (usize, usize) {
    match c {
        Counter::Rust => (
            LIVE_BYTES.load(Ordering::SeqCst),
            LIVE_ALLOCS.load(Ordering::SeqCst),
        ),
        Counter::CRoaring => (croaring_live_bytes(), croaring_live_allocs()),
    }
}

/// One census row: builds `S` from `order`, applies `after`, and reads the
/// bytes and allocations it left live on counter `c`.
fn census<S: DvSet>(
    c: Counter,
    order: &str,
    build: &[u64],
    want: (u64, u64),
    row_name: &str,
    after: impl FnOnce(&mut S),
) -> Value {
    if let Counter::CRoaring = c {
        assert_eq!(
            read(c),
            (0, 0),
            "{row_name}: CRoaring counters not at zero before the build"
        );
    }
    let (b0, a0) = read(c);
    let mut s = S::build(build);
    after(&mut s);
    let (b1, a1) = read(c);
    let (bytes, allocs) = (b1 - b0, a1 - a0);
    // Read back outside the window: every position, in order.
    let (sum, n) = s.fold();
    assert_eq!((sum, n), want, "{row_name}: read back a different set");
    assert_eq!(s.count(), want.1, "{row_name}: count");
    let mut r = json!({
        "order": order,
        "arm": row_name,
        "requested_bytes": bytes,
        "allocations": allocs,
        "bytes_per_position": bytes as f64 / want.1 as f64,
        "width": if S::NARROW { 32 } else { 64 },
    });
    let o = r.as_object_mut().expect("row object");
    if let Some(p) = s.portable_bytes() {
        o.insert("portable_bytes".into(), json!(p));
    }
    if let Some(m) = s.mem_used() {
        o.insert("mem_used".into(), json!(m));
    }
    drop(s);
    if let Counter::CRoaring = c {
        assert_eq!(
            read(c),
            (0, 0),
            "{row_name}: CRoaring bytes outstanding after the drop"
        );
    }
    r
}

fn run(cli: &Cli) -> Vec<Value> {
    let mut cells = Vec::new();
    for &rows in &cli.rows {
        for &shape in &cli.shapes {
            let k = deleted_count(rows, shape.frac);
            let (pos, _present) = positions(shape, rows, k);
            let want = (pos.iter().fold(0u64, |a, &p| a.wrapping_add(p)), k);
            let mut memory = Vec::new();
            for order in ORDERS {
                let b = build_order(&pos, order);
                memory.push(census::<ExpSet>(
                    Counter::Rust,
                    order,
                    &b,
                    want,
                    "expanse_set",
                    |_| {},
                ));
                memory.push(census::<ExpSet>(
                    Counter::Rust,
                    order,
                    &b,
                    want,
                    "expanse_set_shrunk",
                    |s| {
                        s.0.shrink_to_fit();
                    },
                ));
                memory.push(census::<ExpSet32>(
                    Counter::Rust,
                    order,
                    &b,
                    want,
                    "expanse_set32",
                    |_| {},
                ));
                memory.push(census::<ExpSet32>(
                    Counter::Rust,
                    order,
                    &b,
                    want,
                    "expanse_set32_shrunk",
                    |s| {
                        s.0.shrink_to_fit();
                    },
                ));
                memory.push(census::<RsTreemap>(
                    Counter::Rust,
                    order,
                    &b,
                    want,
                    RsTreemap::NAME,
                    |_| {},
                ));
                memory.push(census::<Rs32>(
                    Counter::Rust,
                    order,
                    &b,
                    want,
                    Rs32::NAME,
                    |_| {},
                ));
                memory.push(census::<C64<false>>(
                    Counter::CRoaring,
                    order,
                    &b,
                    want,
                    C64::<false>::NAME,
                    |_| {},
                ));
                memory.push(census::<C64<true>>(
                    Counter::CRoaring,
                    order,
                    &b,
                    want,
                    C64::<true>::NAME,
                    |_| {},
                ));
                memory.push(census::<C32<false>>(
                    Counter::CRoaring,
                    order,
                    &b,
                    want,
                    C32::<false>::NAME,
                    |_| {},
                ));
                memory.push(census::<C32<true>>(
                    Counter::CRoaring,
                    order,
                    &b,
                    want,
                    C32::<true>::NAME,
                    |_| {},
                ));
            }
            let mut cell = cell_key(shape, rows, k);
            let o = cell.as_object_mut().expect("cell object");
            o.insert("fingerprint".into(), fingerprint(&pos));
            o.insert("rows_by_arm".into(), json!(memory));
            cells.push(cell);
        }
    }
    cells
}

fn main() {
    // Before any CRoaring structure exists (METHODOLOGY §7.4 item 1).
    install_counting_hook();
    let cli = cli();
    let cells = run(&cli);
    emit("search_dv_memory", &cli, "memory", cells);
}
