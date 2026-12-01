#!/usr/bin/env bash
# The session of results/judyl_get_entry3_preregistration.yaml, under the host bench
# lock held by the caller.
#   scripts/judyl_get_entry3.sh build <base commit> <head commit>
#   scripts/judyl_get_entry3.sh counters <block1|block2|block3> <out dir>
#   scripts/judyl_get_entry3.sh wall <run1|run2> <out dir>
set -euo pipefail
cd "$(dirname "$0")/.."
T=x86_64-unknown-linux-gnu
ALIGN="-C llvm-args=-align-all-functions=6"
W="$PWD/target/entry3"
TOOL=scripts/judyl_get_entry3.py
EVT="slots,topdown-fe-bound,topdown-bad-spec,topdown-be-bound,topdown-retiring,topdown-fetch-lat,topdown-mem-bound,topdown-br-mispredict,topdown-heavy-ops,br_misp_retired.all_branches"
EVR="int_misc.clear_resteer_cycles,br_inst_retired.all_branches,br_inst_retired.near_taken,baclears.any"
off() { case "$1" in s1) echo 0x40 ;; s2) echo 0x800 ;; *) echo 0 ;; esac; }
case "$1" in
  build)
    mkdir -p "$W/libs"
    for side in base head; do
      [ "$side" = base ] && c="$2" || c="$3"
      rm -rf "$W/src"
      mkdir -p "$W/src"
      git archive "$c" | tar -x -C "$W/src"
      ld="$W/src/crates/expanse-capi/hot_layout.ld"
      cp "$ld" "$W/hot_layout.$side.ld"
      for la in r s1 s2 v; do
        flags="$ALIGN"
        [ "$la" = v ] && flags="-C target-cpu=x86-64-v3 $ALIGN"
        python3 $TOOL shift "$W/hot_layout.$side.ld" "$(off $la)" "$ld"
        [ "$la" = v ] && td="$W/t-$side-v" || td="$W/t-$side"
        (cd "$W/src" && EXPANSE_LINK_HOT_LAYOUT=1 CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS="$flags" \
          cargo build --release --locked -p expanse-capi --target $T --target-dir "$td")
        cp "$td/$T/release/libexpanse.so" "$W/libs/$la-$side.so"
        python3 scripts/check_function_alignment.py "$W/libs/$la-$side.so"
        [ "$la" = v ] || python3 $TOOL verify "$W/libs/$la-$side.so" "$(off $la)"
      done
    done
    cmp "$W/hot_layout.base.ld" "$W/hot_layout.head.ld"
    cargo build --release --locked -p expanse-capi
    cargo build --release --locked -p expanse-capi --example bench_vs_libjudy
    rustc -V
    (cd "$W/libs" && sha256sum ./*.so) | tee "$W/sha256"
    ;;
  counters)
    EXPANSE_STOCK_LIBJUDY="$(python3 scripts/stock_libjudy.py)"
    export EXPANSE_STOCK_LIBJUDY
    case "$2" in
      block1) las="r s1 s2 v" sides="base head" ;;
      block2) las="v s2 s1 r" sides="head base" ;;
      block3) las="s1 r v s2" sides="base head" ;;
      *) exit 2 ;;
    esac
    [ "$(df --output=avail -k . | tail -1)" -ge $((20 * 1024 * 1024)) ] || { echo "under 20 GB free" >&2; exit 1; }
    sha="$(git rev-parse --short=9 HEAD)"
    for la in $las; do
      for side in $sides; do
        d="$3/$2/$la-$side"
        mkdir -p "$d"
        export EXPANSE_CDYLIB="$W/libs/$la-$side.so"
        for cell in sequential:100000:20 random:100000:20 clustered:1000000:3 sequential:1000000:3 random:1000000:3; do
          IFS=: read -r dist pop passes <<<"$cell"
          for s in T R; do
            if [ "$s" = R ]; then [ "$la" = r ] || continue; ev="$EVR"; else ev="$EVT"; fi
            f="$d/counters_judyl_get_${dist}_${pop}_${s}.json"
            python3 scripts/perf_counters.py --workload judyl_get --pmu cpu_core --runs 10 \
              --dist "$dist" --pops "$pop" --passes "$passes" --commit "$sha" --run-id "$2-$la-$side" \
              --host-desc "Intel Core i9-12900F reference host" \
              --events "cycles,instructions,$ev" --out "$f" >/dev/null
            python3 scripts/perf_counters.py --check-artifact "$f"
          done
        done
      done
    done
    ;;
  wall)
    EXPANSE_STOCK_LIBJUDY="$(python3 scripts/stock_libjudy.py)"
    export EXPANSE_STOCK_LIBJUDY
    case "$2" in run1) sides="base head" ;; run2) sides="head base" ;; *) exit 2 ;; esac
    d="$3/wall"
    mkdir -p "$d"
    # shellcheck source=scripts/bench_pin.sh
    . scripts/bench_pin.sh
    for side in $sides; do
      EXPANSE_CDYLIB="$W/libs/r-$side.so" EXPANSE_BENCH_RATIOS_JSON="$d/$2-$side-ratios.json" \
        python3 scripts/bench_windowed.py --suite vs_libjudy --mode markers \
        --package expanse-capi --example bench_vs_libjudy --out "$d/$2-$side-load.json" >"$d/$2-$side.txt"
      python3 scripts/harvest_vs_libjudy.py --ratios "$d/$2-$side-ratios.json" \
        --load "$d/$2-$side-load.json" --run-url "host run $2, $side" --out "$d/$2-$side.json"
    done
    ;;
  *) exit 2 ;;
esac
