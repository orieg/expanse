# Testing Guidelines

> Canonical testing doc. Design: [ARCHITECTURE.md](ARCHITECTURE.md) · Compat gates: [COMPAT.md](COMPAT.md) · Benchmarks: [BENCHMARKING.md](BENCHMARKING.md) · CI: [CI.md](CI.md)

Expanse is an unsafe-heavy, invariant-dense data structure whose compat story rests on behavioral equivalence with a 20-year-old C library. Testing is therefore layered: each layer catches a class of bug the others structurally cannot.

## Layers

| # | Layer | Tool | Catches |
|---|---|---|---|
| 1 | Unit tests | `cargo test`, per module | Local logic: tag encodings, digit math, SIMD lane edges, node transitions |
| 2 | Model-based op-sequence tests | Deterministic seeded harness (xorshift): random op sequences run against `BTreeMap`/`BTreeSet` as the semantic model, per key-distribution class; `proptest` adds shrinking | Semantic divergence of insert/delete/get/iterate/count under arbitrary interleavings |
| 3 | Differential oracle | Same op sequences through `libexpanse` and **stock C libjudy** (dlopen'd by the harness so symbols never collide; CI job with `libjudy-dev`) | Contract gaps the docs under-specify; the black-box proof behind COMPAT.md G1 |
| 4 | Fuzzing | `cargo-fuzz` targets consuming op-sequence bytecode (op, key) pairs, plus `blobmap_image_corrupt` | Crashes, UB triggers, persistent snapshot corruption, pathological cascades |
| 5 | Miri | `cargo +nightly miri test` on the core crate | UB in unsafe code: aliasing, alignment, leaks, uninit reads |
| 6 | Concurrency & Loom | `loom` over the `occ` protocol primitives; multi-thread stress tests | Torn reads, missed version bumps, reclamation races |
| 7 | Documentation & Visualizer Sync | `cargo test --test test_visualizer_sync` against `docs/` | Divergence between compiled Rust geometry/ladder constants and architecture visualizer representations |
| 8 | Integrations & Sanitizers | `test_expanse_memtable` with ASan, UBSan, and TSan in CI; `test_memtable_park_points`, built with `-DEXPANSE_MEMTABLE_PARK_POINTS`, holds one thread at a named point on the read path while a writer runs, in the standard, ASan/UBSan and TSan lanes | Memory corruption, undefined behavior in arenas, and data races in concurrent leaf chaining; interleavings a random stress test reaches only by timing, forced deterministically, such as a split between a `Get`'s validation and its `next_leaf` load |
| 9 | MemTable Differential Fuzzing | `test_differential_memtable` vs `std::set` / SkipList reference model | State desynchronization, incorrect MVCC sequence sorting, iterator seek errors |
| 10 | OCC Linearizability Verification | `tests/linearizability.rs` concurrent history verification harness: per-key checkers for point operations, and a whole-map checker for ordered queries, whose answer depends on keys other than their argument — run on ordered reads taken through `with_locked` and, over repeated tree-rooted and hot-spot histories, through the optimistic reader handles (#900) | Non-linearizable execution traces across concurrent multi-threaded writers and readers, including a predecessor or successor that was never the answer at any instant |

Rules of engagement:

- **Every mutation-path bug fix lands with the regression case** in layer 1 or 2.
- **SIMD/fallback parity**: every accelerated primitive has a portable fallback, and a property test asserts bit-exact agreement between the two across the input space.
- Layers 3–6 gate phases as listed in ARCHITECTURE.md §6; a phase is not "done" while its gate layer is red.

## Key-distribution matrix

Every layer ≥2 draws keys from all of these classes (the published HP test methodology's classes, plus structure-specific adversaries):

| Class | Shape | Stresses |
|---|---|---|
| Sequential | `0, 1, 2, …` | Dense low-level nodes, uncompressed branches, full expanses |
| Random | Uniform 64-bit | Deep sparse trees, immediates, narrow pointers |
| Clustered | Dense runs at random bases | Leaf↔branch cascade boundaries, bitmap leaves |
| Sparse/pathological | Keys differing only in high bytes; one key per subexpanse; common long prefixes | Narrow-pointer (decode) paths, level skipping, worst-case memory |
| Boundary | `0`, `u64::MAX`, powers of two ±1, node-capacity edges (4, 7, 15, 25, 31, 192, 256 populations) | Every compression-ladder threshold and its hysteresis twin |

## Structural invariant validator (debug builds)

A debug-only tree walker validates after mutations in tests:

- every JP's `pop0`/child-population agreement, recursively;
- leaf keys sorted and unique; branch digits sorted;
- tag/level agreement (e.g. `Leaf3` only where 3 undecoded bytes remain);
- bitmap-branch cached segment counts equal recomputed popcounts;
- compression-ladder legality (no node below its down-convert floor or above its up-convert ceiling, modulo the hysteresis bands).

**Negative-control rule** (imported from php-judy's debug-mirror discipline): an assertion that has never fired is not known to work. CI must include a test that deliberately corrupts an invariant and **requires** the validator to abort. That is `negative_control_validator_must_fire` in `set` and `map`: it corrupts a branch `pop0` and `#[should_panic]`s on the validator. A validator job that cannot fail is deleted or fixed, never trusted.

## Differential oracle details (layer 3)

- Runs in CI with distro `libjudy-dev`; the stock library is loaded with `dlopen`/`dlsym` at test time, so libexpanse's exported `Judy*` symbols never collide with the reference's at link time (no `judy-sys` dependency needed).
- Drives **both** stacks through the C surface, so it exercises `expanse-capi`'s marshaling too.
- Sequence generator shared with layer 2; failures re-emitted as self-contained regression cases.
- Clean-room note: linking and observing a stock binary is black-box testing; it is the *only* sanctioned way to resolve behavior the documentation leaves open (record resolved questions in COMPAT.md).

## CI mapping

Layer 1 runs on every platform: Linux glibc, Linux musl (static-linked test run, cross-built from the glibc runner), macOS, and Windows MSVC. Layers 2 (deterministic model harness), 3 (differential oracle), 4 (fuzz smoke), 5 (Miri) and 6 (loom + thread stress) all run per push.

**Deliberate toolchain & allocator diversity (musl)**: Linux musl runs static-linked test binaries cross-built from the glibc runner. musl's distinct allocator geometry, scheduling, and static linkage widen race windows that glibc's timing hides (e.g. issue #477 surfaced on musl while passing glibc). This job is retained as a deliberate concurrency diversity property.

Miri is tiered: the per-push `miri` job runs a fast smoke over the unsafe core, and the nightly workflow runs the full un-skipped suite. Every Rust job, Miri included, gates on `detect-changes`, so a PR touching no Rust sources skips it — a docs or CI change cannot affect `unsafe`. Skipping is safe because the single required status context is the `CI Gate / All Checks Passed` rollup, which counts a cleanly skipped job as passing. Job catalog, tiering and thresholds: [CI.md](CI.md) §2 and §5.

**Exact-size nodes under Miri.** Outside Miri a plain tree carves every block of 256 bytes or less from a zeroed 4 KiB slab page, so a read past a small node lands in a neighbouring block of the same allocation, and neither Miri nor AddressSanitizer reports it. Under `cfg(miri)` `NodeAlloc` serves each block of a plain tree from the system allocator at exactly the requested size and alignment, zeroed as its entry points promise, and frees it there (`crates/expanse/src/alloc.rs`, module docs). A read past a node, or of a freed one, is then outside a live allocation in every Miri lane. Accounting (`mem_used`, `live_allocs`) is the same in both modes; `mem_held` equals `mem_used` under Miri, and `shrink_to_fit` returns 0. A shared tree (`Sync*`) allocates one block per request in every build, so this changes nothing for it. The slab pages and per-tree freelists keep their Miri coverage through the `alloc::tests` that request pooling. The mode has a negative control, `alloc::tests::miri_canary_read_one_byte_past_a_node`: ignored in every lane, run alone by a step of the Tier-1 `miri` job that requires Miri's out-of-bounds report in the log and fails on a pass, a build error, the canary's failed precondition (its node sits on a slab page) or its final panic. Its twin `miri_pooled_block_hides_a_read_one_byte_past_it` makes the same read on a pooled allocator, where Miri accepts it.

## Fuzzing and property testing (layers 4 and 2)

- **Property tests** (`crates/expanse/tests/proptest_model.rs`): generated op sequences against `BTreeSet`/`BTreeMap`, with **shrinking** — a failure reduces to a minimal counterexample instead of a 6000-op transcript. Beyond op agreement they assert the structural validator, ordered iteration, rank/select round-trips (`by_count(count_below(k)) == k` across the whole population), and drain-to-zero-bytes. Counterexamples persist in `tests/*.proptest-regressions`; **commit that file when one appears** — it is a regression test the harness replays first. Not run under Miri (proptest resolves that path via `getcwd`, which Miri's isolation forbids; the in-crate `model_*` suites carry Miri's coverage).
- **Fuzz targets** (`fuzz/fuzz_targets/`, cargo-fuzz + libFuzzer): `set_ops`, `set_algebra`, `map_ops`, `bytesmap_ops`, `strmap_ops`, `blobmap_image_corrupt`, `set32_ops`, `map32_ops`, `dnsmap_ops`. Same model-agreement contract, but the coverage-guided engine discovers op shapes nobody thought to generate. `set_algebra` builds two `ExpanseSet`s from two key lists and checks every native set-algebra kernel (cardinality + materialized result + operators) against `BTreeSet`, validating each result's invariants — the overlap-prone key templates surface the lockstep descent's shared-prefix and narrow-skip alignments. Keys come from a small template set (dense / two clusters / sparse / raw) so the budget goes to sequences rather than to rediscovering that clustered keys matter; the byte-string target gets embedded NULs, shared prefixes and hash collisions for free. Every run ends with rank/select agreement, a full drain, and a `mem_used() == 0` leak check. `dnsmap_ops` drives `ExpanseDnsMap` (insert, remove, get, closest encloser, predecessor, predecessor name, `first_name`, `successor_name`, `for_each`, a `successor_name` walk that removes names as it goes, `clear`, `shrink_to_fit`), and a second map through the `expanse_dnsmap_*` C ABI beside it: every mutation is mirrored, and every C read must match the model, with the insert status the Rust result implies, out-parameters left unwritten on a miss and the same `mem_used` with wire names built from label templates — fixed parents whose stored keys end at different offsets of a chunk, more siblings than a leaf block holds, labels of octets `0x00..=0x02`, mixed case, the root, 255-octet names in 4 and in 127 labels, 63-octet labels — and with arbitrary byte strings, each optionally with letter case flipped and one octet overwritten. Its model is a `BTreeMap` keyed by the name's labels, rightmost first and lower-cased, whose ordering is the canonical order of RFC 4034 §6.1 by construction; the labels are read from the wire name by the target's own parser, never by `encode_wire_name`, so the stored-key encoding is under test rather than assumed. A byte string that is not a wire name must be refused by `insert` with the matching `WireNameError` and read as absent by every lookup. The target runs natively, so it reaches the vector key writer that is compiled out under Miri; its build is x86-64, so the AArch64 writer is reached only by the unit tests on an AArch64 host. Under AddressSanitizer a read past a leaf block that stays inside the block's slab page is not reported (*Exact-size nodes under Miri*, above): that class is Miri's, through `dns::tests`, `dns_trie::tests` and the C ABI target in the nightly lane ([CI.md](CI.md) §5, Tier 3).
- **In CI**: `fuzz-smoke` discovers targets from `fuzz/Cargo.toml` (`cargo fuzz list`) and fails if a `fuzz/fuzz_targets/*.rs` file is not registered (or vice versa), so adding a target file + `[[bin]]` is sufficient to get it fuzzed; It runs 60s per target per push (build check + shallow sweep); the nightly workflow runs 20 minutes per target with the corpus cached between nights, and uploads crash artifacts on failure. First local session: ~1.9M executions across the then-three targets, no crashes.
- **A crash becomes a named test.** Reproduce with `cargo +nightly fuzz run <target> fuzz/artifacts/<target>/<input>`, then write the minimal case into the normal suite — corpora and artifacts are gitignored, so a finding that lives only in `fuzz/artifacts/` is a finding that will be lost.

### Model tests need a deterministic transition companion

Randomised model tests (`BTreeMap`/`BTreeSet` twins over random op
streams) are the wide net, not the whole net. The node-kind transition
table is finite — immediate ↔ linear leaf ↔ bitmap ↔ branch flavour, a
full clear, a single-survivor demotion, a capacity-class boundary — and
a random stream can run thousands of ops without drawing one cell. The
#578 batched removal shipped through a 40-round model test with a
`pop0` underflow on "clear a whole map-bitmap expanse": the shape simply
never came up, and the 32-bit C test in CI found it. Every new mutation
path therefore lands with one deterministic test per transition cell it
can reach, next to the model test — `remove_range_clears_a_whole_map_bitmap_expanse`
and `leaf_mutation_reuses_allocation_within_cap_class` are the shape.

Two sharp edges that make those tests worth more than they look:
`pop0` is **`count − 1`** on branch and map-bitmap headers but a **true
count** on the set bitmap (`node32.rs` documents each field; read it
before touching a count); and release builds carry no overflow checks, so
a wrapped counter passes a benchmark silently — which is why the i686 job
runs the 32-bit engine's tests in a debug build.

### Depth is a coverage dimension, not just a size

`ExpanseStrMap` is a meta-trie over 8-byte chunks, so **key length is
tree depth**. Every layer of testing originally reached only shallow
chains — the differential oracle's key generator topped out near 35
bytes, about five levels — which left the deep-chain paths (chunk
descent, emptied-node pruning, teardown) effectively uncovered in the
regime where they differ from the shallow case. That is precisely where
a recursive destructor overflows the stack, and it aborts *while
freeing*, which no caller can guard against.

Closed on three fronts: the oracle now generates keys up to 4 KiB (~512
levels, bounded because stock's own recursion depth is not inspectable
under clean-room rules); `strmap_ops` fuzzes depth explicitly with a
`Deep` key template; and unit tests run 64 KiB keys on a deliberately
small 256 KiB stack, so the guard does not depend on the default 8 MiB.

## Concurrency testing details (layer 6)

> **Scope caveat, documented in `sync` ([#1086](https://github.com/orieg/expanse/issues/1086)).** The `Sync*` wrappers used to reach two classes of undefined behaviour from safe code with two threads: plain optimistic loads racing a covered writer's plain stores (the seqlock pattern, a data race under the Rust memory model), and references over memory another thread was accessing, which Stacked and Tree Borrows reject. Both are closed by atomic shared accesses and raw-pointer writers ([ARCHITECTURE.md §4.2](ARCHITECTURE.md)), and no required lane observes either class: Miri covers `occ`/`alloc` and the single-threaded engine; loom covers the `occ` protocol primitives below plus the writer-gate entry and quiescence path through `sync`'s own `Shared::enter_writer` and `Shared::quiesce_writers`; the stress tests cover the composition; and the nightly **Miri UB-site census** below runs the threaded workloads under the race detector and both aliasing models, with every entry `clean`. A clean entry is an observation at the manifest's seed range, not a proof. The 32-bit wrappers (`sync32`) are converted the same way, with copy-on-write leaves in their writer, and their census entries are `clean` too.

The protocol under test is described in [ARCHITECTURE.md §4.1](ARCHITECTURE.md#41-concurrent-reads-occ--sync).

- **Deterministic invariant guards (`assert_bracketed()`)**: Structural invariants must never rely on sampled race timing. `NodeAlloc::assert_bracketed()` guards in-place linear leaf mutations, map immediate value shifts, and path-cache fast paths. In debug builds, any node interior mutation attempted while OCC is active without an enclosing version bracket panics immediately on the first operation, turning intermittent concurrency bugs into deterministic unit test failures (issues #477, #479). `NodeAlloc::enter_bookkeeping()` guards the other unsynchronized-by-design region — the per-tree size-class freelists and the slab-page list, whose updates are load/store pairs rather than CAS because every concurrent allocator defers to the collector's locked freelists first (`defer_to` refuses one that has already carved). Two threads inside it drop a slab page or a freelist link silently, and the page then surfaces as a LeakSanitizer report against whichever test the process happened to end on rather than against the caller that broke the invariant; in debug builds the guard panics at that caller instead. The guard cannot see the whole of the freelist pop, whose load sits outside the region it claims — two threads that read one head and then take the guard one after another never overlap inside it, and each returns the same block to its caller — so the pop also re-reads the head under the guard and fails when it has moved. A source census (`structural_every_freelist_mutation_claims_the_bookkeeping_guard`) pins both the three claim sites and the four stores they cover, so deleting a claim fails, and adding a fifth store fails until a reviewer states where its guard is.
- **Loom model checks** (`RUSTFLAGS="--cfg loom" cargo test -p expanse-trie --release loom_`; CI `loom` job): exhaustively explore the `occ` module's small state machines — the seqlock version protocol (a validated read is never torn — the same construction the per-node versions use), hand-over-hand nested version publication safety (`loom_hand_over_hand_node_bracket_safety`), the EBR pin/advance pairing (the epoch never advances twice past a live pin, so nothing retired under a pin is freed), and the writer gate — including `loom_shared_enter_writer_quiescence`, which drives `sync`'s own `Shared::enter_writer` and `Shared::quiesce_writers` with three writer threads over a real tree (`MAX_WRITER_SLOTS` is 2 under loom, so the table runs out and two writers share an in-flight word), and `loom_diag_entry_probe_excludes_and_drains` (the `diag-entry` feature's `optimistic_probe_on` — two probe threads, each on its own `ProbeCell`, against `Shared::quiesce_writers`; `docs/ARCHITECTURE.md` §4.2). Not advisory: loom's first run found two real ordering bugs — the seqlock needed Boehm's fence construction (release fence after the odd store, acquire fence before the validating re-read; MSPC 2012), and pin/advance is a store-buffer (Dekker) pair needing SeqCst fences between each side's store and load.
- **ThreadSanitizer in nightly CI** (`test-tsan` in `nightly.yml`): runs `cargo test -Zbuild-std --target x86_64-unknown-linux-gnu -p expanse-trie --lib sync::`, `cargo test -Zbuild-std --target x86_64-unknown-linux-gnu -p expanse-trie --lib sync32::`, and `cargo test -Zbuild-std --target x86_64-unknown-linux-gnu -p expanse-trie --test linearizability --test test_blobmap --test sync32_stress` with `RUSTFLAGS="-Zsanitizer=thread"` and `TSAN_OPTIONS="suppressions=.github/tsan-suppressions.txt"`. Because TSan suppresses a report when any frame of either thread's backtrace matches, and all trie/leaf mutations execute in the suppressed storage files (`map.rs`, `mutate_map.rs`, `bits.rs`, `slot.rs`, `blobmap.rs`, `strmap.rs`, `bytesmap.rs`, `trie32.rs`), storage data races—including unbracketed mutations racing readers (#477/#479)—are suppressed by their write-side frames. That defect class is guarded deterministically by `NodeAlloc::assert_bracketed()` debug panics and Loom model checks rather than TSan. TSan residual coverage catches data races where *both* stacks stay outside storage files (e.g. synchronization coordination, test harnesses, language bindings), guarded continuously against suppression rot by the committed `tests/tsan_canary.rs` negative control.
- **Miri UB-site census** (`scripts/miri_ub_sites.py`; nightly `miri-ub-sites` in `nightly.yml`): runs each workload in `sync::miri_ub_sites` — two writers, and a reader against a writer, for every wrapper and, for the map and set, in each root regime, plus the map's ordered reads (`first` / `next_after`, `last` / `prev_before`) against a writer in each root regime — in its own Miri process under three checks: `race` (the race detector alone), `alias-sb` and `alias-tb` (the aliasing model alone, Stacked or Tree Borrows). It compares Miri's report with `.github/miri-ub-sites.json`, where an expected site pins the error text and the innermost frame. A site that stops reproducing fails as a mismatch, so a fix flips its entry to `clean` by an explicit edit and a schedule change cannot; so does a different kind of UB, or UB where an entry records `clean`. The innermost frame is recorded but not gated: which access Miri catches follows its schedule, which any change to the interpreted code can move, so a moved frame is a `moved` notice that asks for the record to be refreshed. A run that neither reports UB nor passes is `could-not-check`, never clean. `map_covered_reader_writer` and `set_covered_reader_writer` force covered writes (tree-shrinking removals) under a concurrent reader; built with `occ-stats`, they print `read_cover_overlaps` (`occ_stats::Stat::ReadCoverOverlaps`), the positive control that a clean aliasing result on them came from runs where the reader actually overlapped a covered write. The census runs only on the toolchain and host target the manifest names, since Miri's schedule for a seed depends on both; anywhere else is `could-not-check`. Under `cargo test` the workloads are ordinary threaded tests that check what they read; under Miri they are `#[cfg_attr(miri, ignore)]`, so `miri-full` skips them. `lint` validates the manifest against the module (`--self-test`). The census sees a plain store to published memory only when a reader's load overlaps it with no happens-before edge between them, and the version words order most loads, so two fixes rest instead on source scans in `tests/test_shared_stores.rs`: the covered walks (`insert_with_path_occ`, `remove_occ` and their map forms) reach the edge they own only through `Edge::load_at` and `Edge::store_at`, never by dereferencing `edge_ptr`, and the 32-bit bitmap branch's subarray helpers write a shared subarray only through `word::` stores. Each scan fails when its fix is undone.
- **Thread stress tests** (`sync` module, `cfg(not(miri))`): reader threads hammer lookups for a wall-clock window while a writer churns inserts/removes over cascade-heavy key distributions; every hit must return the exact value the key was mapped to (torn reads surface as garbage values), and the final state is checked against a model plus the invariant validator.
- **Blob-map concurrency** (`SyncExpanseBlobMap`, issue #219): the same stress pattern with key-derived variable-length payloads spanning the inline and arena regimes, plus periodic compaction under churn (retired chunks must stay readable to pinned guards); an overwrite-atomicity test flips one key between two arena payloads and an inline one — a reader may only ever observe a complete state. Deterministic EBR coverage: `sync_blob_guard_view_survives_compaction` (a pinned zero-copy view reads the retired chunk's bytes after compaction) and the Miri-clean `blobmap::tests::deferred_arena_retires_chunks_and_tables` (single-threaded retire/republish round trip through the collector).
- **String-map concurrency** (`SyncExpanseStrMap`, issue #219): churn stress over prefix-clustered keys (suffix splits, in-place value updates, pruning) with periodic whole-tree clears under active readers; an overwrite-atomicity test across a forced suffix split; a small-stack deep-key test proving the deferred teardown stays iterative; Miri-clean `strmap::tests::deferred_strmap_dispose_round_trip` covering every disposal path; and `sync_{blob,str}_wraps_populated_map` regression guards for the slab-migration hazard (wrapping a populated structure must rebuild it through pre-deferred allocators — `NodeAlloc::defer_to` debug-asserts no slab-carved memory exists).
- **Bytes-map concurrency** (`SyncExpanseBytesMap`, issue #362): the same stress pattern over the hash-keyed unordered map — churn with periodic whole-map clears under active readers (every hit must equal the key's full-key FNV-1a hash, so a misresolved bucket or torn read cannot pass), an overwrite-atomicity test on a forced full-collision bucket (in-place value flips racing structural bucket replacements, with a stable sibling entry that must never tear), the Miri-clean `bytesmap::tests::deferred_bytesmap_dispose_round_trip` covering every bucket disposal path, and the `sync_bytes_wraps_populated_map` slab-migration regression guard.

## Visualizer and documentation zero-drift verification (layer 7)

- **Sync test suite** (`crates/expanse/tests/test_visualizer_sync.rs`): Enforces that compiler constants (`ROOT_LEAF_CAP`, `BRANCH_L3_CAP`, `BRANCH_L7_CAP`, `BITMAP_TO_UNCOMPRESSED_THRESHOLD`, `MAX_LEVEL`, `BRANCH_FANOUT`, `CACHE_LINE`, `RAW_ALIGN`) and Callgrind benchmark suite definitions in `benches/instructions.rs` cannot diverge from [`docs/visualizer_data.json`](visualizer_data.json) or [`docs/architecture_visualizer.html`](architecture_visualizer.html).
- **Enforcement**: Runs as part of `cargo test --workspace` on Linux, macOS, and Windows CI. Any undocumented ladder threshold change or renamed benchmark function fails the build immediately.
