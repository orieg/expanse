//! Native Node.js / Bun / Deno N-API bindings for Expanse modern Judy arrays.
//!
//! Provides high-performance, cache-line-tuned Judy arrays, string/byte maps,
//! blob maps with inline value packing and slab arenas, and OCC concurrent structures.

#![allow(missing_docs)]

pub mod blobmap;
pub mod bytesmap;
pub mod common;
pub mod dnsmap;
pub mod map;
pub mod ordered_bytesmap;
pub mod set;
pub mod strmap;
pub mod sync;
pub mod sync_maps;

pub use blobmap::ExpanseBlobMap;
pub use bytesmap::ExpanseBytesMap;
pub use common::{
    BlobMetaResult, BytesMapEntry, CompactionStatsResult, DnsEncloserResult, DnsMapEntry, MapEntry,
    StrMapEntry,
};
pub use dnsmap::ExpanseDnsMap;
pub use map::ExpanseMap;
pub use ordered_bytesmap::ExpanseOrderedBytesMap;
pub use set::ExpanseSet;
pub use strmap::ExpanseStrMap;
pub use sync::{SyncExpanseMap, SyncExpanseSet};
pub use sync_maps::{
    SyncExpanseBlobMap, SyncExpanseBytesMap, SyncExpanseOrderedBytesMap, SyncExpanseStrMap,
};

// abi-parity: expanse_version
/// Returns the Expanse library version string.
#[napi_derive::napi]
pub fn expanse_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}
