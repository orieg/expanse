//! Deletion-vector cells of the inverted-index suite, with CRoaring arms.
//!
//! Bench-only and detached from the root workspace; see `Cargo.toml` for why.
//! The pre-registration is `docs/benchmarks/search_inverted_index/METHODOLOGY.md`
//! §7, and its bounds are `scripts/dv_bounds.py`.
//!
//! This file holds what both harnesses share: the position generators (the
//! Rust twin of `dv_bounds.gen_positions`), the probe streams, the eight arms
//! behind one trait, CRoaring's counting memory hook, and the round timer.

use croaring::{Bitmap, Bitmap64, Portable};
use expanse_trie::{ExpanseSet, ExpanseSet32};
use roaring::{RoaringBitmap, RoaringTreemap};
use serde_json::{Value, json};
use std::alloc::{GlobalAlloc, Layout, System};
use std::ffi::c_void;
use std::hint::black_box;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// Generators (mirrored in scripts/dv_bounds.py; the runner checks agreement)
// ---------------------------------------------------------------------------

/// Population stream.
pub const POP_SEED: u64 = 0x0D7E_1E7E_0000_0001;
/// Miss stream: the population's generator rule, on a stream of its own.
pub const MISS_SEED: u64 = 0x0D7E_1E7E_0000_0002;
/// Hit draws, uniform over the present positions.
pub const HIT_SEED: u64 = 0x0D7E_1E7E_0000_0003;
/// The `shuffled` insertion order.
pub const ORDER_SEED: u64 = 0x0D7E_1E7E_0000_0004;
/// The probe-order permutation.
pub const PROBE_SEED: u64 = 0x0D7E_1E7E_0000_0005;
/// Cap on hits (and on misses) per probe cell: m = min(k, PROBE_CAP).
pub const PROBE_CAP: usize = 131_072;

/// xorshift64 with shifts (13, 7, 17), as `dns_common::XorShift`.
pub struct XorShift(pub u64);

impl XorShift {
    /// Next 64-bit draw.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// `next() % n`.
    pub fn below(&mut self, n: u64) -> u64 {
        assert!(n > 0, "below(0)");
        self.next() % n
    }
}

/// Fisher–Yates permutation of `v` under `seed`.
pub fn shuffle<T>(v: &mut [T], seed: u64) {
    let mut rng = XorShift(seed);
    for i in (1..v.len()).rev() {
        v.swap(i, rng.below(i as u64 + 1) as usize);
    }
}

/// One cell's shape (METHODOLOGY §7.2).
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    /// `sparse`, `clustered` or `prefix`.
    pub dist: &'static str,
    /// Deleted fraction f.
    pub frac: f64,
    /// Run length for `clustered`, 0 otherwise.
    pub run_len: u64,
}

const fn shape(dist: &'static str, frac: f64, run_len: u64) -> Shape {
    Shape {
        dist,
        frac,
        run_len,
    }
}

/// Every shape of a full run, in `dv_bounds.SHAPES` order.
pub const SHAPES: [Shape; 10] = [
    shape("sparse", 0.001, 0),
    shape("sparse", 0.01, 0),
    shape("sparse", 0.1, 0),
    shape("clustered", 0.01, 32),
    shape("clustered", 0.01, 1024),
    shape("clustered", 0.1, 32),
    shape("clustered", 0.1, 1024),
    shape("prefix", 0.01, 0),
    shape("prefix", 0.1, 0),
    shape("prefix", 0.5, 0),
];
/// Shapes of a `--quick` run (`dv_bounds.SHAPES_QUICK`).
pub const SHAPES_QUICK: [Shape; 3] = [
    shape("sparse", 0.01, 0),
    shape("clustered", 0.01, 32),
    shape("prefix", 0.1, 0),
];
/// Rows per data file, full run.
pub const ROWS: [u64; 2] = [1_000_000, 10_000_000];
/// Rows per data file, `--quick`.
pub const ROWS_QUICK: [u64; 1] = [1_000_000];
/// Insertion orders (AGENTS.md §8.12.4).
pub const ORDERS: [&str; 2] = ["sorted", "shuffled"];

/// k = round(rows · f), at least 1 (`dv_bounds.deleted_count`).
pub fn deleted_count(rows: u64, frac: f64) -> u64 {
    assert!(rows > 0 && frac > 0.0 && frac < 1.0);
    ((rows as f64 * frac).round() as u64).max(1)
}

/// A dense membership bitmap over `[0, rows)`, for generation only.
pub struct Present(Vec<u64>);

impl Present {
    /// Empty, sized for `rows` positions.
    pub fn new(rows: u64) -> Self {
        Self(vec![0; rows.div_ceil(64) as usize])
    }
    /// Whether `p` is present.
    pub fn has(&self, p: u64) -> bool {
        self.0[(p / 64) as usize] >> (p % 64) & 1 == 1
    }
    /// Sets `p`; returns whether it was new.
    pub fn set(&mut self, p: u64) -> bool {
        let w = &mut self.0[(p / 64) as usize];
        let bit = 1u64 << (p % 64);
        let new = *w & bit == 0;
        *w |= bit;
        new
    }
}

/// The cell's positions, ascending and distinct (`dv_bounds.gen_positions`),
/// and their membership bitmap.
pub fn positions(s: Shape, rows: u64, k: u64) -> (Vec<u64>, Present) {
    assert!(k > 0 && k <= rows);
    let mut present = Present::new(rows);
    let mut out = Vec::with_capacity(k as usize);
    match s.dist {
        "prefix" => {
            for p in 0..k {
                present.set(p);
                out.push(p);
            }
        }
        "sparse" => {
            assert!(
                k <= rows / 2,
                "sparse rejection sampling needs k <= rows / 2"
            );
            let mut rng = XorShift(POP_SEED);
            while (out.len() as u64) < k {
                let p = rng.below(rows);
                if present.set(p) {
                    out.push(p);
                }
            }
            out.sort_unstable();
        }
        "clustered" => {
            let l = s.run_len;
            assert!(l > 0 && l <= rows);
            let mut rng = XorShift(POP_SEED);
            'fill: while (out.len() as u64) < k {
                let start = rng.below(rows - l + 1);
                for p in start..start + l {
                    if present.set(p) {
                        out.push(p);
                        if out.len() as u64 == k {
                            break 'fill;
                        }
                    }
                }
            }
            out.sort_unstable();
        }
        other => panic!("unknown distribution {other:?}"),
    }
    (out, present)
}

/// `dv_bounds.fingerprint`: count, sum and an xor fold of the positions.
pub fn fingerprint(pos: &[u64]) -> Value {
    let sum: u128 = pos.iter().map(|&p| p as u128).sum();
    let fold = pos
        .iter()
        .fold(0u64, |x, &p| x ^ p.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    json!({"count": pos.len(), "sum": sum as u64, "xor_fold": fold})
}

/// m misses drawn by the population's own generator rule on `MISS_SEED`,
/// rejected on membership (METHODOLOGY §7.4 item 3).
pub fn misses(s: Shape, rows: u64, k: u64, present: &Present, m: usize) -> Vec<u64> {
    let mut out = Vec::with_capacity(m);
    match s.dist {
        "prefix" => {
            assert!(k + m as u64 <= rows, "prefix misses run past the file");
            out.extend(k..k + m as u64);
        }
        "sparse" => {
            let mut rng = XorShift(MISS_SEED);
            while out.len() < m {
                let p = rng.below(rows);
                if !present.has(p) {
                    out.push(p);
                }
            }
        }
        "clustered" => {
            let l = s.run_len;
            let mut rng = XorShift(MISS_SEED);
            'fill: loop {
                let start = rng.below(rows - l + 1);
                for p in start..start + l {
                    if !present.has(p) {
                        out.push(p);
                        if out.len() == m {
                            break 'fill;
                        }
                    }
                }
            }
        }
        other => panic!("unknown distribution {other:?}"),
    }
    out
}

/// The cell's probes: m uniform hits (with replacement) and m misses,
/// permuted together; exactly half hit.
pub fn probes(s: Shape, rows: u64, pos: &[u64], present: &Present) -> Vec<u64> {
    let k = pos.len() as u64;
    let m = (k as usize).min(PROBE_CAP);
    let mut rng = XorShift(HIT_SEED);
    let mut out: Vec<u64> = (0..m).map(|_| pos[rng.below(k) as usize]).collect();
    out.extend(misses(s, rows, k, present, m));
    shuffle(&mut out, PROBE_SEED);
    out
}

/// The build order of `order` over the ascending positions.
pub fn build_order(pos: &[u64], order: &str) -> Vec<u64> {
    let mut v = pos.to_vec();
    match order {
        "sorted" => {}
        "shuffled" => shuffle(&mut v, ORDER_SEED),
        other => panic!("unknown order {other:?}"),
    }
    v
}

// ---------------------------------------------------------------------------
// Arms
// ---------------------------------------------------------------------------

/// One arm: a set of row positions built one insert at a time.
pub trait DvSet: Sized {
    /// Arm name in every artifact row.
    const NAME: &'static str;
    /// Whether the arm stores 32-bit positions.
    const NARROW: bool;
    /// Inserts `order` into an empty set (and runs `run_optimize` where the arm does).
    fn build(order: &[u64]) -> Self;
    /// Membership.
    fn has(&self, p: u64) -> bool;
    /// Wrapping sum of every position in ascending order, through the arm's
    /// whole-set read; also returns the count read.
    fn fold(&self) -> (u64, u64);
    /// Number of positions.
    fn count(&self) -> u64;
    /// Portable serialized size, for the Roaring arms.
    fn portable_bytes(&self) -> Option<usize> {
        None
    }
    /// `mem_used()`, for the Expanse arms.
    fn mem_used(&self) -> Option<usize> {
        None
    }
}

fn narrow(p: u64) -> u32 {
    u32::try_from(p).expect("a 32-bit arm holds positions below 2^32")
}

/// `ExpanseSet`.
pub struct ExpSet(pub ExpanseSet);
impl DvSet for ExpSet {
    const NAME: &'static str = "expanse_set";
    const NARROW: bool = false;
    fn build(order: &[u64]) -> Self {
        let mut s = ExpanseSet::new();
        for &p in order {
            s.insert(p);
        }
        Self(s)
    }
    #[inline(always)]
    fn has(&self, p: u64) -> bool {
        self.0.contains(p)
    }
    fn fold(&self) -> (u64, u64) {
        self.0
            .iter()
            .fold((0, 0), |(s, n), p| (s.wrapping_add(p), n + 1))
    }
    fn count(&self) -> u64 {
        self.0.len()
    }
    fn mem_used(&self) -> Option<usize> {
        Some(self.0.mem_used())
    }
}

/// `ExpanseSet32`.
pub struct ExpSet32(pub ExpanseSet32);
impl DvSet for ExpSet32 {
    const NAME: &'static str = "expanse_set32";
    const NARROW: bool = true;
    fn build(order: &[u64]) -> Self {
        let mut s = ExpanseSet32::new();
        for &p in order {
            s.insert(narrow(p));
        }
        Self(s)
    }
    #[inline(always)]
    fn has(&self, p: u64) -> bool {
        self.0.contains(p as u32)
    }
    fn fold(&self) -> (u64, u64) {
        self.0
            .iter()
            .fold((0, 0), |(s, n), p| (s.wrapping_add(p as u64), n + 1))
    }
    fn count(&self) -> u64 {
        self.0.len() as u64
    }
    fn mem_used(&self) -> Option<usize> {
        Some(self.0.mem_used())
    }
}

/// `roaring::RoaringTreemap`.
pub struct RsTreemap(pub RoaringTreemap);
impl DvSet for RsTreemap {
    const NAME: &'static str = "roaring_rs_treemap";
    const NARROW: bool = false;
    fn build(order: &[u64]) -> Self {
        let mut s = RoaringTreemap::new();
        for &p in order {
            s.insert(p);
        }
        Self(s)
    }
    #[inline(always)]
    fn has(&self, p: u64) -> bool {
        self.0.contains(p)
    }
    fn fold(&self) -> (u64, u64) {
        self.0
            .iter()
            .fold((0, 0), |(s, n), p| (s.wrapping_add(p), n + 1))
    }
    fn count(&self) -> u64 {
        self.0.len()
    }
    fn portable_bytes(&self) -> Option<usize> {
        Some(self.0.serialized_size())
    }
}

/// `roaring::RoaringBitmap`.
pub struct Rs32(pub RoaringBitmap);
impl DvSet for Rs32 {
    const NAME: &'static str = "roaring_rs";
    const NARROW: bool = true;
    fn build(order: &[u64]) -> Self {
        let mut s = RoaringBitmap::new();
        for &p in order {
            s.insert(narrow(p));
        }
        Self(s)
    }
    #[inline(always)]
    fn has(&self, p: u64) -> bool {
        self.0.contains(p as u32)
    }
    fn fold(&self) -> (u64, u64) {
        self.0
            .iter()
            .fold((0, 0), |(s, n), p| (s.wrapping_add(p as u64), n + 1))
    }
    fn count(&self) -> u64 {
        self.0.len()
    }
    fn portable_bytes(&self) -> Option<usize> {
        Some(self.0.serialized_size())
    }
}

/// Values a CRoaring batch read returns per call (METHODOLOGY §7.4 item 4).
pub const BATCH: usize = 256;

/// `croaring::Bitmap64`, with `run_optimize()` after the inserts when `RUN`.
pub struct C64<const RUN: bool>(pub Bitmap64);
impl<const RUN: bool> DvSet for C64<RUN> {
    const NAME: &'static str = if RUN { "croaring64_run" } else { "croaring64" };
    const NARROW: bool = false;
    fn build(order: &[u64]) -> Self {
        let mut s = Bitmap64::new();
        for &p in order {
            s.add(p);
        }
        if RUN {
            s.run_optimize();
        }
        Self(s)
    }
    #[inline(always)]
    fn has(&self, p: u64) -> bool {
        self.0.contains(p)
    }
    fn fold(&self) -> (u64, u64) {
        let mut buf = [0u64; BATCH];
        let mut it = self.0.iter();
        let (mut s, mut n) = (0u64, 0u64);
        loop {
            let got = it.next_many(&mut buf);
            if got == 0 {
                return (s, n);
            }
            for &p in &buf[..got] {
                s = s.wrapping_add(p);
            }
            n += got as u64;
        }
    }
    fn count(&self) -> u64 {
        self.0.cardinality()
    }
    fn portable_bytes(&self) -> Option<usize> {
        Some(self.0.get_serialized_size_in_bytes::<Portable>())
    }
}

/// `croaring::Bitmap`, with `run_optimize()` after the inserts when `RUN`.
pub struct C32<const RUN: bool>(pub Bitmap);
impl<const RUN: bool> DvSet for C32<RUN> {
    const NAME: &'static str = if RUN { "croaring32_run" } else { "croaring32" };
    const NARROW: bool = true;
    fn build(order: &[u64]) -> Self {
        let mut s = Bitmap::new();
        for &p in order {
            s.add(narrow(p));
        }
        if RUN {
            s.run_optimize();
        }
        Self(s)
    }
    #[inline(always)]
    fn has(&self, p: u64) -> bool {
        self.0.contains(p as u32)
    }
    fn fold(&self) -> (u64, u64) {
        let mut buf = [0u32; BATCH];
        let mut it = self.0.iter();
        let (mut s, mut n) = (0u64, 0u64);
        loop {
            let got = it.next_many(&mut buf);
            if got == 0 {
                return (s, n);
            }
            for &p in &buf[..got] {
                s = s.wrapping_add(p as u64);
            }
            n += got as u64;
        }
    }
    fn count(&self) -> u64 {
        self.0.cardinality()
    }
    fn portable_bytes(&self) -> Option<usize> {
        Some(self.0.get_serialized_size_in_bytes::<Portable>())
    }
}

/// The eight arm names, in the order every artifact lists them.
pub const ARMS: [&str; 8] = [
    ExpSet::NAME,
    ExpSet32::NAME,
    RsTreemap::NAME,
    Rs32::NAME,
    C64::<false>::NAME,
    C64::<true>::NAME,
    C32::<false>::NAME,
    C32::<true>::NAME,
];

/// The twins named in every payload.
pub const TWINS: [&str; 2] = [
    "roaring-rs 0.10.12 (RoaringBitmap, RoaringTreemap)",
    "CRoaring 5.5.5 via croaring 2.9.0 / croaring-sys 5.5.5 (Bitmap, Bitmap64)",
];

// ---------------------------------------------------------------------------
// CRoaring's counting memory hook
// ---------------------------------------------------------------------------

static C_LIVE_BYTES: AtomicUsize = AtomicUsize::new(0);
static C_LIVE_ALLOCS: AtomicUsize = AtomicUsize::new(0);

/// Bytes in front of every hooked block: the requested size and alignment.
const HDR: usize = 16;

/// Allocates `size` usable bytes at `align` (a power of two, at least 16)
/// from the system allocator, with the size and alignment written in the 16
/// bytes before the returned pointer. Counts `size` only.
fn hooked_alloc(size: usize, align: usize, zeroed: bool) -> *mut c_void {
    let align = align.max(HDR);
    let Some(total) = size.checked_add(align) else {
        return std::ptr::null_mut();
    };
    let Ok(layout) = Layout::from_size_align(total, align) else {
        return std::ptr::null_mut();
    };
    // SAFETY: `layout` has a non-zero size (`align` >= 16) and a valid
    // power-of-two alignment.
    let base = unsafe {
        if zeroed {
            System.alloc_zeroed(layout)
        } else {
            System.alloc(layout)
        }
    };
    if base.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: `base + align` is inside the block, which has `align` bytes in
    // front of the user region; the header occupies the last 16 of them and
    // is 8-aligned because `align` >= 16.
    unsafe {
        let user = base.add(align);
        let hdr = user.sub(HDR).cast::<usize>();
        hdr.write(size);
        hdr.add(1).write(align);
        C_LIVE_BYTES.fetch_add(size, Ordering::Relaxed);
        C_LIVE_ALLOCS.fetch_add(1, Ordering::Relaxed);
        user.cast()
    }
}

/// Frees a block from [`hooked_alloc`].
///
/// # Safety
/// `p` is null or was returned by `hooked_alloc` and not yet freed.
unsafe fn hooked_free(p: *mut c_void) {
    if p.is_null() {
        return;
    }
    // SAFETY: per the contract, the 16 bytes before `p` hold the size and
    // alignment `hooked_alloc` wrote, and the block starts `align` bytes
    // before `p` with the layout recomputed here.
    unsafe {
        let user = p.cast::<u8>();
        let hdr = user.sub(HDR).cast::<usize>();
        let (size, align) = (hdr.read(), hdr.add(1).read());
        C_LIVE_BYTES.fetch_sub(size, Ordering::Relaxed);
        C_LIVE_ALLOCS.fetch_sub(1, Ordering::Relaxed);
        System.dealloc(
            user.sub(align),
            Layout::from_size_align_unchecked(size + align, align),
        );
    }
}

extern "C" fn h_malloc(size: usize) -> *mut c_void {
    hooked_alloc(size, HDR, false)
}

extern "C" fn h_calloc(n: usize, each: usize) -> *mut c_void {
    match n.checked_mul(each) {
        Some(size) => hooked_alloc(size, HDR, true),
        None => std::ptr::null_mut(),
    }
}

extern "C" fn h_realloc(p: *mut c_void, size: usize) -> *mut c_void {
    if p.is_null() {
        return h_malloc(size);
    }
    // SAFETY: CRoaring passes a pointer it received from this hook.
    let old = unsafe { p.cast::<u8>().sub(HDR).cast::<usize>().read() };
    let new = h_malloc(size);
    if !new.is_null() {
        // SAFETY: both regions are live, distinct and at least
        // min(old, size) bytes long.
        unsafe {
            std::ptr::copy_nonoverlapping(p.cast::<u8>(), new.cast::<u8>(), old.min(size));
            hooked_free(p);
        }
    }
    new
}

extern "C" fn h_free(p: *mut c_void) {
    // SAFETY: CRoaring frees only pointers this hook handed out.
    unsafe { hooked_free(p) }
}

extern "C" fn h_aligned_malloc(align: usize, size: usize) -> *mut c_void {
    if !align.is_power_of_two() {
        return std::ptr::null_mut();
    }
    hooked_alloc(size, align, false)
}

/// Routes every CRoaring allocation through the counting hook. Call once,
/// before the first CRoaring structure exists.
pub fn install_counting_hook() {
    let hook = croaring_sys::roaring_memory_t {
        malloc: Some(h_malloc),
        realloc: Some(h_realloc),
        calloc: Some(h_calloc),
        free: Some(h_free),
        aligned_malloc: Some(h_aligned_malloc),
        aligned_free: Some(h_free),
    };
    // SAFETY: the hook functions are valid for the whole process, and no
    // CRoaring allocation exists yet, so none is freed by a hook that did
    // not allocate it.
    unsafe { croaring_sys::roaring_init_memory_hook(hook) };
}

/// Requested bytes CRoaring holds live through the counting hook.
pub fn croaring_live_bytes() -> usize {
    C_LIVE_BYTES.load(Ordering::SeqCst)
}

/// Live CRoaring allocations through the counting hook.
pub fn croaring_live_allocs() -> usize {
    C_LIVE_ALLOCS.load(Ordering::SeqCst)
}

// ---------------------------------------------------------------------------
// Timing (the `dns_common::time_round` protocol)
// ---------------------------------------------------------------------------

/// Minimum timed window per arm.
pub const MIN_WINDOW: Duration = Duration::from_millis(20);

/// One arm of a timed cell: a name and a pass taking a repetition count.
pub struct Arm<'a> {
    /// Arm name.
    pub name: &'static str,
    /// Runs `reps` repetitions and returns the timed total.
    pub pass: Box<dyn FnMut(usize) -> Duration + 'a>,
}

/// Times every arm once in the order rotated by `round`: a discarded warm-up
/// pass calibrates the repetitions to [`MIN_WINDOW`], then one timed pass.
pub fn time_round(mut arms: Vec<Arm<'_>>, ops: usize, round: usize) -> Vec<Value> {
    let m = arms.len();
    let mut rows: Vec<(usize, Value)> = Vec::with_capacity(m);
    for i in 0..m {
        let a = (round + i) % m;
        let warm = (arms[a].pass)(1);
        let reps =
            ((MIN_WINDOW.as_nanos() as f64 / warm.as_nanos().max(1) as f64).ceil() as usize).max(1);
        let t = (arms[a].pass)(reps);
        let ns = t.as_nanos() as f64 / (reps * ops) as f64;
        assert!(ns > 0.0, "{}: zero-length timed window", arms[a].name);
        rows.push((
            a,
            json!({"round": round, "arm": arms[a].name, "ns_per_op": ns,
                   "reps": reps, "position": i}),
        ));
    }
    rows.sort_by_key(|(a, _)| *a);
    rows.into_iter().map(|(_, r)| r).collect()
}

/// A build pass: `reps` fresh builds of `order`, each kept in a vector
/// reserved before the window and dropped after it (AGENTS.md §8.6).
pub fn pass_build<S: DvSet>(order: &[u64], reps: usize) -> Duration {
    let mut keep: Vec<S> = Vec::with_capacity(reps);
    let start = Instant::now();
    for _ in 0..reps {
        keep.push(S::build(black_box(order)));
    }
    let t = start.elapsed();
    black_box(&keep);
    drop(keep);
    t
}

/// A probe pass: `reps` passes over `probes`, each answer into the sink.
#[inline(never)]
pub fn pass_probe<S: DvSet>(set: &S, probes: &[u64], reps: usize) -> Duration {
    let start = Instant::now();
    for _ in 0..reps {
        for &p in probes {
            black_box(set.has(black_box(p)));
        }
    }
    start.elapsed()
}

/// An iteration pass: `reps` whole-set ascending reads.
#[inline(never)]
pub fn pass_iter<S: DvSet>(set: &S, reps: usize) -> Duration {
    let start = Instant::now();
    for _ in 0..reps {
        black_box(set.fold());
    }
    start.elapsed()
}

// ---------------------------------------------------------------------------
// CLI and output
// ---------------------------------------------------------------------------

/// Harness options.
pub struct Cli {
    /// Rows per data file to run.
    pub rows: Vec<u64>,
    /// Shapes to run.
    pub shapes: Vec<Shape>,
    /// Round index; rotates the arm order.
    pub round: usize,
    /// Smoke mode.
    pub quick: bool,
    /// Print the JSON payload on stdout.
    pub json: bool,
}

/// Parses `--quick`, `--json` and `--round K`.
pub fn cli() -> Cli {
    let args: Vec<String> = std::env::args().collect();
    let quick = args.iter().any(|a| a == "--quick");
    let round = args
        .iter()
        .position(|a| a == "--round")
        .map(|i| {
            args.get(i + 1)
                .and_then(|v| v.parse().ok())
                .expect("--round takes a non-negative integer")
        })
        .unwrap_or(0);
    Cli {
        rows: if quick {
            ROWS_QUICK.to_vec()
        } else {
            ROWS.to_vec()
        },
        shapes: if quick {
            SHAPES_QUICK.to_vec()
        } else {
            SHAPES.to_vec()
        },
        round,
        quick,
        json: args.iter().any(|a| a == "--json"),
    }
}

/// The fields that identify a cell.
pub fn cell_key(s: Shape, rows: u64, k: u64) -> Value {
    json!({"distribution": s.dist, "rows": rows, "delete_fraction": s.frac,
           "run_len": s.run_len, "deleted": k})
}

/// Prints the payload: JSON with `--json`, otherwise one line per row.
pub fn emit(workload_id: &str, cli: &Cli, cell_list: &str, cells: Vec<Value>) {
    let out = json!({
        "benchmark": workload_id,
        "workload_id": workload_id,
        "twins": TWINS,
        "arms": ARMS,
        "quick": cli.quick,
        "round": cli.round,
        "min_window_ns": MIN_WINDOW.as_nanos() as u64,
        cell_list: cells,
    });
    if cli.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&out).expect("serialisable payload")
        );
        return;
    }
    println!(
        "=== {workload_id} (quick={}, round={}) ===",
        cli.quick, cli.round
    );
    for c in out[cell_list].as_array().expect("cell list") {
        let head = c
            .as_object()
            .expect("cell object")
            .iter()
            .filter(|(k, _)| *k != "rounds_raw")
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(" ");
        println!("  {head}");
        for r in c["rounds_raw"].as_array().into_iter().flatten() {
            println!("      {r}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tuples `scripts/dv_bounds.py --self-test` pins for the quick cells.
    #[test]
    fn quick_cell_fingerprints_match_dv_bounds() {
        let want = [
            (10_000u64, 5_053_165_711u64, 0xC39A_81F6_84DB_8F93u64),
            (10_000, 4_692_581_550, 0x9EE5_D8B6_3A33_ED92),
            (100_000, 100_000 * 99_999 / 2, 0xD140_4480_332B_FAC0),
        ];
        for (s, (count, sum, fold)) in SHAPES_QUICK.iter().zip(want) {
            let (pos, _) = positions(*s, 1_000_000, deleted_count(1_000_000, s.frac));
            let fp = fingerprint(&pos);
            assert_eq!(fp["count"], count, "{s:?}");
            assert_eq!(fp["sum"], sum, "{s:?}");
            assert_eq!(fp["xor_fold"], fold, "{s:?}");
        }
    }

    #[test]
    fn xorshift_first_draw() {
        assert_eq!(XorShift(1).next(), 0x4082_2041);
    }

    #[test]
    fn probes_are_half_hits_and_misses_are_absent() {
        for s in SHAPES_QUICK {
            let rows = 1_000_000;
            let k = deleted_count(rows, s.frac);
            let (pos, present) = positions(s, rows, k);
            let pr = probes(s, rows, &pos, &present);
            let hits = pr.iter().filter(|&&p| present.has(p)).count();
            assert_eq!(hits * 2, pr.len(), "{s:?}");
        }
    }

    #[test]
    fn every_arm_agrees_on_a_small_cell() {
        let s = SHAPES_QUICK[1];
        let (pos, _) = positions(s, 1_000_000, 10_000);
        let order = build_order(&pos, "shuffled");
        let want = (pos.iter().fold(0u64, |a, &p| a.wrapping_add(p)), 10_000u64);
        assert_eq!(ExpSet::build(&order).fold(), want);
        assert_eq!(ExpSet32::build(&order).fold(), want);
        assert_eq!(RsTreemap::build(&order).fold(), want);
        assert_eq!(Rs32::build(&order).fold(), want);
        assert_eq!(C64::<false>::build(&order).fold(), want);
        assert_eq!(C64::<true>::build(&order).fold(), want);
        assert_eq!(C32::<false>::build(&order).fold(), want);
        assert_eq!(C32::<true>::build(&order).fold(), want);
    }
}
