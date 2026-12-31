#!/usr/bin/env bash
# The AGENTS.md §5 "Mandatory Local Gates", as ONE command, mirroring what the
# `lint` and `test` CI jobs actually run — so "did you run the gates?" has a
# checkable answer. CI (the `ci-gate` rollup) remains the authority.
#
#   scripts/gate.sh                 # fmt, clippy, workspace tests (PROPTEST_CASES=500), repo scripts, docs hygiene, discipline (when installed)
#   scripts/gate.sh --quick         # fmt, clippy, repo scripts, docs hygiene, discipline only (no cargo test)
#   scripts/gate.sh --miri          # additionally run the Tier-1 Miri filter CI runs (never the full suite)
#   scripts/gate.sh --with-bindings # also test expanse-php / expanse-py (see below)
#
# Scope note — this is NOT byte-identical to CI. The test step excludes
# `expanse-php` (needs PHP headers, as CI does) and `expanse-py` (a PyO3
# extension module whose test binary needs libpythonX.Y on the rpath, which a
# plain `cargo test` on a dev machine usually lacks). CI's `test` job runs
# expanse-py on its runners, and `test-php` / `php-judy-*` cover PHP. Pass
# --with-bindings to include both locally once your toolchain is set up.
#
# Exit code is non-zero on the first failing gate. No benchmark is run here —
# instruction-count and wall-clock gates need the CI runners / reference host.
set -euo pipefail

QUICK=0; MIRI=0; WITH_BINDINGS=0
for arg in "$@"; do
  case "$arg" in
    --quick) QUICK=1 ;;
    --miri) MIRI=1 ;;
    --with-bindings) WITH_BINDINGS=1 ;;
    -h|--help) sed -n '2,21p' "$0"; exit 0 ;;
    *) echo "unknown flag: $arg" >&2; exit 2 ;;
  esac
done

cd "$(git rev-parse --show-toplevel)"
export CARGO_TERM_COLOR="${CARGO_TERM_COLOR:-always}"
export PROPTEST_CASES="${PROPTEST_CASES:-500}"

step() { printf '\n\033[1m==> %s\033[0m\n' "$*"; }

# Python preflight. Step 4 runs the repository-consistency scripts, and one of
# them imports a third-party module: `yaml` (scripts/check_ci_filters.py,
# scripts/check_gate_floor.py). Nothing in the repo declares it and CI installs
# `pyyaml` ad hoc in the job that needs it, so a developer machine without it
# got a bare
#
#     ModuleNotFoundError: No module named 'yaml'
#
# thirty-odd scripts into step 4, after the whole cargo test suite had already
# run. Check up front and name the fix instead (AGENTS.md section 8.1): a gate
# that cannot run must say so before it spends the build, not halfway through.
#
# `numpy` was on this list for scripts/esp32_bench_harvest.py, which carried a
# second BCa implementation written against it. That harvester now uses
# scripts/bca_bootstrap.py -- pure stdlib, like every other §8.4 gate -- so
# nothing step 4 runs needs numpy (#880). scripts/fit_usl.py imports it for the
# optional NLLS refinement, inside a try/except that names `ols` as the
# estimator when the import fails, so its --self-test passes without it.
step "0/6 python preflight"
# `import name:pip name` -- they differ for yaml, and a sed with \b to paper
# over that is not portable (BSD sed has no word boundaries; AGENTS.md
# section 8.11.1). Carry both names instead of deriving one from the other.
_missing=""
_pkgs=""
for _pair in yaml:pyyaml; do
  _mod="${_pair%%:*}"
  _pkg="${_pair##*:}"
  if ! python3 -c "import ${_mod}" >/dev/null 2>&1; then
    _missing="${_missing} ${_mod}"
    _pkgs="${_pkgs} ${_pkg}"
  fi
done
if [ -n "${_missing}" ]; then
  echo "refusing to start: scripts/gate.sh step 4 imports${_missing}, which this python3 does not have." >&2
  echo "  python3: $(python3 -c 'import sys; print(sys.executable, sys.version.split()[0])' 2>/dev/null || echo unknown)" >&2
  echo "  install:  python3 -m pip install${_pkgs}" >&2
  echo "  (CI installs pyyaml in the job that needs it.)" >&2
  exit 1
fi
echo "  yaml present"

step "1/6 cargo fmt --all --check"
cargo fmt --all --check

step "2/6 cargo clippy --workspace --all-targets -- -D warnings"
cargo clippy --workspace --all-targets -- -D warnings

if [ "$QUICK" -eq 0 ]; then
  EXCLUDE=(--exclude expanse-php --exclude expanse-py)
  [ "$WITH_BINDINGS" -eq 1 ] && EXCLUDE=()
  step "3/6 cargo test --workspace ${EXCLUDE[*]:-} (PROPTEST_CASES=$PROPTEST_CASES)"
  cargo test --workspace "${EXCLUDE[@]}"
  # The `occ_stats` counters are compiled out by default, so every test that
  # reads them is absent from or empty in the run above. Same script as the CI
  # `test` job's extra step.
  echo "  + occ-stats tests (feature is off in the default build)"
  bash scripts/test_occ_stats.sh
  # Same as the CI `test` job's diag-entry step: the entry points need both
  # features, and the occ-stats script builds with one.
  echo "  + diag-entry tests (feature is off in the default build)"
  bash scripts/test_diag_entry.sh
  # Same as the CI `test` job's collector-census step: the counters are
  # compiled out by default.
  echo "  + collector-census tests (feature is off in the default build)"
  bash scripts/test_collector_census.sh
  # Same as the CI `test` job's descent-visits step: the counters are
  # compiled out by default (Refs #1249).
  echo "  + descent-visits tests (feature is off in the default build)"
  bash scripts/test_descent_visits.sh
  # Same as the CI `test` job's ablation step. The Hypothesis D mechanisms are
  # the default now, so these are the inverse features (AGENTS.md §2.7): they
  # restore the state each mechanism replaced, and their tests are absent from
  # the run above.
  echo "  + concurrency ablation tests (the inverse features are off by default)"
  ABL=ablation-unsharded-alloc,ablation-unpadded-lock,ablation-unstriped-freelist
  cargo test -p expanse-trie --lib --features "$ABL" -- ablation_ 2>&1 | tee "${TMPDIR:-/tmp}/gate-ablation-unit.log"
  grep -Eq 'test result: ok\. [1-9][0-9]* passed' "${TMPDIR:-/tmp}/gate-ablation-unit.log" \
    || { echo "the ablation_ filter ran zero unit tests" >&2; exit 1; }
  cargo test -p expanse-trie --features "$ABL" --test test_concurrency_ablations
  # Same as the CI `test` job's locked-accounting step (Refs #1679): the pinned
  # plain-tree accounting values must hold under the locked inverse too.
  echo "  + plain-tree accounting under ablation-locked-plain-acct"
  cargo test -p expanse-trie --features ablation-locked-plain-acct --test test_plain_acct_values 2>&1 \
    | tee "${TMPDIR:-/tmp}/gate-locked-acct.log"
  grep -Eq 'test result: ok\. [1-9][0-9]* passed' "${TMPDIR:-/tmp}/gate-locked-acct.log" \
    || { echo "test_plain_acct_values ran zero tests under ablation-locked-plain-acct" >&2; exit 1; }
  # Same as the CI `test` + `ablation-clippy` jobs' batched-iterator ablation
  # steps (Refs #1871): verify each single inverse feature and their
  # combination at runtime (`ablation-naive-bitmap-set` alone exercises the
  # naive drain against uninitialised `MaybeUninit` storage).
  echo "  + batched-iterator inverse ablations (Refs #1871)"
  for ITER_ABL in \
    ablation-zeroinit-iter-batch \
    ablation-naive-bitmap-set \
    ablation-zeroinit-iter-batch,ablation-naive-bitmap-set; do
    cargo test -p expanse-trie --lib --features "$ITER_ABL" -- iter_batch::tests:: 2>&1 \
      | tee "${TMPDIR:-/tmp}/gate-iter-ablation.log"
    grep -Eq 'test result: ok\. [1-9][0-9]* passed' "${TMPDIR:-/tmp}/gate-iter-ablation.log" \
      || { echo "iter_batch::tests:: ran zero tests under $ITER_ABL" >&2; exit 1; }
  done
  echo "  + 32-bit FullExpanse and cursor seek_forward inverse ablations (Refs #1962)"
  for PAIR32 in \
    "ablation-no-full-expanse32:trie32::tests::ablation_" \
    "ablation-root-seek-cursor32:cursor32::tests::ablation_" \
    "ablation-no-full-expanse32,ablation-root-seek-cursor32:ablation_" \
    "ablation-no-slab-nursery:alloc::tests::ablation_"; do
    FEAT32="${PAIR32%%:*}"
    FILT32="${PAIR32#*:}"
    cargo test -p expanse-trie --lib --features "$FEAT32" -- "$FILT32" 2>&1 \
      | tee "${TMPDIR:-/tmp}/gate-trie32-ablation.log"
    grep -Eq 'test result: ok\. [1-9][0-9]* passed' "${TMPDIR:-/tmp}/gate-trie32-ablation.log" \
      || { echo "$FILT32 ran zero tests under $FEAT32" >&2; exit 1; }
  done
else
  step "3/6 cargo test — skipped (--quick)"
fi

step "4/6 repository consistency scripts (as in the CI lint job)"
python3 scripts/bump_version.py --check
python3 scripts/check_abi_parity.py
python3 scripts/check_ecosystem_theme.py --local-only
python3 scripts/check_ci_gate.py
python3 scripts/check_ci_filters.py
python3 scripts/check_ci_filters.py --self-test
python3 scripts/check_gate_floor.py --self-test
python3 scripts/ci_job_diff.py --self-test
python3 scripts/check_bench_suites.py
python3 scripts/check_bench_shapes.py
python3 scripts/check_bench_pin.py
python3 scripts/check_readme_tables.py
python3 docs/benchmarks/patricia_comparison/scripts/generate_readme.py --check
python3 docs/benchmarks/dns_names/scripts/generate_readme.py --check
python3 scripts/check_bench_provenance.py
python3 scripts/check_man_pages.py
python3 scripts/check_deletion_rationale.py
python3 scripts/check_test_floors.py
python3 scripts/check_miri_shards.py
python3 scripts/perf_report.py --self-test
python3 tests/test_perf_report.py
python3 tests/test_sync32_step.py
python3 scripts/bench_counters.py --self-test
python3 scripts/pin_exposure.py --self-test
bash scripts/bench_host/runner_check.sh --self-test
python3 scripts/stock_libjudy.py --self-test
python3 scripts/judyl_get_counters_analyze.py --self-test
python3 scripts/judyl_get_branch_sites.py --self-test
python3 scripts/judyl_get_head_vs_base.py --self-test
python3 scripts/judyl_get_entry3.py --self-test
python3 scripts/warmup_ramp.py --self-test
python3 scripts/bench_report.py --self-test
python3 scripts/update_homebrew_formula.py --self-test
bash scripts/release_secrets.sh --self-test
python3 scripts/check_docs_hygiene.py --self-test
python3 scripts/check_ecosystem_theme.py --self-test
python3 scripts/check_bench_suites.py --self-test
python3 scripts/stage_run_outputs.py --self-test
python3 scripts/bench_lock.py --self-test
python3 scripts/bench_host_guard.py --self-test
python3 scripts/host_guard_bounds.py --self-test
python3 docs/benchmarks/concurrency/scripts/host_guard_sensitivity.py --self-test
python3 scripts/bench_governor.py --self-test
python3 scripts/check_bench_shapes.py --self-test
python3 scripts/svg_helpers.py --self-test
python3 scripts/_common.py --self-test
python3 scripts/check_bench_pin.py --self-test
python3 scripts/bench_bindings.py --self-test
python3 scripts/check_public_api.py --self-test
python3 scripts/check_readme_tables.py --self-test
python3 docs/benchmarks/hot_comparison/scripts/concurrent_tables.py --self-test

# Python lint (ruff, pyflakes rules per ruff.toml). CI is the authority: the
# `docs-lint` job installs a pinned ruff and runs the same check. Locally it is
# advisory when ruff is absent, and says so rather than passing silently.
if command -v ruff >/dev/null 2>&1; then
  ruff check .
else
  echo "  (skipping ruff: not installed -- 'pip install ruff'; CI docs-lint runs it pinned)"
fi
python3 scripts/check_bench_provenance.py --self-test
python3 scripts/bench_windowed.py --self-test
python3 scripts/harvest_vs_libjudy.py --self-test
python3 docs/benchmarks/art_comparison/scripts/run_all.py --self-test
python3 docs/benchmarks/hashbrown_comparison/scripts/run_all.py --self-test
python3 docs/benchmarks/dns_names/scripts/run_all.py --self-test
python3 docs/benchmarks/stressng_comparison/scripts/short_window.py --self-test
python3 docs/benchmarks/stressng_comparison/scripts/review_check.py --self-test
python3 docs/benchmarks/stressng_comparison/scripts/review_check.py
python3 scripts/check_man_pages.py --self-test
python3 scripts/check_miri_shards.py --self-test
python3 scripts/nightly_sentinel.py --self-test
python3 scripts/miri_ub_sites.py --self-test
python3 scripts/check_man_examples.py --self-test
python3 scripts/check_abi_parity.py --self-test
python3 scripts/check_deletion_rationale.py --self-test
python3 scripts/check_test_floors.py --self-test
python3 scripts/esp32_bench_harvest.py --self-test
python3 scripts/verify_release_registries.py --self-test
python3 scripts/release_ci_gate.py --self-test
python3 scripts/tag_release.py --self-test
python3 scripts/check_go_tags.py --self-test
python3 scripts/verify_tag_signature.py --self-test
python3 scripts/release_notes.py --self-test
python3 scripts/release_assets.py --self-test
python3 scripts/check_release_workflow.py --self-test
python3 scripts/check_release_workflow.py
python3 scripts/embedded_envelope.py
python3 scripts/density_poisson.py --self-test
python3 scripts/leaf_layout_model.py --self-test
python3 scripts/leaf_layout_timing.py --self-test
python3 scripts/condense_bounds.py --self-test
python3 scripts/compact_bounds.py --self-test
python3 scripts/art_envelope.py
python3 scripts/patricia_envelope.py
python3 scripts/dns_name_bounds.py --self-test
python3 scripts/dv_bounds.py --self-test
python3 scripts/masstree_envelope.py
python3 scripts/set_algebra_bounds.py
python3 scripts/set_domain_bounds.py
python3 scripts/olc_bounds.py --self-test
python3 scripts/reader_scaling_bounds.py --self-test
python3 scripts/trim_remedy_bounds.py --self-test
python3 scripts/slab_pooling_bounds.py --self-test
python3 scripts/root_leaf_nursery_bounds.py --self-test
python3 scripts/root_skip_bounds.py --self-test
python3 scripts/iter_batched_composed_bounds.py --self-test
python3 scripts/iter_batched_bitmap_union_bounds.py --self-test
python3 scripts/full_expanse32_bounds.py --self-test
python3 scripts/ycsb_concurrent_bounds.py --self-test
python3 scripts/branchu_band_bounds.py --self-test
python3 scripts/branchb_line_bounds.py --self-test
python3 scripts/insert_popcnt_bounds.py --self-test
python3 scripts/blob_mixed_bounds.py --self-test
python3 scripts/blob_reclaim_bounds.py --self-test
python3 scripts/strmap_stall_bounds.py --self-test
python3 scripts/batch_cursor_bounds.py --self-test
python3 scripts/str_cursor_bounds.py --self-test
python3 scripts/blob_peak_bounds.py --self-test
python3 scripts/update_registration_bounds.py --self-test
python3 scripts/shrink_rss_bounds.py
(cd scripts && python3 -m unittest patricia_d2_bounds)
python3 scripts/allocator_overhead_bench.py --self-test
python3 tests/test_scan_cells_driver.py
python3 scripts/c2c_ranking.py --self-test
python3 scripts/callgrind_wrapper_ranking.py --self-test
python3 scripts/fit_usl.py --self-test
python3 scripts/rocksdb_locate_bound.py --self-test
python3 docs/benchmarks/rocksdb_memtable/scripts/concurrent_read_scaling.py --self-test
python3 docs/benchmarks/rocksdb_memtable/scripts/concurrent_verdicts.py --self-test
python3 docs/benchmarks/rocksdb_memtable/scripts/counters_report.py --self-test
python3 docs/benchmarks/rocksdb_memtable/scripts/locate_profile.py --self-test
python3 docs/benchmarks/rocksdb_memtable/scripts/single_threaded_bench.py --self-test
python3 scripts/ycsb_bench.py --self-test
python3 scripts/discipline_replay.py --self-test

# Verifying the documented example output needs libexpanse built; the CI
# man-examples job always runs it. Locally it is opt-in, so `gate.sh` stays
# fast and does not force a release build.
if [ -n "$(ls target/release/libexpanse.* 2>/dev/null)" ]; then
  python3 scripts/check_man_examples.py
else
  echo "  (skipping man-page example run: build with 'cargo build --release -p expanse-capi' to enable)"
fi

step "5/6 docs hygiene (time estimates, PII, provenance advisory) and discipline diff gates"
python3 scripts/check_docs_hygiene.py

# The diff gates `docs-lint` runs through the orieg/discipline action, over
# this branch against its merge base with origin/main. Directives such as
# `allow-agent-instructions:` live in the PR body, so write the body to a file
# and point DISCIPLINE_PR_BODY_FILE at it; without one, a change that needs a
# directive fails here exactly as it would in CI without the line. CI is the
# authority: locally the step is skipped by name when the binary is absent,
# the same way ruff is above.
# (No empty-array expansion: macOS's /bin/bash 3.2 reports one as unbound
# under `set -u`.)
if command -v discipline >/dev/null 2>&1; then
  if [ -n "${DISCIPLINE_PR_BODY_FILE:-}" ]; then
    discipline check --base origin/main --pr-body-file "$DISCIPLINE_PR_BODY_FILE"
  else
    discipline check --base origin/main
  fi
else
  echo "  (skipping discipline: not installed -- see https://github.com/orieg/discipline#installation; CI docs-lint runs it pinned)"
fi

if [ "$MIRI" -eq 1 ]; then
  step "6/6 Tier-1 Miri filter (the per-PR CI scope; the full suite runs nightly in CI only)"
  # Keep this list byte-identical to the one in .github/workflows/ci.yml.
  # The cursor entries are substring matches and are here because the strmap
  # cursor walks a raw *mut StrNode path stack; only tests small enough for
  # the interpreter belong in them (the 2,040-key walks run nightly).
  # occ::tests:: covers the OCC lock and epoch primitives; Miri fails weak
  # CASes spuriously, so a single-attempt try-lock must use a strong CAS.
  cargo miri test -p expanse-trie --lib -- leaf:: node:: slot:: alloc:: bits:: types:: \
    blobmap::tests::deferred strmap::tests::deferred bytesmap::tests::deferred strmap::tests::cursor_walks strmap::tests::cursor_edges strmap::tests::cursor_slots map::tests::occ_engine_single_thread_under_miri map::tests::slot_calls_on_a_warm_insert_path map::tests::warm_insert_path_across_a_move map::tests::compact_ set::tests::occ_engine_single_thread_under_miri set::tests::warm_insert_path_across_a_move set::tests::compact_ sync::miri_tests:: sync::str_cursor_tests::tier1_ occ::tests::
  cargo miri test -p expanse-trie --lib --features ablation-unsharded-alloc,ablation-unpadded-lock,ablation-unstriped-freelist -- ablation_
  # The C ABI layer over the shared containers (ci.yml `miri`, shard 2).
  cargo miri test -p expanse-capi --test test_sync_strmap_capi --test test_sync_bytesmap_capi --test test_sync_blobmap_capi
else
  step "6/6 Miri — skipped (pass --miri for the Tier-1 filter; CI runs it on every PR)"
fi

printf '\n\033[1;32mAll local gates passed.\033[0m Callgrind / wall-clock gates run in CI and on the reference host.\n'
