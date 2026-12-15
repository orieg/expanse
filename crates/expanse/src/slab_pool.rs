//! Process-wide slab pooling (feature `slab-pooling`, off by default; Refs
//! #1742).
//!
//! Without the feature a plain tree's [`NodeAlloc`](crate::alloc::NodeAlloc)
//! carves one 4 KiB slab page of its own for every size class of 256 bytes or
//! less it touches, so a tree of a handful of keys holds several pages. With
//! it, those pages belong to one arena per class shared by every plain tree in
//! the process, and a tree takes one block at a time from its class's arena
//! when its own freelist is empty.
//!
//! **What stays per tree.** A tree's freelists are still its hot path: a freed
//! block goes on the tree's own freelist and is reused from there, with no
//! lock. The arena is entered only on a freelist miss ([`take`]) and when a
//! tree returns its free blocks ([`give`]: on drop, `release_free`, and the
//! `clear` and `shrink_to_fit` that call it). Nothing on a read path enters it.
//!
//! **Thread safety.** Each class's arena is one `std::sync::Mutex`, so plain
//! trees on different threads share it soundly; the lock is held only across
//! the page and block bookkeeping below. A block a tree holds is that tree's
//! alone until the tree gives it back. The feature needs `std` for the lock,
//! and covers the 64-bit engine only (the 32-bit engine has its own arena).
//!
//! **Pages.** An arena page is [`PAGE`] bytes at [`PAGE`] alignment, so a
//! returned block finds its page by masking its address. Its first cache line
//! is the header; blocks follow at the class's step and are carved lazily,
//! so a page's untouched tail is never written. A page whose every block is
//! back in the arena is freed, except that each class keeps at most one such
//! page cached ([`trim`] frees it), so a tree created and dropped in a loop
//! does not allocate and free a page every time.
//!
//! **Shared trees.** A tree that has taken an arena block is refused by
//! `NodeAlloc::defer_to`, as a tree that carved a page of its own is: the EBR
//! collector frees retired blocks one by one, which a shared page cannot
//! survive. A tree dropped while it still holds live blocks (a panic inside an
//! operation) leaves them, and their pages, in the arena; every container
//! frees its nodes before its allocator drops.

use crate::alloc::{CLASS_SPECS, FreeBlock, NUM_CLASSES, accounted_size};
use crate::types::CACHE_LINE;
use std::alloc::{Layout, alloc, dealloc, handle_alloc_error};
use std::sync::{Mutex, MutexGuard};

/// Bytes, and alignment, of one arena page.
pub(crate) const PAGE: usize = 4096;
/// Bytes of a page's header: blocks start one cache line in.
const HEADER: usize = CACHE_LINE;

/// The header in a page's first cache line. Every field is read and written
/// only under the page's class lock.
#[repr(C)]
struct PoolPage {
    /// Neighbours on the class's list of pages with a block to hand out.
    next: *mut PoolPage,
    prev: *mut PoolPage,
    /// Blocks returned to this page and not handed out again.
    free: *mut FreeBlock,
    /// Blocks handed out and not yet returned.
    out: usize,
    /// Blocks carved so far, from the front of the payload.
    carved: usize,
    /// Whether the page is on its class's list.
    listed: bool,
}

const _: () = assert!(core::mem::size_of::<PoolPage>() <= HEADER);

/// One class's arena.
struct ClassPool {
    /// Pages with at least one block to hand out (returned or not yet carved).
    partial: *mut PoolPage,
    /// The one page kept with no block handed out, or null. It stays listed.
    cached: *mut PoolPage,
    /// Pages this class holds.
    pages: usize,
    /// Blocks handed out across the class's pages.
    out: usize,
}

// SAFETY: the raw pointers name pages this arena owns; they are only
// dereferenced under the class's mutex, so moving the arena state between
// threads (which the mutex does) is sound.
unsafe impl Send for ClassPool {}

impl ClassPool {
    const EMPTY: Self = Self {
        partial: core::ptr::null_mut(),
        cached: core::ptr::null_mut(),
        pages: 0,
        out: 0,
    };
}

static POOLS: [Mutex<ClassPool>; NUM_CLASSES] =
    [const { Mutex::new(ClassPool::EMPTY) }; NUM_CLASSES];

fn lock(class: usize) -> MutexGuard<'static, ClassPool> {
    // Nothing below panics with the lock held except an allocation failure,
    // which aborts, so a poisoned lock still guards consistent state.
    POOLS[class]
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn page_layout() -> Layout {
    Layout::from_size_align(PAGE, PAGE).expect("valid pool page layout")
}

fn step(class: usize) -> usize {
    let (bytes, align) = CLASS_SPECS[class];
    accounted_size(bytes, align)
}

fn blocks_per_page(class: usize) -> usize {
    (PAGE - HEADER) / step(class)
}

/// Links `page` at the front of the class's list.
///
/// # Safety
/// `page` is a live page of `pool`'s class, not on its list; the class lock
/// is held.
unsafe fn link(pool: &mut ClassPool, page: *mut PoolPage) {
    // SAFETY: per the contract, `page` and the list head are live headers
    // under the held lock.
    unsafe {
        (*page).prev = core::ptr::null_mut();
        (*page).next = pool.partial;
        if !pool.partial.is_null() {
            (*pool.partial).prev = page;
        }
        (*page).listed = true;
    }
    pool.partial = page;
}

/// Unlinks `page` from the class's list.
///
/// # Safety
/// `page` is a live, listed page of `pool`'s class; the class lock is held.
unsafe fn unlink(pool: &mut ClassPool, page: *mut PoolPage) {
    // SAFETY: per the contract; neighbours on the list are live headers.
    unsafe {
        let (prev, next) = ((*page).prev, (*page).next);
        if prev.is_null() {
            pool.partial = next;
        } else {
            (*prev).next = next;
        }
        if !next.is_null() {
            (*next).prev = prev;
        }
        (*page).listed = false;
    }
}

/// Hands out one block of slab class `class`, owned by the caller until it
/// is given back with [`give`]. Its contents are unspecified: the caller
/// zeroes it if it needs zeroes.
#[inline(never)]
pub(crate) fn take(class: usize) -> *mut u8 {
    let mut pool = lock(class);
    let pool = &mut *pool;
    let mut page = pool.partial;
    if page.is_null() {
        let layout = page_layout();
        // SAFETY: `layout` has non-zero size.
        let raw = unsafe { alloc(layout) };
        if raw.is_null() {
            handle_alloc_error(layout)
        }
        page = raw.cast::<PoolPage>();
        // SAFETY: a fresh page of PAGE bytes, PAGE-aligned; the header fits
        // its first cache line (asserted above).
        unsafe {
            page.write(PoolPage {
                next: core::ptr::null_mut(),
                prev: core::ptr::null_mut(),
                free: core::ptr::null_mut(),
                out: 0,
                carved: 0,
                listed: false,
            });
            link(pool, page);
        }
        pool.pages += 1;
    }
    let cap = blocks_per_page(class);
    // SAFETY: `page` is a live, listed page of this class under the held
    // lock; a listed page has a returned block or an uncarved one.
    unsafe {
        let block = if (*page).free.is_null() {
            debug_assert!(
                (*page).carved < cap,
                "a listed page has nothing to hand out"
            );
            let b = page.cast::<u8>().add(HEADER + (*page).carved * step(class));
            (*page).carved += 1;
            b
        } else {
            let b = (*page).free;
            (*page).free = (*b).next;
            b.cast::<u8>()
        };
        (*page).out += 1;
        pool.out += 1;
        if page == pool.cached {
            pool.cached = core::ptr::null_mut();
        }
        if (*page).free.is_null() && (*page).carved == cap {
            unlink(pool, page);
        }
        block
    }
}

/// Gives back a chain of free blocks of slab class `class`, linked through
/// [`FreeBlock::next`] and ending in null, and returns how many it held.
///
/// # Safety
/// Every block on the chain came from [`take`] with this `class`, is not in
/// use, and is given back once; nothing reads the chain after this call.
pub(crate) unsafe fn give(class: usize, mut chain: *mut FreeBlock) -> usize {
    if chain.is_null() {
        return 0;
    }
    let mut pool = lock(class);
    let pool = &mut *pool;
    let mut n = 0;
    while !chain.is_null() {
        // SAFETY: per the contract `chain` is a free block of this class,
        // inside a live page of it, and the class lock is held.
        unsafe {
            let next = (*chain).next;
            // The block was derived from its page's allocation, so masking
            // its address keeps that allocation's provenance.
            let page = chain.map_addr(|a| a & !(PAGE - 1)).cast::<PoolPage>();
            debug_assert!(
                (*page).out > 0,
                "a block given back to a page with none out"
            );
            (*chain).next = (*page).free;
            (*page).free = chain;
            (*page).out -= 1;
            pool.out -= 1;
            if !(*page).listed {
                link(pool, page);
            }
            if (*page).out == 0 {
                if pool.cached.is_null() {
                    pool.cached = page;
                } else if pool.cached != page {
                    unlink(pool, page);
                    dealloc(page.cast::<u8>(), page_layout());
                    pool.pages -= 1;
                }
            }
            chain = next;
        }
        n += 1;
    }
    n
}

/// Pages and handed-out blocks of every class's arena, process-wide.
/// Diagnostic only; not a stable API.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PoolStats {
    /// Arena pages the process holds, cached empty pages included.
    pub pages: usize,
    /// Empty pages kept cached (at most one per class).
    pub cached: usize,
    /// Blocks handed out to trees and not given back.
    pub blocks_out: usize,
    /// Bytes of the blocks handed out.
    pub bytes_out: usize,
}

impl PoolStats {
    /// Bytes of arena pages the process holds.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.pages * PAGE
    }
}

/// Reads every class's arena under its lock. Diagnostic only.
#[doc(hidden)]
#[must_use]
pub fn stats() -> PoolStats {
    let mut s = PoolStats::default();
    for class in 0..NUM_CLASSES {
        let pool = lock(class);
        s.pages += pool.pages;
        s.cached += usize::from(!pool.cached.is_null());
        s.blocks_out += pool.out;
        s.bytes_out += pool.out * step(class);
    }
    s
}

/// Frees every cached empty page and returns the bytes freed. Diagnostic and
/// for programs that want the last pages back after dropping their trees.
#[doc(hidden)]
pub fn trim() -> usize {
    let mut freed = 0;
    for class in 0..NUM_CLASSES {
        let mut pool = lock(class);
        let pool = &mut *pool;
        let page = core::mem::replace(&mut pool.cached, core::ptr::null_mut());
        if !page.is_null() {
            // SAFETY: the cached page is live, listed, has no block out, and
            // the class lock is held.
            unsafe {
                debug_assert_eq!((*page).out, 0);
                unlink(pool, page);
                dealloc(page.cast::<u8>(), page_layout());
            }
            pool.pages -= 1;
            freed += PAGE;
        }
    }
    freed
}
