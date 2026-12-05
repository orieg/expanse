#!/usr/bin/env python3
"""
Generates docs/benchmarks/dns_names/README.md from the committed
results/baseline_*.json artifacts of the suite's two dispatches.

Every number, verdict and label is derived from the artifacts (AGENTS.md
section 8.2): the verdicts apply the rules pre-registered in METHODOLOGY.md
sections 4 to 6 as amended by A1, and nothing below is a stamped constant
about a result. With no artifact, or with one dispatch only, the page says so
and every timing verdict that needs two dispatches reads INTERMEDIATE.

    python3 docs/benchmarks/dns_names/scripts/generate_readme.py [--check]

`--check` exits non-zero if README.md differs from what the artifacts produce.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

BASE = Path(__file__).resolve().parent.parent
RESULTS = BASE / "results"
README_PATH = BASE / "README.md"
sys.path.insert(0, str(Path(__file__).resolve().parent))
import run_all  # noqa: E402  (the runner's own pairing: per-round ratio, BCa on the logs)
ISSUE = "[#1800](https://github.com/orieg/expanse/issues/1800)"

RUNS = ("", "_run2")
EVAL_N = (100_000, 1_000_000)
ORDERS = ("sorted", "shuffled")
#: `dns_get_a2` is `dns_get` with the pre-encoded arm of METHODOLOGY amendment
#: A2: its own artifacts, read for A2's rows only. G1 to G3 read `dns_get`.
FILES = {"dns_get": "get", "dns_get_a2": "get_a2", "dns_predecessor": "predecessor",
         "dns_closest_encloser": "closest_encloser",
         "dns_predecessor_concurrent": "concurrent_readers", "dns_memory": "memory"}
#: Amendment A3: the C qp-trie arm's artifacts, read for A3's rows only.
C_FILES = {"dns_c_get": "c_get", "dns_c_predecessor": "c_predecessor",
           "dns_c_closest_encloser": "c_closest_encloser", "dns_c_memory": "c_memory"}
#: Amendment A4: the same binaries with BIND 9's qp-trie, on their own artifacts.
B_FILES = {wid: stem.replace("c_", "c_bind_", 1) for wid, stem in C_FILES.items()}
#: Amendment A5: the `expanse_dns` arm, read in the BIND build's timed binaries.
D_FILES = {wid: stem.replace("c_", "c_dns_", 1) for wid, stem in C_FILES.items()
           if wid != "dns_c_memory"}
#: Amendment A6: the same arms, every probe set read from one buffer.
E_FILES = {wid: stem.replace("c_dns_", "c_dns_a6_", 1) for wid, stem in D_FILES.items()}
#: Amendment A7: A6's harness, the map's key assembled in whole words.
F_FILES = {wid: stem.replace("c_dns_", "c_dns_a7_", 1) for wid, stem in D_FILES.items()}
#: Amendment A9: the map on a trie of its own; its dispatch runs the census too.
G_FILES = {wid: stem.replace("c_dns_", "c_dns_a9_", 1) for wid, stem in D_FILES.items()}
G_MEM = "c_dns_a9_memory"
#: Amendment A10: a predecessor lookup that returns the name, and a leaf search by word.
H_FILES = {wid: stem.replace("c_dns_", "c_dns_a10_", 1) for wid, stem in D_FILES.items()}
H_MEM = "c_dns_a10_memory"
NAME = run_all.DNS_NAME
#: A10's L1: the dev-box Callgrind replica of `dnsmap_predecessor`, base and change.
L1_FILE = "callgrind_a10_leaf_search.json"
#: Amendment A11: `shrink_to_fit` on the DNS name map; only the census is read.
I_MEM = "c_dns_a11_memory"
SHRUNK = "expanse_dns_shrunk"
#: A9's J2, as pre-registered: `mem_used(expanse_direct) - mem_used(expanse_dns)`, in bytes.
J2_DIFF = {1_000: 21_904, 10_000: 221_296, 100_000: 2_169_984, 1_000_000: 21_804_384}
DNS = run_all.DNS
KNOT = run_all.KNOT
BIND = run_all.BIND
BIG = (1_000_000,)


#: A pair with no prediction that the runner does not publish: the control arm
#: against `qp_trie`. Formed here from the cells' own `rounds_raw`, by the
#: runner's pairing, so the escape pass can be separated from the engine.
DERIVED_PAIR = ("expanse_direct", "qp_trie")
DERIVED_NAME = "expanse_direct_over_qp_trie"


def load(stem: str, results: Path) -> list[dict | None]:
    """The artifact of each dispatch, `None` where it is not committed."""
    out = []
    for suffix in RUNS:
        path = results / f"baseline_{stem}{suffix}.json"
        art = json.loads(path.read_text(encoding="utf-8")) if path.is_file() else None
        for cell in (art or {}).get("cells", []):
            arms = {r["arm"] for r in cell["rounds_raw"]}
            if set(DERIVED_PAIR) <= arms:
                num, den = (run_all.by_round(cell["rounds_raw"], a, "ns_per_op")
                            for a in DERIVED_PAIR)
                cell["ratios"][DERIVED_NAME] = run_all.paired(num, den, DERIVED_NAME, True)
        out.append(art)
    return out


def n_fmt(n: int) -> str:
    return f"{n:,}"


def iv_fmt(iv: dict | None) -> str:
    if iv is None:
        return "not run"
    if iv.get("ci_lower") is None:
        return f"{iv['point']:.3f} (no interval)"
    tag = "" if iv["ci_method"] == "bca" else f" ({iv['ci_method']})"
    return f"{iv['point']:.3f} [{iv['ci_lower']:.3f}, {iv['ci_upper']:.3f}]{tag}"


def side(iv: dict, threshold: float = 1.0) -> str:
    """Where an interval lies against `threshold`: `below`, `above` or `spans`."""
    if iv.get("ci_lower") is None:
        return "spans"
    if iv["ci_upper"] < threshold:
        return "below"
    if iv["ci_lower"] > threshold:
        return "above"
    return "spans"


def cell_verdict(ivs: list[dict | None], predicted: str, threshold: float = 1.0) -> str:
    """METHODOLOGY section 4's label for one cell from its two dispatches."""
    if any(iv is None for iv in ivs):
        return "INTERMEDIATE"
    sides = [side(iv, threshold) for iv in ivs]
    if "spans" in sides:
        return "BOUNDARY_RESULT"
    if all(s == predicted for s in sides):
        return "PASS"
    if all(s != predicted for s in sides):
        return "REFUTED"
    return "INTERMEDIATE"


def unpredicted_label(ivs: list[dict | None]) -> str:
    """A cell with no prediction: a loss only when wholly above 1.0 in every dispatch run."""
    have = [iv for iv in ivs if iv is not None]
    sides = {side(iv) for iv in have}
    if sides == {"above"}:
        return "UNPREDICTED_LOSS" if len(have) == len(ivs) else "above 1.0 (one dispatch)"
    if sides == {"below"}:
        return "below 1.0" if len(have) == len(ivs) else "below 1.0 (one dispatch)"
    return "spans 1.0 or the dispatches differ"


def overall(verdicts: list[str]) -> str:
    """PASS only if every cell is (section 4); otherwise the labels present, worst first."""
    kinds = set(verdicts)
    if kinds == {"PASS"}:
        return "PASS"
    for label in ("REFUTED", "INTERMEDIATE", "BOUNDARY_RESULT"):
        if kinds == {label}:
            return label
    return "not PASS"


def breakdown(verdicts: list[str]) -> str:
    return ", ".join(f"{v} {verdicts.count(v)}" for v in sorted(set(verdicts)))


def cells_of(art: dict | None) -> dict:
    if art is None:
        return {}
    return {(c["population"], c["order"], c["probe_class"]): c for c in art["cells"]}


def keys_of(arts: list[dict | None]) -> list[tuple]:
    seen: dict[tuple, None] = {}
    for a in arts:
        for k in cells_of(a):
            seen.setdefault(k)
    return list(seen)


def ratio(arts: list[dict | None], key: tuple, name: str) -> list[dict | None]:
    out = []
    for a in arts:
        cell = cells_of(a).get(key)
        out.append(cell["ratios"].get(name) if cell else None)
    return out


def timing_prediction(arts, name: str, predicted: str, pops=EVAL_N,
                      wid: str = "", threshold: float = 1.0) -> tuple[list[str], list[str]]:
    """Per-cell verdicts of one timing prediction, and one line per non-PASS cell."""
    where = f"`{wid}` " if wid else ""
    verdicts, notes = [], []
    for key in keys_of(arts):
        if key[0] not in pops:
            continue
        ivs = ratio(arts, key, name)
        v = cell_verdict(ivs, predicted, threshold)
        verdicts.append(v)
        if v != "PASS":
            notes.append(f"{where}`{name}` n = {n_fmt(key[0])}, {key[1]}, `{key[2]}`: {v} "
                         f"({'; '.join(iv_fmt(iv) for iv in ivs)})")
    return verdicts, notes


def memory_rows(art: dict | None) -> dict:
    if art is None:
        return {}
    return {(r["population"], r["order"], r["arm"]): r for r in art["memory"]}


def exact_prediction(arts, check) -> list[str]:
    """PASS / REFUTED per cell and dispatch for an exact prediction; `check(rows, derived)`
    yields `(holds, ...)` per cell."""
    verdicts = []
    present = [a for a in arts if a is not None]
    if not present:
        return []
    per_cell: dict = {}
    for a in present:
        derived = {d["population"]: d for d in a.get("derived", {}).get("bounds", [])}
        for cell, holds in check(memory_rows(a), derived):
            per_cell.setdefault(cell, []).append(holds)
    for holds in per_cell.values():
        if len(holds) < len(arts):
            verdicts.append("INTERMEDIATE")
        else:
            verdicts.append("PASS" if all(holds) else ("REFUTED" if not any(holds) else "INTERMEDIATE"))
    return verdicts


def check_e1(rows, derived):
    for n in EVAL_N:
        for order in ORDERS:
            for arm in ("expanse_direct", "expanse_ordered"):
                r, d = rows.get((n, order, arm)), derived.get(n, {}).get(arm)
                if r is None or d is None:
                    continue
                yield (n, order, arm), (r["str_nodes"] == d["shells"]
                                         and r["suffix_leaves"] == d["suffixes"]
                                         and r["mem_used"] >= d["mem_used_lower_bound"])


def check_bytes(a: str, b: str, field: str, orders=ORDERS):
    def check(rows, _derived):
        for n in EVAL_N:
            for order in orders:
                x, y = rows.get((n, order, a)), rows.get((n, order, b))
                if x is None or y is None:
                    continue
                yield (n, order), x[field] < y[field]
    return check


def check_bytes_at(a: str, b: str, pops: tuple):
    """`a` holds fewer requested bytes than `b`, per (n, order) at `pops`."""
    def check(rows, _derived):
        for n in pops:
            for order in ORDERS:
                x, y = rows.get((n, order, a)), rows.get((n, order, b))
                if x is None or y is None:
                    continue
                yield (n, order), x["requested_bytes"] < y["requested_bytes"]
    return check


def check_j2(rows, _derived):
    for n, want in J2_DIFF.items():
        for order in ORDERS:
            x, y = rows.get((n, order, "expanse_direct")), rows.get((n, order, DNS))
            if x is None or y is None:
                continue
            yield (n, order), x["mem_used"] - y["mem_used"] == want


def check_j3(rows, _derived):
    for n in EVAL_N:
        for order in ORDERS:
            for twin in (KNOT, BIND):
                x, y = rows.get((n, order, DNS)), rows.get((n, order, twin))
                if x is None or y is None:
                    continue
                yield (n, order, twin), x["requested_bytes"] < y["requested_bytes"]


def check_s1(rows, _derived):
    for (n, order, arm), r in rows.items():
        if arm == SHRUNK and (n, order, DNS) in rows:
            yield (n, order), r["mem_used"] == rows[(n, order, DNS)]["mem_used"]


def check_s_below(twin: str, pops: tuple | None, lower: bool = True):
    """`expanse_dns_shrunk` requests fewer bytes than `twin` (or more, for a predicted loss)."""
    def check(rows, _derived):
        for (n, order, arm), r in rows.items():
            if arm != SHRUNK or (pops is not None and n not in pops) or (n, order, twin) not in rows:
                continue
            x, y = r["requested_bytes"], rows[(n, order, twin)]["requested_bytes"]
            yield (n, order), (x < y) if lower else (y < x)
    return check


def a11_section(i_mem, V: dict) -> list[str]:
    """Amendment A11's section: the DNS name map after `shrink_to_fit`."""
    m = i_mem[0] or i_mem[1]
    if m is None:
        return []
    mr = memory_rows(m)
    same = (i_mem[0] is not None and i_mem[1] is not None
            and i_mem[0]["memory"] == i_mem[1]["memory"])
    arms = (SHRUNK, DNS, KNOT, BIND)
    out = ["## The DNS name map's idle pages given back (A11)", "",
           f"`{SHRUNK}` is the build of `{DNS}` followed by `ExpanseDnsMap::shrink_to_fit()`, "
           "which returns to the system every page of the map's allocator that holds nothing "
           "live and moves nothing (METHODOLOGY.md A11.1). The allocator takes a 4 KiB page "
           "per block size, so a small zone holds pages its blocks do not fill, and some its "
           f"growth only passed through. `{BIND}`'s row is likewise counted after BIND's "
           f"compaction; `{KNOT}` has no such call.", "",
           f"S1 (`mem_used()` unchanged by the call, exact): {V.get('S1')}. "
           f"S2 (fewer requested bytes than `{DNS}` in every cell): {V.get('S2')}. "
           f"S3 (fewer than `{BIND}` at n = 1,000): {V.get('S3')}. "
           f"S4, a predicted loss (`{KNOT}` fewer than `{SHRUNK}` at n = 1,000): {V.get('S4')}; "
           "a PASS there is a loss, and closing it is a change to the engine's allocator that "
           "this amendment does not make.", "",
           f"Workload `dns_c_memory` {measured_tag(i_mem)}. Requested bytes per name, exact "
           "counts with no interval. "
           + ("The two dispatches' counts are identical." if same else
              "One dispatch is committed." if None in i_mem else
              "THE TWO DISPATCHES' COUNTS DIFFER; the table shows dispatch 1."), "",
           "| n | order | " + " | ".join(f"`{a}`" for a in arms) + " | bytes given back |",
           "|" + "---|" * (len(arms) + 3)]
    pops = sorted({k[0] for k in mr})
    for n in pops:
        for order in ORDERS:
            cells = [f"{mr[(n, order, a)]['requested_bytes'] / n:.2f}" for a in arms]
            back = mr[(n, order, DNS)]["requested_bytes"] - mr[(n, order, SHRUNK)]["requested_bytes"]
            out.append(f"| {n_fmt(n)} | {order} | " + " | ".join(cells) + f" | {back:,} |")
    out.append("")
    for n in pops:
        for order in ORDERS:
            for twin in (KNOT, BIND):
                if n == 1_000:
                    continue
                x, y = mr[(n, order, SHRUNK)]["requested_bytes"], mr[(n, order, twin)]["requested_bytes"]
                out.append(f"- `dns_c_memory` `{SHRUNK}` against `{twin}`, n = {n_fmt(n)}, {order} "
                           f"(no prediction): {'fewer' if x < y else 'more'} requested bytes, "
                           f"{x / n:.2f} against {y / n:.2f} B/name")
    out.append("")
    return out


def scaling(arts, arm: str, readers: int) -> list[dict | None]:
    out = []
    for a in arts:
        cell = None if a is None else next(
            (c for c in a["throughput"] if c["arm"] == arm and c["readers"] == readers), None)
        out.append(cell["scaling"] if cell else None)
    return out


def provenance(arts_by_stem: dict, stem: str = "*") -> list[str]:
    lines = []
    for i, suffix in enumerate(RUNS):
        arts = [a[i] for a in arts_by_stem.values() if a[i] is not None]
        label = f"Dispatch {i + 1}"
        if not arts:
            lines.append(f"- {label}: not committed.")
            continue
        p = arts[0]["provenance"]
        windows = [w["load"] for a in arts for w in a["provenance"].get("windows", [])]
        foreign = [w["foreign_busy_cpus"] for w in windows
                   if isinstance(w.get("foreign_busy_cpus"), (int, float))]
        host = p.get("host_description") or p["host"].get("cpu_model") or "host not described"
        load = (f"{len(windows)} load windows, one per harness process; largest busy-CPU figure "
                f"from outside the run {max(foreign):.2f} core-equivalents"
                if foreign else "no load window was measured")
        commits = sorted({a["provenance"]["commit"] for a in arts})
        lines.append(f"- {label} (`baseline_{stem}{suffix}.json`): {host}; core pin `{p.get('core_pin')}`; "
                     f"governor `{p['host'].get('scaling_governor')}`; commit "
                     f"{', '.join(f'`{c}`' for c in commits)}; run {p.get('run_id') or 'not recorded'}; "
                     f"{load}.")
    return lines


def measured_tag(arts: list[dict | None]) -> str:
    """The provenance tag of a table: host and commit of the dispatches it draws on."""
    have = [a for a in arts if a is not None]
    if not have:
        return "(unmeasured)"
    p = have[0]["provenance"]
    host = p.get("host_description") or p["host"].get("cpu_model") or "host not described"
    commits = sorted({a["provenance"]["commit"] for a in have})
    return f"(measured: {host}, {', '.join(commits)})"


def timing_table(arts, workload: str, arms: tuple, pairs: tuple) -> list[str]:
    lines = [f"Workload `{workload}` {measured_tag(arts)}. Arm columns are median ns per "
             f"operation in dispatch 1; a ratio is the first arm's time over the second's, "
             f"geometric mean of the per-round ratios with its BCa 95% interval, dispatch 1 "
             f"then dispatch 2. Below 1.0 the first arm is faster.", ""]
    head = ["n", "order", "probes"] + [f"`{a}`" for a in arms] + [f"`{p}`" for p in pairs]
    lines += ["| " + " | ".join(head) + " |", "|" + "---|" * len(head)]
    for key in keys_of(arts):
        cell = cells_of(arts[0]).get(key) or cells_of(arts[1]).get(key)
        row = [n_fmt(key[0]), key[1], f"`{key[2]}`"]
        row += [f"{cell['ns_per_op'][a]:.1f}" for a in arms]
        row += [" · ".join(iv_fmt(iv) for iv in ratio(arts, key, p)) for p in pairs]
        lines.append("| " + " | ".join(row) + " |")
    return lines


def remeasured(first: dict, before: str, *runs: str) -> str:
    """The correction a re-measured section carries beside its figures (AGENTS.md §8.7)."""
    now = first["provenance"]["commit"]
    return (f"**Correction.** The figures in this section were measured at `{now}`, after "
            f"`KnotTrie::get_leq`, the call behind every `{KNOT}` predecessor and closest-encloser "
            "lookup, gained a check of the pointer Knot returns before reading through it. They "
            f"replace the figures measured at `{before}` ({', '.join(runs)}), whose artifacts "
            "remain in the branch history; the two sets are not mixed in any table.")


def c_section(C: dict, PRE: str) -> list[str]:
    """Amendment A3's section: tables and unpredicted cells against Knot DNS's qp-trie."""
    c_get, c_pred, c_enc, c_mem = (C[w] for w in C_FILES)
    over = lambda arm: f"{arm}_over_{KNOT}"  # noqa: E731
    first = next(a for arts in C.values() for a in arts if a is not None)
    facts = first["provenance"].get("c_arms", {}).get(KNOT, {})
    twin = next((t for t in first.get("twins", []) if t.startswith("Knot")),
                facts.get("describe", "version not recorded"))
    out = ["## Against Knot DNS's qp-trie (A3)", "",
           f"`{KNOT}` is the qp-trie Knot DNS keeps a zone's names in, compiled unmodified from "
           f"the pinned submodule `third_party/knot` ({twin}, "
           f"`{facts.get('cflags', 'flags not recorded')}`, {facts.get('cc', 'compiler not recorded')}) "
           "and called through the C ABI, one call per lookup with no cross-language inlining "
           "(METHODOLOGY.md A3). These are separate runs in a separate crate, "
           "`crates/expanse-dns-bench`, and no table above is drawn from them. Every ratio in this "
           f"section is an arm's time over `{KNOT}`'s unless it names another pair: below 1.0 "
           f"the arm is faster than `{KNOT}`. The comparison is with this one index as built "
           "here, on synthetic names; it is not a comparison with Knot DNS as a server.", "",
           remeasured(first, "3fb37af8",
                      "https://github.com/orieg/expanse/actions/runs/46193156776",
                      "https://github.com/orieg/expanse/actions/runs/46196035906"), ""]
    out += provenance(C, "c_*") + [""]

    def unpredicted(arts, wid, names_for):
        lines = []
        for key in keys_of(arts):
            if key[0] not in EVAL_N:
                continue
            for name in names_for(key):
                ivs = ratio(arts, key, name)
                label = unpredicted_label(ivs)
                if not name.startswith("expanse_"):
                    # Twin against twin: above 1.0 is not a loss of the subject's.
                    label = label.replace("UNPREDICTED_LOSS", "above 1.0")
                lines.append(f"- `{wid}` `{name}` n = {n_fmt(key[0])}, {key[1]}, `{key[2]}` "
                             f"(no prediction): {label} "
                             f"({'; '.join(iv_fmt(iv) for iv in ivs)})")
        return lines

    out += ["### Exact lookup, 50% hit", ""]
    get_arms = ("expanse_ordered", PRE, "expanse_direct", "qp_trie", KNOT)
    out += timing_table(c_get, "dns_c_get", get_arms,
                        tuple(over(a) for a in get_arms[:-1])) + [""]
    out += unpredicted(c_get, "dns_c_get", lambda key: (over("qp_trie"),) + (
        () if key[0] == 1_000_000 else tuple(over(a) for a in get_arms[:3]))) + [""]

    out += ["### Predecessor of an absent name", "",
            f"`{KNOT}`'s call returns the value and not the key; the arm reads the key from the "
            "harness's table of names through the index it stored, where the Expanse arms "
            "rebuild the key bytes and `btreemap` returns a borrowed key.", ""]
    pred_arms = ("expanse_ordered", "expanse_direct", "btreemap", KNOT)
    out += timing_table(c_pred, "dns_c_predecessor", pred_arms,
                        tuple(over(a) for a in pred_arms[:-1])) + [""]
    out += unpredicted(c_pred, "dns_c_predecessor", lambda key: (
        over("expanse_direct"), over("btreemap")) + (
        () if key[0] == 1_000_000 else (over("expanse_ordered"),))) + [""]

    out += ["### Closest encloser", "",
            "One operation is a whole probe: k + 1 exact lookups, k uniform in 1..=3.", ""]
    enc_arms = ("expanse_ordered", "expanse_direct", "qp_trie", KNOT)
    out += timing_table(c_enc, "dns_c_closest_encloser", enc_arms,
                        tuple(over(a) for a in enc_arms[:-1])) + [""]
    out += unpredicted(c_enc, "dns_c_closest_encloser",
                       lambda key: (over("expanse_direct"), over("qp_trie"))) + [""]

    m = c_mem[0] or c_mem[1]
    if m is not None:
        mr = memory_rows(m)
        same = (c_mem[0] is not None and c_mem[1] is not None
                and c_mem[0]["memory"] == c_mem[1]["memory"])
        arms = ("expanse_ordered", "expanse_direct", "btreemap", "qp_trie", KNOT)
        out += ["### Live heap after the build", "",
                f"Workload `dns_c_memory` {measured_tag(c_mem)}. Requested bytes per name of "
                f"everything the build left live (exact counts, no interval), then the live "
                f"allocations of `{KNOT}` and `expanse_ordered`. `{KNOT}`'s bytes are the sizes "
                f"it asked its allocator for; the counters returned to zero after the trie was "
                f"freed, or the run would have failed. "
                + ("The two dispatches' counts are identical." if same else
                   "One dispatch is committed." if None in c_mem else
                   "THE TWO DISPATCHES' COUNTS DIFFER; the table shows dispatch 1."), "",
                "| n | order | " + " | ".join(f"`{a}`" for a in arms)
                + f" | `{KNOT}` allocations | `expanse_ordered` allocations |",
                "|" + "---|" * (len(arms) + 4)]
        for n in sorted({k[0] for k in mr}):
            for order in ORDERS:
                cells = [f"{mr[(n, order, a)]['requested_bytes'] / n:.2f}" for a in arms]
                out.append(f"| {n_fmt(n)} | {order} | " + " | ".join(cells)
                           + f" | {mr[(n, order, KNOT)]['allocations']:,} | "
                           f"{mr[(n, order, 'expanse_ordered')]['allocations']:,} |")
        out.append("")
    return out


def b_section(B: dict, PRE: str) -> list[str]:
    """Amendment A4's section: tables and unpredicted cells against BIND 9's qp-trie."""
    b_get, b_pred, b_enc, b_mem = (B[w] for w in B_FILES)
    over = lambda arm, twin=BIND: f"{arm}_over_{twin}"  # noqa: E731
    first = next(a for arts in B.values() for a in arts if a is not None)
    facts = first["provenance"].get("c_arms", {}).get(BIND, {})
    out = ["## Against BIND 9's qp-trie (A4)", "",
           f"`{BIND}` is the qp-trie of BIND {facts.get('version', '(version not recorded)')}, "
           f"reached through its `libdns` (`{facts.get('cflags', 'flags not recorded')}`, "
           f"{facts.get('checks', 'checks not recorded')}; {facts.get('variant', '')}). The "
           "library is built for the run from the release tarball, under the bench crate's "
           "target directory (METHODOLOGY.md A4.1). BIND's trie holds no key bytes: the arm "
           "keeps one name record per leaf and is charged for it. Every lookup is two calls "
           "with no inlining across them. These are separate runs of the A3 binaries built "
           f"with the `bind` feature; no table above is drawn from them. A ratio is an arm's "
           f"time over the named BIND arm's: below 1.0 the arm is faster than BIND's. The "
           "comparison is with this index as built and called here, on synthetic names; it is "
           "not a comparison with BIND as a server, whose query path uses the concurrent "
           "variant of the trie.", "",
           remeasured(first, "b52d860d",
                      "https://github.com/orieg/expanse/actions/runs/46197327039",
                      "https://github.com/orieg/expanse/actions/runs/46201006068"), ""]
    out += provenance(B, "c_bind_*") + [""]

    def unpredicted(arts, wid, names_for):
        lines = []
        for key in keys_of(arts):
            if key[0] not in EVAL_N:
                continue
            for name in names_for(key):
                ivs = ratio(arts, key, name)
                label = unpredicted_label(ivs)
                if not name.startswith("expanse_"):
                    label = label.replace("UNPREDICTED_LOSS", "above 1.0")
                lines.append(f"- `{wid}` `{name}` n = {n_fmt(key[0])}, {key[1]}, `{key[2]}` "
                             f"(no prediction): {label} "
                             f"({'; '.join(iv_fmt(iv) for iv in ivs)})")
        return lines

    out += ["### Exact lookup, 50% hit", "",
            f"`{BIND}` converts the name to a trie key on every call (`dns_qp_getname`); "
            "`bind_qp_keyed` is given the key (`dns_qp_getkey`), as "
            f"`{PRE}` is given its encoded probe.", ""]
    get_arms = ("expanse_ordered", PRE, "expanse_direct", "qp_trie", KNOT, BIND, "bind_qp_keyed")
    get_pairs = (over("expanse_ordered"), over("expanse_direct"), over(KNOT),
                 over(PRE, "bind_qp_keyed"), over("expanse_direct", "bind_qp_keyed"))
    out += timing_table(b_get, "dns_c_get", get_arms, get_pairs) + [""]
    out += unpredicted(b_get, "dns_c_get", lambda key: (
        over(KNOT), over("qp_trie"), over(PRE, "bind_qp_keyed"),
        over("expanse_direct", "bind_qp_keyed")) + (
        () if key[0] == 1_000_000 else (over("expanse_ordered"), over("expanse_direct")))) + [""]

    out += ["### Predecessor of an absent name", ""]
    cells = [c for a in b_pred if a is not None for c in a["cells"]]
    none = sorted({c.get("no_predecessor", 0) for c in cells})
    out += [f"`{BIND}` calls `dns_qp_lookup` with an iterator and reads the leaf it rests on; "
            "the key is read from the harness's table through the index, as for "
            f"`{KNOT}`. A probe below the smallest name has no predecessor, and there BIND's "
            "iterator rests on another leaf, whose value the arm folds where the others fold "
            f"nothing: {none[0]} to {none[-1]} such probes per cell. No prediction was "
            "registered for this operation.", ""]
    pred_arms = ("expanse_ordered", "expanse_direct", "btreemap", KNOT, BIND)
    out += timing_table(b_pred, "dns_c_predecessor", pred_arms,
                        tuple(over(a) for a in pred_arms[:-1])) + [""]
    out += unpredicted(b_pred, "dns_c_predecessor",
                       lambda key: tuple(over(a) for a in pred_arms[:-1])) + [""]

    out += ["### Closest encloser", "",
            f"One operation is a whole probe. `{BIND}` runs the loop every arm runs, k + 1 "
            "exact lookups with k uniform in 1..=3. `bind_qp_lookup` is one `dns_qp_lookup` on "
            "the full name, which returns the closest ancestor itself; it is the only arm with "
            "such a call.", ""]
    enc_arms = ("expanse_ordered", "expanse_direct", "qp_trie", KNOT, BIND, "bind_qp_lookup")
    out += timing_table(b_enc, "dns_c_closest_encloser", enc_arms,
                        (over("expanse_ordered"), over("expanse_ordered", "bind_qp_lookup"),
                         over("expanse_direct", "bind_qp_lookup"),
                         over(KNOT, "bind_qp_lookup"))) + [""]
    out += unpredicted(b_enc, "dns_c_closest_encloser", lambda key: (
        over("expanse_ordered"), over("expanse_direct"), over(KNOT),
        over("expanse_direct", "bind_qp_lookup"), over(KNOT, "bind_qp_lookup"),
        over("qp_trie", "bind_qp_lookup"))) + [""]

    m = b_mem[0] or b_mem[1]
    if m is not None:
        mr = memory_rows(m)
        same = (b_mem[0] is not None and b_mem[1] is not None
                and b_mem[0]["memory"] == b_mem[1]["memory"])
        arms = ("expanse_ordered", "expanse_direct", "btreemap", "qp_trie", KNOT, BIND)
        out += ["### Live heap after the build", "",
                f"Workload `dns_c_memory` {measured_tag(b_mem)}. Requested bytes per name of "
                f"everything the build left live (exact counts, no interval). `{BIND}`'s figure "
                f"is what its memory context holds after the load and the compaction: the "
                f"trie's chunks and metadata, and the name records the arm must keep because "
                f"the trie stores no key. The last column is the figure less those records, the "
                f"trie alone. "
                f"The context held nothing after the free, or the run would have failed. "
                + ("The two dispatches' counts are identical." if same else
                   "One dispatch is committed." if None in b_mem else
                   "THE TWO DISPATCHES' COUNTS DIFFER; the table shows dispatch 1."), "",
                "| n | order | " + " | ".join(f"`{a}`" for a in arms)
                + f" | `{BIND}` trie alone |", "|" + "---|" * (len(arms) + 3)]
        for n in sorted({k[0] for k in mr}):
            for order in ORDERS:
                cells = [f"{mr[(n, order, a)]['requested_bytes'] / n:.2f}" for a in arms]
                out.append(f"| {n_fmt(n)} | {order} | " + " | ".join(cells)
                           + f" | {(mr[(n, order, BIND)]['requested_bytes'] - mr[(n, order, BIND)]['name_record_bytes']) / n:.2f} |")
        out.append("")
    return out


def dns_memory_table(g_mem) -> list[str]:
    """A9's census: the DNS name map beside the string-map form and both tries."""
    m = g_mem[0] or g_mem[1]
    if m is None:
        return []
    mr = memory_rows(m)
    same = (g_mem[0] is not None and g_mem[1] is not None
            and g_mem[0]["memory"] == g_mem[1]["memory"])
    arms = (DNS, "expanse_direct", KNOT, BIND)
    out = ["### Live heap after the build", "",
           f"Workload `dns_c_memory` {measured_tag(g_mem)}. Bytes per name, exact counts with "
           f"no interval: requested bytes of everything the build left live for each arm, and "
           f"`mem_used()` for the two Expanse arms. `{BIND}`'s figure includes the name records "
           f"the arm must keep because the trie stores no key. "
           + ("The two dispatches' counts are identical." if same else
              "One dispatch is committed." if None in g_mem else
              "THE TWO DISPATCHES' COUNTS DIFFER; the table shows dispatch 1."), "",
           "| n | order | " + " | ".join(f"`{a}` requested" for a in arms)
           + f" | `{DNS}` `mem_used()` | `expanse_direct` `mem_used()` |",
           "|" + "---|" * (len(arms) + 4)]
    pops = sorted({k[0] for k in mr})
    for n in pops:
        for order in ORDERS:
            cells = [f"{mr[(n, order, a)]['requested_bytes'] / n:.2f}" for a in arms]
            out.append(f"| {n_fmt(n)} | {order} | " + " | ".join(cells)
                       + f" | {mr[(n, order, DNS)]['mem_used'] / n:.2f}"
                       + f" | {mr[(n, order, 'expanse_direct')]['mem_used'] / n:.2f} |")
    out.append("")
    for n in pops:
        if n in EVAL_N:
            continue
        for order in ORDERS:
            for twin in (KNOT, BIND):
                x, y = mr[(n, order, DNS)]["requested_bytes"], mr[(n, order, twin)]["requested_bytes"]
                out.append(f"- `dns_c_memory` `{DNS}` against `{twin}`, n = {n_fmt(n)}, {order} "
                           f"(no prediction): {'fewer' if x < y else 'more'} requested bytes, "
                           f"{x / n:.2f} against {y / n:.2f} B/name")
    out.append("")
    return out


def a8_section(results: Path) -> list[str]:
    """Amendment A8's record: a narrower suffix-leaf header, measured and rejected."""
    path = results / "a8_suffix_header.json"
    if not path.is_file():
        return []
    d = json.loads(path.read_text(encoding="utf-8"))
    h2, h3, h4 = d["h2"], d["h3"], d["h4"]
    ops = h4["ops"]
    out = ["## A 12-byte suffix-leaf header for the string map (A8): rejected", "",
           "A8 narrowed the string map's suffix-leaf header from 16 bytes to 12 "
           f"(`{d['head']}` against `{d['base']}`) and required H1, H2 and H4 to hold for the "
           "change to be kept (METHODOLOGY.md A8.4). H4 does not hold, and the change is "
           "reverted; the string map's layout is the one every other section measured, except "
           "A9's `expanse_direct` and `expanse_ordered` rows, which were taken with the narrow "
           "header.", "",
           f"- H1 (exact suffix bytes at n = 24 and 2,000): {d['h1']['verdict']}, in the "
           "crate's bounds test at that commit.",
           f"- H2 (exact `mem_used()` drop): {h2['verdict']}, {h2['exact']} of {h2['cells']} "
           f"cells exact, one `dns_memory` run at each commit ({h2['runs'][0]}, "
           f"{h2['runs'][1]}).",
           f"- H3 (requested bytes lower in sixteen cells): {h3['verdict']}, lower in "
           f"{h3['lower']} of {h3['cells']}.",
           f"- H4 (no `strmap_*` arm above +0.1% instructions): {h4['verdict']} "
           f"({h4['run']}). In a {h4['replica']}:"]
    for arm, c in h4["arms"].items():
        out.append(f"  - `{arm}`: {c['base']:,} against {c['head']:,} instructions over "
                   f"{ops:,} operations, {(c['head'] - c['base']) / ops:+.2f} per operation "
                   f"({100 * (c['head'] - c['base']) / c['base']:+.2f}%).")
    out += [f"- Attribution of the lookup arms: {h4['attribution']}. One instruction on a "
            "lookup of about 350 is already past the bound, so no form of the narrow field "
            "was found that meets it.", ""]
    return out


def a12_section(results: Path) -> list[str]:
    """Amendments A12 and A13: smaller slab pages for a small allocator, counted and rejected."""
    path = results / "a12_small_pages.json"
    if not path.is_file():
        return []
    d = json.loads(path.read_text(encoding="utf-8"))
    counts, bound, held = d["counts"], d["bound"], d["held_bytes_1000"]
    knot = d["knot_qp_bytes_1000"]

    def pct(arm: str, build: str, ref: str = "base") -> float:
        return 100 * (counts[arm][build] - counts[arm][ref]) / counts[arm][ref]

    def tally(build: str, ref: str = "base") -> tuple[int, int, str, float, int]:
        moves = {arm: pct(arm, build, ref) for arm in counts}
        worst = max(moves, key=moves.get)
        return (sum(m > bound["arms_above_pct"] for m in moves.values()),
                sum(m > bound["max_rise_pct"] for m in moves.values()),
                worst, moves[worst], sum(m < -bound["arms_above_pct"] for m in moves.values()))

    def span(row: dict) -> str:
        lo, hi = row["shuffled"]
        return f"{row['sorted']:,} | {lo:,} to {hi:,}"

    def name(arm: str) -> str:
        return arm.removeprefix("cost::").split(":")[0].replace(" ", "/")

    labels = (("v12", "A12, page size chosen inside the inlined allocation body"),
              ("v13", "A12 and A13"),
              ("v14", "A12 and A13, the carve in a cold out-of-line function"),
              ("v14c", "the same code as the row above with every page 4,096 bytes"))
    small = next(a for a in counts if a.startswith("cost::map_small_tree"))
    out = ["## Smaller slab pages for a small allocator (A12, A13): rejected", "",
           "A12 had the engine's allocator carve 512-byte pages (1,024 for blocks over 144 "
           "bytes) while it held under 65,536 live bytes, and A13 had the DNS trie's leaf blocks "
           "of one accounted size share one size class (METHODOLOGY.md A12, A13). Neither is in "
           f"the engine. The candidate is `results/{d['candidate']['patch']}`, three diffs that "
           f"apply to `{d['candidate']['applies_to']}`; the counts are "
           "`results/a12_small_pages.json`. The `dns_memory` dispatches M1 to M4, N1 and N3 "
           "are registered on were not run, so those have no verdict.", "",
           f"- M5 and N4 (no arm of the `instructions` bench above +{bound['max_rise_pct']}%, "
           f"at most {bound['arms_allowed_above']} above +{bound['arms_above_pct']}%): REFUTED "
           f"in each build counted, in a {d['replica']} over {len(counts)} arms against "
           f"`{d['base']}`. The pull request's own job was not run.", "",
           "| Build | Arms above +0.1% | Arms above +0.5% | Largest rise | Arms below -0.1% |",
           "|---|---:|---:|---|---:|"]
    for build, label in labels:
        a, b, worst, rise, below = tally(build)
        out.append(f"| {label} | {a} | {b} | `{name(worst)}` {rise:+.2f}% | {below} |")
    a, b, worst, rise, _ = tally("v14", "v14c")
    out += ["",
            f"- Page size alone, the third row against the fourth: {a} arms above "
            f"+{bound['arms_above_pct']}% and {b} above +{bound['max_rise_pct']}%, the largest "
            f"`{name(worst)}` {rise:+.2f}%. So the bound is not met by the smaller pages "
            "whatever the shape of the code around them.",
            "- The fourth row changes no page size and still moves arms in both directions. It "
            "is not a clean control: beside the out-of-line carve it carries the page-size "
            "field in the page header, the wider entries `release_free` sorts, A13, a carve "
            "whose block size and block count are run-time values, and no second fill of the "
            "first block. Which of these moves which arm is unmeasured; no per-function profile "
            "or disassembly was taken.",
            f"- `{name(small)}` is the one arm whose fall is specific to the smaller pages: "
            f"{pct(small, 'v12'):+.2f}% with them and {pct(small, 'v14c'):+.2f}% in the fourth "
            f"row. A 512-byte first page per class was tried before and also broke a "
            f"pre-registered bound ({d['prior']}).",
            "- A13 by itself costs nothing counted: against the first row the second moves "
            f"{sum(counts[a]['v13'] != counts[a]['v12'] for a in counts)} arms, the largest by "
            f"{max(pct(a, 'v13', 'v12') for a in counts):+.3f}%. Its effect on held bytes "
            "without A12 was not counted.", "",
            f"Held bytes of the DNS map at n = 1,000 against `knot_qp`'s {knot:,}, "
            f"{held['source']} (workload: dns_c_memory). N2 reads the second and third rows; "
            f"the shuffled column is the range over {held['shuffles']} orders.", "",
            "| Build | Sorted order | Shuffled orders |", "|---|---:|---:|",
            f"| `{d['base']}` | {held['main']['sorted']:,} | not counted |",
            f"| A12 | {span(held['a12'])} |",
            f"| A12 and A13 | {span(held['a12_a13'])} |",
            f"| A12 and A13, after `release_free` | {span(held['a12_a13_release_free'])} |", "",
            "In shuffled order both changes together stay above `knot_qp` until empty pages "
            "are returned, which is what M1 and N1 would have read. The loss at n = 1,000 in "
            "the A11 section stands.", ""]
    return out


def knot_share_section(results: Path) -> list[str]:
    """Share of a running Knot DNS server's CPU time spent in its zone-tree lookup."""
    path = results / "knot_lookup_share.json"
    if not path.is_file():
        return []
    d = json.loads(path.read_text(encoding="utf-8"))
    cols = ("zone_contents_find_dname", "zone_tree_get_less_or_equal", "trie_get_leq",
            "trie_get_try", "nsec_prove_nxdomain")
    label = {"udp": "UDP, unsigned zone", "signed": "UDP, signed zone, DO bit set",
             "xdp": "XDP on a veth pair, unsigned zone"}

    def share(p: dict, sym: str) -> str:
        v = p["symbols"].get(sym)
        return f"{v['inclusive_pct']:.1f}%" if v else "not sampled"

    def leq_range(mode: str) -> str:
        v = [p["symbols"]["trie_get_leq"]["inclusive_pct"] for p in d["profiles"]
             if p["mode"] == mode]
        return f"{min(v):.1f}% to {max(v):.1f}%"

    xdp = [p["load"]["answered_pct"] for p in d["profiles"] if p["mode"] == "xdp"]
    exact = max(p["symbols"]["trie_get_try"]["inclusive_pct"] for p in d["profiles"])
    host, knot = d["host"], d["knot"]
    out = ["## How much of a Knot DNS server's time its name lookup takes", "",
           "Every section above times an index by itself. This one profiles a running Knot DNS "
           "server, to bound what a faster index could save it. It is a diagnostic: one `perf` "
           "profile per row, no prediction, no verdict and no interval, and the spread between "
           "two profiles of one row was not measured. The figures are "
           f"`results/knot_lookup_share.json` (measured: {host['cpu']}, {host['threads']} "
           f"threads, Linux {host['kernel']}, Knot DNS {knot['version']} `{knot['commit']}`). "
           "No result here has had independent review.", "",
           f"- Server: `{knot['source']}` built with `{knot['cflags']}` in a container on a "
           "host that is not the suite's reference host, not pinned and not quiet; the load "
           "generator ran on the same machine.",
           f"- Zone: {d['zone']}. Queries: {d['queries']}.",
           f"- Profile: `{d['profile']}`. No sample was lost in any row.", "",
           "Each share is of the server process's sampled cycles and includes what the "
           "function calls. `zone_contents_find_dname` calls `zone_tree_get_less_or_equal` "
           "(`src/knot/zone/contents.c`), which calls the qp-trie's `trie_get_leq` "
           "(`src/knot/zone/zone-tree.c`), so the three columns nest and do not add.", "",
           "| Serving path | Names | Replies per second | Kernel | `zone_contents_find_dname` "
           "| `zone_tree_get_less_or_equal` | `trie_get_leq` | `trie_get_try` "
           "| `nsec_prove_nxdomain` |",
           "|---|---:|---:|---:|---:|---:|---:|---:|---:|"]
    for p in d["profiles"]:
        out.append(f"| {label[p['mode']]} | {p['names']:,} | {p['load']['replies_per_s']:,} | "
                   f"{p['kernel_pct']:.1f}% | " + " | ".join(share(p, c) for c in cols) + " |")
    out += ["",
            "- The server answers through the ordered lookup, the name at or before the one "
            f"asked: the exact lookup `trie_get_try` is at most {exact:.1f}% in any row.",
            "- An index whose ordered lookup cost nothing would free at most the `trie_get_leq` "
            f"share: {leq_range('udp')} over UDP, {leq_range('signed')} with a signed zone and "
            f"{leq_range('xdp')} on the XDP rows. What an index that is faster, not free, "
            "would save is smaller, and was not measured here.",
            "- Over UDP most of the server's time is in the kernel. With a signed zone the "
            "kernel's share falls and the denial proof `nsec_prove_nxdomain` appears, at a "
            "share close to the lookup's.",
            f"- The XDP rows describe a veth pair, not a network card: the server ran {d['modes']['xdp'].split(';')[0]}, and was "
            f"overloaded, answering {min(xdp):.1f}% to {max(xdp):.1f}% of the queries sent. "
            "The kernel share there is the veth path's; on a card with a native XDP driver "
            "it is unmeasured.",
            "- Not covered: NSEC3 zones, TCP, DoT and DoQ, more than one zone, a zone shape "
            "other than this one, and a pinned or quiet host.", ""]
    return out


def walk_line(results: Path) -> str:
    """The predecessor steps' move to the slot walk: its counts, from the committed replica."""
    path = results / "callgrind_a10_slot_walk.json"
    if not path.is_file():
        return ""
    d = json.loads(path.read_text(encoding="utf-8"))
    ops = d["ops"]
    arms = "; ".join(
        f"`{arm}` {c['base']:,} to {c['head']:,} instructions, {c['base'] / ops:.1f} to "
        f"{c['head'] / ops:.1f} per lookup ({100 * (c['head'] - c['base']) / c['base']:+.2f}%)"
        for arm, c in d["arms"].items())
    return ("After A10 was registered, the trie's predecessor steps were moved from the "
            "engine's general predecessor walk to the one that returns the value slot "
            f"(`{d['head']}` against `{d['base']}`), with no engine change: {arms}. Exact "
            f"counts from the same kind of replica ({d['toolchain']}), "
            "`results/callgrind_a10_slot_walk.json`; no other arm of the bench differs. It "
            "carries no prediction of its own, and the runs of this section are of the map "
            "with it.")


def decode_line(results: Path) -> str:
    """The key-to-name conversion's steps: each one's count, kept or not."""
    path = results / "callgrind_a10_decode.json"
    if not path.is_file():
        return ""
    d = json.loads(path.read_text(encoding="utf-8"))
    ops, steps = d["ops"], d["steps"]
    first = steps[0]
    parts = [f"`{first['commit']}` ({first['what']}): {first['instructions']:,} instructions "
             f"over {ops:,} lookups, {first['instructions'] / ops:.1f} per lookup"]
    prev = first
    for st in steps[1:]:
        delta = 100 * (st["instructions"] - prev["instructions"]) / prev["instructions"]
        parts.append(f"`{st['commit']}` ({st['what']}): {st['instructions']:,}, {delta:+.2f}% "
                     f"on the step before, {'kept' if st['kept'] else 'not kept'}")
        prev = st if st["kept"] else prev
    return (f"The conversion of the key back to a name, on `{d['arm']}`, step by step: "
            + "; ".join(parts) + ". Exact counts from the same kind of replica, "
            "`results/callgrind_a10_decode.json`; no other arm differs between the steps.")


def remeasured_line(results: Path, V: dict, H: dict) -> str:
    """The correction beside A10's figures: which pair of runs they replace, and why."""
    path = results / "a10_remeasured.json"
    if not path.is_file():
        return ""
    d = json.loads(path.read_text(encoding="utf-8"))
    moved = [f"{k} was {v} and is {V.get(k)}" for k, v in d["replaced_verdicts"].items()
             if V.get(k) != v]
    verdicts = ("The verdicts read on the earlier pair are the same on this one."
                if not moved else "Verdicts that differ from the earlier pair: "
                + "; ".join(moved) + ".")
    label = d.get("changes_label", "Lookups on the measured paths changed after it")
    return ("Correction: the figures of this section replace a pair of runs at "
            f"`{d['replaced_commit']}` ({', '.join(d['replaced_runs'])}), whose artifacts are "
            f"in the repository's history at that commit. {label}: "
            + "; ".join(d["changes_since"]) + ". " + verdicts
            + moved_medians(d, H))


#: A cell counts as moved when both dispatches of this pair sit this far beyond both
#: dispatches of the replaced pair, on the same side.
MOVED_BY = 0.02


def moved_medians(d: dict, H: dict) -> str:
    """Which arms' median times differ from the replaced pair's, counted from both pairs."""
    before = d.get("replaced_medians")
    if not before:
        return ""
    parts = []
    for wid, stem in H_FILES.items():
        arts = H[wid]
        if any(a is None for a in arts):
            continue
        for arm in (DNS, NAME, KNOT, BIND):
            faster = slower = total = 0
            for key in keys_of(arts):
                old = before.get(wid, {}).get("|".join(str(k) for k in key), {}).get(arm)
                now = [cells_of(a)[key]["ns_per_op"].get(arm) for a in arts]
                if not old or None in now:
                    continue
                total += 1
                faster += max(now) < min(old) * (1 - MOVED_BY)
                slower += min(now) > max(old) * (1 + MOVED_BY)
            if faster or slower:
                what = " and ".join(f"{n} {word}" for n, word in ((faster, "lower"),
                                                                  (slower, "higher")) if n)
                parts.append(f"`{arm}` on `{wid}` reads {what} of {total} cells")
    lead = (" Median time per operation against the replaced pair, a comparison between runs "
            f"and not a paired one, counting a cell only where both dispatches here sit more "
            f"than {MOVED_BY:.0%} beyond both dispatches there on the same side: ")
    if not parts:
        return lead + "no arm moved on any cell."
    return (lead + "; ".join(parts) + "; no other arm moved on any cell. The suite does not "
            "measure why an arm's time differs between two commits (cause unknown), and a "
            "ratio over an arm that moved differs from the replaced one for that reason too.")


def l1_line(results: Path) -> tuple[str, str]:
    """A10's L1 verdict and its sentence, from the committed Callgrind replica."""
    path = results / L1_FILE
    if not path.is_file():
        return "not measured", "L1 (`dnsmap_predecessor/names` retires fewer instructions): not measured."
    d = json.loads(path.read_text(encoding="utf-8"))
    arm = d["arms"]["dnsmap_predecessor/names"]
    base, head, ops = arm["base"], arm["head"], d["ops"]
    verdict = "PASS" if head < base else "REFUTED"
    kept = ("" if verdict == "PASS" else
            " By A10.5 the search change is reverted: this is a recorded negative, and the "
            "runs of this section are of the map without it.")
    return verdict, (
        f"L1 (`dnsmap_predecessor/names` retires fewer instructions at `{d['head']}` than at "
        f"`{d['base']}`): {verdict}, {base:,} against {head:,} instructions over {ops:,} "
        f"lookups, {base / ops:.1f} against {head / ops:.1f} per lookup "
        f"({100 * (head - base) / base:+.2f}%). Exact counts from a Callgrind replica of the "
        f"`instructions` bench ({d['toolchain']}), `results/{L1_FILE}`; the pull request's "
        "own Callgrind job compares against `main`, where the map is another structure." + kept)


def d_section(D: dict, V: dict, amend: str = "A5", g_mem=None, later: bool = False,
              l1: str = "", walk: str = "", decode: str = "") -> list[str]:
    """Amendment A5's section, A6's, A7's, A9's or A10's: `ExpanseDnsMap` against both name-server tries."""
    a6 = amend != "A5"
    files = {"A5": D_FILES, "A6": E_FILES, "A7": F_FILES, "A9": G_FILES, "A10": H_FILES}[amend]
    d_get, d_pred, d_enc = (D[w] for w in files)
    over = lambda twin: f"{DNS}_over_{twin}"  # noqa: E731
    ids = {"A5": ("D1", "D2", "D3", "D4", "D5"), "A6": ("E1", "E2", "E3", "E4"),
           "A7": ("F1", "F2", "F3", "F4", "F5"), "A9": ("J4",), "A10": ("L4",)}[amend]
    speed = [V.get(p) for p in ids]
    met = all(v == "PASS" for v in speed)
    if amend == "A10":
        out = ["## A predecessor lookup that returns the name (A10)", "",
               f"`{NAME}` is `ExpanseDnsMap::predecessor_name`: the lookup of `{DNS}` with the "
               "wire name of what it found written into the caller's 255-octet buffer, rebuilt "
               "from the node chunks and the leaf block the lookup read. It reads no table; "
               f"`{DNS}`, `{KNOT}` and `{BIND}` return a value through which the harness reads "
               "the name from its table of names. A10.1 also registered a leaf-block search "
               "that compares each name's first eight bytes as one word; L1 below is its "
               "result. These are separate runs.", "",
               l1,
               walk,
               decode,
               f"L2 (`{NAME}` faster than `{DNS}` at n = 1,000,000): {V.get('L2')}. "
               f"L3 (`{NAME}` faster than `{KNOT}` and than `{BIND}` at n = 1,000,000): "
               f"{V.get('L3')}. L4 (A9's J4 again): {V.get('L4')}.",
               f"`{NAME}` over `expanse_direct` carries no prediction and is listed below "
               "the predecessor table; a ratio above 1.0 there is a loss.",
               f"What L3 compares: `{NAME}`'s time includes rebuilding the name, and "
               f"`{KNOT}`'s and `{BIND}`'s include one read of the harness's table of names, "
               "one heap vector per name. How either server hands an owner name to its own "
               "caller is not what is timed.", ""]
    elif amend == "A9":
        smaller = V.get("J2") == "PASS" and V.get("J3") == "PASS"
        out = ["## The DNS name map on a trie of its own (A9)", "",
               f"`{DNS}` no longer wraps the string map. It holds a trie of the same word-map "
               "nodes in which the names sharing a full eight-byte chunk are one leaf block of "
               "their remainders, while there are at most 15 of them and none is longer than "
               "255 bytes; a larger group is a child node (`crates/expanse/src/dns_trie.rs`, "
               "METHODOLOGY.md A9.1). The harness is A7's with the census run beside it. These "
               "are separate runs; A5's, A6's and A7's sections above are the records of the "
               "map as a string-map wrapper.", "",
               "\"Fewer bytes per name than both name-server tries\" (METHODOLOGY.md A9.6, "
               "J2 and J3, at n ∈ {100,000, 1,000,000} only): "
               + ("met." if smaller else f"not met (J2 {V.get('J2')}, J3 {V.get('J3')})."),
               "\"Faster than both on the three lookups\" (J4, the cells of A7's F1 to F5): "
               + ("met." if met else f"not met (J4 {V.get('J4')})."),
               f"J5 (`{DNS}` faster than `expanse_direct` on exact lookup at n = 1,000,000): "
               f"{V.get('J5')}. J1, the census pins, is a unit test of the crate "
               "(`dns_trie::tests::census_matches_the_bounds_script`).",
               "The bytes per name are those of this suite's synthetic zone, in which a "
               "registration and the few names below it share a chunk and a leaf block holds "
               "about 2.4 names (A9.2's census). A zone of another shape was not measured. "
               "The leaf block's cap of 15 names and the 8-byte chunk were chosen from that "
               "census; no other value of either was measured.", ""]
    elif amend == "A7":
        out = ["## The DNS name map, its key assembled in whole words (A7)", "",
               f"`{DNS}` at commit `cf59edc2`: a name with nothing to escape is converted in one "
               "pass, each label moved to its place by a byte shuffle and merged into "
               "sixteen-byte words stored whole, so that the map's eight-byte loads of the key "
               "are each covered by one store (METHODOLOGY.md A7.1). The harness is A6's. These "
               "are separate runs; A5's and A6's sections above are the records of the map "
               "before the change.", "",
               "\"Faster than both name-server tries on the three lookups\" (METHODOLOGY.md "
               "A7.4, F1 to F5 all PASS): " + ("met." if met else "not met (" + ", ".join(
                   f"{p} {v}" for p, v in zip(ids, speed)) + ")."),
               f"F0 (`{DNS}` over `expanse_direct` on exact lookup below 1.30 at "
               f"n = 1,000,000): {V.get('F0')}.", ""]
    elif a6:
        out = ["## The DNS name map, every arm's probes in one buffer (A6)", "",
               "A5's harness did not store every arm's probes alike: BIND's arms read one "
               f"shared block, every other arm one heap vector per probe, and `{DNS}`'s vectors "
               "sat between freed temporaries. From A6 every timed pass reads its probes from "
               "one buffer (METHODOLOGY.md A6.1); nothing else changed. These are separate runs "
               "of the changed harness, and A5's section above is the record of the harness "
               "before it. Why the storage changed the time is unmeasured: no counter was "
               "read.", "",
               "\"Faster than both name-server tries on the three lookups\" (METHODOLOGY.md "
               "A6.4, E1 to E4 all PASS): " + ("met." if met else "not met (" + ", ".join(
                   f"{p} {v}" for p, v in zip(ids, speed)) + ")."),
               f"E0, A6's test of its own reading (`{DNS}` over `expanse_direct` on exact "
               f"lookup below 1.35 at n = 1,000,000): {V.get('E0')}.", ""]
    else:
        out = []
    out += [] if a6 else ["## The DNS name map against both tries (A5)", "",
           f"`{DNS}` is `ExpanseDnsMap` (`crates/expanse/src/dns.rs`): it takes a name in wire "
           "form, parses it and writes the stored key on every call, inside the timed window, "
           "and finds the closest encloser in one descent "
           "(`ExpanseStrMap::get_longest_prefix`). It is timed in the binaries of A4's build, "
           f"so `{KNOT}` and `{BIND}` run beside it in the same processes; these are separate "
           "runs and no table above is drawn from them. What each twin is handed differs: "
           f"`{BIND}` a prepared `dns_name_t` it converts to its key on every call, `{KNOT}` "
           f"its lookup key ready-made, `{DNS}` the wire name. A ratio is `{DNS}`'s time over "
           "the named arm's: below 1.0 the DNS name map is faster.", "",
           "\"Faster than both name-server tries on the three lookups\" (METHODOLOGY.md A5.4, "
           "D1 to D5 all PASS): " + ("met." if met else
                                     "not met (" + ", ".join(
                                         f"{p} {v}" for p, v in zip(
                                             ("D1", "D2", "D3", "D4", "D5"), speed)) + ")."),
           "A5 changes nothing about memory: the map's structure is `expanse_direct`'s, and "
           "both tries hold fewer bytes per name (KM1, BM1).", ""]
    first = next(a for arts in D.values() for a in arts if a is not None)
    now = first["provenance"]["commit"]
    if amend in ("A9", "A10"):
        pass
    elif amend != "A7":
        out += [f"These figures were measured at `{now}`, before `KnotTrie::get_leq` gained its "
                f"check of the pointer Knot returns (`6a24d99e`), and were not measured again: "
                f"this section is the record of an earlier state of the map. Its `{KNOT}` "
                "predecessor and closest-encloser ratios are not comparable with A3's or A7's.",
                ""]
    elif now != "b683eda3":
        out += [f"**Correction.** The figures in this section were measured at `{now}`, which "
                f"carries the map of `cf59edc2` unchanged and `KnotTrie::get_leq` with its check "
                "of the pointer Knot returns (`6a24d99e`). They replace the figures measured at "
                "`b683eda3` (https://github.com/orieg/expanse/actions/runs/46294553005, "
                "https://github.com/orieg/expanse/actions/runs/46296417285), whose artifacts "
                "remain in the branch history.", ""]
    if later and amend == "A7":
        out += ["From amendment A9 the map is built differently (the section below): the "
                "figures in this section describe the string-map wrapper and are not figures "
                "of the map as it is now.", ""]
    if later and amend == "A9":
        out += ["Amendment A10 (the section below) measures the same map again with a "
                "predecessor lookup that returns the name beside this one.", ""]
    out += provenance(D, {"A5": "c_dns_*", "A6": "c_dns_a6_*", "A7": "c_dns_a7_*",
                          "A9": "c_dns_a9_*", "A10": "c_dns_a10_*"}[amend]) + [""]
    if amend in ("A9", "A10"):
        out += dns_memory_table(g_mem)

    def unpredicted(arts, wid, names_for):
        lines = []
        for key in keys_of(arts):
            if key[0] not in EVAL_N:
                continue
            for name in names_for(key):
                ivs = ratio(arts, key, name)
                lines.append(f"- `{wid}` `{name}` n = {n_fmt(key[0])}, {key[1]}, `{key[2]}` "
                             f"(no prediction): {unpredicted_label(ivs)} "
                             f"({'; '.join(iv_fmt(iv) for iv in ivs)})")
        return lines

    out += ["### Exact lookup, 50% hit", ""]
    out += timing_table(d_get, "dns_c_get",
                        (DNS, "expanse_direct", "expanse_ordered", "qp_trie", KNOT, BIND,
                         "bind_qp_keyed"),
                        (over(BIND), over(KNOT), over("expanse_direct"),
                         over("bind_qp_keyed"))) + [""]
    out += unpredicted(d_get, "dns_c_get", lambda key: (
        over("expanse_direct"), over("bind_qp_keyed"), over("qp_trie")) + (
        () if key[0] == 1_000_000 else (over(BIND), over(KNOT)))) + [""]

    out += ["### Predecessor of an absent name", "",
            f"`{DNS}`, `{KNOT}` and `{BIND}` each return the value alone, and the key is read "
            "from the harness's table through it; `expanse_direct` rebuilds the key bytes.", ""]
    named = amend == "A10"
    out += timing_table(d_pred, "dns_c_predecessor",
                        ((NAME,) if named else ()) + (DNS, "expanse_direct", "btreemap", KNOT, BIND),
                        ((f"{NAME}_over_{DNS}", f"{NAME}_over_expanse_direct",
                          f"{NAME}_over_{KNOT}", f"{NAME}_over_{BIND}") if named else ())
                        + (over(BIND), over(KNOT), over("expanse_direct"),
                           over("btreemap"))) + [""]
    out += unpredicted(d_pred, "dns_c_predecessor", lambda key: (
        ((f"{NAME}_over_expanse_direct",) if named else ())
        + (over("expanse_direct"), over("btreemap")) + (
            () if key[0] == 1_000_000 else (
                ((f"{NAME}_over_{DNS}", f"{NAME}_over_{KNOT}", f"{NAME}_over_{BIND}")
                 if named else ()) + (over(BIND), over(KNOT)))))) + [""]

    out += ["### Closest encloser", "",
            f"One operation is a whole probe. `{DNS}` and `bind_qp_lookup` make one call; the "
            "other arms run the loop of k + 1 exact lookups, k uniform in 1..=3.", ""]
    out += timing_table(d_enc, "dns_c_closest_encloser",
                        (DNS, "expanse_direct", "qp_trie", KNOT, BIND, "bind_qp_lookup"),
                        (over("bind_qp_lookup"), over(KNOT), over("expanse_direct"),
                         over(BIND), over("qp_trie"))) + [""]
    out += unpredicted(d_enc, "dns_c_closest_encloser",
                       lambda key: (over(BIND), over("qp_trie"))) + [""]
    return out


def spread_section(C: dict, B: dict) -> list[str]:
    """The Knot arm in the A3 build and in the A4 build: same source, same flags."""
    name = f"expanse_ordered_over_{KNOT}"
    rows, shifts, flips, cells = [], [], 0, 0
    for wid in ("dns_c_get", "dns_c_predecessor", "dns_c_closest_encloser"):
        for key in keys_of(C[wid]):
            if key[0] not in EVAL_N:
                continue
            ivs = ratio(C[wid], key, name) + ratio(B[wid], key, name)
            ns = [cells_of(a).get(key, {}).get("ns_per_op", {}).get(KNOT)
                  for a in C[wid] + B[wid]]
            if any(v is None for v in ivs + ns):
                continue
            a3, a4 = (ns[0] + ns[1]) / 2, (ns[2] + ns[3]) / 2
            shifts.append(a4 / a3)
            sides = [side(iv) for iv in ivs]
            flipped = len(set(sides[:2])) == 1 and len(set(sides[2:])) == 1 and sides[0] != sides[2]
            cells += 1
            flips += flipped
            rows.append(f"| `{wid}` | {n_fmt(key[0])} | {key[1]} | `{key[2]}` | "
                        f"{ns[0]:.0f} · {ns[1]:.0f} | {ns[2]:.0f} · {ns[3]:.0f} | "
                        f"{iv_fmt(ivs[0])} · {iv_fmt(ivs[1])} | {iv_fmt(ivs[2])} · {iv_fmt(ivs[3])} | "
                        f"{'yes' if flipped else 'no'} |")
    if not rows:
        return []
    return ["## The Knot arm in the two builds", "",
            f"`{KNOT}` is timed in A3's binaries and again in A4's, which are the same sources "
            "with the `bind` feature on: the same Knot commit, the same compiler flags, the same "
            "names. Its median time per operation in A4's build is "
            f"{min(shifts):.2f} to {max(shifts):.2f} of its time in A3's, over the {cells} cells "
            "at n ∈ {100,000, 1,000,000}, and the two dispatches of each build agree with each "
            "other. The cause is unknown: nothing here measures it, and the builds differ in "
            "what is linked beside the trie, not in the trie. The intervals of a ratio describe "
            "the rounds of one build and do not bound this difference.", "",
            f"In {flips} of the {cells} cells `{name}` lies wholly on one side of 1.0 in both "
            "A3 dispatches and wholly on the other in both A4 dispatches. A3's verdicts above "
            "are read on A3's artifacts, as registered, and are not changed here; a statement "
            f"about an arm against `{KNOT}` holds only where both builds agree on its side.", "",
            f"| workload | n | order | probes | `{KNOT}` ns, A3 build | `{KNOT}` ns, A4 build | "
            f"`{name}`, A3 build | `{name}`, A4 build | sides differ |",
            "|---|---|---|---|---|---|---|---|---|"] + rows + [""]


def render(results: Path = RESULTS) -> str:
    A = {wid: load(stem, results) for wid, stem in FILES.items()}
    get, pred, enc = A["dns_get"], A["dns_predecessor"], A["dns_closest_encloser"]
    conc, mem = A["dns_predecessor_concurrent"], A["dns_memory"]
    a2 = A.pop("dns_get_a2")
    dispatches = sum(1 for i in range(len(RUNS)) if any(a[i] is not None for a in A.values()))

    out = ["# DNS-Shaped Keys: Expanse vs. BTreeMap and QP-Trie", "",
           "<!-- Generated by scripts/generate_readme.py from results/baseline_*.json; "
           "do not edit by hand. -->", "",
           "`ExpanseOrderedBytesMap` against `std::collections::BTreeMap` and "
           "[`qp-trie`](https://github.com/sdleffler/qp-trie-rs) `=0.8.2` on domain names stored "
           "as reversed-label keys: exact lookup, the predecessor lookup behind a "
           "denial-of-existence answer, closest encloser, live heap, and predecessor lookups "
           "from concurrent readers. The suite measures the index alone, on synthetic names. "
           f"Design, arms, pre-registration and claims ceiling: [METHODOLOGY.md](METHODOLOGY.md); "
           f"tracking issue {ISSUE}.", ""]

    out += ["## Provenance", ""]
    if dispatches == 0:
        out += [f"No reference-host run is committed yet; every table below is empty and every "
                f"verdict is pending the two dispatches METHODOLOGY.md §4 requires ({ISSUE}).", ""]
    else:
        out += provenance(A) + [""]
        if dispatches < len(RUNS):
            out += [f"One dispatch of two is committed. A timing verdict needs both "
                    f"(METHODOLOGY.md §4), so each reads INTERMEDIATE until the second lands "
                    f"({ISSUE}).", ""]

    # ---- verdicts -------------------------------------------------------
    rows, notes = [], []

    def add(label: str, verdicts: list[str], more: list[str] = ()):
        if not verdicts:
            rows.append(f"| {label} | 0 | not measured | |")
            return "not measured"
        rows.append(f"| {label} | {len(verdicts)} | {overall(verdicts)} | {breakdown(verdicts)} |")
        notes.extend(more)
        return overall(verdicts)

    V = {}
    V["E1"] = add("E1 node census and `mem_used` bound match `scripts/dns_name_bounds.py`",
                  exact_prediction(mem, check_e1))
    for pid, arts, name, predicted, text, pops in (
        ("G1", get, "expanse_ordered_over_btreemap", "below",
         "G1 `dns_get`: `expanse_ordered` faster than `btreemap`", EVAL_N),
        ("G2", get, "expanse_ordered_over_qp_trie", "below",
         "G2 `dns_get`: `expanse_ordered` faster than `qp_trie`", EVAL_N),
        ("G3", get, "expanse_ordered_over_expanse_direct", "above",
         "G3 `dns_get`: `expanse_ordered` slower than `expanse_direct`", EVAL_N),
        ("N1", pred, "expanse_ordered_over_btreemap", "below",
         "N1 `dns_predecessor`: `expanse_ordered` faster than `btreemap` at n = 1,000,000",
         (1_000_000,)),
    ):
        v, n = timing_prediction(arts, name, predicted, pops)
        V[pid] = add(text, v, n)
    rows.append("| N2 `dns_predecessor` against `qp_trie` | 0 | NOT_APPLICABLE | "
                "`qp-trie` 0.8.2 has no predecessor or range call |")
    for pid, name, text in (
        ("L1", "expanse_ordered_over_btreemap",
         "L1 `dns_closest_encloser`: `expanse_ordered` faster than `btreemap`"),
        ("L2", "expanse_ordered_over_qp_trie",
         "L2 `dns_closest_encloser`: `expanse_ordered` faster than `qp_trie`"),
    ):
        v, n = timing_prediction(enc, name, "below")
        V[pid] = add(text, v, n)
    V["M1"] = add("M1 `dns_memory`: `expanse_ordered` fewer requested bytes than `btreemap`, sorted build",
                  exact_prediction(mem, check_bytes("expanse_ordered", "btreemap",
                                                    "requested_bytes", ("sorted",))))
    V["M2"] = add("M2 `dns_memory`: `expanse_ordered` fewer requested bytes than `qp_trie`, both orders",
                  exact_prediction(mem, check_bytes("expanse_ordered", "qp_trie", "requested_bytes")))
    V["M3"] = add("M3 `dns_memory`: `expanse_direct` has the smaller `mem_used()`, both orders",
                  exact_prediction(mem, check_bytes("expanse_direct", "expanse_ordered", "mem_used")))
    for pid, arm, predicted, threshold, text in (
        ("C1", "sync_locked", "below", 2.0,
         "C1 `sync_locked` does not scale: upper bound of S(8) below 2"),
        ("C2", "clone_per_reader", "above", 4.0,
         "C2 `clone_per_reader` scales: lower bound of S(8) above 4 (A1.1)"),
        ("C3", "sync_get", "above", 4.0, "C3 `sync_get` scales: lower bound of S(8) above 4"),
    ):
        ivs = scaling(conc, arm, 8)
        if all(iv is None for iv in ivs):
            V[pid] = add(text, [])
            continue
        v = cell_verdict(ivs, predicted, threshold)
        V[pid] = add(text, [v], [] if v == "PASS" else
                     [f"S(8) of `{arm}`: {v} ({'; '.join(iv_fmt(iv) for iv in ivs)})"])

    PRE = run_all.PRE
    for pid, name, text, pops in (
        ("A2.P1", f"{PRE}_over_expanse_ordered",
         f"A2 P1 `dns_get`: `{PRE}` faster than `expanse_ordered`", EVAL_N),
        ("A2.P2", f"{PRE}_over_qp_trie",
         f"A2 P2 `dns_get`: `{PRE}` faster than `qp_trie` at n = 1,000,000", (1_000_000,)),
    ):
        v, n = timing_prediction(a2, name, "below", pops)
        V[pid] = add(text, v, n)

    C = {wid: load(stem, results) for wid, stem in C_FILES.items()}
    c_get, c_pred, c_enc, c_mem = (C[w] for w in C_FILES)
    c_any = any(a is not None for arts in C.values() for a in arts)
    if c_any:
        wid_of = {id(c_get): "dns_c_get", id(c_pred): "dns_c_predecessor",
                  id(c_enc): "dns_c_closest_encloser"}
        k0, k0_notes = timing_prediction(c_get, "expanse_ordered_over_qp_trie", "above", BIG,
                                         "dns_c_get")
        V["K0"] = add("A3 K0, control, `dns_c_get`: `expanse_ordered` slower than `qp_trie` at "
                      "n = 1,000,000, as G2 found", k0, k0_notes)
        for pid, arts, name, predicted, text, pops, needs_k0 in (
            ("K1", c_get, f"expanse_ordered_over_{KNOT}", "above",
             f"A3 K1 `dns_c_get`: `expanse_ordered` slower than `{KNOT}` at n = 1,000,000",
             BIG, True),
            ("K2", c_get, f"expanse_direct_over_{KNOT}", "below",
             f"A3 K2 `dns_c_get`: `expanse_direct` faster than `{KNOT}` at n = 1,000,000",
             BIG, False),
            ("K3", c_get, f"{PRE}_over_{KNOT}", "below",
             f"A3 K3 `dns_c_get`: `{PRE}` faster than `{KNOT}` at n = 1,000,000", BIG, False),
            ("K4", c_enc, f"expanse_ordered_over_{KNOT}", "above",
             f"A3 K4 `dns_c_closest_encloser`: `expanse_ordered` slower than `{KNOT}`",
             EVAL_N, True),
            ("K5", c_pred, f"expanse_ordered_over_{KNOT}", "above",
             f"A3 K5 `dns_c_predecessor`: `expanse_ordered` slower than `{KNOT}` at "
             f"n = 1,000,000", BIG, True),
        ):
            v, n = timing_prediction(arts, name, predicted, pops, wid_of[id(arts)])
            if needs_k0 and V["K0"] != "PASS" and v:
                # A3.4: without the control these three are INTERMEDIATE whatever they read.
                n = [f"`{name}`: INTERMEDIATE because the control K0 is {V['K0']} "
                     f"(read as {breakdown(v)})"]
                v = ["INTERMEDIATE"] * len(v)
            V[pid] = add(text, v, n)
        V["KM1"] = add(f"A3 KM1 `dns_c_memory`: `{KNOT}` fewer requested bytes than "
                       f"`expanse_ordered` at n = 1,000,000, both orders",
                       exact_prediction(c_mem, check_bytes_at(KNOT, "expanse_ordered", BIG)))

    B = {wid: load(stem, results) for wid, stem in B_FILES.items()}
    b_get, b_pred, b_enc, b_mem = (B[w] for w in B_FILES)
    b_any = any(a is not None for arts in B.values() for a in arts)
    if b_any:
        wid_of = {id(b_get): "dns_c_get with BIND", id(b_enc): "dns_c_closest_encloser with BIND"}
        b0, b0_notes = timing_prediction(b_get, "expanse_ordered_over_qp_trie", "above", BIG,
                                         "dns_c_get with BIND")
        V["B0"] = add("A4 B0, control, `dns_c_get` with BIND: `expanse_ordered` slower than "
                      "`qp_trie` at n = 1,000,000", b0, b0_notes)
        for pid, arts, name, predicted, text, pops, needs_b0 in (
            ("B1", b_get, f"expanse_ordered_over_{BIND}", "below",
             f"A4 B1 `dns_c_get`: `expanse_ordered` faster than `{BIND}` at n = 1,000,000",
             BIG, True),
            ("B2", b_get, f"expanse_direct_over_{BIND}", "below",
             f"A4 B2 `dns_c_get`: `expanse_direct` faster than `{BIND}` at n = 1,000,000",
             BIG, False),
            ("B3", b_enc, "expanse_ordered_over_bind_qp_lookup", "above",
             "A4 B3 `dns_c_closest_encloser`: `expanse_ordered` slower than BIND's one-call "
             "`bind_qp_lookup`", EVAL_N, True),
        ):
            v, n = timing_prediction(arts, name, predicted, pops, wid_of[id(arts)])
            if needs_b0 and V["B0"] != "PASS" and v:
                n = [f"`{name}`: INTERMEDIATE because the control B0 is {V['B0']} "
                     f"(read as {breakdown(v)})"]
                v = ["INTERMEDIATE"] * len(v)
            V[pid] = add(text, v, n)
        V["BM1"] = add(f"A4 BM1 `dns_c_memory`: `{BIND}` fewer requested bytes than "
                       f"`expanse_ordered` at n = 1,000,000, both orders",
                       exact_prediction(b_mem, check_bytes_at(BIND, "expanse_ordered", BIG)))

    D = {wid: load(stem, results) for wid, stem in D_FILES.items()}
    d_get, d_pred, d_enc = (D[w] for w in D_FILES)
    d_any = any(a is not None for arts in D.values() for a in arts)
    if d_any:
        d_rows = (
            ("D1", d_get, "dns_c_get", (BIND,), BIG,
             f"A5 D1 `dns_c_get`: `{DNS}` faster than `{BIND}` at n = 1,000,000"),
            ("D2", d_get, "dns_c_get", (KNOT,), BIG,
             f"A5 D2 `dns_c_get`: `{DNS}` faster than `{KNOT}` at n = 1,000,000"),
            ("D3", d_enc, "dns_c_closest_encloser", ("bind_qp_lookup",), EVAL_N,
             f"A5 D3 `dns_c_closest_encloser`: `{DNS}` faster than BIND's one-call "
             f"`bind_qp_lookup`"),
            ("D4", d_enc, "dns_c_closest_encloser", (KNOT,), EVAL_N,
             f"A5 D4 `dns_c_closest_encloser`: `{DNS}` faster than `{KNOT}`"),
            ("D5", d_pred, "dns_c_predecessor", (BIND, KNOT), BIG,
             f"A5 D5 `dns_c_predecessor`: `{DNS}` faster than `{BIND}` and than `{KNOT}` at "
             f"n = 1,000,000"),
            ("D6", d_enc, "dns_c_closest_encloser", ("expanse_direct",), EVAL_N,
             f"A5 D6 `dns_c_closest_encloser`: `{DNS}` (one descent) faster than the "
             f"`expanse_direct` loop"),
        )
        for pid, arts, wid, twins, pops, text in d_rows:
            v, n = [], []
            for twin in twins:
                tv, tn = timing_prediction(arts, f"{DNS}_over_{twin}", "below", pops, wid)
                v += tv
                n += tn
            V[pid] = add(text, v, n)

    E = {wid: load(stem, results) for wid, stem in E_FILES.items()}
    e_get, e_pred, e_enc = (E[w] for w in E_FILES)
    e_any = any(a is not None for arts in E.values() for a in arts)
    if e_any:
        e_rows = (
            ("E0", e_get, "dns_c_get", ("expanse_direct",), BIG, 1.35,
             f"A6 E0 `dns_c_get`: `{DNS}` over `expanse_direct` below 1.35 at n = 1,000,000"),
            ("E1", e_get, "dns_c_get", (BIND,), BIG, 1.0,
             f"A6 E1 `dns_c_get`: `{DNS}` faster than `{BIND}` at n = 1,000,000"),
            ("E2", e_get, "dns_c_get", (KNOT,), BIG, 1.0,
             f"A6 E2 `dns_c_get`: `{DNS}` faster than `{KNOT}` at n = 1,000,000"),
            ("E3", e_enc, "dns_c_closest_encloser", ("bind_qp_lookup", KNOT), EVAL_N, 1.0,
             f"A6 E3 `dns_c_closest_encloser`: `{DNS}` faster than BIND's one-call "
             f"`bind_qp_lookup` and than `{KNOT}`"),
            ("E4", e_pred, "dns_c_predecessor", (BIND, KNOT), BIG, 1.0,
             f"A6 E4 `dns_c_predecessor`: `{DNS}` faster than `{BIND}` and than `{KNOT}` at "
             f"n = 1,000,000"),
        )
        for pid, arts, wid, twins, pops, thr, text in e_rows:
            v, n = [], []
            for twin in twins:
                tv, tn = timing_prediction(arts, f"{DNS}_over_{twin}", "below", pops, wid, thr)
                v += tv
                n += tn
            V[pid] = add(text, v, n)

    F = {wid: load(stem, results) for wid, stem in F_FILES.items()}
    f_get, f_pred, f_enc = (F[w] for w in F_FILES)
    f_any = any(a is not None for arts in F.values() for a in arts)
    if f_any:
        f_rows = (
            ("F0", f_get, "dns_c_get", ("expanse_direct",), BIG, 1.30,
             f"A7 F0 `dns_c_get`: `{DNS}` over `expanse_direct` below 1.30 at n = 1,000,000"),
            ("F1", f_get, "dns_c_get", (BIND,), BIG, 1.0,
             f"A7 F1 `dns_c_get`: `{DNS}` faster than `{BIND}` at n = 1,000,000"),
            ("F2", f_get, "dns_c_get", (KNOT,), BIG, 1.0,
             f"A7 F2 `dns_c_get`: `{DNS}` faster than `{KNOT}` at n = 1,000,000"),
            ("F3", f_enc, "dns_c_closest_encloser", ("bind_qp_lookup", KNOT), EVAL_N, 1.0,
             f"A7 F3 `dns_c_closest_encloser`: `{DNS}` faster than BIND's one-call "
             f"`bind_qp_lookup` and than `{KNOT}`"),
            ("F4", f_pred, "dns_c_predecessor", (BIND,), BIG, 1.0,
             f"A7 F4 `dns_c_predecessor`: `{DNS}` faster than `{BIND}` at n = 1,000,000"),
            ("F5", f_pred, "dns_c_predecessor", (KNOT,), BIG, 1.0,
             f"A7 F5 `dns_c_predecessor`: `{DNS}` faster than `{KNOT}` at n = 1,000,000"),
        )
        for pid, arts, wid, twins, pops, thr, text in f_rows:
            v, n = [], []
            for twin in twins:
                tv, tn = timing_prediction(arts, f"{DNS}_over_{twin}", "below", pops, wid, thr)
                v += tv
                n += tn
            V[pid] = add(text, v, n)

    G = {wid: load(stem, results) for wid, stem in G_FILES.items()}
    g_get, g_pred, g_enc = (G[w] for w in G_FILES)
    g_mem = load(G_MEM, results)
    g_any = any(a is not None for arts in G.values() for a in arts)
    if g_any:
        V["J2"] = add(f"A9 J2 `dns_c_memory`: `mem_used()` of `{DNS}` below `expanse_direct`'s "
                      "by the derived bytes, n = 1,000 to 1,000,000 (exact)",
                      exact_prediction(g_mem, check_j2))
        V["J3"] = add(f"A9 J3 `dns_c_memory`: `{DNS}` fewer requested bytes than `{KNOT}` and "
                      f"than `{BIND}`", exact_prediction(g_mem, check_j3))
        v, n = [], []
        for arts, wid, twins, pops in ((g_get, "dns_c_get", (BIND, KNOT), BIG),
                                       (g_enc, "dns_c_closest_encloser",
                                        ("bind_qp_lookup", KNOT), EVAL_N),
                                       (g_pred, "dns_c_predecessor", (BIND, KNOT), BIG)):
            for twin in twins:
                tv, tn = timing_prediction(arts, f"{DNS}_over_{twin}", "below", pops, wid)
                v += tv
                n += tn
        V["J4"] = add(f"A9 J4: `{DNS}` faster than both tries in the cells of A7's F1 to F5",
                      v, n)
        tv, tn = timing_prediction(g_get, f"{DNS}_over_expanse_direct", "below", BIG,
                                   "dns_c_get")
        V["J5"] = add(f"A9 J5 `dns_c_get`: `{DNS}` faster than `expanse_direct` at "
                      "n = 1,000,000", tv, tn)

    H = {wid: load(stem, results) for wid, stem in H_FILES.items()}
    h_get, h_pred, h_enc = (H[w] for w in H_FILES)
    h_mem = load(H_MEM, results)
    h_any = any(a is not None for arts in H.values() for a in arts)
    l1_verdict, l1_text = l1_line(results)
    if h_any:
        rows.append("| A10 L1 `instructions`: `dnsmap_predecessor/names` retires fewer "
                    f"instructions than before the leaf search change (exact) | 1 | {l1_verdict} | |")
        tv, tn = timing_prediction(h_pred, f"{NAME}_over_{DNS}", "below", BIG,
                                   "dns_c_predecessor")
        V["L2"] = add(f"A10 L2 `dns_c_predecessor`: `{NAME}` faster than `{DNS}` at "
                      "n = 1,000,000", tv, tn)
        v, n = [], []
        for twin in (KNOT, BIND):
            tv, tn = timing_prediction(h_pred, f"{NAME}_over_{twin}", "below", BIG,
                                       "dns_c_predecessor")
            v += tv
            n += tn
        V["L3"] = add(f"A10 L3 `dns_c_predecessor`: `{NAME}` faster than `{KNOT}` and than "
                      f"`{BIND}` at n = 1,000,000", v, n)
        v, n = [], []
        for arts, wid, twins, pops in ((h_get, "dns_c_get", (BIND, KNOT), BIG),
                                       (h_enc, "dns_c_closest_encloser",
                                        ("bind_qp_lookup", KNOT), EVAL_N),
                                       (h_pred, "dns_c_predecessor", (BIND, KNOT), BIG)):
            for twin in twins:
                tv, tn = timing_prediction(arts, f"{DNS}_over_{twin}", "below", pops, wid)
                v += tv
                n += tn
        V["L4"] = add(f"A10 L4: A9's J4 again for `{DNS}`", v, n)

    i_mem = load(I_MEM, results)
    i_any = any(a is not None for a in i_mem)
    if i_any:
        V["S1"] = add(f"A11 S1 `dns_c_memory`: `mem_used()` of `{SHRUNK}` equals `{DNS}`'s "
                      "(exact)", exact_prediction(i_mem, check_s1))
        V["S2"] = add(f"A11 S2 `dns_c_memory`: `{SHRUNK}` fewer requested bytes than `{DNS}`",
                      exact_prediction(i_mem, check_s_below(DNS, None)))
        V["S3"] = add(f"A11 S3 `dns_c_memory`: `{SHRUNK}` fewer requested bytes than `{BIND}` "
                      "at n = 1,000", exact_prediction(i_mem, check_s_below(BIND, (1_000,))))
        V["S4"] = add(f"A11 S4 `dns_c_memory`: `{KNOT}` fewer requested bytes than `{SHRUNK}` "
                      "at n = 1,000 (a predicted loss)",
                      exact_prediction(i_mem, check_s_below(KNOT, (1_000,), lower=False)))

    out += ["## Pre-registered verdicts", "",
            "Evaluated at n ∈ {100,000, 1,000,000} in both build orders, under METHODOLOGY.md "
            "§4 and §5 as amended by A1; the two A2 rows are the predictions of amendment A2, "
            "registered after the others were judged and read on their own artifacts"
            + ("; the A3 rows are amendment A3's, against Knot DNS's qp-trie, on theirs. K1, "
               "K4, K5 and KM1 predict that Expanse loses, so a PASS on them is a loss" if c_any
               else "")
            + ("; the A4 rows are amendment A4's, against BIND 9's qp-trie, where B3 and BM1 "
               "predict that Expanse loses" if b_any else "")
            + ("; the A5 rows are amendment A5's, for the DNS name map, and all predict "
               "that Expanse wins" if d_any else "")
            + ("; the A6 rows are amendment A6's, the same arms with every probe set read "
               "from one buffer" if e_any else "")
            + ("; the A7 rows are amendment A7's, the same harness with the map's key "
               "assembled in whole words" if f_any else "")
            + ("; the A9 rows are amendment A9's, for the map on a trie of its own, with "
               "its census" if g_any else "")
            + ("; the A10 rows are amendment A10's, for the predecessor lookup that "
               "returns the name" if h_any else "")
            + ("; the A11 rows are amendment A11's, for the map's idle pages given back, "
               "where S4 predicts that Expanse loses" if i_any else "") + ". A timing cell is PASS only when its interval lies on "
            "the predicted side of the threshold in both dispatches. No result here has had "
            "independent review.", "",
            "| Prediction | Cells | Verdict | Breakdown |", "|---|---|---|---|"] + rows + [""]

    # ---- decision -------------------------------------------------------
    out += ["## Decision (METHODOLOGY.md §6)", ""]
    if dispatches < len(RUNS):
        out += [f"Not decided: the rule reads verdicts that need two dispatches ({ISSUE}).", ""]
    else:
        def refuted(arts, name):
            v, _ = timing_prediction(arts, name, "below")
            return "REFUTED" in v
        winning = [pid for pid, blocked in (
            ("G1", refuted(get, "expanse_ordered_over_qp_trie")),
            ("N1", False),
            ("L1", refuted(enc, "expanse_ordered_over_qp_trie")),
        ) if V[pid] == "PASS" and not blocked]
        advantage = V["G1"] == "PASS" and V["N1"] == "PASS"
        out += [("- Winning cell (a PASS on G1, N1 or L1 with no REFUTED cell against `qp_trie` "
                 "on the same operation): "
                 + (", ".join(winning) + "." if winning else
                    "none. By the pre-registered rule this ends the DNS line of work.")),
                ("- A measured advantage to build on (G1 and N1 both PASS): "
                 + ("met." if advantage else
                    f"not met (G1 {V['G1']}, N1 {V['N1']}).")),
                "- Ceiling: these synthetic names, these two twin implementations at these "
                "versions, one host, single-threaded reads apart from the reader-scaling "
                "section. Not a claim about real zones, about B-trees or QP-tries in general, "
                "or about a name server's throughput.", ""]

    # ---- losses ---------------------------------------------------------
    out += ["## Cells that are not PASS, and unpredicted cells", ""]
    if not notes and dispatches == 0:
        out += ["None yet: nothing is measured.", ""]
    else:
        out += [f"- {n}" for n in notes] or ["- Every predicted cell is PASS."]
        loss = []
        for arts, wid, names in (
            (get, "dns_get", (DERIVED_NAME,)),
            (pred, "dns_predecessor", ("expanse_ordered_over_btreemap",
                                       "expanse_ordered_owned_over_btreemap")),
            (enc, "dns_closest_encloser", (DERIVED_NAME,)),
        ):
            for key in keys_of(arts):
                for name in names:
                    if (wid == "dns_predecessor" and name == "expanse_ordered_over_btreemap"
                            and key[0] == 1_000_000):
                        continue  # N1's cells, judged above
                    if key[0] not in EVAL_N:
                        continue
                    ivs = ratio(arts, key, name)
                    loss.append(f"`{wid}` `{name}` n = {n_fmt(key[0])}, {key[1]}, `{key[2]}` "
                                f"(no prediction): {unpredicted_label(ivs)} "
                                f"({'; '.join(iv_fmt(iv) for iv in ivs)})")
        out += [f"- {n}" for n in loss]
        out += ["", "Cells at n = 1,000 and 10,000 are `NOT_PREREGISTERED`; they are in the "
                "tables below and carry no verdict.", ""]

    # ---- tables ---------------------------------------------------------
    if dispatches:
        out += ["## Exact lookup, 50% hit", ""]
        out += timing_table(get, "dns_get",
                            ("expanse_ordered", "expanse_direct", "btreemap", "qp_trie"),
                            ("expanse_ordered_over_btreemap", "expanse_ordered_over_qp_trie",
                             "expanse_ordered_over_expanse_direct", DERIVED_NAME)) + [""]
        if any(a is not None for a in a2):
            out += ["## Exact lookup with the probe encoded beforehand (A2)", "",
                    f"`{PRE}` reads `expanse_ordered`'s own map with each probe escape-encoded "
                    "outside the timed window, so the per-lookup encoding pass is removed and the "
                    "stored key is unchanged (METHODOLOGY.md A2). These are separate runs of "
                    "`dns_get` with five arms; the table above and G1 to G3 are not drawn from "
                    "them.", ""]
            out += provenance({"a2": a2}, "get_a2") + [""]
            out += timing_table(a2, "dns_get",
                                ("expanse_ordered", PRE, "expanse_direct", "btreemap", "qp_trie"),
                                (f"{PRE}_over_expanse_ordered", f"{PRE}_over_qp_trie",
                                 f"{PRE}_over_expanse_direct", f"{PRE}_over_btreemap")) + [""]
            for key in keys_of(a2):
                if key[0] not in EVAL_N:
                    continue
                for name in (f"{PRE}_over_expanse_direct", f"{PRE}_over_btreemap") + (
                        (f"{PRE}_over_qp_trie",) if key[0] != 1_000_000 else ()):
                    ivs = ratio(a2, key, name)
                    out.append(f"- `{name}` n = {n_fmt(key[0])}, {key[1]}, `{key[2]}` "
                               f"(no prediction): {unpredicted_label(ivs)} "
                               f"({'; '.join(iv_fmt(iv) for iv in ivs)})")
            out += [""]
        out += ["## Predecessor of an absent name", ""]
        out += timing_table(pred, "dns_predecessor",
                            ("expanse_ordered", "expanse_ordered_owned", "expanse_direct",
                             "btreemap"),
                            ("expanse_ordered_over_btreemap",
                             "expanse_ordered_owned_over_btreemap",
                             "expanse_ordered_over_expanse_direct")) + [""]
        out += ["## Closest encloser", "",
                "One operation is a whole probe: k + 1 exact lookups, k uniform in 1..=3.", ""]
        out += timing_table(enc, "dns_closest_encloser",
                            ("expanse_ordered", "expanse_direct", "btreemap", "qp_trie"),
                            ("expanse_ordered_over_btreemap", "expanse_ordered_over_qp_trie",
                             "expanse_ordered_over_expanse_direct", DERIVED_NAME)) + [""]

        m = mem[0] or mem[1]
        if m is not None:
            mr = memory_rows(m)
            same = (mem[0] is not None and mem[1] is not None
                    and mem[0]["memory"] == mem[1]["memory"])
            out += ["## Live heap after the build", "",
                    f"Workload `dns_memory` {measured_tag(mem)}. Requested bytes per name of "
                    f"everything the build left live (exact counts, no interval), with "
                    f"`mem_used()` per name beside it for the Expanse arms. "
                    + ("The two dispatches' counts are identical." if same else
                       "One dispatch is committed." if None in mem else
                       "THE TWO DISPATCHES' COUNTS DIFFER; the table shows dispatch 1."), "",
                    "| n | order | `expanse_ordered` | its `mem_used` | `expanse_direct` | "
                    "its `mem_used` | `btreemap` | `qp_trie` |", "|---|---|---|---|---|---|---|---|"]
            for n in sorted({k[0] for k in mr}):
                for order in ORDERS:
                    def b(arm, field="requested_bytes"):
                        return f"{mr[(n, order, arm)][field] / n:.2f}"
                    out.append(f"| {n_fmt(n)} | {order} | {b('expanse_ordered')} | "
                               f"{b('expanse_ordered', 'mem_used')} | {b('expanse_direct')} | "
                               f"{b('expanse_direct', 'mem_used')} | {b('btreemap')} | {b('qp_trie')} |")
            out.append("")
            bounds = m.get("derived", {}).get("bounds", [])
            if bounds:
                out += ["Derived by `scripts/dns_name_bounds.py` for the same names (E1), per name:", "",
                        "| n | `expanse_ordered` lower bound on `mem_used` | `expanse_direct` lower bound | "
                        "`BTreeMap` bounds |", "|---|---|---|---|"]
                for d in bounds:
                    n = d["population"]
                    lo, hi = d["btreemap_bytes_bounds"]
                    out.append(f"| {n_fmt(n)} | {d['expanse_ordered']['mem_used_lower_bound'] / n:.2f} | "
                               f"{d['expanse_direct']['mem_used_lower_bound'] / n:.2f} | "
                               f"{lo / n:.1f} to {hi / n:.1f} |")
                out.append("")

        c = conc[0] or conc[1]
        if c is not None:
            pin = c["provenance"].get("core_pin")
            out += ["## Predecessor from concurrent readers", "",
                    f"Workload `dns_predecessor_concurrent` {measured_tag(conc)}, core pin `{pin}`, "
                    f"n = {n_fmt(c['throughput'][0]['population'])}, sorted build, no writer. "
                    f"S(W) is throughput at W readers over throughput at one reader, paired per "
                    f"round, with its BCa 95% interval, dispatch 1 then dispatch 2. These cells "
                    f"are comparable with each other and with nothing taken under another pin "
                    f"(METHODOLOGY.md §5). `clone_per_reader` holds one copy of the map per "
                    f"reader (A1.1).", "",
                    "| arm | W | Mops/s (dispatch 1) | S(W) |", "|---|---|---|---|"]
            for cell in c["throughput"]:
                ivs = scaling(conc, cell["arm"], cell["readers"])
                out.append(f"| `{cell['arm']}` | {cell['readers']} | {cell['ops_per_s'] / 1e6:.3f} | "
                           f"{' · '.join(iv_fmt(iv) for iv in ivs)} |")
            ratios = [None if a is None else a["clone_per_reader_over_sync_locked"].get("8")
                      for a in conc]
            out += ["", f"Throughput of `clone_per_reader` over `sync_locked` at W = 8, same "
                    f"workload and pin: {' · '.join(iv_fmt(iv) for iv in ratios)}. "
                    f"METHODOLOGY.md §5 reopens an optimistic predecessor only if the lower bound "
                    f"is at least 2 and a caller cannot use snapshots; the suite measures the "
                    f"first condition only.", ""]
            if V["C3"] != "PASS":
                out += [f"C3, the control, is {V['C3']}: the one-shot `get` does not scale under this "
                        f"pin. By METHODOLOGY.md §5, C1 therefore says nothing about the lock. "
                        f"`sync_reader_get` (A1.2) makes the same lookups through a reader each "
                        f"thread registers once; its S(W) rows above show what the per-call "
                        f"registration costs. It carries no prediction.", ""]

    if c_any:
        out += c_section(C, PRE)
    if b_any:
        out += b_section(B, PRE)
    if b_any and c_any:
        out += spread_section(C, B)
    if d_any:
        out += d_section(D, V)
    if e_any:
        out += d_section(E, V, "A6")
    if f_any:
        out += d_section(F, V, "A7", later=g_any)
    out += a8_section(results)
    if g_any:
        out += d_section(G, V, "A9", g_mem=g_mem, later=h_any)
    if h_any:
        out += d_section(H, V, "A10", g_mem=h_mem, l1=l1_text, walk=walk_line(results),
                         decode=" ".join(x for x in (decode_line(results),
                                                     remeasured_line(results, V, H)) if x))
    if i_any:
        out += a11_section(i_mem, V)
    out += a12_section(results)
    out += knot_share_section(results)

    out += ["## Reproduce", "",
            "```bash", "docs/benchmarks/dns_names/run.sh          # full run, on the Linux reference host",
            "docs/benchmarks/dns_names/run.sh --quick  # smoke run into results/quick/ (gitignored)",
            "git submodule update --init --depth 1 third_party/knot",
            "docs/benchmarks/dns_names/run.sh --c-arms # the C qp-trie arm (A3), same host",
            "docs/benchmarks/dns_names/run.sh --c-arms --bind  # with BIND 9's (A4); downloads and builds BIND",
            "docs/benchmarks/dns_names/run.sh --c-arms --dns   # the DNS name map against both (A11; A5 to A10 before it)",
            "python3 docs/benchmarks/dns_names/scripts/generate_readme.py", "```", "",
            "On a pull request, `/benchmark dns_names` runs the same runner on the bare-metal "
            "host and `/benchmark dns_names_c` and `/benchmark dns_names_c_bind` the C-arm modes. The harnesses are "
            "`crates/expanse/benches/dns_*.rs` and, for A3, "
            "`crates/expanse-dns-bench/src/bin/dns_c_*.rs`; each carries its `# Workload shape` "
            "table.", ""]
    return "\n".join(mark_foreign_retirements(out))


def mark_foreign_retirements(lines: list[str]) -> list[str]:
    """Mark a measured figure that coincides with one another suite retired.

    `.github/superseded-figures.json` matches a retired figure by its digits, so a ratio
    measured here can equal one. Such a line gets the gate's allow marker, naming the entry
    it coincides with. An entry whose id names this suite is never marked: that one is ours
    to retract.
    """
    import re
    registry = json.loads((BASE.parents[2] / ".github" / "superseded-figures.json")
                          .read_text(encoding="utf-8"))
    foreign = [(item["id"], [re.compile(p, re.IGNORECASE) for p in item.get("patterns", [])])
               for item in registry.get("figures", []) if "dns" not in item["id"]]
    out = []
    for line in lines:
        ids = sorted({fid for fid, pats in foreign if any(p.search(line) for p in pats)})
        if ids and line.startswith("- "):
            line += (" <!-- docs-lint: allow (measured in this suite; the digits coincide with "
                     f"the retired figure {', '.join(ids)}) -->")
        out.append(line)
    return out


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--check", action="store_true",
                    help="exit non-zero if README.md differs from what the artifacts produce")
    ap.add_argument("--results", type=Path, default=RESULTS,
                    help="read artifacts from this directory and print the page (never written)")
    args = ap.parse_args(argv)
    text = render(args.results)
    if args.results != RESULTS:
        print(text)
        return 0
    if args.check:
        if not README_PATH.is_file() or README_PATH.read_text(encoding="utf-8") != text:
            print("docs/benchmarks/dns_names/README.md is out of date: run "
                  "python3 docs/benchmarks/dns_names/scripts/generate_readme.py", file=sys.stderr)
            return 1
        print("dns_names README.md matches its artifacts")
        return 0
    README_PATH.write_text(text, encoding="utf-8")
    print(f"wrote {README_PATH}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
