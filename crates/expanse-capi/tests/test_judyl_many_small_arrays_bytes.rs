//! Bytes per array that a program holding many small JudyL arrays keeps from
//! the allocator, through the C ABI (Refs #1742; the stress-ng suite's
//! METHODOLOGY.md §15, bars B1 and B2).
//!
//! `test_judyl_small_array_bytes.rs` pins one array on its own. Process-wide
//! slab pooling (`slab-pooling`) changes nothing there, since one array still
//! needs a page per size class; it changes what many arrays held at once
//! cost, because they share the pages. This test builds `arrays` identical
//! arrays of `keys` keys (the keys `scripts/slab_pooling_bounds.py` models),
//! keeps them all, and divides the process's live bytes by the number of
//! arrays. It then frees every array and checks every byte comes back.
//!
//! The table pins the figures exactly, per build: byte accounting is
//! deterministic, and a counting global allocator sees every byte the
//! process holds. One test in this binary, so nothing else allocates while
//! it counts. Excluded from Miri: it installs a global allocator and builds
//! hundreds of thousands of arrays.
#![cfg(all(target_pointer_width = "64", not(miri)))]

use core::ffi::c_void;
use core::ptr::null_mut;
use expanse::{JudyLFreeArray, JudyLGet, JudyLIns, Word};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};

static LIVE: AtomicIsize = AtomicIsize::new(0);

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

/// The `i`th key of every array (`scripts/slab_pooling_bounds.py`).
fn key(i: usize) -> Word {
    (i as Word + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

/// Builds `arrays` arrays of `keys` keys, returns the bytes the process holds
/// for them (the table of array words excluded), and frees them all.
fn held(arrays: usize, keys: usize) -> usize {
    let mut table: Vec<*mut c_void> = vec![null_mut(); arrays];
    let before = LIVE.load(Ordering::Relaxed);
    for arr in &mut table {
        for i in 0..keys {
            // SAFETY: standard JudyL usage; each slot is written before the
            // next call that mutates the array.
            unsafe {
                let slot = JudyLIns(arr, key(i), null_mut()).cast::<Word>();
                assert!(!slot.is_null() && slot as usize != usize::MAX);
                *slot = i;
            }
        }
    }
    let bytes = LIVE.load(Ordering::Relaxed) - before;
    for arr in &mut table {
        // SAFETY: a live array built above; the probe reads the last key.
        let v = unsafe { JudyLGet(*arr, key(keys - 1), null_mut()) }.cast::<Word>();
        assert!(!v.is_null());
        // SAFETY: frees an array built above; the word is nulled.
        unsafe { JudyLFreeArray(arr, null_mut()) };
        assert!(arr.is_null());
    }
    #[cfg(feature = "slab-pooling")]
    {
        let s = expanse_trie::slab_pool::stats();
        assert_eq!(s.blocks_out, 0, "{arrays} x {keys}: blocks left out: {s:?}");
        expanse_trie::slab_pool::trim();
    }
    assert_eq!(
        LIVE.load(Ordering::Relaxed),
        before,
        "{arrays} x {keys}: bytes left after freeing every array"
    );
    usize::try_from(bytes).expect("non-negative")
}

/// The pre-registered cells, at a tenth of their array counts so the
/// unpooled build stays near 220 MB. `EXPANSE_MANY_SMALL_FULL=1` runs them at
/// full size (100,000 arrays of up to 31 keys hold about 2.2 GB unpooled),
/// prints the figures and checks only that every byte comes back.
const CELLS: [(usize, usize); 6] = [
    (10_000, 1),
    (10_000, 10),
    (10_000, 20),
    (10_000, 31),
    (2_000, 50),
    (1_000, 100),
];

#[test]
fn bytes_per_array_when_many_small_arrays_are_held() {
    let full = std::env::var_os("EXPANSE_MANY_SMALL_FULL").is_some_and(|v| v == "1");
    let scale = if full { 10 } else { 1 };
    let cells = CELLS.map(|(arrays, keys)| (arrays * scale, keys));
    let got: Vec<(usize, usize, usize)> = cells
        .iter()
        .map(|&(arrays, keys)| (arrays, keys, held(arrays, keys)))
        .collect();
    for &(arrays, keys, bytes) in &got {
        eprintln!(
            "census arrays={arrays} keys={keys} bytes={bytes} per_array={:.2}",
            bytes as f64 / arrays as f64
        );
    }
    if !full {
        assert_eq!(got, EXPECTED, "(arrays, keys, bytes held)");
    }
}

/// (arrays, keys, bytes held for all of them), per build. Unpooled, an array
/// costs its handle and a page per class whatever the count; pooled, the
/// figures are `scripts/slab_pooling_bounds.py`'s at 1, 10, 20 and 31 keys
/// exactly, and 5.0% and 2.6% above it at 50 and 100 keys, where blocks held
/// only inside one operation add to the classes the model counts. With the
/// small-array fast path an array of 31 keys or fewer is its 512-byte box in
/// both builds; above that the box stays beside the mainline map.
const EXPECTED: [(usize, usize, usize); 6] = TABLE;

#[cfg(all(not(feature = "slab-pooling"), not(feature = "small-array-fast-path")))]
const TABLE: [(usize, usize, usize); 6] = [
    (10_000, 1, 48_080_000),
    (10_000, 10, 211_920_000),
    (10_000, 20, 215_760_000),
    (10_000, 31, 217_040_000),
    (2_000, 50, 58_768_000),
    (1_000, 100, 30_408_000),
];
#[cfg(all(feature = "slab-pooling", not(feature = "small-array-fast-path")))]
const TABLE: [(usize, usize, usize); 6] = [
    (10_000, 1, 7_283_840),
    (10_000, 10, 11_539_584),
    (10_000, 20, 15_379_584),
    (10_000, 31, 16_659_584),
    (2_000, 50, 5_610_112),
    (1_000, 100, 5_197_120),
];
#[cfg(all(not(feature = "slab-pooling"), feature = "small-array-fast-path"))]
const TABLE: [(usize, usize, usize); 6] = [
    (10_000, 1, 5_120_000),
    (10_000, 10, 5_120_000),
    (10_000, 20, 5_120_000),
    (10_000, 31, 5_120_000),
    (2_000, 50, 59_792_000),
    (1_000, 100, 30_920_000),
];
#[cfg(all(feature = "slab-pooling", feature = "small-array-fast-path"))]
const TABLE: [(usize, usize, usize); 6] = [
    (10_000, 1, 5_120_000),
    (10_000, 10, 5_120_000),
    (10_000, 20, 5_120_000),
    (10_000, 31, 5_120_000),
    (2_000, 50, 6_634_112),
    (1_000, 100, 5_709_120),
];
