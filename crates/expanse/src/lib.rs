//! # Expanse — clean-room Judy arrays for modern hardware
//!
//! Judy arrays (invented by Doug Baskins at Hewlett-Packard) are sparse,
//! dynamic associative data structures built as 256-ary digital tries that
//! partition keys by **expanse** (decoding keys byte by byte over fixed
//! digit ranges) rather than by population like comparison-based trees —
//! the defining term this project is named after. The original C
//! implementation (Judy IV, ~2002) achieves its speed through adaptive node
//! compression: linear, bitmap, and uncompressed branches; linear and
//! bitmap leaves; and keys stored immediately inside pointers.
//!
//! This crate is a **clean-room reimplementation**: no code from the LGPL
//! C library has been consulted or ported. The design derives from published
//! algorithm descriptions and modernizes the 2002 architecture for current
//! hardware:
//!
//! - node geometries sized to **64-byte cache lines** (the original assumed
//!   128-byte lines);
//! - hardware `popcnt`/`tzcnt` and SIMD byte scanning instead of SWAR bit
//!   hacks and unrolled scalar loops;
//! - no upper-bit pointer stealing: the tag byte and the
//!   population/decode field live in word 1 of the
//!   16-byte `Edge`, so word 0 keeps the raw untruncated 64-bit pointer
//!   (correct under 57-bit LA57 and 52-bit ARM64 LVA);
//! - a modern allocation strategy instead of the custom 2001 chunk allocator;
//! - optimistic concurrency control for optimistic reads.
//!
//! The classic C `Judy.h` API (`Judy1*`, `JudyL*`, `JudySL*`) is provided as
//! a drop-in binary-compatible layer by the sibling `expanse-capi` crate
//! (`libexpanse`); this crate holds the core implementation and the native
//! Rust API (`ExpanseSet`, `ExpanseMap`, `ExpanseStrMap`, `ExpanseBytesMap`, `ExpanseOrderedBytesMap`).
#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc as core_alloc;

#[cfg(not(any(target_pointer_width = "64", target_pointer_width = "32")))]
compile_error!("expanse supports 64-bit and 32-bit targets");

#[cfg(feature = "ablation-striped-freelist")]
compile_error!(
    "ablation-striped-freelist is deprecated; per-stripe freelists are now the production default. \
     To measure unstriped freelists, use ablation-unstriped-freelist."
);

#[cfg(feature = "ablation-sharded-alloc")]
compile_error!(
    "ablation-sharded-alloc is retired; sharded allocator accounting counters are now the \
     production default. To measure the shared counters they replaced, use \
     ablation-unsharded-alloc."
);

#[cfg(feature = "lock-padded")]
compile_error!(
    "lock-padded is retired; the writer mutex, writer gate, tree population counter and version \
     word are on their own cache lines by default. To measure the packed layout, use \
     ablation-unpadded-lock."
);

#[cfg(feature = "ablation-striped-epoch")]
compile_error!(
    "ablation-striped-epoch is retired; striped epoch bins are the production default. It was \
     previously a no-op alias, which compared the default with itself. To measure multi-writer \
     scaling on the default build, use the writer_scaling suite."
);

#[cfg(feature = "ablation-unlocked-plain-acct")]
compile_error!(
    "ablation-unlocked-plain-acct is retired (Refs #1679): a plain tree's accounting updates are \
     unlocked by default. To measure the locked updates they replaced, use \
     ablation-locked-plain-acct."
);

#[cfg(feature = "packed-suffix")]
compile_error!(
    "packed-suffix has been promoted to the default (Refs #1586, concurrency METHODOLOGY §47): \
     string suffix leaves are NodeAlloc blocks in every build. Use ablation-unpacked-suffix to \
     restore one global allocation per suffix."
);

#[cfg(feature = "ablation-blob-writer-arenas")]
compile_error!(
    "ablation-blob-writer-arenas has been promoted to the default architecture (Refs #929); \
     use ablation-blob-shared-arena to restore the shared-arena path."
);

#[cfg(all(
    feature = "ablation-blob-shared-arena",
    feature = "ablation-blob-serial-writers"
))]
compile_error!(
    "ablation-blob-shared-arena changes the blob wrapper's optimistic insert path, which \
     ablation-blob-serial-writers removes; the combination would measure the serial path alone. \
     Enable one of the two."
);

#[cfg(target_pointer_width = "64")]
mod algebra;
#[cfg(target_pointer_width = "64")]
mod algebra_build;
#[cfg(target_pointer_width = "64")]
pub mod alloc;
#[cfg(target_pointer_width = "64")]
pub mod bits;
#[cfg(target_pointer_width = "64")]
pub mod blobmap;
#[cfg(target_pointer_width = "64")]
pub mod bytesmap;
#[cfg(all(target_pointer_width = "64", feature = "layout-census"))]
pub mod census;
#[cfg(target_pointer_width = "64")]
pub mod codec;
mod common;
#[cfg(target_pointer_width = "64")]
pub mod cursor;
#[cfg(target_pointer_width = "64")]
pub mod domain;
#[cfg(target_pointer_width = "64")]
mod gap;
#[cfg(target_pointer_width = "64")]
pub mod get;
#[cfg(target_pointer_width = "64")]
pub mod iter;
#[cfg(target_pointer_width = "64")]
pub mod leaf;
#[cfg(target_pointer_width = "64")]
pub mod map;
#[cfg(target_pointer_width = "64")]
pub mod mutate;
#[cfg(target_pointer_width = "64")]
mod mutate_map;
#[cfg(target_pointer_width = "64")]
mod nav;
#[cfg(target_pointer_width = "64")]
pub mod node;
#[cfg(target_pointer_width = "64")]
pub mod occ;
#[cfg(target_pointer_width = "64")]
pub mod occ_stats;
// `ordered_bytesmap` wraps `strmap::ExpanseStrMap`, which is restricted to
// 64-bit targets (`pub mod strmap;` below). It will expand to 32-bit targets if/when
// `strmap32` is introduced.
#[cfg(target_pointer_width = "64")]
pub mod dns;
#[cfg(target_pointer_width = "64")]
mod dns_trie;
#[cfg(target_pointer_width = "64")]
pub mod ordered_bytesmap;
#[cfg(target_pointer_width = "64")]
pub mod set;
#[cfg(target_pointer_width = "64")]
pub mod short_bytesmap;
#[cfg(target_pointer_width = "64")]
pub mod slot;
#[cfg(target_pointer_width = "64")]
pub mod strmap;
#[cfg(all(target_pointer_width = "64", feature = "std"))]
pub mod sync;
#[cfg(all(target_pointer_width = "64", feature = "std"))]
pub mod sync_cursor;
#[cfg(all(target_pointer_width = "64", feature = "std"))]
mod sync_nav;
#[cfg(all(target_pointer_width = "64", feature = "std"))]
pub mod sync_str_cursor;
#[cfg(target_pointer_width = "64")]
pub mod types;
#[cfg(target_pointer_width = "64")]
pub mod validate;

pub mod blobmap32;
pub mod cursor32;
pub mod map32;
pub mod node32;
pub mod occ32;
pub mod set32;
pub mod slot32;
pub mod sync32;
mod trie32;
pub mod types32;

#[cfg(target_pointer_width = "64")]
pub use blobmap::{BlobArena, BlobView, ExpanseBlobMap};
#[cfg(target_pointer_width = "64")]
pub use cursor::{MapCursor, MapRangeCursor, SetCursor};
#[cfg(target_pointer_width = "64")]
pub use dns::ExpanseDnsMap;
#[cfg(target_pointer_width = "64")]
pub use domain::{
    DomainError, DomainMismatch, DomainOrdinal, DomainSet, ExpanseDomainDict, ResolveIter,
};
#[cfg(target_pointer_width = "64")]
pub use map::ExpanseMap;
#[cfg(target_pointer_width = "64")]
pub use ordered_bytesmap::ExpanseOrderedBytesMap;
#[cfg(target_pointer_width = "64")]
pub use set::ExpanseSet;
#[cfg(target_pointer_width = "64")]
pub use slot::{SlotTag, ValueSlot};

#[cfg(target_pointer_width = "32")]
pub use blobmap32::ExpanseBlobMap32 as ExpanseBlobMap;
#[cfg(target_pointer_width = "32")]
pub use cursor32::{
    MapCursor32 as MapCursor, MapRangeCursor32 as MapRangeCursor, SetCursor32 as SetCursor,
};
#[cfg(target_pointer_width = "32")]
pub use map32::ExpanseMap32 as ExpanseMap;
#[cfg(target_pointer_width = "32")]
pub use set32::ExpanseSet32 as ExpanseSet;
#[cfg(target_pointer_width = "32")]
pub use slot32::ValueSlot32 as ValueSlot;

pub use blobmap32::{BlobMap32Error, BlobView32, ExpanseBlobMap32};
pub use cursor32::{MapCursor32, MapRangeCursor32, SetCursor32};
pub use map32::ExpanseMap32;
pub use occ32::SeqVersion32;
pub use set32::ExpanseSet32;
pub use slot32::{SlotTag32, ValueSlot32};
pub use sync32::{SyncExpanseMap32, SyncExpanseSet32};
pub use types32::{Edge32, Key32, Tag32, Value32};
