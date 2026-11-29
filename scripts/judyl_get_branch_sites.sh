#!/usr/bin/env bash
# Where libexpanse's JudyLGet mispredicts and takes branches (#1759, diagnostic):
# precise (PEBS) samples of the counter mode's probe loop, libexpanse arm only,
# three repeats per cell. Run under the host bench lock from the checkout root,
# after the two builds judyl_get_counters.sh makes.
#   scripts/judyl_get_branch_sites.sh <output directory>
set -euo pipefail
OUT="$1"
mkdir -p "$OUT"
EXPANSE_CDYLIB="$PWD/target/release/libexpanse.so"
export EXPANSE_CDYLIB EXPANSE_PERF_ARM=expanse_dl EXPANSE_PERF_PHASE=probe EXPANSE_PERF_PASSES=100
cat /proc/loadavg >"$OUT/load0.txt"
nm "$EXPANSE_CDYLIB" | grep -E " [tT] (JudyLGet|.*(locate_slot_popcnt|4leaf6search))$" >"$OUT/symbols.txt"
for r in 1 2 3; do for d in sequential random; do for h in 50 100 0; do
  export EXPANSE_PERF_DIST=$d EXPANSE_PERF_POP=100000 EXPANSE_PERF_HIT_PCT=$h
  for ev in misp:br_misp_retired.all_branches:2003 taken:br_inst_retired.near_taken:20011 fe16:frontend_retired.latency_ge_16:1009; do
    IFS=: read -r n e c <<<"$ev"
    f="$OUT/${d}_${h}_${n}_$r"
    perf record -q -e "cpu_core/$e/ppu" -c "$c" -o "$f.data" -- taskset -c 2 target/release/examples/bench_vs_libjudy >"$f.echo"
    perf report -i "$f.data" --stdio --stats | grep -iE "SAMPLE|LOST" >"$f.hdr"
    perf script -i "$f.data" -F ip,sym,dso | sort | uniq -c | sort -rn >"$f.ips"
    rm -f "$f.data"
  done
done; done; done
cat /proc/loadavg >"$OUT/load1.txt"
