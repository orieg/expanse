//! Dependent node visits counted **on the real lookup descent** (Refs #1249).
//!
//! Compiled only with the `descent-visits` diagnostic feature. Without it this
//! module does not exist and every `descent_visit!` site in the lookup engine
//! expands to no tokens at all, so the default build's lookup code is the
//! same token stream it was before the counters existed (AGENTS.md §2.1
//! invariant 5).
//!
//! # What it counts
//!
//! The same three quantities as the validator-side walker
//! (`validate::ProbeVisits`), but bumped from inside `get::test_set` /
//! `get::get_map` (through their shared walks) and from the root-leaf arms of
//! `ExpanseMap::get` and `ExpanseSet::contains`:
//!
//! - `edges_followed`: a branch node (`BranchL3`, `BranchL7`, `BranchB`,
//!   `BranchU`) entered, one per node, nested `BranchU` levels included;
//! - `branch_b_subarrays`: a `BranchB` subarray pointer loaded after its
//!   bitmap test hit;
//! - `leaf_loads`: a root leaf, linear leaf or bitmap leaf entered after its
//!   decode check, plus the value subarray of a map bitmap-leaf hit and the
//!   value array of a multi-key map immediate hit.
//!
//! The walker and this counter are two independent records of the same
//! descent. `tests/test_descent_visits.rs` asserts they agree per probe, so a
//! change to either one that the other does not mirror fails a test — the
//! walker-drift gate #1249 asks for.
//!
//! Not instrumented: the batched descents (`get_map_batch`,
//! `test_set_batch`), `get_slot_ptr` / `locate_slot*`, the navigation and
//! cursor walks, and the 32-bit engine. A probe through any of them reads 0.
//!
//! # Scope
//!
//! The counters are **per thread** (a `thread_local!`), so a measurement on
//! one thread is never disturbed by another; the feature therefore needs
//! `std`. Every walk that reaches the shared lookup bodies is counted,
//! including `get_map_near`, which some write paths use: reset or [`take`]
//! immediately before the probes being measured.
//!
//! Diagnostic output only. Not a gate and not citable as a latency figure
//! until compared with wall clock on the reference host (#1249).

use std::cell::Cell;

/// Per-thread totals of dependent node visits since the last reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DescentVisits {
    /// Branch nodes entered.
    pub edges_followed: u64,
    /// `BranchB` subarray pointers loaded.
    pub branch_b_subarrays: u64,
    /// Leaf, bitmap-leaf value subarray and immediate value array loads.
    pub leaf_loads: u64,
}

impl DescentVisits {
    /// Sum of the three counts.
    #[must_use]
    pub const fn total(&self) -> u64 {
        self.edges_followed + self.branch_b_subarrays + self.leaf_loads
    }
}

/// A counted visit. Index into the per-thread counter array.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub enum Visit {
    /// A branch node entered.
    Edge = 0,
    /// A `BranchB` subarray pointer loaded.
    BranchBSubarray = 1,
    /// A leaf (or value array) loaded.
    Leaf = 2,
}

std::thread_local! {
    static COUNTS: Cell<[u64; 3]> = const { Cell::new([0; 3]) };
}

/// Adds one visit of kind `v` to the calling thread's counters.
#[doc(hidden)]
#[inline]
pub fn bump(v: Visit) {
    COUNTS.with(|c| {
        let mut a = c.get();
        a[v as usize] += 1;
        c.set(a);
    });
}

/// Zeroes the calling thread's counters.
pub fn reset() {
    COUNTS.with(|c| c.set([0; 3]));
}

/// The calling thread's counters since its last reset.
#[must_use]
pub fn snapshot() -> DescentVisits {
    let a = COUNTS.with(Cell::get);
    DescentVisits {
        edges_followed: a[0],
        branch_b_subarrays: a[1],
        leaf_loads: a[2],
    }
}

/// Returns the calling thread's counters and zeroes them.
#[must_use]
pub fn take() -> DescentVisits {
    let s = snapshot();
    reset();
    s
}

/// Runs `f` and returns its result with the visits it made on this thread.
/// The counters are zeroed before `f` runs and after it returns.
pub fn measure<R>(f: impl FnOnce() -> R) -> (R, DescentVisits) {
    reset();
    let r = f();
    (r, take())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descent_visits_counter_bump_take_and_measure() {
        reset();
        bump(Visit::Edge);
        bump(Visit::Edge);
        bump(Visit::BranchBSubarray);
        bump(Visit::Leaf);
        let s = snapshot();
        assert_eq!(
            s,
            DescentVisits {
                edges_followed: 2,
                branch_b_subarrays: 1,
                leaf_loads: 1
            }
        );
        assert_eq!(s.total(), 4);
        assert_eq!(take(), s);
        assert_eq!(snapshot(), DescentVisits::default());
        let ((), m) = measure(|| bump(Visit::Leaf));
        assert_eq!(m.leaf_loads, 1);
        assert_eq!(m.total(), 1);
        assert_eq!(snapshot(), DescentVisits::default());
    }

    #[test]
    fn descent_visits_counter_is_per_thread() {
        reset();
        bump(Visit::Edge);
        let other = std::thread::spawn(|| {
            bump(Visit::Leaf);
            bump(Visit::Leaf);
            snapshot()
        })
        .join()
        .unwrap();
        assert_eq!(other.leaf_loads, 2);
        assert_eq!(other.edges_followed, 0);
        assert_eq!(snapshot().edges_followed, 1);
        assert_eq!(snapshot().leaf_loads, 0);
        reset();
    }
}
