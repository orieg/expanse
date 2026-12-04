//! Phase 2: hardware-accelerated bit and byte-vector primitives.
//!
//! Two families live here:
//!
//! - **Byte-vector search** ([`find_byte_16`], [`find_byte_8`]): the digit
//!   lookup inside linear branches and 1-byte leaves. On x86-64 this uses
//!   the SSE2 splat/compare/movemask idiom (SSE2 is baseline, no runtime
//!   detection needed); on AArch64 the NEON equivalent (baseline likewise);
//!   elsewhere a portable implementation. The portable versions are always
//!   compiled and exported from [`portable`] so parity tests can assert
//!   bit-exact agreement with the accelerated paths.
//! - **[`Bitmap256`]**: the 256-bit membership set used by bitmap branches
//!   and bitmap leaves, with popcount-based rank (bit → packed-array slot)
//!   and select (rank → bit, the `ByCount` primitive), plus ordered
//!   neighbor scans for `First`/`Next`/`Last`/`Prev`.
//!
//! **x86-64 caveat**: `popcnt` is not in the base x86-64 target
//! (`fxsr,sse,sse2`), so without `-C target-cpu=x86-64-v2` or
//! `-C target-feature=+popcnt` the calls below lower to a SWAR sequence,
//! not one instruction. On AArch64 `count_ones` lowers to the NEON
//! `CNT`+`ADDV` path (per-byte popcount plus horizontal add), not a scalar
//! instruction — base A64 has no scalar popcount (scalar `CNT` needs
//! FEAT_CSSC, Armv8.9+; see docs/HARDWARE.md §2.2). No target-cpu is set in
//! this workspace today.
//!
//! Scalar popcount/tzcnt/lzcnt need no wrappers: `u64::count_ones`,
//! `trailing_zeros`, and `leading_zeros` already lower to the hardware
//! instructions on every target this crate supports.

/// Portable reference implementations, always compiled.
///
/// These are the semantics; the accelerated paths in this module must agree
/// bit-for-bit (enforced by parity tests, see `docs/TESTING.md`).
pub mod portable {
    /// Finds the first index `i < len` with `hay[i] == needle`.
    #[must_use]
    pub const fn find_byte_16(hay: &[u8; 16], len: usize, needle: u8) -> Option<usize> {
        let len = if len < 16 { len } else { 16 };
        let mut i = 0;
        while i < len {
            if hay[i] == needle {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    /// Finds the first index `i < len` with `hay[i] == needle`.
    #[must_use]
    pub const fn find_byte_8(hay: &[u8; 8], len: usize, needle: u8) -> Option<usize> {
        let len = if len < 8 { len } else { 8 };
        let mut i = 0;
        while i < len {
            if hay[i] == needle {
                return Some(i);
            }
            i += 1;
        }
        None
    }
}

/// Finds the first index `i < len` with `hay[i] == needle` in a 16-byte
/// buffer (linear-branch digit arrays; `len` is clamped to 16).
#[inline]
#[must_use]
pub fn find_byte_16(hay: &[u8; 16], len: usize, needle: u8) -> Option<usize> {
    // Under Miri the portable path runs instead of the intrinsics (Miri's
    // core::arch coverage is incomplete); the parity tests prove the two
    // agree bit-for-bit, so this loses no checking power.
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    {
        find_byte_16_sse2(hay, len, needle)
    }
    #[cfg(all(target_arch = "aarch64", not(miri)))]
    {
        find_byte_16_neon(hay, len, needle)
    }
    #[cfg(any(miri, not(any(target_arch = "x86_64", target_arch = "aarch64"))))]
    {
        portable::find_byte_16(hay, len, needle)
    }
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[inline]
fn find_byte_16_sse2(hay: &[u8; 16], len: usize, needle: u8) -> Option<usize> {
    use core::arch::x86_64::{_mm_cmpeq_epi8, _mm_loadu_si128, _mm_movemask_epi8, _mm_set1_epi8};
    let len = len.min(16);
    // SAFETY: SSE2 is guaranteed present by the x86-64 psABI / Rust target
    // spec (base `x86_64-*` enables `+fxsr,+sse,+sse2`; the SysV/MS calling
    // conventions require SSE2), not by the CPU manuals — those present SSE2
    // as CPUID-detectable. See docs/HARDWARE.md §1.1. The unaligned load
    // reads exactly 16 bytes from a `&[u8; 16]`.
    let eq = unsafe {
        let t = _mm_set1_epi8(needle as i8);
        let h = _mm_loadu_si128(hay.as_ptr().cast());
        _mm_movemask_epi8(_mm_cmpeq_epi8(t, h)) as u32
    };
    let mask = eq & ((1u32 << len) - 1);
    if mask == 0 {
        None
    } else {
        Some(mask.trailing_zeros() as usize)
    }
}

#[cfg(all(target_arch = "aarch64", not(miri)))]
#[inline]
fn find_byte_16_neon(hay: &[u8; 16], len: usize, needle: u8) -> Option<usize> {
    use core::arch::aarch64::{
        vceqq_u8, vdupq_n_u8, vget_lane_u64, vld1q_u8, vreinterpret_u64_u8, vreinterpretq_u16_u8,
        vshrn_n_u16,
    };
    let len = len.min(16);
    // SAFETY: the unconditional NEON path is sound because Rust's `aarch64-*`
    // targets baseline `+neon,+fp-armv8` and Advanced SIMD is universally
    // present on OS-hosting AArch64 parts — FEAT_AdvSIMD is architecturally
    // OPTIONAL from Armv8.0 (Arm ARM §A2.2), not mandatory. See
    // docs/HARDWARE.md §2.1. The load reads exactly 16 bytes from a `&[u8; 16]`.
    let mask = unsafe {
        let t = vdupq_n_u8(needle);
        let h = vld1q_u8(hay.as_ptr());
        // Narrow the 128-bit compare result to a 64-bit mask, 4 bits per
        // byte lane (the standard AArch64 movemask substitute).
        let narrowed = vshrn_n_u16::<4>(vreinterpretq_u16_u8(vceqq_u8(t, h)));
        vget_lane_u64::<0>(vreinterpret_u64_u8(narrowed))
    };
    let mask = if len == 16 {
        mask
    } else {
        mask & ((1u64 << (len * 4)) - 1)
    };
    if mask == 0 {
        None
    } else {
        Some((mask.trailing_zeros() / 4) as usize)
    }
}

/// Finds the first index `i < len` with `hay[i] == needle` in an 8-byte
/// buffer (compact branch headers; `len` is clamped to 8).
#[inline]
#[must_use]
pub fn find_byte_8(hay: &[u8; 8], len: usize, needle: u8) -> Option<usize> {
    let len = len.min(8);
    if len <= 3 {
        if len >= 1 && hay[0] == needle {
            return Some(0);
        }
        if len >= 2 && hay[1] == needle {
            return Some(1);
        }
        if len >= 3 && hay[2] == needle {
            return Some(2);
        }
        return None;
    }
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    {
        use core::arch::x86_64::{
            _mm_cmpeq_epi8, _mm_loadl_epi64, _mm_movemask_epi8, _mm_set1_epi8,
        };
        // SAFETY: SSE2 is guaranteed by the x86-64 psABI / Rust target, not
        // the CPU manual (docs/HARDWARE.md §1.1); reads 8 bytes from hay.
        let eq = unsafe {
            let t = _mm_set1_epi8(needle as i8);
            let h = _mm_loadl_epi64(hay.as_ptr().cast());
            _mm_movemask_epi8(_mm_cmpeq_epi8(t, h)) as u32
        };
        let mask = eq & ((1u32 << len) - 1);
        if mask == 0 {
            None
        } else {
            Some(mask.trailing_zeros() as usize)
        }
    }
    #[cfg(all(target_arch = "aarch64", not(miri)))]
    {
        use core::arch::aarch64::{
            vceq_u8, vdup_n_u8, vget_lane_u64, vld1_u8, vreinterpret_u64_u8,
        };
        // SAFETY: NEON guaranteed by Rust's aarch64 `+neon` baseline —
        // FEAT_AdvSIMD is architecturally optional but universally present
        // (docs/HARDWARE.md §2.1); reads 8 bytes from hay.
        let mask = unsafe {
            let t = vdup_n_u8(needle);
            let h = vld1_u8(hay.as_ptr());
            let eq = vceq_u8(t, h);
            vget_lane_u64::<0>(vreinterpret_u64_u8(eq))
        };
        let active_mask = if len < 8 {
            mask & ((1u64 << (len * 8)) - 1)
        } else {
            mask
        };
        if active_mask == 0 {
            None
        } else {
            Some((active_mask.trailing_zeros() / 8) as usize)
        }
    }
    #[cfg(any(miri, not(any(target_arch = "x86_64", target_arch = "aarch64"))))]
    {
        for i in 0..len {
            if hay[i] == needle {
                return Some(i);
            }
        }
        None
    }
}

/// Finds the first index `i < len` where `hay[i] == needle` in a 16-byte buffer.
///
/// # Safety
///
/// `hay` must point to at least 16 readable bytes.
#[inline]
pub(crate) unsafe fn search_16_u8(hay: *const u8, len: usize, needle: u8) -> Option<usize> {
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    {
        use core::arch::x86_64::{
            _mm_cmpeq_epi8, _mm_loadu_si128, _mm_movemask_epi8, _mm_set1_epi8,
        };
        // SAFETY: caller guarantees 16 readable bytes.
        unsafe {
            let t = _mm_set1_epi8(needle as i8);
            let h = _mm_loadu_si128(hay.cast());
            let mask = _mm_movemask_epi8(_mm_cmpeq_epi8(t, h)) as u32 & ((1u32 << len.min(16)) - 1);
            if mask == 0 {
                None
            } else {
                Some(mask.trailing_zeros() as usize)
            }
        }
    }
    #[cfg(all(target_arch = "aarch64", not(miri)))]
    {
        // SAFETY: caller guarantees 16 readable bytes.
        unsafe { find_byte_16_neon(&*(hay as *const [u8; 16]), len, needle) }
    }
    #[cfg(any(miri, not(any(target_arch = "x86_64", target_arch = "aarch64"))))]
    {
        for i in 0..len.min(16) {
            // SAFETY: i < 16 is within the 16 readable bytes.
            if unsafe { *hay.add(i) } == needle {
                return Some(i);
            }
        }
        None
    }
}

/// Finds the first index `i < len` where `hay[i] == needle` in an 8-byte buffer.
///
/// # Safety
///
/// `hay` must point to at least 8 readable bytes.
#[inline]
pub(crate) unsafe fn search_8_u8(hay: *const u8, len: usize, needle: u8) -> Option<usize> {
    // SAFETY: caller guarantees 8 readable bytes.
    unsafe { find_byte_8(&*(hay as *const [u8; 8]), len, needle) }
}

/// Finds the lower bound index `i <= len` where `hay[i] >= needle` in an 8-byte sorted buffer.
///
/// # Safety
///
/// `hay` must point to at least 8 readable bytes with sorted contents.
#[inline]
pub(crate) unsafe fn lower_bound_8_u8(hay: *const u8, len: usize, needle: u8) -> usize {
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    {
        use core::arch::x86_64::{
            _mm_cmplt_epi8, _mm_cvtsi64_si128, _mm_movemask_epi8, _mm_set1_epi8, _mm_xor_si128,
        };
        // SAFETY: caller guarantees 8 readable bytes.
        unsafe {
            let bias = _mm_set1_epi8(0x80u8 as i8);
            let raw_64 = (hay as *const i64).read_unaligned();
            let v = _mm_cvtsi64_si128(raw_64);
            let v_signed = _mm_xor_si128(v, bias);
            let n_signed = _mm_set1_epi8((needle ^ 0x80) as i8);
            let lt = _mm_cmplt_epi8(v_signed, n_signed);
            let mask = _mm_movemask_epi8(lt) as u32 & ((1u32 << len.min(8)) - 1);
            mask.count_ones() as usize
        }
    }
    #[cfg(any(miri, not(target_arch = "x86_64")))]
    {
        for i in 0..len.min(8) {
            // SAFETY: i < 8 is within the 8 readable bytes.
            if unsafe { *hay.add(i) } >= needle {
                return i;
            }
        }
        len.min(8)
    }
}

/// Finds the lower bound index `i <= len` where `hay[i] >= needle` in a 16-byte sorted buffer.
///
/// # Safety
///
/// `hay` must point to at least 16 readable bytes with sorted contents.
#[inline]
pub(crate) unsafe fn lower_bound_16_u8(hay: *const u8, len: usize, needle: u8) -> usize {
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    {
        use core::arch::x86_64::{
            _mm_cmplt_epi8, _mm_loadu_si128, _mm_movemask_epi8, _mm_set1_epi8, _mm_xor_si128,
        };
        // SAFETY: caller guarantees 16 readable bytes.
        unsafe {
            let bias = _mm_set1_epi8(0x80u8 as i8);
            let v = _mm_loadu_si128(hay.cast());
            let v_signed = _mm_xor_si128(v, bias);
            let n_signed = _mm_set1_epi8((needle ^ 0x80) as i8);
            let lt = _mm_cmplt_epi8(v_signed, n_signed);
            let mask = _mm_movemask_epi8(lt) as u32 & ((1u32 << len.min(16)) - 1);
            mask.count_ones() as usize
        }
    }
    #[cfg(any(miri, not(target_arch = "x86_64")))]
    {
        for i in 0..len.min(16) {
            // SAFETY: i < 16 is within the 16 readable bytes.
            if unsafe { *hay.add(i) } >= needle {
                return i;
            }
        }
        len.min(16)
    }
}

/// Finds the first index `i < len` where `hay[i] == needle` in an 8-element `u16` buffer.
///
/// # Safety
///
/// `hay` must point to at least 16 readable bytes (8 x u16).
#[inline]
pub(crate) unsafe fn search_8_u16(hay: *const u8, len: usize, needle: u16) -> Option<usize> {
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    {
        use core::arch::x86_64::{
            _mm_cmpeq_epi16, _mm_loadu_si128, _mm_movemask_epi8, _mm_set1_epi16,
        };
        // SAFETY: caller guarantees 16 readable bytes.
        unsafe {
            let t = _mm_set1_epi16(needle as i16);
            let h = _mm_loadu_si128(hay.cast());
            let mask =
                _mm_movemask_epi8(_mm_cmpeq_epi16(t, h)) as u32 & ((1u32 << (len.min(8) * 2)) - 1);
            if mask == 0 {
                None
            } else {
                Some((mask.trailing_zeros() / 2) as usize)
            }
        }
    }
    #[cfg(any(miri, not(target_arch = "x86_64")))]
    {
        for i in 0..len.min(8) {
            // SAFETY: i < 8 is within the 16 readable bytes.
            let val = unsafe { (hay.add(i * 2) as *const u16).read_unaligned() };
            if val == needle {
                return Some(i);
            }
        }
        None
    }
}

/// Finds the lower bound index `i <= len` where `hay[i] >= needle` in an 8-element `u16` buffer.
///
/// # Safety
///
/// `hay` must point to at least 16 readable bytes (8 x u16) with sorted contents.
#[inline]
pub(crate) unsafe fn lower_bound_8_u16(hay: *const u8, len: usize, needle: u16) -> usize {
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    {
        use core::arch::x86_64::{
            _mm_cmplt_epi16, _mm_loadu_si128, _mm_movemask_epi8, _mm_set1_epi16, _mm_xor_si128,
        };
        // SAFETY: caller guarantees 16 readable bytes.
        unsafe {
            let bias = _mm_set1_epi16(0x8000u16 as i16);
            let v = _mm_loadu_si128(hay.cast());
            let v_signed = _mm_xor_si128(v, bias);
            let n_signed = _mm_set1_epi16((needle ^ 0x8000) as i16);
            let lt = _mm_cmplt_epi16(v_signed, n_signed);
            let mask = _mm_movemask_epi8(lt) as u32 & ((1u32 << (len.min(8) * 2)) - 1);
            (mask.count_ones() / 2) as usize
        }
    }
    #[cfg(any(miri, not(target_arch = "x86_64")))]
    {
        for i in 0..len.min(8) {
            // SAFETY: i < 8 is within the 16 readable bytes.
            let val = unsafe { (hay.add(i * 2) as *const u16).read_unaligned() };
            if val >= needle {
                return i;
            }
        }
        len.min(8)
    }
}

/// Finds the first index `i < len` where `hay[i] == needle` in a 4-element `u32` buffer.
///
/// # Safety
///
/// `hay` must point to at least 16 readable bytes (4 x u32).
#[inline]
pub(crate) unsafe fn search_4_u32(hay: *const u8, len: usize, needle: u32) -> Option<usize> {
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    {
        use core::arch::x86_64::{
            _mm_cmpeq_epi32, _mm_loadu_si128, _mm_movemask_epi8, _mm_set1_epi32,
        };
        // SAFETY: caller guarantees 16 readable bytes.
        unsafe {
            let t = _mm_set1_epi32(needle as i32);
            let h = _mm_loadu_si128(hay.cast());
            let mask =
                _mm_movemask_epi8(_mm_cmpeq_epi32(t, h)) as u32 & ((1u32 << (len.min(4) * 4)) - 1);
            if mask == 0 {
                None
            } else {
                Some((mask.trailing_zeros() / 4) as usize)
            }
        }
    }
    #[cfg(any(miri, not(target_arch = "x86_64")))]
    {
        for i in 0..len.min(4) {
            // SAFETY: i < 4 is within the 16 readable bytes.
            let val = unsafe { (hay.add(i * 4) as *const u32).read_unaligned() };
            if val == needle {
                return Some(i);
            }
        }
        None
    }
}

/// Finds the lower bound index `i <= len` where `hay[i] >= needle` in a 4-element `u32` buffer.
///
/// # Safety
///
/// `hay` must point to at least 16 readable bytes (4 x u32) with sorted contents.
#[inline]
pub(crate) unsafe fn lower_bound_4_u32(hay: *const u8, len: usize, needle: u32) -> usize {
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    {
        use core::arch::x86_64::{
            _mm_cmplt_epi32, _mm_loadu_si128, _mm_movemask_epi8, _mm_set1_epi32, _mm_xor_si128,
        };
        // SAFETY: caller guarantees 16 readable bytes.
        unsafe {
            let bias = _mm_set1_epi32(0x8000_0000u32 as i32);
            let v = _mm_loadu_si128(hay.cast());
            let v_signed = _mm_xor_si128(v, bias);
            let n_signed = _mm_set1_epi32((needle ^ 0x8000_0000) as i32);
            let lt = _mm_cmplt_epi32(v_signed, n_signed);
            let mask = _mm_movemask_epi8(lt) as u32 & ((1u32 << (len.min(4) * 4)) - 1);
            (mask.count_ones() / 4) as usize
        }
    }
    #[cfg(any(miri, not(target_arch = "x86_64")))]
    {
        for i in 0..len.min(4) {
            // SAFETY: i < 4 is within the 16 readable bytes.
            let val = unsafe { (hay.add(i * 4) as *const u32).read_unaligned() };
            if val >= needle {
                return i;
            }
        }
        len.min(4)
    }
}

/// A 256-bit membership set over one decode byte (0x00..=0xFF): the core of
/// bitmap branches and bitmap leaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Bitmap256 {
    /// 4 x 64-bit words representing the 256 membership bits.
    pub words: [u64; 4],
}

/// Runtime `popcnt` dispatch (x86-64 only).
///
/// The x86-64 baseline target does not include `popcnt`, so
/// `u64::count_ones` lowers to a ~12-instruction SWAR sequence — paid
/// four times per `Bitmap256::count`, once per word in `rank`, once per
/// `subexpanse_rank`. Dense distributions terminate in bitmap leaves
/// exclusively (see docs/BENCHMARKING.md's terminal-form census), so
/// every dense lookup pays this on its hot path.
///
/// Detection is cached in a relaxed atomic: 0 = unknown, 1 = absent,
/// 2 = present. The per-call cost after the first is one load and one
/// perfectly predicted branch. Detection granularity is the whole
/// bitmap *operation* (`#[target_feature]` clones whose bodies adopt the
/// feature via `#[inline(always)]` — plain `#[inline]` is advisory
/// within one crate and does not guarantee the adoption), per issue #1's
/// review: a function pointer per `count_ones` would cost more than the
/// SWAR it replaces.
///
/// Non-x86-64 targets compile the portable bodies directly with no
/// dispatch: on AArch64 `u64::count_ones` lowers to the NEON `CNT`+`ADDV`
/// path (per-byte popcount plus horizontal add), not a scalar instruction —
/// base A64 has no scalar popcount (scalar `CNT` needs FEAT_CSSC, Armv8.9+;
/// see docs/HARDWARE.md §2.2).
/// Runtime CPU feature dispatch for hardware POPCNT (x86-64 only).
#[cfg(all(target_arch = "x86_64", not(miri)))]
pub(crate) mod popcnt_rt {
    use core::sync::atomic::{AtomicU8, Ordering};

    static STATE: AtomicU8 = AtomicU8::new(0);

    #[inline(always)]
    pub(crate) fn available() -> bool {
        let s = STATE.load(Ordering::Relaxed);
        if s == 2 {
            true
        } else if s == 1 {
            false
        } else {
            detect()
        }
    }

    /// Whether an earlier [`available`] found the instruction. `false` also
    /// means nobody has asked yet.
    #[inline(always)]
    pub(crate) fn detected() -> bool {
        STATE.load(Ordering::Relaxed) == 2
    }

    /// First-call CPUID probe, outlined so the dispatchers' fast path is
    /// exactly one load and one predicted branch — the
    /// `is_x86_feature_detected!` expansion would otherwise be inlined
    /// into every lookup entry (review finding, PR #19).
    #[cold]
    #[inline(never)]
    #[allow(unused_unsafe)]
    fn detect() -> bool {
        // SAFETY: CPUID leaf 1 is supported on all standard x86-64 CPUs.
        let leaf1 = unsafe { core::arch::x86_64::__cpuid(1) };
        let yes = (leaf1.ecx & (1 << 23)) != 0;
        STATE.store(if yes { 2 } else { 1 }, Ordering::Relaxed);
        yes
    }
}

/// Under Miri, inline assembly (CPUID) is unsupported. Always report false so
/// execution falls back to the verified portable SWAR path.
#[cfg(all(target_arch = "x86_64", miri))]
pub(crate) mod popcnt_rt {
    #[inline(always)]
    pub(crate) fn available() -> bool {
        false
    }

    #[inline(always)]
    pub(crate) fn detected() -> bool {
        false
    }
}

/// Runtime CPU feature dispatch for hardware BMI2 PDEP/PEXT (x86-64 only).
///
/// **Microarchitecture exclusion**: On AMD Zen 1 and Zen 2 (Family 17h and 15h),
/// `PDEP`/`PEXT` are implemented in microcode (taking 18 to 250+ cycles).
/// On those microarchitectures, `available()` returns `false` so execution
/// automatically falls back to the fast 2 KB `SELECT_LUT` table. AMD Zen 3+
/// (Family 19h+) and Intel Haswell+ execute `PDEP` in hardware (1 cycle).
#[cfg(all(target_arch = "x86_64", not(miri)))]
pub(crate) mod bmi2_rt {
    use core::sync::atomic::{AtomicU8, Ordering};

    static STATE: AtomicU8 = AtomicU8::new(0);

    #[inline(always)]
    pub(crate) fn available() -> bool {
        let s = STATE.load(Ordering::Relaxed);
        if s == 2 {
            true
        } else if s == 1 {
            false
        } else {
            detect()
        }
    }

    #[cold]
    #[inline(never)]
    #[allow(unused_unsafe)]
    fn detect() -> bool {
        // SAFETY: CPUID leaf 0 is universally supported on x86-64.
        let max_leaf = unsafe { core::arch::x86_64::__cpuid(0).eax };
        if max_leaf < 7 {
            STATE.store(1, Ordering::Relaxed);
            return false;
        }

        // SAFETY: CPUID leaf 0 is supported.
        let leaf0 = unsafe { core::arch::x86_64::__cpuid(0) };
        let is_amd =
            leaf0.ebx == 0x6874_7541 && leaf0.edx == 0x6974_6e65 && leaf0.ecx == 0x444d_4163;

        // SAFETY: CPUID leaf 1 is supported on standard x86-64 CPUs.
        let leaf1 = unsafe { core::arch::x86_64::__cpuid(1) };
        let base_family = (leaf1.eax >> 8) & 0xF;
        let ext_family = (leaf1.eax >> 20) & 0xFF;
        let family = if base_family == 0xF {
            base_family + ext_family
        } else {
            base_family
        };

        // SAFETY: CPUID leaf 7 is supported (max_leaf >= 7).
        let leaf7 = unsafe { core::arch::x86_64::__cpuid_count(7, 0) };
        let has_bmi2 = (leaf7.ebx & (1 << 8)) != 0;

        let fast_bmi2 = has_bmi2 && (!is_amd || family >= 0x19);
        STATE.store(if fast_bmi2 { 2 } else { 1 }, Ordering::Relaxed);
        fast_bmi2
    }
}

/// Compile-time lookup table mapping `(byte, k)` to the 0-based bit index (0..7)
/// of the `k`-th set bit inside `byte` (for `k < byte.count_ones()`).
///
/// 256 bytes * 8 ranks = 2048 bytes (2 KB) in `.rodata`.
const fn build_select_lut() -> [[u8; 8]; 256] {
    let mut lut = [[0u8; 8]; 256];
    let mut byte = 0usize;
    while byte < 256 {
        let mut rank = 0usize;
        let mut bit = 0u8;
        while bit < 8 {
            if (byte & (1 << bit)) != 0 {
                lut[byte][rank] = bit;
                rank += 1;
            }
            bit += 1;
        }
        byte += 1;
    }
    lut
}

pub(crate) static SELECT_LUT: [[u8; 8]; 256] = build_select_lut();

/// Hardware-accelerated `select` on x86-64 using BMI2 `PDEP` + `TZCNT` and `POPCNT`.
#[cfg(all(target_arch = "x86_64", not(miri)))]
#[target_feature(enable = "bmi2,popcnt")]
unsafe fn select_bmi2(words: &[u64; 4], n: u32) -> Option<u8> {
    use core::arch::x86_64::{_pdep_u64, _popcnt64};
    let mut remaining = n;
    let mut w = 0usize;
    while w < 4 {
        let pop = _popcnt64(words[w] as i64) as u32;
        if remaining < pop {
            let deposit = _pdep_u64(1u64 << remaining, words[w]);
            return Some(((w as u32 * 64) + deposit.trailing_zeros()) as u8);
        }
        remaining -= pop;
        w += 1;
    }
    None
}

impl Bitmap256 {
    /// The empty set.
    #[must_use]
    pub const fn new() -> Self {
        Self { words: [0; 4] }
    }

    /// The full set (all 256 members present).
    #[must_use]
    pub const fn full() -> Self {
        Self {
            words: [u64::MAX; 4],
        }
    }

    /// Membership test.
    #[inline(always)]
    #[must_use]
    pub const fn test(&self, idx: u8) -> bool {
        let w = (idx >> 6) as usize;
        let bit = 1u64 << (idx & 63);
        (self.words[w] & bit) != 0
    }

    /// Inserts `idx`; returns `true` if it was newly inserted.
    #[inline]
    pub const fn set(&mut self, idx: u8) -> bool {
        let w = (idx >> 6) as usize;
        let bit = 1u64 << (idx & 63);
        let was = self.words[w] & bit != 0;
        self.words[w] |= bit;
        !was
    }

    /// Removes `idx`; returns `true` if it was present.
    #[inline]
    pub const fn clear(&mut self, idx: u8) -> bool {
        let w = (idx >> 6) as usize;
        let bit = 1u64 << (idx & 63);
        let was = self.words[w] & bit != 0;
        self.words[w] &= !bit;
        was
    }

    /// Number of members present.
    ///
    /// `inline(always)`: this must fold into its caller so that a
    /// `#[target_feature(enable = "popcnt")]` caller compiles the
    /// `count_ones` calls with the feature — dispatch lives at walk
    /// granularity (see `get::walk`), NOT here. A per-operation clone
    /// was measured and REGRESSED every arm: `target_feature` functions
    /// cannot inline into feature-less callers, so each rank became a
    /// real call in what had been a fused descent.
    #[inline(always)]
    #[must_use]
    pub const fn count(&self) -> u32 {
        self.words[0].count_ones()
            + self.words[1].count_ones()
            + self.words[2].count_ones()
            + self.words[3].count_ones()
    }

    /// True if no members are present.
    #[inline]
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        (self.words[0] | self.words[1] | self.words[2] | self.words[3]) == 0
    }

    /// Word-parallel intersection (`self & other`) — the bitmap-leaf kernel
    /// of native set-algebra `AND` (`docs/ALGORITHMS.md`, "Set-algebra
    /// kernels"). Four 64-bit `AND`s over the packed membership words.
    #[inline]
    #[must_use]
    pub const fn and(&self, o: &Self) -> Self {
        Self {
            words: [
                self.words[0] & o.words[0],
                self.words[1] & o.words[1],
                self.words[2] & o.words[2],
                self.words[3] & o.words[3],
            ],
        }
    }

    /// Word-parallel union (`self | other`) — the bitmap-leaf kernel of `OR`.
    #[inline]
    #[must_use]
    pub const fn or(&self, o: &Self) -> Self {
        Self {
            words: [
                self.words[0] | o.words[0],
                self.words[1] | o.words[1],
                self.words[2] | o.words[2],
                self.words[3] | o.words[3],
            ],
        }
    }

    /// Word-parallel difference (`self & !other`) — the bitmap-leaf kernel of
    /// `AND-NOT`.
    #[inline]
    #[must_use]
    pub const fn andnot(&self, o: &Self) -> Self {
        Self {
            words: [
                self.words[0] & !o.words[0],
                self.words[1] & !o.words[1],
                self.words[2] & !o.words[2],
                self.words[3] & !o.words[3],
            ],
        }
    }

    /// Word-parallel symmetric difference (`self ^ other`) — the bitmap-leaf
    /// kernel of `XOR`.
    #[inline]
    #[must_use]
    pub const fn xor(&self, o: &Self) -> Self {
        Self {
            words: [
                self.words[0] ^ o.words[0],
                self.words[1] ^ o.words[1],
                self.words[2] ^ o.words[2],
                self.words[3] ^ o.words[3],
            ],
        }
    }

    /// Population of `self & other` without materializing the result — four
    /// `AND`s and a `popcnt` per word. The cardinality kernel behind
    /// `ExpanseSet::intersection_len` at aligned bitmap leaves.
    #[inline(always)]
    #[must_use]
    pub const fn count_and(&self, o: &Self) -> u32 {
        (self.words[0] & o.words[0]).count_ones()
            + (self.words[1] & o.words[1]).count_ones()
            + (self.words[2] & o.words[2]).count_ones()
            + (self.words[3] & o.words[3]).count_ones()
    }

    /// Population of `self | other` without materializing the result — four
    /// `OR`s and a `popcnt` per word. The cardinality kernel behind
    /// `ExpanseSet::union_len_many` at aligned bitmap leaves.
    #[inline(always)]
    #[must_use]
    pub const fn count_or(&self, o: &Self) -> u32 {
        (self.words[0] | o.words[0]).count_ones()
            + (self.words[1] | o.words[1]).count_ones()
            + (self.words[2] | o.words[2]).count_ones()
            + (self.words[3] | o.words[3]).count_ones()
    }

    /// Number of members strictly below `idx` — the packed-array slot of
    /// `idx` in a bitmap branch/leaf.
    #[inline(always)]
    #[must_use]
    pub const fn rank(&self, idx: u8) -> u32 {
        let w = (idx >> 6) as usize;
        let mut r = 0;
        let mut i = 0;
        while i < w {
            r += self.words[i].count_ones();
            i += 1;
        }
        let below = (1u64 << (idx & 63)) - 1;
        r + (self.words[w] & below).count_ones()
    }

    /// Number of members below `idx` **within its own 32-digit subexpanse**
    /// (`idx & !31 ..= idx - 1`) — the packed-subarray slot in bitmap
    /// branches and bitmap map-leaves, whose child/value arrays are one per
    /// 32-digit subexpanse.
    #[inline(always)]
    #[must_use]
    pub const fn subexpanse_rank(&self, idx: u8) -> u32 {
        let sub = (idx >> 5) as usize;
        let bit = (idx & 31) as u32;
        // SAFETY: `self.words` contains 4 `u64`s (32 bytes), aligned to 8 bytes.
        // `sub < 8` accesses a valid `u32` within the 8 contiguous `u32` subwords.
        let sub_word = unsafe { *self.words.as_ptr().cast::<u32>().add(sub) };
        let below = (1u32 << bit) - 1;
        (sub_word & below).count_ones()
    }

    /// `(subexpanse_rank(idx), subexpanse_count(idx >> 5))` from one load of
    /// the subexpanse's word: the slot an absent `idx` would take in its
    /// packed subarray, and that subarray's length.
    #[inline(always)]
    #[must_use]
    pub(crate) const fn subexpanse_rank_and_count(&self, idx: u8) -> (u32, u32) {
        let sub = (idx >> 5) as usize;
        // SAFETY: `self.words` contains 4 `u64`s (32 bytes), aligned to 8 bytes.
        // `sub < 8` accesses a valid `u32` within the 8 contiguous `u32` subwords.
        let sub_word = unsafe { *self.words.as_ptr().cast::<u32>().add(sub) };
        rank_and_count(sub_word & ((1u32 << (idx & 31)) - 1), sub_word)
    }

    /// Tests if `idx` is present, and if so returns its subexpanse rank.
    /// Fuses bit testing and rank calculation with a single direct 32-bit subword load.
    #[inline(always)]
    #[must_use]
    pub const fn test_and_subexpanse_rank(&self, idx: u8) -> Option<usize> {
        let sub = (idx >> 5) as usize;
        let bit = (idx & 31) as u32;
        // SAFETY: `self.words` contains 4 `u64`s (32 bytes), aligned to 8 bytes.
        // `sub < 8` accesses a valid `u32` within the 8 contiguous `u32` subwords.
        let sub_word = unsafe { *self.words.as_ptr().cast::<u32>().add(sub) };
        let bit_mask = 1u32 << bit;
        if (sub_word & bit_mask) == 0 {
            None
        } else {
            let below = bit_mask - 1;
            Some((sub_word & below).count_ones() as usize)
        }
    }

    /// Tests if `idx` is present, and if so returns its `(subexpanse_index, subexpanse_rank)` tuple.
    /// Fuses subexpanse index calculation, bit testing, and rank computation.
    #[inline(always)]
    #[must_use]
    pub const fn test_and_subexpanse_rank_with_sub(&self, idx: u8) -> Option<(usize, usize)> {
        let sub = (idx >> 5) as usize;
        let bit = (idx & 31) as u32;
        // SAFETY: `self.words` contains 4 `u64`s (32 bytes), aligned to 8 bytes.
        // `sub < 8` accesses a valid `u32` within the 8 contiguous `u32` subwords.
        let sub_word = unsafe { *self.words.as_ptr().cast::<u32>().add(sub) };
        let bit_mask = 1u32 << bit;
        if (sub_word & bit_mask) == 0 {
            None
        } else {
            let below = bit_mask - 1;
            Some((sub, (sub_word & below).count_ones() as usize))
        }
    }

    /// Number of members inside one 32-digit subexpanse (`sub` in 0..8) —
    /// the length of that subexpanse's packed child/value array.
    #[inline(always)]
    #[must_use]
    pub const fn subexpanse_count(&self, sub: usize) -> u32 {
        debug_assert!(sub < 8);
        // SAFETY: `self.words` contains 4 `u64`s (32 bytes), aligned to 8 bytes.
        // `sub < 8` accesses a valid `u32` within the 8 contiguous `u32` subwords.
        let sub_word = unsafe { *self.words.as_ptr().cast::<u32>().add(sub) };
        sub_word.count_ones()
    }

    /// The member with `n` members below it (0-based rank → bit), if any —
    /// the `ByCount` primitive. Inverse of [`Self::rank`] for present bits.
    ///
    /// Automatically dispatches to hardware BMI2 `PDEP` on supported x86-64 CPUs
    /// (excluding AMD Zen 1/2 microcode) or the fast 2 KB `SELECT_LUT` fallback.
    #[inline]
    #[must_use]
    pub fn select(&self, n: u32) -> Option<u8> {
        #[cfg(all(target_arch = "x86_64", not(miri)))]
        {
            if bmi2_rt::available() {
                // SAFETY: bmi2_rt::available() guarantees the target CPU supports BMI2 and
                // POPCNT natively with fast hardware execution (excluding AMD Zen 1/2 microcode).
                return unsafe { select_bmi2(&self.words, n) };
            }
        }
        self.select_portable(n)
    }

    /// Portable software implementation of `select` using the 2 KB `SELECT_LUT`.
    ///
    /// Evaluates at most 4 word steps and at most 8 byte steps via lookup table,
    /// replacing the $O(k)$ Kernighan bit-clearing loop with constant-time byte indexing.
    #[inline]
    #[must_use]
    pub const fn select_portable(&self, n: u32) -> Option<u8> {
        let mut remaining = n;
        let mut w = 0;
        while w < 4 {
            let pop = self.words[w].count_ones();
            if remaining < pop {
                let word = self.words[w];
                let mut byte_idx = 0;
                while byte_idx < 8 {
                    let b = ((word >> (byte_idx * 8)) & 0xFF) as u8;
                    let b_pop = b.count_ones();
                    if remaining < b_pop {
                        let bit_in_byte = SELECT_LUT[b as usize][remaining as usize];
                        return Some(((w as u32 * 64) + (byte_idx * 8) + bit_in_byte as u32) as u8);
                    }
                    remaining -= b_pop;
                    byte_idx += 1;
                }
                return None;
            }
            remaining -= pop;
            w += 1;
        }
        None
    }

    /// Smallest member `>= from`, if any (`First`/`Next` navigation).
    #[must_use]
    pub const fn next_set(&self, from: u8) -> Option<u8> {
        let mut w = (from >> 6) as usize;
        let mut word = self.words[w] & (u64::MAX << (from & 63));
        loop {
            if word != 0 {
                return Some(((w as u32 * 64) + word.trailing_zeros()) as u8);
            }
            w += 1;
            if w == 4 {
                return None;
            }
            word = self.words[w];
        }
    }

    /// Largest member `<= from`, if any (`Last`/`Prev` navigation).
    #[must_use]
    pub const fn prev_set(&self, from: u8) -> Option<u8> {
        let mut w = (from >> 6) as usize;
        let keep = 63 - (from & 63);
        let mut word = (self.words[w] << keep) >> keep;
        loop {
            if word != 0 {
                return Some(((w as u32 * 64) + 63 - word.leading_zeros()) as u8);
            }
            if w == 0 {
                return None;
            }
            w -= 1;
            word = self.words[w];
        }
    }
}

/// Shared-tree access to a node's bitmap (#1086): relaxed atomic loads and
/// stores through a raw pointer, forming no reference to the bitmap or the
/// node that holds it.
///
/// A shared tree's readers and optimistic writers read a node's bitmap while
/// a writer holding the node's lock stores to it. A `&Bitmap256` on either
/// side asserts the bytes do not change (or that nothing else reads them) for
/// as long as the reference lives, which the other side falsifies, and a
/// plain load or store against the other side's access is a data race. These
/// functions are what the shared (`OCC`) paths use instead of the inherent
/// methods; the unshared paths keep the inherent methods and their codegen.
///
/// Each reads the same word the inherent method it mirrors reads, as a whole
/// `u64`: the inherent rank helpers read a `u32` subword through a pointer
/// cast, and a half-word load racing a word store is a mixed-size access.
/// The subword is extracted by shift instead, which gives the same value on
/// the little-endian targets that cast assumed.
/// `(below.count_ones(), word.count_ones())` for two 32-bit words.
///
/// Where `popcnt` is not a compile-time feature of an x86-64 build, each
/// `count_ones` is a software sequence; this packs both words into one
/// `u64`, counts bits per byte once, and sums each half's four bytes with
/// one multiply. Byte 3 of the product holds the low half's sum and byte 7
/// the high half's; each sum is at most 32, so no byte carries into the
/// next. Elsewhere it is the two hardware counts.
#[inline(always)]
const fn rank_and_count(below: u32, word: u32) -> (u32, u32) {
    #[cfg(all(target_arch = "x86_64", not(target_feature = "popcnt")))]
    {
        rank_and_count_swar(below, word)
    }
    #[cfg(not(all(target_arch = "x86_64", not(target_feature = "popcnt"))))]
    {
        (below.count_ones(), word.count_ones())
    }
}

/// The software form of [`rank_and_count`], compiled for the builds that use
/// it and for the tests on every target.
#[cfg(any(test, all(target_arch = "x86_64", not(target_feature = "popcnt"))))]
#[inline(always)]
const fn rank_and_count_swar(below: u32, word: u32) -> (u32, u32) {
    let mut v = below as u64 | (word as u64) << 32;
    v -= (v >> 1) & 0x5555_5555_5555_5555;
    v = (v & 0x3333_3333_3333_3333) + ((v >> 2) & 0x3333_3333_3333_3333);
    v = (v + (v >> 4)) & 0x0f0f_0f0f_0f0f_0f0f;
    let s = v.wrapping_mul(0x0101_0101);
    (((s >> 24) & 0xff) as u32, (s >> 56) as u32)
}

pub(crate) mod shared_bitmap {
    use super::Bitmap256;
    use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

    /// Word `w` (0..4) of the bitmap at `p`.
    ///
    /// # Safety
    /// `p` points to a live `Bitmap256`, 8-byte aligned (its own alignment),
    /// every concurrent access to which goes through this module, and `p`
    /// carries write permission — derived from a raw or `&mut` pointer, as a
    /// node pointer loaded from an edge is, never from `&Bitmap256`: the load
    /// forms an `&AtomicU64`, which is interior-mutable.
    #[inline(always)]
    unsafe fn word(p: *const Bitmap256, w: usize) -> u64 {
        debug_assert!(w < 4);
        // SAFETY: caller contract; `words` is the bitmap's only field.
        unsafe {
            AtomicU64::from_ptr((&raw const (*p).words).cast::<u64>().add(w).cast_mut())
                .load(Relaxed)
        }
    }

    /// Stores word `w` of the bitmap at `p`.
    ///
    /// # Safety
    /// As [`word`], and the caller holds the lock of the node that contains
    /// the bitmap (the one writer for it).
    #[inline(always)]
    unsafe fn store_word(p: *mut Bitmap256, w: usize, v: u64) {
        debug_assert!(w < 4);
        // SAFETY: caller contract.
        unsafe { AtomicU64::from_ptr((&raw mut (*p).words).cast::<u64>().add(w)).store(v, Relaxed) }
    }

    /// The 32-digit subexpanse `sub` (0..8) as the inherent helpers' `u32`
    /// subword: the low or high half of word `sub / 2`.
    #[inline(always)]
    unsafe fn sub_word(p: *const Bitmap256, sub: usize) -> u32 {
        // SAFETY: forwarded.
        let w = unsafe { word(p, sub >> 1) };
        (w >> ((sub & 1) * 32)) as u32
    }

    /// [`Bitmap256::test`].
    ///
    /// # Safety
    /// As [`word`].
    #[inline(always)]
    pub(crate) unsafe fn test<const OCC: bool>(p: *const Bitmap256, idx: u8) -> bool {
        if !OCC {
            // SAFETY: forwarded; the unshared path keeps the inherent method.
            return unsafe { (*p).test(idx) };
        }
        // SAFETY: forwarded.
        let w = unsafe { word(p, (idx >> 6) as usize) };
        w & (1u64 << (idx & 63)) != 0
    }

    /// [`Bitmap256::set`], by the node's lock holder.
    ///
    /// # Safety
    /// As [`store_word`].
    #[inline(always)]
    pub(crate) unsafe fn set<const OCC: bool>(p: *mut Bitmap256, idx: u8) -> bool {
        if !OCC {
            // SAFETY: forwarded; the unshared path keeps the inherent method.
            return unsafe { (*p).set(idx) };
        }
        let w = (idx >> 6) as usize;
        let bit = 1u64 << (idx & 63);
        // SAFETY: forwarded.
        let old = unsafe { word(p, w) };
        // SAFETY: forwarded.
        unsafe { store_word(p, w, old | bit) };
        old & bit == 0
    }

    /// [`Bitmap256::clear`], by the node's lock holder.
    ///
    /// # Safety
    /// As [`store_word`].
    #[inline(always)]
    pub(crate) unsafe fn clear<const OCC: bool>(p: *mut Bitmap256, idx: u8) -> bool {
        if !OCC {
            // SAFETY: forwarded; the unshared path keeps the inherent method.
            return unsafe { (*p).clear(idx) };
        }
        let w = (idx >> 6) as usize;
        let bit = 1u64 << (idx & 63);
        // SAFETY: forwarded.
        let old = unsafe { word(p, w) };
        // SAFETY: forwarded.
        unsafe { store_word(p, w, old & !bit) };
        old & bit != 0
    }

    /// [`Bitmap256::count`].
    ///
    /// # Safety
    /// As [`word`].
    #[inline(always)]
    pub(crate) unsafe fn count<const OCC: bool>(p: *const Bitmap256) -> u32 {
        if !OCC {
            // SAFETY: forwarded; the unshared path keeps the inherent method.
            return unsafe { (*p).count() };
        }
        // SAFETY: forwarded, for each of the four words.
        unsafe {
            word(p, 0).count_ones()
                + word(p, 1).count_ones()
                + word(p, 2).count_ones()
                + word(p, 3).count_ones()
        }
    }

    /// [`Bitmap256::subexpanse_rank`].
    ///
    /// # Safety
    /// As [`word`].
    #[inline(always)]
    pub(crate) unsafe fn subexpanse_rank<const OCC: bool>(p: *const Bitmap256, idx: u8) -> u32 {
        if !OCC {
            // SAFETY: forwarded; the unshared path keeps the inherent method.
            return unsafe { (*p).subexpanse_rank(idx) };
        }
        // SAFETY: forwarded.
        let s = unsafe { sub_word(p, (idx >> 5) as usize) };
        (s & ((1u32 << (idx & 31)) - 1)).count_ones()
    }

    /// [`Bitmap256::subexpanse_count`].
    ///
    /// # Safety
    /// As [`word`].
    #[inline(always)]
    pub(crate) unsafe fn subexpanse_count<const OCC: bool>(p: *const Bitmap256, sub: usize) -> u32 {
        if !OCC {
            // SAFETY: forwarded; the unshared path keeps the inherent method.
            return unsafe { (*p).subexpanse_count(sub) };
        }
        debug_assert!(sub < 8);
        // SAFETY: forwarded.
        unsafe { sub_word(p, sub) }.count_ones()
    }

    /// [`Bitmap256::subexpanse_rank_and_count`].
    ///
    /// # Safety
    /// As [`word`].
    #[inline(always)]
    pub(crate) unsafe fn subexpanse_rank_and_count<const OCC: bool>(
        p: *const Bitmap256,
        idx: u8,
    ) -> (u32, u32) {
        if !OCC {
            // SAFETY: forwarded; the unshared path keeps the inherent method.
            return unsafe { (*p).subexpanse_rank_and_count(idx) };
        }
        // SAFETY: forwarded.
        let s = unsafe { sub_word(p, (idx >> 5) as usize) };
        super::rank_and_count(s & ((1u32 << (idx & 31)) - 1), s)
    }

    /// [`Bitmap256::test_and_subexpanse_rank`].
    ///
    /// # Safety
    /// As [`word`].
    #[inline(always)]
    pub(crate) unsafe fn test_and_subexpanse_rank<const OCC: bool>(
        p: *const Bitmap256,
        idx: u8,
    ) -> Option<usize> {
        if !OCC {
            // SAFETY: forwarded; the unshared path keeps the inherent method.
            return unsafe { (*p).test_and_subexpanse_rank(idx) };
        }
        // SAFETY: forwarded.
        let s = unsafe { sub_word(p, (idx >> 5) as usize) };
        let bit = 1u32 << (idx & 31);
        if s & bit == 0 {
            None
        } else {
            Some((s & (bit - 1)).count_ones() as usize)
        }
    }

    /// [`Bitmap256::test_and_subexpanse_rank_with_sub`]. Only the concurrent
    /// wrappers' readers call it, so it exists with them.
    ///
    /// # Safety
    /// As [`word`].
    #[cfg(feature = "std")]
    #[inline(always)]
    pub(crate) unsafe fn test_and_subexpanse_rank_with_sub<const OCC: bool>(
        p: *const Bitmap256,
        idx: u8,
    ) -> Option<(usize, usize)> {
        if !OCC {
            // SAFETY: forwarded; the unshared path keeps the inherent method.
            return unsafe { (*p).test_and_subexpanse_rank_with_sub(idx) };
        }
        let sub = (idx >> 5) as usize;
        // SAFETY: forwarded.
        let s = unsafe { sub_word(p, sub) };
        let bit = 1u32 << (idx & 31);
        if s & bit == 0 {
            None
        } else {
            Some((sub, (s & (bit - 1)).count_ones() as usize))
        }
    }

    /// [`Bitmap256::next_set`].
    ///
    /// # Safety
    /// As [`word`].
    #[inline(always)]
    pub(crate) unsafe fn next_set<const OCC: bool>(p: *const Bitmap256, from: u8) -> Option<u8> {
        if !OCC {
            // SAFETY: forwarded; the unshared path keeps the inherent method.
            return unsafe { (*p).next_set(from) };
        }
        let mut w = (from >> 6) as usize;
        // SAFETY: forwarded.
        let mut bits = unsafe { word(p, w) } & (u64::MAX << (from & 63));
        loop {
            if bits != 0 {
                return Some(((w as u32 * 64) + bits.trailing_zeros()) as u8);
            }
            w += 1;
            if w == 4 {
                return None;
            }
            // SAFETY: forwarded.
            bits = unsafe { word(p, w) };
        }
    }

    /// [`Bitmap256::prev_set`]. Only the concurrent map's ordered reads call
    /// it, so it exists with them.
    ///
    /// # Safety
    /// As [`word`].
    #[cfg(feature = "std")]
    #[inline(always)]
    pub(crate) unsafe fn prev_set<const OCC: bool>(p: *const Bitmap256, from: u8) -> Option<u8> {
        if !OCC {
            // SAFETY: forwarded; the unshared path keeps the inherent method.
            return unsafe { (*p).prev_set(from) };
        }
        let mut w = (from >> 6) as usize;
        let keep = 63 - (from & 63);
        // SAFETY: forwarded.
        let mut bits = (unsafe { word(p, w) } << keep) >> keep;
        loop {
            if bits != 0 {
                return Some(((w as u32 * 64) + 63 - bits.leading_zeros()) as u8);
            }
            if w == 0 {
                return None;
            }
            w -= 1;
            // SAFETY: forwarded.
            bits = unsafe { word(p, w) };
        }
    }
}

/// Word loads, stores and in-place shifts of node memory that a shared
/// tree's readers load while its writer stores (#1086, class 1;
/// `docs/ARCHITECTURE.md` §4.2). `OCC = false` is the plain access the
/// unshared paths have always compiled — `ptr::read`, `ptr::write`,
/// `ptr::copy` — so their instantiations are unchanged; `OCC = true` is a
/// relaxed atomic `u64` per word, the same size on both sides of every race.
///
/// Relaxed is enough: every value a reader loads through this module is
/// discarded unless the version word it sampled validates afterwards, and
/// the version protocol supplies the ordering.
pub(crate) mod shared_word {
    use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

    /// The word at `p`.
    ///
    /// # Safety
    /// `p` is 8-byte aligned and points into a live allocation; with
    /// `OCC = true` it carries write permission (a pointer from a node or a
    /// root, never from a `&u64`), since the load forms an `&AtomicU64`.
    #[inline(always)]
    pub(crate) unsafe fn load<const OCC: bool>(p: *const u64) -> u64 {
        if OCC {
            // SAFETY: caller contract.
            unsafe { AtomicU64::from_ptr(p.cast_mut()).load(Relaxed) }
        } else {
            // SAFETY: caller contract.
            unsafe { p.read() }
        }
    }

    /// Stores `v` at `p`.
    ///
    /// # Safety
    /// As [`load`], and the caller is the one writer of the word.
    #[inline(always)]
    pub(crate) unsafe fn store<const OCC: bool>(p: *mut u64, v: u64) {
        if OCC {
            // SAFETY: caller contract.
            unsafe { AtomicU64::from_ptr(p).store(v, Relaxed) }
        } else {
            // SAFETY: caller contract.
            unsafe { p.write(v) }
        }
    }

    /// The 4-byte word at `p`, for a node header field smaller than a word
    /// (`BranchU`'s child count, #1202, and lower bound, #1679). `OCC = true` is a relaxed atomic
    /// `u32`, the same size as every other access to that field; a `u64`
    /// view over it would overlap the version word beside it.
    ///
    /// # Safety
    /// `p` is 4-byte aligned and points into a live allocation; with
    /// `OCC = true` it carries write permission, as for [`load`].
    #[inline(always)]
    pub(crate) unsafe fn load_u32<const OCC: bool>(p: *mut u32) -> u32 {
        if OCC {
            // SAFETY: caller contract.
            unsafe { core::sync::atomic::AtomicU32::from_ptr(p).load(Relaxed) }
        } else {
            // SAFETY: caller contract.
            unsafe { p.read() }
        }
    }

    /// Stores `v` at the 4-byte word `p`.
    ///
    /// # Safety
    /// As [`load_u32`], and the caller is the one writer of the word.
    #[inline(always)]
    pub(crate) unsafe fn store_u32<const OCC: bool>(p: *mut u32, v: u32) {
        if OCC {
            // SAFETY: caller contract.
            unsafe { core::sync::atomic::AtomicU32::from_ptr(p).store(v, Relaxed) }
        } else {
            // SAFETY: caller contract.
            unsafe { p.write(v) }
        }
    }

    /// The pointer at `p`: `OCC = true` is an `Acquire` load, the pair of
    /// [`store_ptr`]'s `Release`, so a reader that loads a freshly
    /// published array's pointer sees the array's initialising stores.
    ///
    /// # Safety
    /// As [`load`], for a pointer-sized word.
    #[cfg(feature = "std")]
    #[inline(always)]
    pub(crate) unsafe fn load_ptr<const OCC: bool, T>(p: *const *mut T) -> *mut T {
        if OCC {
            // SAFETY: caller contract.
            unsafe {
                core::sync::atomic::AtomicPtr::from_ptr(p.cast_mut())
                    .load(core::sync::atomic::Ordering::Acquire)
            }
        } else {
            // SAFETY: caller contract.
            unsafe { p.read() }
        }
    }

    /// Stores the pointer `v` at `p`; `OCC = true` with `Release`.
    ///
    /// # Safety
    /// As [`store`], for a pointer-sized word.
    #[inline(always)]
    pub(crate) unsafe fn store_ptr<const OCC: bool, T>(p: *mut *mut T, v: *mut T) {
        if OCC {
            // SAFETY: caller contract.
            unsafe {
                core::sync::atomic::AtomicPtr::from_ptr(p)
                    .store(v, core::sync::atomic::Ordering::Release)
            }
        } else {
            // SAFETY: caller contract.
            unsafe { p.write(v) }
        }
    }

    /// Moves words `at..at + n` of `base` up one place, to `at + 1..at + n + 1`.
    /// The shared form moves the highest word first, so each word is read
    /// before the move below it overwrites it.
    ///
    /// # Safety
    /// As [`store`], for every word of `base[at..=at + n]`.
    #[inline(always)]
    pub(crate) unsafe fn shift_up<const OCC: bool>(base: *mut u64, at: usize, n: usize) {
        if !OCC {
            // SAFETY: caller contract.
            unsafe { core::ptr::copy(base.add(at), base.add(at + 1), n) };
            return;
        }
        let mut i = at + n;
        while i > at {
            // SAFETY: `at <= i - 1 < i <= at + n`, inside the caller's range.
            unsafe { store::<true>(base.add(i), load::<true>(base.add(i - 1))) };
            i -= 1;
        }
    }

    /// Moves words `at + 1..at + n + 1` of `base` down one place, to
    /// `at..at + n`. The shared form moves the lowest word first, the
    /// mirror of [`shift_up`].
    ///
    /// # Safety
    /// As [`shift_up`].
    #[inline(always)]
    pub(crate) unsafe fn shift_down<const OCC: bool>(base: *mut u64, at: usize, n: usize) {
        if !OCC {
            // SAFETY: caller contract.
            unsafe { core::ptr::copy(base.add(at + 1), base.add(at), n) };
            return;
        }
        for i in at..at + n {
            // SAFETY: `at <= i < i + 1 <= at + n`, inside the caller's range.
            unsafe { store::<true>(base.add(i), load::<true>(base.add(i + 1))) };
        }
    }
}

#[cfg(test)]
mod tests {

    /// The fused software count agrees with two `count_ones` on every digit
    /// of words spanning empty, full and alternating patterns, and the
    /// bitmap and shared forms agree with it (#1679).
    #[test]
    fn rank_and_count_matches_count_ones() {
        let words = [
            0u32,
            1,
            0x8000_0000,
            u32::MAX,
            0xAAAA_AAAA,
            0x5555_5555,
            0x0F0F_00FF,
            0xDEAD_BEEF,
        ];
        for &w in &words {
            for bit in 0..32u32 {
                let below = w & ((1u32 << bit) - 1);
                let want = (below.count_ones(), w.count_ones());
                assert_eq!(super::rank_and_count_swar(below, w), want, "{w:#x} {bit}");
                assert_eq!(super::rank_and_count(below, w), want, "{w:#x} {bit}");
            }
        }
        let mut bm = super::Bitmap256::new();
        for d in (0u8..=255).step_by(3) {
            bm.set(d);
        }
        let wants: [(u32, u32); 256] = core::array::from_fn(|d| {
            let d = d as u8;
            let want = (
                bm.subexpanse_rank(d),
                bm.subexpanse_count((d >> 5) as usize),
            );
            assert_eq!(bm.subexpanse_rank_and_count(d), want, "{d}");
            want
        });
        let p = &raw mut bm;
        for d in 0u8..=255 {
            let want = wants[d as usize];
            // SAFETY: `p` is a live local bitmap with write provenance.
            unsafe {
                assert_eq!(
                    super::shared_bitmap::subexpanse_rank_and_count::<false>(p, d),
                    want
                );
                assert_eq!(
                    super::shared_bitmap::subexpanse_rank_and_count::<true>(p, d),
                    want
                );
            }
        }
    }

    /// Every in-place shift a root leaf makes, over a 32-word buffer of
    /// distinct words, in both access modes: the shared form must leave the
    /// buffer exactly as `ptr::copy` does. In the Tier-1 Miri lane
    /// (`bits::`), so the atomic accesses are checked there too.
    #[test]
    #[cfg(feature = "std")]
    fn shared_word_shifts_match_plain() {
        use super::shared_word as sw;
        const W: usize = 32;
        let fresh = || -> [u64; W] { core::array::from_fn(|i| 0xA000 + i as u64) };
        for at in 0..W {
            for n in 0..W - at {
                let (mut plain, mut shared) = (fresh(), fresh());
                // SAFETY: `at + n + 1 <= W`, in bounds of each buffer.
                unsafe {
                    sw::shift_up::<false>(plain.as_mut_ptr(), at, n);
                    sw::shift_up::<true>(shared.as_mut_ptr(), at, n);
                }
                assert_eq!(plain, shared, "shift_up at {at} n {n}");
                let (mut plain, mut shared) = (fresh(), fresh());
                // SAFETY: as above.
                unsafe {
                    sw::shift_down::<false>(plain.as_mut_ptr(), at, n);
                    sw::shift_down::<true>(shared.as_mut_ptr(), at, n);
                }
                assert_eq!(plain, shared, "shift_down at {at} n {n}");
            }
        }
    }

    /// The negative control for [`shared_word_shifts_match_plain`]: a
    /// shared shift that walks the other way (lowest first for an upward
    /// move) smears one word over the range, and the comparison sees it.
    #[test]
    #[cfg(feature = "std")]
    fn shared_word_shift_in_the_wrong_direction_is_caught() {
        use super::shared_word as sw;
        let mut plain: [u64; 8] = core::array::from_fn(|i| i as u64 + 1);
        let mut wrong = plain;
        // SAFETY: `2 + 4 + 1 <= 8`.
        unsafe {
            sw::shift_up::<false>(plain.as_mut_ptr(), 2, 4);
            let b = wrong.as_mut_ptr();
            for i in 2..6 {
                sw::store::<true>(b.add(i + 1), sw::load::<true>(b.add(i)));
            }
        }
        assert_ne!(plain, wrong);
        assert_eq!(wrong, [1, 2, 3, 3, 3, 3, 3, 8]);
    }

    /// SIMD/intrinsic parity rule (docs/TESTING.md): the `popcnt`
    /// dispatch path must agree with the portable body on every
    /// operation, for a spread of bitmap densities and every index.
    /// On a CPU with `popcnt` this exercises the `#[target_feature]`
    /// clones against the SWAR bodies; without one, both sides are the
    /// portable body and the test degenerates to a tautology — which is
    /// the correct behaviour, not a gap (there is no second path to
    /// diverge).
    #[test]
    fn popcnt_dispatch_parity() {
        let mut rng = 0x00C0_FFEEu64;
        let mut bitmaps: Vec<Bitmap256> = Vec::new();
        bitmaps.push(Bitmap256::new());
        let mut full = Bitmap256::new();
        let mut i = 0u32;
        while i < 256 {
            full.set(i as u8);
            i += 1;
        }
        bitmaps.push(full);
        for density in [4u32, 32, 128, 250] {
            let mut b = Bitmap256::new();
            for _ in 0..density {
                rng ^= rng << 13;
                rng ^= rng >> 7;
                rng ^= rng << 17;
                b.set((rng & 0xFF) as u8);
            }
            bitmaps.push(b);
        }
        for b in &bitmaps {
            let naive_count: u32 = (0u32..256).filter(|&i| b.test(i as u8)).count() as u32;
            assert_eq!(b.count(), naive_count);
            let step = if cfg!(miri) { 16 } else { 1 };
            for idx in (0..=255u8).step_by(step) {
                let naive_rank = (0..idx).filter(|&i| b.test(i)).count() as u32;
                assert_eq!(b.rank(idx), naive_rank, "rank({idx})");
                let base = idx & !31;
                let naive_sub = (base..idx).filter(|&i| b.test(i)).count() as u32;
                assert_eq!(b.subexpanse_rank(idx), naive_sub, "subexpanse_rank({idx})");
            }
            for sub in 0..8usize {
                let lo = (sub * 32) as u16;
                let naive = (lo..lo + 32).filter(|&i| b.test(i as u8)).count() as u32;
                assert_eq!(b.subexpanse_count(sub), naive);
            }
        }
    }
    use super::*;

    /// The shared-path bitmap accessors (#1086) answer exactly what the
    /// inherent methods answer, for both instantiations, on every index of
    /// bitmaps with each subword empty, full and mixed. The rank helpers are
    /// the case that matters: the inherent ones read a `u32` subword through
    /// a pointer cast, the shared ones shift it out of an atomic `u64` load.
    /// In the Tier-1 Miri lane (`bits::`), so the `from_ptr` loads and
    /// stores are checked there too.
    #[test]
    fn shared_bitmap_matches_inherent_methods() {
        use super::shared_bitmap as sb;
        let mut z: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = || {
            z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut v = z;
            v = (v ^ (v >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            v = (v ^ (v >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            v ^ (v >> 31)
        };
        let mut shapes: Vec<Bitmap256> = vec![Bitmap256::new(), Bitmap256::full()];
        for _ in 0..6 {
            shapes.push(Bitmap256 {
                words: [next(), next(), next(), next()],
            });
        }
        // One word per subword pattern: low half full, high half empty, and so on.
        shapes.push(Bitmap256 {
            words: [0xFFFF_FFFF, 0xFFFF_FFFF_0000_0000, 0, u64::MAX],
        });
        for b in &shapes {
            // A pointer with write permission, as a node pointer has: the
            // atomic loads form `&AtomicU64`, which a pointer derived from
            // `&Bitmap256` cannot back (Stacked Borrows rejects the retag).
            let mut owned = *b;
            let p: *const Bitmap256 = &raw mut owned;
            // SAFETY: `p` points to a live local bitmap no other thread touches.
            unsafe {
                assert_eq!(sb::count::<true>(p), b.count());
                assert_eq!(sb::count::<false>(p), b.count());
                for sub in 0..8 {
                    assert_eq!(
                        sb::subexpanse_count::<true>(p, sub),
                        b.subexpanse_count(sub)
                    );
                }
                for i in 0..=255u8 {
                    assert_eq!(sb::test::<true>(p, i), b.test(i), "test {i}");
                    assert_eq!(
                        sb::subexpanse_rank::<true>(p, i),
                        b.subexpanse_rank(i),
                        "rank {i}"
                    );
                    assert_eq!(
                        sb::test_and_subexpanse_rank::<true>(p, i),
                        b.test_and_subexpanse_rank(i),
                        "test_and_rank {i}"
                    );
                    assert_eq!(
                        sb::test_and_subexpanse_rank_with_sub::<true>(p, i),
                        b.test_and_subexpanse_rank_with_sub(i),
                        "test_and_rank_with_sub {i}"
                    );
                    assert_eq!(sb::next_set::<true>(p, i), b.next_set(i), "next_set {i}");
                    assert_eq!(sb::prev_set::<true>(p, i), b.prev_set(i), "prev_set {i}");
                }
            }
            // The writes: set and clear every index on a copy, both ways.
            for i in 0..=255u8 {
                let mut shared = *b;
                let mut plain = *b;
                let sp: *mut Bitmap256 = &mut shared;
                // SAFETY: `sp` points to a live local bitmap no other thread touches.
                let got = unsafe { sb::set::<true>(sp, i) };
                assert_eq!(got, plain.set(i), "set {i}");
                assert_eq!(shared.words, plain.words, "set {i}");
                // SAFETY: as above.
                let got = unsafe { sb::clear::<true>(sp, i) };
                assert_eq!(got, plain.clear(i), "clear {i}");
                assert_eq!(shared.words, plain.words, "clear {i}");
            }
        }
    }

    /// Deterministic xorshift so parity sweeps are reproducible without an
    /// RNG dependency.
    struct XorShift(u64);
    impl XorShift {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
    }

    #[test]
    fn find_byte_16_basics() {
        let hay = *b"\x00\x11\x22\x33\x44\x55\x66\x77\x88\x99\xAA\xBB\xCC\xDD\xEE\xFF";
        assert_eq!(find_byte_16(&hay, 16, 0x00), Some(0));
        assert_eq!(find_byte_16(&hay, 16, 0xFF), Some(15));
        assert_eq!(find_byte_16(&hay, 16, 0x77), Some(7));
        assert_eq!(find_byte_16(&hay, 7, 0x77), None); // just past len
        assert_eq!(find_byte_16(&hay, 8, 0x77), Some(7)); // last in len
        assert_eq!(find_byte_16(&hay, 0, 0x00), None); // empty
        assert_eq!(find_byte_16(&hay, 16, 0x12), None); // absent
        // Duplicates: first match wins.
        let dup = [0xABu8; 16];
        assert_eq!(find_byte_16(&dup, 16, 0xAB), Some(0));
        // len beyond capacity clamps.
        assert_eq!(find_byte_16(&hay, 999, 0xFF), Some(15));
    }

    #[test]
    fn find_byte_8_basics() {
        let hay = *b"\x10\x20\x30\x40\x50\x60\x70\x80";
        assert_eq!(find_byte_8(&hay, 8, 0x10), Some(0));
        assert_eq!(find_byte_8(&hay, 8, 0x80), Some(7));
        assert_eq!(find_byte_8(&hay, 7, 0x80), None);
        assert_eq!(find_byte_8(&hay, 0, 0x10), None);
        assert_eq!(find_byte_8(&hay, 8, 0x00), None);
        let zeros = [0u8; 8];
        assert_eq!(find_byte_8(&zeros, 8, 0x00), Some(0));
        assert_eq!(find_byte_8(&zeros, 3, 0x00), Some(0));
        assert_eq!(find_byte_8(&hay, 999, 0x80), Some(7));
    }

    #[test]
    fn find_byte_parity_with_portable() {
        // Exhaustive over position × len × a set of needles, then a random
        // sweep. The accelerated and portable paths must agree bit-exactly.
        for pos in 0..16usize {
            for len in 0..=16usize {
                for needle in [0x00u8, 0x01, 0x7F, 0x80, 0xFE, 0xFF] {
                    let mut hay = [needle.wrapping_add(1); 16];
                    hay[pos] = needle;
                    assert_eq!(
                        find_byte_16(&hay, len, needle),
                        portable::find_byte_16(&hay, len, needle),
                        "pos={pos} len={len} needle={needle:#04x}"
                    );
                }
            }
        }
        let mut rng = XorShift(0x9E37_79B9_7F4A_7C15);
        for _ in 0..if cfg!(miri) { 100 } else { 20_000 } {
            let mut hay16 = [0u8; 16];
            for b in &mut hay16 {
                *b = rng.next() as u8;
            }
            let needle = rng.next() as u8;
            let len = (rng.next() % 17) as usize;
            assert_eq!(
                find_byte_16(&hay16, len, needle),
                portable::find_byte_16(&hay16, len, needle)
            );
            let hay8: [u8; 8] = hay16[..8].try_into().unwrap();
            let len8 = (rng.next() % 9) as usize;
            assert_eq!(
                find_byte_8(&hay8, len8, needle),
                portable::find_byte_8(&hay8, len8, needle)
            );
        }
    }

    #[test]
    fn bitmap_set_test_clear() {
        let mut bm = Bitmap256::new();
        assert!(bm.is_empty());
        for idx in [0u8, 63, 64, 127, 128, 191, 192, 255] {
            assert!(!bm.test(idx));
            assert!(bm.set(idx));
            assert!(!bm.set(idx), "second set of {idx} must report present");
            assert!(bm.test(idx));
        }
        assert_eq!(bm.count(), 8);
        assert!(bm.clear(64));
        assert!(!bm.clear(64), "second clear of 64 must report absent");
        assert!(!bm.test(64));
        assert_eq!(bm.count(), 7);
        assert!(!bm.is_empty());
        assert_eq!(Bitmap256::full().count(), 256);
    }

    #[test]
    fn bitmap_rank_select_roundtrip() {
        let members = [0u8, 1, 63, 64, 100, 128, 200, 254, 255];
        let mut bm = Bitmap256::new();
        for &m in &members {
            bm.set(m);
        }
        for (expected_rank, &m) in members.iter().enumerate() {
            assert_eq!(bm.rank(m), expected_rank as u32, "rank({m})");
            assert_eq!(bm.select(expected_rank as u32), Some(m));
        }
        assert_eq!(bm.select(members.len() as u32), None);
        assert_eq!(bm.rank(0), 0);
        assert_eq!(Bitmap256::new().rank(255), 0);
        assert_eq!(Bitmap256::full().rank(255), 255);
        assert_eq!(Bitmap256::full().select(255), Some(255));
        // rank counts strictly-below regardless of membership of idx itself.
        assert_eq!(bm.rank(65), 4);
    }

    #[test]
    fn bitmap_rank_matches_naive_random() {
        let mut rng = XorShift(0xDEAD_BEEF_CAFE_F00D);
        for _ in 0..if cfg!(miri) { 5 } else { 200 } {
            let mut bm = Bitmap256::new();
            let mut naive = [false; 256];
            for _ in 0..(if cfg!(miri) { 30 } else { rng.next() % 300 }) {
                let idx = rng.next() as u8;
                bm.set(idx);
                naive[idx as usize] = true;
            }
            let mut below = 0u32;
            let mut expected_next: [Option<u8>; 256] = [None; 256];
            for (idx, &present) in naive.iter().enumerate() {
                assert_eq!(bm.rank(idx as u8), below, "rank({idx})");
                if present {
                    assert_eq!(bm.select(below), Some(idx as u8));
                    below += 1;
                }
            }
            // next_set / prev_set against the naive model.
            let mut next: Option<u8> = None;
            let pairs = expected_next.iter_mut().zip(naive.iter());
            for (idx, (slot, &present)) in pairs.enumerate().rev() {
                if present {
                    next = Some(idx as u8);
                }
                *slot = next;
            }
            let mut prev: Option<u8> = None;
            for (idx, (&present, &exp_next)) in naive.iter().zip(expected_next.iter()).enumerate() {
                if present {
                    prev = Some(idx as u8);
                }
                assert_eq!(bm.prev_set(idx as u8), prev, "prev_set({idx})");
                assert_eq!(bm.next_set(idx as u8), exp_next, "next_set({idx})");
            }
        }
    }

    #[test]
    fn bitmap_subexpanse_rank_matches_naive() {
        let mut rng = XorShift(0x1234_5678_9ABC_DEF1);
        for _ in 0..if cfg!(miri) { 5 } else { 200 } {
            let mut bm = Bitmap256::new();
            let mut naive = [false; 256];
            for _ in 0..(if cfg!(miri) { 30 } else { rng.next() % 300 }) {
                let idx = rng.next() as u8;
                bm.set(idx);
                naive[idx as usize] = true;
            }
            for idx in 0..256usize {
                let base = idx & !31;
                let expected = naive[base..idx].iter().filter(|&&b| b).count() as u32;
                assert_eq!(bm.subexpanse_rank(idx as u8), expected, "idx={idx}");
                if naive[idx] {
                    assert_eq!(
                        bm.test_and_subexpanse_rank(idx as u8),
                        Some(expected as usize),
                        "idx={idx}"
                    );
                } else {
                    assert_eq!(bm.test_and_subexpanse_rank(idx as u8), None, "idx={idx}");
                }
            }
        }
        // Boundary bits of each word/subexpanse.
        let full = Bitmap256::full();
        for idx in [0u8, 31, 32, 63, 64, 95, 96, 127, 128, 255] {
            assert_eq!(full.subexpanse_rank(idx), u32::from(idx) % 32);
            assert_eq!(
                full.test_and_subexpanse_rank(idx),
                Some((u32::from(idx) % 32) as usize)
            );
        }
    }

    #[test]
    fn bitmap_word_parallel_ops_parity() {
        // The set-algebra bitmap-leaf kernels (`and`/`or`/`andnot`/`xor` +
        // `count_and`) must agree bit-for-bit with a per-bit reference across
        // a spread of densities (docs/TESTING.md SIMD/kernel parity rule).
        fn mk(rng: &mut XorShift, density: u32) -> Bitmap256 {
            let mut b = Bitmap256::new();
            for _ in 0..density {
                b.set(rng.next() as u8);
            }
            b
        }
        let mut rng = XorShift(0xA136_5A00_1234_5678);
        for _ in 0..if cfg!(miri) { 20 } else { 2000 } {
            let da = (rng.next() % 257) as u32;
            let a = mk(&mut rng, da);
            let db = (rng.next() % 257) as u32;
            let b = mk(&mut rng, db);
            let mut ex_and = Bitmap256::new();
            let mut ex_or = Bitmap256::new();
            let mut ex_andnot = Bitmap256::new();
            let mut ex_xor = Bitmap256::new();
            let mut n_and = 0u32;
            let mut n_or = 0u32;
            for i in 0..=255u8 {
                let (ta, tb) = (a.test(i), b.test(i));
                if ta && tb {
                    ex_and.set(i);
                    n_and += 1;
                }
                if ta || tb {
                    ex_or.set(i);
                    n_or += 1;
                }
                if ta && !tb {
                    ex_andnot.set(i);
                }
                if ta ^ tb {
                    ex_xor.set(i);
                }
            }
            assert_eq!(a.and(&b), ex_and, "and");
            assert_eq!(a.or(&b), ex_or, "or");
            assert_eq!(a.andnot(&b), ex_andnot, "andnot");
            assert_eq!(a.xor(&b), ex_xor, "xor");
            assert_eq!(a.count_and(&b), n_and, "count_and");
            assert_eq!(a.and(&b).count(), n_and, "count_and vs and.count");
            assert_eq!(a.count_or(&b), n_or, "count_or");
            assert_eq!(a.or(&b).count(), n_or, "count_or vs or.count");
        }
    }

    #[test]
    fn bitmap_navigation_edges() {
        let mut bm = Bitmap256::new();
        assert_eq!(bm.next_set(0), None);
        assert_eq!(bm.prev_set(255), None);
        bm.set(0);
        bm.set(255);
        assert_eq!(bm.next_set(0), Some(0));
        assert_eq!(bm.next_set(1), Some(255));
        assert_eq!(bm.next_set(255), Some(255));
        assert_eq!(bm.prev_set(255), Some(255));
        assert_eq!(bm.prev_set(254), Some(0));
        assert_eq!(bm.prev_set(0), Some(0));
    }

    #[test]
    fn simd_leaf_search_and_lower_bound_parity() {
        let mut rng = XorShift(0xCAFE_BABE_1234_5678);
        for _ in 0..if cfg!(miri) { 100 } else { 10_000 } {
            let mut buf = [0u8; 16];
            for b in &mut buf {
                *b = rng.next() as u8;
            }
            let needle_u8 = rng.next() as u8;
            let len = (rng.next() % 17) as usize;

            // search_16_u8
            // SAFETY: buf is 16 bytes.
            let actual_search = unsafe { search_16_u8(buf.as_ptr(), len, needle_u8) };
            let expected_search = buf[..len.min(16)].iter().position(|&b| b == needle_u8);
            assert_eq!(actual_search, expected_search, "search_16_u8 parity");

            // search_8_u8
            let len_8 = (rng.next() % 9) as usize;
            // SAFETY: buf is at least 8 bytes.
            let actual_search_8 = unsafe { search_8_u8(buf.as_ptr(), len_8, needle_u8) };
            let expected_search_8 = buf[..len_8.min(8)].iter().position(|&b| b == needle_u8);
            assert_eq!(actual_search_8, expected_search_8, "search_8_u8 parity");

            // sorted lower_bound_16_u8
            buf.sort_unstable();
            // SAFETY: buf is 16 bytes.
            let actual_lb = unsafe { lower_bound_16_u8(buf.as_ptr(), len, needle_u8) };
            let expected_lb = buf[..len.min(16)]
                .iter()
                .position(|&b| b >= needle_u8)
                .unwrap_or(len.min(16));
            assert_eq!(actual_lb, expected_lb, "lower_bound_16_u8 parity");

            // sorted lower_bound_8_u8
            // SAFETY: buf is at least 8 bytes sorted.
            let actual_lb_8 = unsafe { lower_bound_8_u8(buf.as_ptr(), len_8, needle_u8) };
            let expected_lb_8 = buf[..len_8.min(8)]
                .iter()
                .position(|&b| b >= needle_u8)
                .unwrap_or(len_8.min(8));
            assert_eq!(actual_lb_8, expected_lb_8, "lower_bound_8_u8 parity");

            // search_8_u16
            let needle_u16 = rng.next() as u16;
            let len_u16 = (rng.next() % 9) as usize;
            // SAFETY: buf is 16 bytes (8 x u16).
            let actual_u16 = unsafe { search_8_u16(buf.as_ptr(), len_u16, needle_u16) };
            let mut expected_u16 = None;
            for i in 0..len_u16.min(8) {
                let val = u16::from_ne_bytes([buf[i * 2], buf[i * 2 + 1]]);
                if val == needle_u16 {
                    expected_u16 = Some(i);
                    break;
                }
            }
            assert_eq!(actual_u16, expected_u16, "search_8_u16 parity");

            // sorted lower_bound_8_u16
            let mut u16_arr = [0u16; 8];
            for i in 0..8 {
                u16_arr[i] = u16::from_ne_bytes([buf[i * 2], buf[i * 2 + 1]]);
            }
            u16_arr.sort_unstable();
            let mut sorted_buf = [0u8; 16];
            for i in 0..8 {
                let bytes = u16_arr[i].to_ne_bytes();
                sorted_buf[i * 2] = bytes[0];
                sorted_buf[i * 2 + 1] = bytes[1];
            }
            // SAFETY: sorted_buf is 16 bytes (8 x u16) sorted.
            let actual_lb_u16 =
                unsafe { lower_bound_8_u16(sorted_buf.as_ptr(), len_u16, needle_u16) };
            let expected_lb_u16 = u16_arr[..len_u16.min(8)]
                .iter()
                .position(|&v| v >= needle_u16)
                .unwrap_or(len_u16.min(8));
            assert_eq!(actual_lb_u16, expected_lb_u16, "lower_bound_8_u16 parity");

            // search_4_u32
            let needle_u32 = rng.next() as u32;
            let len_u32 = (rng.next() % 5) as usize;
            // SAFETY: buf is 16 bytes (4 x u32).
            let actual_u32 = unsafe { search_4_u32(buf.as_ptr(), len_u32, needle_u32) };
            let mut expected_u32 = None;
            for i in 0..len_u32.min(4) {
                let val = u32::from_ne_bytes([
                    buf[i * 4],
                    buf[i * 4 + 1],
                    buf[i * 4 + 2],
                    buf[i * 4 + 3],
                ]);
                if val == needle_u32 {
                    expected_u32 = Some(i);
                    break;
                }
            }
            assert_eq!(actual_u32, expected_u32, "search_4_u32 parity");

            // sorted lower_bound_4_u32
            let mut u32_arr = [0u32; 4];
            for i in 0..4 {
                u32_arr[i] = u32::from_ne_bytes([
                    buf[i * 4],
                    buf[i * 4 + 1],
                    buf[i * 4 + 2],
                    buf[i * 4 + 3],
                ]);
            }
            u32_arr.sort_unstable();
            let mut sorted_buf_32 = [0u8; 16];
            for i in 0..4 {
                let bytes = u32_arr[i].to_ne_bytes();
                sorted_buf_32[i * 4] = bytes[0];
                sorted_buf_32[i * 4 + 1] = bytes[1];
                sorted_buf_32[i * 4 + 2] = bytes[2];
                sorted_buf_32[i * 4 + 3] = bytes[3];
            }
            // SAFETY: sorted_buf_32 is 16 bytes (4 x u32) sorted.
            let actual_lb_u32 =
                unsafe { lower_bound_4_u32(sorted_buf_32.as_ptr(), len_u32, needle_u32) };
            let expected_lb_u32 = u32_arr[..len_u32.min(4)]
                .iter()
                .position(|&v| v >= needle_u32)
                .unwrap_or(len_u32.min(4));
            assert_eq!(actual_lb_u32, expected_lb_u32, "lower_bound_4_u32 parity");
        }
    }

    #[test]
    fn select_lut_exact() {
        for (byte, lut_entry) in SELECT_LUT.iter().enumerate() {
            let mut bits = Vec::new();
            for bit in 0..8u8 {
                if (byte & (1 << bit)) != 0 {
                    bits.push(bit);
                }
            }
            for (rank, &expected_bit) in bits.iter().enumerate() {
                assert_eq!(
                    lut_entry[rank], expected_bit,
                    "byte {byte:#04x}, rank {rank}"
                );
            }
        }
    }

    #[test]
    fn select_parity_exhaustive() {
        let mut rng = XorShift(0xFEEDBEEF_12345678);

        let mut test_bitmaps = Vec::new();
        // 1. Empty
        test_bitmaps.push(Bitmap256::new());
        // 2. Full
        test_bitmaps.push(Bitmap256::full());
        // 3. Singletons
        for bit in 0..256u16 {
            let mut b = Bitmap256::new();
            b.set(bit as u8);
            test_bitmaps.push(b);
        }
        // 4. Random densities
        let count = if cfg!(miri) { 20 } else { 2000 };
        for _ in 0..count {
            let mut b = Bitmap256::new();
            let pop = (rng.next() % 257) as usize;
            for _ in 0..pop {
                b.set((rng.next() & 0xFF) as u8);
            }
            test_bitmaps.push(b);
        }

        for bm in &test_bitmaps {
            let members: Vec<u8> = (0..=255u8).filter(|&i| bm.test(i)).collect();
            let pop = members.len() as u32;

            for rank in 0..pop {
                let expected = members[rank as usize];
                let portable = bm.select_portable(rank);
                let dispatched = bm.select(rank);

                assert_eq!(
                    portable,
                    Some(expected),
                    "portable select mismatch at rank {rank}"
                );
                assert_eq!(
                    dispatched,
                    Some(expected),
                    "dispatched select mismatch at rank {rank}"
                );
            }

            // Beyond population -> None
            assert_eq!(bm.select_portable(pop), None);
            assert_eq!(bm.select(pop), None);
            assert_eq!(bm.select_portable(pop + 10), None);
            assert_eq!(bm.select(pop + 10), None);

            // Rank / select round trip
            for &m in &members {
                let r = bm.rank(m);
                assert_eq!(bm.select(r), Some(m), "round-trip rank->select for bit {m}");
            }
        }
    }
}
