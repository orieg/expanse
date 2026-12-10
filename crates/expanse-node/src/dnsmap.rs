//! Node.js / Bun / Deno N-API binding for ExpanseDnsMap (DNS wire-name map, C ABI: `expanse_dnsmap_*`).
//!
//! Names are passed as `Buffer` or `Uint8Array` holding an absolute, uncompressed wire name,
//! root label included (`\x03www\x07example\x03com\x00`). Strings are refused because text has no
//! single wire form.

use crate::common::{
    DnsEncloserResult, DnsMapEntry, KeyInput, WireNameInput, key_to_u64, wire_name_to_slice,
};
use expanse_trie::dns::{ExpanseDnsMap as InnerDnsMap, WIRE_NAME_MAX};
use napi::bindgen_prelude::*;
use napi_derive::napi;

// abi-parity: expanse_dnsmap_free
/// A map from domain names in uncompressed DNS wire form to 64-bit unsigned integers.
///
/// ASCII letters are folded so lookups ignore case, and names are ordered canonically
/// (RFC 4034 section 6.1). Supports exact point ops plus `closestEncloser`, `predecessor`,
/// and `predecessorName`.
#[napi]
pub struct ExpanseDnsMap {
    pub(crate) inner: InnerDnsMap,
}

#[napi]
impl ExpanseDnsMap {
    // abi-parity: expanse_dnsmap_new
    /// Creates an empty DNS wire-name map.
    #[napi(constructor)]
    pub fn new() -> Self {
        Self {
            inner: InnerDnsMap::new(),
        }
    }

    // abi-parity: expanse_dnsmap_len
    /// Number of names stored in the map.
    #[napi]
    pub fn size(&self) -> BigInt {
        BigInt::from(self.inner.len())
    }

    /// Returns `true` if the map holds no names.
    #[napi]
    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    /// Membership test `has(name)`. A byte sequence that is not a wire name is in no map.
    #[napi]
    pub fn has(&self, name: WireNameInput) -> bool {
        let bytes = wire_name_to_slice(&name);
        self.inner.get(bytes).is_some()
    }

    // abi-parity: expanse_dnsmap_insert
    /// Stores `value` under `name`; returns the previous value as BigInt if replaced, or `null`.
    ///
    /// Throws an `Error` without mutating the map when `name` is not an absolute, uncompressed
    /// wire name (empty or missing the root label, a label length above 63, or > 255 octets).
    #[napi]
    pub fn set(&mut self, name: WireNameInput, value: KeyInput) -> Result<Option<BigInt>> {
        let bytes = wire_name_to_slice(&name);
        let v = key_to_u64(value)?;
        self.inner
            .insert(bytes, v)
            .map(|old| old.map(BigInt::from))
            .map_err(|e| Error::new(Status::InvalidArg, format!("not a DNS wire name: {e}")))
    }

    // abi-parity: expanse_dnsmap_get
    /// Retrieves the value stored under `name`, or `null` if absent (or not a wire name).
    #[napi]
    pub fn get(&self, name: WireNameInput) -> Option<BigInt> {
        let bytes = wire_name_to_slice(&name);
        self.inner.get(bytes).map(BigInt::from)
    }

    // abi-parity: expanse_dnsmap_remove
    /// Removes `name` from the map. Returns the removed value as BigInt, or `null` if absent.
    #[napi]
    pub fn remove(&mut self, name: WireNameInput) -> Option<BigInt> {
        let bytes = wire_name_to_slice(&name);
        self.inner.remove(bytes).map(BigInt::from)
    }

    /// Deletes `name` from the map. Returns `true` if present and removed, `false` otherwise.
    #[napi]
    pub fn delete(&mut self, name: WireNameInput) -> bool {
        let bytes = wire_name_to_slice(&name);
        self.inner.remove(bytes).is_some()
    }

    // abi-parity: expanse_dnsmap_mem_used
    /// Heap bytes held by the map's nodes and blocks.
    #[napi]
    pub fn mem_used(&self) -> BigInt {
        BigInt::from(self.inner.mem_used() as u64)
    }

    // abi-parity: expanse_dnsmap_shrink_to_fit
    /// Releases pages holding nothing live to the allocator and returns the bytes released.
    #[napi]
    pub fn shrink_to_fit(&mut self) -> BigInt {
        BigInt::from(self.inner.shrink_to_fit() as u64)
    }

    // abi-parity: expanse_dnsmap_closest_encloser
    /// Closest stored ancestor of `name` (including `name` itself), or `null` if none.
    ///
    /// `name.subarray(result.offset)` is the ancestor's wire name (`offset === 0` is an exact match).
    #[napi]
    pub fn closest_encloser(&self, name: WireNameInput) -> Option<DnsEncloserResult> {
        let bytes = wire_name_to_slice(&name);
        self.inner
            .closest_encloser(bytes)
            .map(|(offset, value)| DnsEncloserResult {
                offset: offset as u32,
                value: BigInt::from(value),
            })
    }

    // abi-parity: expanse_dnsmap_predecessor
    /// Value of the greatest stored name at or before `name` in canonical order, or `null`.
    #[napi]
    pub fn predecessor(&self, name: WireNameInput) -> Option<BigInt> {
        let bytes = wire_name_to_slice(&name);
        self.inner.predecessor(bytes).map(BigInt::from)
    }

    // abi-parity: expanse_dnsmap_predecessor_name
    /// Greatest stored name at or before `name` in canonical order (returned in lower case)
    /// along with its value, or `null` when no stored name sorts at or before `name`.
    #[napi]
    pub fn predecessor_name(&self, name: WireNameInput) -> Option<DnsMapEntry> {
        let bytes = wire_name_to_slice(&name);
        let mut out = [0u8; WIRE_NAME_MAX];
        self.inner
            .predecessor_name(bytes, &mut out)
            .map(|(len, value)| DnsMapEntry {
                name: Buffer::from(&out[..len]),
                value: BigInt::from(value),
            })
    }

    // abi-parity: expanse_dnsmap_first_name
    /// First stored name in canonical order (returned in lower case) with its value, or `null`
    /// on an empty map. With `successorName` it walks the map holding only the last name seen.
    #[napi]
    pub fn first_name(&self) -> Option<DnsMapEntry> {
        let mut out = [0u8; WIRE_NAME_MAX];
        self.inner
            .first_name(&mut out)
            .map(|(len, value)| DnsMapEntry {
                name: Buffer::from(&out[..len]),
                value: BigInt::from(value),
            })
    }

    // abi-parity: expanse_dnsmap_successor_name
    /// Least stored name strictly after `name` in canonical order (returned in lower case) with
    /// its value, or `null` when none is after it or `name` is not a wire name. `name` need not
    /// be stored, so the map may change between calls of a walk.
    #[napi]
    pub fn successor_name(&self, name: WireNameInput) -> Option<DnsMapEntry> {
        let bytes = wire_name_to_slice(&name);
        let mut out = [0u8; WIRE_NAME_MAX];
        self.inner
            .successor_name(bytes, &mut out)
            .map(|(len, value)| DnsMapEntry {
                name: Buffer::from(&out[..len]),
                value: BigInt::from(value),
            })
    }

    // abi-parity: expanse_dnsmap_clear
    /// Removes every name and gives the map's memory back; `memUsed()` reads `0n` afterwards.
    #[napi]
    pub fn clear(&mut self) {
        self.inner.clear();
    }
}

impl Default for ExpanseDnsMap {
    fn default() -> Self {
        Self::new()
    }
}
