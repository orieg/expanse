//! The trie under [`ExpanseDnsMap`](crate::dns::ExpanseDnsMap).
//!
//! A digital trie over the stored key, eight bytes a level, as
//! [`ExpanseStrMap`](crate::strmap::ExpanseStrMap) is: a node is a word-map
//! core keyed by the key's next 8-byte chunk, packed big-endian, so the word
//! map's numeric order is the keys' byte order. All nodes and blocks come
//! from one [`NodeAlloc`]. It differs from the string map in what a chunk
//! leads to:
//!
//! - **A terminal entry.** A key with fewer than eight bytes left is stored
//!   under its zero-padded last chunk and the entry's word is the value.
//!   Keys hold no `0x00`, so a chunk is terminal exactly when its low byte
//!   is zero.
//! - **A leaf block.** The keys that share a full chunk are held together in
//!   one block, as their remainders past the chunk in byte order, while there
//!   are at most [`LEAF_CAP`] of them and none is longer than
//!   [`LEAF_MAX_REMAINDER`]. The entry's word is the block's address with
//!   [`TAG_LEAF`] set.
//! - **A child node.** A larger group is a node one level down, a bare
//!   [`MapCore`] in a block of its own. The entry's word is its address.
//!
//! A zone's names cluster under their parent: a registration and the few
//! names below it share one chunk and differ after it. The string map gives
//! each such group a node shell, a sub-map leaf and a suffix leaf per long
//! name; here the group is one block, and a lookup reaches it from the root
//! node in one step (`docs/benchmarks/dns_names/METHODOLOGY.md` A9).
//!
//! A leaf becomes a node when it would pass [`LEAF_CAP`]; a node does not
//! become a leaf again when names are removed, and is freed when its last
//! name is. The structure is therefore a function of the key set for a map
//! that has only been inserted into.
//!
//! Single-threaded: the type is `Send` and not `Sync`, and no block carries a
//! version word.

use crate::alloc::NodeAlloc;
use crate::map::MapCore;
use core::cmp::Ordering;
use core::ptr::NonNull;

/// Key bytes one level decodes.
const CHUNK: usize = 8;

/// Most names one leaf block holds. A lookup scans the block, so this bounds
/// the scan; a group above it is a child node.
pub(crate) const LEAF_CAP: usize = 15;

/// Longest remainder a leaf block holds: its length is one octet.
pub(crate) const LEAF_MAX_REMAINDER: usize = u8::MAX as usize;

/// Leaf block header: the count (one octet), one reserved octet, and the
/// total of the remainders' lengths (two octets).
const LEAF_HEADER: usize = 4;

/// Set in an entry's word when it addresses a leaf block. Blocks are
/// `RAW_ALIGN`-aligned, so bit 0 of an address is free.
const TAG_LEAF: u64 = 1;

/// A child node's block: one bare sub-map core.
const NODE_BYTES: usize = size_of::<MapCore>();

/// Longest key the trie is handed: [`DNS_KEY_MAX`](crate::dns::DNS_KEY_MAX).
const KEY_MAX: usize = crate::dns::DNS_KEY_MAX;

/// Room [`DnsTrie::key_at_or_before`] writes a key into: the longest key,
/// and its last chunk stored whole.
pub(crate) const KEY_OUT: usize = KEY_MAX + CHUNK;

/// Nodes on the longest key's path.
const LEVELS: usize = KEY_MAX / CHUNK + 1;

const _: () = {
    assert!(
        (LEAF_CAP * LEAF_MAX_REMAINDER) <= u16::MAX as usize,
        "a leaf's total remainder length is recorded in two octets"
    );
    assert!(LEAF_CAP <= u8::MAX as usize);
    assert!(
        align_of::<MapCore>() <= crate::types::RAW_ALIGN,
        "a child node is a raw `NodeAlloc` block"
    );
    assert!(
        crate::types::RAW_ALIGN >= 2,
        "bit 0 of a block address is the leaf tag"
    );
    assert!(
        crate::types::RAW_ALIGN >= align_of::<u64>(),
        "a leaf block's value words are read as `u64`"
    );
};

/// The key's next chunk and whether the key ends inside it.
#[inline(always)]
fn chunk_at(rest: &[u8]) -> (u64, bool) {
    if let Some(head) = rest.first_chunk::<CHUNK>() {
        (u64::from_be_bytes(*head), false)
    } else {
        let mut c = [0u8; CHUNK];
        c[..rest.len()].copy_from_slice(rest);
        (u64::from_be_bytes(c), true)
    }
}

/// Whether an entry's key is a terminal chunk: its last byte is the padding
/// zero no key byte can be.
#[inline(always)]
const fn is_terminal(chunk: u64) -> bool {
    chunk & 0xFF == 0
}

/// The node's greatest entry at or before `chunk`: its key and its word.
///
/// Through the walk that returns the value slot, which follows the target's
/// path down the node's tree once; [`MapCore::prev_at_or_before`] is the
/// general walk and retires more instructions for the same answer.
#[inline(always)]
fn entry_at_or_before(node: &MapCore, chunk: u64) -> Option<(u64, u64)> {
    let (key, slot) = node.prev_at_or_before_slot(chunk)?;
    // SAFETY: the slot is the found entry's value word, live until the node
    // is next mutated, which the shared borrow of `node` rules out here.
    Some((key, unsafe { slot.as_ptr().read() }))
}

/// One name of a leaf block being built: its remainder and its value.
type Part = (*const u8, usize, u64);

/// Offset of the value words in a leaf block of `n` names and `total`
/// remainder bytes: past the header, the lengths and the bytes, at the next
/// multiple of eight.
#[inline(always)]
const fn leaf_values_at(n: usize, total: usize) -> usize {
    (LEAF_HEADER + n + total + 7) & !7
}

/// The `NodeAlloc` request for such a block. Every allocation and free of a
/// leaf goes through this, so the two agree.
#[inline(always)]
fn leaf_request(n: usize, total: usize) -> usize {
    crate::alloc::raw_class_fit(leaf_values_at(n, total) + 8 * n)
}

/// A live leaf block.
///
/// Layout: `[n: u8][reserved: u8][total: u16][lengths: n][bytes: total]`,
/// padding to a multiple of eight, then `[values: n * u64]`. The names are in
/// byte order of their remainders. Everything but the values is written once,
/// before the block is linked.
#[derive(Clone, Copy)]
struct Leaf(NonNull<u8>);

impl Leaf {
    #[inline(always)]
    fn from_word(w: u64) -> Self {
        debug_assert!(w & TAG_LEAF != 0);
        // SAFETY of the non-null claim: a leaf word is a block address with
        // bit 0 set, and a block address is never null.
        Self(NonNull::new((w & !TAG_LEAF) as *mut u8).expect("leaf word holds an address"))
    }

    #[inline(always)]
    fn word(self) -> u64 {
        self.0.as_ptr() as u64 | TAG_LEAF
    }

    /// Number of names.
    ///
    /// # Safety
    ///
    /// The block is live. The same holds for every method below.
    #[inline(always)]
    unsafe fn n(self) -> usize {
        // SAFETY: byte 0 of a live block is the count.
        unsafe { self.0.as_ptr().read() as usize }
    }

    #[inline(always)]
    unsafe fn total(self) -> usize {
        // SAFETY: bytes 2 and 3 of a live block are the total, in bounds of
        // the header.
        unsafe { self.0.as_ptr().add(2).cast::<u16>().read_unaligned() as usize }
    }

    #[inline(always)]
    unsafe fn lengths<'a>(self) -> &'a [u8] {
        // SAFETY: the `n` length octets follow the header and were written
        // before the block was linked.
        unsafe { core::slice::from_raw_parts(self.0.as_ptr().add(LEAF_HEADER), self.n()) }
    }

    #[inline(always)]
    unsafe fn bytes<'a>(self) -> &'a [u8] {
        // SAFETY: the `total` remainder bytes follow the lengths and were
        // written before the block was linked.
        unsafe {
            core::slice::from_raw_parts(self.0.as_ptr().add(LEAF_HEADER + self.n()), self.total())
        }
    }

    #[inline(always)]
    unsafe fn values(self) -> *mut u64 {
        // SAFETY: the values start at `leaf_values_at`, inside the block, and
        // the block is `RAW_ALIGN`-aligned, so the offset keeps them aligned.
        unsafe {
            self.0
                .as_ptr()
                .add(leaf_values_at(self.n(), self.total()))
                .cast::<u64>()
        }
    }

    #[inline(always)]
    unsafe fn value(self, i: usize) -> u64 {
        // SAFETY: `i < n`, so the word is inside the block and initialised.
        unsafe { self.values().add(i).read() }
    }

    /// The value of the name whose remainder is `rem`.
    #[inline(always)]
    unsafe fn get(self, rem: &[u8]) -> Option<u64> {
        // SAFETY: a live block; the running offset stays within `total`
        // because the lengths sum to it.
        unsafe {
            let bytes = self.bytes();
            let mut at = 0;
            for (i, &len) in self.lengths().iter().enumerate() {
                let len = len as usize;
                if len == rem.len() && bytes.get_unchecked(at..at + len) == rem {
                    return Some(self.value(i));
                }
                at += len;
            }
        }
        None
    }

    /// Where `rem` is, or where it would go: `Ok(index)` or `Err(index)`.
    unsafe fn search(self, rem: &[u8]) -> Result<usize, usize> {
        // SAFETY: as `get`.
        unsafe {
            let bytes = self.bytes();
            let lengths = self.lengths();
            let mut at = 0;
            for (i, &len) in lengths.iter().enumerate() {
                let len = len as usize;
                match bytes[at..at + len].cmp(rem) {
                    Ordering::Less => {}
                    Ordering::Equal => return Ok(i),
                    Ordering::Greater => return Err(i),
                }
                at += len;
            }
            Err(lengths.len())
        }
    }

    /// The value of the greatest name whose remainder is at or before `rem`.
    unsafe fn at_or_before(self, rem: &[u8]) -> Option<u64> {
        // SAFETY: a live block.
        unsafe {
            let i = match self.search(rem) {
                Ok(i) => i,
                Err(at) => at.checked_sub(1)?,
            };
            Some(self.value(i))
        }
    }

    /// The remainder of name `i`.
    #[inline(always)]
    unsafe fn part<'a>(self, i: usize) -> &'a [u8] {
        // SAFETY: `i < n`; the lengths before `i` sum to its offset, and the
        // lengths sum to `total`, so the range is inside the bytes.
        unsafe {
            let lengths = self.lengths();
            let at: usize = lengths[..i].iter().map(|&l| l as usize).sum();
            self.bytes().get_unchecked(at..at + lengths[i] as usize)
        }
    }

    /// [`at_or_before`](Self::at_or_before), with the name's remainder
    /// written at `out + off`: the key's length and the value.
    unsafe fn key_at_or_before(self, rem: &[u8], out: *mut u8, off: usize) -> Option<(usize, u64)> {
        // SAFETY: a live block. The caller's buffer has room for any stored
        // key, and `off` plus this remainder is the length of one.
        unsafe {
            let i = match self.search(rem) {
                Ok(i) => i,
                Err(at) => at.checked_sub(1)?,
            };
            let part = self.part(i);
            core::ptr::copy_nonoverlapping(part.as_ptr(), out.add(off), part.len());
            Some((off + part.len(), self.value(i)))
        }
    }

    /// The least name of the block whose remainder is strictly after `rem`,
    /// with that remainder written at `out[off..]`: the key's length and the
    /// value.
    unsafe fn key_after(
        self,
        rem: &[u8],
        out: &mut [u8; KEY_OUT],
        off: usize,
    ) -> Option<(usize, u64)> {
        // SAFETY: a live block, and `i < n` where a name is read.
        unsafe {
            let i = match self.search(rem) {
                Ok(i) => i + 1,
                Err(at) => at,
            };
            if i >= self.n() {
                return None;
            }
            let part = self.part(i);
            out[off..off + part.len()].copy_from_slice(part);
            Some((off + part.len(), self.value(i)))
        }
    }

    /// The longest name of the block that is a prefix of `key` past
    /// `off + CHUNK` and ends where `key` ends or just after a `sep` of it:
    /// the length of `key` it covers, and its value.
    unsafe fn longest_prefix_of(self, key: &[u8], off: usize, sep: u8) -> Option<(usize, u64)> {
        let rest = &key[off + CHUNK..];
        let mut best = None;
        // SAFETY: as `get`.
        unsafe {
            let bytes = self.bytes();
            let mut at = 0;
            for (i, &len) in self.lengths().iter().enumerate() {
                let len = len as usize;
                let end = off + CHUNK + len;
                if len <= rest.len()
                    && bytes[at..at + len] == rest[..len]
                    && (end == key.len() || key[end - 1] == sep)
                    && best.is_none_or(|(b, _)| end >= b)
                {
                    best = Some((end, self.value(i)));
                }
                at += len;
            }
        }
        best
    }

    /// The names of the block, in order, into `out`; returns their count.
    unsafe fn parts(self, out: &mut [Part; LEAF_CAP + 1]) -> usize {
        // SAFETY: a live block.
        unsafe {
            let bytes = self.bytes().as_ptr();
            let lengths = self.lengths();
            let mut at = 0;
            for (i, &len) in lengths.iter().enumerate() {
                out[i] = (bytes.add(at), len as usize, self.value(i));
                at += len as usize;
            }
            lengths.len()
        }
    }

    /// A new block holding `parts`, which are in order.
    ///
    /// # Safety
    ///
    /// Each part's pointer is readable for its length, `1..=LEAF_CAP` parts,
    /// each at most [`LEAF_MAX_REMAINDER`] long.
    unsafe fn build(alloc: &NodeAlloc, parts: &[Part]) -> Self {
        let n = parts.len();
        debug_assert!((1..=LEAF_CAP).contains(&n));
        let total: usize = parts.iter().map(|p| p.1).sum();
        let block = alloc.alloc_bytes_uninit_dispatch::<false>(leaf_request(n, total));
        let p = block.as_ptr();
        // SAFETY: the block holds `leaf_values_at(n, total) + 8 * n` bytes or
        // more. The header, the lengths, the bytes and the values written
        // here are all a reader reads; the padding before the values and the
        // size class's tail are never read. The sources are the caller's.
        unsafe {
            p.write(n as u8);
            p.add(1).write(0);
            p.add(2).cast::<u16>().write_unaligned(total as u16);
            let mut at = LEAF_HEADER + n;
            let values = p.add(leaf_values_at(n, total)).cast::<u64>();
            for (i, &(src, len, value)) in parts.iter().enumerate() {
                debug_assert!(len <= LEAF_MAX_REMAINDER);
                p.add(LEAF_HEADER + i).write(len as u8);
                core::ptr::copy_nonoverlapping(src, p.add(at), len);
                at += len;
                values.add(i).write(value);
            }
        }
        Self(block)
    }

    /// Returns the block to the allocator.
    ///
    /// # Safety
    ///
    /// The block is live and unlinked; nothing reads it afterwards.
    unsafe fn free(self, alloc: &NodeAlloc) {
        // SAFETY: the request is recomputed from the block's own count and
        // total, which is what `build` allocated it with.
        unsafe {
            let bytes = leaf_request(self.n(), self.total());
            alloc.free_bytes_plain(self.0, bytes);
        }
    }
}

/// A new, empty child node.
fn node_new(alloc: &NodeAlloc) -> *mut MapCore {
    let p = alloc
        .alloc_bytes_uninit_dispatch::<false>(NODE_BYTES)
        .as_ptr()
        .cast::<MapCore>();
    // SAFETY: a fresh block of `NODE_BYTES` at `RAW_ALIGN`, which is at least
    // `MapCore`'s alignment (asserted above).
    unsafe { p.write(MapCore::new()) };
    p
}

/// Frees an empty child node.
///
/// # Safety
///
/// `node` came from [`node_new`] on `alloc`, is unlinked, and its map is empty.
unsafe fn node_free(alloc: &NodeAlloc, node: *mut MapCore) {
    // SAFETY: caller contract; an empty core holds no storage of its own.
    unsafe {
        debug_assert!((*node).is_empty());
        alloc.free_bytes_plain(
            NonNull::new(node.cast::<u8>()).expect("non-null node"),
            NODE_BYTES,
        );
    }
}

/// A sorted map from NUL-free byte keys of at most [`KEY_MAX`] bytes to
/// `u64` values. See the [module docs](self).
pub(crate) struct DnsTrie {
    root: MapCore,
    alloc: NodeAlloc,
    len: u64,
}

// SAFETY: the trie owns every block reachable from `root`, all of them from
// its own `alloc`, and hands out no pointer into them. It is not `Sync`:
// `NodeAlloc` is not.
unsafe impl Send for DnsTrie {}

impl Default for DnsTrie {
    fn default() -> Self {
        Self::new()
    }
}

impl DnsTrie {
    pub(crate) fn new() -> Self {
        Self {
            root: MapCore::new(),
            alloc: NodeAlloc::new(),
            len: 0,
        }
    }

    pub(crate) const fn len(&self) -> u64 {
        self.len
    }

    /// Heap bytes the trie holds: every node, sub-map and leaf block.
    pub(crate) fn mem_used(&self) -> usize {
        self.alloc.bytes_in_use()
    }

    /// Returns the allocator's idle pages and blocks to the system and
    /// reports the bytes given back. Nothing live moves.
    pub(crate) fn shrink_to_fit(&mut self) -> usize {
        self.alloc.release_free()
    }

    /// The value stored under `key`.
    #[inline(always)]
    pub(crate) fn get(&self, mut key: &[u8]) -> Option<u64> {
        let mut node: &MapCore = &self.root;
        loop {
            let (chunk, terminal) = chunk_at(key);
            let word = node.get(chunk)?;
            if terminal {
                return Some(word);
            }
            key = &key[CHUNK..];
            if word & TAG_LEAF != 0 {
                // SAFETY: a tagged word of a non-terminal entry addresses a
                // live leaf block of this trie.
                return unsafe { Leaf::from_word(word).get(key) };
            }
            // SAFETY: an untagged word of a non-terminal entry addresses a
            // live child node of this trie.
            node = unsafe { &*(word as *const MapCore) };
        }
    }

    /// Stores `value` under `key` and returns the value it replaces.
    pub(crate) fn insert(&mut self, key: &[u8], value: u64) -> Option<u64> {
        // `key_at_or_before` writes a stored key into `KEY_OUT` bytes
        // unchecked, so the bound holds in every build.
        assert!(key.len() <= KEY_MAX, "a key longer than the trie holds");
        debug_assert!(!key.contains(&0));
        let root = &raw mut self.root;
        // SAFETY: `root` is this trie's root node and `alloc` its allocator.
        let old = unsafe { Self::insert_at(&self.alloc, root, key, value) };
        if old.is_none() {
            self.len += 1;
        }
        old
    }

    /// [`insert`](Self::insert) below `node`, `key` being what is left of the
    /// key at that node.
    ///
    /// # Safety
    ///
    /// `node` is a live node whose blocks all come from `alloc`, and nothing
    /// else reads or writes the trie during the call.
    unsafe fn insert_at(
        alloc: &NodeAlloc,
        mut node: *mut MapCore,
        mut key: &[u8],
        value: u64,
    ) -> Option<u64> {
        loop {
            let (chunk, terminal) = chunk_at(key);
            // SAFETY: `node` is live (caller contract, or a child linked
            // below), and this call holds the only access to the trie.
            let core = unsafe { &mut *node };
            if terminal {
                return core.insert_pathless_dispatch::<false, false>(alloc, chunk, value);
            }
            let rem = &key[CHUNK..];
            let Some(word) = core.get(chunk) else {
                if rem.len() <= LEAF_MAX_REMAINDER {
                    // SAFETY: one part, readable for its length.
                    let leaf = unsafe { Leaf::build(alloc, &[(rem.as_ptr(), rem.len(), value)]) };
                    core.insert_pathless_dispatch::<false, false>(alloc, chunk, leaf.word());
                    return None;
                }
                // Too long for a leaf's length octet: a node, and the key
                // goes on down.
                let child = node_new(alloc);
                core.insert_pathless_dispatch::<false, false>(alloc, chunk, child as u64);
                node = child;
                key = rem;
                continue;
            };
            if word & TAG_LEAF == 0 {
                node = word as *mut MapCore;
                key = rem;
                continue;
            }
            let leaf = Leaf::from_word(word);
            // SAFETY: a tagged word addresses a live leaf block.
            let at = match unsafe { leaf.search(rem) } {
                Ok(i) => {
                    // SAFETY: `i < n`; the values are the block's only
                    // mutable part and this call holds the only access.
                    return Some(unsafe { leaf.values().add(i).replace(value) });
                }
                Err(at) => at,
            };
            let mut parts: [Part; LEAF_CAP + 1] = [(core::ptr::null(), 0, 0); LEAF_CAP + 1];
            // SAFETY: a live block.
            let n = unsafe { leaf.parts(&mut parts) };
            if n < LEAF_CAP && rem.len() <= LEAF_MAX_REMAINDER {
                parts.copy_within(at..n, at + 1);
                parts[at] = (rem.as_ptr(), rem.len(), value);
                // SAFETY: the old block's parts stay readable until it is
                // freed below, the new part is `rem`, and they are in order
                // because `at` is where `search` put the new one.
                let new = unsafe { Leaf::build(alloc, &parts[..=n]) };
                core.insert_pathless_dispatch::<false, false>(alloc, chunk, new.word());
                // SAFETY: the entry now addresses `new`; the old block is
                // unlinked.
                unsafe { leaf.free(alloc) };
                return None;
            }
            // The group outgrows a leaf: its names move to a child node, and
            // the new key goes on down into it.
            let child = node_new(alloc);
            for &(src, len, v) in &parts[..n] {
                // SAFETY: the part is readable for `len` until the old block
                // is freed below. `child` is a live node of `alloc`. A moved
                // name is at most `LEAF_MAX_REMAINDER` long and there are at
                // most `LEAF_CAP` of them, so this call neither recurses nor
                // builds a chain.
                let moved = unsafe {
                    Self::insert_at(alloc, child, core::slice::from_raw_parts(src, len), v)
                };
                debug_assert!(moved.is_none());
            }
            core.insert_pathless_dispatch::<false, false>(alloc, chunk, child as u64);
            // SAFETY: the entry now addresses the node; the block is unlinked.
            unsafe { leaf.free(alloc) };
            node = child;
            key = rem;
        }
    }

    /// Removes `key` and returns its value.
    pub(crate) fn remove(&mut self, key: &[u8]) -> Option<u64> {
        let root = &raw mut self.root;
        // SAFETY: as `insert`.
        let old = unsafe { Self::remove_at(&self.alloc, root, key) }?;
        self.len -= 1;
        Some(old)
    }

    /// [`remove`](Self::remove) below `node`. Leaves `node` possibly empty;
    /// the caller unlinks an emptied child.
    ///
    /// # Safety
    ///
    /// As [`insert_at`](Self::insert_at).
    unsafe fn remove_at(alloc: &NodeAlloc, node: *mut MapCore, key: &[u8]) -> Option<u64> {
        let (chunk, terminal) = chunk_at(key);
        // SAFETY: caller contract.
        let core = unsafe { &mut *node };
        if terminal {
            return core.remove_pathless_dispatch::<false, false>(alloc, chunk);
        }
        let rem = &key[CHUNK..];
        let word = core.get(chunk)?;
        if word & TAG_LEAF == 0 {
            let child = word as *mut MapCore;
            // SAFETY: an untagged word addresses a live child node. The
            // recursion is one level per chunk of the key.
            let old = unsafe { Self::remove_at(alloc, child, rem) }?;
            // SAFETY: the child is live.
            if unsafe { (*child).is_empty() } {
                core.remove_pathless_dispatch::<false, false>(alloc, chunk);
                // SAFETY: unlinked above, and empty.
                unsafe { node_free(alloc, child) };
            }
            return Some(old);
        }
        let leaf = Leaf::from_word(word);
        // SAFETY: a tagged word addresses a live leaf block.
        let at = unsafe { leaf.search(rem) }.ok()?;
        let mut parts: [Part; LEAF_CAP + 1] = [(core::ptr::null(), 0, 0); LEAF_CAP + 1];
        // SAFETY: a live block.
        let n = unsafe { leaf.parts(&mut parts) };
        let old = parts[at].2;
        if n == 1 {
            core.remove_pathless_dispatch::<false, false>(alloc, chunk);
        } else {
            parts.copy_within(at + 1..n, at);
            // SAFETY: the remaining parts are the old block's, readable until
            // it is freed below, and still in order.
            let new = unsafe { Leaf::build(alloc, &parts[..n - 1]) };
            core.insert_pathless_dispatch::<false, false>(alloc, chunk, new.word());
        }
        // SAFETY: the entry is gone or addresses the new block.
        unsafe { leaf.free(alloc) };
        Some(old)
    }

    /// The longest stored key that is a prefix of `key` and either is `key`
    /// or ends with `sep`, as `(length, value)`. The empty key is not a
    /// candidate unless `key` is empty.
    #[inline(always)]
    pub(crate) fn longest_prefix(&self, key: &[u8], sep: u8) -> Option<(usize, u64)> {
        // `levels[j]` is the node keyed by the chunk at `j * CHUNK`. Only
        // `levels[..=depth]` is ever written or read, so the table is left
        // uninitialised: clearing its 64 entries was 5.4% of the instructions
        // of `dnsmap_closest_encloser/names`.
        let mut levels = [const { core::mem::MaybeUninit::<*const MapCore>::uninit() }; LEVELS];
        let mut node: &MapCore = &self.root;
        let mut depth = 0;
        let mut off = 0;
        // The longest prefix a terminal entry can still hold.
        let mut top;
        loop {
            levels[depth].write(node);
            let (chunk, terminal) = chunk_at(&key[off..]);
            if terminal {
                top = key.len();
                break;
            }
            // Past this point every candidate ends inside this chunk or
            // above it, unless the chunk leads somewhere.
            top = off + CHUNK - 1;
            let Some(word) = node.get(chunk) else { break };
            if word & TAG_LEAF != 0 {
                // A name of the block is longer than any terminal entry
                // above it, so the longest candidate here is the answer.
                // SAFETY: a tagged word addresses a live leaf block.
                let found = unsafe { Leaf::from_word(word).longest_prefix_of(key, off, sep) };
                if found.is_some() {
                    return found;
                }
                break;
            }
            // SAFETY: an untagged word addresses a live child node.
            node = unsafe { &*(word as *const MapCore) };
            off += CHUNK;
            depth += 1;
        }
        // Longest first. A prefix of length `len` ends inside the chunk
        // `len / CHUNK` levels down, where it is a terminal entry.
        for len in (0..=top).rev() {
            if len != key.len() && (len == 0 || key[len - 1] != sep) {
                continue;
            }
            let level = len / CHUNK;
            // `len <= top`, and `top` is inside the chunk the walk stopped
            // at or is the key's length there, so the level was written.
            assert!(level <= depth);
            let (chunk, terminal) = chunk_at(&key[level * CHUNK..len]);
            debug_assert!(terminal);
            // SAFETY: `levels[..=depth]` were written with live nodes, and
            // `level <= depth` was just checked.
            if let Some(v) = unsafe { (*levels[level].assume_init()).get(chunk) } {
                return Some((len, v));
            }
        }
        None
    }

    /// The value of the greatest stored key at or before `key`.
    #[inline(always)]
    pub(crate) fn at_or_before(&self, key: &[u8]) -> Option<u64> {
        // SAFETY: the root is a live node.
        unsafe { Self::at_or_before_in(&self.root, key) }
    }

    /// [`at_or_before`](Self::at_or_before) below `node`.
    ///
    /// # Safety
    ///
    /// `node` is a live node of this trie.
    unsafe fn at_or_before_in(node: &MapCore, key: &[u8]) -> Option<u64> {
        let (chunk, terminal) = chunk_at(key);
        let (found, word) = entry_at_or_before(node, chunk)?;
        if found == chunk && !terminal {
            let rem = &key[CHUNK..];
            // SAFETY: the entry's word addresses a live leaf block or child
            // node. The recursion is one level per chunk of the key.
            let below = unsafe {
                if word & TAG_LEAF != 0 {
                    Leaf::from_word(word).at_or_before(rem)
                } else {
                    Self::at_or_before_in(&*(word as *const MapCore), rem)
                }
            };
            if below.is_some() {
                return below;
            }
            // Every key under this chunk is after `key`: the answer is the
            // greatest key under the chunk before it.
            let (k, w) = entry_at_or_before(node, chunk.checked_sub(1)?)?;
            // SAFETY: an entry of a live node.
            return Some(unsafe { Self::greatest_under(k, w) });
        }
        // SAFETY: an entry of a live node. It is the key itself (a terminal
        // entry) or lies wholly before it.
        Some(unsafe { Self::greatest_under(found, word) })
    }

    /// The value of the greatest key under the entry `(chunk, word)`.
    ///
    /// # Safety
    ///
    /// The entry is one of a live node of this trie.
    unsafe fn greatest_under(mut chunk: u64, mut word: u64) -> u64 {
        loop {
            if is_terminal(chunk) {
                return word;
            }
            if word & TAG_LEAF != 0 {
                let leaf = Leaf::from_word(word);
                // SAFETY: a live block, which holds at least one name.
                return unsafe { leaf.value(leaf.n() - 1) };
            }
            // SAFETY: an untagged word addresses a live child node, and a
            // linked child holds at least one entry.
            (chunk, word) = entry_at_or_before(unsafe { &*(word as *const MapCore) }, u64::MAX)
                .expect("a linked child node is never empty");
        }
    }

    /// The greatest stored key at or before `key`, written to `out`: its
    /// length and its value. Only `out[..length]` means anything afterwards.
    #[inline(always)]
    pub(crate) fn key_at_or_before(
        &self,
        key: &[u8],
        out: &mut [core::mem::MaybeUninit<u8>; KEY_OUT],
    ) -> Option<(usize, u64)> {
        // SAFETY: the root is a live node, and `out` has `KEY_OUT` bytes.
        unsafe { Self::key_at_or_before_in(&self.root, key, out.as_mut_ptr().cast::<u8>(), 0) }
    }

    /// [`key_at_or_before`](Self::key_at_or_before) below `node`, whose keys
    /// start `off` bytes into the stored key.
    ///
    /// # Safety
    ///
    /// `node` is a live node of this trie at depth `off / CHUNK`, and `out`
    /// is writable for `KEY_OUT` bytes. A stored key is at most `KEY_MAX`
    /// long, so a chunk written whole at any level of one ends inside it.
    unsafe fn key_at_or_before_in(
        node: &MapCore,
        key: &[u8],
        out: *mut u8,
        off: usize,
    ) -> Option<(usize, u64)> {
        let (chunk, terminal) = chunk_at(key);
        let (found, word) = entry_at_or_before(node, chunk)?;
        if found == chunk && !terminal {
            let rem = &key[CHUNK..];
            // SAFETY: as `at_or_before_in`; the chunk is eight bytes of a
            // stored key that continues below.
            let below = unsafe {
                out.add(off)
                    .cast::<[u8; CHUNK]>()
                    .write(chunk.to_be_bytes());
                if word & TAG_LEAF != 0 {
                    Leaf::from_word(word).key_at_or_before(rem, out, off + CHUNK)
                } else {
                    Self::key_at_or_before_in(&*(word as *const MapCore), rem, out, off + CHUNK)
                }
            };
            if below.is_some() {
                return below;
            }
            let (k, w) = entry_at_or_before(node, chunk.checked_sub(1)?)?;
            // SAFETY: an entry of a live node.
            return Some(unsafe { Self::greatest_key_under(k, w, out, off) });
        }
        // SAFETY: an entry of a live node.
        Some(unsafe { Self::greatest_key_under(found, word, out, off) })
    }

    /// [`greatest_under`](Self::greatest_under), with the key written from
    /// `out + off`: the key's length and the value.
    ///
    /// # Safety
    ///
    /// As [`key_at_or_before_in`](Self::key_at_or_before_in), for the entry
    /// `(chunk, word)` of a node at depth `off / CHUNK`.
    unsafe fn greatest_key_under(
        mut chunk: u64,
        mut word: u64,
        out: *mut u8,
        mut off: usize,
    ) -> (usize, u64) {
        loop {
            // SAFETY: a chunk of a stored key, at its place in it.
            unsafe {
                out.add(off)
                    .cast::<[u8; CHUNK]>()
                    .write(chunk.to_be_bytes())
            };
            if is_terminal(chunk) {
                // The key ends where the chunk's zero padding starts.
                let padding = (chunk.trailing_zeros() as usize / 8).min(CHUNK);
                return (off + CHUNK - padding, word);
            }
            off += CHUNK;
            if word & TAG_LEAF != 0 {
                let leaf = Leaf::from_word(word);
                // SAFETY: a live block, which holds at least one name; its
                // remainder ends the stored key.
                unsafe {
                    let i = leaf.n() - 1;
                    let part = leaf.part(i);
                    core::ptr::copy_nonoverlapping(part.as_ptr(), out.add(off), part.len());
                    return (off + part.len(), leaf.value(i));
                }
            }
            // SAFETY: an untagged word addresses a live child node, and a
            // linked child holds at least one entry.
            (chunk, word) = entry_at_or_before(unsafe { &*(word as *const MapCore) }, u64::MAX)
                .expect("a linked child node is never empty");
        }
    }

    /// The least stored key, written to the front of `out`: its length and
    /// its value.
    pub(crate) fn first_key(&self, out: &mut [u8; KEY_OUT]) -> Option<(usize, u64)> {
        let (chunk, word) = self.root.first()?;
        // SAFETY: an entry of the root, which is a live node at depth 0.
        Some(unsafe { Self::least_key_under(chunk, word, out, 0) })
    }

    /// The least stored key strictly after `key`, written to the front of
    /// `out`: its length and its value. `key` need not be stored.
    pub(crate) fn key_after(&self, key: &[u8], out: &mut [u8; KEY_OUT]) -> Option<(usize, u64)> {
        // SAFETY: the root is a live node at depth 0.
        unsafe { Self::key_after_in(&self.root, key, out, 0) }
    }

    /// [`key_after`](Self::key_after) below `node`, whose keys start `off`
    /// bytes into the stored key; `key` is what is left of the key there.
    ///
    /// # Safety
    ///
    /// `node` is a live node of this trie at depth `off / CHUNK`.
    #[inline(never)]
    unsafe fn key_after_in(
        node: &MapCore,
        key: &[u8],
        out: &mut [u8; KEY_OUT],
        off: usize,
    ) -> Option<(usize, u64)> {
        let (chunk, terminal) = chunk_at(key);
        if !terminal && let Some(word) = node.get(chunk) {
            // Keys under the key's own chunk come first: they are after
            // every key under a smaller chunk and before every key under a
            // greater one.
            let rem = &key[CHUNK..];
            out[off..off + CHUNK].copy_from_slice(&chunk.to_be_bytes());
            // SAFETY: the word of a non-terminal entry addresses a live leaf
            // block or a live child node one level down. The recursion is
            // one level per chunk of the key.
            let below = unsafe {
                if word & TAG_LEAF != 0 {
                    Leaf::from_word(word).key_after(rem, out, off + CHUNK)
                } else {
                    Self::key_after_in(&*(word as *const MapCore), rem, out, off + CHUNK)
                }
            };
            if below.is_some() {
                return below;
            }
        }
        // A terminal chunk is the key itself, and nothing under a full chunk
        // is after the key: the answer is the least key under the next chunk
        // of this node. A terminal chunk ends in a zero octet, so it is
        // never `u64::MAX`; a full chunk that is has no next.
        let (k, w) = node.next_after(chunk)?;
        // SAFETY: an entry of a live node at depth `off / CHUNK`.
        Some(unsafe { Self::least_key_under(k, w, out, off) })
    }

    /// The least key under the entry `(chunk, word)`, written from
    /// `out[off..]`: the key's length and the value.
    ///
    /// # Safety
    ///
    /// The entry is one of a live node of this trie at depth `off / CHUNK`.
    unsafe fn least_key_under(
        mut chunk: u64,
        mut word: u64,
        out: &mut [u8; KEY_OUT],
        mut off: usize,
    ) -> (usize, u64) {
        loop {
            out[off..off + CHUNK].copy_from_slice(&chunk.to_be_bytes());
            if is_terminal(chunk) {
                // The key ends where the chunk's zero padding starts.
                let padding = (chunk.trailing_zeros() as usize / 8).min(CHUNK);
                return (off + CHUNK - padding, word);
            }
            off += CHUNK;
            if word & TAG_LEAF != 0 {
                let leaf = Leaf::from_word(word);
                // SAFETY: a live block, which holds at least one name; its
                // remainder ends the stored key.
                unsafe {
                    let part = leaf.part(0);
                    out[off..off + part.len()].copy_from_slice(part);
                    return (off + part.len(), leaf.value(0));
                }
            }
            // SAFETY: an untagged word addresses a live child node, and a
            // linked child holds at least one entry.
            (chunk, word) = unsafe { &*(word as *const MapCore) }
                .first()
                .expect("a linked child node is never empty");
        }
    }

    /// Calls `f` with every stored key and its value, in byte order of the
    /// keys. The slice is valid for the call only.
    pub(crate) fn for_each(&self, f: &mut dyn FnMut(&[u8], u64)) {
        let mut buf = [0u8; KEY_OUT];
        // SAFETY: the root is a live node at depth 0.
        unsafe { Self::for_each_in(&self.root, &mut buf, 0, f) };
    }

    /// [`for_each`](Self::for_each) below `node`, whose keys start `off`
    /// bytes into the stored key; `buf[..off]` holds those bytes.
    ///
    /// # Safety
    ///
    /// `node` is a live node of this trie at depth `off / CHUNK`.
    unsafe fn for_each_in(
        node: &MapCore,
        buf: &mut [u8; KEY_OUT],
        off: usize,
        f: &mut dyn FnMut(&[u8], u64),
    ) {
        for (chunk, word) in node.iter() {
            buf[off..off + CHUNK].copy_from_slice(&chunk.to_be_bytes());
            let at = off + CHUNK;
            if is_terminal(chunk) {
                let padding = (chunk.trailing_zeros() as usize / 8).min(CHUNK);
                f(&buf[..at - padding], word);
            } else if word & TAG_LEAF != 0 {
                let leaf = Leaf::from_word(word);
                // SAFETY: a tagged word addresses a live leaf block, which
                // the shared borrow of the trie keeps live across `f`. The
                // lengths sum to the length of the bytes, and there is a
                // value for each.
                unsafe {
                    let bytes = leaf.bytes();
                    let mut from = 0;
                    for (i, &len) in leaf.lengths().iter().enumerate() {
                        let len = len as usize;
                        buf[at..at + len].copy_from_slice(&bytes[from..from + len]);
                        from += len;
                        f(&buf[..at + len], leaf.value(i));
                    }
                }
            } else {
                // SAFETY: an untagged word addresses a live child node one
                // level down. The recursion is one level per chunk of a key.
                unsafe { Self::for_each_in(&*(word as *const MapCore), buf, at, f) };
            }
        }
    }

    /// Removes every key, and returns the blocks and pages the allocator
    /// would keep for reuse to the system allocator.
    ///
    /// `Drop` does not come through here: the allocator is dropped straight
    /// after it and frees its own pages, so a release there would only walk
    /// them first.
    pub(crate) fn clear(&mut self) {
        let root = &raw mut self.root;
        // SAFETY: as `insert`; nothing below the root is reached afterwards.
        unsafe { Self::clear_at(&self.alloc, root) };
        self.len = 0;
        debug_assert_eq!(self.alloc.bytes_in_use(), 0);
        self.alloc.release_free();
    }

    /// Frees everything below `node` and empties it.
    ///
    /// # Safety
    ///
    /// As [`insert_at`](Self::insert_at).
    unsafe fn clear_at(alloc: &NodeAlloc, node: *mut MapCore) {
        // SAFETY: caller contract. The entries are read before the map is
        // cleared, and nothing below is reached again afterwards.
        unsafe {
            for (chunk, word) in (*node).iter() {
                if is_terminal(chunk) {
                    continue;
                }
                if word & TAG_LEAF != 0 {
                    Leaf::from_word(word).free(alloc);
                } else {
                    let child = word as *mut MapCore;
                    Self::clear_at(alloc, child);
                    node_free(alloc, child);
                }
            }
            (*node).clear_pathless_dispatch::<false>(alloc);
        }
    }
}

impl Drop for DnsTrie {
    fn drop(&mut self) {
        let root = &raw mut self.root;
        // SAFETY: the root and everything below it are this trie's, from its
        // allocator, and nothing reads them after this.
        unsafe { Self::clear_at(&self.alloc, root) };
        debug_assert_eq!(self.alloc.bytes_in_use(), 0);
    }
}

/// What the trie is made of, for the test that holds it to
/// `scripts/dns_name_bounds.py::dns_trie_census`.
#[cfg(test)]
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Census {
    pub(crate) nodes: usize,
    pub(crate) leaves: usize,
    pub(crate) leaf_names: usize,
    pub(crate) terminals: usize,
    pub(crate) leaf_bytes: usize,
    pub(crate) leaf_submap_bytes: usize,
    pub(crate) over_submaps: usize,
    pub(crate) over_entries: usize,
    pub(crate) max_levels: usize,
}

#[cfg(test)]
impl DnsTrie {
    pub(crate) fn census(&self) -> Census {
        let mut c = Census::default();
        // SAFETY: the root is live.
        unsafe { Self::census_at(&self.root, 1, &mut c) };
        c
    }

    unsafe fn census_at(node: &MapCore, level: usize, c: &mut Census) {
        c.nodes += 1;
        let pop = node.len() as usize;
        if node.root_is_tree() {
            c.over_submaps += 1;
            c.over_entries += pop;
        } else {
            c.leaf_submap_bytes += 16 * crate::leaf::cap_class(pop);
        }
        for (chunk, word) in node.iter() {
            if is_terminal(chunk) {
                c.terminals += 1;
                c.max_levels = c.max_levels.max(level);
            } else if word & TAG_LEAF != 0 {
                let leaf = Leaf::from_word(word);
                // SAFETY: a live block.
                let (n, total) = unsafe { (leaf.n(), leaf.total()) };
                c.leaves += 1;
                c.leaf_names += n;
                c.leaf_bytes +=
                    crate::alloc::accounted_size(leaf_request(n, total), crate::types::RAW_ALIGN);
                c.max_levels = c.max_levels.max(level);
            } else {
                // SAFETY: a live child node.
                unsafe { Self::census_at(&*(word as *const MapCore), level + 1, c) };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, HashSet};
    use std::vec::Vec;

    /// `scripts/patricia_envelope.py::xorshift`.
    struct XorShift(u64);

    impl XorShift {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    /// `scripts/dns_name_bounds.py::gen_names` under `key_direct`: the stored
    /// keys of the suite's first `n` synthetic names. The generator holds no
    /// octet the key escapes.
    fn suite_keys(n: usize) -> Vec<Vec<u8>> {
        const TLDS: [&[u8]; 6] = [b"com", b"net", b"org", b"io", b"de", b"uk"];
        const HOSTS: [&[u8]; 3] = [b"www", b"mail", b"ns1"];
        const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
        let mut rng = XorShift(0x0D05_5EED_0000_0001);
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        while out.len() < n {
            let r = rng.next();
            let tld = TLDS[(r % 6) as usize];
            let length = 3 + ((r >> 8) % 14) as usize;
            let hosts = ((r >> 16) % 4) as usize;
            let sld: Vec<u8> = (0..length)
                .map(|_| ALPHABET[(rng.next() % 36) as usize])
                .collect();
            if !seen.insert((sld.clone(), tld)) {
                continue;
            }
            let mut base = tld.to_vec();
            base.push(1);
            base.extend_from_slice(&sld);
            base.push(1);
            out.push(base.clone());
            for h in &HOSTS[..hosts] {
                let mut k = base.clone();
                k.extend_from_slice(h);
                k.push(1);
                out.push(k);
            }
        }
        out.truncate(n);
        out
    }

    fn build(keys: &[Vec<u8>]) -> DnsTrie {
        let mut t = DnsTrie::new();
        for (i, k) in keys.iter().enumerate() {
            assert_eq!(t.insert(k, i as u64), None);
        }
        t
    }

    /// Builds a trie backed by slab pooling under Miri too (`NodeAlloc::new()`
    /// defaults to `exact_size` there and carves no slab pages; see `alloc`
    /// module docs).
    #[cfg(not(feature = "slab-pooling"))]
    fn build_pooled(keys: &[Vec<u8>]) -> DnsTrie {
        let mut t = DnsTrie {
            root: MapCore::new(),
            #[cfg(miri)]
            alloc: NodeAlloc::with_pooling(),
            #[cfg(not(miri))]
            alloc: NodeAlloc::new(),
            len: 0,
        };
        for (i, k) in keys.iter().enumerate() {
            assert_eq!(t.insert(k, i as u64), None);
        }
        t
    }

    /// `shrink_to_fit` gives back the pages the build left empty and nothing
    /// else: the bytes held fall by what it reports, every key still reads
    /// back, the map's own count is unchanged, a second call finds nothing,
    /// and the map still takes inserts and removals afterwards.
    // Counts pages of the trie's own, which `slab-pooling` does not carve.
    #[cfg(not(feature = "slab-pooling"))]
    #[test]
    fn shrink_to_fit_returns_empty_pages_and_moves_nothing() {
        let keys = suite_keys(1_000);
        let mut t = build_pooled(&keys);
        let (held, used) = (t.alloc.bytes_held(), t.mem_used());
        let empty: usize = t.alloc.census().slab.iter().map(|c| c.pages_free).sum();
        assert!(
            empty > 0,
            "the build left no empty page: the test shows nothing"
        );
        let freed = t.shrink_to_fit();
        assert!(
            freed >= empty * 4096,
            "{freed} bytes for {empty} empty pages"
        );
        assert_eq!(t.alloc.bytes_held(), held - freed);
        assert_eq!(t.mem_used(), used);
        assert_eq!(t.shrink_to_fit(), 0);
        for (i, k) in keys.iter().enumerate() {
            assert_eq!(t.get(k), Some(i as u64));
        }
        for (i, k) in keys.iter().enumerate().take(300) {
            assert_eq!(t.remove(k), Some(i as u64));
            assert_eq!(t.insert(k, i as u64 + 7), None);
            assert_eq!(t.get(k), Some(i as u64 + 7));
        }
        assert_eq!(t.len(), keys.len() as u64);
    }

    /// METHODOLOGY.md A9, J1: the engine's structure is the one
    /// `scripts/dns_name_bounds.py::dns_trie_census` derives, at the two
    /// populations its `DNS_PINS` hold, and `mem_used()` is the derived
    /// figure where the derivation is exact.
    #[test]
    fn census_matches_the_bounds_script() {
        let t = build(&suite_keys(24));
        assert_eq!(
            t.census(),
            Census {
                nodes: 1,
                leaves: 13,
                leaf_names: 21,
                terminals: 3,
                leaf_bytes: 464,
                leaf_submap_bytes: 256,
                over_submaps: 0,
                over_entries: 0,
                max_levels: 1,
            }
        );
        // Under Miri the allocator serves exact sizes, so the figure is the
        // script's only on the slab allocator.
        if !cfg!(miri) {
            assert_eq!(t.mem_used(), 720);
        }
        if cfg!(miri) {
            return;
        }
        let keys = suite_keys(2000);
        let t = build(&keys);
        assert_eq!(
            t.census(),
            Census {
                nodes: 1,
                leaves: 832,
                leaf_names: 1970,
                terminals: 30,
                leaf_bytes: 44608,
                leaf_submap_bytes: 0,
                over_submaps: 1,
                over_entries: 862,
                max_levels: 1,
            }
        );
        assert!(t.mem_used() >= 44608);
        // The structure is a function of the key set: the reverse order
        // builds the same census and the same bytes.
        let mut r = DnsTrie::new();
        for (i, k) in keys.iter().enumerate().rev() {
            r.insert(k, i as u64);
        }
        assert_eq!(r.census(), t.census());
        assert_eq!(r.mem_used(), t.mem_used());
    }

    /// One name more than a leaf holds under one chunk becomes a child node,
    /// and removing every name returns every byte.
    #[test]
    fn a_leaf_past_its_cap_becomes_a_node() {
        let key = |i: usize| {
            let mut k = b"com\x01abcd".to_vec();
            k.extend_from_slice(std::format!("x{i:02}\x01").as_bytes());
            k
        };
        let mut t = DnsTrie::new();
        for i in 0..LEAF_CAP {
            t.insert(&key(i), i as u64);
        }
        let c = t.census();
        assert_eq!((c.nodes, c.leaves, c.leaf_names), (1, 1, LEAF_CAP));
        t.insert(&key(LEAF_CAP), LEAF_CAP as u64);
        let c = t.census();
        assert_eq!((c.nodes, c.leaves, c.terminals), (2, 0, LEAF_CAP + 1));
        for i in 0..=LEAF_CAP {
            assert_eq!(t.get(&key(i)), Some(i as u64));
        }
        // The node stays a node below the cap, and goes with its last name.
        for i in 0..LEAF_CAP {
            assert_eq!(t.remove(&key(i)), Some(i as u64));
        }
        assert_eq!(t.census().nodes, 2);
        assert_eq!(t.remove(&key(LEAF_CAP)), Some(LEAF_CAP as u64));
        assert_eq!(t.census().nodes, 1);
        assert_eq!((t.len(), t.mem_used()), (0, 0));
    }

    /// A remainder longer than a length octet records goes down a node per
    /// chunk until it fits: the script's hand case.
    #[test]
    fn a_long_remainder_goes_down_until_it_fits() {
        let mut long = b"com\x01abcd".to_vec();
        long.extend_from_slice(&[b'y'; 300]);
        let short = b"com\x01abcdz\x01".to_vec();
        for order in [[&long, &short], [&short, &long]] {
            let mut t = DnsTrie::new();
            t.insert(order[0], 1);
            t.insert(order[1], 2);
            let c = t.census();
            assert_eq!((c.nodes, c.leaves, c.terminals, c.max_levels), (7, 1, 1, 7));
            assert_eq!(t.get(order[0]), Some(1));
            assert_eq!(t.get(order[1]), Some(2));
            assert_eq!(t.get(&long[..long.len() - 1]), None);
            assert_eq!(t.remove(&long), Some(if order[0] == &long { 1 } else { 2 }));
            assert_eq!(t.census().nodes, 2);
            assert!(t.remove(&short).is_some());
            assert_eq!(t.mem_used(), 0);
        }
    }

    /// The longest stored key that is a prefix of `key` and is `key` or ends
    /// with `sep`, by trying every prefix.
    fn longest_prefix_model(
        m: &BTreeMap<Vec<u8>, u64>,
        key: &[u8],
        sep: u8,
    ) -> Option<(usize, u64)> {
        (0..=key.len())
            .rev()
            .filter(|&len| len == key.len() || (len > 0 && key[len - 1] == sep))
            .find_map(|len| m.get(&key[..len]).map(|&v| (len, v)))
    }

    /// Random inserts, overwrites, removals and the four lookups against a
    /// `BTreeMap`, on keys drawn to collide: few chunks, remainders that are
    /// empty, short, prefixes of one another, and longer than a leaf holds.
    /// The octets include `0xFE` and `0xFF`, so a node holds the chunk of
    /// all ones and chunks whose low bytes are.
    #[test]
    fn agrees_with_a_model_on_clustered_keys() {
        const SEP: u8 = 1;
        let mut rng = XorShift(0xD0D0_5EED_0BAD_F00D);
        let draw = |rng: &mut XorShift| -> Vec<u8> {
            let r = rng.next();
            let mut k = Vec::new();
            // Zero to three whole chunks from a small alphabet, so groups
            // form at every depth.
            for c in 0..(r % 4) {
                let pick = (r >> (8 + 4 * c)) % 3;
                k.extend_from_slice(&[[b'a', 0xFE, 0xFF][pick as usize]; CHUNK]);
            }
            // Half the time a stem chunk and one of 24 short tails: groups
            // that fill a leaf block, pass its cap and shrink again.
            if (r >> 20) & 1 == 0 {
                k.extend_from_slice(&[b'k', b'0' + ((r >> 21) % 8) as u8]);
                k.extend_from_slice(&[b's'; CHUNK - 2]);
                let j = ((r >> 44) % 24) as usize;
                k.extend(std::iter::repeat_n(b'p' + (j % 3) as u8, j / 3 % 6));
                if j >= 12 {
                    k.push(SEP);
                }
                return k;
            }
            // Otherwise a tail of labels: lengths 0 to 12, some separators.
            let tail = ((r >> 24) % 13) as usize;
            for i in 0..tail {
                let b = (rng.next() % 5) as u8;
                k.push(match b {
                    0 if i > 0 => SEP,
                    3 => 0xFE,
                    4 => 0xFF,
                    _ => b'p' + b,
                });
            }
            match (r >> 32) % 16 {
                // Now and then a remainder past a leaf's length octet.
                0 => k.extend(std::iter::repeat_n(b'z', 250 + (r >> 40) as usize % 40)),
                1..=8 => k.push(SEP),
                _ => {}
            }
            k
        };
        let ops = if cfg!(miri) { 400 } else { 60_000 };
        let mut t = DnsTrie::new();
        let mut m: BTreeMap<Vec<u8>, u64> = BTreeMap::new();
        // What the run must have walked for the comparison to mean anything.
        let (mut shared_leaf, mut child_node) = (false, false);
        // The predecessor walk's two rarer steps: every key under the
        // query's own chunk is after it, so the answer is under the chunk
        // before; and the answer is the greatest key of a child node.
        let (mut chunk_before, mut greatest_of_node) = (false, false);
        let under = |m: &BTreeMap<Vec<u8>, u64>, p: &[u8]| {
            m.range::<[u8], _>((core::ops::Bound::Included(p), core::ops::Bound::Unbounded))
                .take_while(|(k, _)| k.starts_with(p))
                .take(LEAF_CAP + 1)
                .count()
        };
        for step in 0..ops {
            if step % 64 == 0 {
                let c = t.census();
                shared_leaf |= c.leaf_names > c.leaves;
                child_node |= c.nodes > 1;
            }
            let k = draw(&mut rng);
            let v = rng.next();
            match rng.next() % 8 {
                0..=3 => assert_eq!(t.insert(&k, v), m.insert(k.clone(), v), "insert {k:?}"),
                4..=5 => assert_eq!(t.remove(&k), m.remove(&k), "remove {k:?}"),
                _ => {}
            }
            assert_eq!(t.len(), m.len() as u64);
            let q = draw(&mut rng);
            assert_eq!(t.get(&q), m.get(&q).copied(), "get {q:?} at step {step}");
            let want = m.range::<Vec<u8>, _>(..=&q).next_back();
            assert_eq!(
                t.at_or_before(&q),
                want.map(|(_, &v)| v),
                "at_or_before {q:?} at step {step}"
            );
            let mut out = [core::mem::MaybeUninit::<u8>::uninit(); KEY_OUT];
            let got = t.key_at_or_before(&q, &mut out).map(|(len, v)| {
                // SAFETY: the call initialised `out[..len]`.
                let key = unsafe { core::slice::from_raw_parts(out.as_ptr().cast::<u8>(), len) };
                (key.to_vec(), v)
            });
            assert_eq!(
                got,
                want.map(|(k, &v)| (k.clone(), v)),
                "key_at_or_before {q:?} at step {step}"
            );
            if let Some((a, _)) = want {
                // The level at which the answer leaves the query's path.
                let same = a.iter().zip(&q).take_while(|(x, y)| x == y).count();
                let end = (same / CHUNK + 1) * CHUNK;
                chunk_before |= q.len() >= end && a != &q && under(&m, &q[..end]) > 0;
                greatest_of_node |= a.len() >= end && under(&m, &a[..end]) > LEAF_CAP;
            }
            assert_eq!(
                t.longest_prefix(&q, SEP),
                longest_prefix_model(&m, &q, SEP),
                "longest_prefix {q:?} at step {step}"
            );
        }
        assert!(shared_leaf, "no leaf block ever held two names");
        assert!(child_node, "no group ever became a child node");
        assert!(chunk_before, "no predecessor was under the chunk before");
        assert!(
            greatest_of_node,
            "no predecessor was a child node's greatest"
        );
        // Every stored key reads back, then everything is removed and every
        // byte returned.
        for (k, &v) in &m {
            assert_eq!(t.get(k), Some(v));
        }
        for (k, v) in m {
            assert_eq!(t.remove(&k), Some(v));
        }
        assert_eq!((t.len(), t.mem_used()), (0, 0));
    }

    /// Dropping a populated trie frees every block (the `Drop` impl asserts
    /// the allocator is empty), nodes below nodes included.
    #[test]
    fn drop_frees_nodes_below_nodes() {
        let mut t = DnsTrie::new();
        for i in 0..200u32 {
            let mut k = [b'a'; 2 * CHUNK].to_vec();
            k.extend_from_slice(std::format!("{i:03}").as_bytes());
            k.extend_from_slice(&[b'q'; CHUNK]);
            k.push(1);
            t.insert(&k, u64::from(i));
        }
        assert!(t.census().nodes > 2);
        drop(t);
    }
}
