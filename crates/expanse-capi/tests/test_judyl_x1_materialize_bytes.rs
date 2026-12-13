//! Bytes the MATERIALIZED state of the X1 small-array fast path holds.
//!
//! `test_judyl_small_array_bytes.rs` pins the flat state under the default
//! threshold (31): every pinned size is one 512-byte block. This test pins
//! the other half of the state machine: it forces a low threshold
//! (`EXPANSE_X1_FLAT_CAP=8`, read once per process — each test target is
//! its own process, so nothing has cached the default yet) and pins what
//! arrays hold once the trie has materialized.
//!
//! The prediction, from the state machine: the first `cap` keys live flat
//! (512 bytes, one block); the materializing insert builds the mainline
//! trie and re-runs through it, so the array then holds the mainline
//! figure for its population plus the same 512-byte wrapper. With the
//! mainline table from `test_judyl_small_array_bytes.rs`: 10 keys =
//! 21_192 + 512 = 21_704 (7 blocks), 20 keys = 21_576 + 512 = 22_088
//! (8), 31 keys = 21_704 + 512 = 22_216 (8). The flat 1-key row stays
//! (512, 1).
//!
//! The `held` body also checks both life endings (delete-to-empty and
//! `JudyLFreeArray`) return every byte — that is the materialize->free
//! leak gate for the fast path.
//!
//! Excluded from Miri: it installs a global allocator, and what it checks
//! is byte accounting Miri's model does not change.
#![cfg(all(
    target_pointer_width = "64",
    not(miri),
    feature = "small-array-fast-path"
))]

// The threshold is read once per process and cached; each test target is
// its own process, and the single test below sets the override before its
// first `JudyL` call, so nothing has cached the default yet.
use core::ffi::c_void;
use core::ptr::null_mut;
use expanse::{JudyLCount, JudyLDel, JudyLFreeArray, JudyLGet, JudyLIns, Word};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    static TRACK: Cell<bool> = const { Cell::new(false) };
    static LIVE_BYTES: Cell<isize> = const { Cell::new(0) };
    static LIVE_BLOCKS: Cell<isize> = const { Cell::new(0) };
}

struct Counting;

fn note(size: usize, sign: isize) {
    if let Ok(true) = TRACK.try_with(Cell::get) {
        LIVE_BYTES.with(|b| b.set(b.get() + sign * size as isize));
        LIVE_BLOCKS.with(|c| c.set(c.get() + sign));
    }
}

// SAFETY: forwards every call to `System` unchanged; the bookkeeping touches
// only thread-local integers and never allocates.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        // SAFETY: forwarded with the caller's layout.
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            note(l.size(), 1);
        }
        p
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        // SAFETY: forwarded with the caller's layout.
        let p = unsafe { System.alloc_zeroed(l) };
        if !p.is_null() {
            note(l.size(), 1);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        note(l.size(), -1);
        // SAFETY: `p` came from `System` with this layout.
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        // SAFETY: forwarded with the caller's arguments.
        let q = unsafe { System.realloc(p, l, n) };
        if !q.is_null() {
            note(l.size(), -1);
            note(n, 1);
        }
        q
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// This thread's live bytes and live blocks since tracking began.
fn live() -> (usize, usize) {
    let (bytes, blocks) = (LIVE_BYTES.with(Cell::get), LIVE_BLOCKS.with(Cell::get));
    assert!(
        bytes >= 0 && blocks >= 0,
        "the count saw a free it did not see allocated"
    );
    (bytes as usize, blocks as usize)
}

/// The `i`th key of an array: distinct, spread over the whole word.
fn key(i: usize) -> Word {
    (i as Word + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

/// Builds a `keys`-key array, returns the bytes and blocks it holds, checks
/// it reads back, and checks both ways of ending its life return every byte.
fn held(keys: usize) -> (usize, usize) {
    LIVE_BYTES.with(|b| b.set(0));
    LIVE_BLOCKS.with(|c| c.set(0));
    TRACK.with(|t| t.set(true));
    let mut observed = (0, 0);
    for by_delete in [false, true] {
        let mut arr: *mut c_void = null_mut();
        // SAFETY: standard JudyL usage; each slot is written before the next
        // call that mutates the array.
        unsafe {
            for i in 0..keys {
                let slot = JudyLIns(&raw mut arr, key(i), null_mut()).cast::<Word>();
                assert!(
                    !slot.is_null() && slot as usize != usize::MAX,
                    "JudyLIns failed"
                );
                *slot = i;
            }
            observed = live();
            assert_eq!(JudyLCount(arr, 0, Word::MAX, null_mut()), keys);
            for i in 0..keys {
                let slot = JudyLGet(arr, key(i), null_mut()).cast::<Word>();
                // An `if`, not an `assert!`: the null test has to dominate
                // the read for a static analyser to see it as a guard.
                let value = if slot.is_null() { None } else { Some(*slot) };
                assert_eq!(value, Some(i), "{keys} keys: key {i}");
            }
            if by_delete {
                for i in 0..keys {
                    assert_eq!(JudyLDel(&raw mut arr, key(i), null_mut()), 1);
                }
            } else {
                JudyLFreeArray(&raw mut arr, null_mut());
            }
        }
        assert!(arr.is_null(), "{keys} keys: the array word is not null");
        assert_eq!(live(), (0, 0), "{keys} keys: bytes left after the array");
    }
    TRACK.with(|t| t.set(false));
    observed
}

/// One test, so the table is read on one thread in one order.
#[test]
fn bytes_held_by_a_materialized_x1_array() {
    // SAFETY: single-threaded harness startup, before the first `JudyL`
    // call in this process and with no other reader of the environment, so
    // no concurrent observer of `environ` exists.
    unsafe { std::env::set_var("EXPANSE_X1_FLAT_CAP", "8") };
    // (keys, bytes held, blocks held) at forced cap 8: the 1-key array
    // stays flat (one 512-byte block); every size past 8 materializes on
    // its 9th insert and then holds the mainline figure for that
    // population plus the 512-byte wrapper.
    const EXPECTED: [(usize, usize, usize); 4] = [
        (1, 512, 1),
        (10, 21_704, 7),
        (20, 22_088, 8),
        (31, 22_216, 8),
    ];
    let got: Vec<(usize, usize, usize)> = EXPECTED
        .iter()
        .map(|&(keys, _, _)| {
            let (bytes, blocks) = held(keys);
            (keys, bytes, blocks)
        })
        .collect();
    assert_eq!(got, EXPECTED, "(keys, bytes held, blocks held)");
}
