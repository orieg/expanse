//! The modern `expanse_dnsmap_*` C API exports.
//!
//! C ABI over [`ExpanseDnsMap`]: a map from domain names in wire form to
//! `u64` values, with the two ordered reads a name server needs, the closest
//! encloser of a name and its predecessor in canonical order (RFC 4034 §6.1).
//!
//! A name is passed as `(pointer, length)`: an absolute, uncompressed wire
//! name, its root label included. Lookups treat a byte string that is not a
//! wire name as a name the map does not hold; only
//! [`expanse_dnsmap_insert`] reports why it is not one.

#[cfg(not(feature = "std"))]
use crate::core_alloc::boxed::Box;
use crate::modern::put;
use core::ffi::c_void;
use expanse_trie::dns::{ExpanseDnsMap, WIRE_NAME_MAX, WireNameError};

/// Status returned by [`expanse_dnsmap_insert`]. ABI: a C `enum` (int).
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ExpanseDnsInsertStatus {
    /// The name was absent and is now stored.
    Inserted = 0,
    /// The name was present; its value was replaced and the old one written
    /// through `old_out`.
    Replaced = 1,
    /// Not a wire name: empty, or it does not end at its root label. Nothing
    /// stored.
    Truncated = 2,
    /// Not a wire name: a length octet above 63 (a compression pointer or a
    /// reserved label type). Nothing stored.
    BadLabel = 3,
    /// Not a wire name: longer than 255 octets. Nothing stored.
    TooLong = 4,
    /// Null handle, unreadable name argument, or a name the engine refuses
    /// for a reason this header does not name. Nothing stored.
    Invalid = 5,
}

/// Reads a `(pointer, length)` wire-name argument. A null pointer is legal
/// only with a zero length, which is not a wire name and is judged as one.
#[inline]
pub(crate) unsafe fn name<'a>(name: *const c_void, len: usize) -> Option<&'a [u8]> {
    if len > (isize::MAX as usize) {
        return None;
    }
    if name.is_null() {
        return (len == 0).then_some(&[]);
    }
    // SAFETY: caller guarantees `len` readable bytes at `name`; len <= isize::MAX.
    Some(unsafe { core::slice::from_raw_parts(name.cast::<u8>(), len) })
}

/// Creates an empty DNS name map.
#[unsafe(no_mangle)]
pub extern "C" fn expanse_dnsmap_new() -> *mut ExpanseDnsMap {
    Box::into_raw(Box::new(ExpanseDnsMap::new()))
}

/// Frees a DNS name map and everything in it. Null is a no-op.
///
/// # Safety
///
/// `map` must come from [`expanse_dnsmap_new`] and not be used after.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn expanse_dnsmap_free(map: *mut ExpanseDnsMap) {
    if !map.is_null() {
        // SAFETY: handle from `expanse_dnsmap_new` per contract.
        drop(unsafe { Box::from_raw(map) });
    }
}

/// Number of names in the map (0 for a null handle).
///
/// # Safety
///
/// `map` must be null or a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn expanse_dnsmap_len(map: *const ExpanseDnsMap) -> u64 {
    // SAFETY: null or live handle per contract.
    unsafe { map.as_ref() }.map_or(0, ExpanseDnsMap::len)
}

/// Heap bytes the map's nodes and blocks hold (0 for a null handle).
///
/// # Safety
///
/// `map` must be null or a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn expanse_dnsmap_mem_used(map: *const ExpanseDnsMap) -> usize {
    // SAFETY: null or live handle per contract.
    unsafe { map.as_ref() }.map_or(0, ExpanseDnsMap::mem_used)
}

/// Returns to the system allocator every page and block of the map that
/// holds nothing live, and reports the bytes given back (0 for a null
/// handle). `_mem_used` is unchanged and nothing moves.
///
/// # Safety
///
/// `map` must be null or a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn expanse_dnsmap_shrink_to_fit(map: *mut ExpanseDnsMap) -> usize {
    // SAFETY: null or live handle per contract.
    unsafe { map.as_mut() }.map_or(0, ExpanseDnsMap::shrink_to_fit)
}

/// Stores `value` under the wire name `name[..len]`.
///
/// Returns `Inserted` for a new name and `Replaced` for a present one, whose
/// old value is then written through `old_out` (if non-null). Every other
/// status means nothing was stored.
///
/// # Safety
///
/// `map` null or live; `name` readable for `len` bytes (null only when
/// `len == 0`); `old_out` null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn expanse_dnsmap_insert(
    map: *mut ExpanseDnsMap,
    name: *const c_void,
    len: usize,
    value: u64,
    old_out: *mut u64,
) -> ExpanseDnsInsertStatus {
    // An explicit null test, not `as_mut`: it is the form static analysis
    // recognises as a guard on the handle the engine then writes through.
    if map.is_null() {
        return ExpanseDnsInsertStatus::Invalid;
    }
    // SAFETY: `map` is non-null, so live per the C contract; the rest of the
    // contract is forwarded.
    unsafe {
        let m = &mut *map;
        let Some(n) = self::name(name, len) else {
            return ExpanseDnsInsertStatus::Invalid;
        };
        match m.insert(n, value) {
            Ok(None) => ExpanseDnsInsertStatus::Inserted,
            Ok(Some(old)) => {
                put(old_out, old);
                ExpanseDnsInsertStatus::Replaced
            }
            Err(WireNameError::Truncated) => ExpanseDnsInsertStatus::Truncated,
            Err(WireNameError::BadLabel) => ExpanseDnsInsertStatus::BadLabel,
            Err(WireNameError::TooLong) => ExpanseDnsInsertStatus::TooLong,
            // `WireNameError` is `#[non_exhaustive]`.
            Err(_) => ExpanseDnsInsertStatus::Invalid,
        }
    }
}

/// Reads the value stored under `name[..len]` into `value_out`; false if the
/// name is absent or is not a wire name. A null `value_out` makes this a
/// membership test.
///
/// # Safety
///
/// `map` null or live; `name` readable for `len` bytes (null only when
/// `len == 0`); `value_out` null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn expanse_dnsmap_get(
    map: *const ExpanseDnsMap,
    name: *const c_void,
    len: usize,
    value_out: *mut u64,
) -> bool {
    // SAFETY: forwarded C contract.
    unsafe {
        let (Some(m), Some(n)) = (map.as_ref(), self::name(name, len)) else {
            return false;
        };
        let Some(v) = m.get(n) else {
            return false;
        };
        put(value_out, v);
        true
    }
}

/// Removes `name[..len]`, writing its value through `old_out` (if non-null);
/// false if the name is absent or is not a wire name.
///
/// # Safety
///
/// Same contract as [`expanse_dnsmap_get`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn expanse_dnsmap_remove(
    map: *mut ExpanseDnsMap,
    name: *const c_void,
    len: usize,
    old_out: *mut u64,
) -> bool {
    // An explicit null test, as in `expanse_dnsmap_insert`.
    if map.is_null() {
        return false;
    }
    // SAFETY: `map` is non-null, so live per the C contract; the rest of the
    // contract is forwarded.
    unsafe {
        let m = &mut *map;
        let Some(n) = self::name(name, len) else {
            return false;
        };
        let Some(v) = m.remove(n) else {
            return false;
        };
        put(old_out, v);
        true
    }
}

/// The closest stored ancestor of `name[..len]`, the name itself included.
///
/// On true, `*offset_out` is where the ancestor's wire name starts inside
/// `name` (0 is an exact match) and `*value_out` its value. False when no
/// ancestor is stored or `name` is not a wire name; nothing is written.
///
/// # Safety
///
/// `map` null or live; `name` readable for `len` bytes (null only when
/// `len == 0`); `offset_out` and `value_out` each null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn expanse_dnsmap_closest_encloser(
    map: *const ExpanseDnsMap,
    name: *const c_void,
    len: usize,
    offset_out: *mut usize,
    value_out: *mut u64,
) -> bool {
    // SAFETY: forwarded C contract.
    unsafe {
        let (Some(m), Some(n)) = (map.as_ref(), self::name(name, len)) else {
            return false;
        };
        let Some((offset, v)) = m.closest_encloser(n) else {
            return false;
        };
        put(offset_out, offset);
        put(value_out, v);
        true
    }
}

/// The value of the greatest stored name at or before `name[..len]` in
/// canonical order (RFC 4034 §6.1), the name itself included. False when no
/// stored name sorts at or before it, or `name` is not a wire name.
///
/// # Safety
///
/// Same contract as [`expanse_dnsmap_get`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn expanse_dnsmap_predecessor(
    map: *const ExpanseDnsMap,
    name: *const c_void,
    len: usize,
    value_out: *mut u64,
) -> bool {
    // SAFETY: forwarded C contract.
    unsafe {
        let (Some(m), Some(n)) = (map.as_ref(), self::name(name, len)) else {
            return false;
        };
        let Some(v) = m.predecessor(n) else {
            return false;
        };
        put(value_out, v);
        true
    }
}

/// [`expanse_dnsmap_predecessor`] with the name it found.
///
/// On true, the predecessor's wire name is at the front of `name_out`, its
/// length in `*name_len_out` and its value in `*value_out`. The name is in
/// the canonical form the map stores, ASCII letters in lower case, whatever
/// case it was inserted in. Only `name_out[..*name_len_out]` means anything
/// afterwards. False, with nothing written, when no stored name sorts at or
/// before `name`, when `name` is not a wire name, or when `name_out` is null.
///
/// # Safety
///
/// `map` null or live; `name` readable for `len` bytes (null only when
/// `len == 0`); `name_out` null or writable for `EXPANSE_DNS_WIRE_NAME_MAX`
/// (255) bytes, whatever the length of the name found; `name_len_out` and
/// `value_out` each null or writable. `name_out` may not overlap `name`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn expanse_dnsmap_predecessor_name(
    map: *const ExpanseDnsMap,
    name: *const c_void,
    len: usize,
    name_out: *mut u8,
    name_len_out: *mut usize,
    value_out: *mut u64,
) -> bool {
    // SAFETY: forwarded C contract; `name_out` is writable for
    // `WIRE_NAME_MAX` bytes and `u8` has no alignment or validity
    // requirement, so it is a valid `&mut [u8; WIRE_NAME_MAX]`.
    unsafe {
        let (Some(m), Some(n), Some(out)) = (
            map.as_ref(),
            self::name(name, len),
            name_out.cast::<[u8; WIRE_NAME_MAX]>().as_mut(),
        ) else {
            return false;
        };
        let Some((found, v)) = m.predecessor_name(n, out) else {
            return false;
        };
        put(name_len_out, found);
        put(value_out, v);
        true
    }
}
