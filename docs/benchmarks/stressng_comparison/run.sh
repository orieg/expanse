#!/usr/bin/env bash
# ==============================================================================
# One independent run of the stress-ng x Judy comparison (METHODOLOGY.md).
#
#   docs/benchmarks/stressng_comparison/run.sh <run_number> <host_label> [lib_ab|counters|layout|phase|delete|delete_main|phase_delete|phase_delete_fe|phase_delete_ms|phase_delete_acct|phase_promote2|ms_attribution|misp_attribution|misp_increment|phase_big_main|phase_big_layout|phase_big_pfn|phase_big_pf|phase_branchb_inc|phase_insert_blocks|phase_insert_inc|sm_main|hj_main|hj_leak|hj_perf|increment]
#
# With `lib_ab`, the run is the old-vs-new library diagnostic of README.md
# (scripts/diag_lib_ab.py) instead of the pre-registered comparison; it needs
# $SNG_D/expcompat-82eb56af/lib as well, and writes diag_lib_ab_* raw rows.
# With `counters`, it is the front-end counter diagnostic on the same three
# arms (scripts/diag_find_counters.py); it needs `perf` and writes
# diag_find_counters_* raw rows. With `layout`, it is the layout-only build
# diagnostic (scripts/diag_layout.py); it needs the two aligned libraries that
# scripts/build_layout_lib.sh builds, and writes diag_layout_* raw rows.
# With `phase`, it is the phase-counter
# diagnostic (scripts/diag_phase_counters.py), which compiles
# scripts/phase_probe.c and needs `perf`, `cc` and the N64 library of the
# layout diagnostic; it writes diag_phase_counters_* raw rows.
# With `delete`, it is the #1679 delete-fix
# diagnostic (scripts/diag_delete.py) on the `judy` cells; it needs the two
# libraries scripts/build_layout_lib.sh builds at #1708's merge base and head,
# and writes diag_delete_* raw rows. `delete_main` is the same driver with
# the arm set `main` (SNG_DELETE_SET=main: #1708's library, main at
# 5f4892932 and stock), the #1679 criterion re-measured on main; it writes
# diag_delete_main_* raw rows.
# `sm_main` is the same driver on the sparsematrix judy cells, arms E, N and S
# (#1680; README.md, "The sparsematrix cells on main"); diag_sm_main_* raw rows.
# With `phase_delete`, it is the same driver on the #1679 delete phase
# (SNG_PHASE_SET=delete), against #1708's library; it writes
# diag_delete_phase_* raw rows. With `phase_delete_fe`, the same with the
# 1k find diagnostic's front-end event groups (SNG_PHASE_SET=delete_fe); it
# writes diag_delete_fe_* raw rows. `phase_delete_ms` is the same with the
# taken-branch and microcode groups (SNG_PHASE_SET=delete_ms; diag_delete_ms_*
# raw rows), and `ms_attribution` samples the microcode uops' instructions
# (scripts/diag_ms_attribution.py; diag_ms_attribution_* raw files).
# `misp_attribution` samples the mispredicted branches and L1D-missing loads
# of the #1680 shapes on main, N (5f4892932) against S (the same script with
# SNG_ATTR=misp; diag_misp_attribution_* raw files).
# `phase_delete_acct` runs the accounting ablation's arms A, D and S
# (SNG_PHASE_SET=delete_acct; diag_delete_acct_* raw rows), from the two
# libraries scripts/build_layout_lib.sh builds with and without
# `ablation-unlocked-plain-acct` (retired since the promotion; it exists at
# the diagnostic's own commit, `cc924b150`).
#
# <host_label> is `ref` (reference host) or `zen5` (second host); it selects the
# core pin of METHODOLOGY.md §3. SNG_D names the host's stress-ng tree, built by
# scripts/build.sh: b-stockbuild/stress-ng, stock/usr/lib/x86_64-linux-gnu and
# expcompat/lib. Raw rows and provenance are written under $SNG_D/results.
# ==============================================================================
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../../.." && pwd)"
RUN="${1:?run number}"
HOST_LABEL="${2:?host label: ref or zen5}"
MODE="${3:-comparison}"
SNG_D="${SNG_D:-/var/tmp/stressng-eval}"

# Host-wide benchmark lock (docs/BENCHMARKING.md rule 8), held for the whole run.
if [ -z "${EXPANSE_BENCH_LOCK_HELD:-}" ]; then
  exec python3 "${REPO_ROOT}/scripts/bench_lock.py" --suite "$(basename "${SCRIPT_DIR}")" --wait 7200 -- \
    bash "${SCRIPT_DIR}/$(basename "${BASH_SOURCE[0]}")" "$@"
fi

case "${HOST_LABEL}" in
  ref)  export EXPANSE_BENCH_PIN=0,2,4,6,8,10,12,14 ;;
  zen5) export EXPANSE_BENCH_PIN=0-7 ;;
  *) echo "REFUSE: unknown host label ${HOST_LABEL}" >&2; exit 2 ;;
esac

# Refusals before anything is timed (METHODOLOGY.md §7).
if [ -n "$(docker ps -q 2>/dev/null)" ]; then
  echo "REFUSE: containers running:" >&2; docker ps --format '{{.Names}}' >&2; exit 3
fi
if pgrep -fa '[z]map|[m]ysqld|[m]ariadbd|[k]vbench|[a]ct_runner|[s]moke_[0-9]' >&2; then
  echo "REFUSE: sibling or foreign workload running" >&2; exit 3
fi
avail=$(df -BG --output=avail "${SNG_D}" | tail -1 | tr -dc 0-9)
[ "${avail}" -ge 20 ] || { echo "REFUSE: ${avail} GB free under ${SNG_D}" >&2; exit 3; }
l1=$(cut -d' ' -f1 /proc/loadavg)
for _ in $(seq 1 60); do
  awk -v l="${l1}" 'BEGIN{exit !(l<=1.5)}' && break
  sleep 15; l1=$(cut -d' ' -f1 /proc/loadavg)
done
awk -v l="${l1}" 'BEGIN{exit !(l<=1.5)}' || { echo "REFUSE: load1 ${l1} after 15 min" >&2; exit 3; }

# The pin helper checks the workspace toolchain first (#728).
export PATH="${HOME}/.cargo/bin:${PATH}"
# Core pin (docs/BENCHMARKING.md rule 2): every stress-ng process inherits it.
# shellcheck source-path=SCRIPTDIR/../../..
. "${REPO_ROOT}/scripts/bench_pin.sh"

mkdir -p "${SNG_D}/results"
export SNG_D REPO_ROOT
case "${MODE}" in
  comparison) python3 "${SCRIPT_DIR}/scripts/driver.py" "${RUN}" "${HOST_LABEL}" \
                "${SNG_D}/results/${HOST_LABEL}_run${RUN}" ;;
  lib_ab)     python3 "${SCRIPT_DIR}/scripts/diag_lib_ab.py" "${RUN}" "${HOST_LABEL}" \
                "${SNG_D}/results/diag_lib_ab_${HOST_LABEL}_run${RUN}" ;;
  counters)   python3 "${SCRIPT_DIR}/scripts/diag_find_counters.py" "${RUN}" "${HOST_LABEL}" \
                "${SNG_D}/results/diag_find_counters_${HOST_LABEL}_run${RUN}" ;;
  layout)     python3 "${SCRIPT_DIR}/scripts/diag_layout.py" "${RUN}" "${HOST_LABEL}" \
                "${SNG_D}/results/diag_layout_${HOST_LABEL}_run${RUN}" ;;
  phase)      python3 "${SCRIPT_DIR}/scripts/diag_phase_counters.py" "${RUN}" "${HOST_LABEL}" \
                "${SNG_D}/results/diag_phase_counters_${HOST_LABEL}_run${RUN}" ;;
  delete)     python3 "${SCRIPT_DIR}/scripts/diag_delete.py" "${RUN}" "${HOST_LABEL}" \
                "${SNG_D}/results/diag_delete_${HOST_LABEL}_run${RUN}" ;;
  delete_main) SNG_DELETE_SET=main python3 "${SCRIPT_DIR}/scripts/diag_delete.py" "${RUN}" "${HOST_LABEL}" \
                "${SNG_D}/results/diag_delete_main_${HOST_LABEL}_run${RUN}" ;;
  phase_delete) SNG_PHASE_SET=delete python3 "${SCRIPT_DIR}/scripts/diag_phase_counters.py" "${RUN}" "${HOST_LABEL}" \
                "${SNG_D}/results/diag_delete_phase_${HOST_LABEL}_run${RUN}" ;;
  phase_delete_fe) SNG_PHASE_SET=delete_fe python3 "${SCRIPT_DIR}/scripts/diag_phase_counters.py" "${RUN}" "${HOST_LABEL}" \
                "${SNG_D}/results/diag_delete_fe_${HOST_LABEL}_run${RUN}" ;;
  phase_delete_ms) SNG_PHASE_SET=delete_ms python3 "${SCRIPT_DIR}/scripts/diag_phase_counters.py" "${RUN}" "${HOST_LABEL}" \
                "${SNG_D}/results/diag_delete_ms_${HOST_LABEL}_run${RUN}" ;;
  phase_delete_acct) SNG_PHASE_SET=delete_acct python3 "${SCRIPT_DIR}/scripts/diag_phase_counters.py" "${RUN}" "${HOST_LABEL}" \
                "${SNG_D}/results/diag_delete_acct_${HOST_LABEL}_run${RUN}" ;;
  phase_promote2) SNG_PHASE_SET=promote2 python3 "${SCRIPT_DIR}/scripts/diag_phase_counters.py" "${RUN}" "${HOST_LABEL}" \
                "${SNG_D}/results/diag_promote2_${HOST_LABEL}_run${RUN}" ;;
  sm_main)    SNG_DELETE_SET=sm_main python3 "${SCRIPT_DIR}/scripts/diag_delete.py" "${RUN}" "${HOST_LABEL}" \
                "${SNG_D}/results/diag_sm_main_${HOST_LABEL}_run${RUN}" ;;
  # The sparsematrix hashjudy cells on main (README.md, "The hashjudy cells on
  # main"): arms E, N and S; then N, S, Nf and Sf with and without stress-ng's
  # leak (scripts/build_hjfree.sh), timed and under `perf stat`.
  hj_main|hj_leak|hj_perf) SNG_DELETE_SET="${MODE}" python3 "${SCRIPT_DIR}/scripts/diag_delete.py" "${RUN}" "${HOST_LABEL}" \
                "${SNG_D}/results/diag_${MODE}_${HOST_LABEL}_run${RUN}" ;;
  # The 4 Mi insert and delete phases on main (SNG_MAIN; library built first).
  phase_big_main) SNG_PHASE_SET=big_main python3 "${SCRIPT_DIR}/scripts/diag_phase_counters.py" "${RUN}" "${HOST_LABEL}" \
                "${SNG_D}/results/diag_big_main_${SNG_MAIN:?}_${HOST_LABEL}_run${RUN}" ;;
  # The same shapes with and without address-space randomisation, each
  # process printing its layout (24 rounds: the four arms' 24 orders).
  phase_big_layout) SNG_PHASE_SET=big_layout SNG_PHASE_ROUNDS=24 python3 "${SCRIPT_DIR}/scripts/diag_phase_counters.py" "${RUN}" "${HOST_LABEL}" \
                "${SNG_D}/results/diag_big_layout_${SNG_MAIN:?}_${HOST_LABEL}_run${RUN}" ;;
  # The same shapes with each process's physical frames summarised by the
  # probe (aggregates only); the per-process command runs under `sudo -n`.
  phase_big_pfn) SNG_PHASE_SET=big_pfn SNG_PHASE_ROUNDS=24 python3 "${SCRIPT_DIR}/scripts/diag_phase_counters.py" "${RUN}" "${HOST_LABEL}" \
                "${SNG_D}/results/diag_big_pfn_${SNG_MAIN:?}_${HOST_LABEL}_run${RUN}" ;;
  # The same shapes repeated four times in each process, each repetition
  # self-counted by the probe with its frames compared to the first's
  # (aggregates only); the per-process command runs under `sudo -n`.
  phase_branchb_inc) SNG_PHASE_SET=branchb_inc SNG_PHASE_ROUNDS=12 python3 "${SCRIPT_DIR}/scripts/diag_phase_counters.py" "${RUN}" "${HOST_LABEL}" \
                "${SNG_D}/results/diag_branchb_inc_${SNG_INC_HEAD:?}_${HOST_LABEL}_run${RUN}" ;;
  phase_big_pf) SNG_PHASE_SET=big_pf SNG_PHASE_ROUNDS=24 python3 "${SCRIPT_DIR}/scripts/diag_phase_counters.py" "${RUN}" "${HOST_LABEL}" \
                "${SNG_D}/results/diag_big_pf_${SNG_MAIN:?}_${HOST_LABEL}_run${RUN}" ;;
  # Blocked loads, memory clears and store-buffer stalls on the 4 Mi inserts
  # (#1892), N the latency sample's library (SNG_MAIN) against stock.
  phase_insert_blocks) SNG_PHASE_SET=insert_blocks SNG_PHASE_ROUNDS=12 python3 "${SCRIPT_DIR}/scripts/diag_phase_counters.py" "${RUN}" "${HOST_LABEL}" \
                "${SNG_D}/results/diag_insert_blocks_${SNG_MAIN:?}_${HOST_LABEL}_run${RUN}" ;;
  # An insert-path increment, head G against merge base M and stock, on the
  # 4 Mi inserts (#1892; SNG_INC_HEAD, SNG_INC_BASE; libraries built first).
  phase_insert_inc) SNG_PHASE_SET=insert_inc SNG_PHASE_ROUNDS=12 python3 "${SCRIPT_DIR}/scripts/diag_phase_counters.py" "${RUN}" "${HOST_LABEL}" \
                "${SNG_D}/results/diag_insert_inc_${SNG_INC_SHAPE:-judy_4m}${SNG_INC_FE:+_fe}_${SNG_INC_HEAD:?}_${HOST_LABEL}_run${RUN}" ;;
  ms_attribution) SNG_PHASE_SET=delete_ms python3 "${SCRIPT_DIR}/scripts/diag_ms_attribution.py" "${RUN}" "${HOST_LABEL}" \
                "${SNG_D}/results/diag_ms_attribution_${HOST_LABEL}_run${RUN}" ;;
  misp_attribution) SNG_ATTR=misp SNG_PHASE_SET=gets_main python3 "${SCRIPT_DIR}/scripts/diag_ms_attribution.py" "${RUN}" "${HOST_LABEL}" \
                "${SNG_D}/results/diag_misp_attribution_${HOST_LABEL}_run${RUN}" ;;
  # The same sampling on an engine increment, head G and merge base M against
  # stock (SNG_INC_HEAD, SNG_INC_BASE; libraries built for `increment`).
  misp_increment) SNG_ATTR=misp SNG_PHASE_SET=gets_inc python3 "${SCRIPT_DIR}/scripts/diag_ms_attribution.py" "${RUN}" "${HOST_LABEL}" \
                "${SNG_D}/results/diag_misp_increment_${SNG_INC_HEAD:?}_${HOST_LABEL}_run${RUN}" ;;
  # An engine increment against its merge base and stock on every cell
  # (scripts/diag_increment.py; SNG_INC_HEAD, SNG_INC_BASE, SNG_INC_ISSUE).
  increment)  python3 "${SCRIPT_DIR}/scripts/diag_increment.py" "${RUN}" "${HOST_LABEL}" \
                "${SNG_D}/results/diag_increment_${SNG_INC_HEAD:?}_${HOST_LABEL}_run${RUN}" ;;
  *) echo "REFUSE: unknown mode ${MODE}" >&2; exit 2 ;;
esac
