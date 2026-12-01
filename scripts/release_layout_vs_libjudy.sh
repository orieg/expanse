#!/usr/bin/env bash
# One run of results/release_layout_vs_libjudy_preregistration.yaml or of
# results/vs_libjudy_remeasure_preregistration.yaml, under the
# host bench lock held by the caller.
#   scripts/release_layout_vs_libjudy.sh build
#   scripts/release_layout_vs_libjudy.sh run <label> <out dir> <build>...
set -euo pipefail
cd "$(dirname "$0")/.."
T=x86_64-unknown-linux-gnu
ALIGN="-C llvm-args=-align-all-functions=6"
LIBS="$PWD/target/release-layout"
EXPANSE_STOCK_LIBJUDY="$(python3 scripts/stock_libjudy.py)"
export EXPANSE_STOCK_LIBJUDY
case "$1" in
  build)
    mkdir -p "$LIBS"
    cargo build --release --locked -p expanse-capi
    cp target/release/libexpanse.so "$LIBS/P.so"
    cp "$LIBS/P.so" "$LIBS/A.so"
    EXPANSE_LINK_HOT_LAYOUT=1 CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS="$ALIGN" \
      cargo build --release --locked -p expanse-capi --target $T --target-dir target/rl-r
    cp target/rl-r/$T/release/libexpanse.so "$LIBS/R.so"
    EXPANSE_LINK_HOT_LAYOUT=1 RUSTFLAGS="-C target-cpu=x86-64-v3 $ALIGN" \
      cargo build --release --locked -p expanse-capi --target $T --target-dir target/rl-v
    cp target/rl-v/$T/release/libexpanse.so "$LIBS/V.so"
    python3 scripts/check_function_alignment.py "$LIBS/R.so" "$LIBS/V.so"
    for so in R V; do
      readelf -SW "$LIBS/$so.so" | grep -q '[[:space:]]\.text\.expanse_hot[[:space:]]' \
        || { echo "$so: hot_layout.ld was not applied" >&2; exit 1; }
    done
    cargo build --release --locked -p expanse-capi --example bench_vs_libjudy
    rustc -V
    sha256sum "$LIBS"/*.so
    ;;
  run)
    label="$2" out="$3"
    shift 3
    mkdir -p "$out"
    # shellcheck source=scripts/bench_pin.sh
    . scripts/bench_pin.sh
    for b in "$@"; do
      EXPANSE_CDYLIB="$LIBS/$b.so" EXPANSE_BENCH_RATIOS_JSON="$out/$label-$b-ratios.json" \
        python3 scripts/bench_windowed.py --suite vs_libjudy --mode markers \
        --package expanse-capi --example bench_vs_libjudy --out "$out/$label-$b-load.json" >"$out/$label-$b.txt"
      python3 scripts/harvest_vs_libjudy.py --ratios "$out/$label-$b-ratios.json" \
        --load "$out/$label-$b-load.json" --run-url "host run $label, build $b" --out "$out/$label-$b.json"
    done
    ;;
  *) exit 2 ;;
esac
