# DNS-Shaped Keys: Methodology and Pre-Registration

Status: pre-registered, no data (AGENTS.md §8.8 commit 2; refs #1800). This
file is frozen once the first reference-host run is dispatched: later changes
are appended as dated amendments and nothing above them is edited. It is done
when the suite's `README.md` carries a verdict for every prediction in §4.

## 1. Question

Does an ordered byte-key container of Expanse have a measured advantage, on
keys shaped like domain names, over the two structures a name server would
otherwise use for its zone index? The suite measures the index alone: no wire
parsing, no sockets, no zone-file loading.

The answer gates any DNS server work (§6). No such server exists in this
repository and none is proposed here.

## 2. Arms

| Arm | Structure | Key form | Role |
|---|---|---|---|
| `expanse_ordered` | `ExpanseOrderedBytesMap` | `key_nul` | subject |
| `expanse_direct` | `ExpanseStrMap` | `key_direct` | measures what the ordered map's escape pass costs |
| `btreemap` | `std::collections::BTreeMap<Vec<u8>, u64>` | `key_nul` | twin |
| `qp_trie` | [`qp-trie`](https://github.com/sdleffler/qp-trie-rs) `=0.8.2` (MPL-2.0), `Trie<Vec<u8>, u64>` | `key_nul` | twin |

Every arm stores the same `u64` payload (§8.16). `qp-trie` is already pinned
as a dev-dependency of `expanse-trie` with a crate-scoped licence exception in
`deny.toml`; no dependency is added.

Both key forms are defined and tested in `scripts/dns_name_bounds.py`:
labels lowercased, reversed, each followed by a separator, so byte order is
the canonical name order of RFC 4034 §6.1. `key_nul` separates with `0x00`
and escapes nothing. `key_direct` is NUL-free, which `ExpanseStrMap` requires:
it separates with `0x01` and escapes label octets `0x00..=0x02`.
`ExpanseOrderedBytesMap` stores `key_nul` under its own escape, so every probe
of that arm is scanned and re-encoded into a stack buffer before the lookup
(`with_encoded_key`, `crates/expanse/src/ordered_bytesmap.rs`); `expanse_direct`
skips that pass and is the control for it.

**Which arm can do what.** `qp-trie` 0.8.2 has no predecessor or range call
(`trie.rs`: `get`, `iter_prefix`, `subtrie`, `longest_common_prefix`), and its
traversal is not in byte order (`docs/benchmarks/patricia_comparison/METHODOLOGY.md`
§1). It therefore cannot answer the predecessor operation and is recorded
`NOT_APPLICABLE` there, never as a loss. It runs the other three operations.

**Where a twin can win (§8.3).** Neither twin is denied the metric on the
operations it runs. A B-tree's predecessor is its ordinary search and returns
a borrowed key, while Expanse must rebuild the key bytes from the path; that
is the cell where `btreemap` is most likely to win. `qp-trie` branches on the
first differing nybble and so reads fewer key bytes than Expanse on a miss
that diverges early.

## 3. Workload

**Names.** `scripts/dns_name_bounds.py::gen_names(n)`, seed `NAME_SEED`: six
TLDs, a second-level label of 3 to 16 characters drawn uniformly from
`[a-z0-9]`, and zero to three host names (`www`, `mail`, `ns1`) under it. The
populations are prefixes of one stream. `crates/expanse/tests/test_dns_name_bounds.rs`
reproduces the generator in Rust and pins it against the script.

**The names are synthetic, and that bounds every claim (§6).** Uniform random
labels share no prefix beyond the TLD, so the set has less shared structure
than a real zone. No real name list is used: none was found whose licence and
reproducibility were verified. A real list is a separate amendment, registered
before its data.

**Populations.** n ∈ {10^3, 10^4, 10^5, 10^6}. Predictions are evaluated at
10^5 and 10^6; the two smaller populations are reported as `NOT_PREREGISTERED`.

**Insertion order: both (§8.12.4).** `sorted` is ascending key order, a
B-tree's append path. `shuffled` is a Fisher–Yates permutation from the suite
PRNG. Every result row records its order, every timing prediction is evaluated
on each order separately, and a verdict needs both.

**Probes.** Built and encoded outside the timed region, shuffled, and reused
across rounds. Each probe class is a row of its own; two classes are never
averaged into one figure (§8.6).

| Class | Definition |
|---|---|
| `hit` | a uniformly drawn half of the population |
| `miss_new_sld` | names from the continuation of the generator stream whose second-level name is absent from the population |
| `miss_under_sld` | `<label>.<sld>.<tld>`: a present two-label name drawn uniformly, with one label in front drawn by the generator's label rule from a second seeded stream, rejected on membership |
| `encloser` | a `miss_under_sld` name with k − 1 further labels in front, k uniform in 1..=3 |

`miss_new_sld` is the §8.6 form: same generator, rejected on membership.
`miss_under_sld` is the shape of a name-error answer inside a served zone. The
two end at different depths, which is why they are separate rows.

**Operations.**

| `workload_id` | Operation | Probes | Per arm |
|---|---|---|---|
| `dns_get` | exact lookup, 50% hit | `hit` with `miss_new_sld`; `hit` with `miss_under_sld` | `get` |
| `dns_predecessor` | largest name at or before an absent name, key and value returned | `miss_new_sld`; `miss_under_sld` | `prev_at_or_before_entry_decode_into` into a caller buffer; `ExpanseStrMap::prev_at_or_before_into`; `BTreeMap::range(..=k).next_back()`; `qp_trie` `NOT_APPLICABLE` |
| `dns_closest_encloser` | strip the leftmost label until a lookup hits | `encloser` | one `get` per label; k + 1 lookups per probe, the last one a hit |
| `dns_memory` | live heap after the build | none | requested bytes from an allocator hook on every arm; `mem_used()` beside it for the Expanse arms |
| `dns_predecessor_concurrent` | `dns_predecessor` on `miss_under_sld` at W readers, n = 10^6, sorted build | as above | §5 |

No arm has a longest-prefix-match call, so the closest encloser is the same
loop on every arm. Stripping a label is a prefix slice of the reversed key, at
offsets computed in setup. The predecessor sink folds the value, the returned
key length and the key's last byte, so no arm's key is dead code. The
allocating form `prev_at_or_before_entry` is timed as an extra row
`expanse_ordered_owned` with no prediction.

**Measured region.** Probe loop only. Builds, probe generation, encoding and
`Drop` are outside it.

**Rounds and statistics.** 12 rounds per cell, one process per round, arm
order rotated each round, repetitions calibrated to the 20 ms `MIN_WINDOW` of
`benches/patricia_common`. A timing figure is the geometric mean of the
per-round ratio (Expanse ns ÷ twin ns) with its BCa 95% interval over per-round
log ratios, 2,000 resamples. Reference host, the hybrid-host core pin
(`scripts/bench_pin.sh`), under the bench lock, with load snapshots and the
busy-CPU delta in the artifact (§8.17). A contaminated run is discarded and the
discard disclosed.

## 4. Pre-registration

**What was seen before these predictions were written.** No timing and no
memory figure of any arm on these keys. The inputs are the derived bounds
below, and the `patricia_comparison` suite's results for `ExpanseStrMap`
against `qp-trie` on path keys. The predictions are therefore blind on DNS
keys and not blind on the string engine in general. No result here has had
independent review.

**Derived inputs** (`python3 scripts/dns_name_bounds.py --report`; exact for
the engine, pinned at n = 24 and 2,000 by the Rust test):

| n | key form | stored B/key | shells | suffix leaves | mean levels | lower bound on `mem_used`, B/name | sub-maps above `ROOT_LEAF_CAP` (entries) |
|---|---|---|---|---|---|---|---|
| 10^5 | `key_direct` | 16.59 | 40,636 | 38,193 | 2.22 | 47.51 | 1 (42,209) |
| 10^5 | `key_nul` as stored | 19.19 | 45,328 | 53,153 | 2.39 | 56.16 | 1 (38,629) |
| 10^6 | `key_direct` | 16.62 | 406,032 | 381,697 | 2.23 | 47.62 | 1 (416,923) |
| 10^6 | `key_nul` as stored | 19.22 | 403,542 | 520,527 | 2.42 | 54.56 | 1 (302,744) |

The bound leaves out the one sub-map above `ROOT_LEAF_CAP`, whose bytes the
script does not derive. For `BTreeMap<Vec<u8>, u64>` the script gives
52.6 to 112.0 B/name at 10^5 and 52.7 to 112.0 at 10^6 for `key_nul`,
depending on node fill. The two ranges overlap, so the bounds do not decide
the memory comparison; M1 below is a hypothesis.

**Verdict labels.** For a timing prediction, per cell:
- `PASS`: the interval lies wholly on the predicted side of 1.0, in two
  independent dispatches.
- `REFUTED`: wholly on the other side, in two dispatches.
- `BOUNDARY_RESULT`: the interval spans 1.0 in either dispatch.
- `INTERMEDIATE`: the two dispatches disagree, or only one exists.
- `NOT_APPLICABLE`: the arm has no call for the operation.
- `UNPREDICTED_LOSS`: a cell with no prediction whose interval lies wholly
  above 1.0.

A prediction's overall verdict is `PASS` only if every one of its cells is.
Exact predictions (census, bytes) are `PASS` or `REFUTED` on integer
comparison. Changing a threshold, a probe class, the rounds or the populations
after the first dispatch relabels the affected verdicts `INTERMEDIATE` and
needs fresh runs (§8.19).

**Predictions.** Cells are n ∈ {10^5, 10^6} × {sorted, shuffled} × each probe
class of the operation, unless stated.

| ID | Operation | Against | Prediction |
|---|---|---|---|
| E1 | build | the script | `stats()` shells and suffix leaves of `expanse_direct` and `expanse_ordered` equal the table above; `mem_used()` is at least the script's lower bound; in both orders |
| G1 | `dns_get` | `btreemap` | `expanse_ordered` faster |
| G2 | `dns_get` | `qp_trie` | `expanse_ordered` faster |
| G3 | `dns_get` | `expanse_direct` | `expanse_ordered` slower: the escape pass has a cost |
| N1 | `dns_predecessor` | `btreemap` | `expanse_ordered` faster at n = 10^6 |
| N2 | `dns_predecessor` | `qp_trie` | `NOT_APPLICABLE` |
| L1 | `dns_closest_encloser` | `btreemap` | `expanse_ordered` faster |
| L2 | `dns_closest_encloser` | `qp_trie` | `expanse_ordered` faster |
| M1 | `dns_memory` | `btreemap` | `expanse_ordered` fewer requested bytes in the `sorted` build |
| M2 | `dns_memory` | `qp_trie` | `expanse_ordered` fewer requested bytes, both orders |
| M3 | `dns_memory` | `expanse_direct` | `expanse_direct` has the smaller `mem_used()`, both orders |

**Basis, and what would refute it.**
- G2, L2: on path keys with an 8-byte shared prefix, `ExpanseStrMap` measured
  0.7055 [0.6905, 0.7135] of `qp_trie`'s time at n = 100,000 and
  0.4455 [0.4444, 0.4465] at n = 1,000,000, generator order (workload:
  patricia_string_lookup; measured: i9-12900F reference host, c1b604ad). DNS
  keys are short and share little, which is the regime of that cell.
  `expanse_ordered` adds the escape pass that cell did not have; G2 fails if
  that pass costs more than the margin.
- G1, L1: a hypothesis, unmeasured. A B-tree lookup compares the probe with
  several heap-allocated keys per level; Expanse descends 2.2 to 2.4 string
  levels and compares one suffix. Nothing here measures either cost.
- N1: a hypothesis, unmeasured, and the least certain timing prediction. It
  is stated only at 10^6; the 10^5 cells carry no direction.
- M1: the `sorted` build is where a B-tree's leaves are least full. The
  `shuffled` cells carry no direction.
- M2: `qp_trie` requested 90.59 B/key against 57.36 for `ExpanseStrMap` on the
  8-byte-prefix path keys at n = 1,000,000 (workload: patricia_memory; same
  run). Those keys are longer than DNS keys, so the margin here is unknown.

**Expected losses.** Cells with no direction, where a loss is plausible and
would be reported as measured: `dns_predecessor` at 10^5 against `btreemap`;
`dns_memory` against `btreemap` in the `shuffled` build; `expanse_ordered_owned`
on every predecessor cell, since it allocates per call. G3 is a predicted loss
of the subject arm against its own control.

## 5. Concurrent readers

`SyncExpanseOrderedBytesMap::prev_at_or_before_decode_into` runs under the
writer lock; only its point `get` is optimistic (`crates/expanse/src/sync.rs`).
A server answering from zone snapshots would instead share an immutable
`ExpanseOrderedBytesMap` by reference. This harness sizes the difference. It
is a separate file (§8.15), read-only, with no writer thread.

| Arm | Call |
|---|---|
| `shared_ref` | `ExpanseOrderedBytesMap::prev_at_or_before_entry_decode_into` through `&` from W threads |
| `sync_locked` | `SyncExpanseOrderedBytesMap::prev_at_or_before_decode_into` |
| `sync_get` (control) | `SyncExpanseOrderedBytesMap::get` on `hit` probes |

W ∈ {1, 2, 4, 8}, builds interleaved within each round, 8 rounds, pin `0-15`
(the reference host's P-core logical CPUs) for every arm. The pin is part of
each figure: a lock-serialised arm moves with the pin (§8.20.5), so these
cells are comparable with each other and with nothing taken under another pin.
Throughput is operations per second summed over readers; S(W) is throughput at
W over throughput at 1, with a BCa 95% interval over rounds. Verdicts need two
dispatches, as in §4.

| ID | Arm | Prediction |
|---|---|---|
| C1 | `sync_locked` | does not scale: the upper bound of S(8) is below 2 |
| C2 | `shared_ref` | scales: the lower bound of S(8) is above 4 |
| C3 | `sync_get` | scales: the lower bound of S(8) is above 4 |

The bounds 2 and 4 are chosen, not derived: 4 is half of linear at 8 readers.
C3 is the control. If C3 fails, the host or the pin limits scaling and C1 says
nothing about the lock. The harness also reports `shared_ref` throughput over
`sync_locked` throughput at W = 8 with its interval. An optimistic predecessor
(rejected in hand-over-hand form in #900) is worth reopening only if the lower
bound of that ratio is at least 2 and a caller cannot use snapshots; this suite
measures the first condition and not the second.

## 6. Decision and claims ceiling

- **No winning cell ends the DNS line of work.** A winning cell is a `PASS` on
  G1, N1 or L1 together with no `REFUTED` against `qp_trie` on the same
  operation.
- **"A measured advantage to build on"** requires G1 and N1 both `PASS`: exact
  lookup and the predecessor are the two index operations an authoritative
  answer and its denial of existence use. L1, M1 and M2 are reported and do not
  enter the decision.
- **Ceiling.** Every verdict is about these synthetic names, these two twin
  implementations at these versions, one host, and single-threaded reads
  (§5 apart). None is a claim about real zones, about B-trees or QP-tries in
  general, or about a name server's throughput.

## 7. Not in this commit

The harnesses, their `# Workload shape` tables, the `.github/bench-suites.json`
entries, `run.sh`, the suite `README.md` and every result arrive with the data
(§8.8 commit 3).

## Amendments

### A1 (2026-11-27): harness construction, before the first dispatch

Written with the harnesses, before any reference-host run. Nothing in §1 to §7
is edited; where this section and those disagree, this section is what was run.

**What had been seen when A1 was written.** No reference-host figure. The
harnesses were smoke-run on a development laptop (`--quick`, and one full-size
round of each to size the run) with their timing rows not displayed, with one
exception: while the artifact shape was checked, one `--quick` cell was read
(`dns_get`, n = 1,000, sorted, `hit+miss_new_sld`, three rounds, on a laptop
whose load average was above 30): 62.6 ns per lookup for `expanse_ordered`,
29.8 for `expanse_direct`, 68.3 for `btreemap`, 17.6 for `qp_trie`. The
memory census is deterministic, and its `--quick` output at n = 1,000 and
10,000 was read: at 10,000 names `expanse_ordered` requested 69.0 B/name
sorted and 73.1 shuffled, `btreemap` 80.3 and 67.3, `qp_trie` 85.1 in both.
While the README generator was tested on that `--quick` output, its tables
at n = 1,000 and 10,000 were read too. At 10,000 names on the laptop,
`expanse_ordered` took 0.68 to 0.77 of `btreemap`'s time on `dns_get`, 1.38
to 1.43 of `qp_trie`'s, and 1.36 to 1.60 of `btreemap`'s on the predecessor;
with 0.1 s windows S(8) read 3.9 for `clone_per_reader`, 0.15 for
`sync_locked` and 0.24 for `sync_get`.

Every prediction was locked in §4 before any of this and none is changed;
those two populations carry no prediction, and a loaded laptop is not the
reference host. What was seen points against G2 and C3, which stay as written.

**A1.1 `shared_ref` cannot be built; `clone_per_reader` replaces it.**
`ExpanseOrderedBytesMap` is `Send` and not `Sync`: its allocator handle has one
owner (`crates/expanse/src/alloc.rs`, `NodeAlloc`), so a `&` to the map cannot
cross threads and the §5 arm does not compile. Each reader thread instead owns
a `Clone` of the map, made before the cell and outside its window. C2 and the
W = 8 throughput ratio of §5 read `clone_per_reader` where they say
`shared_ref`. The consequence is part of the answer to §1: serving predecessor
lookups from a snapshot today costs one copy of the index per reader thread,
or needs a shareable read-only view the crate does not have.

**A1.2 `sync_reader_get`, an extra row with no prediction.** The one-shot
`SyncExpanseOrderedBytesMap::get` that §5 names as the control registers a
reader on every call (`crates/expanse/src/sync.rs`, "the per-call registry
lock"), and the smoke run above showed it not scaling. `sync_get` stays the
C3 control exactly as registered. Beside it, `sync_reader_get` makes the same
lookups through an `OrderedBytesReader` each thread registers once. It decides
nothing in §5: if C3 fails, C1 still says nothing about the lock, and this row
shows whether the per-call registration or the host is the reason.

**A1.3 Parameters §3 and §5 left open, fixed here.**
- Probes: n/2 per class. `encloser` probes are their own draw of the
  `miss_under_sld` shape from a third stream, not the `miss_under_sld` probes
  extended.
- `dns_get` has two probe mixes per (n, order), so G1 to G3 have eight cells
  each. A ratio is the first-named arm's ns per operation over the second's:
  below 1.0 the first is faster. G3 predicts `expanse_ordered` over
  `expanse_direct` above 1.0.
- `dns_closest_encloser` is timed per probe (k + 1 lookups), not per lookup.
- `dns_memory` counts the requested `Layout::size` of every allocation the
  build left live, so an Expanse arm is charged its slab pages whole and
  `mem_used()` is reported beside that figure, not in place of it.
- Concurrent cells: a 1 s window per (arm, W) after one discarded 0.2 s
  single-reader pass per arm. Reader threads are not placed one by one: they
  run inside the affinity mask the process inherits, which each row records.
- Each timed process takes one round of every (n, order, class) cell of its
  harness; its load window covers the process.

**A1.4 Artifacts.** The first dispatch writes `results/baseline_*.json`, the
second the same files renamed `baseline_*_run2.json`.

### A2 (2026-11-28): a pre-encoded lookup arm on `dns_get`, after the verdicts

Written after both dispatches of the suite were read and their verdicts
published. Nothing in §1 to §7 or A1 is edited, and no verdict of §4 is
re-evaluated: G1 to G3 stay as judged on `baseline_get.json` and
`baseline_get_run2.json`, which this amendment does not replace.

**Why.** G3 shows that `expanse_ordered` pays for the key form, and G2 that it
loses to `qp_trie`. `ExpanseOrderedBytesMap::get` re-encodes every probe that
holds a `0x00` or `0x01` octet before it descends, and every `key_nul` probe
holds one. `expanse_direct` removes that pass, but it also stores a different
key (`key_direct`), so G3 cannot say how much of the difference is the pass
and how much the stored key. The new arm separates the two.

**A2.1 The arm.** `expanse_ordered_pre_encoded` reads the same map as
`expanse_ordered`, built once per cell. Its probes are the `key_nul` probes
encoded outside the timed window with `expanse_trie::domain::escape_encode`,
the encoding the map applies itself, and looked up with
`as_inner().get(..)`, which descends without re-encoding. Same names, same
probe order, same hit set; its hit count and value sum are checked against
`expanse_ordered`'s before timing. `dns_get` then times five arms per round,
the order rotated by the round over five.

**A2.2 What had been seen when A2 was written.** Every figure of the suite's
README, in particular `expanse_ordered` over `qp_trie` 1.03 to 1.42 and
`expanse_direct` over `qp_trie` 0.63 to 0.75 at n = 1,000,000 and at or below
1.0 at n = 100,000. An instruction-count profile of the lookup, taken on a
development machine and not committed (unsourced here, and it decides nothing):
about 548 and 594 instructions per lookup for `expanse_ordered` at n = 1,000
and 1,000,000, about 269 and 316 with the probe encoded beforehand, about 265
and 309 for `expanse_direct`. No wall-clock figure of the new arm on any host.

**A2.3 Predictions.** A ratio is the first-named arm's ns per operation over
the second's, read under the rule of §4: a cell is PASS only when its interval
lies on the predicted side of 1.0 in both dispatches.
- P1: `expanse_ordered_pre_encoded` over `expanse_ordered` is below 1.0 in
  all eight cells at n ∈ {100,000, 1,000,000}.
- P2: `expanse_ordered_pre_encoded` over `qp_trie` is below 1.0 in the four
  cells at n = 1,000,000.
- No prediction, reported: the same ratio at n = 100,000, and
  `expanse_ordered_pre_encoded` over `expanse_direct` and over `btreemap`.

The instruction counts above predict P1's direction and are silent on P2: at
n = 1,000,000 a stored `key_nul` sends more misses to a second level than a
stored `key_direct` does, and what that costs in time is not measured.

**A2.4 What it decides.** Nothing in §6. P1 and P2 say whether a lookup entry
point that takes an already encoded key is worth proposing for callers that
hold their probes in stored form; they are not a claim about `get` as shipped,
which re-encodes.

**A2.5 Artifacts.** `dns_get` as amended writes `results/baseline_get_a2.json`,
and the second dispatch's file is renamed `baseline_get_a2_run2.json`. The
dispatch runs the whole suite; the other four artifacts of those two runs are
not read and not committed.

### A3 (2026-11-28): a C qp-trie arm from a name server, after A2

Written after A2's verdicts were published. Nothing in §1 to §7, A1 or A2 is
edited and no earlier verdict is re-evaluated.

**Why.** Both twins so far are general-purpose Rust containers. Knot DNS, an
authoritative name server, keeps a zone's names in a qp-trie
(`zone_tree_t` holds a `trie_t`: `src/knot/zone/zone-tree.h` at the pinned
commit), so that trie is a structure a name server actually answers from.
A3 adds it as a third twin. It does not add a name server: the arm is the
index alone, called from the suite's harness.

**A3.1 The arm.** `knot_qp` is `src/contrib/qp-trie/trie.c` of Knot DNS
v3.6.2 (commit `a6dada04`, GPL-2.0-or-later), pinned as the submodule
`third_party/knot` and compiled unmodified, with the two allocator files it
calls (`contrib/mempattern.c`, `contrib/ucw/mempool.c`).
- Key form `key_nul`, the same bytes the other twins hold. Knot's header
  describes its own lookup format as labels from root to leaf separated by
  zero bytes, which is that form. Values are the suite's `u64`, stored in the
  trie's pointer-sized value word.
- Built with `-O3 -DNDEBUG -std=gnu11` and no `-march`, so the C arm and the
  Rust arms share the toolchain's default instruction-set level.
- Called through the C ABI with no cross-language inlining: every `knot_qp`
  lookup is one call into `trie_get_try` or `trie_get_leq`, where a Rust arm's
  lookup may be inlined into the probe loop. That is a cost of the arm as
  measured here and is not corrected for.
- Licence. The repository holds a submodule pointer and no Knot source. The
  binaries that link it are built on the benchmark host and are not
  distributed. The wrapper (`crates/expanse-dns-bench`) is written against
  Knot's public header; the trie's implementation was not read.

**A3.2 Harnesses.** A detached crate, `crates/expanse-dns-bench`, with four
binaries that reuse `benches/dns_common` (names, key forms, probe classes,
builds, the one-round timing step) and add the arm. One round per process,
arm order rotated by the round, 12 round processes, the paired per-round
ratio and its BCa interval as in §3. The crate's release profile is the root
workspace's bench profile.

| Binary | Arms | Artifact |
|---|---|---|
| `dns_c_get` | `expanse_ordered`, `expanse_ordered_pre_encoded`, `expanse_direct`, `qp_trie`, `knot_qp` | `baseline_c_get.json` |
| `dns_c_predecessor` | `expanse_ordered`, `expanse_direct`, `btreemap`, `knot_qp` | `baseline_c_predecessor.json` |
| `dns_c_closest_encloser` | `expanse_ordered`, `expanse_direct`, `qp_trie`, `knot_qp` | `baseline_c_closest_encloser.json` |
| `dns_c_memory` | `expanse_ordered`, `expanse_direct`, `btreemap`, `qp_trie`, `knot_qp` | `baseline_c_memory.json` |

- Exact lookup and the closest encloser are the loops of `dns_get` and
  `dns_closest_encloser`, one `trie_get_try` per lookup on the new arm.
- Predecessor. `trie_get_leq` returns the value and not the key. The arm's
  value is the name's index, and the harness reads the key from its own table
  of names through that index, so the sink reads value, key length and last
  key byte on every arm. The Expanse arms rebuild the key bytes into a buffer
  and `btreemap` returns a borrowed key, as in `dns_predecessor`.
- Memory. The Rust arms are counted as in `dns_memory` (requested bytes
  through a `GlobalAlloc` hook). `knot_qp` is built on a `knot_mm_t` whose
  callbacks record the requested size of every live allocation, which is the
  same quantity. Control: the count is zero before the build and zero again
  after `trie_free`, or the row is void.
- Every arm's answers are checked against the others before timing.

A separate dispatch token, `dns_names_c`, runs these four binaries alone.

**A3.3 What had been seen when A3 was written.** Every figure of the suite's
README. No timing and no memory figure of `knot_qp` on any host: the wrapper's
two unit tests (agreement with `BTreeMap` on lookup and predecessor at
n = 2,000, and the allocation counters returning to zero) had run, and they
measure nothing. The memory prediction uses the node sizes of the published
qp-trie design (a 16-byte leaf, a 16-byte branch, one copied key per leaf),
recalled and not cited here, with the suite's mean key length of 16.6 bytes:
about 50 to 55 requested bytes per name.

**A3.4 Predictions.** Ratios as in §4: the first-named arm's ns per operation
over the second's, PASS only when the interval lies on the predicted side of
1.0 in both dispatches. Cells are (insertion order × probe class) at the
stated population.
- K0, control: `expanse_ordered` over `qp_trie` on `dns_c_get` is above 1.0 in
  the four cells at n = 1,000,000, as G2 found in the other build. If it is
  not, this crate's build of the Expanse arms differs from the suite's and
  K1, K4 and K5 are labelled INTERMEDIATE whatever they read.
- K1: `expanse_ordered` over `knot_qp`, exact lookup, is above 1.0 (Expanse
  slower) in the four cells at n = 1,000,000.
- K2: `expanse_direct` over `knot_qp`, exact lookup, is below 1.0 in the four
  cells at n = 1,000,000.
- K3: `expanse_ordered_pre_encoded` over `knot_qp`, exact lookup, is below 1.0
  in the four cells at n = 1,000,000.
- K4: `expanse_ordered` over `knot_qp`, closest encloser, is above 1.0 in the
  four cells at n ∈ {100,000, 1,000,000}.
- K5: `expanse_ordered` over `knot_qp`, predecessor, is above 1.0 in the four
  cells at n = 1,000,000. Held with the least confidence of the six: nothing
  seen so far measures a qp-trie's predecessor.
- KM1: at n = 1,000,000, `knot_qp` holds fewer requested bytes per name than
  `expanse_ordered` in both insertion orders. Exact counts, no interval.
- No prediction, reported: every ratio at n ≤ 100,000 not named above,
  `qp_trie` over `knot_qp`, `expanse_direct` over `knot_qp` on the predecessor
  and the closest encloser, and the memory rows at the other populations.

K1, K4, K5 and KM1 predict that Expanse loses. K2 and K3 carry A2's result
against the Rust `qp-trie` over to the C one, and what the call boundary and
Knot's own layout do to that is the open part.

**A3.5 What it decides.** Nothing in §6, whose decision stands on the two
original twins. The ceiling of §6 is extended by one implementation and no
further: these synthetic names, Knot's trie at this version called through
the C ABI, one host, single-threaded reads. It is not a claim about Knot DNS
as a server, about its query path, or about qp-tries in general.

**A3.6 Not in A3.** BIND 9's qp-trie (`lib/dns/qp.c`). It is not a standalone
file: it builds inside BIND's `libisc` and `libdns`, which need development
headers the reference host does not have. It is left to a later amendment.

### A4 (2026-11-28): BIND 9's qp-trie, the amendment A3.6 left open

Written after A3's harnesses were pushed and before A3's reference-host
results were read. Nothing in §1 to §7 or A1 to A3 is edited and no earlier
verdict is re-evaluated.

**Why.** BIND 9 is the other name server whose zone index is a qp-trie
(`lib/dns/qp.c`), and unlike Knot's it has a lookup that returns a name's
closest ancestor in one call. A4 adds it as a fourth twin, again the index
alone and not the server.

**A4.1 The build.** BIND's trie cannot be compiled alone: it lives in
`libdns` on top of `libisc`. `scripts/fetch_bind.sh` builds both under a
directory of the run's own, and installs nothing on the host:
- BIND 9.20.31, from the release tarball at `downloads.isc.org`, pinned by
  SHA-256 in the script (`9bfecd50…4122f`). ISC's detached signature on that
  file was verified once, by hand, against ISC's published key block; the
  script checks the hash, not the signature. MPL-2.0. No BIND source is in
  the repository.
- The development headers of liburcu, libuv, OpenSSL and libcap come from the
  distribution's `-dev` packages, fetched with `apt-get download` and unpacked
  beside the build. The libraries linked are the host's own runtime files.
- `./configure` with the optional features off and `CFLAGS="-g -O3"` in place
  of its default `-O2`. BIND's `REQUIRE` / `INSIST` checks stay on, as in a
  release build of the server; Knot's arm is built with its assertions off.
- The arm is the single-threaded `dns_qp_t`, not the concurrent
  `dns_qpmulti_t`, and is compacted once after the load
  (`dns_qp_compact(DNS_QPGC_ALL)`), as BIND's own `tests/bench/qplookups.c`
  does.
- The wrapper (`c/bind_shim.c`) is written against `dns/qp.h` and the usage in
  that benchmark program; `qp.c` was not read.

**A4.2 What the trie stores, and what the arm is charged.** BIND's trie holds
no key bytes. A leaf is a pointer and a 32-bit integer, and the trie asks its
caller for the leaf's key. The arm therefore keeps one record per name,
allocated from the trie's memory context: the name in wire form, one offset
per label, and a six-byte header. The leaf's integer is the name's index,
which is the suite's value. Lookups take a `dns_name_t` prepared outside the
timed window, the form libdns's callers hold; the names are the suite's,
converted from `key_nul` to wire form.

Every `bind_qp` lookup is two calls with no inlining across them: the shim's
entry point, then libdns's exported function in a shared library.

**A4.3 Arms.** The four binaries of A3, built with the crate's `bind`
feature, gain these arms and keep A3's; the artifacts are
`baseline_c_bind_*.json` and the dispatch token is `dns_names_c_bind`. A3's
artifacts are not replaced.

| Binary | Added arm | Call |
|---|---|---|
| `dns_c_get` | `bind_qp` | `dns_qp_getname`: converts the name to a trie key on every call, as `expanse_ordered` re-encodes its probe |
| `dns_c_get` | `bind_qp_keyed` | `dns_qp_getkey` with the key computed outside the window, the counterpart of `expanse_ordered_pre_encoded` |
| `dns_c_predecessor` | `bind_qp` | `dns_qp_lookup` with an iterator, then `dns_qpiter_current`; the key is read from the harness's table through the index, as for `knot_qp` |
| `dns_c_closest_encloser` | `bind_qp` | the loop every arm runs: one `dns_qp_getname` per label |
| `dns_c_closest_encloser` | `bind_qp_lookup` | one `dns_qp_lookup` on the full name, which returns the closest ancestor itself |
| `dns_c_memory` | `bind_qp` | `isc_mem_inuse` of the trie's context after the load and the compaction: the sizes requested of it for the trie's chunks and metadata and for the name records. Control: zero after the trie and the records are freed |

`bind_qp_lookup` is outside the rule of §3 that every arm runs the same
closest-encloser loop: it is the one arm with a call for the operation, and
it is reported as that. No Expanse arm has such a call.

A probe below the smallest name has no predecessor. BIND's iterator then
rests on another leaf and the arm folds that leaf's value; the other arms
fold nothing. The harness counts those probes per cell (`no_predecessor`)
and checks every other answer against `BTreeMap`'s.

**A4.4 What had been seen when A4 was written.** Every figure of the suite's
README. For `knot_qp`: the uncommitted smoke run of A3's binaries on a
development machine at n = 1,000 and 10,000 (there `knot_qp` was slower than
the Rust `qp_trie` on lookups and held about 46 requested bytes per name);
A3's first reference-host run had finished and its artifacts had not been
opened. For `bind_qp`: the wrapper's unit tests (agreement with `BTreeMap` on
every call above at n = 2,000, and the context returning to zero), run in a
container on a build host, which measure nothing. No timing and no memory
figure of `bind_qp` on any host. The memory prediction uses the 12-byte node
BIND's design notes describe, recalled and not cited here, with a name record
of about 27 bytes: about 50 to 55 requested bytes per name.

**A4.5 Predictions.** Ratios and the PASS rule as in A3.4.
- B0, control: `expanse_ordered` over `qp_trie` on `dns_c_get` is above 1.0 in
  the four cells at n = 1,000,000. If it is not, B1 and B3 are labelled
  INTERMEDIATE whatever they read.
- B1: `expanse_ordered` over `bind_qp`, exact lookup, is below 1.0 (Expanse
  faster) in the four cells at n = 1,000,000. BIND's lookup converts the
  probe to a key and rebuilds the leaf's key to compare, behind two calls
  and with its checks on.
- B2: `expanse_direct` over `bind_qp`, exact lookup, is below 1.0 in the same
  four cells.
- B3: `expanse_ordered` over `bind_qp_lookup`, closest encloser, is above 1.0
  (Expanse slower) in the four cells at n ∈ {100,000, 1,000,000}: one call
  against a loop of three lookups on average.
- BM1: at n = 1,000,000, `bind_qp` holds fewer requested bytes per name than
  `expanse_ordered` in both insertion orders. Exact counts, no interval.
- No prediction, reported: the predecessor (nothing seen so far measures
  BIND's iterator path), `expanse_ordered_pre_encoded` over `bind_qp_keyed`,
  every Expanse arm over the looped `bind_qp` on the closest encloser,
  `expanse_direct` over `bind_qp_lookup`, `knot_qp` and `qp_trie` over each
  BIND arm, and every ratio at n ≤ 100,000 not named above.

B3 and BM1 predict that Expanse loses.

**A4.6 What it decides.** Nothing in §6. The ceiling is A3.5's with one more
implementation: BIND's trie at this version, built and called as above, on
these synthetic names, one host, single-threaded reads. It is not a claim
about BIND as a server, whose query path uses the concurrent variant of the
trie and does more than this lookup.

### A5 (2026-11-29): a DNS name map and a one-descent ancestor lookup, after A3 and A4

Written after A3's and A4's verdicts were published. Nothing in §1 to §7 or
A1 to A4 is edited and no earlier verdict is re-evaluated.

**Why.** A4 found the default lookup slower than BIND's, and A3 and A4 found
the closest-encloser loop slower than both name-server tries. G3 and A2 had
already put the first on the per-lookup escape pass. Two additions to the
engine crate answer those two results, and A5 measures them:
- `ExpanseStrMap::get_longest_prefix(key, sep)`: the longest stored prefix
  of a key that ends at a separator, found in one descent. The walk records
  the node of each level it passes and then tries the candidate prefixes
  longest first, one lookup each in the single level that would hold it.
- `ExpanseDnsMap` (`crates/expanse/src/dns.rs`): a map keyed by wire-form
  names. It parses the wire name and writes the stored key in one pass into
  a stack buffer on every call. The stored key is `key_direct`'s form
  (reversed labels, lower case, `0x01` after each label, label octets
  `0x00..=0x02` escaped), so the structure it builds is `expanse_direct`'s.

**A5.1 The arm.** `expanse_dns`, added to three of the `dns_c_*` binaries
built with the `bind` feature, so both name-server tries are timed beside it
in one process. Its probes are the suite's names in wire form, and the
conversion from wire form to the stored key is inside the timed window.

| Binary | Call | 
|---|---|
| `dns_c_get` | `ExpanseDnsMap::get(wire)` |
| `dns_c_closest_encloser` | one `ExpanseDnsMap::closest_encloser(wire)` on the full name |
| `dns_c_predecessor` | `ExpanseDnsMap::predecessor(wire)`, which returns the value; the key is read from the harness's table through it, as for `knot_qp` and `bind_qp` |

What each twin is handed, which is not the same on every arm: `bind_qp`
takes a prepared `dns_name_t` and converts it to its trie key on every call;
`knot_qp` takes its lookup key ready-made, with no conversion from wire form
in the window; `expanse_dns` parses and converts the wire name on every call.
The census is not repeated: the map's structure is `expanse_direct`'s, whose
bytes A3 and A4 already publish.

The artifacts are `baseline_c_dns_*.json` and the dispatch token is
`dns_names_c_dns`. A3's and A4's artifacts are not replaced.

**A5.2 What had been seen when A5 was written.** Every figure of the suite's
README, A3's and A4's sections included, and the Knot arm's difference
between the two builds. For the new code: its unit tests (agreement with a
loop of `get` calls, and with a model in canonical order), which measure
nothing. No timing of `get_longest_prefix`, of `ExpanseDnsMap` or of the
`expanse_dns` arm on any host.

**A5.3 Predictions.** Ratios and the PASS rule as in A3.4. All of them
predict that Expanse wins.
- D1: `expanse_dns` over `bind_qp`, exact lookup, is below 1.0 in the four
  cells at n = 1,000,000.
- D2: `expanse_dns` over `knot_qp`, exact lookup, is below 1.0 in the same
  four cells.
- D3: `expanse_dns` over `bind_qp_lookup`, closest encloser, is below 1.0 in
  the four cells at n ∈ {100,000, 1,000,000}.
- D4: `expanse_dns` over `knot_qp`, closest encloser, is below 1.0 in the
  same four cells.
- D5: `expanse_dns` over `bind_qp` and over `knot_qp`, predecessor, is below
  1.0 in the four cells at n = 1,000,000, eight ratios in all.
- D6: `expanse_dns` over `expanse_direct`, closest encloser, is below 1.0 in
  the four cells at n ∈ {100,000, 1,000,000}: one descent against the loop,
  with the conversion paid once instead of never.
- No prediction, reported: exact lookup at n = 100,000, `expanse_dns` over
  `expanse_direct` on exact lookup (what the conversion costs), and every
  ratio at n ≤ 10,000.

D1 is the least certain: on the `hit+miss_under_sld` cells `expanse_direct`
leads `bind_qp` by about 30 ns, and the conversion comes out of that.

**A5.4 What it decides.** "Faster than both name-server tries on the three
lookups" requires D1 to D5 all PASS. A5 says nothing about memory, where
both tries hold fewer bytes per name (KM1, BM1) and nothing here changes
that. The ceiling is A4.6's.

### A6 (2026-11-29): every timed arm reads its probes from one buffer, after A5

Written after A5's verdicts were published. Nothing in §1 to §7 or A1 to A5
is edited, and A5's verdicts stand as recorded on A5's harness.

**Why.** A5 reported `expanse_dns` over `expanse_direct` on exact lookup with
no prediction, as what the wire-name conversion costs. It was about 20 ns at
n = 1,000 and 57 to 84 ns at n = 1,000,000, and a conversion that touches
only the probe and the stack has no reason to cost more in a larger map.
The `dns_c_*` harnesses did not store every arm's probes alike:
- `bind_qp`, `bind_qp_keyed` and `bind_qp_lookup` read their names from one
  shared block (`BindNames`, A4);
- every other arm read a `Vec<Vec<u8>>`, one heap allocation per probe;
- `expanse_dns`'s vector was built by `wire_from_key_nul`, which allocates
  and frees one vector per label before it allocates the name.
Where an allocator puts a million small vectors is not part of any arm, and
it was not the same for every arm. This is a defect of the harness's
`arm_symmetry`, introduced with A3 and A5, and A6 removes it.

**A6.1 The change.** In `dns_c_get`, `dns_c_predecessor` and
`dns_c_closest_encloser`, every timed pass of every Rust-called arm reads its
probes from a `Block` (`crates/expanse-dns-bench/src/lib.rs`): the probe
byte strings copied into one buffer, in probe order, with an array of end
offsets. Probe sets, probe order, builds, checks and the timed calls are
unchanged, and the BIND arms are unchanged. `dns_c_memory` times nothing and
is unchanged. The suite's group-4 harnesses under `crates/expanse/benches/`
are not changed: they hold no arm that reads a block.

From this commit the three binaries cannot reproduce A3's, A4's or A5's
artifacts; those are records of the harness at their own commits. The
`--dns` mode of the runner writes `baseline_c_dns_a6_*.json`, and A5's
`baseline_c_dns_*.json` are not replaced. The dispatch token stays
`dns_names_c_dns`.

**A6.2 What had been seen when A6 was written.** Everything A5 published.
Also a scratch diagnostic, one arm per process, on a 72-thread Xeon E5-2697
v4 build host that is not the reference host, at n = 1,000,000, best of 20
passes, uncommitted and unsourced as a published figure: the conversion
alone at about 88 ns per name over the harness's vectors and about 31 ns
over the same names in one buffer; the whole lookup about 40 ns faster from
the buffer. A copy of the stored key in overlapping 16-byte stores against
one in aligned 8-byte stores before the lookup showed no difference, so the
diagnostic does not point at how the key is written. The cause of the
difference between the two storages is unmeasured: no counter was read. No
run of the changed harness on the reference host.

**A6.3 Predictions.** Ratios and the PASS rule as in A3.4, read on A6's
artifacts only.
- E0: `expanse_dns` over `expanse_direct`, exact lookup, is below 1.35 in
  the four cells at n = 1,000,000 (A5: 1.46 to 1.55). This is the test of
  A6's reading of A5; if it is not PASS the storage was not the cost.
- E1: `expanse_dns` over `bind_qp`, exact lookup, is below 1.0 in the four
  cells at n = 1,000,000.
- E2: `expanse_dns` over `knot_qp`, exact lookup, is below 1.0 in the same
  four cells.
- E3: `expanse_dns` over `bind_qp_lookup` and over `knot_qp`, closest
  encloser, is below 1.0 in the four cells at n ∈ {100,000, 1,000,000},
  eight ratios in all.
- E4: `expanse_dns` over `bind_qp` and over `knot_qp`, predecessor, is below
  1.0 in the four cells at n = 1,000,000, eight ratios in all.
- No prediction, reported: every other ratio A5 reported.

E1 on the two `hit+miss_under_sld` cells is the least certain: there
`expanse_direct` and `bind_qp_keyed` were level in A5 and BIND's own
conversion cost about 31 ns. E2 and E4 change both arms of the ratio, since
`knot_qp` reads a block too.

**A6.4 What it decides.** "Faster than both name-server tries on the three
lookups" is read on A6's artifacts and requires E1 to E4 all PASS. A5's
reading on A5's harness is not withdrawn; it is the same claim on a harness
with the defect above, and both are published. Nothing here concerns
memory. The ceiling is A4.6's.

### A7 (2026-11-29): the DNS name map's key assembled in whole words, after A6

Written after A6's verdicts were published. Nothing in §1 to §7 or A1 to A6
is edited, and A5's and A6's verdicts stand as recorded.

**Why.** A6's E0 was REFUTED: probe storage was not what the wire-name
conversion costs in a large map. A scratch probe on the reference host then
read counters per lookup, at n = 1,000,000 on `hit+miss_under_sld` probes,
one process, arms interleaved, best of ten passes, uncommitted and unsourced
as a published figure. `cpu_core/ld_blocks.store_forward/` was about 0.04
per lookup with a prepared key, 6.9 with the key copied to the stack in
overlapping 16-byte stores before the lookup, 0.2 with the same copy in
aligned 8-byte stores, and 10.6 through `ExpanseDnsMap::get`; the two arms
with blocked loads were about 80 ns slower than the prepared key and the
aligned copy about 6 ns slower. The map loads the key eight bytes at a
time, and the encoder wrote it as overlapping 16-byte stores.

**A7.1 The change.** `ExpanseDnsMap` at commit `cf59edc2`: a name with
nothing to escape is converted in one pass, each label moved to its place by
a byte shuffle and merged into sixteen-byte words that are loaded and stored
whole (SSSE3 found at run time on x86-64, NEON on AArch64). The harness is
A6's, unchanged. The `--dns` mode of the runner writes
`baseline_c_dns_a7_*.json`; A5's and A6's artifacts are not replaced. The
dispatch token stays `dns_names_c_dns`.

**A7.2 What had been seen when A7 was written.** Everything A6 published,
and the probe above. On the same probe, the changed map: `ExpanseDnsMap::get`
about 189 ns per lookup on `hit+miss_under_sld` and 143 ns on
`hit+miss_new_sld` against 158 and 124 for the prepared key, with blocked
loads at the prepared key's level. The probe holds no BIND or Knot arm, no
predecessor and no closest-encloser lookup, and one build order. No run of
the suite's harness at this commit on any host.

**A7.3 Predictions.** Ratios and the PASS rule as in A3.4, read on A7's
artifacts only.
- F0: `expanse_dns` over `expanse_direct`, exact lookup, is below 1.30 in
  the four cells at n = 1,000,000 (A6: 1.46 to 1.54).
- F1: `expanse_dns` over `bind_qp`, exact lookup, is below 1.0 in the four
  cells at n = 1,000,000.
- F2: `expanse_dns` over `knot_qp`, exact lookup, is below 1.0 in the same
  four cells.
- F3: `expanse_dns` over `bind_qp_lookup` and over `knot_qp`, closest
  encloser, is below 1.0 in the four cells at n ∈ {100,000, 1,000,000},
  eight ratios in all.
- F4: `expanse_dns` over `bind_qp`, predecessor, is below 1.0 in the four
  cells at n = 1,000,000.
- F5: `expanse_dns` over `knot_qp`, predecessor, is below 1.0 in the same
  four cells.
- No prediction, reported: every other ratio A5 reported.

F1 on the shuffled `hit+miss_under_sld` cell and F5 on the sorted
`miss_new_sld` cell are the least certain. On the first, A6 has `bind_qp`
at 187 ns and the probe puts the map within a few nanoseconds of that. On
the second, A6 has `knot_qp` at 347 ns and the map at 420 ns, and the
conversion was at most about 80 ns of that.

**A7.4 What it decides.** "Faster than both name-server tries on the three
lookups" is read on A7's artifacts and requires F1 to F5 all PASS. Nothing
here concerns memory. The ceiling is A4.6's.

### A8 (2026-12-02): a 12-byte suffix-leaf header, after A7

Written after A7's verdicts were published. Nothing in §1 to §7 or A1 to A7
is edited, and their verdicts stand as recorded.

**Why.** KM1 and BM1 passed: both name-server tries hold fewer bytes per name
than any Expanse arm. `scripts/dns_name_bounds.py` attributes the DNS name
map's bytes at n = 1,000,000 (`key_direct`, the map's stored form) as 19.49
B/name of node shells, 17.41 of sub-maps in root-leaf state, and 10.72 of
suffix leaves; the measured `mem_used()` of 56.05 B/name (A3's artifacts)
leaves 8.43 for the one sub-map above `ROOT_LEAF_CAP`. Of the 10.72, 1.02 are
key bytes, 6.11 are the 16-byte header and 3.59 are rounding to 16 bytes:
288,437 of the 381,697 leaves carry one to thirteen bytes behind a header that
spends eight on a length.

**A8.1 The change.** `StrSuffix` becomes `{ value: u64, len: u32 }` and the
key bytes start at offset 12, in the padding `len` leaves. `value` stays at
offset 0 and the alignment stays 8, so the JudySL value-slot pointer and the
suffix tag are as before. A suffix longer than `u32::MAX` bytes cannot be
stored; inserting such a key panics. Every `ExpanseStrMap` user takes the
layout, not the DNS map alone.

**A8.2 What was seen before these predictions.** The census above and A3's and
A7's published artifacts. No build, test or measurement of the changed engine.

**A8.3 Predictions.** Exact ones are `PASS` or `REFUTED` on integer
comparison.
- H1 (exact): at n = 24 and 2,000, both key forms, `stats()` reports the
  suffix bytes of `NARROW_SUFFIX_BYTES` in the script, with the shell count,
  the suffix-leaf count and the root-leaf bytes unchanged
  (`crates/expanse/tests/test_dns_name_bounds.rs`).
- H2 (exact): `mem_used()` of `expanse_direct`, in both build orders, is lower
  than at the parent commit by 3,744 bytes at n = 1,000, 37,888 at 10,000,
  364,288 at 100,000 and 3,656,496 at 1,000,000; of `expanse_ordered` by
  5,648, 55,456, 563,632 and 5,728,560. The parent's figures are read from a
  `dns_memory` run of the parent commit in the same dispatch pair.
- H3 (direction): requested bytes per name of `expanse_direct` and
  `expanse_ordered` are lower in all sixteen cells. The amount is not derived:
  the allocator's partly filled slabs are not in the census.
- H4 (instructions): no `strmap_*` arm of the `instructions` Callgrind bench
  retires more than 0.1% more instructions per operation than the parent.
  The read path loads a 32-bit length where it loaded a 64-bit one; the
  insert path gains one length check where a suffix leaf is allocated.
- H5: KM1 and BM1 stay `PASS`. This change alone leaves the map at
  52.39 B/name of `mem_used()` at n = 1,000,000 by H2, above both tries.

**A8.4 What it decides.** Whether the narrow header is kept: H1, H2 and H4
must all hold. It does not decide the memory comparison, which H5 predicts
is still lost. The timed cells of A3, A4 and A7 were measured on the wide
header and are stale from the commit that carries A8.1 until they are
measured again; one re-measurement follows the last layout change, not each.

### A9 (2026-12-02): the DNS name map on a trie of its own, after A8

Written after A8 was pre-registered and before any code of A9.1 was built or
run. Nothing in §1 to §7 or A1 to A8 is edited, and their verdicts stand as
recorded.

**Why.** A8's H5 predicts that a narrower suffix leaf leaves the DNS name map
above both name-server tries. The census attributes the rest to the string
map's shape on these keys, not to any one block: of its 406,032 nodes at
n = 1,000,000, 99.7% hold one to four entries, and each pays a 48-byte shell
and a sub-map leaf of its own; 115,727 hold nothing but the address of the
next node, because a long label spans several chunks. A zone's names cluster
under their parent, a registration and the few names below it, and the
string map spends a node on every such cluster.

**A9.1 The change.** `ExpanseDnsMap` stops wrapping `ExpanseStrMap` and holds
a trie of its own (`crates/expanse/src/dns_trie.rs`), built from the same
word-map nodes, the same allocator and the same stored key. It differs in
what a full 8-byte chunk leads to: the names sharing it are one leaf block
of their remainders, in order, while there are at most 15 of them and none
is longer than 255 bytes; a larger group is a child node, which is a bare
32-byte sub-map core. The root node is part of the map value. A leaf block
is `[count][reserved][total: u16][lengths][remainders]`, padded to eight
bytes, then one value word per name. A leaf becomes a node when it would
pass 15 names and a node does not become a leaf again; a node is freed when
its last name is removed. No string-map code changes, so no `strmap_*`
instruction arm is affected. `ExpanseDnsMap::as_inner` is removed: there is
no string map to return, and the map has not been in a release.

**A9.2 Derived inputs** (`scripts/dns_name_bounds.py::dns_trie_census`, pinned
at n = 24 and 2,000; inserts only, so the structure is a function of the
names). Bytes are per name; the root sub-map is above `ROOT_LEAF_CAP` from
n = 1,000 up and is not derived.

| n | nodes | leaf blocks | names in them | terminal entries | leaf-block bytes | mean nodes a hit visits | string map, same names (A8 layout) |
|---|---|---|---|---|---|---|---|
| 1,000 | 1 | 411 | 987 | 13 | 22.16 | 1.00 | 44.06 |
| 10,000 | 1 | 4,075 | 9,850 | 150 | 22.27 | 1.00 | 44.40 |
| 100,000 | 1 | 40,739 | 98,530 | 1,470 | 22.17 | 1.00 | 43.87 |
| 1,000,000 | 1 | 403,186 | 986,263 | 13,737 | 22.16 | 1.00 | 43.96 |

The root sub-map holds the same chunk keys in both structures, so its bytes
are the same and cancel in a difference.

**A9.3 What was seen before these predictions.** The census above, A3's, A4's
and A7's published artifacts, and A8's unit-test result for H1. No build, test
or timing of the trie.

**A9.4 Harness.** The memory workloads gain an `expanse_dns` arm: the map
built from the wire names, in both orders, its `mem_used()` and its requested
bytes counted as the other arms' are. The timed binaries are unchanged: their
`expanse_dns` arm calls the same three methods.

**A9.5 Predictions.** Exact ones are `PASS` or `REFUTED` on integer
comparison; ratios and their PASS rule are A3.4's.
- J1 (exact): the map's census (nodes, leaf blocks, names in them, terminal
  entries, leaf-block bytes, root-leaf bytes) equals `DNS_PINS` at n = 24 and
  2,000, and `mem_used()` at n = 24 equals the derived 720 bytes, in a unit
  test of the crate.
- J2 (exact): `mem_used()` of `expanse_dns` is lower than `expanse_direct`'s
  in the same run by 21,904 bytes at n = 1,000, 221,296 at 10,000, 2,169,984
  at 100,000 and 21,804,384 at 1,000,000, in both build orders. With the root
  sub-map's bytes as the `dns_memory` artifacts imply them, that is 31.60, 28.57, 29.73
  and 30.59 B/name.
- J3: requested bytes per name of `expanse_dns` are below `knot_qp`'s and
  below `bind_qp`'s at n ∈ {100,000, 1,000,000}, both orders: eight
  comparisons. KM1 and BM1 were stated for `expanse_ordered` and stand; J3 is
  the same comparison for the DNS map.
- J4: A7's F1 to F5 hold again on the new structure, cell for cell: exact
  lookup, closest encloser and predecessor below 1.0 against the BIND and
  Knot arms F1 to F5 name.
- J5: `expanse_dns` over `expanse_direct`, exact lookup, is below 1.0 in the
  four cells at n = 1,000,000. A7's F0 allowed 1.30: the map converted a wire
  name and then made the same descent. Here the descent is one node and one
  block against a mean of 2.23 nodes and a suffix.
- No prediction, reported: requested bytes at n = 1,000 and 10,000, where the
  allocator's partly filled slab pages are a large share and one page per
  block size is not in the census; every timed ratio outside J4 and J5,
  including predecessor on `miss_new_sld` against `knot_qp` at n ≤ 100,000,
  which A7 lost; build time.

J3 at n = 100,000 in the shuffled build is the least certain memory cell:
`expanse_direct` requested 4.8 B/name more than its `mem_used()` there, and
the leaf blocks spread over more size classes than suffix leaves do. J5 is
the least certain timing prediction: nothing measures the leaf scan.

**A9.6 What it decides.** "Fewer bytes per name than both name-server tries"
is read on J2 and J3 and holds only at the populations J3 names. "Faster than
both on the three lookups" is re-read on J4; A7's verdicts describe the
string-map structure and are not carried over. J1 and J2 failing means the
census does not describe the code, and nothing else is read until it does.
The ceiling is A4.6's: these are the tries as built and called here, on
synthetic names, single-threaded. The map has no concurrent form; the
string map's does not apply to it.

### A10 (2026-12-02): a predecessor lookup that returns the name, after A9

Written after A9's two dispatches were read and before any code of A10.1's
call or arm was built or run. Nothing in §1 to §7 or A1 to A9 is edited, and
their verdicts stand as recorded.

**Why.** A9 left `expanse_dns` slower than `expanse_direct` on the
predecessor lookup in ten of sixteen cells, by up to 1.48 at
n = 1,000,000. The two arms do not do the same work. `expanse_direct` is
handed a stored key and writes the answer's key into a buffer.
`expanse_dns` converts a wire name, returns the value alone, and the harness
reads the answer's key from its table of names through that value, as it does
for `knot_qp` and `bind_qp`. A7's artifacts show the same ratio, 1.06 to 1.44
in all sixteen cells, on the string-map wrapper: most of it is older than the
trie. Which of the conversion and the table read costs what is unmeasured.
A name server answering a denial needs the predecessor's name, not a value
to look it up with, and the map holds that name.

**A10.1 The changes.**
- `ExpanseDnsMap::predecessor_name(name, out)` writes the wire name of the
  greatest stored name at or before `name` into a 255-octet buffer and
  returns its length and its value. The name is the canonical form the map
  stores: lower case, as RFC 4034 §6.2 has an owner name. The trie writes the
  key's chunks as it descends and the leaf block's remainder after them, and
  the map turns the key back into a wire name; nothing is read outside the
  map.
- A leaf block's search (`Leaf::search`, commit `e47836ae`, made before this
  amendment) compares each name's first eight bytes as one word and compares
  bytes only between names equal in them. `predecessor`, `insert` and
  `remove` go through it; `get` and `closest_encloser` do not.

**A10.2 What was seen before these predictions.** A7's and A9's artifacts,
and the unit tests of the search change with two planted faults. No count or
timing of the search change: its Callgrind run was in progress and unread. No
build of `predecessor_name`.

**A10.3 Harness.** `dns_c_predecessor` gains the arm `expanse_dns_name`: the
wire probe, `predecessor_name` into a stack buffer, and the fold of the
value, the returned length and the name's last label octet. It reads no
table. `instructions.rs` gains `dnsmap_predecessor_name` beside
`dnsmap_predecessor`, on the same map and probes. The dispatch token stays
`dns_names_c_dns`; the artifacts are `baseline_c_dns_a10_*.json`, and A9's
are not replaced. A9's timed predecessor figures were measured before the
search change and are stale from `e47836ae`; A9's census is unaffected.

**A10.4 Predictions.** Ratios and their PASS rule are A3.4's.
- L1 (instructions, exact direction): `dnsmap_predecessor/names` retires
  fewer instructions at the commit carrying A10.1 than at `4d954f26`.
- L2: `expanse_dns_name` over `expanse_dns` is below 1.0 on the predecessor
  lookup at n = 1,000,000: four cells. The claim is that writing the name
  from the block already read costs less than the table read it replaces.
- L3: `expanse_dns_name` is faster than `knot_qp` and than `bind_qp` on the
  predecessor lookup at n = 1,000,000: eight comparisons.
- L4: A9's J4 holds again for `expanse_dns` on the changed search: its
  twenty-four comparisons.
- No prediction, reported: `expanse_dns_name` over `expanse_direct`, which is
  the comparison that prompted this amendment; L2 at n below 1,000,000, where
  the table is in cache; `expanse_dns` over `expanse_direct` on the changed
  search.

L2 is the least certain: the conversion of the key back to a wire name is
new code that nothing has counted.

**A10.5 What it decides.** Whether the name-returning call is the one to
document for denial answers: L2 and L3. It does not decide that the map
"beats the string map on predecessor"; that row carries no prediction, and a
loss there is published as one. L1 failing means the search change is
reverted and recorded as a negative.

### A11 (2026-12-02): the DNS name map's idle pages at small populations, after A10

Written after A10's two dispatches were read and before `shrink_to_fit` or its
arm was built. Nothing in §1 to §7 or A1 to A10 is edited, and their verdicts
stand as recorded.

**Why.** At n = 1,000 `expanse_dns` requests 92.42 and 96.51 B/name against
`knot_qp`'s 46.47 and `bind_qp`'s 76.64, while its `mem_used()` is 31.60. The
difference is the allocator's pages, not the map's blocks. The allocator's
own census of the map at n = 1,000, sorted build: 22 slab pages of 4 KiB, one
per size class, for 31,600 bytes of live blocks; five of the pages hold no
live block at all, left by node forms the root node's tree grew through. The
size classes in use are the engine's, for the root node's tree, more than the
leaf blocks': rounding every leaf block's request up to a multiple of sixteen
removed one page of the 22.

**A11.1 The change.** `ExpanseDnsMap::shrink_to_fit()` returns to the system
allocator every slab page and block that holds nothing live, as
`ExpanseMap::shrink_to_fit` does, and returns the bytes it gave back. It moves
nothing: no lookup changes and `mem_used()` is the same before and after.

**A11.2 Harness.** `dns_c_memory` gains the row `expanse_dns_shrunk`: the
build of `expanse_dns`, then `shrink_to_fit()`, counted as the other rows are.
`bind_qp`'s row is already counted after BIND's own compaction of its trie;
`knot_qp` has no such call. `expanse_dns` keeps its row, so A9's and A10's
figures are not replaced. The dispatch token stays `dns_names_c_dns`; A11
reads `baseline_c_dns_a11_memory*.json`. The timed binaries are not changed
and A10's timed artifacts stand.

**A11.3 What was seen before these predictions.** The census above, and a
scratch test of the trie alone (no harness) that called the allocator's
release after the build: 20,480 bytes returned at n = 1,000 in both orders,
67,840 and 71,936 bytes held afterwards with the leaf-request rounding in
place, which this amendment does not keep. No run of the harness row.

**A11.4 Predictions.** Exact counts, `PASS` or `REFUTED` on integer
comparison; both dispatches must agree.
- S1 (exact): `mem_used()` of `expanse_dns_shrunk` equals `expanse_dns`'s in
  all eight cells.
- S2: `expanse_dns_shrunk` requests fewer bytes than `expanse_dns` in all
  eight cells.
- S3: `expanse_dns_shrunk` requests fewer bytes than `bind_qp` at n = 1,000,
  both orders.
- S4, a predicted loss: `knot_qp` requests fewer bytes than
  `expanse_dns_shrunk` at n = 1,000, both orders. One 4 KiB page per size
  class in use is more than the gap, whatever is released.
- No prediction, reported: every other comparison of the new row.

**A11.5 What it decides.** Whether a caller with a small zone has a call that
puts the map below BIND's trie: S3. It does not close the loss to Knot's
trie at n = 1,000, which S4 predicts stands. Closing that one is a change to
the engine's allocator (a first page smaller than 4 KiB, or one page shared by
the size classes of one block size), which every Expanse type would take; it
is not part of this amendment.

### A12 (2026-12-03): smaller slab pages while an allocator is small

Written after A10's figures were re-measured at `4d43a139` and before any
allocator code was written or run. Nothing in §1 to §7 or A1 to A10 is
edited. A11 (`shrink_to_fit`) is registered on another branch and is
independent of this: it returns pages that hold nothing, and this changes
how large a page is.

**Why.** At n = 1,000 the DNS map requests 92.42 and 96.51 B/name against
`knot_qp`'s 46.47 (workload: dns_c_memory, A10's table). Its `mem_used()` is
31.60 B/name. The rest is the allocator's: `NodeAlloc` serves each of its 62
size classes from pages of 4,096 bytes of its own, and at this population 22
classes hold one page each, 17 of them with live blocks, 29,296 bytes of
them on 69,632 bytes of pages.

**A12.1 The change.** In `crates/expanse/src/alloc.rs`, the page a plain
tree's allocator carves for a size class is 4,096 bytes only once the
allocator's `bytes_in_use` has reached 65,536. Below that it is the smallest
of 512 and 1,024 bytes that holds three blocks after the 64-byte header. The
page records its size in its header. Nothing on the path that takes a block
from a freelist changes; the choice is made where a page is carved. A tree
shared through a concurrent wrapper carves no pages and is not affected.
The threshold is one value, chosen before any run; no other was tried.

**A12.2 Derived input** (`scripts/dns_name_bounds.py::slab_bytes_lower_bound`,
pinned in its self-test). The live blocks of the census at n = 1,000 need at
least 38,912 bytes of such pages, against 69,632 now. With the 2,304 bytes
served by the system allocator that is at least 41,216 bytes, 41.22 B/name.
It is a lower bound: five classes hold a page for blocks that were live only
during the build, and a class needs pages for its peak.

**A12.3 What was seen before these predictions.** The allocator census at
n = 1,000 and 10,000 of the map at `fae80947`, and A10's memory table. No
build, test or measurement of the change.

**A12.4 Predictions.** Exact counts, `PASS` or `REFUTED` on integer
comparison, read on the `dns_memory` workload's `expanse_dns` rows of two
dispatches.
- M1: requested bytes at n = 1,000 are below `knot_qp`'s 46,472 in both
  build orders: two cells.
- M2: requested bytes at n = 10,000 are below those of A10's table in both
  orders: two cells.
- M3: requested bytes at n = 100,000 and 1,000,000 are within 0.5% of A10's
  table, either way, in both orders: four cells. A9's J3 holds again.
- M4: `mem_used()` is unchanged in all eight cells.
- M5 (instructions): no arm of the `instructions` bench rises by more than
  0.5%, and no more than one arm by more than 0.1%, against the parent
  commit in a Callgrind replica and in the pull request's own job. Arms that
  build a tree past 65,536 live bytes carve about 130 more pages while
  below it, each a system allocation; arms that build small trees carve
  smaller pages. Which of the two dominates an arm is not predicted.
- No prediction, reported: every other arm's requested bytes; allocation
  counts; build time; every timed ratio.

M1 is the reason for the change. M5 is the least certain: nothing has
counted a page carve.

**A12.5 What it decides.** M1 and M5 both PASS: the change is kept. M1
REFUTED: it does not do what it is for and is reverted. M5 REFUTED with M1
PASS: the cost is stated per arm and the change is kept only if the owner
accepts it; the bound is not moved. Requested bytes and `bytes_held()` of
every plain tree change with this, so each suite that publishes them is
stale from the commit that carries it until re-measured (§8.7); the pull
request lists them.

### A13 (2026-12-03): the DNS map's leaf blocks in one size class per block size

Written after A12.1 was built and its held bytes counted in a test of the
crate, and before any code of A13.1 was written or run. A12 is not edited.

**What had been seen.** `NodeAlloc::bytes_held()` of the DNS map in a crate
test, the suite's names, exact counts (uncommitted; the published figures
are the dispatches'): at n = 1,000, 92,416 before A12.1; with it 45,824 in
sorted order and 48,896 to 50,432 over six shuffles of the test's own,
against `knot_qp`'s 46,472. So A12's M1 is expected to be REFUTED in
shuffled order when its dispatches are read, and A12.5 then has A12.1
reverted. A13 does not change that rule: it registers a second change and
reads the two together under predictions of their own.

**A13.1 The change.** The DNS trie fits a leaf block's request to the
smallest size class of the same accounted size (`alloc::raw_class_fit`), so
blocks of one accounted size are spread over up to nine classes (33 to 48
bytes over 36, 40, 44 and 48), each with pages of its own. From A13 it
requests the largest class of that accounted size, so every leaf block of
one accounted size shares pages. `mem_used()` cannot change: the accounted
size is the same. Only `crates/expanse/src/dns_trie.rs`'s request changes,
with a second fit function beside the first; the string map's suffix leaves
keep theirs, and the engine's own nodes ask for the sizes they did.

**A13.2 Derived input** (`scripts/dns_name_bounds.py`, pinned). If every
class of one block size shared pages, the census's live blocks at n = 1,000
would need at least 37,376 bytes of A12's pages, 1,536 fewer than with a
page set per class. That is less than the shuffled-order gap above. The
bound does not count the classes that held blocks only during the build,
which this change also merges; how many is not derived.

**A13.3 Predictions.** Exact counts on the `dns_memory` workload's
`expanse_dns` rows, two dispatches, with A12.1 and A13.1 both in the build.
- N1: requested bytes at n = 1,000 are below `knot_qp`'s 46,472 in both
  build orders: two cells.
- N2: requested bytes at n = 1,000 are lower than with A12.1 alone in both
  orders, counted in the crate's test at both commits.
- N3: `mem_used()` is unchanged in all eight cells.
- N4: A12's M2, M3 and M5 hold for the two changes together.
- No prediction, reported: requested bytes at other populations; the row
  after `shrink_to_fit`.

N1 in shuffled order is the uncertain one, and A13.2's bound says so: the
derived gain is smaller than the gap.

**A13.4 What it decides.** N1 PASS with N4 PASS: both changes are kept. N1
REFUTED in either order: "fewer bytes than Knot at 1,000 names" is not met
without `shrink_to_fit`, the loss stays published, and whether A12.1 is
kept for the reduction it does give is the owner's decision; no bound is
moved to make it a PASS.
