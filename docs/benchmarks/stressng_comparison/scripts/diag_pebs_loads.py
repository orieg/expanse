#!/usr/bin/env python3
"""Which loads miss L1D on the 4 Mi deletes, sampled by PEBS (#1679).

README.md, "Diagnostic: which loads miss on the 4 Mi deletes".

  diag_pebs_loads.py <out_dir> <n_lib_dir> <s_lib_dir> <probe> [<shape>]

Runs `perf record` on `phase_probe <shape> 4` with the probe's perf control
fifos, so only the four counted passes are sampled. <shape> is `del_4m`
(the default, the delete passes) or `judy_4m` (the insert passes, #1892;
README.md, "Diagnostic: which loads miss on the 4 Mi inserts"). Two precise
user-mode events on the cpu_core PMU, mem_load_retired.l1_miss and
mem_load_retired.fb_hit, each sampled every 1,009 events. 18 processes in a
fixed order (N N S repeated), one per pinned P-core in turn. Each process is
one cell with a load window (bench_provenance.begin_cell / end_cell), written
to <out_dir>/provenance.json for diag_pebs_loads_analyze.py to attach. Run it
under the host bench lock. It changes no host setting and needs no privilege
beyond perf_event_paranoid <= 1.
"""
import hashlib
import json
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "..", "..", "..", "scripts"))
import bench_provenance as bp  # noqa: E402

PINS = (0, 2, 4, 6, 8, 10, 12, 14)
PERIOD = 1009
EVENTS = ("cpu_core/mem_load_retired.l1_miss/upp", "cpu_core/mem_load_retired.fb_hit/upp")


def sha256(path):
    with open(os.path.realpath(path), "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()


def main():
    out, nlib, slib, probe = sys.argv[1:5]
    shape = sys.argv[5] if len(sys.argv) > 5 else "del_4m"
    if shape not in ("del_4m", "judy_4m"):
        sys.exit(f"STOP: unknown shape {shape}")
    os.makedirs(out, exist_ok=True)
    libs = {"N": nlib, "S": slib}
    prov = bp.new_provenance(
        "stressng_comparison", 1679,
        "no ratio: per-delete rates of sampled precise load events (samples x period / deletes)",
        diagnostic=f"PEBS sample of the {shape} loads, outside METHODOLOGY.md's pre-registration",
        probe="scripts/phase_probe.c", shape=shape, passes=4, period=PERIOD, events=list(EVENTS),
        pmu="cpu_core", cell_isolation="process",
        hashes={"N": sha256(f"{nlib}/libJudy.so.1"), "S": sha256(f"{slib}/libJudy.so.1"),
                "phase_probe": sha256(probe)},
        perf_version=subprocess.run(["perf", "--version"], capture_output=True, text=True).stdout.strip(),
    )
    prov["host"] = bp.host_facts(",".join(str(c) for c in PINS))
    cells = []
    i = 0
    for rnd in range(6):
        for arm in ("N", "N", "S"):
            cpu = PINS[i % len(PINS)]
            tag = f"{arm}_{rnd}_{i}"
            ctl, ack = f"{out}/ctl_{tag}", f"{out}/ack_{tag}"
            for f in (ctl, ack):
                if os.path.exists(f):
                    os.unlink(f)
                os.mkfifo(f)
            start = bp.begin_cell(prov, f"cell:{arm}:{tag}")
            env = dict(os.environ, LD_LIBRARY_PATH=libs[arm])
            cmd = ["taskset", "-c", str(cpu), "perf", "record", "-q", "-D", "-1",
                   "--control", f"fifo:{ctl},{ack}", "-c", str(PERIOD)]
            for e in EVENTS:
                cmd += ["-e", e]
            cmd += ["-o", f"{out}/{tag}.data", "--", probe, shape, "4", ctl, ack]
            with open(f"{out}/{tag}.log", "w") as log:
                rc = subprocess.run(cmd, env=env, stdout=log, stderr=subprocess.STDOUT).returncode
            load = bp.end_cell(start)
            for f in (ctl, ack):
                os.unlink(f)
            if rc != 0:
                sys.exit(f"STOP: {tag} exited {rc}")
            cells.append({"arm": arm, "tag": tag, "cpu": cpu, "load": load})
            i += 1
    bp.add_load(prov, "end")
    with open(f"{out}/provenance.json", "w") as f:
        json.dump({"provenance": prov, "cells": cells}, f, indent=1)


if __name__ == "__main__":
    main()
