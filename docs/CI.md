# Continuous Integration (CI) Architecture & Guidelines

> Canonical CI/CD documentation for Expanse (job catalog, rollup gate, regression gating, and the org-wide engineering standards the pipeline is built on).
> Design & Architecture: [ARCHITECTURE.md](ARCHITECTURE.md) · Testing Layers: [TESTING.md](TESTING.md) · Performance Discipline: [BENCHMARKING.md](BENCHMARKING.md) · Compatibility Gates: [COMPAT.md](COMPAT.md) · Release & Packaging: [PACKAGING.md](PACKAGING.md)

Expanse is a drop-in replacement for the 20-year-old C `libjudy` library, with bindings across many language ecosystems. It leans on `unsafe` Rust, optimistic concurrency, low-level bit manipulation and precise C ABI compatibility. The CI pipeline is therefore a layered verification harness: each job enforces a correctness, memory-safety, or performance invariant.

---

## 1. CI Pipeline Overview

Every ready pull request, and the daily scheduled run on `main`, executes a matrix of parallel checks defined in [`.github/workflows/ci.yml`](../.github/workflows/ci.yml). The branch ruleset (`main-protection`) requires exactly **one** status context — **`CI Gate / All Checks Passed`** — a rollup (`ci-gate`) that `needs:` every other job and fails unless each one concluded `success` or `skipped` — so a job that failed, was cancelled, or was `abandoned` because no hosted runner acquired it fails the gate (pinned by `scripts/check_ci_gate.py --self-test`, which runs the step itself). Because a job omitted from that rollup would fail open (its result unobserved), completeness is asserted in **two** places:

- the `lint` job runs `python3 scripts/check_ci_gate.py`, and
- the `ci-gate` job's own **self-check** step parses `ci.yml`, builds the set of job ids, and fails if any id (other than `ci-gate`) is missing from `ci-gate`'s `needs:`.

Because the ruleset requires only the rollup context, renaming a *non-gate* job does **not** require editing branch protection (the self-check guards completeness); only renaming `ci-gate` itself would. A push to `main` and a draft pull request run the fast lane only (§3, *The fast lane and the runner budget*). Scheduled **Nightly** workflows ([`nightly.yml`](../.github/workflows/nightly.yml)) run the deep fuzzing and full-suite Miri validation out of band.

**What triggers a run, and what it compares against.** `ci.yml` triggers on pushes to `main` and on pull requests **targeting `main`** — a pull request opened against any other branch, such as a second increment stacked on the branch holding the first, runs no jobs and produces no instruction counts. Each Callgrind job benches the **merge base** with the PR's base ref and compares the head against that, so CI answers "head versus `main`" and nothing else: comparing one increment against the increment before it is a local measurement, on the architecture whose counts the claim is stated in.

```mermaid
graph TD
    PR[Pull Request / Push] --> DC[detect-changes<br/>dorny/paths-filter]
    DC --> CORE[Core: lint, workspace tests<br/>ubuntu / macOS / windows / AArch64 Linux]
    DC --> CROSS[Cross: RV64GC, RV32IMAC, RV32IMAC+Zbb,<br/>ESP32-C3, Cortex-M4, i686 32-bit, musl static]
    DC --> SAFE[Safety: Miri, ASan, Loom, Fuzz smoke]
    DC --> COMPAT[Compat: stock-libjudy oracle,<br/>php-judy Linux + Windows]
    DC --> PERF[Perf: Callgrind instructions,<br/>memory-budget B/key]
    DC --> BIND[Bindings: Python, Node, PHP, .NET,<br/>Java, Ruby, WASM, Go]
    DC --> INTEG[Integrations: RocksDB MemTable<br/>none / ASan-UBSan / TSan]

    CORE --> GATE[ci-gate<br/>CI Gate / All Checks Passed]
    CROSS --> GATE
    SAFE --> GATE
    COMPAT --> GATE
    PERF --> GATE
    BIND --> GATE
    INTEG --> GATE
    GATE --> BP[Branch Protection]
```

---

## 2. Job Catalog (rolled up by the CI Gate)

`ci.yml` defines **50 jobs** — 49 verification jobs plus the `ci-gate` rollup. They are grouped below by role. Each job gates on `detect-changes` so an unaffected subsystem's job cleanly skips (counting as passing) on a scoped PR, while the daily `schedule` and `workflow_dispatch` runs on `main` run everything. Every job other than `detect-changes`, `lint`, `docs-lint` and `ci-gate` also needs `fast-lane`, and skips with it.

> `bench-baremetal` appears in the Performance table below for completeness but lives in `bench_baremetal.yml`; it is `/bench`-triggered and is **not** one of `ci-gate`'s dependencies.

### Change detection
| Job | Name | Role |
|---|---|---|
| `detect-changes` | Subsystems / Change Detection | On a push to `main`, first sets `push-verified` (`scripts/push_tree_verified.py`): true only when the pushed tree is the merged pull request's head tree and that head's latest full run succeeded. On a pull request, first force-cancels that pull request's older unfinished runs (`scripts/ci_supersede.py`; see *Concurrency hygiene* in Appendix A). `dorny/paths-filter@v4` then computes per-subsystem outputs (`rust-src`, `tooling`, `perf-tooling`, `concurrency-instrument`, `ycsb-concurrent-instrument`, `ablation-plan`, `visualizer`, `python`, `node`, `dotnet`, `java`, `ruby`, `php`, `wasm`, `go`, `integrations`, `sqlite`, `esp-component`) that downstream jobs gate on, then runs `scripts/ci_job_diff.py` to add `ci-workflow-all` and `changed-jobs` — which `ci.yml` job definitions this diff touched, with the jobs they need. |

### Core
| Job | Name | Role |
|---|---|---|
| `lint` | Core / Linter & Formatting | `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all --check`, plus repo-consistency scripts: `bump_version.py --check` (multi-ecosystem version lockstep), `check_abi_parity.py` (C ABI symbol parity across bindings — Java, .NET and Go by symbol name, Python and Node by a per-symbol `// abi-parity: <symbol>` marker at the implementing site, never by a generic word — the signature of every Go, Java, .NET, Ruby and PHP FFI declaration against `include/expanse.h` (parameter count, width, signedness, pointer-ness), and pinned symbol floor ≥100), `check_deletion_rationale.py` (fail unrationalized file deletions vs base ref), `check_test_floors.py` (workspace test count floor ≥300), `check_ci_gate.py` (gate completeness), `check_miri_shards.py` (Miri shard census: every nightly lib test in exactly one shard, every integration target listed or `#![cfg(not(miri))]`, and the per-PR Tier-1 shards partitioning the filter `gate.sh` and `AGENTS.md` §5 list), `check_bench_suites.py` (the `/bench` suite manifest against the workflow, the docs table, the crate `[[bench]]` targets, and each callgrind suite's `arms` declarations against the `library_benchmark_group!`s its bench source declares), `check_bench_shapes.py` (every timed harness declares its 11-field workload shape, and the generated audit table matches), `check_chart_themes.py` (shared chart CSS identical across the five suite `theme.py` copies; per-suite accents declared in `DIVERGENT`), `check_chart_layout.py` (generated charts: no text or bar overflowing its card, no text collision, no bar population pinned at a scale floor or ceiling), `check_bench_pin.py` (every `docs/benchmarks/*/run.sh` and every wall-clock workflow step sources `scripts/bench_pin.sh`, so a benchmark on the hybrid reference host cannot run without a core pin — #639), and the `--self-test` suites of `perf_report.py`, `bench_report.py`, `check_docs_hygiene.py`, `check_bench_suites.py`, `check_man_pages.py`, `check_man_examples.py`, `check_abi_parity.py`, `check_deletion_rationale.py`, `check_test_floors.py`, `check_chart_themes.py`, `check_chart_layout.py`, `check_bench_pin.py`, `release_secrets.sh` (so the §8.1 fail-loud and §8.2 no-hardcoded-prose assertions cannot rot). |
| `test` | Core / Workspace Tests (ubuntu / macOS / windows) | `cargo test --workspace --exclude expanse-php` across the three host OSes (glibc, Mach-O, PE/COFF ABI), with `PROPTEST_CASES=500` (AGENTS.md §5 gate 4). `expanse-php` needs PHP headers and is covered by `test-php` / `php-judy-*`. A second step, `scripts/test_occ_stats.sh`, runs every test that exists only with the `occ-stats` feature: the integration targets whose crate-level `cfg` names it (discovered, so a new one cannot be left out) and the lib tests, single-threaded because the counters are process-global. It fails if any binary runs zero tests. `scripts/test_diag_entry.sh` then runs the `diag-entry` entry points' counter tests (`sync::diag_entry_tests`, both features on, single-threaded) and fails when the filter matches none. `scripts/test_collector_census.sh` runs the tests that exist only with the `collector-census` feature (the collector's cumulative counters, Refs #1310): the integration targets whose crate-level `cfg` names it (discovered) and the `collector_census` unit tests, failing if any binary runs zero tests. A further step builds the Hypothesis D **inverse** ablation features (`ablation-unsharded-alloc`, `ablation-unpadded-lock`, `ablation-unstriped-freelist`; `docs/benchmarks/concurrency/METHODOLOGY.md` §11) — every arm is a production default now, so each feature restores the state its mechanism replaced and keeps the default ablatable (AGENTS.md §2.7) — and runs their `ablation_` unit tests (failing if the filter matches none) and `tests/test_concurrency_ablations.rs`. |
| `test-aarch64` | Core / AArch64 Linux Tests & Callgrind | `ubuntu-24.04-arm` native execution (the label serves Neoverse-N2 and Neoverse-V3 runners) — hardware capability census (`lscpu`, `/proc/cpuinfo`, sysfs cache-line size), asserted rather than printed so a part outside that pair fails instead of silently invalidating `docs/HARDWARE.md` §2.6; full workspace tests (`PROPTEST_CASES=500`), C ABI drop-in verification, C++20 header tests, and a Callgrind instruction **regression gate** on AArch64: on pull requests the job benches the merge base (`--save-baseline=aarch64_smoke_base`, non-fatal), compares HEAD against it, and runs the same `perf_report.py --fail-on-regression --max-regression-pct 5.0` guard as `callgrind-smoke`, with the same `allow-regression: <reason>` override. NEON kernels already execute under the `test` job's `macos-latest` runner, which is arm64; what this lane adds is AArch64 **Linux/glibc** execution and Callgrind, which cannot run on macOS. |
| `man-examples` | Docs / Man Page Examples Compile and Match | Builds the C ABI, compiles each man page's `EXAMPLES` program against it, runs it, and diffs stdout against the `Example Output` block the page documents. `check_man_pages.py` validates form (troff hygiene, symbol coverage) and cannot tell whether the prose is true — it passed a page whose example printed the 3rd key while claiming the 2nd. Compiling alone would not have caught it either: the wrong program compiled and exited 0. Pinning the output is what makes it a gate. |
| `supply-chain` | Core / Supply Chain (advisories, licences, sources) | `cargo deny check advisories bans licenses sources --all-features` against `deny.toml`. `expanse-trie` has no runtime dependencies, so the graph is small and the gate is cheap to keep green -- which is the argument for keeping it fail-closed rather than advisory: the project ships to seven package registries, and a new advisory is cheaper to see here than at publish time. The licence arm is not hygiene: Expanse is a clean-room reimplementation of an LGPL library (AGENTS.md §3), so a copyleft licence entering the dependency graph is a fact the project needs to see rather than absorb, and `deny.toml`'s `allow` list is exhaustive rather than a catch-all for that reason. Ignored advisories are listed individually with the path that reaches them, never suppressed by category, so a *new* unmaintained crate still fails. Gated on `rust-src` (which carries `Cargo.toml` and `Cargo.lock`) or `tooling` (which carries `deny.toml`); the policy file is deliberately kept out of `rust-src` so a policy edit does not wake Miri, ASan, fuzz and Callgrind (#412). |
| `public-api` | Core / Public Rust API Surface | `scripts/check_public_api.py` diffs the public Rust surface of `expanse-trie`, as `cargo public-api --simplified` renders it, against the committed snapshot in `.github/public-api/`. `check_abi_parity.py` pins the C symbols; nothing pinned the Rust surface, which is what a crates.io consumer compiles against — and that is how `ExpanseBlobMap::arena_mut` and `DomainOrdinal::new` reached a published release with no caller, no test and no documented contract (#763, #797). The gate is symmetric, and the reverse direction is the one that costs users: an accidental removal or signature change fails here too. It is a snapshot diff, not a semver classifier — it makes a surface change a reviewable line in the pull request and leaves the major/minor judgement to a reviewer, against the Cargo 0.x rule that `^0.6` spans every 0.6.x. A deliberate change is regenerated with `python3 scripts/check_public_api.py --write` and committed. Runs on a pinned nightly (`cargo public-api` reads rustdoc JSON, which is nightly-only) so a rustdoc format change lands as one deliberate regeneration rather than a surprise red run. Gated on `rust-src` or `tooling`. |
| `msrv` | Core / MSRV 1.88 Build | `cargo check --workspace --exclude expanse-php --all-targets` on the pinned floor toolchain (`dtolnay/rust-toolchain` with `toolchain: 1.88.0`). Every other job builds on `stable`, which never exercises `rust-version`. |
| `ablation-clippy` | Core / Ablation Features Clippy | `scripts/check_ablation_clippy.py`: `cargo clippy -p expanse-trie --all-targets -- -D warnings` under every live `ablation-*` and `advance-*` feature alone, and under every combination of two or more features that the crate's `cfg` predicates name together (connected groups, less the pairs `lib.rs` declares exclusive with a `compile_error!`); then `cargo check` under each retired name, which must fail with a diagnostic naming it. `lint`'s clippy compiles default features only, so an item left dead under an ablation feature failed nowhere, and AGENTS.md §2.7 keeps an inverse re-testable only while it builds (Refs #1280). The plan is derived, not listed: a new `ablation-*` or `advance-*` feature joins it without a workflow edit, and `lint` runs the script's `--self-test`, which pins the parsers and the live-tree configurations #1280 found failing. Residual: an item reached by two consumers gated on features never named together in one predicate is covered only when the two features fall in one group. The `advance-*` epoch-advance variants join the plan because no other job builds them (Refs #1371). Besides `rust-src`, the job runs on the `ablation-plan` filter, so a change to `check_ablation_clippy.py` alone executes the plan it changed rather than only its self-test. The other diagnostic features (`avx512`, `layout-census`, `diag-entry`, `occ-stats`) are outside it, except `collector-census`, which a second step clippy-checks alone and with `ablation-unstriped-freelist` (its counters sit in the freelists that inverse reverts). |
| `docs-lint` | Docs / Hygiene (time estimates, PII, provenance) | `scripts/check_docs_hygiene.py` over tracked markdown **and the PR body**: fatal on time estimates (§6) and on home-directory paths / private LAN IPs / denylisted hostnames (§7); advisory warning on a document that publishes unit-bearing numbers while carrying no `(measured: …)` provenance tag anywhere (§8.7 — file-scoped on purpose: the suite READMEs state provenance once in a header covering every table below, so a proximity rule would flag them and train readers to ignore the warning). Unconditional by design: the sweep reads `git ls-files`, i.e. the whole tree, so a diff-scoped filter cannot bound it, and a docs-only PR is therefore never a zero-check PR. Hostnames come from the `DOCS_HOSTNAME_DENYLIST` repository **secret** — never committed, and a secret rather than a variable because Actions echoes job `env:` values into the public run log and only secrets are masked. Fork PRs get no secrets, so the hostname check skips there and says so. On pull requests the job also runs the `orieg/discipline` action, pinned to a release tag — not on the push to `main`, because a squash merge's commit message is built from the branch's commits rather than the PR body, so the body's waiver lines are absent there — with the gates `discipline.toml` enables: assertion reduction, tests that cannot fail, newly ignored tests, `// SAFETY:` placeholders and deletions, stub bodies, proptest/fuzz budget ratchets, dependency and lockfile deltas, loosened lint or compiler configuration, weakening of `discipline.toml` itself, a widened agent or CI-container sandbox (`sandbox-config`, since the v0.16.0 pin), `CITATION.cff` and `.zenodo.json` that disagree or omit the concept DOI (`citation-metadata`), an edit to `AGENTS.md` or invisible Unicode in an added line (an `AGENTS.md` edit needs `allow-agent-instructions: AGENTS.md <reason>` in the PR body), a new empty error handler or discarded fallible result outside tests (`error-swallowing`, at `error` since the v0.10.2 pin — a Rust `let _ = <call>` on a callee that is neither known-fallible nor a known accessor is `Value Discarded` at `warning` and never blocks alone; since v0.16.0 a Python handler returning a default literal is reported too), an existing test's assertion edited to expect a different literal (`assertion-reduction`, since v0.16.0; lifted by `allow-assertion-drop:`), and — diff-scoped, so the whole-tree sweep above is not duplicated — time estimates, PII, shell secrets, deletion rationale, and the rollup-closure and failure-masking rules over `ci.yml` (`ci-integrity`; a deliberate `\|\| true` takes `# discipline:allow(ci-integrity)` on its line). Two more report at `warning`, which does not fail the job: `suppression-delta` and `pr-checklist` (a ticked box the diff does not support — the §7 truthfulness rule). `ci-skip-set` is enabled but reports "not evaluated" here: it replaces `check_gate_floor.py` only when it runs inside `ci-gate` with the `needs` context. `provenance-tags`, `test-floor` and `bench-regression` stay off, each for a reason stated in `discipline.toml`. A configuration change or a new pinned release is measured first with `scripts/discipline_replay.py`, which rebuilds each merged pull request on a base carrying the configuration under test and runs the binary with that pull request's body (`--last N`, or `--since <ref>` for the commits after a fixed base); a case it cannot rebuild, or a discipline exit other than 0 or 1, makes it exit 2 rather than count as a pass. |
| `fast-lane` | Core / Fast Lane Passed | The one decision point for the slow lanes: every job other than `detect-changes`, `lint`, `docs-lint` and `ci-gate` lists it in `needs`, so when it is skipped they all skip. It runs when `lint` passed or was skipped, `docs-lint` passed, the pull request is not a draft, and the event is not a push whose `push-verified` is true. A skipped `lint` nonetheless skips the jobs that need `fast-lane`: their `if:` carries GitHub's implicit `success()`, which on run 36287802296 skipped `wasm-fuel`, `test-wasm` and `test-wasm64` although `fast-lane` succeeded and the `wasm` filter matched, with `lint` the only skipped job in their `needs` chain. `lint` therefore reads every filter output that a job behind `fast-lane` reads, so a change that wakes any lane also runs `lint`; on a change confined to a binding, `integrations/**` or `components/**` that costs one `lint` run. `scripts/check_ci_filters.py` fails when a gated job reads a filter `lint`'s `if:` does not, and its golden cases model the skip, so a case whose lane `lint` would not reach fails. `scripts/check_ci_filters.py` fails when a job omits it from `needs` or when its `if:` loses one of those clauses; `scripts/check_gate_floor.py` judges its result (§3). |

### Cross-compilation & 32-bit
| Job | Name | Role |
|---|---|---|
| `test-riscv64` | Cross / RV64GC Cross-Compile (Linux) | `riscv64gc-unknown-linux-gnu` build. |
| `test-rv32` | Cross / RV32IMAC Cross-Compile (Bare-Metal) | `riscv32imac-unknown-none-elf` `#![no_std]` check, once with default features and once with the three ablation features, which are public and additive and so must build without `std`. |
| `test-rv32-zbb` | Cross / RV32IMAC + Zbb Cross-Compile (Bare-Metal) | Same target with the `Zbb` bit-manipulation extension enabled. |
| `test-esp32c3` | Cross / ESP32-C3 Cross-Compile (Bare-Metal RV32IMC) | `riscv32imc-unknown-none-elf` `#![no_std]` check. |
| `test-cortex-m` | Cross / ARM Cortex-M4 Cross-Compile (Bare-Metal) | `thumbv7em-none-eabihf` `#![no_std]` check; C ABI staticlib build; links both STM32H747 harness images (`integrations/stm32h747/build.sh`) with `arm-none-eabi-gcc -mfloat-abi=hard` and asserts the `Tag_ABI_VFP_args` tag — the ARM linker rejects a soft/hard mismatch, so the link is the float-ABI assertion. Runs on `rust-src` or `integrations` changes. |
| `test-qemu-cortex-m3` | Cross / ARM Cortex-M3 Execution (QEMU mps2-an385) | The ARM execution gate without hardware (#598 step 4): builds the C ABI staticlib for `thumbv7m-none-eabi` (soft float), links `integrations/qemu-cortex-m3/smoke.c` and runs it under `qemu-system-arm -M mps2-an385` with semihosting; the smoke exercises the narrow map/set surface, ordered iteration, `remove_range`, and the `sync32` protocol with a SysTick reader against a churning writer (any wrong value fails). Not cycle-accurate and cacheless: the M7/M4 numbers stay a hardware measurement. Runs on `rust-src` or `integrations` changes. |
| `test-x86_64-none` | Cross / x86_64 Bare-Metal Cross-Compile (x86_64-unknown-none) | `x86_64-unknown-none` 64-bit `#![no_std]` core engine check. |
| `test-i686` | Cross / i686 32-bit Test Execution (Linux) | `i686-unknown-linux-gnu` — the only host-runnable 32-bit target; runs the real 32-bit trie test suite, the `expanse-capi` narrow-surface tests, the `-m32` C smoke, and the 32-bit-only man pages' EXAMPLES programs via `check_man_examples.py --narrow` against the i686 cdylib. |
| `test-musl` | Cross / Musl Static C ABI (Linux) | `x86_64-unknown-linux-musl` static build, zero glibc leak. Retained as a deliberate concurrency diversity property: musl's distinct allocator geometry, scheduling, and static linkage widen race windows that glibc's timing hides (e.g. issue #477 surfaced on musl while passing glibc). |

### Safety
| Job | Name | Role |
|---|---|---|
| `miri` | Safety / Tier 1 Miri Fast Smoke (1 of 4, 2 of 4, 3 of 4, 4 of 4) | Fast per-PR Miri smoke over the unsafe core (UB, provenance, Stacked/Tree Borrows), as a four-shard matrix (§5), plus the `ablation_` unit tests with the three ablation features on (shard 2), the single-threaded tests of the shared string, bytes, ordered-bytes and blob maps' C handles and their read-modify-write, `crates/expanse-capi/tests/test_sync_strmap_capi.rs`, `test_sync_bytesmap_capi.rs` and `test_sync_blobmap_capi.rs` (shard 4, each binary required to pass a non-zero count), and, on every shard, the exact-size allocation canary, a test Miri must reject (§5). |
| `test-asan` | Safety / ASan Core Smoke (Ubuntu) | `-Zsanitizer=address` build-std smoke on the core (the lib and every integration-test target but the docs/data-sync ones named in `ASAN_EXCLUDED_TESTS`, see §6), `tests/test_concurrency_ablations.rs` with the three ablation features on, and `crates/expanse-capi/tests/test_sync_strmap_capi.rs`, `test_sync_bytesmap_capi.rs` and `test_sync_blobmap_capi.rs`, the shared string, bytes, ordered-bytes and blob maps' C handles and their read-modify-write, threaded tests included (the concurrent `compare_exchange` increments and `get_or_insert` races among them). |
| `writer-scaling-selftest` | Perf / Writer Scaling Instrument Self-Test | `docs/benchmarks/concurrency/scripts/writer_scaling.py --self-test`, which nothing else runs. That script decides every multi-writer C(W) verdict published in `docs/benchmarks/concurrency/README.md` and the #900 ordered-read verdicts (P12.4, P12.5 in `docs/benchmarks/concurrency/METHODOLOGY.md` §12), and its self-test covers the counter identities, the fallback-cause partition, the verdict rules, the ordered-read schedule and pin refusal, the `perf c2c` pass's measured-window control (perf `--delay=-1 --control=fifo:` and the harness FIFO flags on the recorded command, the window scope in the artifact's c2c block), and the fail-loud paths (a missing `perf`, a failed `perf c2c`) that exist so a broken sweep cannot report a number (§8.1). Gated on the narrow `concurrency-instrument` filter — the driver script and the harness example it builds and parses — because the self-test builds that harness twice, and those two files are the only ones that can break the contract. Deliberately not run on `main` pushes for the same reason. |
| `ycsb-concurrent-selftest` | Perf / YCSB Concurrent Instrument Self-Test | `docs/benchmarks/concurrency/scripts/ycsb_concurrent.py --self-test`: the registered family blocks, the three-way gate verdicts and direction labels, pairing by `round`, every void rule read from what the harness reports, the schedule check, role separation between the throughput and `occ-stats` builds, the artifact's shape (no `latency` or `pmu` section unless a pass wrote one) judged by `check_bench_provenance.findings_for` with no grandfather entry, the `--quick` output guard, and one real family block through both builds (`METHODOLOGY.md` §20.12). Gated on `ycsb-concurrent-instrument`, which names the harness, its shared module under `benches/ycsb_concurrent_common/`, and every `scripts/` module the driver imports. |
| `loom` | Safety / Loom Concurrency Race Model | `--cfg loom` permutation model-checking of the OCC seqlock, EBR and writer gate. The job runs three `cargo test -p expanse-trie --release` steps with `RUSTFLAGS=--cfg loom`: (1) `loom_` with default features, which runs every Loom model that has no feature gate, including the striped epoch-bin models (`loom_striped_epoch_*`; striped epoch bins are the production default, and `MAX_WRITER_SLOTS` is 2 under Loom); (2) `loom_` with `--features ablation-unstriped-freelist`, which runs the same models with the unstriped collector freelist; (3) `--features diag-entry loom_diag_entry`, which runs `loom_diag_entry_probe_excludes_and_drains`, the diagnostic probe on the production gate, slot and lock entry points against `quiesce_writers`, and fails if the filter matches none. The reclaim-side freelist push in `try_advance` is exercised by passes (1) and (2) against the layout each enables. No Loom model calls `pop_freelist`; alloc-side stripe routing via `writer_slot` is residual coverage owned by unit tests such as `ablation_striped_freelist_routes_by_stripe` and Miri. |
| `miri-ub-sites-pr` | Safety / Miri UB-site census subset (Sync*) | The per-PR subset of the nightly Miri UB-site census ([#1086](https://github.com/orieg/expanse/issues/1086)): `scripts/miri_ub_sites.py --check` at seed 0 over the workloads that drive every shared helper (`map_tree_churn_reader_writer`, `map_branchu_reader_writer`, `map_branchu_floor_reader_writer`, `str_covered_reader_writer`, `bytes_exclusive_reader_writer`, `bytes_two_writers`, `bytes_update_two_writers`), under the race detector and both aliasing models, on the manifest's toolchain and target (`ubuntu-26.04`, x86_64). A shared path that regresses fails on its own PR; the full seed range and every workload stay nightly. |
| `fuzz-smoke` | Safety / Fuzz Invariants Smoke | libFuzzer smoke (60 s/target) over every target registered in `fuzz/Cargo.toml` (discovered via `cargo fuzz list`, never hand-listed; a self-check step fails the job if `fuzz/fuzz_targets/*.rs` and the `[[bin]]` registrations differ) — currently 9: `set_ops`, `set_algebra`, `map_ops`, `bytesmap_ops`, `strmap_ops`, `blobmap_image_corrupt`, `set32_ops`, `map32_ops`, `dnsmap_ops`. |

### Compatibility
| Job | Name | Role |
|---|---|---|
| `differential-oracle` | Compat / Stock libjudy Oracle (Linux) | Black-box differential testing of `libexpanse` vs stock C `libjudy` via `dlopen`. |
| `packaging` | Packaging / -lJudy Builds Against the Debian and RPM Packages | `scripts/test_packaging.sh`: builds `libexpanse` with `EXPANSE_LINK_SONAME=1`, builds the `.deb` and `.rpm` sets, and links an unmodified `-lJudy` consumer against each extracted tree and against a real `dpkg -i` install. Fails unless the library carries `DT_SONAME libexpanse.so.1`, the consumer records `DT_NEEDED libexpanse.so.1`, a binary recording `DT_NEEDED libJudy.so.1` still loads, and a static `-lJudy` link resolves. Its own `packaging` filter covers the package scripts, `extra/pkgconfig/`, `man/` and `release.yml`. |
| `php-judy-compat` | Compat / PHP-Judy Extension (Linux) | Builds `php-judy` (pinned SHA) against `libexpanse.so`, runs the upstream suite. |
| `php-judy-windows` | Compat / PHP-Judy Extension (Windows x64) | Same against `expanse.dll` under MSVC. |

### Performance
| Job | Name | Role |
|---|---|---|
| `instruction-counts` | Perf / Callgrind Deterministic Instructions | Valgrind/Callgrind instruction counting + `scripts/perf_report.py` regression guard. |
| `callgrind-smoke` | Perf / Callgrind Fast Smoke (Ubuntu) | Fast scaled-down (<20s) Callgrind instruction regression smoke gate ($N = 10,000$). |
| `memory-budget` | Perf / Memory Budget Invariants | Runs `examples/bytes_per_key.rs` and `examples/bytes_per_key_32.rs`; fails if deterministic B/key exceeds architectural ceilings. |
| `bench-baremetal` | Perf / Remote Bare-Metal Benchmarks | Triggered via `workflow_dispatch` or `/bench` / `/bench extended` / `/benchmark <suite>` PR comments. The suite vocabulary is declared once in [`.github/bench-suites.json`](../.github/bench-suites.json) and tabulated in [`docs/BENCHMARKING.md` §3](BENCHMARKING.md#3-triggering-via-pr-comment); a separate hosted `resolve` job matches the argument as a whole token, refuses an unrecognised one by name without starting any run, and publishes the resolved suite as the job output that both the bench job and its `concurrency` group read. Dual-pass baseline drift reporting, Callgrind profiling, and multi-arch / population sweeps on the dedicated bare-metal reference host. Runs its bench step under the host-wide lock (`scripts/bench_lock.py`, exit 75 if held past the wait bound) and the busy-host guard (`scripts/bench_host_guard.py`: refuses a busy host, voids a run the host disturbed), publishes the guard's sample and the run's host-activity record in the report, derives an anonymized host description from the runner, fails fast when a Callgrind suite lacks `valgrind`/`iai-callgrind-runner` or has a `valgrind` older than 3.24.0 (earlier releases can skip an lld-linked PIE's symbols and count 0 instructions on every arm, #1216), and only prints a `Base Ref` when the base pass actually produced comparable output. **Comment identity is per suite** (`<!-- expanse-bench:<suite> -->`), so two suites on one PR own two comments; the result step is `if: always()` and terminates its own comment with the actual cause (lock holder, missing Callgrind tooling, build/bench failure, cancellation) rather than leaving a `⏳` marker; a run with no numbers keeps the previous result for that suite in a collapsed block. A `concurrency:` group keyed on PR + suite supersedes an in-flight run of the same suite, and `timeout-minutes: 180` bounds how long a wedged run can hold the shared host. |

### Bindings
| Job | Name | Role |
|---|---|---|
| `test-python` | Bindings / Python Fast Smoke (Py3.12) | PyO3 binding smoke. |
| `test-node` | Bindings / Node.js (matrix) | napi-rs addon: Node 20, 22 and 24 on Linux, Node 24 only on macOS and Windows. |
| `test-php` | Bindings / PHP (matrix) | FFI binding: PHP 8.2, 8.3 and 8.4 on Linux, PHP 8.4 only on macOS and Windows. |
| `test-dotnet` | Bindings / .NET (matrix) | P/Invoke binding tests. |
| `pack-dotnet` | Bindings / .NET NuGet Package | Packs the `Orieg.Expanse` `.nupkg`. |
| `test-java` | Bindings / Java 22+ Panama (matrix) | Project Panama FFM binding tests. |
| `pack-java` | Bindings / Java JAR Package | Packages the self-contained multi-arch JAR and verifies bundled resource extraction. |
| `test-ruby` | Bindings / Ruby (matrix) | magnus / C ABI extension tests. |
| `test-wasm` | Bindings / WebAssembly (wasm32) | `wasm32` binding build/test. |
| `test-wasm64` | Bindings / WebAssembly (wasm64 Memory64 Experimental) | `wasm64-unknown-unknown` build-std check and Node.js Memory64 runtime smoke test. |
| `wasm-fuel` | Perf / WebAssembly Fuel (wasm32 + wasm64, deterministic) | Exact wasmtime fuel per arm for both wasm builds of `crates/expanse-wasm-fuel` via `scripts/wasm_fuel.py`, gated against `results/baseline_wasm_fuel.json` (single-worst > 5% or two arms over the 0.5% floor fails). Both targets are measured in steps of their own and gated together in a third, so a failed step says whether the build or the gate failed (§4.4). The compilers and wasmtime are pinned to the versions the baseline records (an exact stable release for wasm32, a dated nightly for wasm64), since fuel follows codegen; `wasm_fuel.py --self-test` fails when the wasm32 or wasmtime pin and the baseline disagree, so the two move in one change. The Callgrind analogue for the wasm targets (#629). |
| `test-go` | Bindings / Go (matrix) | Go binding tests across CGO, purego (`CGO_ENABLED=0`), and explicit `-tags expanse_purego` on Linux, macOS, and Windows. |

### Integrations
| Job | Name | Role |
|---|---|---|
| `test-rocksdb-memtable` | Integrations / RocksDB MemTable (matrix) | Builds/tests `ExpanseMemTableRep` across `sanitizer: [none, asan-ubsan, tsan]` (TSan excluded on macOS) under all three seek lock scopes; includes a differential test vs reference structures (TSan lane too) and `test_memtable_park_points`, built with `-DEXPANSE_MEMTABLE_PARK_POINTS`, which forces the interleavings and handle lifecycles of the optimistic-seek arm's soundness gates (G-O3–G-O6, `docs/benchmarks/rocksdb_memtable/METHODOLOGY.md` §5.16). The `none` cells also compile both benches with the Makefile's warning flags and smoke their CLIs: `benches/bench_memtable.cc` through its `--arm memory` census and an unknown-arm refusal, and `benches/bench_memtable_concurrent.cc` through one `idle` cell read back by the driver's `parse_row` plus its `--mode` and unknown-argument refusals. Refusals are checked by diagnostic string, not exit code alone; no timing from either is read. |
| `rocksdb-locate-ir-bound` | Integrations / RocksDB Optimistic-Seek Callgrind Bound | The single-threaded bound of `docs/benchmarks/rocksdb_memtable/METHODOLOGY.md` §5.16: `docs/benchmarks/rocksdb_memtable/scripts/locate_ir_bound.py` builds the base twice (the control, which must match exactly) and the head in sibling worktrees, each with its own release `libexpanse`, runs one `bench_memtable --arm <phase>` process per phase under `valgrind --tool=callgrind --collect-atstart=no` with collection toggled to the timed loop, and compares inclusive `Ir` per `ExpanseMemTable` entry point against a 0.1% budget. It also checks that every TLS relocation in `expanse_memtable.o` lies in the handle lookup, and that no default-scope cell calls it or an `expanse_sync_map_reader_*` symbol. On a pull request the base is the PR head's merge base; the bound is fatal only when the change touches `integrations/rocksdb/src/expanse_memtable.cc` or its header, because inclusive `Ir` also counts `libexpanse`, and otherwise the table is reported with a notice. The table goes to the job summary and the artifact `rocksdb-locate-ir-bound`. |
| `test-sqlite` | Integrations / SQLite Virtual Tables | Builds the detached `crates/expanse-sqlite` crate (rusqlite 0.43 with bundled SQLite; its MSRV is above the workspace floor, so no workspace lane compiles it): `cargo fmt --check`, clippy over the default and `ablation-btree-backend` features, the unit, SQL-behaviour and differential tests (each statement against the virtual table and a plain SQLite table) over both backends, then builds the `loadable` cdylib and loads it through `sqlite3_load_extension` with `examples/load_extension.rs`, asserting on the example's `N checks passed` line. Runs `cargo deny` over the crate's own lockfile against `deny.toml`, which `supply-chain` does not reach. Runs on the `sqlite` filter (the crate, `crates/expanse/src/**`, `crates/expanse/Cargo.toml`, `deny.toml`). |

### Rollup gate
| Job | Name | Role |
|---|---|---|
| `ci-gate` | CI Gate / All Checks Passed | Runs `if: always()`, `needs:` all 42 other jobs, treats skipped jobs as passing, and runs both the completeness self-check and `scripts/check_gate_floor.py` — which asserts the skip set is consistent with the filter outputs that were actually observed, so an all-false filter evaluation cannot render as a green gate over a run that verified nothing. The **only** required branch-protection context. |

---

### Workflows outside `ci.yml`

`ci.yml` carries every job the `CI Gate` rolls up. These are separate workflows and are
**not** part of that rollup, so none of them gates a PR:

| Workflow | Triggers | What it is |
|---|---|---|
| [`bench_baremetal.yml`](../.github/workflows/bench_baremetal.yml) | `workflow_dispatch`, `issue_comment` | the `/bench` and `/benchmark <suite>` lane on the self-hosted x86-64 host. A comment from a collaborator with write access runs the PR's head commit, pinned by SHA, and only if the branch's push record shows that commit was its head when the comment was created; a push after the comment refuses the request. A pull request from a fork is refused, because its pushes are not in this repository's record. To benchmark one, push its head to a branch here or dispatch the reviewed SHA. A dispatch resolves its `ref` input to one SHA before any checkout |
| [`bench_avx512.yml`](../.github/workflows/bench_avx512.yml) | `workflow_dispatch`, `issue_comment` | the AVX-512 kernel sweep; the reference host fuses AVX-512 off, so it needs the `avx512` runner. The head is pinned and checked against the push record, and fork pull requests are refused, as on `bench_baremetal.yml` |
| [`bench_aarch64.yml`](../.github/workflows/bench_aarch64.yml) | `workflow_dispatch` | the `domain` suite on `macos-latest` (aarch64-apple-darwin). Report-only: a shared hosted runner cannot resolve the provenance-check overhead, so no parity ratio may be quoted from it |
| [`codeql.yml`](../.github/workflows/codeql.yml) | `pull_request`, `schedule`, `workflow_dispatch` | CodeQL code scanning. A pull request analyses only the languages whose files it changes, and a docs-only one analyses none; the daily schedule analyses all nine on `main`. A push to `main` does not trigger it (§3, *The fast lane and the runner budget*). Java is analysed from a traced Maven build of `bindings/java` on JDK 22 and Go from autobuild; the other seven extract without a build |
| [`copilot-setup-steps.yml`](../.github/workflows/copilot-setup-steps.yml) | `workflow_dispatch`, and `push`/`pull_request` touching the file | the job Copilot cloud agent runs before it starts: it installs the pinned `discipline` binary so the agent hooks in `.github/hooks/discipline.json` can run (a hook whose command is missing is skipped). The Claude Code cloud equivalent is `.claude/hooks/discipline-bootstrap.sh`, run at session start; `.agents/hooks.json` configures agy. All three hook files and this workflow are written by `discipline hook install --observe` (Copilot adds `--cloud-agent`) and moved to a new release with `--upgrade`, in the same change that moves the `ci.yml` pins |
| [`nightly.yml`](../.github/workflows/nightly.yml) | `schedule`, `workflow_dispatch` | full Miri, ThreadSanitizer, the Miri UB-site census, the Tier-1 Miri shard time-margin guard, Go module tag drift, the nightly bench report, `nightly-sentinel` (§8) |
| [`pages.yml`](../.github/workflows/pages.yml) | `push`, `workflow_dispatch` | builds and publishes the documentation site |
| [`python.yml`](../.github/workflows/python.yml) | `push` (tags), `release`, `schedule`, `workflow_dispatch` | the OS × Python test matrix (daily on `main`, and on tags), the wheel matrix and its publish path |
| [`release.yml`](../.github/workflows/release.yml) | `push`, `workflow_dispatch` | tagged release artifacts; generates CycloneDX v1.5 SBOM (`expanse.cdx.json`), cryptographically attests SLSA build provenance and SBOM via GitHub Actions and Sigstore, and attaches offline provenance bundles (`expanse.intoto.jsonl`) for OpenSSF Scorecard `Signed-Releases` compliance; after the GitHub Release anchor, one publish job per channel, including `publish-homebrew` (formula to `orieg/homebrew-tap`, Portfile as a release asset — [PACKAGING.md §2.15](PACKAGING.md)) |
| [`rerun-unacquired.yml`](../.github/workflows/rerun-unacquired.yml) | `workflow_run` (`ci.yml`, `python.yml` finished), `schedule`, `workflow_dispatch` | re-runs the jobs GitHub never gave a runner. A hosted job that no runner picks up is ended by GitHub as `cancelled` with no steps, which fails `ci-gate` with nothing verified; the macOS arm64 pool does this often. Each time one of those two workflows finishes, and on a timer as the backup because scheduled runs start hours late here, [`scripts/rerun_unacquired.py`](../scripts/rerun_unacquired.py) looks at the newest finished `ci.yml` and `python.yml` run per event and branch, and re-runs its failed jobs only when GitHub's not-acquired annotation is on at least one job and no other job failed, up to five attempts. A run with a failure of its own stays red. Runs that can publish (`release.yml`, a dispatched `python.yml`) are not touched. A manual run is a dry run by default |
| [`scorecard.yml`](../.github/workflows/scorecard.yml) | `push` (`main`), `schedule`, `pull_request` | OpenSSF Scorecard supply-chain security analysis. Scores the repository's supply-chain practices against OpenSSF best practices. Runs weekly, on pushes to `main`, and on pull requests touching the workflow, policy or installer (a pull request's run verifies CLI installation and SARIF generation but uploads nothing, as Scorecard evaluates the default branch). Uses the scorecard CLI release binary pinned by version (v5.5.0) and SHA-256 checksum via `scripts/install_scorecard.sh` rather than `ossf/scorecard-action` (which runs a tag-pinned container). Output is emitted as SARIF 2.1.0 using `.github/scorecard-policy.yml` and uploaded to GitHub code scanning across three categories (`supply-chain/branch-protection`, `supply-chain/local`, `supply-chain/online-scm`), with aggregate and per-check scores written to the step summary. Advisory: separate workflow, not in the `ci-gate` rollup |
| [`subsplit.yml`](../.github/workflows/subsplit.yml) | `push`, `workflow_dispatch` | pushes the read-only per-ecosystem subtree mirrors |

A benchmark whose host the `/bench` runner cannot be gets its own workflow rather than a
job inside `ci.yml`: a job there guarded by `if: github.event_name == 'workflow_dispatch'`
is unreachable, because `ci.yml` has no such trigger. That is not hypothetical — it
shipped that way and could never have run.


## 3. Scope-Based Fast Paths & Path Filtering

Turnaround stays low for non-code and localized PRs without losing required-check coverage:

- A single lightweight `detect-changes` job (`dorny/paths-filter@v4`) computes eighteen per-subsystem booleans: `rust-src`, `tooling`, `perf-tooling`, `concurrency-instrument`, `ycsb-concurrent-instrument`, `ablation-plan`, `visualizer`, `python`, `node`, `dotnet`, `java`, `ruby`, `php`, `wasm`, `go`, `integrations`, `sqlite`, `esp-component`. Every one of them is read by at least one job's `if:` — `scripts/check_ci_filters.py` fails if a declared output has no consumer, which is how the dead `docs` filter was found. Downstream jobs declare `needs: [detect-changes, fast-lane]` and `if: needs.detect-changes.outputs.<subsystem> == 'true' || github.event_name != 'pull_request'`; the second term runs a job on the scheduled and dispatched full runs, and `fast-lane` keeps it off pushes and drafts.
- **`rust-src` — "does Rust/C++ behaviour need re-verifying"**: `crates/**`, `include/**`, `tests/cpp/**`, `fuzz/**`, `Cargo.toml`, `Cargo.lock`, `rust-toolchain*`, `.github/actions/**`, plus `ci.yml` itself. It is the only filter that schedules the expensive safety lane (`miri`, `test-asan`, `fuzz-smoke`, `callgrind-smoke`) and the cross-compile matrix. It does **not** include `scripts/**`: no Rust job compiles or links a Python script. It also excludes `crates/expanse-hot-bench/**`, which is detached from the root workspace by its own `[workspace]` table and which none of the lanes this filter gates can compile (#671).
- **The step passes `predicate-quantifier: 'some-with-excludes'`, and that is load-bearing.** The action's default quantifier (`some`) reads a `!`-prefixed pattern as a picomatch negation OR'd with the others, so `rust-src`'s hot-bench exclusion meant "any path outside that crate" — true for essentially every diff. Path filtering for the Rust matrix was therefore inert from #671 (2026-09-04) until the quantifier was added: a docs-only PR skipped 37 of 40 jobs the hour before #671 merged and 0 of 69 after. Nothing failed, so nothing surfaced it. `scripts/check_ci_gate.py` now fails when a `!` pattern appears in a filter step without the quantifier, and pins the #671 pattern as its fail-then-pass case.
- **`tooling` — the repo guards**: `scripts/**`, `.github/workflows/**`, `.github/bench-suites.json`. Gates `lint`, which carries `bump_version.py`, `check_abi_parity.py`, `check_ci_gate.py`, `check_bench_suites.py` and the report-script self-tests. A PR that only edits the `/bench` suite manifest or `bench_baremetal.yml` therefore still runs the sync guard — without pulling in Miri, ASan, fuzz or Callgrind.
- **`perf-tooling` — the one real tooling↔Rust coupling, scoped to it**: `scripts/perf_report.py` and `scripts/bench_report.py` are executed by `instruction-counts`, `callgrind-smoke` and `test-aarch64`, so they gate those three jobs specifically rather than justifying `scripts/**` → everything.
- **`ci.yml` is no longer in `rust-src`; it is diffed per job instead.** The concern that put it there was right — an edit rewrites the build commands, flags, toolchains and `if:` gates of the safety jobs themselves, `main` is protected, and PR time is the sole place a broken or disabled safety job is observable before it lands. The glob was the coarse part: one entry stood in for 43 independent job definitions, so adding a step to `lint` woke Miri, ASan, loom, fuzz, Callgrind, every cross-compile lane and 34 binding checks. `scripts/ci_job_diff.py` loads the workflow at the base and head revisions and emits `changed-jobs`, so each job's `if:` can ask whether *its own* definition moved — the thing a path glob cannot express. The set is closed upward over `needs:`: a selected job selects every job it transitively needs, because GitHub skips a job whose prerequisite was skipped and the gate floor then reports the skipped dependant as narrowed by something other than the gate (a changed `pack-java` selects `test-java`, and a changed job behind the fast lane selects `fast-lane` and `lint`, which release it). The closure climbs one way only: a prerequisite's own edit does not select its dependants, and it does not climb through a job whose `if:` is `always()`, so an edit to the `ci-gate` rollup does not wake the matrix it summarises. `check_ci_filters.py` holds the rule from both sides: every job's closed selection must run, which needs the `changed-jobs` clause in each gated job's `if:`, and the job-diff cases run real edits of `ci.yml` through the differ. It **fails closed**: an unparseable revision, an unreadable base, an added or removed job, or any change outside `jobs:` emits `ci-workflow-all=true`, which is the old whole-matrix behaviour, with a `::notice::` naming the reason. Running the matrix never proved a job had not been *removed*; `.github/ci-jobs.txt` does, checked by `check_ci_filters.py` the way `check_public_api.py` checks the Rust surface. `nightly.yml` and `bench_baremetal.yml` carry no such risk for `ci.yml`'s jobs and sit in `tooling` only.
- `integrations/**` is C++ outside the cargo workspace, built by exactly one job (`test-rocksdb-memtable`) and already covered by the `integrations` filter, so it is not part of `rust-src`.
- `crates/expanse-sqlite/**` is a crate detached from the workspace, built by exactly one job (`test-sqlite`) on the `sqlite` filter, so it is excluded from `rust-src` as the other detached crates are.
- A PR touching only `docs/**`, `*.md` or `website/**` matches no Rust job and skips the Rust matrix entirely — but it does run `docs-lint`, which is unconditional, so a docs-only PR is never a zero-check PR. (This held before #671 and holds again with the quantifier in place; between the two it did not, and #776 is the worked example — 7 files, no Rust, 69 jobs, 0 skipped.)
- Known residual: `check_bench_suites.py` also asserts the generated table in `docs/BENCHMARKING.md`, but `lint` is not gated on `docs/**`, so a docs-only edit to that table is checked by the next PR that touches `rust-src` or `tooling` rather than by its own.
- **The fast lane and the runner budget.** GitHub-hosted runners are capped per account, not per repository: every repository on the account shares one pool of concurrent jobs, and one of five for macOS ([Actions limits](https://docs.github.com/en/actions/reference/limits)). A full run of this workflow is ~72 jobs, 9 of them macOS, so each run fills the pool and queues every other repository's jobs behind it. Four rules keep that down:
  - *Slow lanes wait for the fast lane.* `lint` and `docs-lint` (which carries the `orieg/discipline` gates) run first; `fast-lane` succeeds only when both passed (`lint` may skip, though a skipped `lint` also skips the jobs behind `fast-lane`, which is why `lint` reads every lane filter; see its row in §2), and every other job needs it. A run that fails lint or discipline takes three runners, not seventy.
  - *A draft pull request runs the fast lane only.* `ci-gate` fails on a draft, naming the reason, so a draft never shows a green required context; `ready_for_review` is among the `pull_request` trigger types and starts the full run. Open a pull request as a draft while iterating.
  - *A push to `main` runs the fast lane only when it lands a tree CI already passed in full.* The ruleset does not require a pull request to be up to date before it merges (`strict_required_status_checks_policy` is `false`), so a squash merge behind `main` lands a tree that no run built; of the 40 pull requests merged before this rule, 23 did. `detect-changes` therefore sets `push-verified` (`scripts/push_tree_verified.py`): true only when the pushed tree is byte-identical to the merged pull request's head tree **and** that head's latest full run succeeded. Any other push — a different tree, no associated pull request, an API error — runs every lane. The full matrix also runs on `main` on the daily `schedule` and on `workflow_dispatch` (`gh workflow run ci.yml --ref main`), whose concurrency group carries the event name so it never shares a group with the push run of the same commit. CodeQL and the `python.yml` test matrix run on the daily schedule rather than on any merge, verified or not. A release never rests on a fast-lane-only push run: `release.yml`'s gate requires a `ci.yml` run on the tagged commit whose `fast-lane` job succeeded, and dispatches one when none exists (`scripts/release_ci_gate.py`, `docs/PACKAGING.md`).
  - *Version axes run on Linux.* `test-node` and `test-php` test every supported version on Linux and the newest on macOS and Windows.
  `check_gate_floor.py` checks the fast lane's outcome in `ci-gate`: on a verified push it and every gated job must have skipped, and on any other push it must have succeeded; on a draft the gate fails; on any other event it must have succeeded, or the gate fails because no slow lane ran. A gated job is judged by its own `if:` only when the fast lane succeeded.
- The `CI Gate / All Checks Passed` rollup satisfies branch protection once its dependencies conclude (skipped jobs count as passing), so PRs never deadlock in "Pending" behind a filtered-out check.

---

## 4. Performance Regression Guard & Deterministic Benchmarking

### 4.1 Why deterministic instruction counting
Wall-clock timing on shared cloud runners exhibits large multi-tenancy / thermal / hyperthread noise, causing false-positive failures. The `instruction-counts` job instead counts **instructions retired** (and cache accesses) via Valgrind/Callgrind, which is deterministic on x86-64 Linux: the same commit yields the same instruction count on any runner, so changes as small as `0.1%` reflect real codegen/algorithmic differences.

The same determinism was measured, not assumed, on the AArch64 lane before that lane was allowed to gate. Two consecutive `ubuntu-24.04-arm` runs whose commits touched no `crates/`, `Cargo.toml` or `Cargo.lock` content produced **byte-identical counts across all 20 `smoke_instructions` arms** — zero drift, not drift below a threshold (measured: `ubuntu-24.04-arm` Neoverse-N2, runs `33124978928` and `33128212931`, both at tree `69ed1774`). That is what makes a shared ARM runner an admissible instrument under AGENTS.md §8.4: the counts are exact integers with zero variance, so co-tenant load cannot perturb them.

**The valgrind build is pinned, not the distro's.** Every GitHub-hosted Callgrind job — `instruction-counts`, `callgrind-smoke`, `test-aarch64` and `rocksdb-locate-ir-bound` — installs valgrind through the composite action [`.github/actions/valgrind`](../.github/actions/valgrind/action.yml), which builds release 3.27.1 from the sourceware tarball, checks it against a SHA-256 pinned in the action, caches the installed prefix per runner OS, architecture and distro release, puts it first on `PATH`, and exports its `include/` on `CPATH` so the RocksDB bound's `<valgrind/callgrind.h>` client requests come from the same build. Ubuntu 24.04's package is valgrind 3.22.0, and releases before 3.24.0 carry upstream [bug 492663](https://bugs.kde.org/show_bug.cgi?id=492663) ("Valgrind ignores debug info for some binaries"): for a PIE whose first read-write `PT_LOAD` segment ends exactly where the second begins, the kernel maps the pair as one region, valgrind waits for a second read-write mapping that never comes, and it never reads the binary's symbols. iai-callgrind's `--toggle-collect` then matches nothing and every arm counts 0 instructions. Whether a bench binary gets that layout depends on its size, so any change can trigger it (#1216). The action fails the job when the build fails — there is no fallback to the apt package, which would reinstate the bug unseen (AGENTS.md §8.1) — and its last step prints `valgrind --version` and fails unless the `valgrind` on `PATH` is the pinned build at 3.24.0 or later. Determinism above is a property of one valgrind version: both the merge base and the head are measured inside the same job, with the same build, so a version bump moves both sides of a comparison together. The bare-metal reference host (`bench_baremetal.yml`) uses the host's own valgrind and is not covered by this action.

### 4.2 Automated failure thresholds
[`scripts/perf_report.py`](../scripts/perf_report.py) compares PR-branch instructions against a base bench (`--base`) and, with `--fail-on-regression`, turns regressions into a job failure:
1. **Single-benchmark threshold**: any benchmark above `--max-regression-pct` fails CI.
2. **Multi-benchmark threshold**: more than one benchmark above the noise floor fails CI.

The job wires `--fail-on-regression` with a deliberately loose `--max-regression-pct 5.0` (shared runners are noisy; the `0.1%` figure above is Callgrind's measurement/display resolution and the *review* threshold — see `docs/BENCHMARKING.md` and AGENTS.md §6 — not the automated failure threshold). On pull requests the job captures the merge-base bench and supplies it via `--base`, arming the guard. `callgrind-smoke` (x86-64) and `test-aarch64` (AArch64) run the identical mechanism over the same `smoke_instructions` bench, so a codegen regression that only manifests on one ISA is caught on that ISA. The pipeline degrades loudly, never silently:

- **Pipefail on bench steps** — the `cargo bench … | tee` steps run with `shell: bash` (implies `set -o pipefail`), so a crashed benchmark fails its step instead of exiting `0` through `tee`.
- **Empty/near-empty head parse is a hard failure**, with or without `--fail-on-regression`: a run that measured nothing (or lost most of the base's arms to a partial crash) can never render "🟢 0 Regressions".
- **Base-present/head-missing arms are reported explicitly** in the report rather than silently dropped from the comparison.
- **A base capture that fails stays non-fatal** (`|| true` on the base pass — a broken base commit must not hard-block PRs), but the report then renders a prominent "⚠️ NO BASELINE — regression gate did not run" section, not a quiet chip.
- **A zero instruction count is never a measurement.** No arm executes zero instructions, so an arm whose `Instructions` parses as 0 means Callgrind collected nothing for it. A zero **head** arm is an integrity failure. A zero **base** arm is dropped from the comparison under the default `--zero-base no-baseline` — the section above, naming the zero counts — so a broken merge base still never blocks a PR; `--zero-base fatal` makes it an integrity failure instead. Integrity failures exit 1 whether or not `--fail-on-regression` is given, and turn the header chip red: before this, a base that counted 0 on every arm rendered "🟢 0 Regressions" (#1216).
- **A missing head artifact fails the step.** The guard steps assert their inputs exist (`instruction-counts.txt` / `bytes-per-key.txt` / `vs-stock.txt`, `smoke-instruction-counts.txt`, and `aarch64-smoke-instructions.txt`) and `::error` + exit 1 when one is absent. Previously the invocation sat inside an `if [ -f … ]` wrapper, so a crashed benchmark skipped the guard and the step exited `0`.

Both report scripts ship unit-style checks for this behavior — `python3 scripts/perf_report.py --self-test` and `python3 scripts/bench_report.py --self-test` — and the `lint` job runs them on every PR. It also runs `tests/test_perf_report.py`, which fails if a Callgrind arm in the harnesses has no report category or no explicit operation count, or if the report's memory ceilings differ from those `examples/bytes_per_key.rs` enforces.

### 4.3 Interleaved dual-arm ratios (where instruction counting is unavailable)
For end-to-end runtime comparisons (e.g. the PHP runtime, JIT paths), never compare absolute wall-clock across runs. Measure two arms — **Arm S** (pristine baseline) and **Arm C** (candidate) — in alternating interleaved rounds on the same runner, and gate on the ratio `Candidate / Baseline`. Runner slowdown scales both arms equally, keeping the ratio noise-free.

### 4.4 Controlled performance-bypass protocol
An intentional trade-off (safety hardening, new feature, metadata tagging) is approved explicitly:
- Add a literal `allow-regression: <reason>` line to the PR body — the directive must **begin its own line**, then the colon and a nonempty reason on that same line — plus a **Performance Trade-off Disclosure** section (regressed metric + load-bearing rationale + net win). `perf_report.py` accepts **only** this strict form: a bare `allow-regression` substring, `perf-override: approved`, a quoted copy of the policy text, or any mid-line prose mention (including inside a markdown table cell or an inline code span) approves nothing. Writing *about* the override in a PR body must never arm it — the line anchor is what guarantees that, and `perf_report.py --self-test` pins the cases. CI records a genuine override in the step summary and allows the PR.
- The reason must carry a **resolvable citation** — a CI run URL or a committed artifact path — and every number in it must appear in that source (AGENTS.md §6, §8.7). An override whose reason cites nothing is **void**: `perf_report.py` leaves the gate armed, exits non-zero, and reports `Regression override is void — no resolvable citation` along with the reason as given. A bare commit SHA does not qualify; it names a revision, not a measurement of it. `perf_report.py --self-test` pins both directions.
- Every citation must also measure the code under review (AGENTS.md §6); `perf_report.py` checks each one, and `wasm_fuel.py` shares the check. A cited run must hold the numbers it is cited for. `cancelled`, `timed_out`, `startup_failure`, `action_required`, `stale` and `skipped` runs never do. A `failure` run does when every measurement job it started — `instruction-counts`, `callgrind-smoke`, `test-aarch64`, `wasm-fuel` — reached its regression-guard step with every earlier step `success` or `skipped`; that is how the check tells a tripped guard from a crashed benchmark, reading the step conclusions from `actions/runs/{id}/jobs`. A PR that regresses therefore cites the run that measured it: read the failing report, add the line citing that run, and push again (an empty commit suffices) — the body is read from the event payload, so only the next run sees the line. The run's head must be reachable from the PR head, and a cited data artifact must post-date the branch's newest `crates/`/`include/` change. A citation the instruments cannot decide — API unavailable, run still in progress, no base ref — is a named `::notice::`, never a silent pass. Each measurement job gates in a step of its own after the steps that measure, since a step that both measured and gated fails the same way on a regression and on a crash; `perf_report.py --self-test` pins the job names, the guard steps and that layout against `ci.yml`.
- If the regressed arm is covered by a documented exemption (`docs/BENCHMARKING.md` rule 16 — the random arms of `map_get`, `set_contains` and their C-ABI twins), cite the rule instead of opening an override. The exemption's scope is narrow; a regression on any other arm is a regression.

### 4.5 Memory density assertions (deterministic)
`memory-budget` runs `examples/bytes_per_key.rs` and `examples/bytes_per_key_32.rs`: total heap bytes ÷ key count against strict per-distribution ceilings. These are deterministic allocator-accounting numbers, unaffected by machine load, so unlike timing tables they can hard-gate a build. Raise a ceiling only deliberately, updating the `BENCHMARKING.md` row in the same commit.

### 4.6 Concurrency scaling-ratio guard (nightly, warn-only)
The instruction gates above are single-threaded and deterministic by design. They cannot catch a change that serializes concurrent readers or silently degrades the optimistic path to the mutex fallback: Callgrind serializes threads, and raw wall-clock ops/s is too noisy to threshold tightly.

The nightly `bench-report` job therefore runs `benches/concurrency.rs` — all `Sync*` types plus baselines, on a reduced sweep via `EXPANSE_BENCH_THREADS` / `EXPANSE_BENCH_WORKLOADS`. It gates on **scaling ratios**: total ops/s at max threads ÷ 1 thread, per (engine, workload). `scripts/bench_concurrency_check.py` compares those against the previous nightly's `concurrency-baseline` artifact, using the same upload/download round-trip as the `bindings-baseline`.

Ratios are robust to host-load drift, so a generous 30% relative-drop threshold flags real scaling collapses while tolerating scheduler noise. The gate is **warn-only** today (no `--fail-on-regression`); promotion to failing is gated on the baseline staying quiet across several consecutive unmodified nightlies ([#360](https://github.com/orieg/expanse/issues/360)). `/benchmark concurrency` runs the same instrument report-only on the bare-metal host. Suite and knob details: `docs/BENCHMARKING.md` §2–3.

### 4.7 File deletion rationale gate & completeness floors
A green test suite only proves that what is present passes, not that what should be present is present. To prevent silent code/test shrinkage or accidental merge regressions:
- **Deletion rationale gate** ([`scripts/check_deletion_rationale.py`](../scripts/check_deletion_rationale.py)): any PR that deletes tracked files compared to the base branch (`git diff --diff-filter=D`) fails CI unless the PR body includes a line-anchored `removes: <reason>` or `deletes: <reason>` directive. Ref/diff determination failures fail loud (`EXIT=1`).
- **C ABI symbol floor** ([`scripts/check_abi_parity.py`](../scripts/check_abi_parity.py)): fails if total exported C ABI functions fall below the pinned floor (≥ 100 symbols) without an explicit `allow-symbol-shrink: <reason>` directive. The floor constant (`MIN_C_SYMBOLS = 100`) is verified against the base ref via `git show`, preventing diffs from lowering the constant without an override. The zero margin (exactly 100 symbols vs floor of 100) is deliberate: the first legitimate deprecation trips the floor and requires an explicit rationale. Renaming the constant trips base resolution and intentionally requires the override.
- **Workspace test count floor** ([`scripts/check_test_floors.py`](../scripts/check_test_floors.py)): fails if workspace test counts drop below the pinned floor (≥ 300 tests) without an explicit `allow-test-shrink: <reason>` directive. The floor constant (`MIN_WORKSPACE_TESTS = 300`) is verified against the base ref via `git show`, preventing diffs from lowering the constant without an override. The thin margin (305 tests vs floor of 300) is deliberate so substantial test deletions trip the gate immediately. Renaming the constant trips base resolution and intentionally requires the override.
- **Miri UB-site census** ([`scripts/miri_ub_sites.py`](../scripts/miri_ub_sites.py); nightly job `miri-ub-sites`; [#1086](https://github.com/orieg/expanse/issues/1086)): the regression gate for the two classes of undefined behaviour the `Sync*` wrappers used to reach, data races on optimistic loads and aliasing violations, which neither Miri tier can observe: the threaded `sync::tests` are compiled out under Miri, and a tier runs one schedule under one model. Every entry of the manifest is `clean`. The census runs each workload in `sync::miri_ub_sites` in its own Miri process under three checks — the race detector alone, and the aliasing model alone under Stacked and under Tree Borrows — and fails when a site's state differs from [`.github/miri-ub-sites.json`](../.github/miri-ub-sites.json): a site that stops reproducing, a different UB, or UB where the manifest records `clean`. A moved innermost frame is a notice, not a failure: Miri's schedule decides it. A fix therefore flips its entry to `clean` by an explicit edit, which is the record that it landed. The census is pinned to the toolchain and host target the manifest was generated with (its `toolchain` and `target`; both census jobs run that nightly on the x86_64 `ubuntu-26.04` runner, and `--self-test` fails if either drifts from the manifest): Miri's schedule for a seed depends on both, and a run on another target is `could-not-check`, not a verdict. Moving to a newer nightly means regenerating the manifest with `--observe`. The job is a fourteen-way matrix over `--shard I/14`, which deals entries (one workload under one check, each its own Miri process) round-robin in manifest order, so each shard stays inside the 90-minute limit; `--self-test` checks that the shards partition the manifest, that the matrix list and the `/14` agree, and that every shard of the matrix mixes checks (N is not a multiple of 3; at a multiple, each shard would hold one check only). A workload's three checks are adjacent in the manifest, so they land in three shards. A five-way matrix dealing whole workloads outgrew the limit on two shards (#1269), and the costliest workload's three checks together take about half the limit, so whole-workload shards cannot be sized below that. The census runs on Linux because a macOS runner is one of five for the whole account, and a shard that never gets one ends `cancelled` without checking anything (#1944). The `miri-ub-sites-pr` job in `ci.yml` runs a subset of the workloads at seed 0 on every pull request that changes Rust source. A shard that hits the limit ends `cancelled`, and the alert step fires on that too. The workloads are `#[cfg_attr(miri, ignore)]`, so the Tier-3 shards skip them; `lint` validates the manifest against the module with `--self-test`, and `.github/miri-ub-sites.json` is in the `tooling` filter so a manifest-only change runs it.
- **Miri shard census & Tier-1 time-margin guard** ([`scripts/check_miri_shards.py`](../scripts/check_miri_shards.py); [#1641](https://github.com/orieg/expanse/issues/1641)): for the per-PR Tier-1 lane, the `miri` job must declare `name: ... (${{ matrix.shard }})` and a positive integer `timeout-minutes`, the union of its shard filters must equal the unsharded filter in `scripts/gate.sh` and in `AGENTS.md` §5, no filter word may sit in two shards, every lib test a filter word selects must be selected by exactly one shard (the filters are libtest substring matches, so a word such as `map::` would also select `blobmap::` tests), every shard and every filter word must select a test, and the `ablation_` step must name an existing shard. With `--check-margin` (run nightly by `miri-tier1-margin` in `nightly.yml`), the script reads `name` and `timeout-minutes` from `ci.yml`, inspects the 10 most recent consecutive full `ci.yml` runs on `main` (skipping `push-verified` fast-lane-only push runs via `release_ci_gate.classify` and reading job records through `check-suites/{id}/check-runs`, which omits per-step payloads that cause HTTP 502s on `/actions/runs/{id}/jobs`), and fails closed if fewer than 10 full runs exist, if any shard did not complete with `success` (a shard hitting `timeout-minutes` ends `cancelled`), or if any shard leaves less than 180 s below the 1,200 s job timeout. For the nightly Tier-3 lane, the lib shards are a map from top-level module to shard held in this script, and `lib-rest` is the complement, so every lib test (from `cargo test --lib -- --list`) is in exactly one shard by construction and a new module lands in `lib-rest` rather than nowhere. The script fails on a stale module in the map, a matrix that disagrees with the map, an integration target under `crates/expanse/tests/` that is neither in the matrix nor file-level `#![cfg(not(miri))]`, a matrix entry with no file behind it, and a `capi-` matrix entry that `CAPI_SHARDS` does not declare or a declared one the matrix lacks. The nightly job selects each lib shard's tests by exact name (`--select` → `--exact`) rather than by libtest's substring filters, which had selected `blobmap::`, `bytesmap::`, `strmap::` and `mutate_map::` under the filter `map::`.

---

## 5. Tiered Miri & Undefined-Behavior Prevention

- **Tier 1 (per-PR, `ci.yml`)**: `miri` runs `cargo miri test -p expanse-trie --lib` over an explicit filter list — `leaf`, `node`, `slot`, `alloc`, `bits`, `types`, plus the `blobmap`/`strmap`/`bytesmap` deferred-dispose round trips and one single-threaded drive of the shared-tree engine per flavour (`map::tests::occ_engine_single_thread_under_miri`, `set::tests::occ_engine_single_thread_under_miri` — the `OCC = true` monomorph's raw-pointer discipline, #568 PR 3), the insert-path cache on the `JudyLIns`/`JudyLGet` slot entry points (`map::tests::slot_calls_on_a_warm_insert_path` — the cached terminal's raw dereferences, which no other lib test reaches), the flat (non-OCC) map and set insert walks and insert-path caches across moves (`map::tests::warm_insert_path_across_a_move`, `set::tests::warm_insert_path_across_a_move`), `compact()` on both flavours, whose bulk builders write raw leaves, value arrays and branch subarrays (`map::tests::compact_`, `set::tests::compact_`, METHODOLOGY §12.5 of the remove-retention suite), and the OCC lock and epoch primitives' unit tests (`occ::tests::` — Miri fails `compare_exchange_weak` spuriously, which is how a single-attempt try-lock on a weak CAS shows up). Heavy op-sequence tests are left to proptest and fuzzing. The job skips on non-Rust diffs (§3). It is a four-shard matrix over that filter list, each shard under the job's 20-minute limit. The lane was first split in two when the unsharded filter's test step reached 556–762 s on `main` *(measured: runs 36033135407–36070305664 of `ci.yml` on `main`, 2026-09-24, per-test wall time from the job logs' line timestamps — libtest runs the tests one after another under Miri)*. Two shards stopped fitting as tests were added: over the 24 successful runs of each shard in runs 36259415879–36345977718 (2026-09-26 to 2026-09-27, 14 of them on `main`), the per-test wall times summed to a median of 650 s and a maximum of 754 s on shard 1, and 712 s and 830 s on shard 2, the slowest shard-2 job took 899 s of the 900 s limit, and two consecutive attempts of shard 2 in run 36343484603 were cancelled at it, the first after all 76 of its tests had passed and the second before they finished. Toolchain, cache and build add 46–93 s per job, so the test time is what has to shrink. libtest's own `finished in` figure is Miri's virtual clock under isolation and is not used. The medians, largest first: `strmap::tests::deferred_olc_drained_branch_u_sub_maps_are_pruned` 212 s, `map::tests::compact_matches_a_fresh_build` 174 s, `set::tests::compact_matches_a_sorted_build` 159 s, `map::tests::occ_engine_single_thread_under_miri` 124 s, `set::tests::occ_engine_single_thread_under_miri` 109 s, `sync::miri_tests::map_wrapper_survives_the_root_promotion_under_miri` 79 s and its set twin 70 s. Their sizes are what they pin, so the lane is split rather than trimmed, by filter group: shard 1 takes the engine drives (`sync::miri_tests::`, both `occ_engine_single_thread_under_miri` tests, the warm insert paths, the slot entry points, `occ::tests::`, `node::`, the bytes-map round trip), shard 2 the `compact_` builders, `alloc::`, `bits::` and the `ablation_` step, and shard 3 the strmap deferred and cursor tests, `leaf::`, the blob-map round trip, `slot::` and `types::`. From the same runs' medians each shard carries about 450 s, and 522–539 s if every test in it hit its slowest observed time together *(projected: summed per-test figures from the runs above; the first runs of this split are the measurement)*. The C ABI step ran on shard 2 from then until #1651. Shard 3 job times are bimodal across runners: 460–510 s on the faster ones and 750–903 s on the slower, with three consecutive slow jobs at 892, 897 and 903 s, the last cancelled at the limit *(measured: `ci.yml` runs 40114221855 (`fix/1602-strmap-capped-resync`), 40117877669 and 40191021362, 2026-10-24 to 2026-10-25, job durations from the API)*. In the slow shard-3 job of run 40117877669 the lib filter took 632 s and the C ABI step 214 s, while shard 2 took 440–588 s in every run sampled. With the C ABI step on shard 2, both slow-runner shards sum to roughly 670–690 s *(projected: the per-step figures above; the next runs are the measurement)*. Each filter names whole modules or single tests; the four shards select 38, 55, 44 and 12 tests, partitioning the unsharded filter's 149, and each shard fails if it runs zero tests. #1651 moved the collector's freelist head into an atomic, and under Miri the collector-heavy tests ran about 1.7× slower: on shard 1, the 49 tests both runs completed summed to 498 s before and 865 s after, and both shard 1 and shard 2 were cancelled at the 15-minute limit in two consecutive runs, while shard 3's `leaf::` tests, which never reach the collector, moved by 5–8% *(measured: `ci.yml` runs 41971736351 at `6a6e9a32` and 42012624778 at `bfebbda8`, per-test wall time from the job logs' line timestamps)*. The lane therefore became four shards: `sync::miri_tests::` left shard 1 for a shard 4 of its own, and the C ABI step moved from shard 2 to shard 4, beside the drives of the same shared containers; the limit went to 20 minutes for the bimodal runners above. Across 31 consecutive full `ci.yml` runs on `main` under that four-shard split (`ubuntu-26.04`, exact-size `NodeAlloc` active), zero shards cancelled and start-to-completion job times spanned 258–548 s (median 380 s) on shard 1, 374–729 s (median 503 s) on shard 2, 462–969 s (median 677 s) on shard 3, and 464–846 s (median 595 s) on shard 4 — minimum headroom 231 s below the 1,200 s timeout *(measured: `ci.yml` runs 46132247236 at `bbbf49c9` through 47225471990 at `f5149856`, 2026-11-28 to 2026-12-03, check-run timestamps from `check-suites/{id}/check-runs`)*. `scripts/check_miri_shards.py --check-margin` (`nightly.yml` job `miri-tier1-margin`, [#1641](https://github.com/orieg/expanse/issues/1641)) enforces a 180 s minimum margin (1,020 s ceiling) across the 10 most recent consecutive full `main` runs, reading `timeout-minutes` directly from `ci.yml`. Catches Stacked/Tree Borrows and provenance violations before merge. The filter list itself is written out in four places — this section, `ci.yml`'s `miri` job (as the union of its shards), [`scripts/gate.sh`](../scripts/gate.sh) and `AGENTS.md` §5 — and `scripts/check_miri_shards.py`, run by `lint`, fails when the last three disagree or when the shards stop partitioning the tests they select (§4), so adding or removing a test means editing the three and placing it in one shard; the `ablation_` Miri invocation that sits beside it in both `ci.yml` and `gate.sh` is a separate command with its own filter and is left alone.
- **Exact-size nodes (every Miri lane)**: under `cfg(miri)` a plain tree's `NodeAlloc` takes each block from the system allocator at exactly the requested layout instead of carving it from a 4 KiB slab page, so a read past a node or of a freed node is reported ([TESTING.md](TESTING.md), Miri). Every Tier-1 shard also runs the mode's negative control: `alloc::tests::miri_canary_read_one_byte_past_a_node` with `--ignored --exact`, which must end in Miri's `Undefined Behavior: memory access failed` report naming the canary. A pass, a build error, a filter that matched nothing, the canary's failed precondition (its node sits on a slab page) or its final panic fails the step. One system allocation per node costs the interpreter more than a slab carve, so the shard timings below predate the mode and are to be re-read from the CI runs that follow it.
- **Tier 2 (merge gate)**: `ci-gate` requires Tier 1 Miri to pass before a PR is mergeable.
- **Tier 3 (nightly, `nightly.yml`)**: the whole Miri-visible suite of `expanse-trie` and one C ABI target of `expanse-capi`, as a 20-shard matrix, each shard with its own 180-minute budget: nine lib shards — module groups `cursor`/`cursor32`, `set`/`set32`, `map`/`map32`, `sync`, `sync32`, `blobmap`/`bits`, `strmap`, `bytesmap`, and `lib-rest` for every other module — plus the ten integration targets that are not file-level `#![cfg(not(miri))]`, plus `capi-test_dnsmap_capi`, which is `cargo miri test -p expanse-capi --test test_dnsmap_capi` and must report a non-zero pass count: the `expanse_dnsmap_*` handle's `Box` round trip, its raw out-pointer writes and its null-handle paths, which no other Miri lane reaches (the C ABI step of Tier 1 covers the shared maps only). The C ABI targets run this way are the `CAPI_SHARDS` list of the same script. The module→shard map lives in [`scripts/check_miri_shards.py`](../scripts/check_miri_shards.py), which the `lint` job runs as a census (§4), and the job selects a lib shard's tests by exact name from that map, never by libtest's substring filters. Miri reports one CPU to the program, so libtest runs the shard's tests one after another on one interpreter thread; a shard's wall time is the sum of its tests, and `--report-time` figures under Miri's default isolation come from the interpreter's virtual clock (they rank tests within a run, they are not seconds). The shards were sized from a measured run of this tree, one shard per pinned core of the reference host's 5 GHz performance cores (E-core where marked) *(measured: hybrid desktop, Intel Core i9-12900F, nightly Miri, 2026-09-06)*, and the job durations of the first scheduled run that completed, on GitHub-hosted `ubuntu-latest` runners, toolchain setup and build included *(measured: run 34020428713, 2026-09-06)* — the hosted runner takes 1.5–1.65× the reference core on the four lib shards that dominate:

  | shard | Miri-visible tests | wall, reference host | job, hosted runner | note |
  |---|---:|---:|---:|---|
  | `lib-set` | 44 | 1,119 s | 29 min | largest remaining items: `set::materialize_differential`, `set32::remove_range_matches_btreeset_model` (both Miri-sized) |
  | `lib-cursor` | 12 | 873 s | 22 min | `random_and_zipfian` at 2 of its 12 rounds, `cursor32_matches_model` unchanged |
  | `lib-map` | 41 | 1,951 s | 49 min | `map::batch_lane_occupancy_profile` and the two `batch_width_parity_*` tests are the map half; the map32 models are Miri-sized |
  | `lib-rest` | 176 | not re-measured | not re-measured | every module the other lib shards do not name; `validate::node_bytes_sum_to_mem_used` stops at 5,000 keys under Miri. The counts in this row and the next two are the tests the 2026-10-28 run's `lib-rest` ran under Miri, ignored ones included (`cargo test --lib -- --list` also lists tests gated off Miri, so it gives 178, 52 and 10). Its modules other than `strmap` and `bytesmap` took about 1,700 s of it by the log's line timestamps *(measured: nightly run 40666187613)* |
  | `lib-strmap` | 48 | not re-measured | not re-measured | Split from `lib-rest`, with `lib-bytesmap`, when `lib-rest` went from a 170-minute job on 2026-10-28 to cancelled at the 180-minute budget on 2026-10-29 and 2026-10-30. `strmap` took about 3,800 s of the 2026-10-28 run, `shared_map_filled_by_joined_writers_validates` 1,900 s of it *(measured: nightly run 40666187613)* |
  | `lib-bytesmap` | 10 | not re-measured | not re-measured | `sync_bytes_map_from_joined_writers_validates_under_with_locked` alone took about 4,580 s on 2026-10-28 and 8,630 s on 2026-10-30, where the shard's other nine tests took under 150 s together; a threaded test, so its interpreter time varies with the schedule *(measured: nightly runs 40666187613 and 41037816773)* |
  | `lib-sync` | 171 | not re-measured | not re-measured | `sync::tests` is `cfg(all(test, not(miri)))` in full; the count is the Miri-visible `sync` tests of nightly run 39749181020 (2026-10-22, 48 of them ignored), which took about 2,130 s of that run's wall time by the log's line timestamps *(measured: nightly run 39749181020)* |
  | `lib-sync32` | 24 | not re-measured | not re-measured | Split from `lib-sync`, which was cancelled at the 180-minute budget on 7 of the 8 nightlies from 2026-10-20 to 2026-10-27; the one that completed ran for 111 minutes as a job. Read from the logs' line timestamps between test results, `sync32` took about 4,490 s of that run and about 7,110 s of the 2026-10-27 run, where `stalled_reader_backlog_census` alone took 4,052 s and `ordered_reads_match_the_single_threaded_map` 2,618 s *(measured: nightly runs 39749181020 and 40477601544)* |
  | `lib-blobmap-bits` | 31 | 74 s (E-core) | 2 min | |
  | `no_heap_churn` | | 278 s | 9 min | |
  | `test_boundary_invariants` | | 48 s | 2 min | |
  | `test_blobmap` | | 36 s | 2 min | |
  | `test_domain` · `linearizability` · `test_value_compression` | | < 5 s each | 1–2 min | `test_value_compression` runs its five hand-written tests; its proptest is native-only |
  | `test_mem_used_order_invariant` | | not in the sizing run | — | added after it; four arms building two structures each, and Miri-sized to 2,000 integer and 1,000 string keys after the first scheduled run showed it still going past an hour |
  | `test_nav_slot_walk` | | not in the sizing run | — | added after it; the `JudyLNext`/`JudyLFirst` and `JudyLPrev`/`JudyLLast` slot walks against a model over eleven populations, and the `Judy1Next` set walk over the same eleven and a twelfth that removals demote to narrow sorted leaves, Miri-sized to 1,000 keys and 200 random probes per population |

  A test that is slow under Miri is sized with `cfg!(miri)`, and the size is chosen by coverage, not by feel: build the crate with `--cfg miri` and `-C instrument-coverage`, and compare the regions the test's binary reaches at the full and the reduced size. A size that drops an engine region is too small. A test that only reads source text runs no engine code and is `#[cfg_attr(miri, ignore)]`.

  Before this sizing the lane never completed: the single-job form was cancelled at its 60-minute cap on every scheduled run from 2026-09-01 to 2026-09-05, and the first sharded run would not have fitted either — `map32::tests::remove_range_matches_btreemap_model` alone ran for over two hours of wall time on the same core (forty rounds of a 3,200-key model with 64 range removals each) and `set::tests::from_sorted_iter_matches_insert` for 1,705 s on an E-core. Seven model tests therefore scale down under `cfg!(miri)` only — the two range-removal models (2 of 40 rounds), the map32 fused entry and range walks (1,000 of 4,000 keys), both `from_sorted_iter` tests (top population dropped), `set::materialize_differential` (populations ÷ 10), the cursor rounds and the validate census — every one at full size in the native `test` job on every PR. One lib test is `#[cfg_attr(miri, ignore)]` for its size rather than scaled: `bytesmap::tests::sync_bytes_map_hash_trie_settles_uncompressed` pins a trie shape that only exists at its full population (1.1 million writes over 100,000 keys), and it had not finished when `lib-rest` hit its limit (#1269); it runs at full size in the native `test` job. Two targets cannot run under Miri at all and are excluded rather than sized: `tsan_canary` (Miri's race detector reports the intended race as UB) and the proptest in `test_value_compression` (proptest's failure persistence calls `getcwd`, which isolation refuses); `proptest_model.rs`, `sync32_stress.rs`, `test_ycsb.rs`, `test_encoding_reference_sync.rs` and `test_visualizer_sync.rs` are file-level `#![cfg(not(miri))]` as before. A shard whose modules are all gated off Miri selects nothing and reports a warning annotation instead of failing. Failures open/update a deduplicated GitHub issue per shard; recovery auto-closes it (see §8).

---

## 6. Sanitizers, Differential Oracles & Concurrency Models

- **ASan core lane (`test-asan`)**: the core step runs `expanse-trie`'s lib tests and every integration-test target that `cargo metadata` lists, except the docs and data-sync targets named in the step's `ASAN_EXCLUDED_TESTS` — today `test_visualizer_sync`, which contains no `unsafe` and runs in the plain `test` job on every `rust-src` change. Over ten `main` runs the job took a median 642 s (367–703 s) against its 15-minute limit, and that one binary 277 s of it (up to 308 s), its density sweep building large maps under ASan's slowdown *(measured: job logs of `ci.yml` runs 36052069573–36080894010 on `main`, per-binary wall time from the logs' line timestamps)*; one PR run was cancelled at the limit inside it. The targets are read at run time, so a new test file joins the lane without an edit; an exclusion naming no test target fails the step, and so does a run of zero tests. `cargo test -p expanse-trie -- --list` shows the lane's selection (587 tests) and the excluded target (20) together equal the unfiltered selection, apart from the 10 doc tests, which a `--target` build never ran here.
- **Sanitizer matrix (ASan/UBSan/TSan)**: `test-asan` covers the Rust core; `test-rocksdb-memtable` runs `sanitizer: [none, asan-ubsan, tsan]` over the C++ `ExpanseMemTableRep` (TSan catches races in atomic sibling-leaf pointers and the optimistic reader path; TSan excluded on macOS); the nightly workflow runs `test-tsan` (`-Zsanitizer=thread`) across all `Sync*` and `Sync32*` Rust concurrent primitives with storage-engine suppressions (`.github/tsan-suppressions.txt`) to allow benign OCC optimistic reader loads, paired with an inverted-exit-code canary test (`tests/tsan_canary.rs`) ensuring TSan remains armed. Storage-level unbracketed races are caught by `assert_bracketed()` debug panics and Loom model checks rather than TSan.
- **Differential oracles**: `differential-oracle` runs identical operation sequences through `libexpanse` and stock C `libjudy`; the RocksDB integration adds a differential memtable test asserting byte-for-byte state equality against reference structures.
- **Concurrency models**: `loom` (`--cfg loom`) model-checks the `occ` protocol primitives — seqlock version ordering, EBR pin/advance retirement (a retirement waits 2 epoch advances), and the writer gate's entry/quiescence pairing, the last also through `sync`'s own `Shared::enter_writer` and `Shared::quiesce_writers`. It does **not** model a branch split; the `sync` read path as a whole is not loom-checkable (TESTING.md, layer 6). It also models an ordered read's validation rule in miniature (#900): `loom_ordered_read_hand_over_hand_is_not_enough` must find a returned key that was never the predecessor, and `loom_ordered_read_retained_read_set` must not. The same interleaving is replayed on the real validated walk, outside Loom, by the park-point tests in `sync::ordered_read_tests`. A multi-threaded history recorder (`tests/linearizability.rs`) validates OCC linearizability.

---

## 7. Network Resilience & Thundering-Herd Mitigation

Large matrices across many runner VMs can trip upstream rate limits / `504`s. Standards used across the pipeline and sister repos:

- **Resilient curl** (never bare `curl -f`): `curl --retry 5 --retry-delay 2 --retry-max-time 60 --retry-all-errors --retry-connrefused -fsSL "$URL" -o "$OUTPUT"`.
- **Startup jitter** for concurrent matrix jobs: `sleep $(( (RANDOM % 5) + 1 ))` before the first network request.
- **`max-parallel`** throttling for heavy release matrices hitting external CDNs/registries.
- **Step-level retries** (`nick-fields/retry@v3`) wrapping flaky setup (`setup-php`, `maturin-action`, `apt-get`).

---

## 8. Automated Nightly Failure Triage

Nightly workflows run out of band with no human watching PR checks, so failures are reported to an issue labelled `nightly-failure`.

- **`nightly-sentinel`** ([`scripts/nightly_sentinel.py`](../scripts/nightly_sentinel.py)) is the last job of `nightly.yml` and covers all the others. It reads their conclusions from the API and keeps one issue. It reports every job that concluded neither `success` nor `skipped`, every declared Miri shard the run does not contain, and a Miri shard that used more than 75% of its `timeout-minutes` in two scheduled runs in a row. A job cannot report its own timeout with `if: failure()`: a job that hits `timeout-minutes` ends `cancelled`, and one that no runner picked up runs no step.
- **Closing.** A run with nothing to report closes the issue. It does not when the issue has listed a fuzz or ThreadSanitizer job, because one green run does not show that such a finding is gone (AGENTS.md §8.11.9), or when the run skipped a Miri job.
- **Failing closed.** If it cannot read the run or write the issue, the sentinel job fails.
- `test-tsan` also keeps its own issue, which carries the reproduction commands and is never closed automatically.
- **By hand.** `gh workflow run nightly.yml --ref <branch> -f only=miri` runs the two Miri jobs; `only=bench` runs `bench-report`. On a manual run the sentinel prints its report and writes no issue. `python3 scripts/nightly_sentinel.py --repo <owner/name> --run-id <id> --dry-run` prints the report of a past run.

---

## 9. Configuration Options & Flags

- **`--fail-on-regression`** — turns `perf_report.py` regressions into blocking errors.
- **`--pr-body-file <path>`** — supplies the PR description so approval markers are parsed.
- **`--max-regression-pct <float>`** — max allowed single-benchmark instruction regression.
- **`--noise-floor <float>`** — threshold above which an instruction delta is a regression.
- **`--self-test`** — runs the unit-style checks built into `perf_report.py` / `bench_report.py` / `check_abi_parity.py` / `check_deletion_rationale.py` / `check_test_floors.py` / `check_miri_shards.py` (parse, gating, override matching, legend bands, and — for `bench_report.py` — that each ratio column's marker is graded by that column's declared direction and that an unmeasured arm renders as an absence rather than a zero) and exits.
- **`removes: <reason>` / `deletes: <reason>`** — PR body directive approving intentional file deletions.
- **`allow-symbol-shrink: <reason>`** — PR body directive approving intentional C ABI symbol shrinkage.
- **`allow-test-shrink: <reason>`** — PR body directive approving intentional test count reduction.
- **`RUSTFLAGS="--cfg loom"`** — swaps `std::sync::atomic` for Loom permutation-checked atomics.
- **`-C target-cpu=x86-64-v3`** — enables AVX2/BMI2/POPCNT for the comparative microarchitecture benches.

---

## 10. Things to Watch For & Common Pitfalls

1. **Teardown contamination in benchmarks** — in [`benches/instructions.rs`](../crates/expanse/benches/instructions.rs), data measured inside Callgrind must not run `Drop`/dealloc inside the timed block; use `core::mem::forget(data)` when measuring lookups.
2. **Zero-byte memory copies** — inserting at the end of a linear leaf (`pos == pop`) must not issue an unconditional `copy_nonoverlapping` of 0 bytes; guard with `if pos < pop`.
3. **C-vs-Rust ABI fairness** — compare `.so` against `.so` via `dlopen` (the `*_expanse_dl` arms) so static LTO doesn't skew stock-libjudy comparisons.
4. **Binary file searches** — never `grep`/`rg`/`sed` binary artifacts (`.so`, `.dll`, `.a`, `.tar.gz`); use `nm`/`objdump`/`python3`.
5. **`X | grep -q` under the runner shell** — workflow steps run `bash -e -o pipefail`; `grep -q` exits at the first match and closes the pipe, so a producer still writing (`llvm-readobj` over an archive, for instance) dies with EPIPE and the pipeline *fails on a match*. It is timing-dependent and rarely reproduces locally. Write the producer's output to a file, then grep the file.
6. **The docs-hygiene gate reads the PR body from the event payload** captured when the run was triggered — editing the body afterwards does not re-run or fix it; push a new commit. Its retracted-figure ledger matches literal tokens (`1.11×` is one), so a coincidentally identical ratio must be phrased differently (a percentage, or one more significant figure) rather than fought.

---

## 11. Future Improvements & Roadmap

- **Continuous flamegraph artifacts** — publish differential SVG flamegraphs on regression.
- **AArch64 Linux execution & Callgrind gating** — delivered on the GitHub-hosted ARM64 Linux runner (`ubuntu-24.04-arm`, Neoverse N2 or V3): native workspace tests, an asserted capability census, and a merge-base Callgrind regression gate.
- **Apple-Silicon Callgrind & the 128 B cache line** — still open, and the half of the original AArch64 roadmap item that #397 did *not* deliver. `macos-latest` runs workspace tests but no Callgrind (valgrind does not run there), so the platform where `docs/HARDWARE.md` §2.4 records a real performance risk — 128-byte lines against `align(64)` nodes — has no instruction-count coverage.
- **Automated corpus cache sync** — promote high-coverage nightly fuzz corpora into PR smoke checks.
- **Failing concurrency scaling gate** — promote the nightly warn-only ratio guard (§4.6) to blocking once the baseline stays quiet ([#360](https://github.com/orieg/expanse/issues/360)).

---

## 12. GitHub Actions Update & Runtime Policy

To ensure high supply-chain security, fast execution, and zero runner runtime deprecation warnings across the pipeline, Expanse enforces a strict **Actions Update & Runtime Policy**:

### 12.1 Native Runtime Alignment (Node 24+)
GitHub Actions runners periodically deprecate older Node.js action runtimes (e.g. Node 20 reached end-of-life and is deprecated on runners in favor of Node 24).
- **Prohibited Workarounds**: Setting insecure stopgap flags like `ACTIONS_ALLOW_USE_UNSECURE_NODE_VERSION: "true"` is strictly prohibited. Workarounds mask technical debt and create brittle pipelines before hard runner cutoffs.
- **Mandatory Upgrades**: When runner runtimes evolve, all workflow actions MUST be promptly updated to their official major versions compiled against the active LTS runtime (Node 24+).

### 12.2 Action Pinning Standards
1. **Full Commit SHA, Release Tag in the Comment**: Every third-party `uses:` in every workflow and composite action names a 40-hex commit followed by the release it was resolved from (`uses: actions/checkout@<sha> # v7.0.1`), which Dependabot keeps current. `scripts/check_release_workflow.py` fails any other form (`docs-lint` job, so every pull request). The catalog below names each action by its major version. `dtolnay/rust-toolchain` takes its channel from the ref, which a commit pin does not carry, so each step also passes `toolchain:` explicitly (the lint requires it).
2. **Strictly Prohibit `@latest`**: GitHub Actions does not support `@latest` syntax; referencing `@latest` will fail workflow execution.
3. **Canonical Action Catalog & Baseline**:
   - `actions/checkout@v7` (repository checkout with modern ESM & secure git configs)
   - `actions/github-script@v8` (Node 24 runtime with dual CommonJS / ESM compatibility)
   - `actions/setup-node@v7` (Node.js SDK installation)
   - `actions/setup-python@v7` (Python environment setup)
   - `actions/setup-dotnet@v6` (.NET SDK setup)
   - `actions/setup-java@v6` (JDK / Panama setup)
   - `actions/setup-go@v7` (Go toolchain for the cgo binding lane)
   - `actions/cache@v6` (generic cache — nightly fuzz corpus restore)
   - `actions/upload-artifact@v7` / `actions/download-artifact@v8` (v4+ artifact storage)
   - `actions/upload-pages-artifact@v5` / `actions/deploy-pages@v5` (GitHub Pages CD)
   - `dorny/paths-filter@v4` (monorepo subsystem change detection)
   - `peter-evans/find-comment@v4` / `peter-evans/create-or-update-comment@v5` (PR bot comment updates)
   - `Swatinem/rust-cache@v2` (smart cargo build artifact caching)

### 12.3 Automated Action Version Auditing
To audit whether upstream actions have newer releases or runtime migrations available:
```bash
for action in "actions/checkout" "actions/setup-node" "actions/setup-python" "actions/setup-dotnet" "actions/setup-java" "actions/setup-go" "actions/cache" "actions/upload-artifact" "actions/download-artifact" "dorny/paths-filter"; do
  echo "$action: $(gh api /repos/$action/releases/latest --jq .tag_name 2>/dev/null || echo 'manual check needed')"
done
```

### 12.4 Hashed Python requirements
Every `pip install` of a tool in a workflow reads a requirements file under `.github/requirements/` and passes `--require-hashes`, so a job installs the exact files recorded in the repository and a substituted release fails the install. `scripts/check_release_workflow.py` fails any `pip install` in a workflow or composite action that lacks the flag (`docs-lint` job). The one exception is `pip install .` of the repository itself: `--require-hashes` rejects a local path, and its build requirements come from `pyproject.toml`.

| File | Used by | Compiled on |
|---|---|---|
| `docs-lint.txt` | `docs-lint` (ruff, PyYAML) | Python 3.12 |
| `python-bindings.txt` | `python.yml` (the Python 3.10 and 3.12 rows), `ci.yml` `test-python`, `nightly.yml`, `bench_baremetal.yml` (maturin, pytest 9) | Python 3.10 |
| `wasm-fuel.txt` | `ci.yml` `wasm-fuel` (wasmtime; `scripts/wasm_fuel.py --self-test` compares its pin with the committed baseline) | Python 3.12 |

Each `.txt` is generated from the `.in` beside it, which carries the top-level pins. `python-bindings.txt` serves Python 3.10 and newer, the oldest Python `python.yml` tests and the floor of the `expanse-trie` wheels (`requires-python = ">=3.10"`), and is compiled on 3.10. It carries the pytest that fixes GHSA-6w46-j5rx-g56g (CVE-2025-71176, a predictable `/tmp/pytest-of-{user}` directory on UNIX; fixed in 9.0.3, which needs Python 3.10+). `python.yml`, `ci.yml` and `nightly.yml` set up Python 3.10 or newer; `bench_baremetal.yml` installs it on the benchmark host, where the workflow does not set the interpreter (it installs `maturin` there and runs no pytest), so that host's `python3` must be 3.10 or newer.

`pip-compile` resolves the environment markers of the machine it runs on and drops a requirement whose marker is false there. Dependabot recompiles on its own, newer Python, so any recompile of a `.in` that relies on markers loses the requirements that hold only on older Pythons or on another OS, and the install on that Python or OS then fails under `--require-hashes` (a dependency without a hash). A dependency that holds only on some Python or OS is therefore listed in `python-bindings.in` unconditionally, with an exact pin: `colorama` (pytest, Windows), `exceptiongroup` (pytest, Python below 3.11), `tomli` (pytest and maturin, Python below 3.11) and `typing-extensions` (exceptiongroup, Python below 3.13). A compile on any Python then resolves the same package set. `scripts/check_release_workflow.py` (`docs-lint` job) compares the resolved set of the `.txt` with a declared one and names each package that is missing or unexpected, requires the four above in the `.in`, requires each `.in` pin to match the `.txt`, keeps the `pytest` and `typing-extensions` pins below the first release that needs a Python newer than 3.10, requires `pytest` to be 9.0.3 or newer, and requires a Python 3.10 or newer `setup-python` in every job that installs the file (except the declared `bench_baremetal.yml` site, whose interpreter is the host's). Adding a dependency to the resolved set is a deliberate edit of that declared set.

To refresh after changing a pin or taking an update:
```bash
python3.12 -m venv /tmp/pt312 && /tmp/pt312/bin/pip install pip-tools
python3.10 -m venv /tmp/pt310 && /tmp/pt310/bin/pip install pip-tools
/tmp/pt312/bin/pip-compile --generate-hashes --allow-unsafe --strip-extras --output-file=.github/requirements/docs-lint.txt .github/requirements/docs-lint.in
/tmp/pt312/bin/pip-compile --generate-hashes --allow-unsafe --strip-extras --output-file=.github/requirements/wasm-fuel.txt .github/requirements/wasm-fuel.in
/tmp/pt310/bin/pip-compile --generate-hashes --allow-unsafe --strip-extras --output-file=.github/requirements/python-bindings.txt .github/requirements/python-bindings.in
```
Run the commands from the repository root so the paths in the generated headers stay relative. A `--hash` records every file of the pinned version, so wheels for each OS and Python are covered; the dependency set is what differs by platform, which the unconditional listing above resolves. Moving the `wasmtime` pin moves `results/baseline_wasm_fuel.json` with it. Dependabot (`pip` ecosystem) opens grouped updates against the `.in` files. In `.github/dependabot.yml` the `/.github/requirements` entry holds back only `wasmtime`, which moves only with a re-baseline, and a future pytest release that drops Python 3.10 gets an entry in the floor-check table of the script (`PYTHON_FLOOR_CEILINGS`), which then fails a pin at or above it. `python.yml` does not run on pull requests, so a requirements change is exercised on its matrix only by dispatching that workflow on the branch with `publish=false`.

---

### 12.5 Linux runner image pin
Every GitHub-hosted x86_64 Linux job names `ubuntu-26.04`, never `ubuntu-latest`, and every ARM64 one `ubuntu-24.04-arm`. A label that moves under the workflow changes the toolchain every job builds with, without a commit to point at. When `ubuntu-latest` began resolving to `ubuntu-26.04`, three jobs that passed on 24.04 failed there *(measured: `main` CI run 41063676553 and PR 1620's CI, 2026-10-30, against `main` run 40884027233 on 24.04, 2026-10-29)*; the labels moved once each was fixed or set aside ([#1622](https://github.com/orieg/expanse/issues/1622)). Self-hosted runners (`bench_baremetal.yml`, `bench_avx512.yml`) carry their own labels and are outside this pin; the GitHub-hosted job that resolves their requests follows it. What the image change required:

- **`lint` and `test-php` (bindgen).** The `ext-php-rs` build script runs bindgen, which takes its builtin include directory from the `clang` on `PATH` but loads the newest libclang it finds. The 26.04 image has clang 21 as `clang` beside libclang 20, 21 and 22, and libclang 22 rejects clang 21's `xmmintrin.h`. Both jobs set `LIBCLANG_PATH` to the `lib/` directory of the `clang` on `PATH` (`/usr/lib/llvm-21/lib` on 26.04), and fail if it holds no libclang. `test-php` does so on Linux only *(measured: `ci.yml` run 41226226652, a dispatch with temporary 26.04 legs, 2026-10-31)*.
- **The `rust-cache` key carries the image.** The 26.04 image's Python is 3.14, with `libpython3.14.so`. A `-lpython3.12` link of `expanse-py` on 26.04 came from a target built on 24.04: the action keys on the runner OS rather than the image, and pyo3's build script does not rerun when the image's Python changes *(measured: run 41226226652, `expanse-py`'s `test_bindings` passing 9 tests on 26.04 once the key carried the image)*. Every `Swatinem/rust-cache` step adds `ImageOS` (`ubuntu24`, `ubuntu26`, and the macOS and Windows equivalents) to the key through the action's `env-vars` input, so a target is restored only on the image that built it, and the next image change cannot restore a target whose build scripts probed the previous one.
- **Release libraries keep their glibc floor.** A glibc target links the build image's glibc, which is 2.43 on 26.04 and 2.39 on 24.04. `release.yml` runs [`scripts/check_glibc_ceiling.sh`](../scripts/check_glibc_ceiling.sh) on every Linux glibc library it ships — the `libexpanse` baseline and `glibc-hwcaps` variants of each `*-linux-gnu` target and the `linux-x64-gnu` npm addon — and fails the job if one needs a `GLIBC_` version above 2.39, so moving the build image cannot raise the oldest glibc the release loads on past the image it was built on before. The ceiling bounds the floor from above; the exact floor of earlier releases was not measured. Python wheels are built in manylinux containers and are not affected by the runner image.
- **`php-judy-compat` runs on `ubuntu-26.04`.** 26.04's GCC 15 makes an incompatible pointer assignment an error, and `php-judy` declares the value pointer it passes to `JLG`, `JLI` and the other value-returning macros as `Pvoid_t *` where the man pages declare `Word_t *`. A black-box compile against Ubuntu's `libjudy-dev` header under GCC 15 accepts both forms; `include/Judy.h` used to reject `Pvoid_t *` because its macros cast the result to `PWord_t` *(measured: `ubuntu:26.04` container, gcc 15.2.0, 2026-10-31)*. In C the macros now cast through `Pvoid_t`, as recorded in `docs/COMPAT.md` D11, and the `differential-oracle` job builds and runs `value_pointer_smoke.c` against both headers and libraries to keep them in step.

## Appendix A — Org-Wide CI/CD Standards & New-Project Checklist

These conventions apply across Expanse and its sister repositories (`php-judy`, `judy-cache`, `judy-polyfill`, `yaml-workflows`, `gws-connectors`). They exist so a new repo inherits the same zero-regression discipline.

**Concurrency hygiene.** A pull request's new run supersedes its older ones; `main` pushes must not cancel each other. Where the workflow carries an `if: always()` rollup gate, do **not** supersede through a per-PR concurrency group with `cancel-in-progress`. The rollup must stay `always()`, because a job skipped by its condition reports "Success" to branch protection ([Troubleshooting required status checks](https://docs.github.com/en/pull-requests/collaborating-with-pull-requests/collaborating-on-repositories-with-code-quality-features/troubleshooting-required-status-checks)). An `always()` job still needs a runner after its run is cancelled, and the cancelled run holds the group until that job has had one, so the new run waits behind it for as long as the runner pool is full. Give each pull-request run its own group instead, and supersede explicitly with a force-cancel, which starts no `always()` job and leaves the old run's checks `cancelled`, a failure to branch protection:
```yaml
concurrency:
  group: ${{ github.workflow }}-${{ github.event_name == 'pull_request' && github.run_id || format('{0}-{1}', github.event_name, github.sha) }}
  cancel-in-progress: false
```
with a first step in the first job running `scripts/ci_supersede.py` under `permissions: actions: write`, the branch name passed through `env:` rather than interpolated into the script. A fork's read-only token cannot cancel; the script warns by name, and the old run finishes on its own.
Runs on `main` use a unique key (`github.run_id`, or the event name plus `github.sha`) with `cancel-in-progress: false`, so no run on `main` cancels another. Runner capacity is shared across every repository on the account, so a repository runs its full matrix on a push only when the pushed tree was not already verified in full, and daily on a schedule, and holds its slow lanes behind a fast lane (lint + policy checks) that also runs alone on drafts — `expanse`'s shape is described in §3.

**New-project setup checklist:**
- [ ] Define `concurrency` with `cancel-in-progress: ${{ github.event_name == 'pull_request' }}`.
- [ ] Gate the slow jobs behind a fast lane, and keep macOS/Windows legs off version axes (§3, *The fast lane and the runner budget*).
- [ ] Create a `detect-changes` job with `dorny/paths-filter@v4`.
- [ ] Gate downstream jobs on `needs: [detect-changes]` + `if: needs.detect-changes.outputs.<subsystem> == 'true'`.
- [ ] Create a `ci-gate` rollup evaluating `${{ toJson(needs) }}`, with a completeness self-check.
- [ ] Set up deterministic regression gating (Callgrind instructions or interleaved dual-arm ratios).
- [ ] Set an explicit `timeout-minutes` on every job.
- [ ] Pin actions to modern Node 24+ major releases (never use `ACTIONS_ALLOW_USE_UNSECURE_NODE_VERSION`).
- [ ] Configure branch protection to require **only** the `ci-gate` context.
- [ ] Add automated nightly issue triage / self-healing to `nightly.yml`.

**Architecture choice — native Actions vs `yaml-workflows`:** use native GitHub Actions for core PR CI (`ci.yml`) for zero setup overhead and direct diagnostic streaming; prefer the `orieg/yaml-workflow` action for DAG-based multi-artifact release packaging (`release.yml`), cross-repo nightly sweeps (`nightly.yml`), and multi-step docs portals (`pages.yml`).

## Bare-Metal Benchmark Runner

To ensure consistent performance measurements unaffected by shared cloud runner noise, Expanse supports automated bare-metal benchmarking on a dedicated bare-metal **reference host**.

### 1. Automated Execution via Self-Hosted GitHub Actions Runner
For dedicated benchmark rigs residing on private LANs (without inbound WAN access), a self-hosted GitHub Actions runner daemon (`runs-on: [self-hosted, linux]`) connects to GitHub via outbound-only HTTPS polling.

#### Threat model

The runner is self-hosted and the repository is public. Whatever reaches the
runner executes as the runner's OS account, on a machine inside a private LAN,
and keeps whatever that account can write after the job ends.

**What reaches the host.** The comment guards in `bench_baremetal.yml` and
`bench_avx512.yml` (a `resolve` job on a hosted runner, a `write`/`admin`
permission check, fork pull requests refused, the head SHA read after the check)
keep *non-collaborators* off the host. They do not bound what a collaborator can
run, and nothing can bound what a dependency runs:

| Path | What executes on the host |
|---|---|
| `/bench`, `/benchmark <suite>`, `/bench avx512` on a same-repository pull request | the PR head and its merge base, built and run |
| `workflow_dispatch` | the workflow file **as it exists on the dispatched ref**: a collaborator can edit the bench job on their own branch and dispatch it, which removes every guard the file contains |
| a pushed workflow | any branch can add a workflow whose `runs-on` selects these labels; pushing needs `write` and nothing else |
| the dependency graph | every `build.rs` and proc-macro at the versions `Cargo.lock` pins, from crates.io, plus `maturin` and its PyPI graph for the Python suites |

The trust boundary is therefore **`write` access to the repository, plus every
publisher in the dependency graph**. The account the runner uses decides what
that code can reach.

**What the account must not hold.** A personal login account fails on every row:

| Asset | Exposure under a personal login account | Required arrangement |
|---|---|---|
| sudo | a password prompt stands between a job and root, until a `sudo` shim on the account's `PATH` captures the password the next time it is typed | no sudo, except one path-exact `NOPASSWD` rule for a root-owned helper with a fixed argument vocabulary |
| ssh keys, `gh`/git tokens, the crates.io token, the commit-signing key | readable by any job | the account holds none; `ProtectHome=yes` hides `/home` from the runner's processes |
| `$HOME/.cargo/bin`, `$HOME/.local/bin` first on `PATH` | a job writes a shim there and every later job — and every interactive session — runs it | no directory on the runner's `PATH` is writable by the runner's account |
| global gitconfig | a job writes `core.hooksPath`, `core.fsmonitor` or `url.*.insteadOf`, and `actions/checkout` copies it into the next job before that job's code is even fetched | `$HOME` is root-owned; the account has no writable dotfiles |
| the runner installation | a job rewrites `run.sh`, `bin/` or `.env` and owns every later job | root-owned installation, self-update disabled, only `_work` and `_diag` writable |
| the governor, `perf` | a broad `setcap` on `perf` (`cap_sys_ptrace`) lets a job attach to any process on the host, including an interactive session's agents | `kernel.perf_event_paranoid=1`, no file capabilities on `perf` |
| the private LAN | job code reaches every host the benchmark machine can reach: other workstations, the router's admin page, file shares | the runner's unit denies every private, link-local and ULA destination; the internet and loopback stay reachable |

**Residual risk the arrangement does not remove.** State these rather than let the
arrangement read as a sandbox:

- **The runner's registration credential** (`.credentials`,
  `.credentials_rsaparams`) must be readable by the account that runs the
  listener, so a job can copy it and poll for later jobs as this runner. Only an
  ephemeral (`--ephemeral`, one job per registration) runner removes this, and
  that needs a credential able to mint registration tokens held by root on the
  host.
- **The job's own `GITHUB_TOKEN`** (`contents: read`, `issues: write`,
  `pull-requests: write`) is usable by every build script for the job's
  duration. That grants nothing a triggering collaborator lacks, but a
  dependency is not a collaborator.
- **Persistence inside the account's own writable state** — `CARGO_HOME`, caches,
  the workspace, `/dev/shm`, a daemonised process — survives between jobs unless
  something removes it. The job-started hook below exists for this.
- **The benchmark itself.** Job code can fabricate its own results. Published
  figures resolve to a run, and the run to a commit a reviewer can read (§8.7);
  the host arrangement does not change that.

#### Service account and filesystem layout

The runner runs as a dedicated system account, `expanse-bench`, with no
password, no login shell, no ssh keys, and membership in no privileged group
(`sudo`, `wheel`, `docker`, `adm`, `lxd`, `libvirt`, `disk`,
`systemd-journal`). Its only supplementary group is `expanse-benchlock`, which
the human accounts that benchmark on the host also join.

| Path | Owner:group, mode | Writable by `expanse-bench` | Holds |
|---|---|---|---|
| `/opt/actions-runner` | `root:root 0755` | no | the runner, `.env`, `.runner` |
| `/opt/actions-runner/{.credentials,.credentials_rsaparams}` | `root:expanse-bench 0640` | no | registration (readable: see residual risk) |
| `/opt/actions-runner/{_work,_diag}` | `expanse-bench 0750` | yes | checkouts, runner logs |
| `/opt/expanse-toolchain/{rustup,cargo/bin,bin,lib}` | `root:root 0755` | no | rustup toolchains, `iai-callgrind-runner`, a locally built valgrind or libjudy if the host uses one |
| `/var/lib/expanse-bench` (`$HOME`) | `root:root 0755` | no | nothing but the two directories below |
| `/var/lib/expanse-bench/{cargo,cache}` | `expanse-bench 0700` | yes | `CARGO_HOME`, `XDG_CACHE_HOME`; emptied before every job |
| `/run/expanse-bench/expanse-bench.flock{,.owner}` | `root:expanse-benchlock 0660`, in a `root 0755` directory | contents only | the host-wide benchmark lock and its owner record |
| `/usr/local/sbin/expanse-governor` | `root:root 0755` | no | the scaling-governor helper (#1213) |
| `/usr/local/libexec/expanse-bench/job-started.sh` | `root:root 0755` | no | the job-started hook |

The home directory is not under `/home`, so the one home path a job log still
prints — `actions/checkout` copying a global gitconfig, when one exists — names a
role account, not a person. With a root-owned `$HOME` the file never exists.

**Toolchain parity.** The toolchain is part of the instrument: Callgrind counts
are exact for a given compiler, valgrind and binary, and a stock-libjudy
comparison is a comparison against one particular `.so`. The install is
therefore pinned — never "latest" — and the stock library and valgrind are the
ones the hosted Callgrind jobs use:

| Component | Installed as | Must match |
|---|---|---|
| Rust | `RUSTUP_HOME=/opt/expanse-toolchain/rustup`, installed by root with `--no-modify-path`, each toolchain by explicit version or dated nightly, with the components the suites use (the `wasm` suite's `rust-src`) | `rustc -Vv` of every toolchain the previous account had |
| `iai-callgrind-runner` | `cargo install --locked --version <v> --root /opt/expanse-toolchain` | the `iai-callgrind` version in `Cargo.lock` |
| valgrind | a root-owned build under `/opt/expanse-toolchain`, from the release and checksum `.github/actions/valgrind` pins for the hosted Callgrind jobs | `valgrind --version`, at or above the 3.24.0 floor `bench_baremetal.yml` enforces |
| stock libjudy | the `.so` of Ubuntu 24.04's `libjudydebian1` 1.0.5-5.1build1, the package `instruction-counts` installs, extracted from the archive's `.deb` at pinned hashes | `sha256sum` of the `.so` that `dlopen("libJudy.so.1")` resolved; `scripts/stock_libjudy.py` checks it before every `vs_stock`, `vs_libjudy`, `all` and `extended` run and refuses any other |
| `perf` | the kernel's tools package, no file capabilities | `perf version` |
| Python | system `python3` and its `venv` module; packages go into the per-run venv the workflow builds | `python3 -V` |

A lockfile bump of `iai-callgrind`, or a new pinned toolchain, is a root action
on the host from then on: the account cannot install anything onto its own
`PATH`, and a suite that needs a missing toolchain fails when rustup cannot write
`RUSTUP_HOME` — loudly, rather than downloading a different compiler mid-run.

**Hardware counters.** Keep `kernel.perf_event_paranoid=1`, persisted in
`/etc/sysctl.d/`. That is the value every committed counter artifact records
(`provenance.perf_event_paranoid`), and it permits what the counter drivers do —
count and sample (`perf stat --per-thread -p`, `perf c2c record`) processes the
account itself started, kernel and user mode — without any capability. It does
not permit system-wide monitoring, which no suite uses. The sysctl is host-wide,
so the service account and a human session see the same gate and the counter
series has no break at the migration. Do **not** apply
`setcap cap_perfmon,cap_sys_ptrace,cap_syslog=ep` to `perf` on this host: a file
capability applies to every user who runs the binary, `cap_perfmon` extends
monitoring to every process on the machine, and `cap_sys_ptrace` lets any job
attach to any of them.

**Scaling governor.** The only privileged operation a run performs is setting
and restoring the scaling governor (#1213). It goes through the root-owned
helper `/usr/local/sbin/expanse-governor`, which `scripts/bench_governor.py`
calls with `sudo -n`, so a missing rule fails the step instead of waiting on a
password prompt. The helper takes a CPU list that changes with the dispatch's
pin, so the sudoers rule cannot enumerate argument forms. It names the path
alone, and the helper is the argument boundary: a fixed operation and value
vocabulary, a strict CPU-list grammar, and nothing read from the environment or
`PATH`. That boundary holds only for the reviewed helper, so `provision.sh`
grants the rule only while the installed helper is byte-identical to
`scripts/host/expanse-governor`, and `check` fails when it is not:

```
# /etc/sudoers.d/expanse-bench — mode 0440, checked with visudo
expanse-bench ALL=(root) NOPASSWD: /usr/local/sbin/expanse-governor
```

`sudo -l -U expanse-bench` must list that line and nothing else. The AVX-512
lane does not set the governor, and a host without the helper gets no rule.

**The benchmark lock.** The host lock is `flock(2)` on
`scripts/bench_lock.py`, and it excludes only runs that open the same
file. Two defaults stop doing that under a second account. `PrivateTmp=yes`
gives the runner its own `/tmp`, so it never sees a human session's
`/tmp/expanse-bench.flock`. Without `PrivateTmp`, the first account to create
the file owns it, with mode `0644` after a `022` umask, and every other
account's read-write open of it fails. The lock file is therefore created once
by root, in a directory nobody else can write:

```
# /etc/tmpfiles.d/expanse-bench.conf
d /run/expanse-bench                     0755 root root              -
f /run/expanse-bench/expanse-bench.flock 0660 root expanse-benchlock -
f /run/expanse-bench/expanse-bench.flock.owner 0660 root expanse-benchlock -
```

Every member of `expanse-benchlock` can open both files read-write, so the
helper's `O_CREAT` finds them already there and its `O_TRUNC` on the owner
record succeeds. `bench_lock.py` uses this path by default whenever it exists.
It accepts the file although another account owns it, because the owner is
root, the file is not world-writable and the caller is in its group. It still
refuses a file another non-root user created. No account can delete or replace either file: that would put
a later locker on a new inode and let two runs hold "the" lock at once. Nothing
needs to remove a stale lock, because the kernel releases a `flock` when its
holder dies. The runner's `.env` and `/etc/profile.d/expanse-bench-lock.sh` both
set `EXPANSE_BENCH_FLOCK=/run/expanse-bench/expanse-bench.flock`, and
`/etc/environment` carries it into non-interactive ssh sessions. A checkout
whose `bench_lock.py` predates the shared default still takes `/tmp` unless
that variable is set.

#### Setting Up the Runner on the Benchmark Machine

`scripts/bench_host/provision.sh` carries out this section as root on the host:
`prepare` builds everything short of the runner itself and leaves the running
runner alone; `cutover` moves the registration to the service account; `check`
verifies the result, read-only. `scripts/bench_host/migrate.sh <ssh-host>
<reference|avx512> <runner-name>` runs all three from a workstation. It works
from a root-owned checkout at `/opt/expanse-provision` and passes runner tokens
minted by `gh` over ssh's standard input. The versions it installs are pinned in
`scripts/bench_host/toolchain.env`. The steps below are what it runs, for a
host set up by hand.

**Install under a neutral path, owned by root.** Every path a build tool echoes
reaches the public job log, and AGENTS.md §7 forbids OS usernames and
home-directory paths there. The installation is root-owned so a job cannot
modify the runner that will run the next job; self-update is disabled for the
same reason, and a runner update is a root action.

```bash
# Pin an explicit runner version and verify it against the release manifest
# (`gh api repos/actions/runner/releases/tags/v<version> --jq .body`).
V=2.337.0
sudo mkdir -p /opt/actions-runner && cd /opt/actions-runner
sudo curl -sSfL -o "actions-runner-linux-x64-${V}.tar.gz" \
  "https://github.com/actions/runner/releases/download/v${V}/actions-runner-linux-x64-${V}.tar.gz"
sha256sum "actions-runner-linux-x64-${V}.tar.gz"   # compare against the release body
sudo tar xzf "./actions-runner-linux-x64-${V}.tar.gz"

# Configure as the service account, which must own the files config.sh writes;
# ownership is narrowed afterwards. `--name` is published in the API and the job
# log: use a role name, never the machine's hostname.
sudo chown -R expanse-bench: /opt/actions-runner
sudo -u expanse-bench ./config.sh --url https://github.com/orieg/expanse \
  --token <RUNNER_REGISTRATION_TOKEN> \
  --name bench-ref-01 --labels baremetal,reference-host \
  --work _work --unattended --disableupdate

sudo chown -R root:root /opt/actions-runner
sudo install -d -o expanse-bench -m 0750 /opt/actions-runner/_work /opt/actions-runner/_diag
sudo chgrp expanse-bench .credentials .credentials_rsaparams
sudo chmod 0640 .credentials .credentials_rsaparams
```

The runner names any file it cannot read or write when it starts; widen that
file, never the tree. One write is given up on purpose: when the service pushes
a refreshed configuration, the runner saves it as `.runner_migrated` /
`.credentials_migrated` in its root. A root-owned root refuses that write. The
runner logs `Failed to update runner … config` in `_diag` and keeps running
on `.runner` and `.credentials`. If a refresh is ever required, re-register with
`provision.sh cutover`, which also deletes a stale `*_migrated` pair, since the
runner prefers it over `.runner`.

A runner that has fallen behind the service's minimum version stops receiving
jobs; with self-update off, updating is: stop the unit, unpack the new release
as root, re-point `bin` and `externals` (below), start the unit.

**Labels decide which host a suite lands on, and that is load-bearing.** The
reference host keeps the default `self-hosted,Linux,X64` because
`bench_baremetal.yml` selects `runs-on: [self-hosted, linux]`. A *second*
self-hosted host must therefore be registered with `--no-default-labels` plus its
own role labels, or bench jobs will land on whichever host is free and publish
figures from two different CPUs under one provenance tag. That is how the
AVX-512 lane is registered (`--no-default-labels --labels avx512,zen5`,
`bench_avx512.yml`), and why its selector cannot collide with this one. The
AVX-512 host takes the same account and layout. Verify after any change:

```bash
gh api repos/orieg/expanse/actions/runners \
  --jq '.runners[] | "\(.name)\t\([.labels[].name]|join(","))"'
```

#### Supervision

A system unit with `User=`, so the account needs neither a login session nor
lingering:

```ini
# /etc/systemd/system/gh-runner.service
[Unit]
Description=GitHub Actions runner (benchmarks)
Wants=network-online.target
After=network-online.target

[Service]
Type=simple
User=expanse-bench
Group=expanse-bench
SupplementaryGroups=expanse-benchlock
WorkingDirectory=/opt/actions-runner
ExecStart=/opt/actions-runner/run.sh
Restart=always
RestartSec=10
# A bench suite must finish rather than be cut mid-measurement.
TimeoutStopSec=30min
# run.sh forwards the stop signal to the listener only with this set; mixed
# kills whatever remains. KillMode=process left a listener running across a
# restart, holding the session with its old environment.
Environment=RUNNER_MANUALLY_TRAP_SIG=1
KillMode=mixed
# The jobs' PATH: run.sh does not apply .path (only the runner's runsvc.sh does).
Environment=PATH=/opt/expanse-toolchain/cargo/bin:/opt/expanse-toolchain/bin:/usr/local/bin:/usr/bin:/bin
ProtectHome=yes
PrivateTmp=yes
ProtectSystem=full
# No private-network destinations. Applies to every process in the unit's
# cgroup, including what a job daemonises. Loopback stays open, so a local
# stub resolver (systemd-resolved on 127.0.0.53) still answers DNS.
IPAddressDeny=10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 100.64.0.0/10 169.254.0.0/16 fc00::/7 fe80::/10
# NoNewPrivileges= must stay unset: it disables sudo, and with it the
# governor helper.

[Install]
WantedBy=multi-user.target
```

The jobs' `PATH` comes from the unit's `Environment=PATH=`: the runner applies
`/opt/actions-runner/.path` only when started through its own `runsvc.sh`, and
the unit runs `run.sh`. `.path` is kept with the same value for that case.
Everything else comes from the root-owned `/opt/actions-runner/.env`, which the
runner applies whichever way it starts:

```
# .path
/opt/expanse-toolchain/cargo/bin:/opt/expanse-toolchain/bin:/usr/local/bin:/usr/bin:/bin
```

```
# .env
EXPANSE_TOOLCHAIN=/opt/expanse-toolchain
RUSTUP_HOME=/opt/expanse-toolchain/rustup
CARGO_HOME=/var/lib/expanse-bench/cargo
XDG_CACHE_HOME=/var/lib/expanse-bench/cache
LD_LIBRARY_PATH=/opt/expanse-toolchain/lib
LIBRARY_PATH=/opt/expanse-toolchain/lib
C_INCLUDE_PATH=/opt/expanse-toolchain/include
EXPANSE_BENCH_FLOCK=/run/expanse-bench/expanse-bench.flock
ACTIONS_RUNNER_HOOK_JOB_STARTED=/usr/local/libexec/expanse-bench/job-started.sh
```

`EXPANSE_TOOLCHAIN` is what the workflows test for. When it is set they add
nothing to the environment, and `scripts/bench_host/runner_check.sh` turns any
isolation finding into a refusal. When it is absent the runner is not running
under the service account, and the run is refused before anything is built.

`IPAddressDeny=` is enforced by systemd with a cgroup BPF filter, so it needs
the unified cgroup hierarchy; check that a job can reach `github.com` and
cannot reach a LAN address before relying on it. If the host resolves DNS
through a resolver on the LAN rather than a local stub, add that one address
with `IPAddressAllow=<resolver>/32`, which takes precedence over the deny list.

The runner rejects a hook path that does not end in `.sh`, `.ps1` or `.js`,
and fails every job at "Set up runner" when it does.

`CARGO_HOME` is writable and deliberately **not** on `PATH`: `cargo install`
lands there and runs nothing later.

**The job-started hook** (`scripts/bench_host/job-started.sh`) runs as the account before every job and removes what a
previous job could have left in the account's own writable state:

1. every process of the account outside the runner's own `Runner.Listener` /
   `Runner.Worker` tree (a daemonised process stays in the unit's cgroup, which
   is where to look for it);
2. the contents of `CARGO_HOME` and `XDG_CACHE_HOME` — extracted crate sources
   under `registry/src` are executed by the next build and are not re-verified
   against `Cargo.lock`, so they cannot be kept;
3. files the account owns in `/dev/shm`, `/tmp` and `/var/tmp` (the last two
   are private to the unit).

The hook is root-owned because a hook the account could edit would be one more
place to persist.

**Human sessions** that benchmark on the host join `expanse-benchlock` and nothing
else of the account's; their home directories are `0700` or `0750`, which
`ProtectHome=yes` duplicates for the runner's processes. The account is listed in
neither `/etc/cron.allow` nor `/etc/at.allow`.

#### Frequency-policy helper (required on the reference host)

The workflow holds the pinned CPUs at the `performance` governor for each run
and puts back each CPU's own policy afterwards (#1213, `scripts/bench_governor.py`).
Only root can write cpufreq policy, so the host's administrator installs one
helper and one sudoers line. Without them every run refuses with
`governor_unavailable`.

```bash
sudo install -o root -g root -m 0755 scripts/host/expanse-governor /usr/local/sbin/expanse-governor
echo "$USER ALL=(root) NOPASSWD: /usr/local/sbin/expanse-governor" \
  | sudo tee /etc/sudoers.d/expanse-governor >/dev/null
sudo chmod 0440 /etc/sudoers.d/expanse-governor
sudo visudo -cf /etc/sudoers.d/expanse-governor
sudo -n /usr/local/sbin/expanse-governor set powersave 0 && echo "helper works"
```

Run the install from a reviewed checkout of `main`. The installed copy is what
runs; a change to `scripts/host/expanse-governor` reaches the host only when
someone re-installs it, which is the point. The sudoers line names that one path
and nothing else. The helper accepts two verbs:

- `set {performance|powersave} CPULIST`
- `epp {default|performance|balance_performance|balance_power|power} CPULIST`

It checks every CPU against `/sys/devices/system/cpu/present`, writes only
`cpuN/cpufreq/scaling_governor` and `energy_performance_preference`, and reads no
environment. `USER` above is the account the runner runs as.

#### Moving an existing runner

A runner that has ever self-updated stores **absolute** symlinks:

```
bin       -> /home/<user>/actions-runner/bin.2.337.0
externals -> /home/<user>/actions-runner/externals.2.337.0
```

Moving the installation dangles both, and `config.sh` then fails with
`./bin/Runner.Listener: No such file or directory`. Repoint them relatively
after any move, so the next one cannot repeat it:

```bash
cd /opt/actions-runner
ln -sfn bin.<version> bin && ln -sfn externals.<version> externals
```

Move the directory itself rather than its contents — `mv <dir>/*` skips
`.runner`, `.credentials`, `.credentials_rsaparams`, `.env` and `.path`, which
between them are the entire registration. Stop the runner first, and rename it
through `./config.sh remove` followed by a fresh `./config.sh`: `--replace`
matches on `--name`, so re-registering under a new name leaves the old entry
behind. Moving a runner to another account is a re-registration too: delete
`_work` rather than re-owning it, since everything in it was written under the
previous account.

#### What the job log still shows

| Log line | Source | Closed by |
|---|---|---|
| `Machine name: '<hostname>'` | the runner emits the OS hostname at job setup, independent of `--name` | renaming the host (`hostnamectl set-hostname`) |
| `Copying '<home>/.gitconfig' to '/opt/actions-runner/_work/_temp/…'` | `actions/checkout` copying the invoking account's global gitconfig | the service account: its `$HOME` is not under `/home` and holds no gitconfig |

The install path does not address either line. Verify what a given host
actually publishes:

```bash
gh run view <run-id> --log | grep -nE "/home/|Machine name:"
```

### 2. Dual-Pass Baseline Drift Reporting Pipeline
To eliminate `N/A` comparison columns and guarantee accurate, side-by-side regression detection on bare metal, the runner executes a **two-pass evaluation workflow**:

1. **Pass 1 (Base Branch / Merge Base Baseline)**:
   - Identifies the target base commit (via explicit `base_ref` or by calculating `git merge-base origin/main "$REF"`).
   - Checks out the base ref and builds optimized release artifacts (`cargo build --release -p expanse-capi`).
   - Executes instruction and vs-stock benchmark suites under Callgrind, saving baselines:
     - `cargo bench --bench instructions -p expanse-trie -- --save-baseline=baremetal_base`
     - `cargo bench --bench vs_stock -p expanse-capi -- --save-baseline=baremetal_base_vs_stock`
2. **Pass 2 (Head Branch / Candidate Evaluation)**:
   - Returns to the candidate commit (`git checkout "$REF"`).
   - Re-compiles release artifacts and runs candidate benchmarks directly against the saved base baselines:
     - `cargo bench --bench instructions -p expanse-trie -- --baseline=baremetal_base`
     - `cargo bench --bench vs_stock -p expanse-capi -- --baseline=baremetal_base_vs_stock`
   - Executes deterministic allocator accounting (`bytes_per_key` and `bytes_per_key_32`).
   - Runs comparative baseline benchmarks against `hashbrown::HashMap` and `BTreeMap` (`scripts/bench_report.py`).
3. **Drift Aggregation & Sticky PR Reporting**:
   - `scripts/perf_report.py` synthesizes the dual-pass measurements into a structured GitHub Flavored Markdown report.
   - Posts or updates **that suite's** sticky comment on the PR thread — addressed by the stable marker `<!-- expanse-bench:<suite> -->`, so requesting several suites on one PR leaves several comments rather than one that overwrites itself — tagged with an anonymized host hardware description captured from the runner itself (`lscpu` / `nproc` / `uname` — no hostname), plus the system-load snapshot (uptime + top processes) recorded at run start, and a `Run` link so the published numbers keep resolving to a cited run (§8.7).
   - Prints a `Base Ref` line only when the base pass actually produced comparable benchmark output; a comparison that never ran is reported as such, and an empty base parse renders the report's prominent `⚠️ NO BASELINE` section instead of a quiet chip.
   - Fails the run, after writing and posting the report, on an **integrity failure** — output that ran but measured nothing:
     - a Callgrind pass with a zero-count arm (`callgrind_integrity`). A base named by the dispatch's `base_ref` input is held to `--zero-base fatal`, since that comparison was the point of the run; an auto-resolved merge base follows the PR policy above;
     - a generic wall-clock suite whose captured stdout and stderr hold no line matching its manifest `result_pattern` (`no_results:<suite>`). A non-empty check cannot tell results from cargo's own lines once stderr is captured (#1211);
     - an output file refused for upload (`stale_output`, below).
   - These checks, and the upload staging, run from a copy of `scripts/` taken at the **workflow's** commit, not the ref under test: a dispatch measures an older ref as often as a new one, and a check that only newer scripts carry would not run there.
   - Uploads, as `suite-tables-<suite>-<run>`, only the files this run wrote. `scripts/stage_run_outputs.py` keeps a candidate only when git shows it untracked or modified — the checkout is cleaned first — so the committed results at older commits every checkout carries stay out (#1212). It refuses a symlink, a path outside the repository, JSON that does not parse, and JSON whose `provenance.commit` does not name the measured commit, and a refusal fails the job.
   - Emits the formatted report directly to `$GITHUB_STEP_SUMMARY`.
4. **Symmetric-twin arms and third-party baselines**:
   - A suite whose bench source pairs an Expanse arm with a competitor arm over identical inputs declares that pairing in its `arms` block in [`.github/bench-suites.json`](../.github/bench-suites.json). Baseline arms are **declared, never inferred from an arm's name**; `scripts/check_bench_suites.py` asserts the block is a complete partition of the functions the suite's `library_benchmark_group!` declarations name, so an arm added without saying what it is fails `lint` rather than entering the report as if it were our code.
   - For each declared twin, `perf_report.py` publishes the Expanse:competitor ratio per case with its direction in words, computed from that run's parsed artifact (§8.2). The ratio is **reported, not graded** — instructions are not wall-clock, and no gate in this repo is written against it.
   - A baseline arm carries no `vs main` column and is excluded from the regression gate: diffing a dependency against its own previous build measures the dependency, not the change under review.
   - The regression chip states how many arms were actually comparable. A run whose arms are all new says so instead of reporting `0 Regressions`, which would invite the reader to conclude something was validated.

### 3. Triggering via PR Comment
Maintainers and collaborators trigger benchmarks on any pull request by commenting `/bench` or `/benchmark <suite>`.

#### Suite vocabulary

The accepted `/bench` / `/benchmark` tokens and what each runs are the benchmark
suite vocabulary, not a CI concern, and live in
**[`docs/BENCHMARKING.md`](BENCHMARKING.md#benchmark-suite-vocabulary)** — generated
from [`.github/bench-suites.json`](../.github/bench-suites.json), which the workflow's
resolver and the `workflow_dispatch` dropdown also derive from.


#### How a request is resolved

The word after `/bench` / `/benchmark` is taken as a **whole token** and looked up in the table above. Nothing else about the comment is inspected:

- **Exact match, never substring.** `/benchmark search_instructions` runs `search_instructions`. It previously ran `instructions`, because the resolver was an `includes()` ladder and `"search_instructions".includes("instructions")` is true — the report, the marker and the run all said `instructions`, and nothing said the request had not been honoured.
- **No argument means the default**, currently `all`. Only a *bare* command defaults; an argument that is present but unrecognised never does.
- **An unrecognised argument is refused by name.** The workflow posts a comment naming the argument and listing every accepted suite, adds a `confused` reaction, fails the run, and **starts no benchmark** — the shared host is never touched. Falling through to `all` was the second §8.1 violation in #410: a long dual-pass Callgrind sweep with no indication the argument was not understood.
- **The resolved suite is echoed before the run starts.** The `⏳` acknowledgment names the suite that will execute, so a mismatch is visible up front rather than only in the finished, provenance-tagged report.
- **Resolution happens on a GitHub-hosted runner**, in a separate `resolve` job whose output feeds both the bench job and its `concurrency` group. There is exactly one resolver in the workflow; the duplicate ladder that used to live in the `concurrency:` expression is gone.

The self-hosted runner executes the resolved suite natively on bare metal and posts/updates **that suite's own** sticky comment on the PR thread. Before benchmarking it re-runs its bench step under the host-wide benchmark lock (`docs/BENCHMARKING.md` rule 8 — a flock the kernel releases when its holder dies, so a cancelled run cannot leave the host locked; refused with exit 75 when another holder keeps it past the wait bound), then requires the host to be quiet by the busy-host guard's live `/proc` sample, which replaced the `ps` snapshot and names every offender; during the run the guard watches the host from CPUs outside the pin set, and a run it records as disturbed is discarded (`host_contaminated`), and fails fast with a clear error if a Callgrind suite is requested on a host missing `valgrind` or `iai-callgrind-runner`, or whose `valgrind` is older than 3.24.0 (the manifest's `kind` field drives that check, so a newly declared Callgrind suite arms it automatically). Valgrind 3.23 reads no symbols for a PIE whose two RW `PT_LOAD`s the kernel maps as one merged mapping, which happens when the first ends exactly where the second begins; `--toggle-collect` then matches nothing and every arm counts 0 (#1216, valgrind bug 492663, fixed in 3.24.0). Benchmark steps run under `pipefail`, so a crashed `cargo bench … | tee` fails the step instead of silently producing an empty report.

#### Adding a suite

Add an entry to `.github/bench-suites.json`, run `python3 scripts/check_bench_suites.py --write`, and commit the regenerated blocks. A `generic` entry needs nothing else — the workflow runs it straight from its `package` + `target` (a `callgrind` one dual-passes against the base ref and goes through `perf_report.py`; a `wallclock` one is teed into the comment). A `builtin` entry additionally needs a branch in the workflow's suite `case`; without one the run is refused with `unwired_suite` rather than falling through to `all`.

**Every trigger reaches a terminal comment.** Comments are addressed by the marker `<!-- expanse-bench:<suite> -->`, never by the heading text, so each suite owns one comment and suites never clobber one another. The reporting step is `if: always()`: a run that produces no numbers replaces its own `⏳` with the reason — the bench lock holder (`suite`/`pid`/`start`, from the lock's advisory `owner` record, reduced to a closed character set before it reaches the comment), a busy or disturbed host with the processes the guard named, the missing `valgrind` / `iai-callgrind-runner` or a `valgrind` below the 3.24.0 floor, a build or benchmark failure, or cancellation — plus the run link. A pending marker is never the final state, and a run with no numbers keeps whatever that suite last published in a collapsed block rather than erasing it (§8.1 forbids a degradation that renders as still-working; §8.7 wants a published figure to keep resolving to a cited run). A `concurrency:` group keyed on PR + suite means re-triggering the same suite supersedes its own in-flight run instead of queueing behind the single runner, while a *different* suite proceeds and is arbitrated by the host lock; the superseded run stands down rather than overwriting the newer run's comment. `timeout-minutes: 180` bounds a wedged run: comfortably above the longest observed run (~15 min for `all`) with headroom for `extended`'s population and microarchitecture sweeps, and half of GitHub's 6-hour default.

**Who can run code on the self-hosted runner.** The bare-metal runner executes code from the ref it measures, and it is not a sandbox. Code reaches it through:
- a `/bench` comment, which only a user with write or admin permission can trigger (forks are refused);
- a `workflow_dispatch`, which runs the dispatched branch's own copy of this workflow, so a collaborator with write access controls the whole job;
- every `build.rs` and procedural macro in the dependency graph.

That code runs as the runner's user, with that user's files, credentials and processes, and it persists on the host between runs. The integrity checks above therefore run from the workflow's commit rather than the ref, and staging refuses symlinks. Neither changes what the ref's code itself can do on the host. That boundary is the runner's user account: a dedicated unprivileged account with no personal credentials and no general `sudo` is the control that bounds it.

**Concurrency suite specifics.** Unlike the Callgrind suites, the `concurrency` suite is wall-clock and single-pass (report-only, no dual-pass baseline arm — thread-scheduling noise makes a tight per-PR threshold dishonest). `benches/concurrency.rs` accepts two env knobs, parsed in its `main()`:

- `EXPANSE_BENCH_THREADS` — comma-separated thread counts (default: `1,2,4,8,16`, clamped to available parallelism).
- `EXPANSE_BENCH_WORKLOADS` — comma-separated read percentages defining the read/write mixes (default: `100,95,50`, i.e. 100%/0%, 95%/5%, 50%/50%).

With the variables unset, local behavior is the unchanged full sweep. CI runs a reduced sweep to bound runtime: `/benchmark concurrency` uses `EXPANSE_BENCH_THREADS=1,4,16` + `EXPANSE_BENCH_WORKLOADS=100,50`; the nightly `bench-report` job uses `1,4` + `95,50` (the hosted runner has ~4 vCPUs).

**Nightly scaling-ratio gate (warn-only).** The nightly job tees the reduced-sweep tables into the `bench-report` artifact and runs `scripts/bench_concurrency_check.py`, which parses the tables into per-(engine, workload, threads) ops/s and gates on **scaling ratios** (total ops/s at max threads ÷ 1 thread, per engine/workload) against the previous nightly's `concurrency-baseline` artifact — the same artifact round-trip as the bindings baseline. Ratios are robust to host-load drift and catch exactly the collapse class the deterministic instruction gates cannot (a change that serializes readers or drops the optimistic path into the mutex fallback), with a generous default threshold of a 30% relative ratio drop (`--max-ratio-drop-pct`). The check is currently **warn-only** (`--fail-on-regression` unset); it will be promoted to failing once the baseline proves stable across several consecutive unmodified nightlies (issue #360). The script's parser and ratio math are covered by `python3 scripts/bench_concurrency_check.py --self-test`, which nightly runs before the real check.

### 4. Triggering via `workflow_dispatch`
The `Bare-Metal Benchmarks` workflow can also be triggered manually via GitHub Actions UI (*Actions* tab $\rightarrow$ *Bare-Metal Benchmarks* $\rightarrow$ *Run workflow*). It accepts `ref`, `base_ref`, `pr_number`, and `benchmark_suite`.

### 4a. Reading a dispatched run honestly

Three things about a dispatched run are easy to misread, and each one has
already produced a wrong number in a PR body once:

- **The benchmarked commit is not the run's `headSha`.** On a
  `workflow_dispatch` run, `gh run view --json headSha` reports the ref the
  *workflow file* came from (`main`), not `inputs.ref`. Take the benchmarked
  commit from the `Run Bare-Metal Benchmarks` job log (`HEAD is now at …`
  after "Checking out the ref") or from the harvest's `provenance.commit`.
- **The PR Callgrind job log holds three passes per arm.** Pass 1 saves the
  `main_base` baseline (`Baselines: main_base|main_base (old)`, delta `N/A`);
  pass 2 is PR-vs-main (`Baselines: |main_base`, the second occurrence of each
  arm name); pass 3 is a further internal pass whose deltas are not the PR's.
  Extract by baseline label and arm occurrence — never `tail` — or the report
  quotes the wrong pass (a "−10.6% `map32_get`" was published that way; the
  real PR-vs-main delta was zero).
- **A local cross-ISA Callgrind harness ranks; it does not measure.** An
  aarch64 container profile is the right tool for *which function dominates*
  and for measuring increments against each other, but its magnitudes differ
  from the x86 gate (`#[inline(always)]` on `branch_child` was −10% there and
  −12.9% canonical; the same change reads differently per ISA). Publish only
  the CI job's pass-2 numbers, labelled with the run id.

### 5. Running Locally over LAN
Developers can also execute the exact same sync, build, and benchmark suite from their local development machine across their LAN using `scripts/run_remote_bench.sh`:

```bash
export BENCH_HOST="user@bare-metal-host"
export BENCH_REPO="/path/to/remote/dir"
./scripts/run_remote_bench.sh all
```

**Privacy Reminder:** Per `AGENTS.md`, never commit private hostnames, LAN IPs, or personal paths. Always use environment variables like `$BENCH_HOST` and `$BENCH_REPO`.

---

> Moved here from `docs/BENCHMARKING.md` (#643 step 5): this is CI infrastructure —
> how the runner is provisioned and triggered — not benchmark methodology. Nothing in
> it was reworded; which instrument a change needs is still decided in
> [`docs/BENCHMARKING.md`](BENCHMARKING.md).
