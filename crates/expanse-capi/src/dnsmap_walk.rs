//! Ordered traversal and `clear` for `expanse_dnsmap_t`.
//!
//! [`expanse_dnsmap_first_name`] and [`expanse_dnsmap_successor_name`] walk
//! the map in canonical order (RFC 4034 §6.1) with no state but the last name
//! seen, which the caller holds in its own buffer: each call is a lookup from
//! the root, so the caller may insert and remove between calls. There is no
//! cursor object and no library-owned name buffer (AGENTS.md §2.4): every
//! decoded name is written into a caller-owned buffer of
//! `EXPANSE_DNS_WIRE_NAME_MAX` bytes.
//!
//! Kept apart from [`crate::dnsmap`] so this surface is one unit to revert.

use crate::dnsmap::name;
use crate::modern::put;
use core::ffi::c_void;
use expanse_trie::dns::{ExpanseDnsMap, WIRE_NAME_MAX};

/// The first stored name in canonical order (the root, when it is stored).
///
/// On true, the name's wire form is at the front of `name_out`, its length
/// in `*name_len_out` and its value in `*value_out`, ASCII letters in lower
/// case. False, with nothing written, on an empty map, a null handle or a
/// null `name_out`.
///
/// # Safety
///
/// `map` null or live; `name_out` null or writable for
/// `EXPANSE_DNS_WIRE_NAME_MAX` (255) bytes, whatever the length of the name
/// found; `name_len_out` and `value_out` each null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn expanse_dnsmap_first_name(
    map: *const ExpanseDnsMap,
    name_out: *mut u8,
    name_len_out: *mut usize,
    value_out: *mut u64,
) -> bool {
    // SAFETY: forwarded C contract; `name_out` is writable for
    // `WIRE_NAME_MAX` bytes and `u8` has no alignment or validity
    // requirement, so it is a valid `&mut [u8; WIRE_NAME_MAX]`.
    unsafe {
        let (Some(m), Some(out)) = (
            map.as_ref(),
            name_out.cast::<[u8; WIRE_NAME_MAX]>().as_mut(),
        ) else {
            return false;
        };
        let Some((found, v)) = m.first_name(out) else {
            return false;
        };
        put(name_len_out, found);
        put(value_out, v);
        true
    }
}

/// The least stored name strictly after `name[..len]` in canonical order.
///
/// `name` need not be stored. On true, the successor's wire form is at the
/// front of `name_out`, its length in `*name_len_out` and its value in
/// `*value_out`, ASCII letters in lower case. False, with nothing written,
/// when no stored name sorts after `name`, when `name` is not a wire name,
/// or when the handle or `name_out` is null.
///
/// A walk starts at [`expanse_dnsmap_first_name`] and passes each name found
/// back as the next `name`; `name` and `name_out` may not overlap, so a walk
/// alternates two buffers or copies between calls.
///
/// # Safety
///
/// `map` null or live; `name` readable for `len` bytes (null only when
/// `len == 0`); `name_out` null or writable for `EXPANSE_DNS_WIRE_NAME_MAX`
/// (255) bytes; `name_len_out` and `value_out` each null or writable.
/// `name_out` may not overlap `name`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn expanse_dnsmap_successor_name(
    map: *const ExpanseDnsMap,
    name: *const c_void,
    len: usize,
    name_out: *mut u8,
    name_len_out: *mut usize,
    value_out: *mut u64,
) -> bool {
    // SAFETY: forwarded C contract, as in `expanse_dnsmap_first_name`; the
    // caller guarantees `name` and `name_out` do not overlap, so the shared
    // and the unique borrow are disjoint.
    unsafe {
        let (Some(m), Some(n), Some(out)) = (
            map.as_ref(),
            self::name(name, len),
            name_out.cast::<[u8; WIRE_NAME_MAX]>().as_mut(),
        ) else {
            return false;
        };
        let Some((found, v)) = m.successor_name(n, out) else {
            return false;
        };
        put(name_len_out, found);
        put(value_out, v);
        true
    }
}

/// Removes every name. The map's blocks and kept pages go back to the
/// system allocator, so `_mem_used` reads 0 afterwards; the handle stays
/// live and takes inserts as a new map does. Null is a no-op.
///
/// # Safety
///
/// `map` must be null or a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn expanse_dnsmap_clear(map: *mut ExpanseDnsMap) {
    // An explicit null test, not `as_mut`: it is the form static analysis
    // recognises as a guard on the handle the engine then writes through.
    if map.is_null() {
        return;
    }
    // SAFETY: `map` is non-null, so live per the C contract.
    unsafe { (*map).clear() };
}
