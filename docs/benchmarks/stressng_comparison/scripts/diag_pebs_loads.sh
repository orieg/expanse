#!/usr/bin/env bash
# Which loads miss L1D on the 4 Mi deletes, sampled by PEBS (#1679).
# README.md, "Diagnostic: which loads miss on the 4 Mi deletes". Run 1 only;
# replaced by diag_pebs_loads.py, which records a load window per process.
#
#   diag_pebs_loads.sh <out_dir> <n_lib_dir> <s_lib_dir> <probe>
#
# Runs `perf record` on `phase_probe del_4m 4` with the probe's perf control
# fifos, so only the four counted delete passes are sampled. Two precise
# user-mode events on the cpu_core PMU, mem_load_retired.l1_miss and
# mem_load_retired.fb_hit, each sampled every 1,009 events. 18 processes in
# a fixed order (N N S repeated), one per pinned P-core in turn. Run it under
# the host bench lock. It changes no host setting and needs no privilege
# beyond perf_event_paranoid <= 1.
set -euo pipefail
OUT="${1:?out dir}"
NLIB="${2:?N lib dir}"
SLIB="${3:?S lib dir}"
PROBE="${4:?phase_probe binary}"
PINS=(0 2 4 6 8 10 12 14)
EVENTS=(-e cpu_core/mem_load_retired.l1_miss/upp -e cpu_core/mem_load_retired.fb_hit/upp)
mkdir -p "${OUT}"
sha256sum "${NLIB}/libJudy.so.1" "${SLIB}/libJudy.so.1" "${PROBE}" > "${OUT}/hashes.txt"
perf --version > "${OUT}/perf_version.txt"
i=0
for round in 0 1 2 3 4 5; do
  for arm in N N S; do
    cpu="${PINS[$((i % 8))]}"
    lib="${NLIB}"
    [ "${arm}" = S ] && lib="${SLIB}"
    tag="${arm}_${round}_${i}"
    ctl="${OUT}/ctl_${tag}"
    ack="${OUT}/ack_${tag}"
    rm -f "${ctl}" "${ack}"
    mkfifo "${ctl}" "${ack}"
    cat /proc/loadavg > "${OUT}/load_${tag}.txt"
    LD_LIBRARY_PATH="${lib}" taskset -c "${cpu}" \
      perf record -q -D -1 --control "fifo:${ctl},${ack}" -c 1009 "${EVENTS[@]}" \
      -o "${OUT}/${tag}.data" -- "${PROBE}" del_4m 4 "${ctl}" "${ack}" \
      > "${OUT}/${tag}.log" 2>&1
    rm -f "${ctl}" "${ack}"
    echo "${tag} cpu ${cpu} done" >> "${OUT}/progress.txt"
    i=$((i + 1))
  done
done
cat /proc/loadavg > "${OUT}/load_end.txt"
