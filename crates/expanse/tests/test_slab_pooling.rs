//! `slab-pooling`: every way a tree ends or releases memory gives its
//! slab-class blocks back to the process-wide arena, and the arena gives its
//! pages back (METHODOLOGY.md §15 of the stress-ng suite, bar B3).
//!
//! The arena is process-wide, so its counters see every tree in the process.
//! This binary therefore holds **one** test, which runs its scenarios in
//! order on its own thread (and on threads it spawns and joins), so each
//! exact count below is this test's alone. Other test binaries are other
//! processes, with arenas of their own.
//!
//! A counting global allocator checks the end state: once every tree is gone
//! and the cached empty pages are trimmed, the process holds no more bytes
//! than before the scenario. The scenarios run twice and the bytes are
//! counted on the second pass, after what is allocated once per process.
//!
//! Excluded from Miri: it installs a global allocator and builds 100,000
//! trees; the arena's unsafe code is covered under Miri by the
//! `alloc::tests::pooled_*` unit tests.
#![cfg(all(target_pointer_width = "64", feature = "slab-pooling", not(miri)))]

use expanse_trie::alloc::NodeAlloc;
use expanse_trie::slab_pool::{self, PoolStats};
use expanse_trie::{ExpanseMap, ExpanseSet};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

static LIVE: AtomicIsize = AtomicIsize::new(0);
static COUNT_BYTES: AtomicBool = AtomicBool::new(false);

struct Counting;

// SAFETY: forwards every call to `System` unchanged; the bookkeeping is one
// atomic add and never allocates.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        // SAFETY: forwarded with the caller's layout.
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            LIVE.fetch_add(l.size() as isize, Ordering::Relaxed);
        }
        p
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        // SAFETY: forwarded with the caller's layout.
        let p = unsafe { System.alloc_zeroed(l) };
        if !p.is_null() {
            LIVE.fetch_add(l.size() as isize, Ordering::Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size() as isize, Ordering::Relaxed);
        // SAFETY: `p` came from `System` with this layout.
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        // SAFETY: forwarded with the caller's arguments.
        let q = unsafe { System.realloc(p, l, n) };
        if !q.is_null() {
            LIVE.fetch_add(n as isize - l.size() as isize, Ordering::Relaxed);
        }
        q
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

fn key(i: usize) -> u64 {
    (i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

fn map_of(keys: usize) -> ExpanseMap {
    let mut m = ExpanseMap::new();
    for i in 0..keys {
        m.insert(key(i), i as u64);
    }
    m
}

/// Arena state with nothing handed out and nothing cached.
const EMPTY: PoolStats = PoolStats {
    pages: 0,
    cached: 0,
    blocks_out: 0,
    bytes_out: 0,
};

/// Trims the cached pages and checks the arena and the process are back to
/// where `scenario` started.
fn settled(scenario: &str, live_before: Option<isize>) {
    let s = slab_pool::stats();
    assert_eq!(
        (s.blocks_out, s.bytes_out),
        (0, 0),
        "{scenario}: blocks left handed out with no tree to own them: {s:?}"
    );
    slab_pool::trim();
    assert_eq!(
        slab_pool::stats(),
        EMPTY,
        "{scenario}: pages left after trim"
    );
    // The first pass runs each path once so that what the runtime and the
    // engine allocate once per process (the panic machinery, lazily built
    // tables) is in place; the second pass then counts exactly.
    let Some(live_before) = live_before else {
        return;
    };
    if !COUNT_BYTES.load(Ordering::Relaxed) {
        return;
    }
    assert_eq!(
        LIVE.load(Ordering::Relaxed),
        live_before,
        "{scenario}: process bytes not back to their value before the scenario"
    );
}

/// Many small maps share pages, and dropping them returns every block.
fn many_small_maps_then_drop() {
    let before = LIVE.load(Ordering::Relaxed);
    let maps: Vec<ExpanseMap> = (0..10_000).map(|_| map_of(10)).collect();
    let s = slab_pool::stats();
    // Main holds 5 pages per 10-key map; pooled, 10,000 of them fit in the
    // pages `scripts/slab_pooling_bounds.py` packs them into (397 + 794 +
    // 1588 + 3226 + 4762 at 100,000; here a tenth, rounded up per class).
    let packed: usize = [(16, 252), (32, 126), (64, 63), (128, 31), (192, 21)]
        .iter()
        .map(|&(_, per_page)| 10_000usize.div_ceil(per_page))
        .sum();
    assert_eq!(s.pages, packed, "pages for 10,000 ten-key maps: {s:?}");
    assert_eq!(s.blocks_out, 50_000, "five blocks per ten-key map: {s:?}");
    let held: usize = maps.iter().map(ExpanseMap::mem_held).sum();
    assert_eq!(
        held,
        10_000 * (16 + 32 + 64 + 128 + 192),
        "a pooled map holds its own blocks and no page"
    );
    drop(maps);
    settled("drop", Some(before));
}

/// `clear` on a map with entries: the entries are freed, then every free
/// block goes back while the map is still alive.
fn clear_returns_blocks_while_alive() {
    let before = LIVE.load(Ordering::Relaxed);
    let mut m = map_of(10);
    let mut set = ExpanseSet::new();
    for i in 0..1_000 {
        set.insert(key(i));
    }
    m.clear();
    set.clear();
    assert_eq!((m.mem_used(), m.mem_held()), (0, 0));
    assert_eq!(set.mem_held(), 0);
    assert_eq!(
        slab_pool::stats().blocks_out,
        0,
        "clear kept blocks the arena cannot see"
    );
    // The cleared map takes blocks again and gives them back on drop.
    for i in 0..10 {
        m.insert(key(i), 1);
    }
    drop((m, set));
    settled("clear", Some(before));
}

/// `shrink_to_fit` on a map whose keys were all removed: nothing is live,
/// so every block goes back and the handle is a new one again.
fn shrink_emptied_map() {
    let before = LIVE.load(Ordering::Relaxed);
    let mut m = map_of(100);
    for i in 0..100 {
        m.remove(key(i));
    }
    assert_eq!(m.mem_used(), 0);
    let held = m.mem_held();
    assert!(
        held > 0,
        "removals leave free blocks on the map's freelists"
    );
    assert_eq!(
        m.shrink_to_fit(),
        held,
        "shrink_to_fit returns what was held"
    );
    assert_eq!(m.mem_held(), 0);
    assert_eq!(
        slab_pool::stats().blocks_out,
        0,
        "shrink_to_fit kept blocks"
    );
    drop(m);
    settled("shrink_to_fit", Some(before));
}

/// `release_free` (through `shrink_to_fit`) on a map that still has entries: free blocks go back, live
/// ones stay out, and `mem_held` falls by exactly the bytes released.
fn release_free_partly_emptied() {
    let before = LIVE.load(Ordering::Relaxed);
    // 10 keys: one 192 B root leaf, every block a slab class.
    let mut m = map_of(10);
    for i in 5..10 {
        m.remove(key(i));
    }
    let used = m.mem_used();
    let held = m.mem_held();
    assert!(used > 0 && held > used);
    // `shrink_to_fit` is `release_free`; with entries live it takes the
    // per-block path rather than the release of everything.
    assert_eq!(m.shrink_to_fit(), held - used);
    assert_eq!(m.mem_held(), used);
    let s = slab_pool::stats();
    assert_eq!(
        s.bytes_out, used,
        "release_free left free blocks out of the arena: {s:?}"
    );
    drop(m);
    settled("release_free", Some(before));
}

/// Trees built on several threads at once, dropped on another.
fn threads_share_the_arena() {
    let before = LIVE.load(Ordering::Relaxed);
    let handles: Vec<_> = (0..8)
        .map(|t| {
            std::thread::spawn(move || {
                let mut keep = Vec::new();
                for round in 0..200 {
                    let mut m = map_of(1 + (round + t) % 40);
                    if round % 3 == 0 {
                        m.clear();
                    }
                    keep.push(m);
                    if keep.len() > 50 {
                        keep.swap_remove(round % 50);
                    }
                }
                keep
            })
        })
        .collect();
    let all: Vec<ExpanseMap> = handles
        .into_iter()
        .flat_map(|h| h.join().expect("worker"))
        .collect();
    assert!(slab_pool::stats().blocks_out > 0);
    drop(all);
    settled("threads", Some(before));
}

/// A tree that has taken an arena block cannot be shared: the collector
/// frees blocks one by one, which a page shared with other trees cannot
/// survive.
fn defer_to_refuses_a_pooled_tree() {
    let a = NodeAlloc::new();
    let p = a.alloc_bytes(16);
    let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        a.defer_to(std::sync::Arc::new(expanse_trie::occ::Collector::new()));
    }));
    assert!(
        refused.is_err(),
        "defer_to accepted a tree holding pool blocks"
    );
    // SAFETY: `p` came from `alloc_bytes(16)` on `a` and is not used again.
    unsafe { a.free_bytes(p, 16) };
    drop(a);
    // The arena only: the panic's report grows the test harness's captured
    // output, which a byte count would see.
    settled("defer_to", None);
}

#[test]
fn every_release_path_returns_blocks_to_the_arena() {
    slab_pool::trim();
    assert_eq!(slab_pool::stats(), EMPTY, "arena not empty at start");
    // `SLAB_POOL_ONLY=<scenario>` runs one scenario alone, so a mutation of
    // one release path shows which scenarios it breaks, not only the first.
    let only = std::env::var("SLAB_POOL_ONLY").ok();
    let scenarios: [(&str, fn()); 6] = [
        ("many_small_maps_then_drop", many_small_maps_then_drop),
        (
            "clear_returns_blocks_while_alive",
            clear_returns_blocks_while_alive,
        ),
        ("shrink_emptied_map", shrink_emptied_map),
        ("release_free_partly_emptied", release_free_partly_emptied),
        ("threads_share_the_arena", threads_share_the_arena),
        (
            "defer_to_refuses_a_pooled_tree",
            defer_to_refuses_a_pooled_tree,
        ),
    ];
    let mut ran = 0;
    for count_bytes in [false, true] {
        COUNT_BYTES.store(count_bytes, Ordering::Relaxed);
        for (name, run) in scenarios {
            if only.as_deref().is_none_or(|o| o == name) {
                run();
                ran += 1;
            }
        }
    }
    assert!(ran > 0, "SLAB_POOL_ONLY={only:?} names no scenario");
}
