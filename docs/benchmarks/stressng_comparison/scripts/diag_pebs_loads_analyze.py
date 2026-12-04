#!/usr/bin/env python3
"""Read the PEBS load sample of the 4 Mi deletes (#1679).

README.md, "Diagnostic: which loads miss on the 4 Mi deletes". Two steps:

  diag_pebs_loads_analyze.py table <out_dir> <measured_lib> [<debug_lib>]
      Per process and pass, from `perf script`, write <out_dir>/samples.json:
      every N sample's library offset by event, process and pass, and S's
      sample totals. Then print N's sampled addresses ranked by l1_miss on
      passes 1-3, each with its instruction (objdump of the measured file)
      and, when the debug build's .text is byte-identical, its source line.
      S's addresses are never resolved.

  diag_pebs_loads_analyze.py read <out_dir> <classes.json>
      <classes.json> maps a hex library offset to one of CLASSES. Prints the
      per-class misses per delete and the reading rule's R per process.

Rates are samples x PERIOD / DELETES per pass.
"""
import json
import os
import re
import statistics
import subprocess
import sys

PERIOD = 1009
DELETES = 4194304
PASS_GAP_NS = 50_000_000
CLASSES = [
    "branchb_line1",
    "branchb_bitmap",
    "edge_tag",
    "branchu_scan",
    "branchu_count",
    "memcpy",
    "allocator",
    "other",
]
EVENTS = {"mem_load_retired.l1_miss": "l1_miss", "mem_load_retired.fb_hit": "fb_hit"}


def sh(cmd):
    return subprocess.run(cmd, check=True, capture_output=True, text=True).stdout


def symbols(lib):
    """Function symbol -> address in `lib`, from its symbol table."""
    out = {}
    for line in sh(["nm", "--defined-only", lib]).splitlines():
        parts = line.split(maxsplit=2)
        if len(parts) == 3 and parts[1] in "tTwW":
            out.setdefault(parts[2], int(parts[0], 16))
    return out


def text_bytes(lib):
    tmp = lib + ".text.bin"
    subprocess.run(["objcopy", "-O", "binary", "--only-section=.text", lib, tmp], check=True)
    with open(tmp, "rb") as f:
        data = f.read()
    os.unlink(tmp)
    return data


def split_passes(times):
    """Pass index per sample: a new pass starts after a gap > PASS_GAP_NS."""
    order = sorted(range(len(times)), key=lambda i: times[i])
    idx = [0] * len(times)
    p = 0
    for k, i in enumerate(order):
        if k and times[i] - times[order[k - 1]] > PASS_GAP_NS:
            p += 1
        idx[i] = p
    return idx


def read_process(path, lib_name, syms):
    """Samples of one perf.data: (event, pass, offset or None)."""
    raw = sh(["perf", "script", "-i", path, "-F", "time,event,ip,sym,symoff,dso", "--ns"])
    rows = []
    for line in raw.splitlines():
        m = re.match(r"\s*(\d+)\.(\d+):\s+(?:\d+\s+)?(\S+?):?\s+([0-9a-f]+)\s+(.*)\((\S+)\)\s*$", line)
        if not m:
            continue
        t = int(m.group(1)) * 1_000_000_000 + int(m.group(2))
        ev = m.group(3).split("/")[1] if "/" in m.group(3) else m.group(3)
        ev = EVENTS.get(ev.rstrip(":"), ev)
        symoff = m.group(5).strip()
        dso = m.group(6)
        off = None
        if os.path.basename(dso).startswith(lib_name):
            sm = re.match(r"(.+)\+0x([0-9a-f]+)$", symoff)
            if sm and sm.group(1) in syms:
                off = syms[sm.group(1)] + int(sm.group(2), 16)
        rows.append((t, ev, off, os.path.basename(dso)))
    passes = split_passes([r[0] for r in rows])
    return [(ev, passes[i], off, dso) for i, (_, ev, off, dso) in enumerate(rows)]


def table(out_dir, lib, debug_lib=None):
    syms = symbols(lib)
    lib_name = os.path.basename(lib).split(".so")[0]
    data = {"N": {}, "S": {}}
    for name in sorted(os.listdir(out_dir)):
        if not name.endswith(".data"):
            continue
        arm = name[0]
        rows = read_process(os.path.join(out_dir, name), lib_name, syms if arm == "N" else {})
        npass = 1 + max((r[1] for r in rows), default=-1)
        if arm == "S":
            data["S"][name] = {
                "passes": npass,
                "totals": {
                    ev: [sum(1 for r in rows if r[0] == ev and r[1] == p) for p in range(npass)]
                    for ev in EVENTS.values()
                },
            }
        else:
            data["N"][name] = {
                "passes": npass,
                "samples": [[ev, p, off, dso] for ev, p, off, dso in rows],
            }
    with open(os.path.join(out_dir, "samples.json"), "w") as f:
        json.dump(data, f)
    same = debug_lib is not None and text_bytes(lib) == text_bytes(debug_lib)
    print(f"debug build .text identical: {same}")
    counts = {}
    total = 0
    load_like = 0
    for proc in data["N"].values():
        for ev, p, off, dso in proc["samples"]:
            if ev != "l1_miss" or p == 0:
                continue
            total += 1
            key = f"{off:x}" if off is not None else f"[{dso}]"
            counts[key] = counts.get(key, 0) + 1
    dis = sh(["objdump", "-d", "--no-show-raw-insn", lib])
    insn = {}
    for line in dis.splitlines():
        m = re.match(r"\s*([0-9a-f]+):\s+(.*)$", line)
        if m:
            insn[m.group(1).lstrip("0") or "0"] = m.group(2).strip()
    for key, c in sorted(counts.items(), key=lambda kv: -kv[1])[:60]:
        ins = insn.get(key.lstrip("0"), "")
        if ins and "(" in ins:
            load_like += c
        src = ""
        if same and not key.startswith("["):
            src = sh(["addr2line", "-f", "-C", "-i", "-e", debug_lib, "0x" + key]).replace("\n", " | ")
        print(f"{key:>10} {c:7d} {c * PERIOD / DELETES / max(1, 3 * len(data['N'])):.4f}/del  {ins:<48} {src}")
    print(f"l1_miss samples on passes 1-3: {total}; top-60 share with a memory operand: {load_like / max(1, total):.3f}")


def read(out_dir, classes_path):
    with open(os.path.join(out_dir, "samples.json")) as f:
        data = json.load(f)
    with open(classes_path) as f:
        cmap = json.load(f)
    r_vals = []
    agg = {g: {c: {"l1_miss": 0, "fb_hit": 0} for c in CLASSES} for g in ("pass0", "pass1_3")}
    for name, proc in sorted(data["N"].items()):
        line1 = 0
        for ev, p, off, dso in proc["samples"]:
            key = f"{off:x}" if off is not None else f"[{dso}]"
            cls = cmap.get(key, "other")
            g = "pass0" if p == 0 else "pass1_3"
            if ev in ("l1_miss", "fb_hit"):
                agg[g][cls][ev] += 1
            if ev == "l1_miss" and p > 0 and cls == "branchb_line1":
                line1 += 1
        r = line1 * PERIOD / DELETES / max(1, proc["passes"] - 1)
        r_vals.append(r)
        print(f"{name}: passes {proc['passes']} R {r:.4f}")
    n = len(data["N"])
    for g, per in (("pass0", 1), ("pass1_3", 3)):
        print(f"\n{g} per delete (N, {n} processes):")
        for c in CLASSES:
            v = agg[g][c]
            print(f"  {c:<15} l1_miss {v['l1_miss'] * PERIOD / DELETES / (n * per):.4f}"
                  f"  fb_hit {v['fb_hit'] * PERIOD / DELETES / (n * per):.4f}")
    for arm in ("S",):
        for name, proc in sorted(data[arm].items()):
            tot = proc["totals"]["l1_miss"]
            print(f"{name}: l1_miss per delete by pass "
                  + " ".join(f"{x * PERIOD / DELETES:.3f}" for x in tot))
    med = statistics.median(r_vals) if r_vals else float("nan")
    verdict = "GO" if med >= 0.50 else ("STOP" if med < 0.25 else "BETWEEN")
    print(f"\nmedian R over {len(r_vals)} N processes: {med:.4f} -> {verdict}")


if __name__ == "__main__":
    if len(sys.argv) >= 4 and sys.argv[1] == "table":
        table(sys.argv[2], sys.argv[3], sys.argv[4] if len(sys.argv) > 4 else None)
    elif len(sys.argv) == 4 and sys.argv[1] == "read":
        read(sys.argv[2], sys.argv[3])
    else:
        sys.exit(__doc__)
