#!/usr/bin/env bash
# One run of the #1759 counter study (results/judyl_get_1759_preregistration.yaml):
# every cell and event set, one artifact each, under the host bench lock.
#   scripts/judyl_get_counters.sh <run label> <output directory>
set -euo pipefail
label="$1" out="$2"
mkdir -p "$out"
EXPANSE_STOCK_LIBJUDY="$(python3 scripts/stock_libjudy.py)"
export EXPANSE_STOCK_LIBJUDY
[ "$(df --output=avail -k . | tail -1)" -ge $((20 * 1024 * 1024)) ] || { echo "under 20 GB free" >&2; exit 1; }
cargo build --release -p expanse-capi
cargo build --release -p expanse-capi --example bench_vs_libjudy
export EXPANSE_CDYLIB="$PWD/target/release/libexpanse.so"
sha="$(git rev-parse --short=9 HEAD)"
declare -A sets=(
  [T]="slots,topdown-fe-bound,topdown-bad-spec,topdown-be-bound,topdown-retiring,topdown-fetch-lat,topdown-mem-bound,topdown-br-mispredict,topdown-heavy-ops,br_misp_retired.all_branches"
  [M]="mem_load_retired.l1_miss,mem_load_retired.l2_miss,ld_blocks.store_forward,dtlb_load_misses.stlb_hit"
  [R]="int_misc.clear_resteer_cycles,br_inst_retired.all_branches,br_inst_retired.near_taken,baclears.any"
  [U]="idq.dsb_uops,idq.mite_uops,idq.ms_uops,uops_issued.any"
)
for cell in sequential:100000:20 random:100000:20 clustered:1000000:3 sequential:1000000:3 random:1000000:3; do
  IFS=: read -r dist pop passes <<<"$cell"
  for s in T M R U; do
    python3 scripts/perf_counters.py --workload judyl_get --pmu cpu_core --runs 10 \
      --dist "$dist" --pops "$pop" --passes "$passes" --commit "$sha" --run-id "$label" \
      --host-desc "Intel Core i9-12900F reference host" \
      --events "cycles,instructions,${sets[$s]}" \
      --out "$out/counters_judyl_get_${sha}_${label}_${dist}_${pop}_${s}.json" >/dev/null
    python3 scripts/perf_counters.py --check-artifact "$out/counters_judyl_get_${sha}_${label}_${dist}_${pop}_${s}.json"
  done
done
