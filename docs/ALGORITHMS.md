# Expanse Architecture & Algorithm Flow Reference

This companion guide details the complete algorithmic pipeline of Expanse, describing when each algorithm triggers, its exact hardware dispatch, memory layout, and computational complexity.

An interactive visualizer is available in [`docs/architecture_visualizer.html`](architecture_visualizer.html).

---

## 1. High-Level Traversal Pipeline

Every lookup, mutation, and navigation operation proceeds through a 4-stage pipeline:

```text
[ Incoming 64-bit Key & Level ]
               │
               ▼
   [ 1. Tag & Pointer Decode ] ── (1-byte tag in Edge word 1, OCC SeqLock acquire fence)
               │
      ┌────────┴────────────────────────┬────────────────────────┐
      ▼                                 ▼                        ▼
[ Immediate Node ]             [ Linear / Bitmap Leaf ]   [ Branch Node (L3/L7/B/U) ]
(15/kb keys set, 7/kb map)     (pop 2..256 keys)          (Multi-level 256-ary trie)
      │                                 │                        │
      │                                 │                        ▼
      │                                 │             [ Prefix & Decode Check ]
      │                                 │             (Narrow pointer skip match)
      │                                 │                        │
      │                                 └────────────────────────┘
      ▼
[ 2. Leaf Search / Mutation Kernel ]
  • SSE2 lower bound (x86-64 only): kb=1 pop 5..8 and 13..16, kb=2 pop 5..8, kb=4 pop 3..4
  • pop <= 4 otherwise: unrolled compare sum: pos = (k0 < needle) + ... + (k3 < needle)
  • every other population: plain binary-search loop
  • bitmap leaf (level 1, above 25 keys): 256-bit bitmap rank (POPCNT / SWAR)
      │
      ▼
[ 3. Value Return / Shift Mutation ]
  • Lookup: Direct memory pointer dereference
  • Insert: Monotonic append fast-path (k > last_key -> pos = pop, 0-byte shift)
  • OCC Validate: Atomic release fence & version match check
```

---

## 2. Node Form Compression Ladder & Algorithm Census

Expanse uses an adaptive least-compressed-form ladder with hysteresis bands to avoid allocation thrashing during insert/delete oscillations. Each branch form demotes one index below the population at which it was promoted into; the level-1 bitmap leaf's band is wider (promotes above 25 keys, demotes below 21). Constants: `crates/expanse/src/types.rs`; node sizes: the compile-time asserts in `crates/expanse/src/node.rs`. The leaf rows give the insert-side `lower_bound_fixed` gates (`crates/expanse/src/leaf.rs`); a lookup (`search_fixed`) additionally takes an equality kernel at exactly pop 16 or 8 for 1-byte keys (SSE2, or NEON on AArch64), pop 8 for 2-byte keys and pop 4 for 4-byte keys (SSE2 only). Off x86-64 every lower-bound kernel is a scalar loop.

| Node Type | Capacity Threshold | Search Algorithm | Hardware Acceleration | Node Size |
|---|---|---|---|---|
| **Immediate (Set)** | 1..15/`key_bytes` keys (`ImmedType::max_count`) | Keys inlined in the 16-byte Edge | Zero heap allocation | **0 B** |
| **Immediate (Map)** | 1..7/`key_bytes` keys (`map_immed_max`) | Keys inlined in aux bytes | One key: value in the edge, no allocation; two or more: a separate value array | 0 B (one key); value array otherwise |
| **Linear Leaf 1** | up to 25 keys (level 1, `LEAF1_CAP`) | SSE2 lower bound at pop 5..8 and 13..16 / unrolled compare sum at pop ≤ 4 / binary-search loop otherwise | SSE2 `_mm_cmplt_epi8` + `movemask` (x86-64 only) | Size-class allocated (`cap_class`) |
| **Linear Leaf $2\dots 7$** | up to 32 keys (levels $2\dots 7$, `LEAF_CAP`) | SSE2 lower bound for 2-byte keys at pop 5..8 and 4-byte keys at pop 3..4 / unrolled compare sum at pop ≤ 4 / binary-search loop otherwise | SSE2 `_mm_cmplt_epi16` / `_mm_cmplt_epi32` (x86-64 only); 3-, 5-, 6- and 7-byte keys have no vector kernel | Size-class allocated (`cap_class`) |
| **Bitmap Leaf 1** | 26..256 keys; demotes below 21 (`LEAFB1_DOWN`) | 256-bit bitmap rank & select | `POPCNT` (runtime-dispatched on x86-64); select via BMI2 `PDEP` where fast, else a 2 KB lookup table | 64 B (`LeafBitmap1`); 128 B (`LeafBitmapL`) plus value subarrays |
| **BranchL3** | 1..3 child expanses | 16-bit presence filter, then scalar compares | none (≤ 3 digits) | 64 B: 16-byte header + 3 edges |
| **BranchL7** | 4..7 child expanses; demotes to L3 below 3 | 16-bit presence filter, then 8-byte digit search (`find_byte_8`) | SSE2 (x86-64) / NEON (AArch64) byte compare; scalar elsewhere | 128 B: 16-byte header + 7 edges |
| **BranchB** | 8..192 child expanses; demotes to L7 below 7 | 256-bit bitmap digit rank | `POPCNT` subexpanse rank | 128 B node (bitmap, 8 subarray pointers, rank cache) plus edge subarrays |
| **BranchU** | 193..256 child expanses; demotes to B at 160 | Direct array indexing | $O(1)$ flat edge load | 4,160 B: a 64-byte version line + 256 × 16-byte edges |

---

## 3. Detailed Operation Flows

### 3.1 Point Lookup (`get` / `locate_slot`)
1. **Root Read**: Read owning 16-byte `Edge`. If `SyncExpanseMap`, acquire seqlock read version.
2. **Tag Dispatch**:
   - `EdgeTag::Immed`: Compare low key bytes directly against embedded payload.
   - `EdgeTag::Leaf*`: Offset into key slice.
     - For $KB = 1$, $\text{pop} = 16$ or $8$: byte-equality vector compare (`_mm_cmpeq_epi8` + `_mm_movemask_epi8` on x86-64, `vceqq_u8` / `vceq_u8` on AArch64).
     - For $KB = 2, \text{pop} = 8$: 128-bit vector compare (`_mm_cmpeq_epi16`), x86-64 only.
     - For $KB = 4, \text{pop} = 4$: 128-bit vector compare (`_mm_cmpeq_epi32`), x86-64 only.
     - For other $\text{pop} \le 4$: unrolled equality compares.
     - Otherwise: a lower bound followed by one equality check. `lower_bound_fixed` runs the SSE2 lower-bound kernels of §2 at their gated populations, with a `0x80` unsigned-to-signed bias for bytes, and a plain binary-search loop elsewhere. A lookup (`search_fixed`) instead takes `lower_bound_lookup`, the same body plus a branchless search for 5..=24 keys outside those kernels: one probe at `pop − k`, where `k` is the largest power of two ≤ `pop`, then steps of `k/2, …, 1`, so its only branch is a trip count fixed by the population. The band exists because the comparison is a coin flip on uniform-random keys, where it was the lookup's dominant mispredict site; above 24 keys the branchy loop took fewer cycles in the 10,000-key counter cells, whose leaves hold 26–32 keys (#1685, `results/counters_point_lookup_*.json`). Inserts and navigation keep `lower_bound_fixed`: a macro generates both bodies, because with the band inlined the insert arms rose 0.5–2% in instructions on AArch64 and wasm64 while the band saved them nothing.
   - `EdgeTag::Branch*`: Decode digit at current level (`key >> (8 * (level - 1)) & 0xFF`), scan branch digits, and descend.
   > **Dispatch Structure & Tag Space Findings**: Two attempts to add structure to tag dispatch measured worse in instruction counts, at costs scaling with the number of arms added: the hot-first prefilter at +4% to +9%, and seven `BranchL3` level-specialised tags at +26% to +44% across 15 arms. The cost falls on every operation that decodes a tag — inserts, churn, `strmap`, and `bytesmap` regressed too, though none could benefit from a constant digit shift. The intended saving was ALU and load latency, which was never quantified; the measured instruction cost is large. On the available evidence, adding arms to tag dispatch is not worth the arithmetic it removes.
3. **OCC Read Validation**: If concurrent mode, verify seqlock version matches without write-lock bit.

### 3.2 Key Mutation (`insert` / `mutate_map`)
1. **Root Leaf Monotonic Fast-Path** ($\text{pop} \le 31$): If inserting into `ExpanseSet` or `ExpanseMap` root leaf and $`key > \text{last\_key}`$, bypass binary search and set $\text{pos} = \text{pop}$ in a single $O(1)$ scalar compare.
2. **Linear Leaf Monotonic Append Fast-Path**: If inserting into a linear leaf and $`k > \text{last\_key}`$, bypass binary search and set $\text{pos} = \text{pop}$.
3. **Multi-Level Sequential Run Bypass** ($\text{pop} > 31$): If inserting contiguous keys sharing the upper 56 bits ($key \gg 8 == \text{path.prefix}$), bypass all 8 branch levels and digit decodes. Directly execute 1 bit test/set in the active terminal `LeafBitmap1`/`LeafBitmapL` and increment ancestor edge $pop0$ counts.
4. **Class-Crossing Check**:
   - If $`\text{cap\_class}(\text{pop} + 1) == \text{cap\_class}(\text{pop})`$, shift keys in place (`core::ptr::copy`).
   - If class is exceeded, allocate next class from slab allocator and realloc-insert.
   - If population exceeds leaf capacity ($\text{pop} > 25$ or $\text{pop} > 32$), upgrade to `LeafBitmap1` or cascade into a `BranchL3`.
5. **Bitmap Subarray Growth (Class-Crossing, Both Widths)**: A bitmap node keeps its payload in eight rank-ordered subarrays, one per 32-digit subexpanse — child edges for `BranchB`/`BranchB32`, values for `LeafBitmapL`/`LeafBitmapL_32`. Each subarray is allocated at $`\text{cap\_class}(\text{pop})`$ slots with the live entries occupying $[0, \text{pop})$ and the trailing spare slots holding filler (`0` for a value, a null edge for a child). An insert into an already-populated subexpanse therefore takes the same two paths as a linear leaf: if $`\text{cap\_class}(\text{pop} + 1) == \text{cap\_class}(\text{pop})`$, shift the tail right one slot and store in place, allocating nothing; only a class crossing allocates a wider subarray, copies, and retires the old one. Removal is the mirror image, compacting in place and resetting the vacated tail slot.

   Because $`\text{cap\_class}`$ rounds to multiples of four from three to sixteen and coarsens to $`\{24, 32\}`$ above that (#826), above four entries at least three of every four sequential inserts into a bitmap subexpanse touch no allocator at all, and above sixteen seven of every eight. The 64-bit engine has done this for its bitmap-leaf value subarrays since [#577](https://github.com/orieg/expanse/issues/577); `trie32` was doing a full copy-on-write per key at both of its sites until [#615](https://github.com/orieg/expanse/issues/615). The consequence for every reader is that a subarray's `len()` is its **allocation length, never its population**: population is read from the node's own bitmap popcount (`LeafBitmapL_32`) or `pop_counts[sub]` (`BranchB32`), and every access is by a bitmap-derived rank, which is $< \text{pop}$ by construction.

   The trade is spare capacity: up to three unused slots per subexpanse while it holds 16 entries or fewer, and up to seven in the coarsened 24/32 tail, so at most 56 bytes per subexpanse for 8-byte `Edge32` children and 28 for 4-byte values. Dense and sequential key shapes fill their subarrays and pay nothing measurable; sparse shapes, whose subexpanses hold one to three entries, pay the most (see the density table in [DATABASE.md](DATABASE.md)).

**What reaches the flat insert walk.** The root-leaf handling behind step 1 and the cache in step 3 are the two ways an insert never runs `mutate_map::map_insert_with_path_flat` (map) or `mutate::insert_with_path_flat` (set) at all, which is what a per-arm cost prediction has to count rather than counting keys. A `MapCore` whose root is still a leaf — up to `ROOT_LEAF_CAP` keys — inserts into the leaf array directly; the key that crosses that capacity promotes the root and every later insert descends. Above it, the insert-path cache (`InsertPathMap`, step 3) completes an insert inside the cached terminal whenever the new key shares the previous key's upper 56 bits, so a workload whose keys arrive in prefix order reaches the walk far less often than one whose keys scatter. Two caller classes never take the cache: the pathless entry points (`insert_pathless_dispatch`, `ins_slot_pathless_dispatch`, `remove_pathless_dispatch`), which `ExpanseStrMap`'s per-chunk sub-maps use and which pass a fresh empty path whose sentinel prefix matches no key, and any deferred (shared) tree, which dispatches through `by_mode!` to the OCC walk instead. `ExpanseBytesMap` holds an `ExpanseMap` and so does use the cache, though its keys are 64-bit hashes and rarely share a prefix.

### 3.3 Ordered Iteration (`iter` / `range`, forward & reverse)

Ordered iteration is a **zero-allocation stack walk** (`crate::iter::RawIter`), not a
per-element `next_at_or_after` re-descent. A single fixed `[StackFrame; 8]` records
the active branch on each of the ≤8 trie levels plus a `LeafCursor` streaming the
current leaf; each key costs $O(1)$ amortized instead of $O(\text{depth})$.

**Forward (`next`, ascending).** `descend`/`descend_seek` walk to the leftmost leaf
(or the first key `≥ start`), pushing each branch frame with the *next* child to
visit going up. `next` streams the `LeafCursor` (leaf slot `idx`, bitmap word via
`trailing_zeros`, immediate slot); when a leaf is exhausted, `advance_leaf` pops to
the nearest frame with a remaining higher child and re-descends leftmost.

**Reverse (`next_back` / `iter_rev` / `range_rev`, descending).** The mirror image:
`descend_max`/`descend_seek_back` walk to the *rightmost* leaf (or the largest key
`≤ end`), pushing each branch frame with the *previous* child to visit going down
(`prev_set` on bitmap branches, `num-1` on linear branches). `next_back` streams the
`LeafCursor` from its high end — leaf slot `idx-1`, the bitmap's highest set bit via
`63 - leading_zeros`, and for map bitmap leaves a within-subexpanse `rank` walked
from `popcount-1` down — so `prev_at_or_before` semantics are **amortized across a
leaf** rather than re-descended per element. When a leaf is exhausted, `retreat_leaf`
pops to the nearest frame with a remaining lower child and re-descends rightmost.
This also unlocks the `LeafCursor::ImmedSingle` fast path in reverse.

**`DoubleEndedIterator`.** The zero-regression gate (`AGENTS.md` §5) forbids adding
any per-element work to the forward `iter`/`range` `next` (a measured hot path), so
the 64-bit `iter`/`range` iterators stay strictly forward-only and byte-identical.
Bidirectional traversal instead lives on the dedicated reverse iterators
`iter_rev`/`range_rev`, which **are** `DoubleEndedIterator`: `next` streams descending
(the primary direction) and `next_back` streams ascending. The two directions run
independent cursors (the ascending cursor is built lazily on the first `next_back`, so
a pure-descending walk never pays for it) sharing an inclusive `[lo, hi]` window —
`next` lowers `hi`, `next_back` raises `lo`, and each side stops once its next key
would leave the window, so the ends never cross or double-yield. The 32-bit
`ExpanseMap32`/`ExpanseSet32` have no measured forward-iterator baseline, so their
`iter`/`range` are directly double-ended, cursor-based over the existing
`first`/`next`/`last`/`prev` trie navigation with the same shared-window discipline.

### 3.4 Set-Algebra Kernels (`algebra.rs`, issues #339, #348)

`ExpanseSet` exposes native set algebra — `intersection` / `union` / `difference` / `symmetric_difference` (materializing a new set), their `*_len` cardinality variants, and the `BitAnd` / `BitOr` / `Sub` / `BitXor` operators — computed over the trie structure rather than by composing navigation primitives element by element (the composed path lost every Boolean cell to a word-parallel container; see `docs/benchmarks/search_inverted_index/`).

**One structural walk.** Only the **intersection cardinality** is computed structurally; the other three derive from it and the two populations (both $`O(1)`$):

```math
|A \cap B| \text{ (structural)}, \quad |A \cup B| = |A| + |B| - |A \cap B|, \quad |A \setminus B| = |A| - |A \cap B|, \quad |A \bigtriangleup B| = |A| + |B| - 2|A \cap B|.
```

**`intersection_len` descent** (`algebra::intersection_len(ea, eb, level)`), over two non-null edges covering the same expanse:

1. **Full-expanse shortcut.** If one side is a `FullExpanse`, every key of its expanse is present, so the intersection equals the other side's population — read in $O(1)$ from the sibling edge's `pop0` ($256^{level}$ for a full expanse). No descent.
2. **Aligned bitmap leaves.** If both edges reduce to a real-level-1 form (`LeafBitmap1`, `Leaf1`, or a 1-byte immediate — possibly reached through a narrow-pointer skip), compare their skipped middle digits: disjoint ⇒ 0; equal ⇒ `Bitmap256::count_and` — four 64-bit `AND`s and a `popcnt`, instead of iterating up to 256 elements per leaf. This is the dense/clustered win.
3. **Branch × branch.** Iterate the **present children of the smaller side** (per the caller's population ordering) and probe each digit into the other branch, peeling one narrow-pointer skip level at a time so both sides stay aligned; recurse only where **both** sides have a child. Driving from the sparser operand's actual children — rather than scanning all 256 digits — makes the cost scale with the smaller list, so whole subtrees absent on one side are never visited. This is the source of the skewed-`AND` advantage.
4. **Terminal probe.** When one side is a linear leaf or wide immediate that did not reduce to a shared bitmap (bounded to $\le 32$ / $\le 15$ keys by the leaf/immediate caps), enumerate its remainders and probe each into the sibling subtree with `get::test_set`.

The kernel operates only on the existing `Edge`/branch/leaf geometry — no new node form, no fat slot (`AGENTS.md` §2). `Bitmap256::{and, or, andnot, xor, count_and}` are the word-parallel leaf kernels shared by all four operations.

**SIMD `BranchU` pair mask — frozen negative result.** A `BranchU × BranchU` step was implemented and parity-tested (an SSE2 256-bit presence mask, `trailing_zeros` over the word-parallel `AND` of both masks, streaming `_mm_prefetch` of the next pair) but **is not shipped**. Measured on the reference host it caused a **controlled +61 % dense-cardinality regression at N=10⁷** (native AND 56.5 µs → 90.9 µs; commit `4d720b0c` vs `c129836d`, with the composed and roaring controls identical to 4 significant figures), and +34 % on sparse. The reason is structural, not tuning: a `BranchU` is by definition ≥ 192 / 256 populated, so two of them share nearly every digit — a "both-present" mask has almost nothing to skip, and building two masks costs more than the scalar drive-from-the-smaller-side walk it replaced. The one regime a presence-mask skip would help (low overlap) never reaches a `BranchU` — sparse branches are `L3`/`L7`/`B`. The streaming prefetch rode the same commit and was **not** isolated; whether prefetch alone helps is a separate experiment, not claimed here either way.

**Direct-emission materialization.** The materializing ops no longer merge the two ordered iterators and `insert` each surviving key. When both operands are tries, `algebra_build::materialize` emits the result tree from the same lockstep walk: aligned final-byte bitmaps combine word-parallel into one leaf; `FullExpanse` resolves structurally (`A ∩ full = clone A`, `A ∪ full = full`, `A \ full = ∅`, `full \ A` / `A △ full` = a structural per-digit **complement**, never key-by-key); branch pairs recurse per digit and assemble the parent bottom-up; a small result is re-canonicalized through the bulk builder so every emitted tree is content-equivalent to the insert path's, canonical, and never less compact. All node construction reuses the mutation engine's constructors, so the invariants validator, Miri, and the `set_algebra` fuzzer certify **one** construction path. Any operand that is a root leaf / empty falls back to an ordered-merge that feeds the same bulk builder.

**Bulk builder / `from_sorted_iter`.** `algebra_build::build_subtree` constructs a canonical subtree bottom-up from a sorted, distinct key run — immediates (≤ `max_count`), linear leaves (≤ cap), bitmap leaves / full expanses, and `L3`/`L7`/`B`/`U` branches chosen by population and divergence, `pop0` and narrow-pointer decode stamped as the ladder would. An uncompressed branch reached through a shared-prefix skip is hosted under a one-child linear branch (a `BranchU` has no header level and cannot itself skip). Exposed publicly as `ExpanseSet::from_sorted_iter` for bulk loading (posting lists, image key streams, algebra results); it emits the tree in one pass instead of $O(n)$ inserts and returns a tree content-equivalent to a key-by-key build's — canonical and never less compact (it may pick the more-compact `FullExpanse` where ascending insert leaves a full bitmap leaf).

---

### 3.5 Stateful Skip-Scan Cursor (`advance_to`)

A **cursor** (`crate::cursor::{SetCursor, MapCursor}`, via `ExpanseSet::cursor` /
`cursor_from`, same for the map) is a forward-only ordered position with one extra
operation over the iterators: `advance_to(target)` returns the smallest key `≥ target`
that is `≥` the cursor's current position. It is the primitive WAND / block-max
skip-scans and sorted merge-joins want, where the stateless
`ExpanseSet::next_at_or_after` (compat `Judy1First`) re-descends from the root on
**every** call and so pays the full $O(\text{depth})$ path even when the target lies in
the current leaf or a near sibling (issue #340; `docs/benchmarks/search_inverted_index/`
Pillar 2).

**Path reuse.** The cursor wraps the same zero-allocation forward `RawIter` — the
`[StackFrame; 8]` edge stack plus the `LeafCursor` (§3.3) — and keeps it live across
calls. `RawIter::seek_forward(top, target)` repositions it by the *tightest* re-descent
that reaches `target`:

1. **Leaf-local (near skip).** If `target` lies inside the current leaf's expanse, it is
   a single in-leaf search — `leaf::locate` (SIMD/SWAR) for linear leaves, a masked
   `next_set` for bitmap leaves, a slot advance for immediates/`FullExpanse` — with no
   stack movement. This is the common WAND case and the roaring `advance_to` parity
   target.
2. **Ancestor re-descent (mid skip).** Otherwise it ascends the edge stack, popping each
   frame whose expanse (`target >> 8·level == prefix >> 8·level`) no longer covers
   `target`, and re-dispatches the **deepest** frame that still does: it picks that
   branch's first child with digit `≥ target`'s digit at that level (linear
   `partition_point`, bitmap `next_set`, uncompressed scan) and `descend_seek`s into it.
   Cost is $O(\text{levels crossed})$, never a full root descent.
3. **Root re-descent (far skip / cross-expanse).** Only when the whole current path is
   left behind — every stack frame popped — does it fall back to a `descend_seek` from
   the root edge, identical to constructing a fresh `range` iterator.

When the deepest covering frame's target digit equals the digit of the child the cursor
just descended through, the re-dispatch re-descends that *same* child. This stays correct
because `descend_seek` positions by value (`target`), landing past every consumed key
rather than by cursor offset — but it is a redundant one-level descent and a candidate
micro-optimization (descend straight into the retained child) if this path ever shows up
hot.

Each step allocates nothing and, like the iterators, carries a `// SAFETY:` note on every
raw-pointer deref. The cursor peeks one element ahead (`current`), so a `target` at or
below the current key is a no-op that never rewinds — targets are expected
non-decreasing (monotone skip-scan). A flat root-leaf container needs no stack: the seek
is a `partition_point` over the sorted key array.

**Concurrency.** No `SyncExpanseSet` reader variant is offered. The OCC readers validate
under a per-operation seqlock bracket and hold no state between calls; a cursor's whole
value is holding raw node pointers *across* calls, which a concurrent writer's mutation
would invalidate. A seqlock-bracketed cursor would have to re-descend and re-validate on
every `advance_to`, which is exactly the stateless `next_at_or_after` it exists to beat —
so the cursor is a single-threaded (`&self`) reader only.

**32-bit twins.** `ExpanseSet32`/`ExpanseMap32` expose the same
`cursor`/`cursor_from`/`advance_to` surface (`crate::cursor32`) for source parity, and
since [#614](https://github.com/orieg/expanse/issues/614) sequential stepping reuses a
held path: `trie32::RawIter32` is the 32-bit stack walk — a `[Frame32; 4]` path (a 32-bit
key is four digits, so at most three branch levels) plus a `LeafCur32` streaming the
current leaf, holding `Edge32` by value and leaves by arena handle rather than raw
pointers. `iter`/`range` on both containers and `next` on both cursors run on it, so a
step is a leaf index bump or one child lookup at a branch already in hand.

A **skip** is the remaining gap: `advance_to` keeps its monotone no-op short-circuit but
otherwise abandons the held path and re-seeks from the root through the stateless
`first`/`next` primitives, where the 64-bit cursor repositions the path it already holds
(`RawIter::seek_forward`). Teaching `RawIter32` the same tightest-re-descent
repositioning is what closes the last of the parity.

Ordered iteration over a 2,000-entry `ExpanseMap32`, retired instructions for the whole
walk:

| Arm | Key shape | Before (`first_ge` per key) | After (`RawIter32`) | Ratio |
|---|---|---|---|---|
| `map32_iterate` | sequential | 1,183,874 | 223,402 | 5.30× |
| `map32_iterate` | clustered (stride 4096, runs of 8) | 2,460,865 | 335,562 | 7.33× |
| `map32_iterate` | uniform random | 5,292,815 | 333,065 | 15.89× |
| `map32_range` | sequential | 1,189,880 | 223,411 | 5.33× |
| `map32_range` | clustered | 2,466,871 | 335,571 | 7.35× |
| `map32_range` | uniform random | 1,502,823 | 167,632 | 8.97× |

*(measured: x86-64 workspace host, `crates/expanse/benches/instructions.rs` arms
`map32_iterate` / `map32_range` under iai-callgrind 0.16.1; the before column is the same
harness with the stack walk reverted. Exact instruction counts carry no interval —
AGENTS.md §8.4 — and the `instruction-counts` CI job reruns these arms on every change,
so the after column is the one a regression is measured against. The `map32_range` random
arm walks roughly half the population, which is why its absolute counts are lower than
its `map32_iterate` twin's. The sparse shape gains most: it builds the deepest tries,
which is exactly what a per-key root re-descent pays for.)*

On 32-bit targets the unsuffixed `expanse::SetCursor` / `MapCursor` re-export the `*32`
cursor types, mirroring the `ExpanseSet` / `ExpanseMap` re-point, so downstream
code names the same types on either width.

### 3.6 Multi-Writer Optimistic Lock Coupling (Stage B, issue #568)

Stage B replaces the single writer mutex with optimistic lock coupling (OLC) over per-node version words (`docs/ARCHITECTURE.md` §4.2), enabling concurrent writers on disjoint key expanses to progress in parallel:

1. **Writer Gate & Epoch Pinning**:
   - The writer enters via `WriterGate`, publishing its in-flight slot and executing a `SeqCst` fence to check whether an exclusive quiescence or root transition is underway (`gate.is_closed()`).
   - Registers and pins the thread in the Epoch-Based Reclamation (EBR) `Collector`.
2. **Optimistic Hand-Over-Hand Descent**:
   - The writer descends the trie validating version words of branch nodes (`BranchL3`, `BranchL7`, `BranchB`, `BranchU`) hand-over-hand without acquiring write locks.
   - If an odd version (active lock or obsolete) or version mismatch is observed, the writer restarts from the root.
3. **Parent Version Try-Lock & Local Covering**:
   - For in-place slot insertion into an uncompressed branch (`BranchU`, Phase 4A, #827), the writer acquires the local node's version word (`even → even + 1`, `Acquire`) with zero ancestor locking.
   - For terminal leaf mutations, `BranchB` subarray expansion (Phase 4D, #840), linear leaf capacity expansions (Phase 4C, #858), immediate expansions (Phase 4B, #863), linear leaf splits (Phase 4E, #873), or remove-side capacity shrinks and demotions (Phase 4F, Refs #568), the writer acquires the direct parent branch's version word.
   - On CAS failure, prospective allocations are recycled immediately via `free_bytes_unpublished` / `free_node_unpublished` / `free_subtree_unpublished`, held locks are dropped in LIFO order, and descent restarts.
4. **Terminal Mutation, Edge Swap & Unlock**:
   - **In-Place Mutation:** The key or value is written directly into the leaf, immediate edge, or branch array.
   - **Phase 4D (Subarray Expansion):** Reallocates the `BranchB` subarray across capacity classes, copies child edges, updates the node pointer, advances version (`version + 2`), and retires the old subarray via EBR.
   - **Phase 4C (Leaf Capacity Expansion):** Reallocates the linear leaf buffer across capacity classes (`cap_class(pop + 1) != cap_class(pop)` for `pop < cap`) or `LeafB1` value subarray, copies and inserts elements, atomically writes the new edge to the parent, advances parent version (`version + 2`), and retires the old buffer via EBR.
   - **Phase 4B (Immediate Expansion & Conversion):** Reallocates linear leaf buffers or value arrays for immediate-to-leaf conversions, updates the parent edge, advances parent version (`version + 2`), and retires superseded buffers via EBR.
   - **Phase 4E (Leaf Full Split & Branch Conversion):** Splits full linear leaves into `LeafB1` (level 1) or `BranchL3+` cascades (level $\ge 2$), populates private temporary subtrees with accurate pop0 tracking, atomically updates the parent edge, advances parent version (`version + 2`), and retires the old linear leaf via EBR.
   - **Phase 4F (Remove-Side Capacity Shrink & Demotion):** Reallocates linear leaf buffers across capacity classes on shrink (`cap_class(pop - 1) != cap_class(pop)`), demotes leaves to immediate descriptors or inlines $2 \rightarrow 1$ map immediates, updates the parent edge, advances parent version (`version + 2`), and retires superseded buffers via EBR.
   - **Speculative Abort Recycling (`free_bytes_unpublished`):** If CAS try-lock or edge validation fails, prospective buffers that were never published to any reader are returned directly to the allocator size-class freelist without entering EBR queues.
5. **Zero-Sharing Common Write Path & Lazy Census Rollup (#822)**:
   - Disjoint writers touch *only the parent branch version lock*, zero ancestor branch cache lines, and zero root cache lines on the common path ($k = 0$).
   - Population increments flag the sharded dirty digit (`Shared::mark_dirty_digit(digit(key, 8))`) and update the 64-stripe line-padded `ShardedTreePop` atomic counter.
   - Ancestor branch edge `pop0` words are rolled up recursively (`fold_branch_pop0`) lazily at quiescence points (`read_locked`, `write_root_covered`), eliminating multi-writer ancestor lock ping-ponging.
6. **Bounded Restarts & Quiescent Fallback**:
   - Retries are bounded to `MAX_RETRIES` (64).
   - If retries are exhausted, or an unhandled structural conversion occurs (e.g. `BitmapNearFull`, root transitions, or branch collapse under non-BranchU parents), or `gate.is_closed()` is observed, the writer cleanly drops its in-flight guard and joins the serialized `write_root_covered` path behind `fallback_mutex`, guaranteeing starvation freedom.

---

## 4. Microarchitecture Acceleration (`x86-64-v3` vs `v1`)

The SSE2 leaf and branch kernels are part of the x86-64 baseline: they run on every x86-64 build, `x86-64-v1` included, and no kernel in the crate is written for AVX2. The point-lookup walk and the set-algebra kernels already dispatch at run time to `#[target_feature(enable = "popcnt")]` clones (`bits::popcnt_rt`, `get.rs`), and `Bitmap256::select` to BMI2 `PDEP` (`bits::bmi2_rt`). What compiling for `x86-64-v3` (AVX2, BMI1/BMI2, LZCNT, POPCNT, MOVBE, FMA) changes is the code outside those clones: the compiler may emit the v3 instructions for portable code — for example `popcnt` for the `count_ones` of a movemask in the leaf kernels, and for `Bitmap256::count` on paths that are not runtime-dispatched — instead of their `x86-64-v1` sequences.

Instruction deltas, v1 → v3 *(measured: deterministic Callgrind counts, `crates/expanse/benches/instructions.rs` at POP = 50,000; [`docs/visualizer_data.json`](visualizer_data.json) → `benchmarks`, `v3_delta`)*:

- `map_get/linear_leaf`: **−8.69%** instructions.
- `map_remove/random`: **−42.55%** instructions.
- `map_churn/random`: **−29.63%** instructions.
- `map_get/random`: **−12.11%** instructions.

No cycle count is recorded for these arms, and which v3 instructions account for each delta is unmeasured.

> Hardware ISA guarantees and per-architecture codegen for these kernels (SSE2/NEON/POPCNT/Zbb) are cited against primary sources in [`docs/HARDWARE.md`](HARDWARE.md).

---

## 4b. Tag dispatch: the measurements

The finding and its consequence are stated in §3.1 ("Dispatch Structure & Tag Space Findings"). The per-arm figures are here so a future proposal can be sized against them.

**Hot-first prefilter** — one branch added ahead of the match table *(measured: deterministic Callgrind counts, `instruction-counts` CI job on [#433](https://github.com/orieg/expanse/pull/433), head `56f9b533` against its `main` base; figures recorded in the PR)*:

| arm | delta |
|---|---:|
| `map_get/sequential` | +9.35% |
| `map_get/random` | +9.10% |
| `set_contains/random` | +8.21% |
| `map_get/clustered` | +7.61% |
| `map_get/linear_leaf` | +5.11% |
| `map_get/dense_leaf` | +4.38% |

**`BranchL3` level-specialised tags** — seven tags (`0x82..=0x88`), one branch form only *(measured: deterministic Callgrind counts, `instruction-counts` CI job on [#441](https://github.com/orieg/expanse/pull/441), head `7385a35b` against its `main` base; figures recorded in the PR)*:

| arm | head | base | delta |
|---|---:|---:|---:|
| `set_contains/clustered` | 1,303,720 | 906,296 | +43.85% |
| `map_get/clustered` | 1,392,503 | 1,017,623 | +36.84% |
| `set_contains/random` | 1,507,683 | 1,111,724 | +35.62% |
| `set_contains/sequential` | 1,383,103 | 1,023,119 | +35.18% |
| `map_get/random` | 1,506,998 | 1,141,290 | +32.04% |
| `map_get/sequential` | 1,560,993 | 1,230,993 | +26.81% |

15 arms regressed in total; `strmap`, `bytesmap`, insert and churn moved 0.8%–6.2%.

Two points the numbers carry that the summary does not:

**Cost scales with arms added.** One branch cost 4–9%; seven tags cost 26–44%. #403's Step 2 proposes 21 tags across ~10 files. #441 was deliberately scoped to a single branch form as a cheap probe, and cost one PR rather than ten files to establish this.

**The mechanism is wrong for its target.** The saving was ALU and load latency on the descent — largely hidden behind the descent latency of the random-lookup arm, whose loss vs stock measured 1.031× (BCa 95% CI [1.024, 1.038]) at commit `4c4e852a` when this was written; that figure is superseded by 0.863× [0.859, 0.866] and 0.872× [0.869, 0.874] at `c3ec4534`, a win (workload: `capi_bench_vs_libjudy`; `results/baseline_vs_libjudy.json`, `results/baseline_vs_libjudy_run2.json`). The "~5 dependent DRAM misses per random lookup" reading once given here is **refuted**: a counter run records 0.042 LLC misses per probe against 2.74 branch mispredicts per probe *(measured: reference host, `cpu_core` PMU, `map_get` at 1M keys and 50% hit, `point_lookup_counters` in [run 33207874958](https://github.com/orieg/expanse/actions/runs/33207874958) at `5f0dd3d5`; point estimates with no interval, from a diagnostic harness that gates nothing — not a §8.4 claim)*. The cost is instructions on every arm, including the cache-resident ones the engine already wins. [#430](https://github.com/orieg/expanse/issues/430) targets the same weak arm by overlapping those misses across independent lookups; it does not touch the tag space and cannot incur this cost class.

## 4c. Batched descent — overlapping misses across independent lookups

`ExpanseMap::get_batch` / `ExpanseSet::contains_batch` answer N keys by advancing N descents **one level at a time** rather than running each to completion. `get.rs` keeps the single-key `walk_set_impl` / `walk_map_impl` exactly as they are: the batched driver is a separate `step_set` / `step_map` state machine, and nothing in it is reachable from the scalar walk. That separation is not tidiness — the tag-dispatch site is shared by every operation that decodes a tag, and both attempts to add structure there ([#433](https://github.com/orieg/expanse/pull/433), [#441](https://github.com/orieg/expanse/pull/441)) were paid for by inserts, churn, `strmap` and `bytesmap` as well as lookups.

### Why the prefetch negative does not close this

[HARDWARE.md](HARDWARE.md) §1.5 records software prefetch in the descent loops as a measured no-op, and gives the correct reason: level *n+1*'s address is not known until level *n*'s load returns, so the prefetch distance cannot be pre-determined and the Intel Optimization Manual §6.2 precondition is violated. That closes prefetch **inside one lookup**.

It says nothing about N *independent* lookups. Their chains have no dependency on each other, so while lane *i* waits on its node load, lanes *i+1 … i+W-1* can issue theirs. The hint the batched driver issues is a different case from §1.5's: it is consumed W-1 lane visits of real work later, which *is* a pre-determined distance.

### Driver shape

One `step_*` call advances one lane by one branch level and returns either "descend again" or a terminal result. The driver holds `W` lanes and visits them round-robin; **a lane that terminates is refilled from the key stream immediately**, so the width — and with it the number of chains in flight — is held until the input is exhausted, and only the final drain runs narrow. `BranchU` is the one place the two walks differ in shape: the scalar walk chains consecutive `BranchU` levels inside its own loop, which is right there and wrong here, because yielding after each level is exactly what lets the other lanes issue their loads.

The earlier form ran fixed groups of 8 to completion, so a group could not advance past its deepest lane and its parallelism decayed as its shallow lanes finished.

### Chain length and lanes in flight

*(measured: deterministic lane-step count — `cargo test -p expanse-trie --release --lib batch_lane_occupancy_profile_cold_dram -- --ignored --nocapture`; arithmetic over the trie's own chain lengths, no timing, so the numbers are machine-independent; commit with this section)*

4,000,000 random keys, 200,000 probes at a 50% hit rate — the population of `compare.rs`'s cold-DRAM arm:

| | |
|---|---|
| Chain length | 3 levels (39.5%), 4 levels (60.5%); mean **3.61** |
| Mean lanes in flight, `W = 8` | **7.21** refilling per group of 8 · **8.00** refilling from the stream |
| Mean lanes in flight, `W = 32` | **28.84** per group · **32.00** from the stream |

Two things follow, and neither is a speed claim.

First, a *level* is not a *miss*. A `BranchB` level issues two dependent loads — the node, then the subexpanse subarray — inside one lane visit, and those two do not overlap with each other. Chain length in levels is therefore a lower bound on dependent loads per descent. That is a count of dependent loads, not of DRAM misses: the counter run cited in §4b records 0.042 LLC misses per random probe, so the refuted "roughly five dependent misses" reading does not follow from it. Splitting the `BranchB` hop across two lane visits would overlap that pair as well; it is not done here.

Second, the refill is worth about 11% more lanes in flight at every width on this population, because chain lengths are tightly concentrated (only two distinct values) and the per-group form loses the difference between them. On a 100,000-key population, where essentially every chain is exactly 3 levels, the two forms are within 0.5% of each other — the refill earns nothing there.

### What is not established

Lanes in flight is the mechanism's own currency, not the user's. Whether more chains in flight converts into less elapsed time depends on how many of those loads actually miss to DRAM and on the core's outstanding-miss budget (L1 fill buffers / L2 MSHRs), neither of which this measurement sees. **The width is therefore shipped as a swept parameter**, `expanse_trie::get::BATCH_WIDTH`, and `benches/batch_lookup.rs` sweeps `W ∈ {1,2,3,4,6,8,10,12,16,32}` on the cold-DRAM population and on a cache-resident control. That sweep is wall clock and belongs on the reference host — see [BENCHMARKING.md](BENCHMARKING.md). It has run: no width beat the scalar descent on cold DRAM, and the recorded cause is branch misprediction in the driver, not memory — the `branch-misses` counter doubled from `W = 2` to `W = 3` with instructions and L1 loads flat ([BENCHMARKING.md](BENCHMARKING.md), "Measured: the batched descent", `results/baseline_batch_lookup.json`).

### Level-synchronous driver (spike, not the shipped path)

`get::get_map_batch_lockstep` / `get::test_set_batch_lockstep` (reached through the doc-hidden `ExpanseMap::get_batch_lockstep` and `ExpanseSet::contains_batch_lockstep`) are a second driver over the same `step_*` state machine, built to remove that cause rather than tune around it:

- **Lanes stay in phase.** The batch is taken `G` keys at a time and the whole group advances one level per sweep, so at sweep *k* every live lane is *k* levels down and the tags the dispatch decodes within a sweep are the trie's shape at that depth. The round-robin driver's refill puts lanes at different depths after the first retirement.
- **Retirement adds no branch.** A lane's result is stored every step (an unfinished lane's placeholder is overwritten by its final store) and the live list is compacted by index arithmetic. The cost is that a group drains to its deepest lane, which is the decay the refill was introduced to avoid; with chain lengths of 3 and 4 levels on the cold-DRAM population (above), that is the 7.21 versus 8.00 lanes in flight already measured.
- **Hints target the line the next step reads** (`PF_LINE`). The shipped hint (`PF_NODE`) requests a child's first line. A lookup never reads a `BranchU`'s first line — `edges` starts at offset 64 and the step reads one edge — and reads a `BranchB`'s second line (`level`, offset 116) first. `PF_LINE` hints `edges[digit]`, both `BranchB` lines and a leaf's key span, computed from the edge and the key without loading the child, and issues `PRFM` on AArch64 where `PF_NODE` issues nothing.
- **A clustered group is not hinted** (`PF_ADAPTIVE`), or runs the unchanged single-key walk (`PF_ADAPTIVE_SCALAR`): a group whose first and last keys agree above the two low bytes sits under one level-2 subtree, so its lanes share every node the first lane brings in. `PF_SCALAR_NOHINT` runs that single-key walk on a clustered group and the unhinted sweep (`PF_NONE`) on every other group.

This differs from the frozen set-algebra negative in §3.4, which was a `BranchU × BranchU` presence-mask step inside one intersection walk, with the prefetch never isolated, and from [HARDWARE.md](HARDWARE.md) §1.5's in-descent hint, which has no pre-determined distance. `benches/batch_lookup.rs` carries `lockstep/<G>/<mode>` arms in every group, including the `dense_sorted` population where nothing is cold. Its pre-registered reference-host A/B is a trade, not a pass: in two runs at `94c51dc8` the primary arm `lockstep/64/adaptive_scalar` measured 0.710 [0.704, 0.713] and 0.714 [0.712, 0.715] of the scalar descent on cold-DRAM `map_get_batch`, and stayed below scalar on `dense_sorted`, but lost on the cache-resident `warm` population, 1.280 [1.278, 1.281] and 1.281 [1.279, 1.283] on `map_get_batch` (workload: `core_batch_lookup`; measured: 12th Gen Intel Core i9-12900F, 24 threads, 30 MiB L3, Linux 6.8.0; commit `94c51dc8`; `results/baseline_batch_lookup_lockstep_run1.json`, `results/baseline_batch_lookup_lockstep_run2.json`). Per-gate figures, both flavours and the exploratory arms: [BENCHMARKING.md, *Result: the level-synchronous driver*](BENCHMARKING.md#result-the-level-synchronous-driver). A second pre-registered A/B, of `lockstep/64/scalar_nohint` in two runs at `0ae5ee5a`, met G1–G4 on all six cells: cold-DRAM `map_get_batch` 0.628 [0.625, 0.630] and 0.627 [0.623, 0.629] of scalar, warm `map_get_batch` 0.992 [0.991, 0.994] and 0.984 [0.980, 0.987], dense `map_get_batch` 0.952 [0.950, 0.954] and 0.949 [0.947, 0.951] (workload: `core_batch_lookup`; measured: 12th Gen Intel Core i9-12900F, 24 threads, 30 MiB L3, Linux 6.8.0; commit `0ae5ee5a`; `results/baseline_batch_lookup_nohint_run1.json`, `results/baseline_batch_lookup_nohint_run2.json`). Its single-threaded instruction gate G5 is met at `afabf5f4`, before any switch, so the arm passes as a spike; a switch of the shipped entries to it retired 3.86% and 4.76% more instructions on the `map_get_batch/random` and `set_contains_batch/random` arms and was reverted: [BENCHMARKING.md, *Result: the no-hint lockstep arm*](BENCHMARKING.md#result-the-no-hint-lockstep-arm). The shipped `get_batch` / `contains_batch` run this driver at `get::LOCKSTEP_GROUP` (64) in `PF_SCALAR_NOHINT` mode, and the `ablation-roundrobin-batch` feature restores the round-robin driver. That switch is gated by its own pre-registration against the round-robin driver: [BENCHMARKING.md, *Pre-registration: switching the shipped batch entries to the no-hint lockstep driver*](BENCHMARKING.md#pre-registration-switching-the-shipped-batch-entries-to-the-no-hint-lockstep-driver).

---

## 5. Benchmark Arm Mapping Reference

| Traversal Path / Node Kernel | Primary Benchmark Arm in `benches/instructions.rs` |
|---|---|
| 16-element Linear Leaf SIMD Scans | `map_get/linear_leaf`, `map_insert/linear_leaf`, `set_insert/linear_leaf` |
| Monotonic Append & Root Leaf Fast Paths | `map_insert/sequential`, `set_insert/sequential` |
| 256-bit Bitmap Leaf Transitions | `map_get/dense_leaf`, `map_insert/dense_leaf`, `set_insert/dense_leaf` |
| Narrow-Pointer Skip Decoding | `map_get/clustered`, `map_insert/clustered`, `set_insert/clustered` |
| Immediate In-Pointer Key Search | `map_insert/small`, `set_contains/random`, `map_ins_slot/random` |
| Dynamic Reclassification & Hysteresis | `map_churn/random`, `map_remove/random` |

---

## 6. Interactive Architecture Visualizer & Developer Protocol

The interactive tool in [`docs/architecture_visualizer.html`](architecture_visualizer.html) provides an interactive graph representation of the entire trie lifecycle and execution flow.

### 6.1 Visualizer Architecture & Views
1. **⚡ Architecture & Dynamic Execution DAG** (`#dag`):
   - **Interactive Parameter Switcher**: Allows live manipulation of operation (`Lookup`, `Insert`, `Sync Read`, `Churn`, `Nav`), trie flavor (`ExpanseSet` vs `ExpanseMap`), key distribution (Sequential, Random, Clustered, Linear leaf, Dense leaf, Small), population scale (1 to 1,000,000 keys across 15 milestones), and ISA target (`x86-64-v3` AVX2/BMI2 vs `x86-64-v1` SWAR vs `AArch64 NEON`).
   - **Structural Component DAG**: SVG-rendered hierarchy showing pointer tags (`JAP`), root transition (`JPM`), 256-ary routing branches (`Level 8`, `BranchL3`, `BranchL7`, `BranchB`, `BranchU`), and terminal leaves (`Immediate`, `LinearLeaf`, `LeafBitmap`, `FullExpanse`). Clicking any node triggers the **Node Inspector Modal** detailing struct layout, memory alignment, and transition triggers.
   - **Active Execution Pipeline & Algorithm Trace**: Dynamically steps through the exact algorithmic flow (e.g. *SeqLock acquire fence* $\rightarrow$ *Sequential Run Bypass* $\rightarrow$ *SIMD vector scan* $\rightarrow$ *POPCNT rank* $\rightarrow$ *Release fence*).
   - **Hardware Impact HUD**: Real-time instruction cost, memory overhead, cache line touches (64 B / 128 B), and hardware acceleration speedup percentages.
2. **📊 Benchmark Intelligence & Memory Census** (`#bench`):
   - **Deterministic Callgrind Explorer**: Filterable dataset of the 22 published `instructions.rs` arms (50,000 operations per test, retired instructions, L1 cache hit counts, RAM traffic, and `x86-64-v3` deltas).
   - **Deterministic Memory Budget Matrix**: Byte-per-key density across 1K, 100K, and 1M key bands.
   - **Node Capacity & Lifecycle Specs**: Precise fanout and promotion ceilings.

### 6.2 Zero-Drift Synchronization Protocol
To prevent divergence between Rust code and the visualizer:
* **Single Source of Truth**: The Rust codebase (`crates/expanse/src/types.rs`, `set.rs`, `leaf.rs`, `node.rs`, `benches/instructions.rs`, `examples/bytes_per_key.rs`) is the single source of truth for all constants, bitmasks, capacities, and benchmark numbers.
* **Machine-Readable Dataset**: All ladder constants and benchmark results are recorded in [`docs/visualizer_data.json`](visualizer_data.json).
* **Dual-Mode Loading**:
  - When served over `http://` / `https://`, `docs/architecture_visualizer.html` dynamically fetches `visualizer_data.json` at runtime.
  - When opened offline via `file://`, it uses the embedded CI-verified fallback dataset.
* **Automated CI Enforcement**:
  - The integration test [`crates/expanse/tests/test_visualizer_sync.rs`](../crates/expanse/tests/test_visualizer_sync.rs) runs on every push/PR across Linux, macOS, and Windows.
  - It pins the ladder constants (`ROOT_LEAF_CAP`, `BRANCH_L3_CAP`, `BRANCH_L7_CAP`, `BRANCHB_TO_L7_DOWN`, `BITMAP_TO_UNCOMPRESSED_THRESHOLD`, `LEAF1_CAP`, `LEAFB1_DOWN`, `LEAF_CAP`, `MAX_LEVEL`, …) to their values, checks by substring (`contains`) that nine benchmark function names (`map_insert`, `set_insert`, `map_ins_slot`, `map_get`, `set_contains`, `map_churn`, `map_remove`, `map_iterate`, `map_nav`) appear in `instructions.rs`, `docs/visualizer_data.json` and `docs/architecture_visualizer.html`, and checks that every `benchmarks` row id in the JSON (22 today) is an arm of `instructions.rs`.

### 6.3 Instructions for Modifying or Extending the Visualizer
If you add a new node type, adjust promotion thresholds, or add benchmark arms:
1. **Update Rust Code**: Define the constant or benchmark in `crates/expanse/src/` or `crates/expanse/benches/instructions.rs`.
2. **Update JSON Dataset**: Add or update the values in [`docs/visualizer_data.json`](visualizer_data.json).
3. **Update Visualizer HTML**: Update the constants in `docs/architecture_visualizer.html` (in `LADDER_SPEC`, `BENCHMARK_DATA`, or `POP_MILESTONES`).
4. **Run Sync Test**: Verify that `cargo test --test test_visualizer_sync` passes before committing.

---

## 7. String Trie Prefix Descent & Traversal Cost Model (#813)

`ExpanseStrMap` decomposes variable-length NUL-free byte strings into big-endian 8-byte chunks (`CHUNK = 8`), structuring the index as a digital radix trie where each intermediate node is a word-map (`MapCore`).

### 7.1 Intermediate Node Traversal: One Read Descent, Then One Insert Descent on a Miss

For strings sharing a common prefix of $p$ 8-byte chunks, an insertion traverses $p$
intermediate nodes and then takes one divergence step:

```math
\text{Cost} = p \cdot C_{\text{read}} + C_{\text{diverge}}
```

- $C_{\text{read}}$ is `MapCore::get(chunk)` (`crates/expanse/src/map.rs`): for a sub-map
  whose root is a leaf (≤ `ROOT_LEAF_CAP` = 31 entries) a bounded search of one
  allocation; for a tree root, the shared read kernel `get::walk_map_impl`
  (`crates/expanse/src/get.rs`), whose dispatch loop performs no stores.
- $C_{\text{diverge}}$ is the terminal-chunk slot insertion, a suffix split, or — on a
  **non-terminal miss** — a second, full descent of the same sub-map by
  `MapCore::insert_pathless_dispatch`, which enters `map_insert_with_path_flat`
  (`crates/expanse/src/mutate_map.rs`) from the root.

**The non-terminal miss pays two descents of one sub-map.** This is the mechanism behind
the one losing cell in the stock comparison, and it is a property of the string layer's
read-then-insert shape, not of expanse partitioning: the same sub-map's read walk is at
parity with stock (`judysl_get_expanse_dl/random` 14,655,544 vs 14,888,389 Ir, 0.984×;
workload: capi_vs_stock) *(measured: GitHub-hosted x86-64 runner, CI run 35055840295,
3fa6a2f2)*.

| `vs_stock` arm | `libexpanse` Ir | stock Ir | ratio |
|---|---:|---:|---:|
| `judysl_insert_expanse_dl/random` | 44,883,081 | 40,591,272 | 1.106× |
| `judysl_insert_expanse_dl/sequential` | 26,252,283 | 32,237,677 | 0.814× |
| `judysl_insert_expanse_dl/clustered` | 30,140,978 | 37,922,927 | 0.795× |

*(all rows measured: GitHub-hosted x86-64 runner, CI run 35055840295, 3fa6a2f2; workload:
capi_vs_stock)*

Why only `random` loses: its keys are `/k/{:016x}` over a uniform 64-bit key, so chunk 0
carries five hex digits of entropy (2^20 buckets for 30,000 keys). Almost every key misses
at chunk 0 (the profile at 3fa6a2f2 shows 408 suffix splits against 29,968 read descents),
and each miss re-descends a 30,000-entry sub-map: the read descent costs 6,211,725 Ir
inclusive, and the whole deficit against stock is 4,750,553 Ir *(measured: x86-64 Docker
container, Callgrind 3.24 via iai-callgrind 0.16.1, 3fa6a2f2; workload: capi_vs_stock)*.
`sequential` and `clustered` miss at deeper chunks whose sub-maps are small, so the second
descent is cheap there.

**What was tried, and why the cost stands (Refs #813).**

- *Single mutation walk per chunk* (`ins_slot_pathless` on every non-terminal chunk,
  3b550481): `judysl_insert_expanse_dl/random` fell to 38,075,741 Ir (0.938× stock) but
  prefix-dense workloads paid the mutation walk's hit path on every shared level:
  `strmap_insert/routes` 45,570,494 → 51,276,834 (+12.52 %) and `strmap_churn/routes`
  125,138,622 → 146,599,519 (+17.15 %) *(measured: GitHub-hosted x86-64 runner, CI run
  34981797516, 3b550481; workload: core_instructions)*. On `routes`, 62 of every 63
  non-terminal lookups per 16-key tenant block are hits (derived from the key shape), so
  a design that spends anything on a hit loses there. Rejected on the §6 review threshold.
- *Read-first with miss-resume* (a `RESUME` instantiation of the read kernel, the insert
  walk re-entered at the recorded edge, ancestor `pop0` bumped in a miss-only pass): scoped
  and pre-registered but not built. Its removable work is bounded by the insert walk's
  descent share, 4.95-9.03 M Ir of the 15.5 M the walk spends on this arm, against a
  bump-pass budget of about 1.8 M, so the predicted outcome straddles parity
  (0.93×-1.03×); it would add a third descent entry where the two walks already decode
  different tag surfaces, and it would invalidate the transition table of the locked
  `SyncExpanseStrMap` pre-registration (`docs/benchmarks/concurrency/METHODOLOGY.md` §17).
  The full pre-registration, per-arm predictions and falsifier are recorded on #813.

The non-terminal path therefore stays `node.map.get(chunk)` followed by
`insert_pathless_dispatch` on a miss, and the 1.106× on `judysl_insert_expanse_dl/random` is a
known, understood cost rather than an open defect. Reopening it is an engine-level
question — making the flat insert walk's hit path cost what the read walk costs, which
would also benefit every insert of a present key — and belongs to its own issue with its
own benchmark arm.

### 7.2 Terminal Slot Insertion (Increment B)
On the terminal chunk ($< 8$ bytes remaining), `ins_slot` must unconditionally return a writable slot, making `ins_slot_pathless_dispatch` mandatory.
Pre-existing implementations invoked `if !node.map.contains_key(chunk) { self.pop += 1; }` prior to `ins_slot_pathless_dispatch`, executing two consecutive trie descents for every terminal entry.

Increment B eliminates the redundant read descent by capturing `node.map.len()` before insertion:
```rust
let len_before = node.map.len();
let slot = node.map.ins_slot_pathless_dispatch::<false, false>(alloc, chunk);
if node.map.len() > len_before {
    self.pop += 1;
}
return slot;
```
Because `node.map.len()` is an $O(1)$ read of `MapCore`'s population counter, this eliminates an entire trie descent without altering traversal semantics or introducing mutation overhead.


### 7.3 Ordered Searches: the Neighbour Comes From the Lookup's Leaf
`next_at_or_after` / `next_after` and `prev_at_or_before` / `prev_before` (`JudySLFirst`,
`JudySLNext`, `JudySLLast`, `JudySLPrev`) visit one word map per 8-byte chunk of the key.
At a non-terminal chunk a point lookup decides between three cases: a continuation (descend),
a suffix leaf on the key's side of the search (the answer), or a suffix leaf the key passes
over. In the third case the answer is the chunk's neighbour in the same word map. That
neighbour is usually the next (previous) entry of the leaf the lookup has just searched, so
`MapCore::get_near` hands the found key's leaf position to its caller (`get::LeafPos`:
the slot, the leaf's population, its packed keys and values), and the search reads the
neighbour from it. Only when the found chunk is the first or last entry of its leaf, or sits
in a form whose neighbour is not a slot away (a one-key immediate, a bitmap leaf), does the
search fall back to `next_after` / `prev_before`, a second descent from the word map's root.
A traversal by `JudySLNext` / `JudySLPrev` over keys held in suffix leaves meets the third
case on every call, since the key it is handed is the one stored there.

`get_near` shares `get`'s walk (`get::walk_map_impl`, generic over what it does with the
found value through `get::OnFound`, whose implementations inline `found`), and `get`
instantiates it with `ValueOnly`, which ignores the position. `get` compiles to the code it
compiled to before `get_near` existed.

**Pre-registration (frozen before the first measurement; Refs #1749).** Instrument:
Callgrind instruction counts, the `vs_stock` harness (workload: capi_vs_stock) and the
`instructions` harness, base = `origin/main` at the commit this branch starts from, measured
the same way. The `judysl_next_*` and `judysl_prev_*` arms run 30,000 searches each.

- **G1.** `judysl_next_expanse_dl` and `judysl_prev_expanse_dl` (and their rlib twins
  `judysl_next_expanse`, `judysl_prev_expanse`) each fall by at least 202 Ir per search
  against base, that is by at least 6,060,000 Ir per arm.
- **G2.** Every other `instructions` and `vs_stock` arm stays within +0.1% of base, the
  `map_get` arms (`sequential`, `random`, `clustered`, `dense_leaf`, `linear_leaf`,
  `sm_10k`, `sm_1m`), `map_get_slot_ptr`, `map_get_batch`, `sync_map_get` and
  `judyl_get_expanse*` included. `get` must compile to the code it compiles to on base.
- The projected saving of 430–460 Ir per search is unmeasured.
- Thresholds, arms and instrument are fixed here. If G1 or G2 fails, the result is
  reported as failed; no threshold is moved after a measurement.

**Result against the pre-registration.** Counts from an x86-64 Callgrind replica of the CI
job (the bench cross-built with CI's rustc and run under Ubuntu 24.04's valgrind with
iai-callgrind's arguments); base 32f9d74b; workload: capi_vs_stock for the `vs_stock` rows.
These are replica counts, not a committed artifact; the pull request carries CI's. The
increments were measured before a rebase onto a `main` that changed no `crates/` or
`include/` file; the commits named below are the rebased ones, with the same source.

| Increment (head) | `judysl_next_expanse_dl` | `judysl_prev_expanse_dl` | `map_get_batch/random` | `sync_strmap_next_after_scan_locked/paths_dense` | Verdict |
|---|---:|---:|---:|---:|---|
| base (32f9d74b) | 39,678,337 | 41,505,187 | 8,534,782 | 107,336,829 | — |
| 1: `get_near` + `LeafPos` (8df6dffd) | 26,377,802 | 26,867,926 | 8,584,594 (+0.584%) | 111,686,964 (+4.05%) | G1 met, G2 **failed** |
| 2a: `get` left as on base (876273c4) | 26,377,802 | 26,867,926 | 8,534,782 | 111,686,964 (+4.05%) | G2 **failed** |
| 2b: two-register result (e578267a) | 26,086,544 | 26,465,732 | 8,534,782 | 109,114,764 (+1.66%) | G2 **failed** |
| 3: `OnFound` trait, inlined (f1e45abd) | 25,240,241 | 25,759,510 | 8,534,782 | 101,214,397 (−5.70%) | G1 and G2 met |

- Increment 1's `map_get_batch` loss: moving `get`'s root-leaf search into a shared helper
  changed the code LLVM generated for that arm's caller (re-ordered cap-class arithmetic in
  its disassembly), though `get_map` itself compiled the same. 2a restored `get`'s text.
- Increment 1's `paths_dense` loss: the `get_near` result came back as a nested `Option`
  through memory and the closure handed to the walk ran out of line (6.15M Ir exclusive
  over that arm's 50,000 lookups at increment 1, 4.18M at 2b), costing more than the second
  descents it removed. 2b returned two words in registers; 3 replaced the closure with a
  trait method marked `#[inline(always)]`.
- At increment 3, G1: 481 Ir per search on `judysl_next_expanse_dl` and 525 on
  `judysl_prev_expanse_dl` (468 and 494 on the rlib twins), against a bound of 202. G2:
  every other arm of both harnesses, the `range_cost` group included, within +0.1%;
  `get_map_popcnt`, `get_map_swar` and the `map_get`, `map_get_slot_ptr`, `map_get_batch`
  and `sync_map_get` arm bodies disassemble identically to base.
- The 430–460 Ir projection was low: the measured saving is 468–525 Ir per search.
- `judysl_first_*` and `judysl_last_*` fall by 35–37% as well. Their probes are a stored key
  with its last byte moved one step outward (`sl_seek` in `vs_stock.rs`), so the suffix leaf
  at chunk 0 sorts on the wrong side and the answer is the chunk's neighbour: the case this
  section describes.
