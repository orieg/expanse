//! What a `Judy*` insert does when memory runs out (`docs/COMPAT.md`
//! doc-gap D3): the process aborts. Stock libjudy returns `JERR`/`PJERR`
//! with `JU_ERRNO_NOMEM` instead.
//!
//! The abort ends the process, so each case runs in a child: this binary
//! again, with `CHILD` naming the case. The allocator below serves the
//! child until the case arms it, then fails every request from that thread.
#![cfg(all(target_pointer_width = "64", not(miri)))]

use core::cell::Cell;
use core::ffi::c_void;
use core::ptr::null_mut;
use expanse::{Judy1FreeArray, Judy1Set, JudyHSIns, JudyLFreeArray, JudyLIns, JudySLIns, Word};
use std::alloc::{GlobalAlloc, Layout, System};
use std::process::Command;

const CHILD: &str = "EXPANSE_TEST_ALLOC_FAILURE_CHILD";

thread_local! {
    static FAIL: Cell<bool> = const { Cell::new(false) };
}

struct Failing;

// SAFETY: every request goes to `System` unchanged, or returns null, which
// `GlobalAlloc::alloc` allows as "the allocation failed".
unsafe impl GlobalAlloc for Failing {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if FAIL.try_with(Cell::get).unwrap_or(false) {
            return null_mut();
        }
        // SAFETY: the caller's contract, passed through.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` came from `System.alloc` with `layout`.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOC: Failing = Failing;

/// Inserts far more keys than any block already held can absorb.
fn insert(case: &str) {
    let mut a: *mut c_void = null_mut();
    for i in 1..=100_000 as Word {
        let key = i.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let text = format_key(key);
        // SAFETY: `a` is null or a live array of the case's one type, and
        // `text` is NUL-terminated and outlives the call.
        unsafe {
            match case {
                "Judy1" => {
                    assert_eq!(Judy1Set(&raw mut a, key, null_mut()), 1);
                }
                "JudyL" => assert!(!JudyLIns(&raw mut a, key, null_mut()).is_null()),
                "JudySL" => {
                    assert!(!JudySLIns(&raw mut a, text.as_ptr(), null_mut()).is_null());
                }
                "JudyHS" => {
                    assert!(!JudyHSIns(&raw mut a, text.as_ptr().cast(), 16, null_mut()).is_null())
                }
                other => panic!("unknown case {other}"),
            }
        }
    }
    // SAFETY: `a` is a live array of the matching type; the other two leak,
    // in a process about to exit.
    unsafe {
        match case {
            "Judy1" => drop(Judy1FreeArray(&raw mut a, null_mut())),
            "JudyL" => drop(JudyLFreeArray(&raw mut a, null_mut())),
            _ => {}
        }
    }
}

/// 16 hexadecimal digits and a NUL, without allocating.
fn format_key(key: Word) -> [u8; 17] {
    let mut out = [0u8; 17];
    for (i, b) in out[..16].iter_mut().enumerate() {
        *b = b"0123456789abcdef"[(key >> (60 - 4 * i)) & 0xF];
    }
    out
}

/// The child's entry point; a no-op in the parent run.
#[test]
fn child() {
    let Ok(spec) = std::env::var(CHILD) else {
        return;
    };
    let (case, fail) = spec.split_once(' ').expect("`<case> <armed>`");
    FAIL.set(fail == "true");
    insert(case);
    FAIL.set(false);
}

fn run_child(case: &str, fail: bool) -> (std::process::ExitStatus, String) {
    let out = Command::new(std::env::current_exe().expect("own path"))
        .args(["--exact", "child", "--nocapture", "--test-threads=1"])
        .env(CHILD, format!("{case} {fail}"))
        .output()
        .expect("child starts");
    (
        out.status,
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn a_failed_allocation_aborts_the_process() {
    for case in ["Judy1", "JudyL", "JudySL", "JudyHS"] {
        // The control: the same inserts succeed when nothing fails, so the
        // abort below comes from the refused allocation.
        let (status, stderr) = run_child(case, false);
        assert!(status.success(), "{case} control: {status} {stderr}");

        let (status, stderr) = run_child(case, true);
        assert!(
            !status.success(),
            "{case}: returned after a refused allocation"
        );
        assert!(
            stderr.contains("memory allocation of"),
            "{case}: {status}, not the allocation-failure abort: {stderr}"
        );
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            assert_eq!(status.signal(), Some(6), "{case}: SIGABRT, got {status}");
        }
    }
}
