# stress-ng × Judy: Expanse as a runtime libJudy replacement

stress-ng's `judy` and `sparsematrix` stressors run one binary against stock libJudy and against `libexpanse`. The library is swapped through `libJudy.so.1` and nothing else changes. This suite is item 4 of [#1666](https://github.com/orieg/expanse/issues/1666): the re-measure after the packaging fix (#1667), the Callgrind arms (#1668) and the documented small-array floor (#1669).

- **Pre-registration:** [`METHODOLOGY.md`](METHODOLOGY.md). It was committed before the first timed process of this measurement and is never edited to match outcomes.
- **Status:** both hosts have been measured (below), the second with the governor change and the paused CI runner that METHODOLOGY.md §3 makes conditional on approval.
- **Scope of the results:** every cell where libexpanse matches or beats stock is a `judy` or `sparsematrix --sparsematrix-method judy` cell, which holds one array per worker. Those cells say nothing for programs that keep many small JudyL arrays. That shape is the `sng_sm_hashjudy_*` cells, which are this suite's largest loss and remain one on main: puts 0.105–0.157× stock's rate, peak memory 49.4–77.2× ([The hashjudy cells on main](#the-hashjudy-cells-on-main), where each figure carries its interval and artifact). The two fixes measured since are recorded below as failed pre-registrations, not shipped (Refs [#1742](https://github.com/orieg/expanse/issues/1742)).
- **Review:** no independent, non-LLM review has been done. #1666 item 4 requires one before any statement to stress-ng or to distribution packagers. A reviewer starts at the [review kit](#review-kit); this file's other sections are the full record and need not be read in order.

## Review kit

For a reviewer from outside the project ([#1858](https://github.com/orieg/expanse/issues/1858)). The project's own agents designed this comparison, ran it and wrote it up. The question for a reviewer is whether the evidence supports the claims in the table below, and above all where it does not.

### The claims

E, N and S are the pre-registered libexpanse build, a later libexpanse build and stock libJudy. Every rate is stress-ng's own; above 1 means libexpanse is faster. For `max-rss`, above 1 means it uses more memory.

| # | Claim | Evidence | Status of the evidence |
|---|---|---|---|
| 1 | libexpanse is **not** "performance-neutral or better" for stress-ng's Judy stressors: 26 of 52 cell-metrics lose by more than 5%, the same 26 on both hosts | [Reference host](#results-reference-host), [second host](#results-second-host); `results/baseline_{ref,zen5}_run{1,2}.json` | Pre-registered. libexpanse at `6ec29a656` |
| 2 | On one array per worker, a later build beats or ties stock on every rate at 1 Ki and 256 Ki keys (a tie is METHODOLOGY.md §8's EQUIVALENT). At 4 Mi keys its inserts (0.951–0.993×) and deletes (0.927–0.962×) lose (workload: `sng_judy_4m`) | [The #1679 criterion on main](#the-1679-criterion-on-main); `results/diagnostic_delete_main_ref_run{1,2}.json` | Not pre-registered, reference host only. libexpanse at `5f4892932` |
| 3 | On the sparse matrix kept in one array, that build wins every put. Its gets win only on the big matrix with one worker (1.136–1.138×) and lose elsewhere (0.936–0.994×) (workloads: `sng_sm_judy_default`, `sng_sm_judy_big`) | [The sparsematrix cells on main](#the-sparsematrix-cells-on-main); `results/diagnostic_sm_main_ref_run{1,2}.json` | As claim 2 |
| 4 | On many small arrays libexpanse loses badly: puts at 0.105–0.157× stock's rate, 49–77× its peak memory (workloads: `sng_sm_hashjudy_default`, `sng_sm_hashjudy_big`) | [The hashjudy cells on main](#the-hashjudy-cells-on-main); `results/diagnostic_hj_main_ref_run{1,2}.json` | As claim 2, at `aacc1add4`. The pre-registered runs show the same loss on both hosts |

"On main" in those section titles means main on the day of the run. The engine and C ABI sources have changed since, so claims 2 to 4 describe the commits named, not the current release.

### What to read

1. [`METHODOLOGY.md`](METHODOLOGY.md) §1 to §9: the question, the inputs, the workloads, the decision rule and the predictions. §11 onwards records later experiments and is not needed.
2. The four evidence sections in the table above.
3. [What we already know is weak](#what-we-already-know-is-weak), below.

### Check the arithmetic

This needs a checkout and Python 3. It uses no network, no build and no third-party package:

```bash
python3 docs/benchmarks/stressng_comparison/scripts/review_check.py --table
```

It starts from the value of every single stress-ng process in the committed artifacts. From those it recomputes each ratio, interval and verdict, and compares them with the stored ones; for the pre-registered runs it also compares them with the tables in this file. It then repeats the verdicts with a second interval, a Welch t interval that shares no code with the first, and marks each cell where the two disagree. There are two: the 4 Mi finds at W = 2 in the reference host's pre-registered runs, and the 1 Ki finds at W = 4 in claim 2's.

It cannot show that the recorded values are what stress-ng printed on our hosts. Only the next check bears on that.

### Repeat the comparison on another machine

This compares the distribution's stress-ng and libJudy with a released libexpanse package. In an x86-64 `ubuntu:24.04` container or machine, as root and in an empty directory:

```bash
apt-get update && apt-get install -y stress-ng curl
```

```bash
curl -fsSL --remote-name-all https://github.com/orieg/expanse/releases/download/v0.20.0/{SHA256SUMS,libexpanse1_0.20.0_amd64.deb,libjudy-compat_0.20.0_amd64.deb}
```

```bash
sha256sum --check --ignore-missing SHA256SUMS && for p in *.deb; do dpkg-deb -x "$p" expanse; done
```

**Check which library loads before timing anything.** The first command must name the system's `libJudy.so.1` and the second one under `expanse/`. With a wrong path the second silently falls back to stock, and the comparison then reads as parity:

```bash
ldd "$(command -v stress-ng)" | grep Judy
```

```bash
LD_LIBRARY_PATH=$PWD/expanse/usr/lib/x86_64-linux-gnu ldd "$(command -v stress-ng)" | grep Judy
```

Then alternate the two libraries on one cell where libexpanse should win and one where it should lose badly:

```bash
for round in 1 2 3 4 5; do for lib in "" "$PWD/expanse/usr/lib/x86_64-linux-gnu"; do
  echo "== round $round, library: ${lib:-stock}"
  LD_LIBRARY_PATH=$lib stress-ng --judy 1 --judy-size 262144 --judy-ops 40 --metrics -t 300
  LD_LIBRARY_PATH=$lib stress-ng --sparsematrix 1 --sparsematrix-method hashjudy --sparsematrix-ops 100 --seed 12345 --metrics -t 300
done; done
```

The stress-ng version, the stock build, the libexpanse build and the hardware all differ from ours, so the magnitudes will too. The directions are what to compare: the first command's inserts and finds higher with libexpanse, the second's puts far lower and its `RSS Max` far higher. A direction that comes out the other way is a finding.

[Reproduce](#reproduce) has the commands for the full comparison. `run.sh` accepts only our two hosts' core pins, so another machine needs its own entry in that script's `HOST_LABEL` case.

### What we already know is weak

- **Self-review only.** The reference-host predictions were written with the results of an earlier evaluation of the same cells in hand (METHODOLOGY.md §9). They are a replication, not a blind test.
- **The strongest claims for libexpanse have the weakest evidence.** The delete and get improvements since the pre-registered runs (claims 2 and 3) were measured outside the pre-registration and on one host. Those builds were not run on the second host; a later candidate build was, in [a separate experiment](#third-pre-registration-the-exact-count-out-of-line-1679-1684).
- **Small samples.** Each run has 10 or 12 processes per library and cell, minus any discarded because other work was running on the host. The artifacts mark every discarded process.
- **The two runs are close together.** Each pair ran one directly after the other on the same machine, with the same files. They show run-to-run noise, not day-to-day or build-to-build variation. Build-to-build variation is real: two libexpanse builds with the same `JudyLGet` instructions gave a win and a loss on the 1 Ki finds ([Against the predictions](#against-the-predictions-methodologymd-9)).
- **No correction for multiple comparisons.** Each host has 52 verdicts, each at the 95% level in both runs.
- **The thresholds are ours.** Parity is ±5%, and the headline counts only losses beyond 5%. On the reference host 32 cells lose, of which claim 1 counts 26.
- **One stock build.** Stock libJudy is Ubuntu 22.04's package. Other builds of it perform differently.
- **Raw output is not committed.** The artifacts hold the numbers the driver parsed from stress-ng's output, plus load readings and file hashes. The output itself and the two library files are not in the repository.
- **stress-ng leaks in one method.** `hashjudy` never frees its arrays. That inflates the memory ratio of the `default` cell, and [an added free](#the-hashjudy-cells-on-main) cuts it from about 49× to 4.6× at W = 4. The `big` cell does not change.
- **One timer disagreement.** On the second host, wall-clock time and stress-ng's own rate differ by about 6% on `sng_sm_hashjudy_default` at W = 4. The cause was not measured.
- **Memory at one worker only.** The memory tables cover W = 1. The rows for more workers are in the artifacts.
- **Speed, not correctness.** Beyond stress-ng's own checks while it runs, nothing here tests that results are right. That is a separate body of evidence ([docs/COMPAT.md](../../COMPAT.md)).

### Questions for the reviewer

1. Does the evidence support each claim as worded? Which would you reword, and how?
2. Is swapping the library through `LD_LIBRARY_PATH` a fair comparison? Does anything besides the library differ between the two sides?
3. Are the sample sizes, discard rules and decision rule adequate for the verdicts drawn from them?
4. Do the losses get the same prominence as the wins, here and in the [top-level README](../../../README.md#verified-in-real-projects)?
5. What would you need to see before telling a stress-ng user or a distribution packager that this library is a reasonable replacement?

### Recording the review

Post it as a comment on [#1858](https://github.com/orieg/expanse/issues/1858). Please include:

- the commit you reviewed, and which of the two checks you ran;
- an answer or a "did not look" for each question;
- any connection to this project, to libJudy, to stress-ng or to a distribution's packaging of them;
- whether an AI tool wrote or shaped any of it. The point of this review is a human judgement.

An unfavourable review is as useful as a favourable one, and it is recorded the same way. Corrections that follow from it land in this file. **Please do not quote or describe libJudy's source code** in the review: this is a clean-room project, and its contributors may not be exposed to that source ([`CONTRIBUTING.md`](../../../CONTRIBUTING.md)).

## Results: reference host

(measured: reference host Intel Core i9-12900F, P-cores pinned one SMT sibling each `0,2,4,6,8,10,12,14`, governor `powersave` on every pinned CPU, Linux 6.8, harness `1b71c3546`, libexpanse from main `6ec29a656`; artifacts `results/baseline_ref_run1.json`, `results/baseline_ref_run2.json`; workloads: each row's `workload_id`)

### Host hygiene

- **Dispatch:** both runs held the host bench lock. No bench workflow was in flight at dispatch.
- **Early dispatch:** the launcher's time check failed, so both runs started at 23:49 UTC rather than the booked 00:19. They ran from 23:49:16 to 00:02:51 UTC, between two runs of the host's hourly maintenance job, which the booked slot existed to avoid.
- **Load:** 800 processes ran, with 0 non-zero exits and 0 stress-ng failures.
  - Run 1: foreign load median 0.00, max 0.07 core-equivalents.
  - Run 2: 1 process discarded at 1.08 core-equivalents (`sng_sm_hashjudy_default`, W = 1, arm S, round 5), leaving 9 valid samples in that cell-arm.
  - Max load1 was 4.90 and 4.38, against a void threshold of 12.
- **Library proof:** each run's provenance carries the `/proc/<worker>/maps` proof. Arm S mapped `libJudy.so.1.0.3`; arm E mapped `libexpanse.so.1.0.0`.

### Primary metrics (E/S, higher means Expanse is faster)

**Superseded for the `sng_judy_*` rows** by [The #1679 criterion on main](#the-1679-criterion-on-main) (reference host). These rows measure libexpanse at `6ec29a656`, before #1708, #1719 and #1720. They stay as the pre-registered record.
**Superseded for the `sng_sm_judy_*` rows** by [The sparsematrix cells on main](#the-sparsematrix-cells-on-main) (reference host). They measure `6ec29a656`, before #1705, #1708, #1719 and #1720, and stay as the pre-registered record.
**Re-measured for the `sng_sm_hashjudy_*` rows** by [The hashjudy cells on main](#the-hashjudy-cells-on-main) (reference host). Every verdict replicates on main, and every N/S figure there lies within 4.1% of either run's E/S figure here (the widest, `big` gets at W = 1).

| workload | W | metric | run 1 E/S [BCa 95%] | run 2 E/S [BCa 95%] | verdict |
|---|---|---|---|---|---|
| `sng_judy_1k` | 1 | `judy-delete-operations-per-sec` | 0.814 [0.813, 0.816] | 0.816 [0.814, 0.817] | SLOWER |
| `sng_judy_1k` | 1 | `judy-find-operations-per-sec` | 0.962 [0.956, 0.967] | 0.966 [0.962, 0.973] | SLOWER |
| `sng_judy_1k` | 1 | `judy-insert-operations-per-sec` | 1.105 [1.095, 1.110] | 1.108 [1.104, 1.112] | FASTER |
| `sng_judy_1k` | 2 | `judy-delete-operations-per-sec` | 0.816 [0.812, 0.820] | 0.818 [0.813, 0.823] | SLOWER |
| `sng_judy_1k` | 2 | `judy-find-operations-per-sec` | 0.958 [0.953, 0.963] | 0.964 [0.958, 0.969] | SLOWER |
| `sng_judy_1k` | 2 | `judy-insert-operations-per-sec` | 1.111 [1.105, 1.116] | 1.114 [1.107, 1.121] | FASTER |
| `sng_judy_1k` | 4 | `judy-delete-operations-per-sec` | 0.813 [0.809, 0.817] | 0.816 [0.811, 0.821] | SLOWER |
| `sng_judy_1k` | 4 | `judy-find-operations-per-sec` | 0.957 [0.951, 0.962] | 0.958 [0.953, 0.964] | SLOWER |
| `sng_judy_1k` | 4 | `judy-insert-operations-per-sec` | 1.100 [1.094, 1.106] | 1.107 [1.100, 1.114] | FASTER |
| `sng_judy_1k` | 8 | `judy-delete-operations-per-sec` | 0.815 [0.812, 0.817] | 0.813 [0.811, 0.814] | SLOWER |
| `sng_judy_1k` | 8 | `judy-find-operations-per-sec` | 0.955 [0.948, 0.958] | 0.956 [0.953, 0.958] | SLOWER |
| `sng_judy_1k` | 8 | `judy-insert-operations-per-sec` | 1.116 [1.110, 1.119] | 1.117 [1.115, 1.118] | FASTER |
| `sng_judy_256k` | 1 | `judy-delete-operations-per-sec` | 0.752 [0.737, 0.772] | 0.746 [0.728, 0.762] | SLOWER |
| `sng_judy_256k` | 1 | `judy-find-operations-per-sec` | 1.142 [1.121, 1.168] | 1.111 [1.097, 1.126] | FASTER |
| `sng_judy_256k` | 1 | `judy-insert-operations-per-sec` | 1.138 [1.117, 1.167] | 1.139 [1.115, 1.161] | FASTER |
| `sng_judy_256k` | 2 | `judy-delete-operations-per-sec` | 0.760 [0.748, 0.775] | 0.763 [0.751, 0.773] | SLOWER |
| `sng_judy_256k` | 2 | `judy-find-operations-per-sec` | 1.136 [1.123, 1.152] | 1.132 [1.116, 1.151] | FASTER |
| `sng_judy_256k` | 2 | `judy-insert-operations-per-sec` | 1.153 [1.139, 1.170] | 1.160 [1.142, 1.176] | FASTER |
| `sng_judy_256k` | 4 | `judy-delete-operations-per-sec` | 0.766 [0.759, 0.772] | 0.768 [0.763, 0.772] | SLOWER |
| `sng_judy_256k` | 4 | `judy-find-operations-per-sec` | 1.117 [1.108, 1.125] | 1.122 [1.113, 1.130] | FASTER |
| `sng_judy_256k` | 4 | `judy-insert-operations-per-sec` | 1.175 [1.160, 1.185] | 1.180 [1.172, 1.189] | FASTER |
| `sng_judy_256k` | 8 | `judy-delete-operations-per-sec` | 0.779 [0.776, 0.782] | 0.780 [0.778, 0.783] | SLOWER |
| `sng_judy_256k` | 8 | `judy-find-operations-per-sec` | 1.110 [1.107, 1.113] | 1.105 [1.101, 1.108] | FASTER |
| `sng_judy_256k` | 8 | `judy-insert-operations-per-sec` | 1.177 [1.171, 1.179] | 1.173 [1.170, 1.177] | FASTER |
| `sng_judy_4m` | 1 | `judy-delete-operations-per-sec` | 0.644 [0.639, 0.649] | 0.641 [0.638, 0.646] | SLOWER |
| `sng_judy_4m` | 1 | `judy-find-operations-per-sec` | 0.997 [0.965, 1.050] | 1.049 [0.999, 1.098] | INCONCLUSIVE |
| `sng_judy_4m` | 1 | `judy-insert-operations-per-sec` | 0.882 [0.877, 0.890] | 0.884 [0.879, 0.890] | SLOWER |
| `sng_judy_4m` | 2 | `judy-delete-operations-per-sec` | 0.646 [0.643, 0.650] | 0.649 [0.645, 0.654] | SLOWER |
| `sng_judy_4m` | 2 | `judy-find-operations-per-sec` | 0.999 [0.964, 1.029] | 1.020 [0.989, 1.047] | EQUIVALENT |
| `sng_judy_4m` | 2 | `judy-insert-operations-per-sec` | 0.880 [0.877, 0.883] | 0.882 [0.873, 0.890] | SLOWER |
| `sng_judy_4m` | 4 | `judy-delete-operations-per-sec` | 0.640 [0.636, 0.645] | 0.640 [0.635, 0.644] | SLOWER |
| `sng_judy_4m` | 4 | `judy-find-operations-per-sec` | 1.034 [1.008, 1.054] | 1.061 [1.049, 1.071] | FASTER |
| `sng_judy_4m` | 4 | `judy-insert-operations-per-sec` | 0.880 [0.876, 0.885] | 0.882 [0.878, 0.887] | SLOWER |
| `sng_judy_4m` | 8 | `judy-delete-operations-per-sec` | 0.644 [0.643, 0.646] | 0.644 [0.643, 0.645] | SLOWER |
| `sng_judy_4m` | 8 | `judy-find-operations-per-sec` | 1.074 [1.072, 1.075] | 1.075 [1.074, 1.077] | FASTER |
| `sng_judy_4m` | 8 | `judy-insert-operations-per-sec` | 0.891 [0.888, 0.893] | 0.893 [0.892, 0.895] | SLOWER |
| `sng_sm_hashjudy_big` | 1 | `hashjudy-gets-per-sec` | 0.419 [0.409, 0.426] | 0.435 [0.423, 0.462] | SLOWER |
| `sng_sm_hashjudy_big` | 1 | `hashjudy-puts-per-sec` | 0.105 [0.105, 0.106] | 0.107 [0.105, 0.109] | SLOWER |
| `sng_sm_hashjudy_big` | 4 | `hashjudy-gets-per-sec` | 0.485 [0.484, 0.487] | 0.486 [0.484, 0.488] | SLOWER |
| `sng_sm_hashjudy_big` | 4 | `hashjudy-puts-per-sec` | 0.126 [0.125, 0.126] | 0.127 [0.126, 0.127] | SLOWER |
| `sng_sm_hashjudy_default` | 1 | `hashjudy-gets-per-sec` | 1.327 [1.323, 1.331] | 1.328 [1.325, 1.332] | FASTER |
| `sng_sm_hashjudy_default` | 1 | `hashjudy-puts-per-sec` | 0.153 [0.153, 0.154] | 0.154 [0.153, 0.155] | SLOWER |
| `sng_sm_hashjudy_default` | 4 | `hashjudy-gets-per-sec` | 1.308 [1.301, 1.314] | 1.316 [1.310, 1.322] | FASTER |
| `sng_sm_hashjudy_default` | 4 | `hashjudy-puts-per-sec` | 0.146 [0.145, 0.147] | 0.146 [0.145, 0.147] | SLOWER |
| `sng_sm_judy_big` | 1 | `judy-gets-per-sec` | 0.673 [0.669, 0.676] | 0.674 [0.672, 0.676] | SLOWER |
| `sng_sm_judy_big` | 1 | `judy-puts-per-sec` | 1.089 [1.087, 1.091] | 1.090 [1.087, 1.092] | FASTER |
| `sng_sm_judy_big` | 8 | `judy-gets-per-sec` | 0.833 [0.832, 0.834] | 0.832 [0.831, 0.833] | SLOWER |
| `sng_sm_judy_big` | 8 | `judy-puts-per-sec` | 1.164 [1.159, 1.167] | 1.163 [1.158, 1.165] | FASTER |
| `sng_sm_judy_default` | 1 | `judy-gets-per-sec` | 0.630 [0.627, 0.633] | 0.626 [0.624, 0.629] | SLOWER |
| `sng_sm_judy_default` | 1 | `judy-puts-per-sec` | 0.957 [0.956, 0.958] | 0.958 [0.956, 0.959] | SLOWER |
| `sng_sm_judy_default` | 8 | `judy-gets-per-sec` | 0.628 [0.627, 0.630] | 0.629 [0.628, 0.631] | SLOWER |
| `sng_sm_judy_default` | 8 | `judy-puts-per-sec` | 0.957 [0.956, 0.958] | 0.956 [0.954, 0.957] | SLOWER |

### Against the predictions (METHODOLOGY.md §9)

- **R2 holds.** H is NOT MET, through the same 26 cell-metrics as at `82eb56af`:
  - every delete;
  - every 4m insert;
  - every `sparsematrix judy` get;
  - every `hashjudy` put, and the `hashjudy` big gets.
- **R1 fails in 5 of 52 primary cell-metrics.**
  - The four `sng_judy_1k` finds were FASTER at `82eb56af` (1.081–1.087×) and are SLOWER here (0.955–0.966× in both runs).
  - `sng_judy_4m` find at W = 2 moves from INCONCLUSIVE to EQUIVALENT.
  - The other 47 verdicts replicate.
- **The stock arm reproduced; the Expanse arm's finds did not.** Arm S's rates match the `82eb56af` evaluation to within 0.1%: `sng_judy_1k` W = 1 find was 100.64 M ops/s then and 100.60 M now. Arm E's finds fell: 109.14 M → 96.97 M at 1k, 96.35 M → 88.63 M at 256k, W = 1. Its inserts (34.56 M → 34.76 M) and deletes (29.34 M → 29.14 M) did not move. These are per-arm means over both runs, from the raw rows of both evaluations.
- **Cause: a hypothesis, unmeasured.** The engine source is unchanged on this path (METHODOLOGY.md §2).
  - `JudyLGet` is byte-for-byte the same 107 instructions in both libraries, with operands normalised (`objdump -d`).
  - It starts 0x60 bytes later in the current library, at offset 48 of a 64-byte line instead of 16. #1673 added code ahead of it in `compat.rs`.
  - Code placement is the leading hypothesis. No PMU counter was taken, so it is not established.
  - An A/B of the two library files on the 1k find cell tests part of it, as a diagnostic outside this pre-registration (below).

### stress-ng bogo-ops/s (secondary)

| workload | W | metric | run 1 E/S [BCa 95%] | run 2 E/S [BCa 95%] | verdict |
|---|---|---|---|---|---|
| `sng_judy_1k` | 1 | `bogo-ops-per-second-real-time` | 0.949 [0.945, 0.951] | 0.951 [0.949, 0.953] | |
| `sng_judy_1k` | 2 | `bogo-ops-per-second-real-time` | 0.951 [0.947, 0.956] | 0.954 [0.948, 0.960] | |
| `sng_judy_1k` | 4 | `bogo-ops-per-second-real-time` | 0.946 [0.941, 0.951] | 0.950 [0.944, 0.955] | |
| `sng_judy_1k` | 8 | `bogo-ops-per-second-real-time` | 0.952 [0.947, 0.954] | 0.952 [0.951, 0.953] | |
| `sng_judy_256k` | 1 | `bogo-ops-per-second-real-time` | 0.927 [0.910, 0.950] | 0.920 [0.901, 0.939] | |
| `sng_judy_256k` | 2 | `bogo-ops-per-second-real-time` | 0.935 [0.923, 0.952] | 0.939 [0.925, 0.952] | |
| `sng_judy_256k` | 4 | `bogo-ops-per-second-real-time` | 0.944 [0.935, 0.951] | 0.947 [0.941, 0.953] | |
| `sng_judy_256k` | 8 | `bogo-ops-per-second-real-time` | 0.951 [0.949, 0.953] | 0.950 [0.948, 0.952] | |
| `sng_judy_4m` | 1 | `bogo-ops-per-second-real-time` | 0.768 [0.762, 0.775] | 0.771 [0.764, 0.778] | |
| `sng_judy_4m` | 2 | `bogo-ops-per-second-real-time` | 0.768 [0.763, 0.772] | 0.773 [0.767, 0.780] | |
| `sng_judy_4m` | 4 | `bogo-ops-per-second-real-time` | 0.767 [0.762, 0.772] | 0.770 [0.766, 0.775] | |
| `sng_judy_4m` | 8 | `bogo-ops-per-second-real-time` | 0.777 [0.775, 0.778] | 0.777 [0.777, 0.778] | |
| `sng_sm_hashjudy_big` | 1 | `bogo-ops-per-second-real-time` | 0.175 [0.172, 0.177] | 0.180 [0.176, 0.186] | |
| `sng_sm_hashjudy_big` | 4 | `bogo-ops-per-second-real-time` | 0.238 [0.237, 0.239] | 0.239 [0.238, 0.240] | |
| `sng_sm_hashjudy_default` | 1 | `bogo-ops-per-second-real-time` | 0.282 [0.281, 0.283] | 0.283 [0.282, 0.283] | |
| `sng_sm_hashjudy_default` | 4 | `bogo-ops-per-second-real-time` | 0.267 [0.266, 0.269] | 0.268 [0.267, 0.270] | |
| `sng_sm_judy_big` | 1 | `bogo-ops-per-second-real-time` | 0.816 [0.813, 0.818] | 0.817 [0.815, 0.818] | |
| `sng_sm_judy_big` | 8 | `bogo-ops-per-second-real-time` | 0.957 [0.955, 0.958] | 0.956 [0.954, 0.957] | |
| `sng_sm_judy_default` | 1 | `bogo-ops-per-second-real-time` | 0.756 [0.754, 0.758] | 0.754 [0.752, 0.756] | |
| `sng_sm_judy_default` | 8 | `bogo-ops-per-second-real-time` | 0.755 [0.754, 0.757] | 0.755 [0.754, 0.757] | |

### Resident memory at W = 1 (stress-ng `max-rss`, E/S)

| workload | W | metric | run 1 E/S [BCa 95%] | run 2 E/S [BCa 95%] | verdict |
|---|---|---|---|---|---|
| `sng_judy_1k` | 1 | `max-rss` | 1.428 [1.371, 1.454] | 1.388 [1.339, 1.421] | |
| `sng_judy_256k` | 1 | `max-rss` | 1.046 [1.039, 1.055] | 1.045 [1.036, 1.051] | |
| `sng_judy_4m` | 1 | `max-rss` | 1.007 [1.006, 1.008] | 1.007 [1.006, 1.008] | |
| `sng_sm_hashjudy_big` | 1 | `max-rss` | 77.185 [77.013, 77.359] | 77.341 [77.112, 77.594] | |
| `sng_sm_hashjudy_default` | 1 | `max-rss` | 49.425 [49.294, 49.559] | 49.303 [49.149, 49.510] | |
| `sng_sm_judy_big` | 1 | `max-rss` | 1.218 [1.211, 1.226] | 1.221 [1.214, 1.229] | |
| `sng_sm_judy_default` | 1 | `max-rss` | 1.248 [1.225, 1.268] | 1.247 [1.205, 1.282] | |

`hashjudy`'s 49× and 77× come from the small-array floor that #1669 documents, multiplied by stress-ng's own leak (`hashjudy_destroy` calls no `JLFA`). At 1k keys, RSS is dominated by the stress-ng process itself.
**Corrected by measurement** ([The hashjudy cells on main](#the-hashjudy-cells-on-main)): the leak multiplies only `default`'s figure. With `JLFA` added, `default` falls to 4.6× at W = 4. `big` stays at 77×: each `big` worker runs one bogo op, so the leak cannot raise its peak.

### Timer cross-check

The outside wall-clock ratio agrees with the inverse of stress-ng's bogo-ops/s ratio to within 5% in every cell of both runs.

## Results: second host

(measured: second host AMD Ryzen 9 9955HX (Zen 5, 16 cores, 32 threads), CPUs `0-7` pinned, governor `performance` on every CPU (`amd-pstate-epp`, EPP `performance`), Linux 6.8, harness `668bf4a58`, the same stress-ng binary, stock libJudy and libexpanse file as the reference host (sha256 `490c0595…`, `76f121a8…`, `da5814a7…`); artifacts `results/baseline_zen5_run1.json`, `results/baseline_zen5_run2.json`; workloads: each row's `workload_id`)

This is the second host's result, kept apart from the reference host's. No figure below is pooled with the tables above. The harness's timed path is the one the reference host ran: `3b17913df` moved the library proof into a function and changed nothing it runs.

### Host hygiene

- **Dispatch:** no bench workflow was in flight and the host's CI runner had no job. Both runs held the host bench lock once for the pair, from 16:04:19 to 16:17:50 UTC.
- **Host changes for the timed rounds only (METHODOLOGY.md §3):** the governor went from `powersave` to `performance` on all 32 CPUs, and the host's other CI runner container was stopped. A trap restored both on exit, and both were read back equal to the state recorded before the change: the governor and EPP of every CPU, and the container running with restart policy `unless-stopped`.
- **Load:** 800 processes ran, with 0 non-zero exits, 0 stress-ng failures and none discarded.
  - Foreign load median 0.01 core-equivalents in both runs; max 0.30 in run 1 and 0.17 in run 2.
  - Max load1 was 4.77 and 5.59, against a void threshold of 16.
  - The host's periodic deployment check and statistics collector were not paused. No process crossed the discard limit.
- **Library proof:** arm S mapped `libJudy.so.1.0.3`; arm E mapped `libexpanse.so.1.0.0`.

### Primary metrics (E/S, higher means Expanse is faster)

| workload | W | metric | run 1 E/S [BCa 95%] | run 2 E/S [BCa 95%] | verdict |
|---|---|---|---|---|---|
| `sng_judy_1k` | 1 | `judy-delete-operations-per-sec` | 0.799 [0.796, 0.802] | 0.801 [0.800, 0.803] | SLOWER |
| `sng_judy_1k` | 1 | `judy-find-operations-per-sec` | 1.140 [1.123, 1.151] | 1.150 [1.145, 1.153] | FASTER |
| `sng_judy_1k` | 1 | `judy-insert-operations-per-sec` | 1.193 [1.186, 1.213] | 1.185 [1.180, 1.188] | FASTER |
| `sng_judy_1k` | 2 | `judy-delete-operations-per-sec` | 0.803 [0.801, 0.805] | 0.801 [0.798, 0.804] | SLOWER |
| `sng_judy_1k` | 2 | `judy-find-operations-per-sec` | 1.149 [1.141, 1.156] | 1.145 [1.134, 1.150] | FASTER |
| `sng_judy_1k` | 2 | `judy-insert-operations-per-sec` | 1.188 [1.184, 1.192] | 1.182 [1.177, 1.188] | FASTER |
| `sng_judy_1k` | 4 | `judy-delete-operations-per-sec` | 0.800 [0.798, 0.801] | 0.799 [0.796, 0.801] | SLOWER |
| `sng_judy_1k` | 4 | `judy-find-operations-per-sec` | 1.143 [1.139, 1.150] | 1.142 [1.121, 1.150] | FASTER |
| `sng_judy_1k` | 4 | `judy-insert-operations-per-sec` | 1.192 [1.178, 1.218] | 1.176 [1.169, 1.180] | FASTER |
| `sng_judy_1k` | 8 | `judy-delete-operations-per-sec` | 0.800 [0.798, 0.802] | 0.801 [0.796, 0.804] | SLOWER |
| `sng_judy_1k` | 8 | `judy-find-operations-per-sec` | 1.149 [1.140, 1.153] | 1.142 [1.133, 1.147] | FASTER |
| `sng_judy_1k` | 8 | `judy-insert-operations-per-sec` | 1.193 [1.186, 1.206] | 1.184 [1.179, 1.190] | FASTER |
| `sng_judy_256k` | 1 | `judy-delete-operations-per-sec` | 0.680 [0.676, 0.683] | 0.680 [0.678, 0.683] | SLOWER |
| `sng_judy_256k` | 1 | `judy-find-operations-per-sec` | 1.325 [1.320, 1.332] | 1.326 [1.321, 1.332] | FASTER |
| `sng_judy_256k` | 1 | `judy-insert-operations-per-sec` | 1.156 [1.146, 1.160] | 1.157 [1.155, 1.161] | FASTER |
| `sng_judy_256k` | 2 | `judy-delete-operations-per-sec` | 0.680 [0.677, 0.683] | 0.680 [0.677, 0.683] | SLOWER |
| `sng_judy_256k` | 2 | `judy-find-operations-per-sec` | 1.324 [1.319, 1.329] | 1.320 [1.301, 1.326] | FASTER |
| `sng_judy_256k` | 2 | `judy-insert-operations-per-sec` | 1.149 [1.139, 1.153] | 1.154 [1.152, 1.157] | FASTER |
| `sng_judy_256k` | 4 | `judy-delete-operations-per-sec` | 0.680 [0.678, 0.682] | 0.683 [0.681, 0.686] | SLOWER |
| `sng_judy_256k` | 4 | `judy-find-operations-per-sec` | 1.323 [1.289, 1.337] | 1.338 [1.331, 1.344] | FASTER |
| `sng_judy_256k` | 4 | `judy-insert-operations-per-sec` | 1.157 [1.147, 1.162] | 1.167 [1.163, 1.169] | FASTER |
| `sng_judy_256k` | 8 | `judy-delete-operations-per-sec` | 0.748 [0.745, 0.753] | 0.746 [0.743, 0.748] | SLOWER |
| `sng_judy_256k` | 8 | `judy-find-operations-per-sec` | 1.537 [1.514, 1.556] | 1.522 [1.499, 1.544] | FASTER |
| `sng_judy_256k` | 8 | `judy-insert-operations-per-sec` | 1.171 [1.158, 1.177] | 1.171 [1.168, 1.175] | FASTER |
| `sng_judy_4m` | 1 | `judy-delete-operations-per-sec` | 0.703 [0.699, 0.707] | 0.700 [0.697, 0.703] | SLOWER |
| `sng_judy_4m` | 1 | `judy-find-operations-per-sec` | 1.697 [1.679, 1.717] | 1.672 [1.650, 1.694] | FASTER |
| `sng_judy_4m` | 1 | `judy-insert-operations-per-sec` | 0.868 [0.861, 0.872] | 0.867 [0.861, 0.872] | SLOWER |
| `sng_judy_4m` | 2 | `judy-delete-operations-per-sec` | 0.707 [0.704, 0.709] | 0.707 [0.704, 0.712] | SLOWER |
| `sng_judy_4m` | 2 | `judy-find-operations-per-sec` | 1.641 [1.626, 1.652] | 1.638 [1.628, 1.649] | FASTER |
| `sng_judy_4m` | 2 | `judy-insert-operations-per-sec` | 0.869 [0.866, 0.872] | 0.869 [0.866, 0.871] | SLOWER |
| `sng_judy_4m` | 4 | `judy-delete-operations-per-sec` | 0.720 [0.718, 0.723] | 0.720 [0.718, 0.723] | SLOWER |
| `sng_judy_4m` | 4 | `judy-find-operations-per-sec` | 1.596 [1.580, 1.606] | 1.604 [1.592, 1.615] | FASTER |
| `sng_judy_4m` | 4 | `judy-insert-operations-per-sec` | 0.875 [0.873, 0.878] | 0.873 [0.869, 0.876] | SLOWER |
| `sng_judy_4m` | 8 | `judy-delete-operations-per-sec` | 0.727 [0.726, 0.728] | 0.732 [0.727, 0.740] | SLOWER |
| `sng_judy_4m` | 8 | `judy-find-operations-per-sec` | 1.596 [1.585, 1.607] | 1.597 [1.582, 1.614] | FASTER |
| `sng_judy_4m` | 8 | `judy-insert-operations-per-sec` | 0.875 [0.871, 0.878] | 0.874 [0.869, 0.879] | SLOWER |
| `sng_sm_hashjudy_big` | 1 | `hashjudy-gets-per-sec` | 0.539 [0.531, 0.546] | 0.537 [0.531, 0.543] | SLOWER |
| `sng_sm_hashjudy_big` | 1 | `hashjudy-puts-per-sec` | 0.107 [0.105, 0.109] | 0.105 [0.104, 0.107] | SLOWER |
| `sng_sm_hashjudy_big` | 4 | `hashjudy-gets-per-sec` | 0.616 [0.613, 0.620] | 0.620 [0.617, 0.623] | SLOWER |
| `sng_sm_hashjudy_big` | 4 | `hashjudy-puts-per-sec` | 0.146 [0.144, 0.148] | 0.148 [0.146, 0.150] | SLOWER |
| `sng_sm_hashjudy_default` | 1 | `hashjudy-gets-per-sec` | 1.333 [1.323, 1.342] | 1.340 [1.331, 1.354] | FASTER |
| `sng_sm_hashjudy_default` | 1 | `hashjudy-puts-per-sec` | 0.179 [0.178, 0.181] | 0.179 [0.178, 0.180] | SLOWER |
| `sng_sm_hashjudy_default` | 4 | `hashjudy-gets-per-sec` | 1.336 [1.331, 1.340] | 1.336 [1.331, 1.341] | FASTER |
| `sng_sm_hashjudy_default` | 4 | `hashjudy-puts-per-sec` | 0.163 [0.162, 0.164] | 0.163 [0.162, 0.164] | SLOWER |
| `sng_sm_judy_big` | 1 | `judy-gets-per-sec` | 0.689 [0.685, 0.694] | 0.688 [0.684, 0.692] | SLOWER |
| `sng_sm_judy_big` | 1 | `judy-puts-per-sec` | 1.081 [1.073, 1.089] | 1.080 [1.070, 1.089] | FASTER |
| `sng_sm_judy_big` | 8 | `judy-gets-per-sec` | 0.917 [0.915, 0.920] | 0.920 [0.915, 0.928] | SLOWER |
| `sng_sm_judy_big` | 8 | `judy-puts-per-sec` | 1.131 [1.125, 1.136] | 1.125 [1.110, 1.133] | FASTER |
| `sng_sm_judy_default` | 1 | `judy-gets-per-sec` | 0.632 [0.629, 0.635] | 0.638 [0.636, 0.640] | SLOWER |
| `sng_sm_judy_default` | 1 | `judy-puts-per-sec` | 1.053 [1.045, 1.057] | 1.055 [1.050, 1.058] | FASTER |
| `sng_sm_judy_default` | 8 | `judy-gets-per-sec` | 0.635 [0.634, 0.637] | 0.635 [0.632, 0.637] | SLOWER |
| `sng_sm_judy_default` | 8 | `judy-puts-per-sec` | 1.053 [1.046, 1.057] | 1.056 [1.054, 1.058] | FASTER |

### Against the predictions (METHODOLOGY.md §9)

- **Z1 holds: 47 of 47.**
  - The set is every primary cell-metric whose `82eb56af` reference-host E/S interval lay entirely outside [0.95, 1.05] in both runs. That is all 52 except `sng_judy_4m` find at W = 1, 2, 4 and `sng_sm_judy_default` puts at W = 1, 8.
  - Each of the 47 keeps its `82eb56af` direction here.
  - The `82eb56af` intervals were recomputed from that evaluation's raw rows with this suite's estimator (two-sample BCa, 2,000 resamples, seed 42). Its run-1 intervals equal the ones the earlier evaluation reported. Those rows are not committed (METHODOLOGY.md §1), so the set is stated here in full.
- **Z2 holds.** H is NOT MET, through the same 26 cell-metrics as on the reference host:
  - every delete;
  - every 4m insert;
  - every `sparsematrix judy` get;
  - every `hashjudy` put, and the `hashjudy` big gets.
- **Outside the Z1 set (not predicted):** the 4m finds at W = 1, 2, 4 are FASTER here (1.596–1.697×). `sng_sm_judy_default` puts are FASTER here (1.053–1.056×), where the reference host has them SLOWER (0.956–0.958×).
- **The 1k finds go the other way from the reference host.** The same file gives E/S 1.140–1.150× here (FASTER) and 0.955–0.966× on the reference host (SLOWER).
  - Per-arm means at W = 1 over both runs here, in M ops/s: S 123.81, E 141.71.
  - Why one file's 1k find is slower than stock on one host and faster on the other was not measured. No PMU counter was taken on either host.

### stress-ng bogo-ops/s (secondary)

| workload | W | metric | run 1 E/S [BCa 95%] | run 2 E/S [BCa 95%] | verdict |
|---|---|---|---|---|---|
| `sng_judy_1k` | 1 | `bogo-ops-per-second-real-time` | 0.991 [0.987, 0.999] | 0.990 [0.988, 0.992] | |
| `sng_judy_1k` | 2 | `bogo-ops-per-second-real-time` | 0.992 [0.989, 0.995] | 0.989 [0.986, 0.992] | |
| `sng_judy_1k` | 4 | `bogo-ops-per-second-real-time` | 0.992 [0.986, 1.003] | 0.985 [0.981, 0.987] | |
| `sng_judy_1k` | 8 | `bogo-ops-per-second-real-time` | 0.992 [0.989, 0.997] | 0.988 [0.984, 0.992] | |
| `sng_judy_256k` | 1 | `bogo-ops-per-second-real-time` | 0.899 [0.895, 0.901] | 0.899 [0.897, 0.902] | |
| `sng_judy_256k` | 2 | `bogo-ops-per-second-real-time` | 0.896 [0.894, 0.899] | 0.898 [0.894, 0.901] | |
| `sng_judy_256k` | 4 | `bogo-ops-per-second-real-time` | 0.899 [0.893, 0.902] | 0.905 [0.902, 0.907] | |
| `sng_judy_256k` | 8 | `bogo-ops-per-second-real-time` | 0.969 [0.964, 0.974] | 0.966 [0.962, 0.970] | |
| `sng_judy_4m` | 1 | `bogo-ops-per-second-real-time` | 0.876 [0.872, 0.880] | 0.872 [0.868, 0.877] | |
| `sng_judy_4m` | 2 | `bogo-ops-per-second-real-time` | 0.877 [0.874, 0.879] | 0.877 [0.875, 0.880] | |
| `sng_judy_4m` | 4 | `bogo-ops-per-second-real-time` | 0.883 [0.881, 0.886] | 0.884 [0.881, 0.886] | |
| `sng_judy_4m` | 8 | `bogo-ops-per-second-real-time` | 0.888 [0.886, 0.890] | 0.891 [0.886, 0.897] | |
| `sng_sm_hashjudy_big` | 1 | `bogo-ops-per-second-real-time` | 0.190 [0.187, 0.192] | 0.188 [0.187, 0.189] | |
| `sng_sm_hashjudy_big` | 4 | `bogo-ops-per-second-real-time` | 0.285 [0.283, 0.287] | 0.286 [0.284, 0.288] | |
| `sng_sm_hashjudy_default` | 1 | `bogo-ops-per-second-real-time` | 0.332 [0.329, 0.334] | 0.331 [0.329, 0.333] | |
| `sng_sm_hashjudy_default` | 4 | `bogo-ops-per-second-real-time` | 0.305 [0.304, 0.306] | 0.305 [0.303, 0.306] | |
| `sng_sm_judy_big` | 1 | `bogo-ops-per-second-real-time` | 0.815 [0.807, 0.820] | 0.816 [0.811, 0.821] | |
| `sng_sm_judy_big` | 8 | `bogo-ops-per-second-real-time` | 0.992 [0.989, 0.994] | 0.990 [0.985, 0.994] | |
| `sng_sm_judy_default` | 1 | `bogo-ops-per-second-real-time` | 0.782 [0.778, 0.786] | 0.786 [0.784, 0.788] | |
| `sng_sm_judy_default` | 8 | `bogo-ops-per-second-real-time` | 0.785 [0.783, 0.787] | 0.786 [0.783, 0.787] | |

### Resident memory at W = 1 (stress-ng `max-rss`, E/S)

| workload | W | metric | run 1 E/S [BCa 95%] | run 2 E/S [BCa 95%] | verdict |
|---|---|---|---|---|---|
| `sng_judy_1k` | 1 | `max-rss` | 1.383 [1.336, 1.431] | 1.373 [1.341, 1.423] | |
| `sng_judy_256k` | 1 | `max-rss` | 1.000 [0.979, 1.024] | 0.984 [0.968, 1.001] | |
| `sng_judy_4m` | 1 | `max-rss` | 1.002 [1.000, 1.004] | 1.002 [1.000, 1.004] | |
| `sng_sm_hashjudy_big` | 1 | `max-rss` | 76.864 [76.631, 77.020] | 76.642 [76.410, 76.884] | |
| `sng_sm_hashjudy_default` | 1 | `max-rss` | 49.792 [49.498, 50.147] | 49.494 [49.373, 49.672] | |
| `sng_sm_judy_big` | 1 | `max-rss` | 1.188 [1.181, 1.196] | 1.188 [1.182, 1.195] | |
| `sng_sm_judy_default` | 1 | `max-rss` | 1.400 [1.369, 1.452] | 1.377 [1.347, 1.424] | |

### Timer cross-check

The outside wall-clock ratio agrees with the inverse of stress-ng's bogo-ops/s ratio to within 5% in every cell of both runs except `sng_sm_hashjudy_default` at W = 4. There, wall clock gives 3.470 against bogo-ops 3.279 in run 1, and 3.484 against 3.282 in run 2, which is 5.8% and 6.2% apart. The cause was not measured.

## Diagnostic: the two library files on the 1k find cell

**A diagnostic, not a pre-registered result.** METHODOLOGY.md does not cover it, and nothing below changes a verdict above.

**Question.** Is the fall of arm E's `sng_judy_1k` find rate a property of the two library files, or of the host between the two evaluations? The A/B can separate those two. It cannot separate code placement from any other difference between the files, and it takes no PMU counter.

**Design, fixed before the run** (`scripts/diag_lib_ab.py`, `run.sh <run> ref lib_ab`):
- Three arms, the same stress-ng binary and judy stressor as above, differing only in `LD_LIBRARY_PATH`:
  - O: libexpanse built at `82eb56af`, the file of the earlier evaluation (sha256 `cce4ba9d…`);
  - N: the file of the pre-registered runs (sha256 `da5814a7…`);
  - S: stock libJudy, as above.
- `sng_judy_1k` at W = 1, 2, 4, 8, one process per arm per W per round.
- 12 rounds per run, cycling through the six orders of the three arms, so each arm runs first, second and third equally often. Two independent runs under the host bench lock and the same core pin.
- A load snapshot before every process and a window after it, so every pair of adjacent arms has a snapshot between them. A process with foreign load above 0.5 core-equivalents is discarded, and a run is void under METHODOLOGY.md §7.
- `scripts/diag_lib_ab_analyze.py` writes `results/diagnostic_lib_ab_ref_run{1,2}.json`: two-sample BCa 95% intervals on O/N, N/S and O/S for find, insert, delete, bogo-ops/s and wall clock.

**Reading rule for O/N on the find rate, per W, over both runs:**
- O FASTER (lower bound > 1 in both runs): the fall is in the library files.
- SAME (both intervals inside [0.98, 1.02]): the files run the find alike on this host now, so the fall came from outside them.
- Anything else is reported as measured, without a reading.

**Expected if the files carry the whole fall:** O/N ≈ 1.13 at W = 1 (109.14 M / 96.97 M ops/s, the per-arm means of the two evaluations), O/S ≈ 1.08 and N/S ≈ 0.96. O/N on insert and delete is the control, expected inside [0.98, 1.02] from the same per-arm means. (projected)

### Diagnostic result

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, governor `powersave`, harness `3b17913df`; artifacts `results/diagnostic_lib_ab_ref_run{1,2}.json`) (workload: sng_judy_1k)

**Hygiene.** Run 1 02:24:32–02:25:44 UTC and run 2 02:25:44–02:27:40, each under the bench lock, after the 02:17 host rsync had exited. 144 processes per run and none discarded; the worst foreign load over any process was 0.06 core-equivalents. Max load1 was 3.19 and 2.72 against a void limit of 12. The library proof mapped each arm's own file: O `expcompat-82eb56af/lib/libexpanse.so.1.0.0`, N `expcompat/lib/libexpanse.so.1.0.0`, S stock `libJudy.so.1.0.3`.

**O/N on the find rate: O FASTER at every W in both runs.** The fall is in the library files.

| W | O/N run 1 [BCa 95%] | O/N run 2 [BCa 95%] | O/S run 1 | O/S run 2 | N/S run 1 | N/S run 2 |
|---|---|---|---|---|---|---|
| 1 | 1.114 [1.107, 1.122] | 1.130 [1.121, 1.139] | 1.080 [1.077, 1.085] | 1.082 [1.076, 1.087] | 0.970 [0.964, 0.975] | 0.958 [0.951, 0.963] |
| 2 | 1.131 [1.122, 1.139] | 1.130 [1.122, 1.136] | 1.090 [1.083, 1.097] | 1.083 [1.078, 1.089] | 0.964 [0.958, 0.970] | 0.959 [0.953, 0.965] |
| 4 | 1.123 [1.116, 1.129] | 1.130 [1.122, 1.137] | 1.083 [1.077, 1.089] | 1.086 [1.081, 1.090] | 0.964 [0.960, 0.970] | 0.961 [0.955, 0.967] |
| 8 | 1.138 [1.135, 1.141] | 1.138 [1.136, 1.141] | 1.087 [1.084, 1.088] | 1.086 [1.084, 1.087] | 0.955 [0.953, 0.957] | 0.954 [0.951, 0.956] |

- **Both evaluations' find rates are recovered in one session.** Per-arm means at W = 1 over both runs, in M ops/s: O 108.94, N 97.10, S 100.74. The two evaluations' arm E means were 109.14 and 96.97, and their arm S means 100.64 and 100.60. O/S matches the `82eb56af` evaluation's 1.081–1.087×, and N/S the pre-registered runs' 0.955–0.966×.
- **The controls met the expectation in their point estimates, not in every interval.**
  - O/N on insert is 0.991–1.014 across W and runs. Every interval lies inside [0.98, 1.02] except W = 8 run 2, [0.998, 1.079].
  - O/N on delete is 0.999–1.014. Three intervals reach past 1.02: W = 1 run 2 [0.969, 1.008] on the low side, W = 4 run 2 [1.007, 1.028] and W = 8 run 1 [1.005, 1.038] on the high side.
  - Outside wall clock O/N is 0.972–0.987, the O arm's processes finishing sooner. Wall clock covers the whole process, of which the find phase is one part; how large a part was not measured.
- **What this does and does not establish.**
  - Established: on this host today, the 82eb56af file runs the 1k find faster than the 6ec29a656 file, by about the amount the two evaluations differed. Host drift between the evaluations does not account for the shift.
  - Not established: that code placement is the cause. The files differ in everything between the two commits, not only in where `JudyLGet` starts. No PMU counter was taken, and no build controls the layout.

## Diagnostic: front-end counters on the 1k find cell

**A diagnostic, not a pre-registered result** (#1684). METHODOLOGY.md does not cover it, and nothing below changes a verdict above.

**Question.** The library A/B above put the 1k find shift in the library files. `JudyLGet` retires the same instructions in both files and sits 0x60 bytes later in N, so the leading hypothesis is code placement: the same instructions delivered less well by the front end. Do the counters show N's extra cycles as front-end cycles, and which front-end resource?

**Design, fixed before the run** (`scripts/diag_find_counters.py`, `run.sh <run> ref counters`):
- The three arms O, N and S of the library A/B, `sng_judy_1k` at W = 1 only. Its work is fixed (`--judy-ops 5000`), so whole-process counts compare directly across arms.
- Every process runs under `perf stat` with user-mode events on the `cpu_core` PMU, where the pin places the run. Fixed counters `cycles` and `instructions` in every process, plus one event group per process:
  - `uops`: `idq.dsb_uops`, `idq.mite_uops`, `idq.ms_uops`, `lsd.uops` (which unit delivered the uops);
  - `fe`: `idq_uops_not_delivered.core`, `frontend_retired.dsb_miss`, `dsb2mite_switches.penalty_cycles`, `icache_data.stalls`;
  - `misc`: `icache_tag.stalls`, `itlb_misses.walk_completed`, `br_misp_retired.all_branches`, `baclears.any`;
  - `br`: the fixed `slots` counter, `br_inst_retired.all_branches`, `uops_issued.any`, `decode.lcp`.
- No group holds more than four general-purpose events, because a larger set can read a real event as zero on this PMU (#1177). A preflight counts each general-purpose event alone and in its group on arm N, and stops if one that counts alone reads zero in its group, or if any row in any process ran below 100% of the time.
- 12 rounds per run. Each round runs the four groups in a shuffled order and, within a group, the three arms in one of their six orders, cycling so each arm runs first, second and third equally often. Two independent runs under the host bench lock and the core pin of the comparison. Load windows, the discard rule and the void rule are the library A/B's.
- After the rounds, one `perf record` of user cycles per arm gives each symbol's share, to say whether the cycle difference sits in `JudyLGet`. That is one sample per arm per run, and is reported as such.
- `scripts/diag_find_counters_analyze.py` writes `results/diagnostic_find_counters_ref_run{1,2}.json`: two-sample BCa 95% intervals on O/N, N/S and O/S for every counter and for stress-ng's find rate. `cycles`, `instructions` and the find rate pool all processes of an arm, and every other counter uses its own group's processes.

**Reading rule, O/N over both runs:**
- R0, same work: `instructions` inside [0.995, 1.005] in both runs.
- R1, cost reproduced: the `cycles` upper bound below 1 in both runs.
- If R0 and R1 hold, f = (FE_N − FE_O) / (w · (cycles_N − cycles_O)), from the arms' means. FE is `idq_uops_not_delivered.core`, the issue slots the front end left empty, and w = slots_N / cycles_N is the measured issue width. f is the share of N's extra slots that the front end left empty.
  - FRONT-END: f ≥ 0.5 in both runs.
  - NOT FRONT-END: f ≤ 0.2 in both runs, and the other counters are read for the cause.
  - PARTIAL: anything else.
- The remaining counters are reported with their intervals and name which front-end resource moved. They carry no verdict of their own.
- A FRONT-END reading supports the placement hypothesis and does not establish it. Establishing it needs a build that moves only the layout, which is #1684's fix step.

### Counter result

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, governor `powersave`, perf 6.8.12, harness `aa526046c`; artifacts `results/diagnostic_find_counters_ref_run{1,2}.json`) (workload: sng_judy_1k)

**Hygiene.** Run 1 19:24:03–19:25:30 UTC and run 2 19:25:30–19:26:49, each under the bench lock, after the 19:17 host rsync had exited. A first launch at 19:20 stopped in the preflight on a perf event-syntax error before anything was timed; `aa526046c` fixed the syntax and nothing else. 144 processes per run and none discarded; the worst foreign load over any process was 0.04 core-equivalents, and max load1 was 0.84 and 0.96 against a void limit of 12. The preflight found no event that counts alone and reads zero in its group, and no row in any process ran below 100% of the time. The library proof mapped each arm's own file, as in the library A/B.

**Reading: FRONT-END.** R0 and R1 hold, and f = 0.672 in run 1 and 0.788 in run 2.

| O/N | run 1 [BCa 95%] | run 2 [BCa 95%] |
|---|---|---|
| `instructions` | 1.0000 (bc) | 1.0000 (bc) |
| `cycles` | 0.9849 [0.9816, 0.9863] | 0.9846 [0.9830, 0.9866] |
| find rate | 1.1220 [1.1182, 1.1261] | 1.1235 [1.1195, 1.1276] |
| `idq_uops_not_delivered.core` | 0.9357 [0.9290, 0.9424] | 0.9236 [0.9159, 0.9307] |
| `dsb2mite_switches.penalty_cycles` | 0.9214 [0.9082, 0.9339] | 0.9203 [0.9135, 0.9274] |
| `idq.mite_uops` | 0.9249 [0.9181, 0.9322] | 0.9280 [0.9203, 0.9352] |
| `idq.ms_uops` | 0.9123 [0.9074, 0.9176] | 0.9160 [0.9101, 0.9215] |
| `lsd.uops` | 1.0793 [1.0498, 1.1095] | 1.0896 [1.0578, 1.1362] |
| `decode.lcp` | 0.9615 [0.9480, 0.9762] | 0.9618 [0.9441, 0.9758] |
| `idq.dsb_uops` | 0.9991 [0.9985, 0.9998] | 0.9987 [0.9978, 0.9996] |
| `frontend_retired.dsb_miss` | 1.0424 [1.0291, 1.0581] | 1.0349 [1.0239, 1.0462] |
| `icache_data.stalls` | 1.0833 [1.0667, 1.1148] | 1.0734 [1.0580, 1.0918] |
| `br_misp_retired.all_branches` | 1.0008 [0.9862, 1.0151] | 1.0088 [0.9870, 1.0290] |

- **The arithmetic of f.** Per process, N takes 28.98 M (run 1) and 29.55 M (run 2) more cycles than O. At the measured width of 5.993 and 6.003 slots per cycle, that is 173.7 M and 177.4 M slots. N's front end left 116.7 M and 139.8 M more slots empty than O's.
- **Which front-end resource moved.** In both runs N's uops came less often from the loop stream detector and more often from the legacy decoders (MITE) and the microcode sequencer, and N paid more DSB-to-MITE switch penalty cycles. The DSB delivered the same uops in both files. Instruction-cache data stalls and DSB-miss retirements moved the other way, slightly higher in O. Branch mispredictions are the same in both files, so the cycles are not bad speculation.
- **Where.** In one `perf record` per arm per run, the find path's hot function `get::locate_slot_popcnt` holds 7.79% and 7.91% of O's user cycles and 9.52% and 10.77% of N's. It is the same 1,614 bytes in both files, at `0x22b5f0` in O and `0x22b650` in N. The 0x60-byte shift keeps its 32-byte alignment (16 bytes past a 32-byte boundary in both files) and changes its 64-byte alignment (48 bytes past a 64-byte boundary in O, 16 in N). `JudyLGet` moved by the same 0x60. One sample per arm is not an interval, and the symbol shares are reported as such.
- **What this establishes.** The same instructions cost N more cycles because the front end delivers them less well, with the decoded-uop path changing in a way consistent with the hot code's position within 64-byte lines. That supports the placement hypothesis. It does not establish it: no build has yet moved only the layout, which is #1684's fix step.
- **Against stock (N/S, not the question here).** N retires 0.808× stock's instructions and takes 1.063× its cycles. Its front end leaves 3.26× as many issue slots empty as stock's (`idq_uops_not_delivered.core`, intervals [3.2385, 3.2818] and [3.2471, 3.3005]), while stock mispredicts about four times as many branches (N/S 0.2449 and 0.2428). The whole stress-ng process is measured here, insert and delete included, so this is the library's front-end cost over the cell and not the find path's alone.

## Diagnostic: layout-only builds on the 1k find cell

**A diagnostic, not a pre-registered result** (#1684). METHODOLOGY.md does not cover it, and nothing below changes a verdict above.

**Question.** The counters put N's extra cycles in the front end, and the hot find function sits at a different offset within a 64-byte line in O and N. Is the O/N gap a property of where the code sits, or of what the code is? A build that changes only the layout answers that; the counters alone cannot.

**Design, fixed before the builds** (`scripts/build_layout_lib.sh`, `scripts/diag_layout.py`, `run.sh <run> ref layout`):
- Two new library files, built on the reference host by `build.sh`'s libexpanse build with one addition, `RUSTFLAGS="-C llvm-args=-align-all-functions=6"`, which starts every function on a 64-byte boundary:
  - N64: the source of N (`6ec29a656`);
  - O64: the source of O (`82eb56af`).
- **Toolchain control.** Before the aligned builds, the N source is rebuilt with an empty `RUSTFLAGS` and its sha256 must equal N's file (`da5814a7…`). If it does not, the toolchain has moved, nothing is run, and the result is reported as that. The O source is rebuilt the same way and its sha256 compared with O's file (`cce4ba9d…`); that comparison is reported and gates nothing, since O is not an arm. `82eb56af` predates the opt-in `DT_SONAME` (#1667), so O64 is built without one, as O was.
- **Layout check.** `objdump -t` must place `get::locate_slot_popcnt` and `JudyLGet` at offset 0 within a 64-byte line in both N64 and O64. If it does not, nothing is run.
- Four arms, the same stress-ng binary and judy stressor, differing only in `LD_LIBRARY_PATH`: N, N64, O64 and S (stock). `sng_judy_1k` at W = 1, 2, 4, 8, one process per arm per W per round.
- 12 rounds per run, rotating the arms through their four cyclic orders, so every arm runs in every position equally often. Two independent runs under the host bench lock and the core pin of the comparison. Load windows, the discard rule and the void rule are the library A/B's.
- `scripts/diag_layout_analyze.py` writes `results/diagnostic_layout_ref_run{1,2}.json`: two-sample BCa 95% intervals on N64/N, O64/N64, N64/S and N/S for find, insert, delete, bogo-ops/s and wall clock.

**Reading rule, per W, from the find-rate intervals over both runs.** A pair is SAME when both intervals lie inside [0.98, 1.02], FASTER when both lower bounds exceed 1, SLOWER when both upper bounds are below 1, and MIXED otherwise.
- PLACEMENT: O64/N64 SAME, and N64/N FASTER or SLOWER. Equal layout removes the O/N gap, and the layout alone moves N.
- NOT PLACEMENT: O64/N64 FASTER. O's code is faster at equal layout, so the gap is in the code.
- UNRESOLVED: anything else.

**#1684's fix criterion is separate from the reading.** N64/S lower bound at or above 1.0 at every W in both runs, here and on the second host, would make 64-byte function alignment a candidate fix. The second-host run is not part of this design and is booked separately.

**Expected if placement carries the gap** (projected): O64/N64 ≈ 1.00. N64/N could be on either side of 1, since offset 0 within a line is neither O's offset (48) nor N's (16).

### Layout result

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, governor `powersave`, rustc 1.98.1, harness `5c0c3861e`; artifacts `results/diagnostic_layout_ref_run{1,2}.json`) (workload: sng_judy_1k)

**Builds.** Under the bench lock, 20:51:51–20:52:35 UTC.
- The no-flag rebuild of the N source reproduced N's file byte for byte (sha256 `da5814a7…`), and the no-flag rebuild of the O source reproduced O's (`cce4ba9d…`). The toolchain had not moved since either file was built, so the flag is the only difference between N and N64, and between O and O64.
- With the flag, N64 (`d99c1f0c…`) places `get::locate_slot_popcnt` at `0x230900` and `JudyLGet` at `0x44300`, and O64 (`b7745ddf…`) places them at `0x230880` and `0x44280`. All four sit at offset 0 within a 64-byte line.
- The flag grows the file by 23,104 bytes (0.82%), 2,828,040 → 2,851,144.
- A first attempt stopped on the build script's SONAME check before anything was timed. `82eb56af` predates the opt-in `DT_SONAME` (#1667), and `5c0c3861e` builds O64 without one, as O was built.

**Hygiene.** Run 1 21:20:02–21:21:38 UTC and run 2 21:21:38–21:23:43, each under the bench lock, after the 21:17 host rsync had exited. 192 processes per run and none discarded; the worst foreign load over any process was 0.21 core-equivalents, and max load1 was 2.23 and 3.28 against a void limit of 12.

**Reading: PLACEMENT at every W in both runs.** At equal layout the two sources find alike, and the layout alone moves N's file by the whole O/N gap.

| W | O64/N64 run 1 | O64/N64 run 2 | N64/N run 1 | N64/N run 2 | N64/S run 1 | N64/S run 2 |
|---|---|---|---|---|---|---|
| 1 | 0.999 [0.993, 1.006] | 1.001 [0.996, 1.008] | 1.128 [1.120, 1.135] | 1.124 [1.117, 1.131] | 1.086 [1.080, 1.090] | 1.084 [1.078, 1.089] |
| 2 | 0.998 [0.991, 1.004] | 0.999 [0.995, 1.003] | 1.129 [1.121, 1.138] | 1.130 [1.122, 1.137] | 1.086 [1.080, 1.092] | 1.090 [1.085, 1.094] |
| 4 | 1.000 [0.996, 1.005] | 0.997 [0.993, 1.003] | 1.138 [1.132, 1.146] | 1.137 [1.129, 1.145] | 1.096 [1.089, 1.101] | 1.095 [1.088, 1.101] |
| 8 | 0.998 [0.995, 1.000] | 0.999 [0.997, 1.001] | 1.138 [1.133, 1.141] | 1.138 [1.134, 1.146] | 1.089 [1.086, 1.091] | 1.088 [1.086, 1.089] |

- **Per-arm find rates.** Means at W = 1 over both runs, in M ops/s: N 97.03, N64 109.29, O64 109.30, S 100.71. N64 recovers O's 108.94 from the library A/B.
- **The other phases.**
  - Delete is unchanged by the layout: N64/N 0.995–1.008, O64/N64 0.994–1.001.
  - Insert costs a little: N64/N 0.976–0.986, SLOWER at W = 2 and W = 4 and SAME at W = 1 and W = 8 by the reading's bands. O64/N64 on insert is 1.000–1.005, so the insert cost is the layout's, not either source's.
  - N64/S on insert is 1.090–1.099.
- **Whole process.** Bogo-ops N64/N is 1.005–1.016. Wall clock N64/N is 0.984–0.995, the aligned processes finishing sooner.
- **#1684's fix criterion on this host.** N64/S on find has its lower bound above 1.0 at every W in both runs (1.078 lowest). The criterion also needs the second host, which this design does not cover.
- **What this establishes.** The O/N find gap on this host is a property of code placement and not of the code. Aligning every function to 64 bytes fixes the placement independently of link order and, on this host, takes the 1k find from 0.96× stock to 1.08–1.10×. Why offset 0 is fast and offset 16 slow is not established here, beyond the counter result above.

### Layout result (second host)

(measured: second host AMD Ryzen 9 9955HX (Zen 5), CPUs `0-7` pinned, governor `performance` on every CPU for the timed rounds, the same stress-ng binary and N, N64, O64 and stock files as the reference host (sha256 `490c0595…`, `da5814a7…`, `d99c1f0c…`, `b7745ddf…`, `76f121a8…`), harness `5c0c3861e`; artifacts `results/diagnostic_layout_zen5_run{1,2}.json`) (workload: sng_judy_1k)

**Hygiene.** Run 1 started 02:41:34 UTC and run 2 ended 02:44:49, under the bench lock.
- The governor was set to `performance`, and the host's CI runner container was stopped for the timed rounds only, both restored and read back equal afterwards (METHODOLOGY.md §3).
- 192 processes per run and none discarded. The foreign load before each run was 0.010 and 0.012 core-equivalents, and max load1 was 1.86 and 2.29 against a void limit of 16.

**#1684's fix criterion: MET on both hosts.** N64/S on find has its lower bound above 1.0 at every W in both runs here as on the reference host. The lowest lower bound is 1.143 here and 1.078 there.

| W | O64/N64 run 1 | O64/N64 run 2 | N64/N run 1 | N64/N run 2 | N64/S run 1 | N64/S run 2 | reading |
|---|---|---|---|---|---|---|---|
| 1 | 0.996 [0.984, 1.007] | 1.016 [1.003, 1.045] | 1.047 [1.035, 1.059] | 1.024 [0.991, 1.038] | 1.200 [1.185, 1.207] | 1.183 [1.143, 1.198] | UNRESOLVED |
| 2 | 1.001 [1.000, 1.002] | 1.003 [0.997, 1.016] | 1.047 [1.043, 1.055] | 1.039 [1.025, 1.046] | 1.201 [1.198, 1.204] | 1.197 [1.180, 1.204] | PLACEMENT |
| 4 | 1.003 [1.000, 1.008] | 1.008 [1.003, 1.023] | 1.045 [1.040, 1.049] | 1.042 [1.027, 1.048] | 1.202 [1.195, 1.204] | 1.197 [1.182, 1.203] | UNRESOLVED |
| 8 | 1.002 [1.001, 1.002] | 1.005 [1.001, 1.021] | 1.047 [1.044, 1.050] | 1.049 [1.039, 1.064] | 1.205 [1.202, 1.213] | 1.197 [1.181, 1.203] | NOT PLACEMENT |

- **Per-arm find rates.** Means at W = 1 over both runs, in M ops/s: N 142.08, N64 147.15, O64 147.98, S 123.53. On this host N already finds 1.15× faster than stock, and alignment adds 4–5%.
- **The placement reading is mixed here.**
  - At equal layout, O64/N64 is 0.996–1.016. Its intervals fall inside [0.98, 1.02] at W = 2 only, reach past 1.02 at W = 1 and 4, and have lower bounds above 1 in both runs at W = 8.
  - O's code is at most 1.6% faster at equal layout, against N64/N's 1.024–1.049 from the layout alone.
  - On this host the O/N find gap was itself small: the comparison above found N 1.14–1.15× stock, and the library A/B was not run here. So the reading has less to separate than on the reference host, where it is PLACEMENT at every W.
- **No cost on the other phases here.** N64/N on insert is 0.995–1.003 and on delete 1.001–1.006, every interval inside [0.98, 1.02]. The reference host's 1.4–2.4% insert cost does not appear on this host.
- **What this establishes for #1684.** Aligning every function to 64 bytes takes the 1k find from 0.96× to 1.08–1.10× stock on the reference host and from 1.15× to 1.18–1.21× here. Insert pays 1.4–2.4% on the reference host and nothing here, and delete is unchanged on both. That makes 64-byte function alignment a candidate fix measured on both hosts. Shipping it is a build-configuration change, made separately.
## Diagnostic: phase counters on the shapes Expanse loses

**A diagnostic, not a pre-registered result** (#1680). METHODOLOGY.md does not cover it, and nothing below changes a verdict above.

**Question.** The comparison above finds Expanse slower than stock on the sparsematrix judy gets and on the 4 Mi `judy` inserts. Where do Expanse's extra cycles go in those phases: memory stalls, the front end, or something else? stress-ng's own rates time each phase, but a whole-process counter mixes the phases, so this diagnostic counts one phase only.

**Design, fixed before the run** (`scripts/phase_probe.c`, `scripts/diag_phase_counters.py`, `run.sh <run> ref phase`):
- `phase_probe` replays a stressor's key shape through the Judy API and enables `perf stat` (`-D -1 --control fifo:…`) only around the measured phase. It is built against this repository's clean-room `include/Judy.h`. Its draws come from splitmix64, so the keys follow each stressor's distribution and not its exact sequence, and every arm draws the same keys.
  - `sm_default`: 10,000 draws of `(x, y)` on `[0, 500)²`, key `x << 32 | y`, each put when absent. The measured phase is both of the stressor's get phases (the same draws again, then as many fresh draws), repeated 200 times on the same array: 4,000,000 gets.
  - `sm_big`: the same over 1,000,000 draws on `[0, 100000)²`, once: 2,000,000 gets.
  - `judy_4m`: the inserts of `gen_index(i)` for `i` below 4,194,304, the measured phase: 4,194,304 inserts.
- Three arms, differing only in `LD_LIBRARY_PATH`: N (the library of the pre-registered runs), N64 (its source with 64-byte function alignment, from the layout diagnostic) and S (stock).
- User-mode `cpu_core` events, fixed `cycles` and `instructions` in every process, and one group per process:
  - `mem`: `mem_load_retired.l1_miss`, `.l2_miss`, `.l3_miss`, `br_misp_retired.all_branches`;
  - `stall`: `cycle_activity.stalls_total`, `.stalls_l1d_miss`, `.stalls_l2_miss`;
  - `l3`: `cycle_activity.stalls_l3_miss` alone. The first launch's preflight found it counting 350 alone and 0 beside the other three stall events, the #1177 failure, and stopped before anything was timed;
  - `fe`: the fixed `slots` counter, `idq_uops_not_delivered.core`, `dtlb_load_misses.walk_completed`, `br_inst_retired.all_branches`.
- The preflight, the discard rule and the void rule are the counter diagnostic's. The preflight runs on `sm_big`, whose misses reach every cache level. A second launch's preflight on `sm_default` read `mem_load_retired.l3_miss` as 9 alone and 0 in its group, too few to tell a co-scheduling zero from run-to-run variation, and stopped before anything was timed. 12 rounds per run, cycling the arms through their six orders and shuffling (shape, group) within a round. Two independent runs under the host bench lock and the comparison's pin.
- `scripts/diag_phase_counters_analyze.py` writes `results/diagnostic_phase_counters_ref_run{1,2}.json`: per shape, two-sample BCa 95% intervals on N/S, N64/S and N64/N for every counter, with per-operation means.

**Reading rule, N against S, per shape, over both runs:**
- If the `cycles` lower bound exceeds 1 in both runs (N takes more cycles than S), take the arms' means, and with ΔC = cycles_N − cycles_S:
  - memory share m = Δ`cycle_activity.stalls_l1d_miss` / ΔC;
  - front-end share f = Δ`idq_uops_not_delivered.core` / (w · ΔC), with w = slots_N / cycles_N.
- MEMORY: m ≥ 0.5 in both runs and f < 0.5 in either. FRONT-END: the reverse. BOTH: both ≥ 0.5 in both runs. MIXED: neither.
- NO GAP: the `cycles` upper bound is below 1 in both runs. UNRESOLVED: the cycle intervals disagree on a side.
- The other counters are reported with their intervals and name which level of the hierarchy moved. They carry no verdict of their own.
- A share names where the cycles went, not why the engine spends them. N64 against N says whether the layout matters on these phases, as it does on the 1k find.

### Phase result

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, governor `powersave`, perf 6.8.12, harness `bbeab35a8`, analysis `4cb8bb6cb`; artifacts `results/diagnostic_phase_counters_ref_run{1,2}.json`) (workloads: phase_sm_default, phase_sm_big, phase_judy_4m)

**Hygiene.** Run 1 01:33:33–01:35:03 UTC and run 2 01:35:03–01:36:34, each under the bench lock.
- 432 processes per run. One process of run 1 was discarded by the library A/B's rule, and none of run 2.
- Max load1 was 0.80 and 0.96 against a void limit of 12.
- Two earlier launches stopped in the preflight before anything was timed (`8b0cabeae` and `bbeab35a8` fixed them, as the design section records).
- The first analysis stopped on a pair with zero counts in an arm (an L3 miss on the cache-resident `sm_default` array). `4cb8bb6cb` reports such a pair by its means with no interval; the raw rows are unchanged.

**Reading.** The sparsematrix gets read FRONT-END and the 4 Mi inserts read MIXED. Per-operation means are below, with N/S over both runs.

| Shape | Counter | N per op | S per op | N/S run 1 | N/S run 2 |
|---|---|---|---|---|---|
| `sm_default` | `cycles` | 181.9 | 120.4 | 1.5109 [1.5082, 1.5138] | 1.5105 [1.5079, 1.5130] |
| `sm_default` | `instructions` | 281.9 | 275.9 | 1.0217 (bc) | 1.0217 (bc) |
| `sm_default` | `br_misp_retired.all_branches` | 3.117 | 0.4891 | 6.3738 [6.3570, 6.3886] | 6.3953 [6.3793, 6.4118] |
| `sm_default` | `idq_uops_not_delivered.core` | 469.8 | 54.36 | 8.6422 [8.5723, 8.7202] | 8.6266 [8.5483, 8.6929] |
| `sm_default` | `cycle_activity.stalls_l1d_miss` | 2.474 | 0.9108 | 2.7161 [2.5561, 2.9190] | 2.6542 [2.5016, 2.8774] |
| `sm_big` | `cycles` | 250.5 | 179.0 | 1.3995 [1.3976, 1.4014] | 1.3962 [1.3934, 1.3981] |
| `sm_big` | `instructions` | 279.2 | 266.8 | 1.0468 (bc) | 1.0468 (bc) |
| `sm_big` | `br_misp_retired.all_branches` | 2.312 | 0.5229 | 4.4212 [4.4150, 4.4267] | 4.4255 [4.4197, 4.4309] |
| `sm_big` | `idq_uops_not_delivered.core` | 472.9 | 52.4 | 9.0250 [8.9863, 9.0490] | 8.9680 [8.8468, 9.0158] |
| `sm_big` | `cycle_activity.stalls_l1d_miss` | 28.17 | 31.85 | 0.8842 [0.8750, 0.8939] | 0.8802 [0.8706, 0.8930] |
| `judy_4m` | `cycles` | 189.5 | 167.4 | 1.1315 [1.1227, 1.1404] | 1.1328 [1.1225, 1.1410] |
| `judy_4m` | `instructions` | 661.7 | 783.7 | 0.8443 (bc) | 0.8443 (bc) |
| `judy_4m` | `br_misp_retired.all_branches` | 0.1748 | 0.1514 | 1.1539 [1.1501, 1.1591] | 1.1530 [1.1470, 1.1584] |
| `judy_4m` | `idq_uops_not_delivered.core` | 68.77 | 37.70 | 1.8240 [1.8063, 1.8400] | 1.8163 [1.8037, 1.8307] |
| `judy_4m` | `cycle_activity.stalls_l1d_miss` | 8.240 | 4.568 | 1.8040 [1.6284, 1.9680] | 1.9085 [1.7034, 2.0713] |

- **Sparsematrix gets: FRONT-END on both sizes.**
  - The front-end share of N's extra cycles is 1.125 and 1.124 at `sm_default` and 0.980 and 0.986 at `sm_big`. The memory share is 0.024–0.025 and −0.054 to −0.052.
  - N retires about stock's instructions (1.02× and 1.05×) and mispredicts 6.4× and 4.4× as many branches: 2.6 and 1.8 extra mispredictions per get.
  - The issue slots left empty after a misprediction, while the front end refetches, count in `idq_uops_not_delivered.core`. That is why the front-end share can exceed 1, and why it names the stage the cycles go to rather than the cause.
  - That mispredictions drive these gets is consistent with the counters but not established by them. No instrument here splits the empty slots by what emptied them.
  - Memory does not explain the gap: at `sm_big` N's L1D-miss stall cycles are 0.88× stock's.
- **4 Mi inserts: MIXED.** N retires 0.84× stock's instructions and takes 1.13× its cycles. The memory share is 0.167 and 0.188 and the front-end share 0.233 and 0.230. N's L1D-miss stall cycles are 1.80–1.91× stock's, its empty slots 1.82×, and its mispredictions 1.15×. No single stage carries half the difference.
- **Alignment does not move these phases.**
  - N64/N cycles are 0.9894–0.9982, every interval inside [0.98, 1.02].
  - N64/S cycles are 1.495 and 1.496 (`sm_default`), 1.389 and 1.392 (`sm_big`), and 1.127 and 1.131 (`judy_4m`).
  - 64-byte function alignment, which fixed the 1k find, is not a fix for #1680.
- **Not measured.** Why N mispredicts more here, and at which branches. A `perf record` of `br_misp_retired.all_branches` on the get phase would name them.
## Diagnostic: the #1679 delete fix on the `judy` cells

**A diagnostic, not a pre-registered result** (#1679). METHODOLOGY.md does not cover it, and nothing below changes a verdict above.

**Question.** #1708 keeps a removal-only lower bound on a `BranchU`'s live slots, which drops the Callgrind count of the stress-ng delete phase by 12.8% (1 Ki keys) to 29.7% (256 Ki). Does the wall-clock delete rate follow, and does it reach stock?

**Design, fixed before the builds** (`scripts/build_layout_lib.sh`, `scripts/diag_delete.py`, `run.sh <run> <host> delete`):
- Two library files, built on the reference host by `build.sh`'s libexpanse build with no flag:
  - B: #1708's merge base (`99ef70855`);
  - D: #1708's head (`45f83ac5e`). The design first named `dd12b6e0e`. That head was replaced before any build or run because it added a null guard that #1708 then reverted, and `45f83ac5e` is the code that merges.

  The second host runs the same files, copied and hash-checked.
- Three arms, the same stress-ng binary and judy stressor, differing only in `LD_LIBRARY_PATH`: B, D and S (stock). Every `sng_judy_*` cell (1 Ki, 256 Ki and 4 Mi keys at W = 1, 2, 4, 8), one process per arm per cell per round.
- 12 rounds per run, cycling through the six orders of the three arms. Two independent runs per host under the host bench lock and that host's pin. Load windows, the discard rule and the void rule are the library A/B's.
- The layout diagnostic found the delete rate insensitive to function alignment (N64/N 0.995–1.008). So B against D measures the fix together with whatever else changed between the two commits, which is only #1708's diff.
- `scripts/diag_delete_analyze.py` writes `results/diagnostic_delete_<host>_run{1,2}.json`: two-sample BCa 95% intervals on D/B, D/S and B/S for delete, insert, find, bogo-ops/s and wall clock.

**Reading rule, on the delete rate, per cell and W, over both runs:**
- **#1679's criterion:** D/S lower bound at or above 1.0 in both runs, at every cell and W, on both hosts.
- **D/B** is FASTER, SAME, SLOWER or MIXED, by the layout diagnostic's bands.
- **Insert and find** under D/B are reported as controls, since #1708 does not touch those paths.

**Expected** (projected): D/B on delete above 1 at every size. The size of the move is not predicted from the Callgrind change, since #1668 found the delete gap's wall-clock share unmeasured.

### Delete result (reference host)

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, governor `powersave`, rustc 1.98.1, harness `9d9628307`; artifacts `results/diagnostic_delete_ref_run{1,2}.json`) (workloads: sng_judy_1k, sng_judy_256k, sng_judy_4m)

**Builds.** Under the bench lock, 01:37:03–01:38:00 UTC.
- B (`99ef70855`) reproduced N's file byte for byte (sha256 `da5814a7…`), so no library code changed between `6ec29a656` and #1708's merge base.
- D (`45f83ac5e`) is `f6bb333e…`.

**Hygiene.** Run 1 01:38:00–01:44:26 UTC and run 2 01:44:26–01:51:52, each under the bench lock. 432 processes per run. Run 1 discarded 8, its worst foreign load 1.09 core-equivalents; run 2 discarded none. Max load1 was 5.03 and 4.27 against a void limit of 12.

**Reading: #1679's criterion is NOT MET on this host.** D/B on the delete rate is FASTER at every cell and W, and D/S is at or above stock only at 256 Ki keys.

**D/S is superseded on main** by [The #1679 criterion on main](#the-1679-criterion-on-main), which re-measures the same cells with #1719 and #1720 in the library. D/B stands as the measure of #1708's change.

| Cell | W | D/B run 1 | D/B run 2 | D/S run 1 | D/S run 2 |
|---|---|---|---|---|---|
| 1k | 1 | 1.120 [1.118, 1.121] | 1.120 [1.116, 1.123] | 0.912 [0.910, 0.913] | 0.911 [0.908, 0.914] |
| 1k | 2 | 1.120 [1.113, 1.127] | 1.111 [1.076, 1.123] | 0.911 [0.906, 0.917] | 0.906 [0.877, 0.916] |
| 1k | 4 | 1.118 [1.112, 1.123] | 1.116 [1.110, 1.124] | 0.952 [0.915, 1.081] | 0.911 [0.906, 0.917] |
| 1k | 8 | 1.121 [1.120, 1.123] | 1.118 [1.101, 1.125] | 0.912 [0.911, 0.914] | 0.906 [0.891, 0.911] |
| 256k | 1 | 1.449 [1.427, 1.469] | 1.416 [1.397, 1.434] | 1.097 [1.080, 1.111] | 1.081 [1.064, 1.098] |
| 256k | 2 | 1.424 [1.402, 1.446] | 1.416 [1.398, 1.435] | 1.076 [1.060, 1.090] | 1.071 [1.057, 1.084] |
| 256k | 4 | 1.438 [1.429, 1.447] | 1.442 [1.434, 1.451] | 1.097 [1.090, 1.103] | 1.100 [1.094, 1.106] |
| 256k | 8 | 1.435 [1.431, 1.440] | 1.433 [1.431, 1.436] | 1.107 [1.105, 1.109] | 1.106 [1.105, 1.108] |
| 4m | 1 | 1.395 [1.387, 1.401] | 1.393 [1.386, 1.397] | 0.874 [0.869, 0.876] | 0.876 [0.871, 0.878] |
| 4m | 2 | 1.392 [1.386, 1.401] | 1.399 [1.391, 1.406] | 0.882 [0.878, 0.886] | 0.887 [0.881, 0.896] |
| 4m | 4 | 1.391 [1.382, 1.400] | 1.406 [1.397, 1.413] | 0.883 [0.878, 0.889] | 0.892 [0.886, 0.897] |
| 4m | 8 | 1.403 [1.394, 1.406] | 1.403 [1.396, 1.406] | 0.898 [0.893, 0.900] | 0.900 [0.897, 0.903] |

- **The fix's effect.** The delete rate rises 1.11–1.12× at 1 Ki keys, 1.42–1.45× at 256 Ki and 1.39–1.41× at 4 Mi. At 256 Ki it takes Expanse from below stock to 1.07–1.11× stock. At 1 Ki (0.91×) and 4 Mi (0.87–0.90×) a gap to stock remains, which the live-slot scan #1679 removed does not account for.
- **Insert, the control #1708 does not touch, holds.** D/B on insert is 0.984–1.006. Every interval lies inside [0.98, 1.02] except four whose lower bounds reach 0.972–0.979: three at 256 Ki and one at 4 Mi (W = 1, run 1).
- **Find moved, and #1708 does not touch find either.**
  - D/B on find is 1.033–1.067 at 1 Ki and 256 Ki, FASTER in both runs. At 4 Mi it is 0.991–1.066 and mostly MIXED.
  - The hot find function `get::locate_slot_popcnt` sits 16 bytes into a 64-byte line in B (`0x22b650`) and at offset 0 in D (`0x22b880`), the offset the layout diagnostic measured fast. That is the placement effect, not the change under test. Its size here is not measured.

### Delete result (second host)

(measured: second host AMD Ryzen 9 9955HX (Zen 5), CPUs `0-7` pinned, governor `performance` on every CPU for the timed rounds, the same stress-ng binary and B, D and stock files as the reference host (sha256 `490c0595…`, `da5814a7…`, `f6bb333e…`, `76f121a8…`), harness `9d9628307`; artifacts `results/diagnostic_delete_zen5_run{1,2}.json`) (workloads: sng_judy_1k, sng_judy_256k, sng_judy_4m)

**Hygiene.** Run 1 02:44:54–02:51:33 UTC and run 2 02:51:38–02:58:48, under the bench lock held once for this host's layout and delete runs.
- The governor was set to `performance`, and the host's CI runner container was stopped for those rounds only, both restored and read back equal afterwards (METHODOLOGY.md §3).
- 432 processes per run and none discarded. The foreign load before each run was 0.008 and 0.014 core-equivalents, and max load1 was 4.03 and 4.46 against a void limit of 16.
- The first attempt, at 00:16, stopped before anything was timed, because an idle CI job container was running and `run.sh` refuses to run beside one.

**Reading: #1679's criterion is NOT MET on this host either.**

| Cell | D/B delete (all W, both runs) | D/S delete (all W, both runs) |
|---|---|---|
| 1 Ki | 1.150–1.156, FASTER | 0.923–0.928, below stock |
| 256 Ki | 1.473–1.504, FASTER | 1.011–1.093, at or above stock |
| 4 Mi | 1.397–1.409, FASTER | 0.981–1.021: below stock at W = 1 and 2, at or above at W = 4 and 8 |

- **The fix's effect** matches the reference host's: 1.15× at 1 Ki, 1.47–1.50× at 256 Ki and 1.40–1.41× at 4 Mi.
- **Against stock, compared with the reference host.** D/S is higher here at 4 Mi (0.98–1.02 against 0.87–0.90), lower at 256 Ki (1.01–1.09 against 1.07–1.11), and about the same at 1 Ki (0.92 against 0.91). Why the 4 Mi gap is smaller on this host is not measured.
- **Controls.** Insert holds: D/B point estimates 0.996–1.007. Find moves 1.05–1.07× at 1 Ki, the placement effect seen on the reference host, and is within 2% of 1 at 256 Ki and 4 Mi.

## Diagnostic: delete-phase counters

**A diagnostic, not a pre-registered result** (#1679). METHODOLOGY.md does not cover it, and nothing below changes a verdict above.

**Question.** With #1708's fix, Expanse's stress-ng delete rate is still below stock at 1 Ki keys (0.91× on the reference host) and at 4 Mi (0.87–0.90×). Callgrind puts about 16% of the 4 Mi delete's instructions in the recursive `map_remove`'s entry and exit. Before changing the engine: where do Expanse's extra delete cycles go?

**Design, fixed before the run** (`scripts/phase_probe.c` shapes `del_1k` and `del_4m`; `run.sh <run> ref phase_delete`, which runs `scripts/diag_phase_counters.py` with `SNG_PHASE_SET=delete`):
- `del_1k`: JLI of `gen_index(i)` for `i` below 1,024, then JLD in reverse order, stress-ng's delete phase at its minimum size. Each of 10,000 repetitions rebuilds the array with counting disabled and deletes it with counting enabled, so the array is as warm as in stress-ng's run: 10,240,000 deletes. The first launch used 1,000 repetitions. A process then lasted 0.085 s, under the load window's 0.1 s minimum, so every `del_1k` process read no foreign load and was discarded. That launch is not used, for either shape.
- `del_4m`: the same at 4,194,304 keys, once.
- Two arms, differing only in `LD_LIBRARY_PATH`: D (#1708's library, `45f83ac5e`, sha256 `f6bb333e…`, the code on main) and S (stock).
- The event groups, the preflight, the rounds (12 per run, alternating the two arms' order), the discard and void rules and the analysis are the phase-counter diagnostic's above. The preflight runs on `del_4m`.

**Reading rule, D against S, per shape, over both runs.** The phase-counter rule above applies with D in N's place: MEMORY, FRONT-END, BOTH, MIXED, NO GAP or UNRESOLVED. One addition decides whether #1679's next engine increment, moving the rarely taken paths out of the recursive `map_remove`, goes ahead.
- **CALL-STRUCTURE:** D's cycles are above S's, D's `instructions` lower bound exceeds 1 in both runs, and in both runs the memory share and the front-end share are each below 0.5. Expanse does more work and is neither waiting on memory nor starved by its front end, which is where per-level call overhead would show.
- **Any other reading:** report before any engine change.

### Delete-phase result

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, governor `powersave`, perf 6.8.12, harness `80518b1bf`; artifacts `results/diagnostic_delete_phase_ref_run{1,2}.json`) (workloads: phase_del_1k, phase_del_4m)

**Hygiene.** Run 1 04:24:10–04:26:14 UTC and run 2 04:26:14–04:28:17, each under the bench lock. 192 processes per run and none discarded; the worst foreign load over any process was 0.17 core-equivalents, and max load1 was 0.99 and 1.00 against a void limit of 12.

**Reading: not CALL-STRUCTURE at either size.** `del_1k` reads FRONT-END and `del_4m` MIXED. Under the design, #1679's next engine increment does not go ahead on this evidence.

| Shape | Counter | D per op | S per op | D/S run 1 | D/S run 2 |
|---|---|---|---|---|---|
| `del_1k` | `cycles` | 157.5 | 143.8 | 1.0959 [1.0926, 1.1074] | 1.0939 [1.0929, 1.0953] |
| `del_1k` | `instructions` | 661.4 | 771.4 | 0.8574 (bc) | 0.8574 (bc) |
| `del_1k` | `idq_uops_not_delivered.core` | 144.1 | 60.70 | 2.3748 [2.3470, 2.3987] | 2.3957 [2.3830, 2.4095] |
| `del_1k` | `cycle_activity.stalls_total` | 12.46 | 3.914 | 3.1841 [3.1065, 3.4128] | 3.1901 [3.1096, 3.2496] |
| `del_1k` | `br_misp_retired.all_branches` | 0.05849 | 0.08112 | 0.7211 [0.7130, 0.7287] | 0.7314 [0.7231, 0.7390] |
| `del_4m` | `cycles` | 212.0 | 191.8 | 1.1055 [1.0987, 1.1131] | 1.0984 [1.0907, 1.1055] |
| `del_4m` | `instructions` | 745.8 | 812.9 | 0.9174 (bc) | 0.9174 (bc) |
| `del_4m` | `idq_uops_not_delivered.core` | 64.27 | 22.31 | 2.8803 [2.8622, 2.9044] | 2.8369 [2.8199, 2.8517] |
| `del_4m` | `cycle_activity.stalls_l1d_miss` | 13.95 | 11.02 | 1.2662 [1.1944, 1.3379] | 1.2242 [1.1352, 1.3077] |
| `del_4m` | `mem_load_retired.l1_miss` | 5.086 | 2.448 | 2.0774 [1.8964, 2.2339] | 2.0421 [1.8600, 2.2046] |
| `del_4m` | `br_misp_retired.all_branches` | 0.1472 | 0.1456 | 1.0104 [1.0078, 1.0134] | 1.0098 [1.0069, 1.0127] |

- **Expanse retires fewer instructions than stock on both deletes:** 0.857× at 1 Ki and 0.917× at 4 Mi. Its extra cycles are not extra work, so they are not the per-level call overhead the outlining increment targets. That overhead would show as more instructions retired.
- **1 Ki: FRONT-END.**
  - The front-end share of D's extra cycles is 1.011 and 1.034, and the memory share 0.009.
  - D's front end leaves 2.4× stock's issue slots empty, and its total stall cycles are 3.2× stock's.
  - D mispredicts fewer branches than stock (0.72×), so the empty slots are not misprediction refetch.
  - Which front-end resource is short is not measured here: the uop-source counters of the 1k find diagnostic were not in these groups.
- **4 Mi: MIXED.** The memory share is 0.145 and 0.131, the front-end share 0.346 and 0.368. D's L1 misses are 2.0× stock's, its L1D-miss stall cycles 1.22–1.27×, and its empty front-end slots 2.8×. Mispredictions are equal.
- **Not measured.** The front-end resource behind the empty slots. The layout diagnostic found the delete rate insensitive to 64-byte function alignment (N64/N 0.995–1.008), so whole-function placement does not explain it; code size or uop-cache capacity are not excluded.

## Diagnostic: front-end resource on the delete phase

**A diagnostic, not a pre-registered result** (#1679). METHODOLOGY.md does not cover it, and nothing below changes a verdict above.

**Question.** The delete-phase counters put Expanse's extra 1 Ki delete cycles in its front end, and a third of its extra 4 Mi cycles there, but not which front-end resource. Does the gap sit in uop-cache or instruction-cache capacity? That reading lets #1679's next increment proceed: moving the rarely taken paths out of the recursive `map_remove`, framed as a code-footprint change.

**Design, fixed before the run** (`run.sh <run> ref phase_delete_fe`, which runs `scripts/diag_phase_counters.py` with `SNG_PHASE_SET=delete_fe`):
- The delete-phase design above, unchanged in shapes (`del_1k`, `del_4m`), arms (D, #1708's library, against S, stock), rounds, preflight, discard and void rules.
- The event groups are those of the 1k find diagnostic: `uops`, `fe`, `misc` and `br`, beside the fixed `cycles` and `instructions`.
- `scripts/diag_phase_counters_analyze.py` writes `results/diagnostic_delete_fe_ref_run{1,2}.json`.

**Reading rule, D against S, per shape, over both runs.** It applies where D's `cycles` lower bound exceeds 1 in both runs; otherwise NO GAP or UNRESOLVED as above. Let d be D's mean cycles per process minus S's. For each fetch-latency counter, its share of d is D's mean minus S's, divided by d:
- UOP-CACHE: `dsb2mite_switches.penalty_cycles`;
- ICACHE: `icache_data.stalls`;
- ITLB: `icache_tag.stalls`;
- LCP: `decode.lcp`.

A resource is **named** when its share is at least 0.25 in both runs. Two uop-source readings can also name one. The share of an arm's delivered uops from a source is that source's mean over the sum of the four `uops` counters.
- UOP-CACHE is also named when D's share of uops from the legacy decoders (`idq.mite_uops`) exceeds S's by at least 0.10 in both runs.
- LOOP-STREAM is named when D's share from the loop stream detector (`lsd.uops`) is below S's by at least 0.10 in both runs.

What the reading decides:
- If neither of those names a resource, the reading is UNNAMED. The empty slots then sit in a front-end cost these counters do not separate.
- **Option 2 proceeds** only when UOP-CACHE or ICACHE is named on a shape. Each increment is then measured alone against the delete arms, and any Callgrind arm above +0.1% is disclosed.
- **Any other reading:** report before any engine change. This includes ITLB, LCP, LOOP-STREAM alone, or UNNAMED.

The front-end share f of the phase-counter rule is printed beside the named resources, and every counter's D/S interval is reported. The 0.25 and 0.10 bounds are fixed here, before the run.

### Front-end resource result

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, governor `powersave`, perf 6.8.12, harness `10b6847c6`; artifacts `results/diagnostic_delete_fe_ref_run{1,2}.json`) (workloads: phase_del_1k, phase_del_4m)

**Hygiene.** Run 1 ran 17:39:00–17:41:06 UTC and run 2 17:41:06–17:43:12, each under the bench lock. Run 1 had 192 processes with 2 discarded, and run 2 had 192 with none discarded. The worst foreign load over any process was 0.37 core-equivalents (run 1) and 0.04 (run 2). Max load1 was 0.93 and 1.05 against a void limit of 12. The preflight found no event that counts alone and reads zero in its group, and no row ran below 100% of the time.

**Reading: UNNAMED at both sizes.** No measured front-end resource carries the gap, so under the design #1679's outlining increment does not go ahead on this evidence.

| Shape | Counter | D per op | S per op | D/S run 1 | D/S run 2 |
|---|---|---|---|---|---|
| `del_1k` | `cycles` | 157.8 | 143.6 | 1.0990 [1.0951, 1.1052] | 1.0939 [1.0931, 1.0948] |
| `del_1k` | `idq_uops_not_delivered.core` | 144.9 | 60.45 | 2.3967 [2.3745, 2.4239] | 2.4024 [2.3855, 2.4174] |
| `del_1k` | `uops_issued.any` | 648.3 | 735.3 | 0.8817 [0.8813, 0.8823] | 0.8814 [0.8810, 0.8817] |
| `del_1k` | `idq.dsb_uops` | 597.9 | 701.6 | 0.8522 [0.8510, 0.8554] | 0.8509 [0.8504, 0.8515] |
| `del_1k` | `dsb2mite_switches.penalty_cycles` | 2.897 | 2.345 | 1.2354 [1.2163, 1.2675] | 1.2394 [1.2200, 1.2570] |
| `del_1k` | `icache_data.stalls` | 0.5347 | 0.5408 | 0.9888 [0.9684, 1.0221] | 0.9754 [0.9667, 0.9836] |
| `del_1k` | `idq.ms_uops` | 2.047 | 0.1735 | 11.7949 [11.6085, 12.0117] | 11.9368 [11.8015, 12.1178] |
| `del_1k` | `br_inst_retired.all_branches` | 122.6 | 110.1 | 1.1139 (bc) | 1.1139 (bc) |
| `del_4m` | `cycles` | 211.8 | 192.3 | 1.1014 [1.0949, 1.1070] | 1.1048 [1.0981, 1.1122] |
| `del_4m` | `idq_uops_not_delivered.core` | 64.27 | 22.41 | 2.8677 [2.8504, 2.8812] | 2.8706 [2.8501, 2.8879] |
| `del_4m` | `dsb2mite_switches.penalty_cycles` | 0.774 | 0.3865 | 2.0024 [1.7170, 2.3936] | 1.9024 [1.6636, 2.2307] |
| `del_4m` | `icache_data.stalls` | 0.1444 | 0.06643 | 2.1741 [2.1133, 2.2177] | 2.1954 [2.1525, 2.2412] |
| `del_4m` | `icache_tag.stalls` | 0.3743 | 0.1018 | 3.6766 [3.4659, 3.9310] | 3.9530 [3.7121, 4.1546] |
| `del_4m` | `idq.mite_uops` | 4.501 | 1.152 | 3.9079 [3.7839, 4.0488] | 3.8399 [3.6919, 3.9635] |
| `del_4m` | `br_inst_retired.all_branches` | 125.7 | 89.81 | 1.3992 (bc) | 1.3992 (bc) |

Every other counter's interval is in the artifacts. `decode.lcp` has no ratio, because one arm counts zero in some processes.

- **The fetch-latency counters carry almost none of D's extra cycles.** The four shares are:
  - UOP-CACHE (DSB-to-MITE switch penalty): 0.039 and 0.042 at 1 Ki, 0.020 and 0.017 at 4 Mi;
  - ICACHE: 0.000 and −0.001 at 1 Ki, 0.004 at 4 Mi;
  - ITLB: 0.001–0.003 at 1 Ki, 0.014 at 4 Mi;
  - LCP: 0.001 or less.

  The 4 Mi instruction-cache, ITLB and switch counters are 2–4× stock's, but per operation they are fractions of a cycle against 19.5 extra cycles.
- **The uop sources are nearly the same.** At 1 Ki, D's uops come 94.4% from the uop cache (DSB), 3.7–3.8% from the legacy decoders and 1.5–1.6% from the loop stream detector. Stock's come 95.7%, 3.5% and 0.8%. At 4 Mi the figures are 97.5%, 0.6% and 1.8% against stock's 99.2%, 0.1% and 0.6%. Neither the MITE shift nor the LSD shift reaches the 0.10 bound, so the uop cache is not missing D's delete code.
- **What remains.** The front end still leaves D's issue slots empty: f = 0.991 and 1.040 at 1 Ki, 0.358 and 0.349 at 4 Mi, as in the delete-phase counters. Two differences are measured:
  - D issues 0.88× and 0.91× stock's uops, but retires 1.11× (1 Ki) and 1.40× (4 Mi) stock's branches.
  - D takes 12× (1 Ki) and 56× (4 Mi) stock's microcode-sequencer uops, which is 2.0 and 0.8 uops per operation.

  A per-cycle limit on taken branches in uop-cache delivery fits the first difference. The cost of switching to the microcode sequencer fits the second. Both are **hypotheses, unmeasured here**: no counter in these groups reads taken branches per cycle or microcode-sequencer switches, so neither is a finding.
- **Next instrument, not run.** Separating them needs `br_inst_retired.near_taken` and `idq.ms_switches` (or the MS-switch cycles counter), read as shares of D's extra cycles. That would be another design, fixed before its run.

## Diagnostic: taken branches and microcode on the delete phase

**A diagnostic, not a pre-registered result** (#1679). METHODOLOGY.md does not cover it, and nothing below changes a verdict above.

**Question.** The front-end resource diagnostic above left Expanse's empty delete slots UNNAMED. Two measured differences remained:
- D retires 1.11× (1 Ki) and 1.40× (4 Mi) stock's branches while issuing fewer uops.
- D takes 12× and 56× stock's microcode-sequencer uops.

Does either carry the gap? Which instructions issue the microcode uops?

**Design, fixed before the run:**
- **Counters** (`run.sh <run> ref phase_delete_ms`, `SNG_PHASE_SET=delete_ms`). This is the delete-phase design above, unchanged in shapes (`del_1k`, `del_4m`), arms (D, #1708's library, against S, stock), rounds, preflight, discard and void rules. Three event groups sit beside the fixed `cycles` and `instructions`:
  - `ms`: `idq.ms_uops`, `idq.ms_switches`, `idq.ms_cycles_any`, `br_inst_retired.near_taken`;
  - `dsb`: `idq.dsb_cycles_any`, `idq.dsb_cycles_ok`, `idq.dsb_uops`, `uops_issued.any`;
  - `fe`: the fixed `slots` counter, `idq_uops_not_delivered.core`, `br_inst_retired.all_branches`, `idq.mite_uops`.
- `scripts/diag_phase_counters_analyze.py` writes `results/diagnostic_delete_ms_ref_run{1,2}.json`.
- **Attribution** (`run.sh 1 ref ms_attribution`, `scripts/diag_ms_attribution.py`). For each shape and arm, one probe process runs under `perf record`, with sampling enabled only around the delete phase. The event is `frontend_retired.ms_flows` with precise attribution, which counts retired instructions delivered by the microcode sequencer. If the host refuses it, the event is `idq.ms_uops` without precision, whose samples can land a few instructions after the issuing one; the artifact records which event was used. Sampling period: 503.
  - `perf annotate` gives each instruction's share of the samples. `scripts/diag_ms_attribution_analyze.py` writes `results/diagnostic_ms_attribution_ref.json`, with every instruction holding at least 1% of the samples and every function holding at least 0.5%.
  - That is one process per shape and arm: a census, not an interval.

**Reading rule for the counters: D against S, per shape, over both runs.** It applies where D's `cycles` lower bound exceeds 1 in both runs; otherwise NO GAP or UNRESOLVED as above. Let d be D's mean cycles per process minus S's, and Δ a counter's D mean minus its S mean.
- **Microcode-switch share:** 3 · Δ`idq.ms_switches` / d. The 3 cycles per switch is the switch cost constant of Intel's top-down microarchitecture analysis model, not measured on this host. Δ`idq.ms_cycles_any` / d, the cycles in which the sequencer was delivering, is reported beside it as an upper envelope and carries no verdict.
- **DSB-below-width share:** (Δ`idq.dsb_cycles_any` − Δ`idq.dsb_cycles_ok`) / d. These are the cycles in which the uop cache delivered uops but fewer than its full width.
- **Taken-branch density:** `br_inst_retired.near_taken` over `idq.dsb_uops`, D's over S's.

The verdicts:
- **MICROCODE:** the microcode-switch share is at least 0.25 in both runs. The gap points at microcode-switch cost.
- **TAKEN-BRANCH:** the DSB-below-width share is at least 0.25 and the taken-branch density ratio at least 1.10, both in both runs. The gap points at taken-branch delivery bandwidth: more taken branches per delivered uop, while the uop cache runs below its width. The DSB-below-width cycles alone do not name taken branches, since other limits can hold delivery below width too, so the density condition is part of the reading.
- **BOTH:** both named.
- **UNNAMED:** neither named.

**Reading rule for the attribution**, D per shape: the share of D's samples on a `rep`-prefixed string instruction (`movs`, `stos`, `cmps`, `scas`, `lods`). The hypothesis it tests, held as a hypothesis and not a target, is a short copy compiled to `rep movsb` in leaf removal.
- CONFIRMED at 0.5 or more;
- REFUTED at 0.1 or less;
- PARTIAL otherwise.

The functions and instructions holding the samples are named either way.

**Any reading:** report before any engine change.

### Taken-branch and microcode result

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, governor `powersave`, perf 6.8.12; counters at harness `85379ff1c`, artifacts `results/diagnostic_delete_ms_ref_run{1,2}.json`; attribution at harness `3588d4b6e`, artifact `results/diagnostic_ms_attribution_ref.json`, raw text `results/ms_attribution_raw/`) (workloads: phase_del_1k, phase_del_4m)

**Hygiene.**
- **Counter runs.** Run 1 ran 19:51:09–19:52:46 UTC and run 2 19:52:46–19:54:23, each under the bench lock. Each had 144 processes and none was discarded. The worst foreign load was 0.05 and 0.04 core-equivalents, and max load1 was 0.82 and 0.97 against a void limit of 12. The preflight found no event that counts alone and reads zero in its group.
- **Attribution.** It ran three times under the lock, and only the third is used.
  - 19:54:23 stopped on stock's 4 Mi cell, which gave no sample. `859433de8` records a zero-sample cell instead.
  - 19:55:53 stopped on the same cell, which this time gave 4 samples outside any symbol `perf annotate` disassembles. `3588d4b6e` keeps a cell under 100 samples with its count.
  - 19:56:54–19:57:54 completed.
- **Symbols.** The run's parser did not read function names from perf 6.8's annotate layout, so the instruction lists were parsed again from the run's verbatim text with the parser fixed (`ms_annotate.py`). The re-parse reproduces each cell's sample total exactly, and the artifact records it per cell.
- **Sample totals.** Instruction shares are over the samples `perf annotate` placed: 39,989 of the 40,871 samples `perf script` counts for D at 1 Ki, and 6,617 of 6,620 at 4 Mi.

**Reading: TAKEN-BRANCH at both sizes. The microcode hypothesis is not supported, and its `rep movsb` form is refuted.**

| Shape | Counter | D per op | S per op | D/S run 1 | D/S run 2 |
|---|---|---|---|---|---|
| `del_1k` | `cycles` | 157.2 | 143.6 | 1.0944 [1.0926, 1.0961] | 1.0938 [1.0926, 1.0952] |
| `del_1k` | `br_inst_retired.near_taken` | 60.36 | 61.15 | 0.9872 (bc) | 0.9872 (degenerate) |
| `del_1k` | `idq.dsb_uops` | 597.8 | 701.7 | 0.8519 [0.8510, 0.8546] | 0.8510 [0.8505, 0.8515] |
| `del_1k` | `idq.dsb_cycles_any` | 107.3 | 116.0 | 0.9254 [0.9236, 0.9282] | 0.9252 [0.9245, 0.9260] |
| `del_1k` | `idq.dsb_cycles_ok` | 58.84 | 72.34 | 0.8134 [0.8120, 0.8158] | 0.8119 [0.8106, 0.8131] |
| `del_1k` | `idq.ms_switches` | 0.2332 | 0.02572 | 9.0648 [8.9122, 9.1881] | 8.9891 [8.8858, 9.1173] |
| `del_4m` | `cycles` | 213.4 | 192.0 | 1.1114 [1.1041, 1.1174] | 1.1080 [1.1006, 1.1143] |
| `del_4m` | `br_inst_retired.near_taken` | 60.16 | 53.30 | 1.1288 (degenerate) | 1.1288 (degenerate) |
| `del_4m` | `idq.dsb_uops` | 718.2 | 815.5 | 0.8806 [0.8795, 0.8814] | 0.8815 [0.8809, 0.8822] |
| `del_4m` | `idq.dsb_cycles_any` | 122.1 | 126.6 | 0.9643 [0.9629, 0.9655] | 0.9650 [0.9640, 0.9661] |
| `del_4m` | `idq.dsb_cycles_ok` | 73.07 | 91.37 | 0.7997 [0.7973, 0.8018] | 0.8006 [0.7990, 0.8022] |
| `del_4m` | `idq.ms_switches` | 0.1026 | 0.002313 | 44.3442 [43.0378, 45.4386] | 43.7060 [40.7469, 45.9682] |

Every other counter's interval is in the artifacts. The taken-branch counts are exact per process, so their intervals collapse (`bc`, `degenerate`).

| Shape | Run | Microcode-switch share | MS-active cycles share | DSB-below-width share | Taken-branch density D/S |
|---|---|---|---|---|---|
| `del_1k` | 1 | 0.046 | 0.038 | 0.358 | 1.159 |
| `del_1k` | 2 | 0.046 | 0.038 | 0.368 | 1.160 |
| `del_4m` | 1 | 0.014 | 0.011 | 0.644 | 1.282 |
| `del_4m` | 2 | 0.015 | 0.011 | 0.665 | 1.281 |

- **Microcode switches carry under 5% of D's extra cycles.** Under the model's 3 cycles per switch they carry 0.046 at 1 Ki and 0.014–0.015 at 4 Mi. The cycles in which the sequencer delivered anything carry less, 0.038 and 0.011. D's 9× and 44× switch counts are 0.23 and 0.10 switches per delete.
- **The uop cache runs below its width in more of D's cycles.** D's uop cache delivers in fewer cycles than stock's: 0.93× at 1 Ki, 0.96× at 4 Mi. But it delivers at full width in only 0.81× and 0.80× as many. The cycles in which it delivers below full width carry 0.36–0.37 of D's extra cycles at 1 Ki and 0.64–0.67 at 4 Mi.
- **D delivers fewer uops per taken branch.** At 1 Ki, D takes as many taken branches as stock (0.987×) while delivering 0.85× its uops from the uop cache, so each taken branch ends a shorter run of uops: 1.16× stock's density. At 4 Mi it takes 1.13× stock's taken branches with 0.88× its uops, 1.28× the density. That is the TAKEN-BRANCH reading. It names the front-end limit, not the code that causes it, which this run does not locate.
- **What issues D's microcode uops.** Of D's `frontend_retired.ms_flows` samples, 94.6% (1 Ki) and 83.1% (4 Mi) fall in `map_remove::<false, false>`, the plain-tree remove. Nearly all are `lock`-prefixed read-modify-writes on three words:
  - `lock add`/`lock sub` of a register at 0x200;
  - `lock inc`/`lock dec` at 0x208;
  - `lock inc` at 0x218.

  That is the pattern of the plain-tree allocator accounting in `crates/expanse/src/alloc.rs` at D's commit: `bytes_in_use` (`fetch_add`/`fetch_sub` of the size), `live_allocs` (±1) and `total_allocs` (+1), each an atomic read-modify-write. The match is by operation pattern; the offsets were not checked against the struct layout. No sampled instruction is a `rep` string instruction (share 0.000 at both sizes), so the `rep movsb` hypothesis is REFUTED. Stock issues almost no microcode on these phases: 38 samples at 1 Ki, mostly in the probe's `read`/`write` system calls, and none at 4 Mi.
- **Not priced here.** A locked read-modify-write costs more than its microcode switch. Its own latency and ordering are back-end costs, which these front-end counters do not measure. Whether the plain-tree accounting atomics cost delete cycles beyond the 4.6% is **unmeasured**. Who reads these counters, and what gating them would remove, is the audit AGENTS.md §8.22.1 asks for first (#930).

## Diagnostic: unlocked accounting on the delete phase

**A diagnostic ablation, not a pre-registered result and not a shippable change** (#1679). METHODOLOGY.md does not cover it, and nothing below changes a verdict above.

**Question.** The attribution above puts D's microcode uops on the plain tree's locked accounting updates. What do those `lock` prefixes cost the delete phase in all, back end included?

**Build.** Both libraries come from this section's commit, which adds the diagnostic feature `ablation-unlocked-plain-acct` (`crates/expanse/Cargo.toml`). They are built on the reference host under the bench lock by `scripts/build_layout_lib.sh`, with no rustflags:
- **A**, with `expanse-trie/ablation-unlocked-plain-acct`. On a plain tree's allocation path (`alloc_raw_body!`) and free path (`free_raw`) in `crates/expanse/src/alloc.rs`, `bytes_in_use`, `live_allocs` and `total_allocs` update by a relaxed load and a store instead of a locked read-modify-write. A deferred tree's sharded accounting is unchanged.
- **D**, with no feature. This D is not the `45f83ac5e` file of the earlier delete sections. It is this commit's engine, which includes #1705, #1710 and #1714.

**Controls, before the timed run, on a host that is not the reference host (none of it timed):**
- **Default unchanged.** D's source, built with the same toolchain, reproduces a build of its parent (`e63ed38dd`) byte for byte. If it does not, report before the run.
- **Disassembly.** `objdump -d` of A and of D:
  - in A, `map_remove::<false, false>` and every function that inlines the plain allocation or free path carry no `lock`-prefixed instruction on the accounting words;
  - every `lock` instruction that remains in A is listed with its function.

  Dumps go in `results/acct_ablation_disasm/`.
- **Callgrind.** Instructions per delete for A and for D: `phase_probe` under `valgrind --tool=callgrind --toggle-collect=JudyLDel`, on both shapes. `del_1k` runs at fewer repetitions. A's count may rise, since a locked update becomes a load, an add and a store. For a diagnostic that rise is not a regression verdict.

**Cells and instrument** (`run.sh <run> ref phase_delete_acct`, which runs `scripts/diag_phase_counters.py` with `SNG_PHASE_SET=delete_acct`):
- **Shapes.** `del_1k` (10,000 × 1,024 deletes) and `del_4m` (4,194,304 deletes), as in the delete-phase sections above.
- **Arms.** A, D and S (stock), differing only in `LD_LIBRARY_PATH`. The harness stops if A and D are the same file.
- **Counters.** One user-mode `cpu_core` group: `cycles`, `instructions`, `slots`, `idq_uops_not_delivered.core`, `cycle_activity.stalls_total` and `br_inst_retired.near_taken`.
- **Wall clock.** The phase's wall clock is `phase_ns`, the probe's own `CLOCK_MONOTONIC` time summed over the counted delete passes.
- **Rounds.** 12 rounds per run, cycling through the six orders of the three arms, and two runs. The preflight runs on `del_4m`, arm D.
- **Rules carried over.** The load windows and the discard and void rules are the phase-counter diagnostic's.
- **Intervals.** `scripts/diag_phase_counters_analyze.py` writes `results/diagnostic_delete_acct_ref_run{1,2}.json`, with two-sample BCa 95% intervals on A/D, A/S and D/S for every counter and for `phase_ns`.

**Reading rule, per shape, on `cycles`, over both runs** (`acct_reading` in the analyzer). Per run, the share is (D − A) / (D − S), on the arms' mean cycles: the part of D's cycle excess over stock that A removes.
- **MATTER:** A/D's upper bound is below 1, and the share is at least 0.25, in both runs. The locked counters carry at least 0.25 of D's excess over stock. The 0.25 bar is the share the earlier front-end rules used to name a resource.
- **SMALL:** A/D's upper bound is below 1 in both runs, and the share is below 0.25 in a run.
- **NO EFFECT:** A/D's interval contains 1 in both runs.
- **SLOWER:** A/D's lower bound is above 1 in both runs.
- **MIXED:** any other combination.
- **Wall clock.** The phase wall clock's A/D is read for its side of 1 in the same way. A run where it lies on another side than the cycle ratio is reported as WALL DISAGREES, never reinterpreted.
- **Against stock.** BELOW STOCK if A/S's upper bound is below 1 in both runs, ABOVE STOCK if its lower bound is above 1 in both, otherwise NOT SEPARATED FROM STOCK.

**Expected** (projected, not derived): A/D below 1 at both shapes. No size is predicted. The microcode-switch share above (0.046 of D's excess at 1 Ki, 0.014 at 4 Mi) bounds only the front-end part of the locked instructions' cost. Their back-end cost is what this run measures.

**Amendment, made after the controls ran and before any timed data** (AGENTS.md §8.19). The pre-registration above is unchanged.
- **The byte-identical control, as written, is NOT MET, and could not have passed.** D (`cc924b150`, no feature) and P (its parent `e63ed38dd`), built with one toolchain, differ in 49 bytes. They are the build-id note and 26 words of `.data.rel.ro`, each a panic `Location` line number in `alloc.rs`, shifted by 18 or 29 lines with the column unchanged. Any edit that moves lines in that file changes those words.
- **Replacement control: MET.** `.text`, `.rodata` and `.eh_frame` are identical between D and P, and the `objdump -d` diff is empty, so the default build's code is unchanged.
- The cells, the instrument and the reading rule stand as committed. The A-against-D comparison does not depend on this control.

**What the result does not decide.** Whether a shippable form exists is a separate decision. The counters are public: `NodeAlloc::live_allocs` and `total_allocs` in Rust, and `total_node_allocs` in the Python binding. AGENTS.md §2.6 and §8.22 apply. A MATTER reading says the `lock` prefixes cost delete cycles, not that this ablation's form is the fix.

### Unlocked-accounting result

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, perf 6.8.12, rustc 1.98.1, libraries and harness `cc924b150`; artifacts `results/diagnostic_delete_acct_ref_run{1,2}.json`, `results/acct_ablation_disasm/`, `results/acct_ablation_callgrind/`) (workloads: phase_del_1k, phase_del_4m)

**Hygiene.**
- **Builds.** A (sha256 `bc6eb1d0…`) and D (`cc4c0139…`) were built 22:02:35–22:03:33 UTC under the bench lock. S is stock, `76f121a8…`.
- **Runs.** Run 1 22:03:33–22:04:28 UTC and run 2 22:04:28–22:05:22, each under the bench lock. 72 processes per run and none discarded. The worst foreign load over any process was 0.03 and 0.05 core-equivalents. Max load1 was 0.86 and 1.00 against a void limit of 12. The preflight read every event in its group.
- **Amendment timing.** The amendment above was committed at 22:03:34 UTC, one second after run 1's first process started. No timed data had been read when it was written.

**Controls** (amended above):
- **Default build:** the replacement control is MET.
- **Disassembly.** `map_remove::<false, false>` carries 92 `lock` instructions in D and 0 in A. `JudyLDel` goes from 21 to 0 and `JudyLIns` from 25 to 0. The `lock` instructions left in A are in the OCC and deferred instantiations (`<true, …>`) and the shared wrappers (`lock_summary.json`).
- **Which files.** The dumps and the Callgrind counts come from a build of the same commit, with the same rustc, on another host (A `469612fc…`, D `72acaf57…`). They are not the measured files.
- **Callgrind, `JudyLDel` inclusive** (valgrind 3.22.0):

  | Shape | Deletes | D | A | A/D |
  |---|---|---|---|---|
  | `del_1k` | 102,400 | 67,542,921 | 67,568,321 | 1.0004 |
  | `del_4m` | 4,194,304 | 3,076,256,264 | 3,082,552,070 | 1.0020 |

  The reference host's `instructions` ratio is the same, 1.0004 and 1.0020. A retires slightly more instructions than D and takes fewer cycles.

**Reading: MATTER at both shapes.** A takes fewer cycles than D in both runs. At 1 Ki A removes more than D's whole excess over stock, and at 4 Mi it removes 0.63 of it. The phase wall clock agrees on its side of 1 in every run.

| Shape | Metric | A/D run 1 | A/D run 2 | A/S run 1 | A/S run 2 |
|---|---|---|---|---|---|
| `del_1k` | `cycles` | 0.8558 [0.8373, 0.8883] | 0.8525 [0.8505, 0.8546] | 0.9411 [0.9283, 0.9904] | 0.9299 [0.9279, 0.9319] |
| `del_1k` | `phase_ns` | 0.8541 [0.8346, 0.8883] | 0.8504 [0.8465, 0.8534] | 0.9440 [0.9301, 0.9970] | 0.9282 [0.9243, 0.9322] |
| `del_4m` | `cycles` | 0.9389 [0.9253, 0.9498] | 0.9376 [0.9235, 0.9497] | 1.0401 [1.0247, 1.0537] | 1.0403 [1.0255, 1.0530] |
| `del_4m` | `phase_ns` | 0.9408 [0.9276, 0.9516] | 0.9391 [0.9254, 0.9513] | 1.0592 [1.0438, 1.0729] | 1.0594 [1.0442, 1.0723] |

| Shape | Run | D − S (cycles) | Share of it A removes |
|---|---|---|---|
| `del_1k` | 1 | 1.467e8 | 1.591 |
| `del_1k` | 2 | 1.336e8 | 1.772 |
| `del_4m` | 1 | 8.677e7 | 0.628 |
| `del_4m` | 2 | 8.826e7 | 0.632 |

- **Per delete.** At 1 Ki, D takes 158.0 cycles and A 135.2; stock takes 143.7. At 4 Mi, D takes 212.7, A 199.7 and stock 192.0.
- **Against stock.** At 1 Ki A is BELOW STOCK, 0.93–0.94× its cycles. At 4 Mi it stays ABOVE STOCK, at 1.04×.
- **Which stage moved.** Total stall cycles fall to 0.42–0.50× D's at 1 Ki and 0.84–0.85× at 4 Mi. The undelivered-uop slots move only at 4 Mi (0.66×). At 1 Ki they are 0.96–1.01×, and run 1's interval contains 1.
- **Scope.** This measures the `lock` prefixes' total cost on these two shapes, through one implementation that drops them. It does not show that this form is safe to ship. The counters are public (`NodeAlloc::live_allocs` and `total_allocs`, Python's `total_node_allocs`), and AGENTS.md §2.6 and §8.22 apply. Any shippable version is the owner's call.

## Step 0: the unlocked accounting, measured without code

**A zero-code measurement, pre-registered before it runs** (#1679). It decides the shape of the next promotion attempt.
- **Why not the split.** The attempt in #1718 keyed the lock on block size, and its Callgrind gate failed: 20 of 294 arms above +0.1%.
- **What it compares.** The form measured here is the existing diagnostic feature `ablation-unlocked-plain-acct`: every plain-path counter update unlocked, with no size test and no added code. It is compared with `main`.
- **Why it can now be the default.** Making `NodeAlloc` `Send` and not `Sync` is a separate soundness fix: no safe caller can then share one allocator across threads, so the locked updates protect nothing.

**Builds and instrument.** Callgrind on a host that is not the reference host, in the `cg968-noble` image (Ubuntu 24.04, glibc 2.39) with rustc 1.99.1, the CI toolchain. That combination reproduced CI run 43126937195 arm for arm.
- **Two builds of one commit** (`main` at this section's parent): M, default features; U, with `ablation-unlocked-plain-acct`.
- **Arms:** every arm of CI's instruction jobs:
  - `expanse-trie`'s `instructions`, `search_instructions`, `rmw_instructions` and `smoke_instructions`;
  - `expanse-capi`'s `smoke_instructions` and `vs_stock`, with stock libjudy from the image's `libjudy-dev`.
- **AArch64.** If a 64-bit Arm build is available, its disassembly records whether the locked updates compile to `__aarch64_ldadd8_relax` calls (outline atomics) or to LSE instructions, and what the unlocked form compiles to. That is a record, not a gate.

**Reading, over every arm, U against M:**
- **(i) Fully unlocked.** Every arm is within +0.1%. The next promotion unlocks every plain-path update.
- **(ii) Keyed on `OCC`.** Some arms exceed +0.1%, and for each of them the per-function delta (`callgrind_annotate --inclusive=no`, U against M) falls only in `<true, …>` instantiations or in the `Sync*` wrappers' code. The next promotion keys the unlock on the `OCC` const parameter: `OCC = false` unlocked, `OCC = true` locked token for token, so no runtime test is added.
- **(iii) Stop.** Any arm exceeds +0.1% with part of its delta in a `<false, …>` function or in a plain-tree caller. That function is attributed (per-line annotation, and `objdump` where its source did not change), and the next promotion waits for the owner.
- **Fixed in advance.** The bound is §6's review threshold and is not moved. A delta in a function of neither kind (`libc`, the bench harness) counts against (i) and is attributed under (iii).

### Step 0 result

(measured: Callgrind, rustc 1.99.1, valgrind 3.22.0, Ubuntu 24.04, on a host that is not the reference host; M and U built from `fc10d6e47` (code of `573b64d50`); artifacts `results/step0_unlocked/`)

**Reading: (iii).** Unlocking every plain-path update, with no added code, puts plain-tree arms above +0.1%. Per the pre-registration, the next promotion waits for the owner.

| Harness | Arms | Above +0.1% | Below −0.1% |
|---|---|---|---|
| `instructions` | 294 | 37 | 7 |
| `search_instructions` | 50 | 0 | 0 |
| `rmw_instructions` | 12 | 0 | 0 |
| `smoke_instructions` (`expanse-trie`) | 20 | 2 | 3 |
| `smoke_instructions` (`expanse-capi`) | 14 | 4 | 1 |
| `vs_stock` | 51 | 10 | 4 |

- **The losses are plain-tree arms, mostly the set.** The worst are `set_oscillate/random` +3.03%, `set_insert/clustered` +2.32%, `set_insert/sparse` +1.30%, and `set_insert` on the other key shapes +1.04% to +1.06%. The map loses less: `map_remove/random` +0.32%, `map_remove_revgen` +0.39%. Through the C ABI, `judy1_set_expanse/clustered` (`vs_stock`) is +2.13% and `judy1_set/clustered` (smoke) +2.19%.
- **No deferred arm moved.** All 89 `sync_*` arms are within −0.08% and +0.01%.
- **The string map gains.** The largest improvements are `strmap_churn/routes` −1.06% and `strmap_refill_small` −0.46%.
- **The counter sites cost nothing extra.** Each unlocked update compiles to one un-prefixed memory instruction (`sub %rax,0x200(%rcx)`, `decq 0x208(%rcx)`), the same count as `lock sub` and `lock decq` (`disasm/map_remove_false_false.{M,U}.s`).
- **Where the deltas sit:**
  - `set_oscillate/random`: exactly +2 instructions per operation, all on the bench loop's iterator lines. That loop never allocates. Its wrapper got statically smaller (1,404 → 1,377 instructions, and 291 → 274 `%rsp`-relative), and its registers were reassigned (the accumulator moved from `%r15` to `%r14`).
  - `set_insert/clustered`: +240,417 Ir on `mutate.rs` lines inlined into `insert_with_path_flat`, whose source did not change; its `%rsp`-relative instructions went from 555 to 574.
  - `map_remove/random`: +67,583 on `alloc.rs` lines and +44,378 on `ptr` lines, against −49,185 on `common.rs` lines.
- **What it means.** The `lock` prefixes cost nothing in instruction count. What moves the counts is the compiler's code generation in the callers that inline the allocation path, as in the split before it. This is measured as instruction deltas on lines and functions whose source did not change. The register-allocation cause is read from the disassembly, not measured.
- **AArch64:** not done in this run.

## Promotion, judged on timing

**The unlocked plain-tree accounting promoted to the default, judged on wall clock** (#1679, AGENTS.md §2.7 and §6). Pre-registered here before any timed run of the promoted build, as §8.8's second commit.
- **What is promoted.** The diagnostic `ablation-unlocked-plain-acct` form: every plain-path counter update in `alloc_raw_body!` and `free_raw` becomes a relaxed load and store. The inverse `ablation-locked-plain-acct` restores the locked updates, and the old name becomes a `compile_error!`.
- **Why it is now sound.** Since #1719, `NodeAlloc` is `Send` and not `Sync`, so no safe caller can reach one allocator from two threads.
- **Why wall clock decides.** The change removes stalls, not work: §6 makes wall clock primary for such a change. Its Callgrind costs are already known from Step 0. The owner accepted them as a written trade-off, so this section judges the promotion on timing.

### Callgrind: costs known before this registration

The arms below rose above +0.1% in Step 0 (`results/step0_unlocked/`, measured on code identical to this promotion's, against `573b64d50`; #1719 changed no arm). They are **known before this registration, accepted by the owner, and not predictions**.
- **Bound per accepted arm.** This PR's own CI run (`instruction-counts`, and the smoke and `vs_stock` jobs) must not exceed its Step 0 value by more than the 0.1% resolution.
- **Every other arm** stays within +0.1%, all `sync_*` arms included.
- **An arm over its bound** fails the registration: stop, report, and move no bound.

| Harness | Arm | Step 0 | Bound |
|---|---|---|---|
| instructions | `set_oscillate/random` | +3.025% | +3.125% |
| instructions | `set_insert/clustered` | +2.321% | +2.421% |
| instructions | `set_insert/sparse` | +1.300% | +1.400% |
| instructions | `set_insert/linear_leaf` | +1.060% | +1.160% |
| instructions | `set_insert/dense_leaf` | +1.053% | +1.153% |
| instructions | `set_insert/random` | +1.038% | +1.138% |
| instructions | `set_clear_refill/random` | +0.968% | +1.068% |
| instructions | `set_subtree_split/e1024` | +0.895% | +0.995% |
| instructions | `set_subtree_condense/h1` | +0.873% | +0.973% |
| instructions | `set_subtree_condense_control/h1` | +0.865% | +0.965% |
| instructions | `set_subtree_condense/wide` | +0.805% | +0.905% |
| instructions | `set_subtree_condense_control/wide` | +0.769% | +0.869% |
| instructions | `set_subtree_boundary_oscillate/band9` | +0.760% | +0.860% |
| instructions | `set_refill/random` | +0.757% | +0.857% |
| instructions | `set_remove/random` | +0.745% | +0.845% |
| instructions | `set_subtree_boundary_oscillate/band2` | +0.735% | +0.835% |
| instructions | `set_remove_partial/random60` | +0.711% | +0.811% |
| instructions | `set_compact_drained/random60` | +0.680% | +0.780% |
| instructions | `set_rebuild_drained/random60` | +0.663% | +0.763% |
| instructions | `map_compact_drained/random60` | +0.659% | +0.759% |
| instructions | `set_subtree_split_control/e1024` | +0.508% | +0.608% |
| instructions | `strmap_refill/routes` | +0.477% | +0.577% |
| instructions | `set_insert/sequential` | +0.452% | +0.552% |
| instructions | `map_remove_revgen/gen_256k` | +0.392% | +0.492% |
| instructions | `map_remove_revgen/gen_4m` | +0.391% | +0.491% |
| instructions | `map_remove/random` | +0.323% | +0.423% |
| instructions | `blobmap_insert_inline/random` | +0.295% | +0.395% |
| instructions | `map_rebuild_drained/random60` | +0.290% | +0.390% |
| instructions | `blobmap_remove/random` | +0.287% | +0.387% |
| instructions | `blobmap_insert/random` | +0.272% | +0.372% |
| instructions | `map_clone/random` | +0.242% | +0.342% |
| instructions | `map_remove_revgen/gen_1k` | +0.228% | +0.328% |
| instructions | `strmap_clear_refill/routes` | +0.210% | +0.310% |
| instructions | `map_regrow_after_shrink/random60` | +0.188% | +0.288% |
| instructions | `map_remove_partial/random60` | +0.179% | +0.279% |
| instructions | `blobmap_churn/random` | +0.124% | +0.224% |
| instructions | `map_small_tree/hashjudy` | +0.119% | +0.219% |
| smoke (trie) | `map_insert/random` | +0.207% | +0.307% |
| smoke (trie) | `map_ins_slot/random` | +0.206% | +0.306% |
| smoke (capi) | `judy1_set/clustered` | +2.187% | +2.287% |
| smoke (capi) | `judy1_set/random` | +0.674% | +0.774% |
| smoke (capi) | `judy1_set/sequential` | +0.408% | +0.508% |
| smoke (capi) | `judyl_insert/random` | +0.332% | +0.432% |
| vs_stock | `judy1_set_expanse/clustered` | +2.126% | +2.226% |
| vs_stock | `judy1_set_expanse/random` | +0.887% | +0.987% |
| vs_stock | `judyl_insert_expanse_dl/clustered` | +0.442% | +0.542% |
| vs_stock | `judyl_churn_expanse_dl/random` | +0.412% | +0.512% |
| vs_stock | `judysl_insert_expanse_dl/random` | +0.323% | +0.423% |
| vs_stock | `judyl_insert_expanse/random` | +0.296% | +0.396% |
| vs_stock | `judyl_churn_expanse/random` | +0.189% | +0.289% |
| vs_stock | `judyl_insert_expanse_dl/random` | +0.182% | +0.282% |
| vs_stock | `judysl_insert_expanse_dl/clustered` | +0.137% | +0.237% |
| vs_stock | `judyl_insert_expanse/clustered` | +0.101% | +0.201% |

### Wall clock

**Cells.** `scripts/phase_probe.c` drives each through the C API, so stock libjudy runs the same code.
- **Targets:** the two delete shapes, `del_1k` and `del_4m`.
- **No-loss cells:** the shapes of the worst instruction losers, added in `585c76b2c` before this registration:
  - `osc_1`: `set_oscillate`'s insert-then-remove of one key at a time, which never allocates;
  - `j1s_clustered` and `j1s_sparse`: set inserts on the Callgrind bench's own `clustered` and `sparse` keys. `j1s_clustered` is also `judy1_set` on clustered keys through the C API;
  - `ins_1k`: one insert shape at 1 Ki keys.

| field | `phase_osc_1` | `phase_j1s_clustered` | `phase_j1s_sparse` | `phase_ins_1k` |
|---|---|---|---|---|
| `workload_id` | `phase_osc_1` | `phase_j1s_clustered` | `phase_j1s_sparse` | `phase_ins_1k` |
| `group` | promote2 | promote2 | promote2 | promote2 |
| `population` | 50,000 keys, at most one present at a time | 50,000 | 50,000 | 1,024 |
| `insertion_order` | generator | generator | generator | generator |
| `probes_and_reuse` | 30 passes of 50,000 J1S+J1U pairs | 400 builds | 150 builds | 6,000 builds |
| `hit_rate` | 100% (each J1U finds its key) | n/a (inserts) | n/a (inserts) | n/a (inserts) |
| `miss_gen_method` | n/a | n/a | n/a | n/a |
| `value_dereference` | none (`Judy1`) | none (`Judy1`) | none (`Judy1`) | one store per JLI slot |
| `measured_region` | the pairs only | the inserts only; J1C and J1FA outside | as `j1s_clustered` | the inserts only; JLFA outside |
| `arm_symmetry` | P, M and S run the same binary, differing only in `LD_LIBRARY_PATH` | same | same | same |
| `statistics` | two-sample BCa 95%, 12 processes per arm per run, 2 runs | same | same | same |
| `verdict` | no-loss bound | no-loss bound | no-loss bound | no-loss bound |

**Arms and instrument** (`run.sh <run> ref phase_promote2`; the `promote2` set of `scripts/diag_phase_counters.py`):
- **Arms.** P (this PR's head) and M (its merge base on `main`) are built on the reference host under the bench lock by `scripts/build_layout_lib.sh`. S is stock.
- **Measurements.** The probe's own phase clock (`phase_ns`), plus one user-mode `cpu_core` group: `cycles`, `instructions`, `mem_inst_retired.lock_loads`, `cycle_activity.stalls_total` and `idq_uops_not_delivered.core`, three general-purpose events.
- **Rounds.** 12 rounds per run, cycling through the six orders of the three arms, one process per (round, shape, arm), and two runs. The P-core pin applies.
- **Load and rules.** Load windows carry the busy-CPU delta (§8.17). The discard and void rules are the phase-counter diagnostic's.

**Reading, P against M, in both runs** (`promote2_reading` in `scripts/diag_phase_counters_analyze.py`). It applies to the phase wall clock and to `cycles` alike:
- **Target.** `del_1k` and `del_4m` are FASTER: the upper bound is below 1.
- **No-loss bound.** On `osc_1`, `j1s_clustered`, `j1s_sparse` and `ins_1k`, the upper bound is at most **1.020**. That is a 2% tolerance, named here and never moved. It is the upper edge of this suite's SAME band, [0.98, 1.02], and code layout alone moves this instrument by about 1%: the phase-counter diagnostic's alignment-only builds read N64/N cycles of 0.9894–0.9982.
- **Verdict.** PASS only if every target and every bound holds in both runs. Otherwise FAIL: stop, report, and move no bound.
- **Counters, as expectations (projected).** `mem_inst_retired.lock_loads` per operation is 0 on P, whose plain paths run no locked instruction, and positive on M. They are reported, not gated.

**The `allow-regression:` line** is added to the pull request only after a PASS. It cites this section and the PR's own CI run, and names every losing arm.

### Promotion result

#### Wall clock: PASS

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, perf 6.8.12, rustc 1.98.1; P built from `48a2fd692` (sha256 `3734ffc9…`), M from `c83d32bed` (`96204cd9…`), S stock (`76f121a8…`); harness `48a2fd692`; artifacts `results/diagnostic_promote2_ref_run{1,2}.json`) (workloads: phase_del_1k, phase_del_4m, phase_osc_1, phase_j1s_clustered, phase_j1s_sparse, phase_ins_1k)

**Hygiene.**
- **Builds and runs.** Builds ran 05:39:29–05:40:27 UTC under the bench lock. Run 1 ran 05:40:27–05:41:57 and run 2 05:41:57–05:43:28, each under the lock.
- **Processes.** 216 processes per run. The worst foreign load over any process was 0.06 and 0.07 core-equivalents, and max load1 was 0.97 and 1.06 against a void limit of 12.
- **Discards.** Each run discarded 12 processes, all of them stock's `osc_1` cell, and all because none had a load reading: stock runs that shape in less than the load window's 0.1 s minimum. S is context only, and no P or M process was discarded.

**Every target and every bound holds in both runs**, on the phase clock and on `cycles`. P/M, phase clock, BCa 95%:

| Shape | Role | Run 1 | Run 2 |
|---|---|---|---|
| `del_1k` | target | 0.8644 [0.8594, 0.8695] | 0.8502 [0.8230, 0.8666] |
| `del_4m` | target | 0.9616 [0.9496, 0.9737] | 0.9614 [0.9498, 0.9736] |
| `osc_1` | no-loss | 0.8736 [0.8642, 0.8775] | 0.8774 [0.8736, 0.8825] |
| `j1s_clustered` | no-loss | 0.9627 [0.9584, 0.9673] | 0.9559 [0.9510, 0.9639] |
| `j1s_sparse` | no-loss | 0.9450 [0.9330, 0.9603] | 0.9327 [0.9162, 0.9407] |
| `ins_1k` | no-loss | 0.7680 [0.7623, 0.7730] | 0.7679 [0.7634, 0.7717] |

- **Every shape is faster.** That includes the four whose Callgrind counts the change raises: their upper bounds are below 1, not just below the 1.020 tolerance. `cycles` agrees with the phase clock on every shape (`results/diagnostic_promote2_ref_analysis.txt`).
- **The `lock_loads` expectation was not met; it was reported, not gated.** P still executes locked loads on these paths. Per operation, run 1 medians:

  | Shape | P | M | S |
  |---|---|---|---|
  | `osc_1` | 10.0 | 15.0 | 0 |
  | `ins_1k` | 0.156 | 2.47 | 0.020 |
  | `del_1k` | 0.039 | 2.0 | 0.0003 |
  | `del_4m` | 0.0 | 0.79 | 0.0005 |

  Stock executes almost none, so P's remaining locked loads are Expanse code outside the accounting counters. Their source is not attributed.
- **Correction to two earlier records.** On `osc_1`, M − P is 5 locked loads per insert/remove pair: the three counter updates of one allocation plus the two of one free. So through the C API each pair allocates and frees a block. The Step 0 result and #1718's attribution state that the Rust bench's `set_oscillate` loop "never allocates". That was not verified and is unverified, not established. Their per-line Callgrind attributions are measurements and stand.

#### Callgrind: every arm within its bound

(measured: CI `Perf / Callgrind Deterministic Instructions` and `Perf / Callgrind Fast Smoke`, [run 43162806617](https://github.com/orieg/expanse/actions/runs/43162806617), head `48a2fd692` against `c83d32bed`, rustc 1.99.1; `vs_stock` as amended below; artifacts `results/promote2_callgrind/`)

- **The accepted arms.** All 53 are within their bounds, at their Step 0 values to within 0.002 points. Two examples: `set_oscillate/random` +3.025% (bound +3.125%), and `judy1_set/clustered` (smoke) +2.187% (bound +2.287%).
- **No other arm** is above +0.1% across the 288 distinct `instructions` arms, the 50 `search_instructions` arms, the 12 `rmw_instructions` arms and the 34 smoke arms.
- **The `sync_*` arms** are all within −0.080% and +0.011%.

**Amendment, made after the CI run and before the verdict** (AGENTS.md §8.19).
- **What could not be checked as written.** The registration names the PR's own `vs_stock` job as the instrument for the 10 `vs_stock` bounds. That job compares Expanse with stock and never with `main`, so it carries no number to check them against.
- **What checked them instead.** They were measured with Step 0's own instrument: the same container and rustc 1.99.1, which reproduced CI's verdict arm for arm. Base `c83d32bed` and head `48a2fd692` were each run once.
- **Result.** All 10 equal their Step 0 values to the third decimal and are within their bounds. `judy1_set_expanse/clustered`, for example, is +2.126% against a bound of +2.226%.
- **Unchanged.** No bound moved.

#### Verdict: PASS

Every pre-registered target and bound holds in both runs, on the phase clock and on `cycles`, and every Callgrind arm is within its bound. Merging is the owner's decision.

## The #1679 criterion on main

**A re-measure against stock, outside METHODOLOGY.md's pre-registration** (#1679). #1708, #1719 and #1720 have landed since the last vs-stock reading. This section re-runs the delete-fix diagnostic's cells against stock on main.

**Design, fixed before the builds** (`scripts/diag_delete.py` with `SNG_DELETE_SET=main`, `run.sh <run> <host> delete_main`):
- **Arms.** The same stress-ng binary and judy stressor, differing only in `LD_LIBRARY_PATH`:
  - N: libexpanse at `5f4892932`, #1720's merge commit, built by `scripts/build_layout_lib.sh` with no flag. No library source (`crates/expanse/src`, `crates/expanse-capi`) changes between it and this design's commit.
  - D: #1708's head library (`45f83ac5e`, sha256 `f6bb333e…`), the file the delete-fix diagnostic published.
  - S: stock.
- **Toolchain control.** Before N is built, D is rebuilt from its export with the same toolchain. It must reproduce `f6bb333e…` byte for byte, or the build stops.
- **Second host.** The second host runs the reference host's files, copied and hash-checked.
- **Cells and rounds.** Every `sng_judy_*` cell (1 Ki, 256 Ki and 4 Mi keys at W = 1, 2, 4, 8) and one process per arm per cell per round.
  - 12 rounds per run, cycling through the six orders of the three arms.
  - Two independent runs per host, under the host bench lock and that host's pin (METHODOLOGY.md §3).
  - The second host's governor change and stopped CI runner are the delete-fix diagnostic's.
  - Load windows, the discard rule and the void rule are the delete-fix diagnostic's.
- **Analysis.** `scripts/diag_delete_analyze.py` writes `results/diagnostic_delete_main_<host>_run{1,2}.json`: two-sample BCa 95% intervals on N/S, N/D and D/S for delete, insert, find, bogo-ops/s and wall clock.

**Reading rule:**
- **#1679's criterion, as the issue states it:** on the delete rate, N/S lower bound at or above 1.0 in both runs, at every cell and W, on both hosts.
- **Changed side:** every insert, find and delete cell whose N/S verdict (METHODOLOGY.md §8's rule) differs from the E/S verdict in the host's published table above, and every delete cell whose side of stock differs from the published D/S.
- **N/D** shows what changed since the delete-fix diagnostic. It is the combined effect of #1719 and #1720 and of any code placement between the two files, which this design cannot separate.

**Expected** (projected): N/D on delete at or above 1 at every size, since #1720's timed promotion measured P/M 0.85–0.96 on the delete phase's time per operation. Whether the 1 Ki and 4 Mi delete cells reach stock is not predicted.

### Main result (reference host)

**Correction: stale on the measured path.** N is `5f4892932`. Since then, #1864 (`ae81e5b60`) has changed the removal walks these delete cells run, and so have the removal-walk records below. The N/S delete figures in this section therefore predate the current engine (AGENTS.md §8.7). They stay here as this design's record. [#1864's re-measure](#re-measure-1864s-branchu-demotion-from-the-floor-counts-masks-1679) measures the engine at `ae81e5b60` against stock. It uses the hot-layout build, so it does not restate N's default-build figures. Those stay pending re-measurement under [#1679](https://github.com/orieg/expanse/issues/1679).

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, governor `powersave`, rustc 1.98.1, harness `5b7d578aa`; N sha256 `3734ffc9…`, D `f6bb333e…`, S `76f121a8…`, binary `490c0595…`; artifacts `results/diagnostic_delete_main_ref_run{1,2}.json`) (workloads: sng_judy_1k, sng_judy_256k, sng_judy_4m)

**Builds.** Under the bench lock, 10:19:47–10:20:45 UTC.
- **Control.** The rebuilt D reproduced `f6bb333e…` byte for byte, so the toolchain matches the delete-fix diagnostic's.
- **N's file.** It is the file #1720's timed promotion measured as P (`3734ffc9…`).

**Hygiene.**
- **Runs.** Run 1 ran 10:20:45–10:26:42 UTC and run 2 10:26:42–10:33:36, each under the bench lock, with 432 processes per run.
- **Discards.** Run 1 discarded 7 processes, all in round 3, with a worst foreign load of 1.02 core-equivalents. Run 2 discarded none.
- **Load.** Max load1 was 4.00 and 4.35, against a void limit of 12.

**Reading: #1679's criterion is NOT MET on this host.**
- **1 Ki and 256 Ki.** The delete rate is at or above stock at every W, in both runs.
- **4 Mi.** It stays below stock at every W.

| Cell | W | N/S delete run 1 | N/S delete run 2 |
|---|---|---|---|
| 1k | 1 | 1.035 [1.031, 1.038] | 1.037 [1.036, 1.039] |
| 1k | 2 | 1.041 [1.034, 1.046] | 1.040 [1.036, 1.044] |
| 1k | 4 | 1.033 [1.026, 1.038] | 1.033 [1.027, 1.039] |
| 1k | 8 | 1.035 [1.034, 1.037] | 1.036 [1.034, 1.037] |
| 256k | 1 | 1.150 [1.128, 1.172] | 1.172 [1.148, 1.189] |
| 256k | 2 | 1.164 [1.146, 1.182] | 1.162 [1.147, 1.177] |
| 256k | 4 | 1.177 [1.171, 1.183] | 1.181 [1.174, 1.187] |
| 256k | 8 | 1.188 [1.186, 1.190] | 1.188 [1.187, 1.190] |
| 4m | 1 | 0.939 [0.932, 0.948] | 0.939 [0.938, 0.941] |
| 4m | 2 | 0.943 [0.940, 0.947] | 0.944 [0.941, 0.947] |
| 4m | 4 | 0.931 [0.925, 0.937] | 0.927 [0.922, 0.933] |
| 4m | 8 | 0.962 [0.960, 0.966] | 0.961 [0.960, 0.962] |

**Changed side against the published tables.**
- **Against this host's E/S table** (`6ec29a656`, above), 14 of the 36 `judy` cell-metrics change verdict. Every other verdict holds.
  - Delete moves from SLOWER to FASTER at every 1 Ki and 256 Ki cell (8 cells). At 4 Mi it stays SLOWER, at 0.93–0.96 against 0.64–0.65.
  - Find at 1 Ki moves from SLOWER to EQUIVALENT at W = 1 and 2, and to FASTER at W = 4 and 8.
  - Find at 4 Mi moves from INCONCLUSIVE (W = 1) and EQUIVALENT (W = 2) to FASTER.
  - Insert keeps its side everywhere. It stays SLOWER at 4 Mi, at 0.95–0.99 against 0.88–0.89, and is 1.44–1.45× stock at 1 Ki.
- **Against the delete-fix diagnostic's D/S:** the four 1 Ki delete cells move from below stock to above it. 256 Ki stays above stock, and 4 Mi below.

**What changed since the delete-fix diagnostic (N/D, both runs).** This is the combined effect of #1719, #1720 and code placement, which this design does not separate.
- **Delete:** 1.13–1.14× at 1 Ki, 1.06–1.07× at 256 Ki and 1.05–1.06× at 4 Mi.
- **Insert:** 1.30–1.32× at 1 Ki, 1.09–1.10× at 256 Ki and 1.08–1.10× at 4 Mi.
- **Find:** within 1% at 1 Ki. At 256 Ki it is 0.96–0.98, slower than D but still 1.13–1.17× stock. At 4 Mi it is 0.997–1.10. Why find at 256 Ki moved is not measured.

### Main result (second host)

**Zen 5 pending: host busy with ExpanseDB CI.** Two pre-checks, at 10:34 and 10:53 UTC, found that host's CI job containers running. By the design's terms nothing runs beside them, so nothing was staged or changed there. The criterion therefore stands as measured on the reference host only, and #1679's two-host condition is not yet tested on main.

## Diagnostic: Callgrind ranking of the #1680 shapes

**A diagnostic, not a pre-registered result** (#1680). It ranks where Expanse's instructions go on the sparsematrix gets and the 4 Mi `judy` inserts, the two shapes the phase counters above found slower than stock, and asks whether the gap is in the instruction count.

**Instruments:**
- **Bench arms.** `crates/expanse/benches/instructions.rs` (workload `core_instructions`) at `bf4cc6dd9`, run unfiltered with `--callgrind-args=--branch-sim=yes` and line tables (`CARGO_PROFILE_BENCH_DEBUG=1`), with CI's rustc 1.99.1 and iai-callgrind-runner 0.16.1 in an Ubuntu 24.04 image. The arms are `map_get_slot_ptr/sm_*` (#1702), `map_get/sm_*` and `map_ins_slot/gen_4m`, with `map_get/random` and `map_ins_slot/random` for context. A function's cost is its `callgrind_annotate --inclusive=no` rows summed over the source files its inlined code is attributed to.
- **Through the C ABI.** `scripts/phase_probe.c` under `valgrind --tool=callgrind --branch-sim=yes`, collecting inside `JudyLGet` (`sm_default`, `sm_big`) or `JudyLIns` (`judy_4m`) only. It is linked in turn against the suite's own files: N, libexpanse at `5f4892932` (sha256 `3734ffc9…`), and S, stock (`76f121a8…`). The sm shapes collect every get the probe makes, the build's lookups and both get phases: 30,000 and 3,000,000 calls.
- **The branch model is Callgrind's.** `Bcm` and `Bim` are mispredicts of its simple predictor, not of the hardware's.

### Callgrind result

(measured: Callgrind 3.22.0 in an Ubuntu 24.04 container, rustc 1.99.1, bench arms at `bf4cc6dd9`, probe linked against N `3734ffc9…` and S `76f121a8…`; artifacts `results/callgrind_1680/`, tables from `scripts/callgrind_1680_summary.py` in `results/callgrind_1680/summary.txt`) (workloads: core_instructions, phase_sm_default, phase_sm_big, phase_judy_4m)

**Through the C ABI, per call, N against S.** `Bc` and `Bi` are conditional and indirect branches executed:

| Shape | Ir N/S | `Bc` S → N | `Bi` S → N | `Bcm` S → N | `Bim` S → N |
|---|---|---|---|---|---|
| `sm_default` gets | 215.2 / 224.4 = 0.959 | 18.83 → 37.75 | 3.02 → 5.95 | 0.562 → 1.528 | 3.021 → 2.985 |
| `sm_big` gets | 213.4 / 213.8 = 0.998 | 17.73 → 34.19 | 2.01 → 6.29 | 0.564 → 0.884 | 2.014 → 3.334 |
| `judy_4m` inserts | 645.8 / 761.5 = 0.848 | 45.75 → 89.43 | 4.55 → 8.04 | 0.440 → 1.786 | 4.083 → 4.572 |

- **The gap is not the instruction count.** N executes 0.96×, 1.00× and 0.85× stock's instructions per call. The phase counters above count 1.02×, 1.05× and 0.84× on the hardware, the probe's own loop included.
- **N executes about twice stock's branches.** It executes 1.93–2.01× the conditional branches and 1.77–3.12× the indirect ones.
- **The simulated mispredicts do not reproduce the hardware's ratio.** Callgrind gives N 1.57–4.06× stock's conditional mispredicts. The phase counters measured `br_misp_retired.all_branches` at 6.4× (`sm_default`), 4.4× (`sm_big`) and 1.15× (`judy_4m`). Which of N's branches mispredict on the hardware is therefore not read from this model; the next diagnostic samples them.

**Inside Expanse, per operation, bench arms:**

| Arm | Ir/op | Ranked functions (share of Ir, Ir/op) | `Bim`/op |
|---|---|---|---|
| `map_get_slot_ptr/sm_10k` | 229.9 | `get::locate_slot_popcnt` 64.6%, 148.5; `leaf::search` 26.3%, 60.4; the arm's loop 9.1%, 21.0 | 3.023 |
| `map_get_slot_ptr/sm_1m` | 228.6 | `get::locate_slot_popcnt` 68.1%, 155.7; `leaf::search` 22.7%, 51.9; the arm's loop 9.2%, 21.0 | 3.343 |
| `map_get/random` (context) | 125.3 | `get::get_map_popcnt` 70.3%, 88.1; the arm's loop 16.8%, 21.0; `leaf::search` 12.9%, 16.2 | 3.000 |
| `map_ins_slot/gen_4m` | 634.3 | `map_insert_with_path_flat::<true>` 73.7%, 467.5, and its recursive instance 4.8%, 30.6; the arm's loop 6.9%, 44.0; glibc `memset`, `_int_malloc`, `memcpy` 8.7%, 55.9; `upgrade_b_to_u` 1.2%, 7.7 | 4.568 |
| `map_ins_slot/random` (context) | 505.6 | `map_insert_with_path_flat::<true>` 57.0%, 288.3, and its recursive instance 8.5%, 42.9; glibc `memset`, `memcpy`, `_int_malloc` 13.2%, 66.6; `build_map_leaf` 5.6%, 28.3 | 2.938 |

- **Gets.** The C-ABI walk `locate_slot_popcnt` holds 64.6–68.1% of the instructions, and every simulated indirect mispredict falls at its per-level tag dispatch (`match tag`). The leaf search holds 22.7–26.3%, 51.9–60.4 instructions per get against 16.2 on `random`.
- **4 Mi inserts.** `map_insert_with_path_flat` holds 78.5% with its recursive instance, and its tag dispatch holds 4.56 of the 4.57 simulated indirect mispredicts per insert. Allocation, zeroing and copying in glibc hold 8.7%.
- **Not measured here.** Which of these branches mispredict on the hardware, and which loads miss.

## Diagnostic: where the #1680 shapes mispredict and miss

**A diagnostic, not a pre-registered result** (#1680). The phase counters found the sparsematrix gets FRONT-END with 4.4–6.4× stock's `br_misp_retired.all_branches`, and the 4 Mi inserts MIXED with 1.80–1.91× stock's L1D-miss stall cycles. This samples which instructions those events land on.

**Design, fixed before the run** (`scripts/diag_ms_attribution.py` with `SNG_ATTR=misp`, `run.sh <run> ref misp_attribution`):
- **Arms.** N, libexpanse at `5f4892932` (sha256 `3734ffc9…`), the library of "The #1679 criterion on main", and S, stock (`SNG_PHASE_SET=gets_main`).
- **Shapes.** The phase-counter diagnostic's: `sm_default` (200 repetitions, 4,000,000 gets), `sm_big` (2,000,000 gets) and `judy_4m` (4,194,304 inserts).
- **Sampling.** Per (shape, arm) two `phase_probe` processes under `perf record`, sampling user-mode `cpu_core` events with precise attribution (`upp`), period 503, enabled only around the measured phase:
  - `br_misp_retired.all_branches`, which names the mispredicted branch;
  - `mem_load_retired.l1_miss`, which names the load that missed L1D.
- **Runs.** Two runs on the reference host under the host bench lock and the comparison's pin. One process per cell and run: a census of where the samples land, with no interval.
- **Source lines.** The release library has no line tables. N's sampled addresses are mapped to source through a twin built from `5f4892932` with line tables, at N's build paths, by function name and offset within the function. A sampled function is mapped only if the twin's body equals N's instruction for instruction once addresses, jump and call targets, RIP-relative displacements and crate hashes are normalised. Otherwise it is reported by its disassembly only.
  - *Amended before the run.* The first form of this bullet required the twin's whole `.text` to be byte-identical to N's. No line-table build can meet that: line tables change Cargo's metadata hash, and with it symbol names and function order. Passed through the profile or through `RUSTFLAGS` with stripping off, both builds give the same `.text`, which differs from N's. A control twin at N's paths without line tables reproduces N's `.text` byte for byte. In the line-table twin all 1,280 functions are equal to N's once normalised.

**Reading rule:**
- Per shape and kind, the functions' shares of the samples, every instruction holding at least 1% of them, and the events per operation estimated as samples × 503 / operations.
- Each of N's instructions above 5% is assigned to one construct: the per-level tag dispatch, the leaf search, the branch digit search (linear `find` or bitmap rank), the insert path's bookkeeping, allocation, or other.
- **Stable** when, in both runs, the same constructs hold N's three largest instruction shares on each shape and kind. Otherwise the census is reported as unstable and nothing is read from it.
- No verdict. The census names which construct an engine change would target. Any such change is pre-registered on its own, before its code.

### Attribution result

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, perf 6.8.12, harness `a75168caf`, analysis `d2a14d6b5`; N sha256 `3734ffc9…`, S `76f121a8…`; artifacts `results/diagnostic_misp_attribution_ref.json`, perf text in `results/misp_attribution_raw/`) (workloads: phase_sm_default, phase_sm_big, phase_judy_4m)

**Hygiene.** Run 1 ran 18:19:33–18:19:37 UTC and run 2 18:19:37–18:19:40, each under the bench lock. The worst foreign load over any recording was 0.04 and 0.06 core-equivalents, and max load1 was 0.0 and 0.16. `perf report --stats`, read afterwards from the recordings, shows no throttle or lost-sample records. Every recording kept 98.8–99.9% of its samples.

**Correction to the analysis, disclosed.** The first analysis divided only the samples that `perf annotate` places in a symbol. On `judy_4m` most samples fall in libc and in stock's unexported functions, so its rates read low (N's mispredicts: 198 of 1,447 samples). `6dd96a4d3` counts every recorded sample, as the design's "samples × 503 / operations" states. The instruction ranking and construct assignment are unchanged.

**Events per operation, both runs:**

| Shape | Kind | N run 1 | N run 2 | S run 1 | S run 2 |
|---|---|---|---|---|---|
| `sm_default` | mispredicts | 1.231 | 1.239 | 0.487 | 0.485 |
| `sm_default` | L1D-miss loads | 1.205 | 1.219 | 1.225 | 1.225 |
| `sm_big` | mispredicts | 0.666 | 0.668 | 0.522 | 0.523 |
| `sm_big` | L1D-miss loads | 2.484 | 2.481 | 1.984 | 1.982 |
| `judy_4m` | mispredicts | 0.174 | 0.174 | 0.151 | 0.149 |
| `judy_4m` | L1D-miss loads | 3.628 | 2.374 | 2.028 | 2.033 |

- **Stock reproduces the phase counters.** Stock's sampled mispredicts per operation equal #1712's counted ones: 0.487 against 0.4891, 0.522 against 0.5229, 0.151 against 0.1514. That is a different instrument on the same file, not a paired claim.
- **N on main mispredicts less on the gets than the published phase result shows.** Main's N gives 1.23–1.24 per get on `sm_default` and 0.67 on `sm_big`. The phase counters counted 3.117 and 2.312 on `6ec29a656`. Those are different libraries; #1705 (a branchless lower bound for linear leaves of 5–24 keys) landed between them. Which change accounts for the difference is not measured. N still mispredicts 2.5× stock's rate on `sm_default` and 1.28× on `sm_big`.
- **The 4 Mi inserts mispredict at stock's rate.** 0.174 against 0.149–0.151 per insert, 1.15–1.17×, reproduces the phase counters' 1.15×. N's L1D-miss loads per insert are 3.628 and 2.374 in the two runs, against stock's 2.03 in both; N's rate is not stable between runs and is reported, not read.

**Stability: UNSTABLE.** The rule holds on three of the six shape-and-kind cells: `sm_default` L1D misses, `sm_big` mispredicts and `sm_big` L1D misses. It fails on `sm_default` mispredicts (third instruction: 0.160 against 0.154 between two constructs), `judy_4m` mispredicts (14–17% of the samples annotated) and `judy_4m` L1D misses (the first two swap). By the design, nothing is read from the instruction census. N's instruction lists, with their source lines and inline chains, are in the artifact.

**The analyzer's construct labels do not hold for three source lines.** Its file-based rules were fixed before the run and are not changed after it:
- `node.rs:248`, a population read (`self.aux_word() & POP0_MASKS[level]`), is labelled "branch digit search";
- `get.rs:1333`, the BranchU child's tag test (`if next_tag == 0x04`), is labelled "other";
- `common.rs:19` and `:21`, the leaf search's size selection (`pop <= 16`, `pop <= 24`), are labelled "other".

**Consequence for #1680.** The sparsematrix gap the comparison publishes on the reference host (0.63–0.83× on gets, `results/baseline_ref_run{1,2}.json`) was measured on `6ec29a656`, before #1705. By §8.7 it is stale for main until the `sng_sm_judy_*` cells are re-measured against stock on main. That measurement comes before any engine change chosen from this census. It is [The sparsematrix cells on main](#the-sparsematrix-cells-on-main).

## The sparsematrix cells on main

**A re-measure against stock, outside METHODOLOGY.md's pre-registration** (#1680). The `sng_sm_judy_*` rows above measure `6ec29a656`. #1705 changed the linear-leaf search these gets reach after it, and #1708, #1719 and #1720 landed too. This re-runs those cells against stock on main, with "The #1679 criterion on main"'s design.

**Design, fixed before the run** (`scripts/diag_delete.py` with `SNG_DELETE_SET=sm_main`, `run.sh <run> <host> sm_main`):
- **Arms.** The same stress-ng binary and sparsematrix stressor, differing only in `LD_LIBRARY_PATH`:
  - N: libexpanse at `5f4892932` (sha256 `3734ffc9…`), the file "The #1679 criterion on main" measured. No library source (`crates/expanse/src`, `crates/expanse-capi`) changes between it and this design's commit.
  - E: the library of the published comparison, `6ec29a656` (`da5814a7…`), the reference host's `expcompat/lib`, hash-checked before the run.
  - S: stock (`76f121a8…`).
- **Cells and rounds.** Every `sng_sm_judy_*` cell of METHODOLOGY.md §5 (`default` and `big`, W = 1 and 8), one process per arm per cell per round, 12 rounds per run cycling the six orders of the three arms. Two independent runs under the host bench lock and that host's pin.
- **Second host.** The reference host's files, copied and hash-checked, on the delete-fix diagnostic's governor and runner terms.
- **Analysis.** `scripts/diag_delete_analyze.py` writes `results/diagnostic_sm_main_<host>_run{1,2}.json`: two-sample BCa 95% intervals on N/S, N/E and E/S for gets, puts, bogo-ops/s and wall clock. Load windows, the discard rule and the void rule are the delete-fix diagnostic's.

**Reading rule:**
- **#1680's gets criterion, as the issue states it ("parity or better with stock"):** at every `sng_sm_judy_*` cell, the N/S gets verdict (METHODOLOGY.md §8) is EQUIVALENT or FASTER, on both hosts.
- **Changed side:** every gets and puts cell whose N/S verdict differs from the published E/S verdict above.
- **N/E** is what changed since the published table. It combines #1705, #1708, #1719, #1720 and any code placement between the two files, which this design cannot separate.

**Expected** (projected): N/E on gets above 1, since the attribution diagnostic sampled fewer mispredicts per get on N than the phase counters counted on E. Whether the gets reach stock is not predicted.

### Sparsematrix result (reference host)

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, governor `powersave`, harness `c068d07e3`; N sha256 `3734ffc9…`, E `da5814a7…`, S `76f121a8…`, binary `490c0595…`; artifacts `results/diagnostic_sm_main_ref_run{1,2}.json`, reading in `results/diagnostic_sm_main_ref_analysis.txt`) (workloads: sng_sm_judy_default, sng_sm_judy_big)

**Hygiene.** Run 1 ran 18:37:30–18:41:14 UTC and run 2 18:41:14–18:46:29, each under the bench lock. 144 processes per run and none discarded. The worst foreign load over any process was 0.06 and 0.03 core-equivalents, and max load1 was 5.85 and 5.27 against a void limit of 12.

**#1680's gets criterion: NOT MET on the reference host.** N/S on gets, BCa 95%:

| Cell | W | N/S run 1 | N/S run 2 | Verdict | Published E/S verdict |
|---|---|---|---|---|---|
| `sng_sm_judy_big` | 1 | 1.136 [1.133, 1.139] | 1.138 [1.134, 1.141] | FASTER | SLOWER |
| `sng_sm_judy_big` | 8 | 0.994 [0.994, 0.996] | 0.992 [0.992, 0.993] | SLOWER | SLOWER |
| `sng_sm_judy_default` | 1 | 0.937 [0.935, 0.939] | 0.937 [0.936, 0.939] | SLOWER | SLOWER |
| `sng_sm_judy_default` | 8 | 0.936 [0.935, 0.938] | 0.937 [0.936, 0.939] | SLOWER | SLOWER |

- `sng_sm_judy_big` at W = 8 lies inside [0.95, 1.05] but below 1 in both runs, so METHODOLOGY.md §8's rule reads SLOWER, not EQUIVALENT.
- **Changed side: 3 of 8 cell-metrics.** The `big` W = 1 gets went from SLOWER to FASTER, and the `default` puts at W = 1 and 8 from SLOWER to FASTER (1.071–1.075). Every other gets and puts cell keeps its side; the `big` puts stay FASTER at 1.198–1.235.
- **N/E, what changed since the published table:** gets 1.488–1.495 (`default`) and 1.198–1.688 (`big`), puts 1.063–1.120, every interval above 1 in both runs. It is the combined effect of #1705, #1708, #1719, #1720 and code placement, which this design does not separate.
- **The published arms reproduce.** E/S gets here are 0.627–0.829, against the published 0.626–0.833.
- **Open gap.** The `default` gets (10,000 draws on `[0, 500)²`) are 0.936–0.937× stock at both W, and the `big` gets at W = 8 are 0.992–0.996×.

### Sparsematrix result (second host)

**Zen 5 pending.** That host's bench lock is held by another job, which this measurement does not run beside or disturb. #1680's two-host condition is not yet tested on main.

## Negative: the lookup walks' keys offset from a table

**A recorded negative** (#1680; the change was pull request #1726, closed unmerged). It replaced `cap_class`'s compare chain in the lookup walks (`walk_map_impl`, `step_map`, `locate_slot_impl`) with a 64-entry `u16` table read at `pop & 63`, to remove the `common.rs:19`/`:21` mispredicts that [the attribution diagnostic](#diagnostic-where-the-1680-shapes-mispredict-and-miss) found. Its pre-registration is in `docs/BENCHMARKING.md`, "Pre-registration: the lookup walks' keys offset from a table"; the verdict is **FAIL**, with two instruments outside their bounds. Arms: G, the head `b05bc0295` (libexpanse sha256 `ad9e3b33…`); M, its merge base `9b4df014a` (`cf291603…`); S, stock (`76f121a8…`).

### Increment runs (reference host)

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, harness `b05bc0295`, binary `490c0595…`; artifacts `results/diagnostic_increment_keyoff_ref_run{1,2}.json`) (workloads: every cell of METHODOLOGY.md §5)

**Hygiene.** Run 1 ran 22:21:17–22:31:30 UTC on 2026-11-12, and run 2 06:41:09–06:51:23 on 2026-11-13, each under the bench lock. 720 processes per run and none discarded; max load1 4.95 and 4.93 against a void limit of 12. Run 2 reused the libraries built for run 1 after a sha256 check. Two lapses, neither inside a timed run:
- after run 1, a polling loop of this measurement's watcher opened an ssh connection to the host at a fixed interval from 22:56 to 00:16 UTC, while nothing of this measurement ran (its process match matched itself);
- run 2 was first launched at 05:47:26 inside another job's booked window, which was idle at that moment, and was killed, with its own process group only, at 05:47:58, before its first round finished.

**Target met.** `sng_sm_judy_default` gets G/M, BCa 95%: W = 1 1.038 [1.035, 1.041] and 1.039 [1.036, 1.043]; W = 8 1.039 [1.037, 1.041] and 1.039 [1.036, 1.040]. The G/S verdict stays SLOWER at both W.

**Bounds L1 and L2 fail on `sng_judy_1k` finds**, G/M in both runs:

| W | G/M run 1 | G/M run 2 | G/S verdict | M/S verdict |
|---|---|---|---|---|
| 1 | 0.975 [0.966, 0.986] | 0.969 [0.959, 0.978] | SLOWER | EQUIVALENT |
| 2 | 0.968 [0.959, 0.977] | 0.971 [0.961, 0.980] | SLOWER | EQUIVALENT |
| 4 | 0.970 [0.965, 0.977] | 0.970 [0.963, 0.978] | SLOWER | EQUIVALENT |
| 8 | 0.970 [0.958, 0.976] | 0.970 [0.966, 0.974] | SLOWER | FASTER |

Why the 1k finds lose is not measured. A hypothesis, unmeasured: on a small tree whose leaves share a size class, `cap_class`'s branches predict and yield the offset as a constant, while the table puts a dependent load in front of the key load.

### Instruction counts

- **x86-64 deterministic and smoke** (CI run [43312193022](https://github.com/orieg/expanse/actions/runs/43312193022) at `b05bc0295`): every arm at most +0.038% and +0.0007%.
- **AArch64 smoke** (same run): `map_get random` +1.034% (853,284 against 844,549), over the +0.1% bound. A local replica reproduces it to 13 Ir (Callgrind 3.24.0, Debian trixie arm64 container, rustc 1.99.1; `results/callgrind_1680/keyoff/aarch64_smoke_head_vs_base.txt`). All of the +8,735 Ir sit in the lookup walk inlined into the bench loop. Of the 10,000 gets, 2,113 reach a linear leaf. On each of them the head runs one 34-instruction path. M runs a 22-instruction path, and its `cap_class` branch chain (`cmp #0x11`, `#0x19`, `#0x21`, each arm calling `leaf::search` with a constant offset) adds 16,623 Ir, 7.9 per visit on this key mix. The head's path holds the table's `and`/`ldrh`/`add`, an `adrp`/`add` rematerialisation and six register moves around its `bl leaf::search`, none of which M's has (`results/callgrind_1680/keyoff/aarch64_map_get_random_walk_instr.txt`).
- **x86-64 with `-C target-cpu=x86-64-v3`** (a diagnostic, not a pre-registered instrument; Callgrind 3.22.0, Ubuntu 24.04 container, rustc 1.99.1; `results/callgrind_1680/keyoff/x86_64_v3_instructions_head_vs_base.txt`): 4 of 298 arms over +0.1%, `map_get clustered` +2.302%, `sync_strmap_remove` +1.190%, `map_get sequential` +0.893% and `sync_strmap_churn` +0.540%, while `map_get random` is −0.586% and `map_get dense_leaf` −4.220%. The `sync_strmap_*` paths do not contain the change.
- **wasm32 and wasm64 fuel** (base against head built in one container, wasmtime 48.0.0; `results/callgrind_1680/keyoff/wasm_fuel_*.json`): no arm above +0.1%; wasm64 `map_get random` −1.20%, `map_get clustered` −3.17%.

**Reading.** Whether the table saves or costs instructions depends on how the walk is inlined into each caller under each `target-cpu`, not on `target_arch`, so a `cfg(target_arch)` gate would key on the wrong variable.

### Mispredicts, head against base (reference host)

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, harness `0e0030af2` (`run.sh <run> ref misp_increment`, `SNG_PHASE_SET=gets_inc`), the design of [the attribution diagnostic](#diagnostic-where-the-1680-shapes-mispredict-and-miss) with arms G, M and S; artifacts `results/diagnostic_misp_increment_keyoff_ref_run{1,2}.json`, perf text in `results/misp_increment_raw/`) (workloads: phase_sm_default, phase_sm_big, phase_judy_4m)

Runs at 06:54:13–06:54:18 and 06:54:18–06:54:23 UTC, each under the bench lock. Events per operation, samples × 503 / operations:

| Shape | Kind | G run 1 | G run 2 | M run 1 | M run 2 |
|---|---|---|---|---|---|
| `sm_default` | mispredicts | 1.099 | 1.090 | 1.231 | 1.233 |
| `sm_default` | L1D-miss loads | 1.234 | 1.200 | 1.275 | 1.204 |
| `sm_big` | mispredicts | 0.669 | 0.673 | 0.668 | 0.667 |
| `sm_big` | L1D-miss loads | 2.539 | 2.448 | 2.558 | 2.487 |

On `sm_default` the table removes 0.13–0.14 mispredicts per get, and M's `cap_class` sites (`cmp $0x11,%rsi` with 0.157 of M's run-1 samples, `cmp $0x19,%rsi` with 0.090) are absent from G's. L1D misses do not move, so the gets' gain is consistent with fewer mispredicts. `judy_4m`'s L1D-miss rate for M reads 3.784 and 2.128 in the two runs and is not read.

**Not run.** The verdict was FAIL before them, so the `compare` pairings, the second host and the `concurrency` report were not run for this change.

## Diagnostic: the 4 Mi phases on main

**A diagnostic, not a pre-registered result** (#1679, #1680). The 4 Mi inserts and deletes stay below stock on main (#1679's criterion on main, and #1721's 4 Mi insert cells). The last phase counters on these shapes measured `6ec29a656`. Those runs also show something no reading has addressed: E's L1D-miss loads per insert range over 2.29–5.22 between processes on the same keys, while stock's stay at 2.08–2.81 (`results/diagnostic_phase_counters_ref_run{1,2}.json`, `phase_judy_4m`). This re-takes the counters on main before any attribution.

**Design, fixed before the run** (`scripts/diag_phase_counters.py` with `SNG_PHASE_SET=big_main`, `run.sh <run> <host> phase_big_main`):
- **Arms.** N, main's library at the commit `SNG_MAIN` names, built by `scripts/build_layout_lib.sh` and hash-recorded; E, the published comparison's library (`da5814a7…`); S, stock (`76f121a8…`).
- **Shapes.** `judy_4m` (4,194,304 inserts of `gen_index(i)`) and `del_4m` (the same keys, inserted and then deleted in reverse order, the deletes measured), one repetition each.
- **Counters.** The phase-counter diagnostic's groups (`mem`, `stall`, `l3`, `fe`), each in its own process beside the fixed `cycles` and `instructions`. 12 rounds per run over the six arm orders. Two runs on the reference host under the host bench lock and the comparison's pin.

**Reading rule:**
- Per shape and counter, N/S and N/E as that diagnostic computes them (BCa 95% on the ratio of means), and the events per operation.
- **Spread:** per arm, the range of each process's L1D-miss loads and cycles per operation. N's spread *persists* if, in both runs, N's L1D-miss range is wider than twice S's.
- No verdict and no engine change. If N's spread persists, the next diagnostic records, per process, what could vary between processes with identical keys and code (huge-page backing of the allocator's pages and their alignment). It is designed and committed before it runs.

**Expected** (projected): N/S cycles per insert above 1 on `judy_4m`, as on E. Whether the spread persists on main is not predicted.

### 4 Mi phases result (reference host)

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, harness `84c441684`, N main `c386578f8` (sha256 `9b42a88b…`), E `da5814a7…`, S `76f121a8…`; artifacts `results/diagnostic_big_main_ref_run{1,2}.json`) (workloads: phase_judy_4m, phase_del_4m)

**Hygiene.** Both runs ran 08:20–08:23 UTC under the bench lock, 288 processes each, none discarded; max load1 0.92 and 0.99 against a void limit of 12.

**Cycles per operation, BCa 95%:**

| Shape | N/S run 1 | N/S run 2 | E/S run 1 | E/S run 2 |
|---|---|---|---|---|
| `judy_4m` | 1.0245 [1.0159, 1.0337] | 1.0300 [1.0215, 1.0368] | 1.1402 [1.1308, 1.1478] | 1.1358 [1.1256, 1.1444] |
| `del_4m` | 1.0273 [1.0189, 1.0356] | 1.0286 [1.0208, 1.0367] | 1.5499 [1.5410, 1.5587] | 1.5419 [1.5343, 1.5502] |

N retires fewer instructions than S (0.822× on inserts, 0.919× on deletes) and more branches (1.314×, 1.403×). Its L1D-miss loads per operation are 1.60–1.82× S's on inserts, and its stall cycles waiting on them (`cycle_activity.stalls_l1d_miss`) 1.85–1.96×.

**Spread: persists.** Per process, in both runs, N's range of L1D-miss loads per operation is more than twice S's:

| Shape | Run | N L1D-miss loads per op | S L1D-miss loads per op | N cycles per op | S cycles per op |
|---|---|---|---|---|---|
| `judy_4m` | 1 | 2.90–5.21 | 2.21–2.66 | 161.2–179.1 | 165.1–171.3 |
| `judy_4m` | 2 | 2.92–5.21 | 2.19–3.05 | 163.2–178.1 | 165.4–171.2 |
| `del_4m` | 1 | 3.31–5.83 | 2.37–2.75 | 190.5–205.1 | 188.8–197.5 |
| `del_4m` | 2 | 3.33–5.53 | 2.38–2.70 | 191.0–207.4 | 188.9–197.1 |

- **The spread carries the cycles.** Over N's 12 `mem`-group processes per shape and run, L1D-miss loads and cycles per operation correlate at 0.983–0.999, about 5.3–6.0 cycles per additional miss.
- **The deletes are bimodal.** N's processes sit near 3.34 misses and 191–192 cycles per delete, or at 5.07–5.83 misses and 201–205 cycles, with two processes between them, both in run 2 (3.65 and 193; 4.42 and 197). S runs 190–197 cycles.
- **Reading, as a description of these runs only:** N's processes with the fewest L1D misses run the inserts below S's cycles and the deletes within S's range. N's deficit against S on both 4 Mi phases is then the share of processes in the high-miss state. The keys and the code are the same in every process, so what differs between them is not identified here.

Per the reading rule, the next diagnostic records per process what could differ between them. It is designed and committed before it runs.

## Diagnostic: the 4 Mi phases' per-process layout

**A diagnostic, not a pre-registered result** (#1679, #1680). [The 4 Mi phases on main](#diagnostic-the-4-mi-phases-on-main) found N's processes in a low-miss or a high-miss state on identical keys and code. This asks one question: does the state follow the process's virtual-address layout?

**What is already settled, and not repeated here.** Huge-page backing was measured as a treatment in #782 (`docs/benchmarks/masstree_comparison/README.md`): `GLIBC_TUNABLES=glibc.malloc.hugetlb=1` took the probe's `AnonHugePages` from 0 kB to 573 MB, removed translation misses and cut `map_get` cycles by 7.2%. #1096's D2 measured paging sensitivity with `--hugetlb` on the patricia suite. #782 records its host's transparent huge pages in `madvise` mode, with 0 kB by default; this run reads the mode itself. This design applies no huge-page treatment and changes no host setting. It records `AnonHugePages` per process only to confirm that huge pages are not in play on these runs.

**Design, fixed before the run** (`scripts/diag_phase_counters.py` with `SNG_PHASE_SET=big_layout`, `run.sh <run> <host> phase_big_layout`):
- **Arms.** N, main's library (`SNG_MAIN`), and S, stock, as in the 4 Mi phases on main; NR and SR, the same two files with the probe run under `setarch <arch> -R`, which turns address-space randomisation off for that process only. The host's `randomize_va_space` and transparent-huge-page mode are read and recorded, not changed.
- **Shapes.** `judy_4m` and `del_4m`, one repetition each.
- **Counters.** The `mem` group only (`mem_load_retired.l1_miss`, `l2_miss`, `l3_miss`, `br_misp_retired.all_branches`) beside `cycles` and `instructions`. 24 rounds per run, one per order of the four arms. Two runs on the reference host under the host bench lock and the comparison's pin.
- **Layout record.** With `SNG_LAYOUT=1`, `phase_probe.c` prints, outside the counted phase and while the array is populated, its `AnonHugePages` and the start and end of its `[heap]` mapping and of each anonymous mapping of at least 1 MiB. It prints nothing else, and the counted phase is unchanged.

**Reading rule:**
1. **Treatment check.** Within each of NR and SR, every process's layout lines must be identical within a shape, and within N they must differ between processes. Otherwise address-space randomisation was not switched as designed, and nothing below is read.
2. **Huge pages.** `AnonHugePages` per arm. Any non-zero value is reported and stops the reading at rule 1, since this design assumes none.
3. **Collapse.** Per shape, NR *collapses* if, in both runs, NR's per-process range of L1D-miss loads per operation is at most twice SR's. It is reported with the state NR lands in: low if NR's mean is nearer N's lowest-miss processes, high otherwise. N must still show its spread (more than twice S's range) in the same run, or that run is not read.
4. **If NR collapses**, the state follows the virtual layout, and N's processes are tabled by state against their mapping start addresses modulo 4 KiB and modulo 2 MiB. That is an association; which address property causes the state is a separate question and is not claimed.
5. **If NR does not collapse**, the state does not follow the virtual layout as `setarch -R` fixes it, and its cause stays unidentified. No mechanism is named.
- N/S, NR/SR and N/NR cycle ratios are reported (BCa 95%). No verdict and no engine change.

**Expected** (projected): `AnonHugePages` 0 kB on every process. Whether NR collapses is not predicted.

### Layout result (reference host)

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, `randomize_va_space` 2, transparent huge pages `madvise`, harness `e73966f17`, N main `c386578f8` (sha256 `9b42a88b…`), S `76f121a8…`; artifacts `results/diagnostic_big_layout_ref_run{1,2}.json`, reading from `scripts/diag_phase_counters_analyze.py`) (workloads: phase_judy_4m, phase_del_4m)

**Hygiene.** Run 1 ran 08:40:20–08:41:26 UTC and run 2 08:41:26–08:42:33, each under the bench lock, 192 processes each and none discarded; max load1 0.69 and 0.94 against a void limit of 12.

**Rule 1, treatment check: PASS** in both runs and on both shapes. NR's 24 processes show one layout, as do SR's, and N's and S's show 24 different layouts.

**Rule 2, huge pages: none.** `AnonHugePages` is 0 kB on every process of every arm, as #782 found on this host.

**Rule 3, collapse: NR does not collapse**, on either shape in either run. N's spread holds in every run, so each run is read.

| Shape | Run | N L1D-miss loads per op | NR | S | SR | NR range vs 2 × SR range |
|---|---|---|---|---|---|---|
| `judy_4m` | 1 | 2.86–5.22 | 2.51–5.22 | 2.16–2.96 | 2.08–3.05 | 2.71 vs 1.94 |
| `judy_4m` | 2 | 2.58–5.22 | 3.35–5.22 | 2.08–2.70 | 2.20–2.86 | 1.87 vs 1.32 |
| `del_4m` | 1 | 3.33–4.86 | 3.38–6.00 | 2.37–2.72 | 2.30–2.68 | 2.62 vs 0.74 |
| `del_4m` | 2 | 3.32–5.10 | 3.43–5.47 | 2.31–2.77 | 2.30–2.63 | 2.04 vs 0.66 |

**Rule 5 applies.** With the same virtual layout in every process, N still lands in the low-miss and the high-miss state. The state does not follow the virtual layout as `setarch -R` fixes it, and its cause remains unidentified. No mechanism is named.

**Cycles per operation, BCa 95%**, reported:

| Shape | Pair | Run 1 | Run 2 |
|---|---|---|---|
| `judy_4m` | N/S | 1.0292 [1.0156, 1.0406] | 1.0350 [1.0242, 1.0439] |
| `judy_4m` | NR/SR | 1.0326 [1.0195, 1.0418] | 1.0311 [1.0215, 1.0386] |
| `judy_4m` | N/NR | 0.9937 [0.9788, 1.0085] | 0.9955 [0.9831, 1.0063] |
| `del_4m` | N/S | 1.0092 [1.0008, 1.0175] | 1.0089 [1.0007, 1.0171] |
| `del_4m` | NR/SR | 1.0329 [1.0258, 1.0410] | 1.0342 [1.0272, 1.0400] |
| `del_4m` | N/NR | 0.9821 [0.9729, 0.9917] | 0.9777 [0.9702, 0.9863] |

- N's delete cycles against S are 1.009 here and 1.027–1.029 in the 4 Mi phases on main, the same files on the same host: the share of processes in each state differs between those runs. A 4 Mi cell's N/S therefore depends on that share, which neither design controls.
- With randomisation off, N's deletes ran 1.8–2.2% slower than with it on, in both runs, and NR's mean L1D-miss loads per delete (4.57, 4.71) are above N's (4.01, 4.02). This is recorded as observed; why the fixed layout leans to the high-miss state is not measured.

## Diagnostic: the 4 Mi phases under a simulated cache

**A diagnostic, not a pre-registered result** (#1679, #1680). The layout diagnostic found N's per-process state with the virtual layout held fixed. This is the deterministic control: does a cache model that sees only virtual addresses produce the state when the layout varies?

**Derived before the run.** A layout change moves mappings by whole 4 KiB pages: natively the 4 Mi array lives in `[heap]`, whose base randomisation moves by pages, and valgrind's `--aspace-minaddr` moves the client's mappings by pages. The L1D geometry, 49,152 / (12 × 64) = 64 sets of 64-byte lines, indexes on 64 × 64 = 4,096 bytes, one page (`index_span` in the driver, asserted at import). So in a virtual-address model an access's L1D set depends only on its offset within its page, which a page move preserves, and the simulated L1D misses cannot depend on the layout. The simulated L2 (1,310,720 / (10 × 64) = 2,048 sets, a 128 KiB index span) can.

**Design, fixed before the run** (`scripts/diag_cachesim.py`):
- **Instrument.** Callgrind's cache simulator (`--cache-sim=yes`) with the reference host's geometry: `--D1=49152,12,64`, `--LL=1310720,10,64` (the P-core's L2 as the last level), `--I1=32768,8,64`. It models no prefetcher and no physical addresses.
- **Arms.** The reference host's files, hash-checked: N, main's library at `c386578f8` (`9b42a88b…`), and S, stock (`76f121a8…`). `phase_probe.c` from the layout diagnostic, compiled against S as there.
- **Shapes and counts.** `judy_4m` and `del_4m`. The read count is the inclusive cost of the API call the phase consists of: `JudyLIns` on `judy_4m` (every insert is the phase), `JudyLDel` on `del_4m` (the inserts that build the array call `JudyLIns`, outside it). `D1mr` (simulated L1D read misses) per operation is the quantity compared with the hardware's L1D-miss loads.
- **Layouts.** 24 values of `--aspace-minaddr`, each 4 KiB-aligned and all distinct modulo 2 MiB. Each process prints its layout (`SNG_LAYOUT=1`).

**Reading rule:**
1. **Treatment check.** Each arm's 24 processes must print 24 different layouts on each shape. Otherwise nothing is read.
2. **Unimodal or bimodal.** Per arm and shape, N's simulated `D1mr` per operation is *unimodal* if its 24 values span at most 0.1% of their mean, and *bimodal* if they form two groups whose means differ by more than 10% of the lower mean. The derivation predicts unimodal (an exact match across layouts).
   - Unimodal: the per-process state lies outside the virtual-address cache model, and that is recorded. Where N's simulated `D1mr` per operation falls against the hardware's two states (the 4 Mi phases on main: about 2.9–3.3 and 5.1–5.8 per operation) is reported as an association only, since the model has no prefetcher.
   - Bimodal: the state is driven by the virtual address after all, and the layouts are tabled by group.
   - Anything else is reported as found, with no reading.
3. `DLmr` (simulated L2 read misses) per operation is reported, not read.

### Simulated-cache result

(measured: valgrind 3.22.0 Callgrind cache simulator in an Ubuntu 24.04 container on an x86-64 host, `--D1=49152,12,64 --LL=1310720,10,64 --I1=32768,8,64`, harness `60b1c70d4`; N sha256 `9b42a88b…`, S `76f121a8…`, the reference host's files; artifact `results/callgrind_1680/cachesim/cachesim.json`) (workloads: phase_judy_4m, phase_del_4m)

**Rule 1, treatment check: PASS.** Each arm's 24 processes printed 24 different layouts on each shape.

**Rule 2: unimodal, an exact match across layouts.** Simulated L1D read misses (`D1mr`) per operation:

| Arm | `judy_4m` | `del_4m` |
|---|---|---|
| N | 5.3156 at every layout | 7.5238 at every layout |
| S | 3.2622 at every layout | 3.0324 (two values, 12,718,741 and 12,718,742 in all) |

As derived, a virtual-address model does not produce the state: moving the layout by whole pages leaves N's simulated L1D misses unchanged to the last miss. The per-process state seen on the hardware therefore lies outside the virtual-address cache model, which has no prefetcher and no physical addresses.

**Association with the hardware states, not a reading.** N's simulated L1D read misses per insert (5.32) sit at the hardware's high state (about 5.2 per insert), and per delete (7.52) above it (5.1–5.8). Stock's simulated misses (3.26, 3.03) are above its hardware counts (2.1–3.1). So on this hardware both libraries miss L1D less than an LRU model with no prefetcher predicts, and N's low-miss processes miss much less. What the hardware does differently in those processes is not measured here.

- **Simulated L2 read misses** (`DLmr`) vary with the layout, as the derivation allows, by at most 0.2%: N 0.1599–0.1600 per insert and 0.5085–0.5093 per delete, S 0.0596–0.0604 and 0.3218–0.3226.
- **Cross-check.** N's simulated instructions per insert (645.80) agree with the hardware count in [the 4 Mi phases on main](#diagnostic-the-4-mi-phases-on-main) (645.2), so the inclusive `JudyLIns` cost is the phase.

**Where this leaves the 4 Mi gap.** The state is not huge pages, not the virtual layout and not the virtual-address cache geometry. What remains are properties the model leaves out: physical page placement, and hardware behaviour such as prefetching and replacement. [The 4 Mi phases' physical frames](#diagnostic-the-4-mi-phases-physical-frames) measures physical placement per process.

## Diagnostic: the 4 Mi phases' physical frames

**A diagnostic, not a pre-registered result** (#1679, #1680). The per-process state does not follow the virtual layout (the layout diagnostic). With the layout held fixed, a virtual-address cache model gives the same L1D misses at every layout ([the simulated-cache control](#diagnostic-the-4-mi-phases-under-a-simulated-cache)). This asks whether the physical frames under the array separate N's high-miss and low-miss processes.

**Privilege and data handling, fixed by the owner's terms.** Frame numbers in `/proc/self/pagemap` read as 0 without `CAP_SYS_ADMIN`. Each process's single per-process command (`perf stat … phase_probe …`) runs under `sudo -n`, and nothing else is elevated. The driver checks `sudo -n true` first and stops if privilege is not available non-interactively. No host setting changes. perf writes its rows to a file the unprivileged driver opened. The probe prints only aggregates of the frames, never a frame number or physical address, and only those aggregates are recorded or published.

**Design, fixed before the run** (`scripts/diag_phase_counters.py` with `SNG_PHASE_SET=big_pfn`, `run.sh <run> <host> phase_big_pfn`):
- **Arms.** N, main's library (`SNG_MAIN`), and S, stock, as in the 4 Mi phases on main.
- **Shapes and counters.** `judy_4m` and `del_4m`; the `mem` group beside `cycles` and `instructions`; 24 rounds per run; two runs on the reference host under the host bench lock and the comparison's pin.
- **Frames.** With `SNG_LAYOUT=2`, the probe walks its `[heap]` mapping, where the 4 Mi array lives (the layout diagnostic), outside the counted phase and with the array populated. It prints four aggregates:
  - present pages, and how many read frame 0 (the privilege check);
  - contiguity: maximal runs of virtually consecutive pages on consecutive frames, and the longest run;
  - the L2 page-colour histogram, frame mod 32. The P-core L2 has 1,310,720 / (10 × 64) = 2,048 sets of 64-byte lines, indexing 128 KiB, 32 pages, so a page's L2 sets follow its frame mod 32.
- **Not covered.** The last-level cache's slice hash is not documented, so no LLC colour is computed. The host has one NUMA node, which is recorded, so node placement cannot differ between processes.

**Reading rule:**
1. **Privilege check.** Every process must report a non-zero count of present pages and no frame that reads 0. Otherwise nothing is read.
2. **Spread.** In each run, N's per-process range of L1D-miss loads per operation must exceed twice S's, as in the earlier diagnostics. A run where it does not is not read.
3. **Association.** For each property per process (contiguity, 1 − runs / present pages; the longest run; colour imbalance, the largest colour count over the mean; colour CV), Spearman's ρ with L1D-miss loads per operation over N's 24 processes per shape. A property is *associated* with the state if |ρ| ≥ 0.7 in both runs with the same sign. ρ = 0.7 at n = 24 is t = 4.60 on 22 degrees of freedom, two-sided p ≈ 1.4 × 10⁻⁴ in the t approximation, and both runs must meet it. S's ρ is reported beside it as a control.
4. **If a property is associated,** the physical placement it summarises is associated with the state. It is reported as an association, not a cause. **If none is,** these frame aggregates do not separate the states, the cause stays unidentified, and the attribution stops here.

**Expected** (projected): none predicted.

### Physical-frame result (reference host)

(measured: reference host Intel Core i9-12900F, one NUMA node, pin `0,2,4,6,8,10,12,14`, harness `a80e14161`, N main `c386578f8` (sha256 `9b42a88b…`), S `76f121a8…`; artifacts `results/diagnostic_big_pfn_ref_run{1,2}.json` (counters) and `results/diagnostic_big_pfn_ref_aggregates.json` (per-process frame aggregates, no frame numbers)) (workloads: phase_judy_4m, phase_del_4m)

**Hygiene.** Run 1 ran 09:40:18–09:40:53 UTC and run 2 09:40:53–09:41:27, each under the bench lock, 96 processes each and none discarded; max load1 0.44 and 0.66 against a void limit of 12. Only the per-process `perf stat … phase_probe …` commands ran under `sudo -n`. No file owned by root was left in the results or work directories (checked after the runs).

**Rule 1, privilege check: PASS.** Every process read all of its `[heap]` frames: 17,362 present pages in each N process and 17,444 in each S process, none reading 0.

**Rule 2, spread: holds** in both runs. N's L1D-miss loads per operation range 2.56–5.21 and 3.17–5.22 on `judy_4m`, and 3.32–6.06 and 3.32–5.62 on `del_4m`, each more than twice S's range.

**Rule 3: no property is associated with the state.** Spearman's ρ with L1D-miss loads per operation over N's 24 processes:

| Shape | Property | N ρ run 1 | N ρ run 2 | S ρ run 1 | S ρ run 2 |
|---|---|---|---|---|---|
| `judy_4m` | contiguity | −0.010 | −0.169 | 0.289 | 0.176 |
| `judy_4m` | colour imbalance | 0.036 | 0.150 | −0.136 | 0.100 |
| `judy_4m` | colour CV | −0.039 | 0.084 | 0.241 | −0.001 |
| `del_4m` | contiguity | 0.230 | −0.443 | −0.095 | 0.257 |
| `del_4m` | colour imbalance | 0.072 | −0.376 | −0.233 | −0.010 |
| `del_4m` | colour CV | 0.095 | 0.173 | −0.437 | 0.098 |

- **Longest run:** 2 frames in every process of both arms, so ρ is undefined for it.
- **The two libraries' frames look alike.** Contiguity is 0.28–0.46 for N and 0.30–0.49 for S. Colour imbalance is 1.06–1.14 for N and 1.06–1.13 for S. Colour CV is 0.032–0.063 for N and 0.031–0.059 for S.

**Rule 4: these frame aggregates do not separate the states**, so the attribution stops here. Across the four diagnostics, N's per-process high-miss state on the 4 Mi phases is not explained by:
- huge-page backing (none present);
- the virtual layout (it persists with the layout fixed);
- a virtual-address cache model (unimodal across layouts);
- frame contiguity or L2 page colour (no association).

Its cause is unidentified. What these instruments leave out includes the last-level cache's slice hash, which is undocumented, and hardware state such as prefetcher and replacement behaviour. None of them is named as a cause.
[The 4 Mi phases repeated in one process](#diagnostic-the-4-mi-phases-repeated-in-one-process) tests both.

## Diagnostic: the 4 Mi phases repeated in one process

**A diagnostic, not a pre-registered result** (#1679, #1680). [The physical-frame diagnostic](#diagnostic-the-4-mi-phases-physical-frames) left two untested candidates for N's per-process high-miss state: the last-level cache's slice hash, and hardware state such as prefetcher and replacement behaviour. Neither can be read directly. The slice hash is undocumented, and no counter reads replacement state. This design separates them by repeating the phase inside one process and asking whether the state follows that process's physical frames.

**Premise.** The slice-selection function maps a physical address to a slice, and it does not change while the host runs. Maurice et al. reverse-engineered it on earlier Intel parts as a fixed function of the physical address bits ("Reverse Engineering Intel Last-Level Cache Complex Addressing Using Performance Counters", RAID 2015). This design assumes the same holds on this host's part and does not reconstruct the function. A state the slice hash determines therefore cannot change while the frames stay the same, and cannot persist when they are replaced.

**Not available under the owner's terms.** Prefetchers are switched off by writing a model-specific register, which changes the host's configuration. So this design can only *associate* prefetch counters with the state: it can neither establish prefetching as the cause nor rule it out. No counter observes replacement state, so replacement is not tested beyond what persistence shows.

**Design, fixed before the run** (`scripts/diag_phase_counters.py` with `SNG_PHASE_SET=big_pf`, `run.sh <run> <host> phase_big_pf`):
- **Arms.** N, main's library (`SNG_MAIN`), and S, stock, as in the earlier 4 Mi diagnostics.
- **Shapes.** `judy_4m` and `del_4m`, each run **four times in one process**. `judy_4m` frees the array outside the phase between repetitions; `del_4m` rebuilds it outside the phase.
- **Counting.** The probe counts each repetition itself (`phase_probe.c`, `SNG_SELFCOUNT=1`). One counter group on the `cpu_core` PMU, user mode only, is reset and enabled just before the phase and disabled just after it. It holds `cycles`, `instructions`, `mem_load_retired.l1_miss`, `mem_load_retired.fb_hit`, `l1d.replacement` and `l1d.hwpf_miss`, with raw encodings from the host's `perf list`. A repetition that was multiplexed (time running below time enabled) stops the run, as does a zero in `cycles`, `instructions` or `mem_load_retired.l1_miss`. The preflight runs the four events under `perf stat` for the co-scheduling check (#1177). It also compares the probe's own instruction count for one `judy_4m` repetition with `perf stat`'s, and stops if they differ by more than 0.5%, or if a prefetch event reads 0 in one count and not in the other.
  - *Amended before any round ran.* The first launch stopped in this preflight, because the probe's `l1d.hwpf_miss` read 0 on `judy_4m`. `perf stat` reads 0 there too, and 5.2 M on `sm_big`, so the event is encoded correctly and counts nothing on this shape. The original gate stopped the run on a zero in any counter. It now allows a zero in the three prefetch events only when `perf stat` agrees. No rounds had run, so no data was seen before the amendment.
  - *Second stop, a probe defect.* The relaunch stopped in round 0 because the probe's `del_4m` printed no per-repetition counts. The code that reads and prints the counters had been placed in the wrong function, so `del_4m` started its counter group but never printed it. That is fixed, and the stopped run's files are set aside, not used. Before it stopped, the run had completed one `judy_4m` process per arm, and those two processes were seen. No threshold, rule or counter changed after that; only the defect was fixed. The counters' time-enabled and time-running totals accumulate over a process's repetitions, which the multiplexing check reads as totals. The CPU is read just before the phase and again just after it.
- **Frames.** Outside the phase, after each repetition, the probe reads its `[heap]` frames through `/proc/self/pagemap` and prints only counts: present pages, pages whose frame reads 0, and pages on the same frame at the same virtual page as in the previous repetition. Frame numbers stay in the process's memory and are never printed. The single per-process command runs under `sudo -n`, as in the physical-frame diagnostic. Nothing else is elevated and no host setting changes.
- 24 rounds per run, two runs on the reference host under the host bench lock and the comparison's pin.

**Reading rule.** `x` is L1D-miss loads per operation, per repetition:
1. **Spread.** On repetition 0 and, separately, on repetitions 1–3, N's range of `x` must exceed twice S's in both runs. If repetitions 1–3 do not carry the spread, rules 2–4 are not read. The state is then reported as confined to the first repetition, the one that first touches the heap. Each arm's mean `x` on repetition 0 and on repetitions 1–3 is reported.
2. **Persistence.** One-way intraclass correlation ICC(1) of `x` over N's 24 processes, repetitions 1–3. The state *persists* within a process if ICC ≥ 0.9 in both runs, and *varies* if ICC ≤ 0.5 in both runs. Anything between is *mixed*: it is reported, and rule 3 gives no reading.
3. **Frames, and so the slice hash.** For each N process, `kept` is the smaller of the shares of repetition 2's and repetition 3's present pages that sit on the previous repetition's frame. Its median over N's processes is the frame measure.
   - *Varies* while the median `kept` is at least 0.99 in both runs: the state changes on unchanged frames. It is not a function of the frames, and the slice hash is **ruled out** as what sets it.
   - *Persists* while the median `kept` is at most 0.5 in both runs: the state survives the frames being replaced. Again it is not a function of the frames, and the slice hash is **ruled out**.
   - *Persists* while the median `kept` is at least 0.99: state and frames are both fixed per process. The slice hash is **not ruled out and not identified**, and neither is anything else fixed per process. The per-CPU table below is the only further reading.
   - Otherwise: no reading on the slice hash.
4. **Prefetch counters, associated only.** For each of `mem_load_retired.fb_hit`, `l1d.replacement` and `l1d.hwpf_miss` per operation, take Spearman's ρ with `x` over N's process means on repetitions 1–3 (n = 24). It is *associated* if |ρ| ≥ 0.7 in both runs with the same sign (t = 4.60 on 22 degrees of freedom, p ≈ 1.4 × 10⁻⁴ in the t approximation). S's ρ is reported beside it as a control. A counter that is constant over the processes, such as all zero, has no ρ, and is reported as not associated. An association does not establish a cause: prefetch fills and demand misses are linked by construction.
- **Reported, not read:** N's `x` by the CPU each repetition ran on, and the number of repetitions that migrated during their phase. Instruction counts within each process must agree across repetitions to within 0.5%; this is checked and reported. No verdict and no engine change.

**Expected** (projected): none predicted. If the state varies on unchanged frames, it was set by something that changes between repetitions within a process, and these instruments do not name it. That outcome is then reported as unexplained, not credited to prefetching or replacement.

### Repeated-phase result (reference host)

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, harness `3b42b7bac`, N main `c386578f8` (sha256 `9b42a88b…`), S `76f121a8…`; artifacts `results/diagnostic_big_pf_ref_run{1,2}.json` (process totals) and `results/diagnostic_big_pf_ref_reps.json` (per-repetition counters, CPUs and frame counts, no frame numbers)) (workloads: phase_judy_4m, phase_del_4m)

**Hygiene.** Run 1 ran 20:20:24–20:22:01 UTC and run 2 20:22:01–20:23:37, each under the bench lock. Each run had 96 processes, none discarded, with max load1 0.82 and 0.97 against a void limit of 12. Two earlier launches stopped before producing a result (the amendments above). The preflight cross-check passed: one `judy_4m` repetition retired 2,706,234,373 instructions self-counted and 2,706,048,915 under `perf stat`. Within a process, the instructions per operation on repetition 0 and on repetitions 1–3 differ by 0.52% for N on `judy_4m` (645.22 against 648.60) and by at most 0.48% elsewhere. The 0.5% check is reported, not gated, and N's insert repetitions exceed it.

**Rule 1, spread.**
- **`judy_4m`: confined to the first repetition.** On repetition 0, N's L1D-miss loads per insert span 2.46–5.22 and 2.49–5.22, as in every earlier diagnostic. On repetitions 1–3 they span 2.49–4.02 in run 1, one repetition above 2.7, and 2.49–2.63 in run 2. Run 2 does not carry the spread (S 1.76–1.95), so rules 2–4 are not read on this shape. N's mean is 4.10 and 4.00 per insert on repetition 0, against 2.57 and 2.55 on repetitions 1–3. S's is 2.47 and 2.39, against 1.87 and 1.86.
- **`del_4m`: carried, but narrow.** N spans 3.25–3.49 per delete on repetitions 1–3, against S's 2.24–2.29. Even repetition 0 reaches only 4.57 here (3.28–4.57). The high state of the earlier runs, 5.07–5.83 per delete, did not occur in either run.

**Rule 2, persistence (`del_4m`): varies.** N's ICC(1) over repetitions 1–3 is 0.046 and 0.012.

**Rule 3, frames and so the slice hash: no reading.** On `del_4m`, each of repetitions 2 and 3 in every N process keeps 92.6% of its pages on the previous repetition's frames (S 99.7%), between the two thresholds. On `judy_4m`, N keeps 92.4% (S 99.7%). The slice hash is **not ruled out and not identified** on either shape.

**Rule 4, prefetch counters (`del_4m`).** `l1d.hwpf_miss` per delete is **associated** with L1D-miss loads, at ρ −0.915 and −0.922; S's ρ is 0.44 and 0.34. `mem_load_retired.fb_hit` (ρ 0.25 and 0.10) and `l1d.replacement` (−0.51 and −0.41) are not associated. N's L1D-miss range behind these figures is the narrow one above.

**Observed outside the pre-registration: the first insert pass.** Rules 2–4 do not look at repetition 0. There, `l1d.hwpf_miss` per insert and L1D-miss loads per insert move together almost exactly, and N's highest-miss processes read the event as zero. `perf list` names the event `L1D.HWPF_MISS` and carries no description of it, so it is reported by name.

| Run | Arm | `l1d.hwpf_miss` per insert, repetition 0 | processes reading 0 | ρ with L1D-miss loads per insert |
|---|---|---|---|---|
| 1 | N | 0.000–4.012 | 6 | −0.990 |
| 1 | S | 1.135–2.982 | 0 | −0.993 |
| 2 | N | 0.000–3.986 | 5 | −0.988 |
| 2 | S | 1.201–3.141 | 0 | −0.992 |

- Every N process that read 0 sits at 5.20–5.22 L1D-miss loads per insert. That is the high state of every earlier diagnostic, and near the 5.3156 the cache simulator gives with no prefetcher ([the simulated-cache result](#simulated-cache-result)). This is an association between two measurements, not an identity.
- On repetitions 1–3, no repetition reads 0. N's per-process mean of `l1d.hwpf_miss` is 3.23–4.02 per insert in run 1 and 3.94–4.02 in run 2. The one run-1 repetition at 4.02 L1D misses per insert has that run's lowest count, 1.72.
- The 18:20 launch's preflight saw the same thing. Its two `judy_4m` cross-check processes, one self-counted and one under `perf stat`, both read 0 on the event, at 21.8 M and 21.9 M L1D misses (5.2 per insert).

**Cycles per operation**, reported, BCa 95% over process means:

| Shape | Run | N/S, repetition 0 | N/S, repetitions 1–3 |
|---|---|---|---|
| `judy_4m` | 1 | 1.0150 [0.9994, 1.0295] | 1.0101 [1.0087, 1.0129] |
| `judy_4m` | 2 | 1.0153 [0.9995, 1.0304] | 1.0071 [1.0051, 1.0082] |
| `del_4m` | 1 | 1.0173 [1.0131, 1.0230] | 1.0191 [1.0178, 1.0201] |
| `del_4m` | 2 | 1.0172 [1.0134, 1.0223] | 1.0183 [1.0167, 1.0196] |

On repetition 0, N's L1D-miss loads and cycles per insert correlate at ρ 0.979 and 0.937.

**Where this leaves the 4 Mi gap.**
- **Slice hash:** not ruled out and not identified. The frame measure fell between the pre-registered thresholds on deletes, and the insert shape was not read.
- **Prefetching:** associated. On deletes this is the pre-registered association. On the first insert pass the observed association is stronger: in N's high-miss processes the `L1D.HWPF_MISS` count is zero. It is not established as the cause, because switching the prefetchers off to test it is a host configuration change outside the owner's terms. Why the count is zero in some processes' first pass and not in others is not measured.
- **Replacement state:** not tested; no counter observes it.
- **What remains without the state.** On repetitions 1–3, every N insert process is in the low-miss state, yet N still takes 1.007–1.010× S's cycles per insert. Deletes take 1.018–1.019×, with every interval above 1. That remainder is not explained by the per-process state, and its cause is unidentified.

## The hashjudy cells on main

**A re-measure against stock, outside METHODOLOGY.md's pre-registration** (#1666, #1669). The `sng_sm_hashjudy_*` rows of the primary table measure `6ec29a656` and were never re-measured: puts 0.105–0.154× stock, bogo-ops/s 0.175–0.283×, max-rss 49–77×. They are the largest gap to stock in this suite. This section re-measures them on main and asks how much of the gap is the small-array floor and how much is stress-ng's own leak.

**The two things in the gap.**
- **The floor.** A small tree holds one 4 KiB slab page for each slab class it has ever used: 20,864 B for a 20-key root leaf against 384 B used ([ARCHITECTURE.md](../../ARCHITECTURE.md), allocator row; #1669).
- **The leak.** In stress-ng's source at the harness commit `d5f8133a` (`stress-sparsematrix.c`), `hashjudy_destroy` calls `JLMU` on every array, adds the result to its estimate, and frees only the table of array pointers. It never calls `JLFA`. Every bogo op therefore leaks one JudyL array per row, in both arms. (By contrast `judy_destroy`, the `judy` method's, calls `JLFA`.) The `del` operation of `hashjudy` sets the value to 0 through `JLG` and removes nothing.
- **The cells' shapes** (derived from stress-ng's defaults and METHODOLOGY.md §5). `default` makes 10,000 draws over a 500 × 500 matrix: 500 arrays of about 19.6 distinct keys each (250,000 × (1 − e^(−0.04)) / 500). Its `--sparsematrix-ops 100·W` gives each worker 100 bogo ops, so a worker leaks about 50,000 arrays. `big` makes 1,000,000 draws over 100,000 rows: 100,000 arrays of about 10 keys. `--sparsematrix-ops 1·W` gives each worker **one** bogo op, so its single `destroy` follows the process's peak.
- **The published figure is consistent with the floor times the leak** (derived): 50,000 arrays × 20,864 B = 1.04 × 10⁹ B, against E's published `default` max-rss of 1,083,162 KiB (1.11 × 10⁹ B; `results/baseline_ref_run1.json`). This is arithmetic on two figures, not a measurement of the split.

**Design, fixed before the run** (`scripts/diag_delete.py` with `SNG_DELETE_SET=hj_main`, `hj_leak` and `hj_perf`; `run.sh <run> <host> hj_main|hj_leak|hj_perf`):
- **Arms.**
  - N: libexpanse built from a `git archive` of main at `aacc1add4` (`scripts/build_layout_lib.sh`, no RUSTFLAGS). No library source (`crates/expanse/src`, `crates/expanse-capi`) changes between it and this design's commit.
  - E: the published comparison's library, `6ec29a656` (`da5814a7…`), the reference host's `expcompat/lib`, hash-checked by the provenance.
  - S: stock (`76f121a8…`).
  - Nf and Sf: N's and S's libraries under `b-hjfree`, a build of the harness's stress-ng source with one change: a `JLFA` on each array in `hashjudy_destroy`, after the `JLMU` already there (`scripts/build_hjfree.sh`, six added lines, checked by the script). In `hj_leak` and `hj_perf`, N and S run `b-hjctl`, the same source unchanged, built in the same container run as `b-hjfree`. Each pair then differs only in that edit, whether or not the toolchain image still reproduces the published binary.
    - *Amended before any round ran.* The first launch stopped in `build_hjfree.sh`, before any timed process, because the host's `stressng-src/stress-ng` is a plain copy with no `.git`, so the script's `git` commit check could not run. The script now checks the tree by content instead: a digest of every file's sha256, which equals the same listing of GitHub's tarball of `d5f8133a` (1,335 files, no difference). The relaunch stopped in the same script, again before any timed process: its count of differing files ran `diff` under `pipefail`, and `diff`'s exit status for "files differ" ended the script. That count now tolerates the status, as the two line counts beside it already did. Nothing else changed.
- **Cells.** Both `sng_sm_hashjudy_*` cells of METHODOLOGY.md §5 at its W values, 1 and 4, one process per arm per cell per round.
- **Sets.**
  - `hj_main`: arms E, N and S; 12 rounds per run, cycling the six orders of the three arms.
  - `hj_leak`: arms N, S, Nf and Sf; 24 rounds per run, cycling the 24 orders of the four arms.
  - `hj_perf`: `hj_leak`'s arms and rounds, each process under `perf stat` with `cpu_core/cycles/u`, `cpu_core/instructions/u`, `cpu_core/cycles/k`, `cpu_core/instructions/k`, `page-faults`, `minor-faults` and `major-faults`. They are whole-process counts, workers included; the cells' work is fixed by `--sparsematrix-ops` and the seed. A preflight process and every round stop the run if an event is not counted, ran below 100% of its enabled time, or if user cycles, kernel cycles or page faults read zero. After the rounds, one `perf record` of `cpu_core/cycles/` (user and kernel) per cell and arm gives the share of cycles per object (`--sort dso`) and per symbol. That is one process per arm, so these shares carry no interval and are descriptive. The allocator share is read from them as the `libc.so.6` object's share and its `malloc`/`free`/`memset` symbols.
- **Runs.** Two independent runs on the reference host. Each run is `hj_main`, then `hj_leak`, then `hj_perf`, each invocation under the host bench lock and the comparison's pin `0,2,4,6,8,10,12,14`.
- **Metrics.** `hashjudy-puts-per-sec`, `hashjudy-gets-per-sec`, `bogo-ops-per-second-real-time`, wall clock and `max-rss` (stress-ng's own report), and in `hj_perf` the counters above.
- **Analysis.** `scripts/diag_delete_analyze.py` writes `results/diagnostic_hj_{main,leak,perf}_<host>_run{1,2}.json`.
  - Two-sample BCa 95% intervals (2,000 resamples) on the ratio of two arms' means: N/S, N/E and E/S in `hj_main`; N/S, Nf/Sf, N/Nf and S/Sf in `hj_leak` and `hj_perf`.
  - The **leak factor** L = (N/S)/(Nf/Sf), with a four-sample BCa 95% interval: each arm is resampled on its own, and the jackknife leaves out one process of one arm at a time. Its arithmetic is pinned by `diag_delete_analyze.py --self-test`.
- **Void rules.** These are `sm_main`'s, unchanged:
  - A process is discarded when its foreign load exceeds 0.5 core-equivalents.
  - A cell-arm needs 8 valid processes for an interval.
  - A run is void if load1 ever exceeded half the logical CPUs.
  - `run.sh`'s refusals (containers, sibling workloads, free disk, load1) and the driver's 16 GiB `MemAvailable` floor apply.
  - A discarded process or void run is disclosed, never reinterpreted.

**Reading rule.**
- **How far each cell is from stock on main.** N/S per cell-metric in `hj_main`, with METHODOLOGY.md §8's verdict on the three rates over both runs. Wall clock and max-rss are reported as ratios with their intervals, without a verdict.
- **Changed side:** every rate cell whose N/S verdict differs from the published E/S verdict.
- **N/E** is what changed since the published table. It combines every library change between the two files and any code placement, which this design cannot separate.
- **Floor versus leak,** per cell and per metric (the three rates, wall clock, max-rss, and every `hj_perf` counter), on L in both runs. A rate's gap is N/S below 1; a cost's gap (wall clock, max-rss, counters) is N/S above 1.
  - **LEAK WIDENS THE GAP:** L's interval lies wholly on the gap's side of 1 in both runs (below 1 on a rate, above 1 on a cost). Removing the leak narrows Expanse's gap to stock by L.
  - **NO LEAK EFFECT:** L's interval lies within [0.95, 1.05] in both runs.
  - **LEAK NARROWS THE GAP:** L's interval lies wholly on the other side of 1 in both runs.
  - **INCONCLUSIVE:** anything else.
  - The leak's share of the gap is ln L / ln(N/S), reported per run as a derived point figure, without an interval.
  - **Nf/Sf** is the gap that remains with the leak removed. It holds the floor's cost on memory the allocator reuses together with any other per-operation engine cost, and **this design does not separate those two**. `hj_perf` reports kernel against user cycles, faults and object shares for each arm, descriptively. It attributes no remainder by subtraction (AGENTS.md §8.20.4).

**Expected** (projected, from the shapes above; none quantified):
- `big` max-rss: NO LEAK EFFECT. A worker's only `destroy` follows its peak, so the leak cannot raise the peak.
- `default` max-rss: LEAK WIDENS THE GAP. With `JLFA`, each worker's peak holds about 500 arrays rather than about 50,000.
- `big` puts and gets: NO LEAK EFFECT. Nothing is freed before the single op's put and get loops end.
- `default` puts: LEAK WIDENS THE GAP, through fewer page faults when the freed memory is reused. Whether glibc returns that memory to the kernel rather than reusing it is not predicted.
- N/S on puts stays below 1 in every cell, since the floor is unchanged on main. The magnitudes of L, Nf/Sf and N/E are not predicted.

### Hashjudy result (reference host)

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, governor `powersave`, Linux 6.8, harness `4d976c337`; N main `aacc1add4` (sha256 `9b42a88b…`), E `da5814a7…`, S `76f121a8…`; stress-ng `490c0595…` for `hj_main` and for N and S in `hj_leak`/`hj_perf` (`b-hjctl` rebuilt byte-identical to the published binary), `298fbc16…` for Nf and Sf; artifacts `results/diagnostic_hj_main_ref_run{1,2}.json`, `results/diagnostic_hj_leak_ref_run{1,2}.json`, `results/diagnostic_hj_perf_ref_run{1,2}.json`) (workloads: sng_sm_hashjudy_default, sng_sm_hashjudy_big)

**Hygiene.**
- Run 1 ran 09:19:27–09:28:34 UTC and run 2 09:29:34–09:38:56, each of the six invocations under the host bench lock. No bench workflow was in flight.
- Worst foreign load over any valid process was 0.16 core-equivalents. Max load1 was 1.99–2.98 against a void limit of 12. No run is void.
- N's library hashes the same as the `c386578f8` library of the 4 Mi diagnostics (`9b42a88b…`).
- **Discards.** `hj_main` and `hj_perf` discarded none of their 144 and 384 processes per run. `hj_leak` discarded 22 and 23 of 384, every one of them Sf on `default` at W = 1. Those processes ran 0.099–0.100 s, below the load window's 0.1 s minimum (`scripts/bench_provenance.py`, `MIN_WINDOW_S`), so they carry no foreign-load reading, and the void rule discards a process without one. With at most 2 valid Sf processes, that cell has no interval: **`default` at W = 1 is not evaluable in `hj_leak`.** Under `perf stat` the same processes ran long enough to be read, so `hj_perf` covers that cell.
- The `perf record` symbol rows withhold raw kernel addresses, which reveal the kernel's randomised base. Kernel samples carry no symbol names on this host, and `libc.so.6` has no symbols either. So the allocator's share can be read only as the `libc.so.6` object's share, not by its `malloc`/`free`/`memset` symbols as pre-registered.

**How far each cell is from stock on main.** N/S, BCa 95% (`hj_main`):

| Cell | W | Metric | N/S run 1 | N/S run 2 | Verdict | Published E/S verdict |
|---|---|---|---|---|---|---|
| `big` | 1 | puts/s | 0.106 [0.106, 0.107] | 0.105 [0.105, 0.106] | SLOWER | SLOWER |
| `big` | 1 | gets/s | 0.426 [0.417, 0.436] | 0.418 [0.411, 0.425] | SLOWER | SLOWER |
| `big` | 1 | bogo-ops/s | 0.178 [0.175, 0.181] | 0.174 [0.173, 0.177] | SLOWER | SLOWER |
| `big` | 1 | wall | 5.645 [5.535, 5.722] | 5.750 [5.671, 5.806] | | |
| `big` | 1 | max-rss | 77.08 [76.90, 77.22] | 77.18 [77.01, 77.33] | | |
| `big` | 4 | puts/s | 0.127 [0.127, 0.128] | 0.127 [0.126, 0.127] | SLOWER | SLOWER |
| `big` | 4 | gets/s | 0.488 [0.486, 0.489] | 0.488 [0.486, 0.491] | SLOWER | SLOWER |
| `big` | 4 | bogo-ops/s | 0.240 [0.240, 0.241] | 0.240 [0.239, 0.241] | SLOWER | SLOWER |
| `big` | 4 | wall | 4.265 [4.254, 4.282] | 4.279 [4.260, 4.303] | | |
| `big` | 4 | max-rss | 77.12 [76.94, 77.19] | 77.21 [77.20, 77.22] | | |
| `default` | 1 | puts/s | 0.157 [0.156, 0.157] | 0.157 [0.156, 0.158] | SLOWER | SLOWER |
| `default` | 1 | gets/s | 1.332 [1.327, 1.338] | 1.336 [1.332, 1.345] | FASTER | FASTER |
| `default` | 1 | bogo-ops/s | 0.287 [0.286, 0.288] | 0.288 [0.287, 0.290] | SLOWER | SLOWER |
| `default` | 1 | wall | 3.509 [3.497, 3.520] | 3.506 [3.485, 3.520] | | |
| `default` | 1 | max-rss | 49.49 [49.37, 49.63] | 49.46 [49.32, 49.61] | | |
| `default` | 4 | puts/s | 0.148 [0.147, 0.149] | 0.147 [0.146, 0.147] | SLOWER | SLOWER |
| `default` | 4 | gets/s | 1.322 [1.315, 1.330] | 1.320 [1.314, 1.324] | FASTER | FASTER |
| `default` | 4 | bogo-ops/s | 0.271 [0.270, 0.273] | 0.270 [0.269, 0.271] | SLOWER | SLOWER |
| `default` | 4 | wall | 3.798 [3.779, 3.815] | 3.814 [3.803, 3.828] | | |
| `default` | 4 | max-rss | 49.40 [49.26, 49.55] | 49.45 [49.33, 49.50] | | |

- **Changed side: none.** All 12 rate cells keep the published E/S verdict.
- **N/E, what changed since the published table:** puts 1.008–1.011 and bogo-ops/s 1.006–1.010, every interval above 1. Gets 0.999–1.002, wall clock 0.991–0.994, max-rss 1.000. Main is about 1% faster on puts than `6ec29a656` and holds exactly the same memory.
- **The published arms reproduce.** E/S here is 0.104–0.155 on puts and 0.173–0.285 on bogo-ops/s, against the published 0.105–0.154 and 0.175–0.283.

**Floor versus leak.** L = (N/S)/(Nf/Sf), four-sample BCa 95% (`hj_leak`; `default` at W = 1 not evaluable, above):

| Cell | W | Metric | N/S run 1 · run 2 | Nf/Sf run 1 · run 2 | L run 1 | L run 2 | Reading | Leak's share of the log gap |
|---|---|---|---|---|---|---|---|---|
| `big` | 1 | puts/s | 0.106 · 0.106 | 0.106 · 0.107 | 1.002 [0.994, 1.013] | 0.999 [0.990, 1.006] | NO LEAK EFFECT | 0.00 · 0.00 |
| `big` | 1 | gets/s | 0.425 · 0.416 | 0.416 · 0.424 | 1.022 [1.002, 1.054] | 0.982 [0.964, 0.999] | INCONCLUSIVE | −0.03 · 0.02 |
| `big` | 1 | bogo-ops/s | 0.177 · 0.176 | 0.161 · 0.163 | 1.100 [1.084, 1.122] | 1.075 [1.062, 1.087] | LEAK NARROWS THE GAP | −0.06 · −0.04 |
| `big` | 1 | wall | 5.650 · 5.721 | 6.189 · 6.127 | 0.913 [0.895, 0.926] | 0.934 [0.924, 0.945] | LEAK NARROWS THE GAP | −0.05 · −0.04 |
| `big` | 1 | max-rss | 77.16 · 77.15 | 77.24 · 77.20 | 0.999 [0.997, 1.001] | 0.999 [0.997, 1.002] | NO LEAK EFFECT | 0.00 · 0.00 |
| `big` | 4 | puts/s | 0.127 · 0.127 | 0.127 · 0.127 | 0.997 [0.992, 1.001] | 1.002 [0.998, 1.007] | NO LEAK EFFECT | 0.00 · 0.00 |
| `big` | 4 | gets/s | 0.488 · 0.488 | 0.487 · 0.487 | 1.002 [0.998, 1.006] | 1.002 [0.998, 1.006] | NO LEAK EFFECT | 0.00 · 0.00 |
| `big` | 4 | bogo-ops/s | 0.240 · 0.240 | 0.216 · 0.216 | 1.111 [1.107, 1.116] | 1.115 [1.111, 1.119] | LEAK NARROWS THE GAP | −0.07 · −0.08 |
| `big` | 4 | wall | 4.264 · 4.267 | 4.714 · 4.728 | 0.905 [0.901, 0.909] | 0.903 [0.899, 0.906] | LEAK NARROWS THE GAP | −0.07 · −0.07 |
| `big` | 4 | max-rss | 77.14 · 77.15 | 77.17 · 77.14 | 1.000 [0.998, 1.001] | 1.000 [0.999, 1.002] | NO LEAK EFFECT | 0.00 · 0.00 |
| `default` | 4 | puts/s | 0.147 · 0.147 | 0.326 · 0.324 | 0.451 [0.448, 0.454] | 0.453 [0.450, 0.457] | LEAK WIDENS THE GAP | 0.42 · 0.41 |
| `default` | 4 | gets/s | 1.315 · 1.314 | 1.324 · 1.323 | 0.993 [0.987, 0.998] | 0.993 [0.989, 0.997] | LEAK WIDENS THE GAP | −0.03 · −0.03 |
| `default` | 4 | bogo-ops/s | 0.270 · 0.270 | 0.517 · 0.515 | 0.522 [0.519, 0.525] | 0.524 [0.521, 0.527] | LEAK WIDENS THE GAP | 0.50 · 0.49 |
| `default` | 4 | wall | 3.829 · 3.823 | 1.879 · 1.886 | 2.038 [2.024, 2.052] | 2.027 [2.012, 2.043] | LEAK WIDENS THE GAP | 0.53 · 0.53 |
| `default` | 4 | max-rss | 49.49 · 49.43 | 4.608 · 4.633 | 10.74 [10.59, 10.90] | 10.67 [10.55, 10.80] | LEAK WIDENS THE GAP | 0.61 · 0.61 |

- **`big`: the leak carries none of the gap.** Puts, gets at W = 4 and max-rss read NO LEAK EFFECT, as predicted. Each worker runs one bogo op, so all of `big`'s 0.106–0.127× puts and 77× max-rss is there without the leak.
- **`big`, bogo-ops/s and wall clock: removing the leak widens the gap.** The leak *narrows* it, by 7–12%. The `JLFA` that Nf and Sf add costs N more than it costs S. These two cells were not predicted.
- **`default` at W = 4: the leak carries about half of the gap.** It accounts for 0.41–0.42 of the log gap on puts, 0.49–0.50 on bogo-ops/s, 0.53 on wall clock and 0.61 on max-rss. With the leak removed, N is still 0.324–0.326× stock on puts, 0.515–0.517× on bogo-ops/s, 1.88–1.89× on wall clock and 4.61–4.63× on max-rss.
- **`default` gets:** L reads LEAK WIDENS THE GAP, but at 0.993 the effect is under 1%, and N stays 1.31–1.32× faster than stock on gets in both conditions.

**Counters** (`hj_perf`). Whole-process ratios, BCa 95%. Every N/S and Nf/Sf ratio differs by at most 0.6% between the runs, and run 1 is shown:

| Cell | W | Counter | N/S | Nf/Sf | L reading |
|---|---|---|---|---|---|
| `big` | 1 | page faults | 76.97 [76.96, 76.98] | 76.97 [76.96, 76.98] | NO LEAK EFFECT |
| `big` | 1 | kernel cycles | 37.32 [37.14, 37.53] | 37.42 [37.26, 37.60] | NO LEAK EFFECT |
| `big` | 1 | user cycles | 3.376 [3.336, 3.435] | 3.843 [3.795, 3.880] | LEAK NARROWS THE GAP |
| `big` | 1 | user instructions | 1.660 [1.660, 1.660] | 1.868 [1.867, 1.868] | LEAK NARROWS THE GAP |
| `big` | 4 | page faults | 80.19 [80.18, 80.20] | 80.18 [80.17, 80.19] | NO LEAK EFFECT |
| `big` | 4 | kernel cycles | 56.50 [56.24, 56.72] | 56.26 [55.96, 56.52] | NO LEAK EFFECT |
| `big` | 4 | user cycles | 2.728 [2.718, 2.740] | 3.234 [3.220, 3.247] | LEAK NARROWS THE GAP |
| `big` | 4 | user instructions | 1.665 [1.664, 1.665] | 1.873 [1.873, 1.873] | LEAK NARROWS THE GAP |
| `default` | 1 | page faults | 51.89 [51.88, 51.90] | 6.604 [6.592, 6.615] | LEAK WIDENS THE GAP |
| `default` | 1 | kernel cycles | 23.52 [23.37, 23.66] | 1.402 [1.390, 1.414] | LEAK WIDENS THE GAP |
| `default` | 1 | user cycles | 1.692 [1.690, 1.694] | 1.505 [1.503, 1.512] | LEAK WIDENS THE GAP |
| `default` | 1 | user instructions | 1.374 [1.374, 1.374] (bc) | 1.596 [1.596, 1.596] (bc) | LEAK NARROWS THE GAP |
| `default` | 4 | page faults | 54.51 [54.50, 54.52] | 12.84 [12.80, 12.87] | LEAK WIDENS THE GAP |
| `default` | 4 | kernel cycles | 41.55 [41.35, 41.75] | 2.791 [2.767, 2.814] | LEAK WIDENS THE GAP |
| `default` | 4 | user cycles | 1.765 [1.763, 1.767] | 1.904 [1.895, 1.912] | LEAK NARROWS THE GAP |
| `default` | 4 | user instructions | 1.376 [1.376, 1.376] (bc) | 1.603 [1.603, 1.603] (bc) | LEAK NARROWS THE GAP |

- Major faults read 0 in every process of every arm, so they have no ratio. Every fault is a minor fault.
- N's page faults stand to S's as N's max-rss does: 77–80× on `big`, 52–55× on `default`.
- **Shares of cycles by object** (`perf record`, one process per arm, descriptive). The kernel's share of N's cycles is 39–48% on `big` and 56–60% on `default`; S's is 3–14%. With the leak removed it falls to 3–10% for Nf on `default` and stays at 35–43% on `big`. `libc.so.6` takes 7–15% of N's cycles, 16–29% of Nf's and 5–21% of S's.

**Against the predictions:**
- `big` max-rss NO LEAK EFFECT: held.
- `default` max-rss LEAK WIDENS THE GAP: held at W = 4; W = 1 not evaluable.
- `big` puts and gets NO LEAK EFFECT: held, except `big` gets at W = 1, INCONCLUSIVE (L 1.022 and 0.982, on opposite sides of 1).
- `default` puts LEAK WIDENS THE GAP: held at W = 4; W = 1 not evaluable.
- N/S on puts below 1 in every cell: held.
- Not predicted: on `big`, bogo-ops/s and wall clock read LEAK NARROWS THE GAP.

**Floor versus leak, the answer.**
- **Measured:** on `default`, stress-ng's leak carries about half of the time gap and three-fifths of the memory gap. Removing it cuts N/S page faults from 52–55× to 6.6–12.8× and kernel cycles from 24–42× to 1.4–2.8×. On `big`, where each worker runs one bogo op, the leak carries none of the gap.
- **Not separable here:** the gap left without the leak, `default` puts at 0.32–0.33× stock and all of `big`'s gap. This design cannot split it between the small-array floor and other per-operation engine cost. The counters say what it is made of, not why:
  - On `big`, N takes 77–80× S's page faults and 37–56× its kernel cycles, independent of the leak. Kernel samples are 39–48% of N's cycles on that cell.
  - N retires 1.66× S's user instructions on `big` and 1.37–1.38× on `default`; with the leak removed, 1.87× and 1.60×.
  - The leak's removal raises the user-instruction ratio, since `JLFA` adds work on both arms and more on N.
  - Which of these the floor causes is not measured.

## Rejected increment: a `BranchB`'s level on its first cache line

**A rejected candidate, not merged** (#1679, #1680; [orieg/expanse#1740](https://github.com/orieg/expanse/pull/1740), closed). `BranchB` on main keeps the field order `bitmap`, `subarrays`, `pop_counts`, `version`, `level`. This section is the record of what was tried, what each gate measured and why it failed (AGENTS.md §6).

- **Tried.** `3ca8ccdd7` on that pull request's branch: the field order `bitmap`, `version`, `level`, `subarrays`, `pop_counts`, so a descent step through a digit below `0x60` reads one of the node's two cache lines where it reads both today. The line bound behind it is `node::tests::branch_b_lines_read_by_field_order` (`5685bd9d7`, on the same branch).
- **First gate** (`docs/BENCHMARKING.md`, "Pre-registration: a `BranchB`'s level on its first cache line", `b80a06ef9`): **FAIL** on bound L1 at one reference-host cell, `sng_sm_judy_big` W = 8 gets. The deterministic target and the stress-ng target on that host were met.
- **Second gate** (the second pre-registration there, `29a0594b2`, written after that FAIL with the bound restated and a label ceiling of INTERMEDIATE): **FAIL** on target T3. On the second host the 4 Mi insert rate does not separate from the merge base at W = 1, 4 and 8. The reference host met every target and bound read there.
- **Why it failed.** The simulated-cache saving of 1.069 line reads per insert is real in the model, and on the Intel Core i9-12900F the 4 Mi insert rate rises 2.0% to 3.2% with it. On the AMD Ryzen 9 9955HX the same libraries read 0.998 to 1.008 on inserts, so the gain is not shown on both hosts, which is what the target required. Why the insert phase does not respond there was not measured.
- **Not a reason to retry unchanged.** The gate is not restated again for this change (AGENTS.md §8.19). The delete rate (1.6% to 4.3% on both hosts) and the lookup-side `compare` cells did gain; a future candidate that targets those would need its own pre-registration.

The subsections below are in the order the instruments were read, and "head" in them is the candidate's library, never main.

### Where the 4 Mi inserts miss (main)

(measured: Callgrind 3.22.0 cache simulator, `--D1=49152,12,64 --LL=1310720,10,64 --I1=32768,8,64`, rustc 1.99.1, Ubuntu 24.04 container on an x86-64 host, `instructions.rs` at main `aacc1add4`; `callgrind_annotate --auto=yes --inclusive=no`; per-arm totals in `results/branchb_line0/cachesim_arms.json`, the per-line rows are not committed) (workload: core_instructions)

[The simulated-cache control](#diagnostic-the-4-mi-phases-under-a-simulated-cache) gave N 5.3156 simulated L1D read misses per insert through the C ABI and did not say which loads miss. The bench arm `map_ins_slot/gen_4m` reads 5.470 per insert, and three loads hold 80.6% of them:

| Load | Simulated L1D read misses | Per insert |
|---|---|---|
| a `BranchB`'s `level` (`branch_form_level`), the node's second line | 6,311,029 | 1.505 |
| the digit's bitmap word (`Bitmap256`), the node's first line | 6,311,286 | 1.505 |
| the tag of the child edge followed next (`Edge::tag_byte`) | 5,863,342 | 1.398 |

Every walk through a `BranchB` reads its bitmap and its `level`, and those sit on different lines. The model has no prefetcher, so these are lines touched, not the hardware's misses.

### Deterministic result, head against base

(measured: the same instrument and container, base `aacc1add4` against head `3ca8ccdd7`, each built in its own target directory; artifact `results/branchb_line0/cachesim_arms.json`, written by `scripts/cachesim_arms.py`) (workload: core_instructions)

- **Instructions: identical on all 305 arms.** No arm's `Ir` differs between base and head. This is the x86-64 `instructions.rs` replica. CI on the candidate at `d2505d58e` (run [43693273896](https://github.com/orieg/expanse/actions/runs/43693273896)) read the same: 0 of 305 arms changed on the x86-64 deterministic job, and all 34 arms of the smoke and of the AArch64 job read no change.
- **T1 holds.** `map_ins_slot/gen_4m` reads 4.401 simulated L1D misses per insert at the head against 5.470 at the base (18,459,780 against 22,942,584), under the 4.470 the target sets. `map_remove_revgen/gen_4m` reads 6.692 per delete against 7.656 (28,067,397 against 32,110,230).
- **The cache-simulator bound holds.** Of the 114 `map_get*`, `set_contains*`, `map_ins*`, `map_remove*` and `sync_*` arms, none has more simulated L1D misses (read plus write) than the base + 0.5%. Over all 305 arms the largest rise is +0.05% (`map_insert/small`, 19,961 to 19,970).
- **Other arms that fall**, reported and not a target: `short_bytesmap_get/zmap` 570,367 to 524,837 (−7.98%), `sync_map_count_after_write/random` −6.06%, `map_get/random` −3.85%, `set_contains/random` −3.75%.

The fall on inserts is 1.069 per insert against the 1.2 projected. Stock's simulated figure through the C ABI is 3.2622 per insert, so the head still touches more lines per insert than stock in this model.

### Increment runs (reference host)

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, harness `21a17c650`, binary `490c0595…`; artifacts `results/diagnostic_increment_branchb_line0_ref_run{1,2}.json`) (workloads: every cell of METHODOLOGY.md §5)

Arms: G, the head `21a17c650` (the commits above rebased onto main, engine source unchanged; libexpanse sha256 `b9437992…`); M, its merge base `f22da01db` (`9b42a88b…`, the same file as `aacc1add4`'s); S, stock (`76f121a8…`).

**Hygiene.** Run 1 ran 10:46:31–10:56:27 UTC on 2026-11-15 and run 2 10:57:55–11:07:50, each under the bench lock, on libraries built under the lock before run 1. 720 processes per run and none discarded; max load1 4.85 and 4.99 against a void limit of 12; the largest foreign load in any window is 0.09 core-equivalents in both runs.

**T2 met.** `sng_judy_4m` G/M, BCa 95%, run 1 | run 2:

| W | insert rate | delete rate |
|---|---|---|
| 1 | 1.025 [1.019, 1.030] \| 1.028 [1.020, 1.034] | 1.037 [1.029, 1.046] \| 1.039 [1.030, 1.049] |
| 2 | 1.032 [1.023, 1.039] \| 1.027 [1.015, 1.033] | 1.041 [1.034, 1.051] \| 1.042 [1.035, 1.049] |
| 4 | 1.028 [1.023, 1.035] \| 1.024 [1.018, 1.031] | 1.041 [1.036, 1.048] \| 1.038 [1.034, 1.042] |
| 8 | 1.021 [1.018, 1.023] \| 1.023 [1.020, 1.026] | 1.039 [1.037, 1.043] \| 1.039 [1.038, 1.041] |

**L2 holds.** No primary cell-metric has its G/M upper end below 0.98 in both runs. The lowest reading is `sng_judy_256k` W = 1 inserts, 0.976 [0.960, 0.993] and 0.992 [0.971, 1.013].

**L1 fails at one cell.** `sng_sm_judy_big` W = 8 gets, run 1 | run 2:

| pair | ratio | verdict over both runs |
|---|---|---|
| G/S | 0.998 [0.997, 0.999] \| 0.998 [0.997, 0.999] | SLOWER |
| M/S | 0.999 [0.998, 0.999] \| 1.000 [0.998, 1.008] | EQUIVALENT |
| G/M | 1.000 [0.999, 1.000] \| 0.998 [0.990, 1.000] | — |

M/S has its upper end below 1 in run 1 and not in run 2, so the base reads EQUIVALENT and the head SLOWER. G/M does not separate from 1 in either run. The bound is applied as registered: the verdict is FAIL, and the bound is not moved (AGENTS.md §8.19).

**Against stock at 4 Mi, under its own label: NOT MET.** `bogo-ops-per-second-real-time` G/S has its lower end above 1.0 at W = 8 only (1.025 [1.024, 1.026] in both runs); W = 1 reads 0.981 [0.975, 0.988] and 0.984 [0.976, 0.993], W = 2 0.992 [0.984, 0.999] and 0.991 [0.984, 0.998], W = 4 1.001 [0.996, 1.007] and 0.994 [0.989, 1.000]. M/S on the same runs is 0.952–0.970 at W = 1, 2 and 4 and 0.998–0.999 at W = 8. Insert rate G/S is 0.981–0.992 at W = 1, 2 and 4 (M/S 0.953–0.965) and 1.010–1.011 at W = 8; delete rate G/S is 0.969–0.985 (M/S 0.934–0.946) and 1.014 at W = 8.

**Not run.** The verdict was FAIL before them, so the `compare` pairings (C1, C2), the second host (T3) and the `concurrency` report were not run for this change.

### Second gate, fresh runs (reference host)

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, harness `29a0594b2`, binary `490c0595…`; artifacts `results/diagnostic_increment_branchb_line0_rereg_ref_run{1,2}.json`, the suite's run numbers 3 and 4) (workloads: every cell of METHODOLOGY.md §5)

The FAIL above stands. These runs are read against the second pre-registration in `docs/BENCHMARKING.md`, which was committed at `29a0594b2` before they started and restates the stock-side bound as L1b. The gate was changed after a FAIL, so the label cannot exceed **INTERMEDIATE** (AGENTS.md §8.19). On the reference host every target and every stress-ng bound holds; the `compare` pairings and the second host decide the rest.

Arms: the same three libraries as the first runs, checked by hash in each run's provenance (G `b9437992…`, M `9b42a88b…`, S `76f121a8…`).

**Hygiene.** Run 3 ran 16:59:43–17:09:50 UTC on 2026-11-15 and run 4 17:19:10–17:29:17, each under the bench lock. 720 processes per run and none discarded; max load1 4.72 and 5.42 against a void limit of 12; the largest foreign load in any window is 0.10 core-equivalents.

**T2 met.** `sng_judy_4m` G/M, BCa 95%, run 3 | run 4:

| W | insert rate | delete rate |
|---|---|---|
| 1 | 1.028 [1.021, 1.033] \| 1.031 [1.026, 1.037] | 1.042 [1.033, 1.051] \| 1.043 [1.035, 1.051] |
| 2 | 1.025 [1.018, 1.032] \| 1.024 [1.020, 1.030] | 1.040 [1.033, 1.046] \| 1.033 [1.027, 1.040] |
| 4 | 1.021 [1.015, 1.026] \| 1.024 [1.018, 1.031] | 1.035 [1.030, 1.042] \| 1.041 [1.036, 1.047] |
| 8 | 1.021 [1.020, 1.022] \| 1.020 [1.019, 1.021] | 1.037 [1.032, 1.039] \| 1.036 [1.035, 1.038] |

**L1b holds.** No primary cell-metric reads SLOWER on G/M: none has its G/M upper end below 1.0 in both runs. The cell that broke L1 shows the same category pattern again, `sng_sm_judy_big` W = 8 gets:

| pair | run 3 \| run 4 | verdict over both runs |
|---|---|---|
| G/S | 0.998 [0.997, 0.999] \| 0.998 [0.997, 0.999] | SLOWER |
| M/S | 0.999 [0.998, 1.002] \| 0.998 [0.997, 0.999] | EQUIVALENT |
| G/M | 0.999 [0.997, 1.000] \| 1.000 [0.999, 1.001] | EQUIVALENT |

L1 as first registered would break here a second time; L1b does not, because G/M does not read SLOWER. It is the only cell where M/S is FASTER or EQUIVALENT and G/S is SLOWER.

**L2 holds.** No primary cell-metric has its G/M upper end below 0.98 in both runs.

**Against stock at 4 Mi, under its own label: NOT MET on this host.** `bogo-ops-per-second-real-time` G/S | M/S per run:

| W | G/S run 3 | G/S run 4 | M/S run 3 | M/S run 4 |
|---|---|---|---|---|
| 1 | 0.988 [0.982, 0.995] | 0.992 [0.985, 1.000] | 0.956 [0.948, 0.965] | 0.959 [0.951, 0.969] |
| 2 | 0.998 [0.993, 1.003] | 0.987 [0.980, 0.995] | 0.968 [0.960, 0.975] | 0.968 [0.963, 0.974] |
| 4 | 1.002 [0.995, 1.009] | 1.002 [0.996, 1.008] | 0.977 [0.970, 0.982] | 0.973 [0.967, 0.979] |
| 8 | 1.024 [1.022, 1.025] | 1.025 [1.023, 1.026] | 0.998 [0.997, 0.999] | 1.000 [0.999, 1.001] |

The G/S lower end is above 1.0 at W = 8 only.

### Second gate, `compare` pairings (reference host)

(measured: reference host Intel Core i9-12900F, bench_baremetal `compare`; head `6959537d5` in runs [43742517572](https://github.com/orieg/expanse/actions/runs/43742517572) and [43751776373](https://github.com/orieg/expanse/actions/runs/43751776373), base `ceff5aee3` in runs [43746616527](https://github.com/orieg/expanse/actions/runs/43746616527) and [43757439004](https://github.com/orieg/expanse/actions/runs/43757439004); artifact `results/branchb_line0/compare_shift_rereg.json`) (workload: `core_compare`)

`scripts/compare_shift.py` over the 82 Expanse cells of `map_get`, `map_get_cold_dram`, `set_lookup` and `map_iter`, head run i paired with base run i. All four runs report load status `ok` with no load finding. The first head run (17:41–18:24 UTC) spans the host's hourly rsync at :17; the driver's load record keeps it valid (largest on-pin foreign load in any window 0.24 core-equivalents, three windows above 0.1), so it is kept as the pre-registration requires of a valid run.

**C1 holds.** No (cell, competitor) that is FASTER or EQUIVALENT at the base is SLOWER at the head. One side changes, in the head's favour: `map_get/clustered/1000000/hit` against the hash map, SLOWER at the base and EQUIVALENT at the head.

**C2 holds.** No cell has its shift lower end above 1.02 in both pairings. Three cells are slower in both pairings, all under the ceiling:

| cell | shift, pairing 1 \| pairing 2 |
|---|---|
| `map_get/rand22/1000000/hit` | 1.007 [1.004, 1.011] \| 1.018 [1.016, 1.022] |
| `set_lookup/sparse/1000000/hit` | 1.006 [1.002, 1.011] \| 1.009 [1.005, 1.012] |
| `map_iter/random/10000` | 1.003 [1.002, 1.003] \| 1.002 [1.001, 1.004] |

21 cells are faster in both pairings. The largest are the 1 M-key `ascii_upper` lookups: `set_lookup` miss 0.858 [0.856, 0.861] \| 0.829 [0.826, 0.831], `map_get` miss 0.862 [0.859, 0.864] \| 0.868 [0.865, 0.870], `set_lookup` hit 0.872 [0.869, 0.875] \| 0.859 [0.857, 0.862], `map_get` hit 0.926 [0.923, 0.928] \| 0.910 [0.907, 0.913].

### Second gate, fresh runs (second host)

(measured: second host AMD Ryzen 9 9955HX (Zen 5, 16 cores, 32 threads), CPUs `0-7` pinned, governor `performance` on every CPU for the timed rounds (`amd-pstate-epp`), Linux 6.8, harness `29a0594b2`, the same stress-ng binary and G, M and stock files as the reference host, copied and hash-checked (sha256 `490c0595…`, `b9437992…`, `9b42a88b…`, `76f121a8…`); artifacts `results/diagnostic_increment_branchb_line0_rereg_zen5_run{1,2}.json`, the suite's run numbers 3 and 4) (workloads: every cell of METHODOLOGY.md §5)

**T3 is not met, so the verdict under the second gate is FAIL.** T3 asks of this host what T2 asks of the reference host: `sng_judy_4m` insert rate and delete rate G/M with the lower end above 1.0 in both runs at every W. The delete rate meets it at every W. The insert rate meets it at W = 2 only; at W = 1, 4 and 8 its interval contains 1.0 in both runs. Every bound read on this host holds.

**Hygiene.** Run 3 ran 00:19:22–00:28:49 UTC on 2026-11-18 and run 4 00:30:42–00:40:10, each under the bench lock, with that host's CI runner stopped and the governor changed for the timed rounds on the owner's approval (METHODOLOGY.md §3); both were restored after run 4. 720 processes per run and none discarded; max load1 5.13 and 5.01 against a void limit of 16; the largest foreign load in any window is 0.15 and 0.23 core-equivalents, with 6 and 5 windows above 0.1. Both runs are valid under §7 and neither is repeated.

**T3.** `sng_judy_4m` G/M, BCa 95%, run 3 | run 4:

| W | insert rate | delete rate |
|---|---|---|
| 1 | 0.998 [0.992, 1.005] \| 0.999 [0.992, 1.006] | 1.016 [1.008, 1.023] \| 1.018 [1.013, 1.025] |
| 2 | 1.004 [1.001, 1.007] \| 1.008 [1.002, 1.014] | 1.021 [1.015, 1.028] \| 1.017 [1.009, 1.024] |
| 4 | 1.001 [0.997, 1.004] \| 1.000 [0.995, 1.004] | 1.026 [1.021, 1.029] \| 1.021 [1.014, 1.028] |
| 8 | 0.998 [0.989, 1.004] \| 0.999 [0.993, 1.005] | 1.018 [1.012, 1.023] \| 1.025 [1.021, 1.030] |

The find rate, which is not a target, reads 1.007 to 1.019 with its lower end above 1.0 in seven of the eight run-cells (W = 8 run 4: 1.009 [0.997, 1.017]), and the cell's `bogo-ops-per-second-real-time` G/M reads 1.009 to 1.014 with every lower end above 1.0.

**L1b holds.** No primary cell-metric has M/S FASTER or EQUIVALENT with G/S SLOWER, in either form of the bound. The cell that broke L1 on the reference host, `sng_sm_judy_big` W = 8 gets, reads G/S 1.053 [1.049, 1.058] \| 1.051 [1.048, 1.054] and M/S 1.058 [1.054, 1.062] \| 1.054 [1.050, 1.058] here, both FASTER.

**L2 holds.** No primary cell-metric has its G/M upper end below 0.98 in both runs, and none has it below 1.0 in both runs. The lowest is that same cell, G/M 0.996 [0.993, 0.998] \| 0.997 [0.994, 1.001].

**Against stock at 4 Mi, under its own label: INTERMEDIATE.** The G/S lower end is above 1.0 at every W in both runs on this host, and at W = 8 only on the reference host. The merge base is already ahead of stock here, so the label describes the standing of the library on this host more than the change. `bogo-ops-per-second-real-time` per run:

| W | G/S run 3 | G/S run 4 | M/S run 3 | M/S run 4 |
|---|---|---|---|---|
| 1 | 1.136 [1.130, 1.141] | 1.141 [1.137, 1.146] | 1.125 [1.120, 1.131] | 1.128 [1.124, 1.133] |
| 2 | 1.134 [1.130, 1.137] | 1.131 [1.127, 1.135] | 1.119 [1.116, 1.123] | 1.116 [1.111, 1.121] |
| 4 | 1.132 [1.129, 1.135] | 1.133 [1.129, 1.137] | 1.118 [1.114, 1.120] | 1.120 [1.115, 1.124] |
| 8 | 1.135 [1.131, 1.139] | 1.140 [1.136, 1.145] | 1.125 [1.122, 1.128] | 1.126 [1.121, 1.131] |

The insert rate itself is behind stock on this host for both libraries (G/S 0.979 to 0.991, M/S 0.979 to 0.991, every upper end below 1.0); the cell's lead comes from the find and delete rates.

**Verdict under the second gate: FAIL, and the candidate is not merged.** The cell that broke it is `sng_judy_4m` `judy-insert-operations-per-sec` on the second host at W = 1, 4 and 8 (T3). The reference host met every target and bound it was read against; the second host met every bound and the delete half of the target. The gate is not restated again for this change (AGENTS.md §8.19), and no bound is moved.

## Increment: a 512 B first slab page per class (verdict FAIL)

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, harness `50379ff42`, binary `490c0595…`; artifacts `results/diagnostic_increment_first_page_512_ref_run{1,2}.json`) (workloads: every cell of METHODOLOGY.md §5)

The change is pre-registered in METHODOLOGY.md §12 and **fails it**: instruction bounds break on x86-64, AArch64 and wasm64 (CI [run 43751893016](https://github.com/orieg/expanse/actions/runs/43751893016)), and the stress-ng bounds L1b and L2 break on the plain `judy` delete cells below. It is not landed and no bound is moved (AGENTS.md §8.19). These runs are kept because they measure how much of the hashjudy gap is the per-array page floor.

Arms: G, the change (`976348246`, libexpanse sha256 `3ca53187…`); M, main's engine (`9b42a88b…`); S, stock (`76f121a8…`). Run 1 ran 20:01:49–20:11:42 UTC on 2026-11-15 and run 2 21:01:28–21:11:22, each under the bench lock; 720 processes per run, none discarded; max load1 4.77 and 5.03 against a void limit of 12; largest foreign load in any window 0.10 core-equivalents.

**The hashjudy cells: the §12 targets are met.** G/M, BCa 95%, run 1 | run 2:

| cell | W | puts/s | max-rss | bogo-ops/s | wall |
|---|---|---|---|---|---|
| `big` | 1 | 2.697 [2.675, 2.722] \| 2.703 [2.679, 2.726] | 0.188 [0.188, 0.188] \| 0.188 [0.188, 0.188] | 2.068 [2.057, 2.080] \| 2.070 [2.058, 2.082] | 0.472 [0.468, 0.475] \| 0.470 [0.466, 0.473] |
| `big` | 4 | 2.580 [2.571, 2.590] \| 2.571 [2.558, 2.582] | 0.188 [0.188, 0.188] \| 0.188 [0.188, 0.188] | 1.880 [1.875, 1.886] \| 1.873 [1.865, 1.879] | 0.516 [0.515, 0.518] \| 0.518 [0.516, 0.520] |
| `default` | 1 | 3.279 [3.244, 3.302] \| 3.226 [3.189, 3.262] | 0.198 [0.198, 0.198] \| 0.198 [0.198, 0.198] | 2.640 [2.618, 2.654] \| 2.606 [2.583, 2.628] | 0.376 [0.373, 0.380] \| 0.380 [0.376, 0.384] |
| `default` | 4 | 3.340 [3.319, 3.362] \| 3.333 [3.300, 3.361] | 0.198 [0.198, 0.198] \| 0.198 [0.198, 0.198] | 2.698 [2.684, 2.713] \| 2.693 [2.672, 2.710] | 0.371 [0.369, 0.373] \| 0.370 [0.367, 0.373] |

Gets G/M: 1.100 and 1.138–1.143 on `big`, 1.006–1.015 on `default`.

**Against stock: NOT MET.** The floor is a large part of the gap and not all of it. G/S (M/S on the same runs in parentheses): puts 0.284–0.328 on `big` (0.105–0.127) and 0.490–0.505 on `default` (0.147–0.154); max-rss 14.5× on `big` (77.1–77.2×) and 9.8× on `default` (49.3–49.5×).

**What breaks on the stress-ng side.** G/M on the plain `judy` delete rate, run 1 | run 2:

| cell | W | delete rate G/M | bound broken |
|---|---|---|---|
| `sng_judy_1k` | 1 | 0.941 [0.939, 0.943] \| 0.939 [0.936, 0.943] | L2, and L1b (M/S FASTER, G/S SLOWER) |
| `sng_judy_1k` | 2 | 0.934 [0.928, 0.938] \| 0.940 [0.933, 0.946] | L2, L1b |
| `sng_judy_1k` | 4 | 0.929 [0.923, 0.935] \| 0.936 [0.930, 0.941] | L2, L1b |
| `sng_judy_1k` | 8 | 0.930 [0.928, 0.932] \| 0.933 [0.931, 0.934] | L2, L1b |
| `sng_judy_256k` | 4 | 0.971 [0.966, 0.976] \| 0.975 [0.969, 0.980] | L2 |
| `sng_judy_256k` | 8 | 0.978 [0.976, 0.980] \| 0.978 [0.976, 0.979] | L2 |
| `sng_judy_4m` | 8 | 0.974 [0.973, 0.976] \| 0.974 [0.973, 0.976] | L2 |

On the same cells the insert rate at 1 Ki rises (1.062–1.084) and the find rate rises at 1 Ki and 256 Ki (1.025–1.064). Why the delete rate falls is not attributed here.

**Not run.** The `compare` pairings, the second host and zmap's sparse-responder resident memory: the verdict was FAIL before them.

## Pre-registration: a small-array form in the `JudyL` shim ([#1742](https://github.com/orieg/expanse/issues/1742))

A frozen record (§8.8 commit 2), never reconciled in place with what the runs measure. The change under test, design F of #1742: in `crates/expanse-capi` only, a `JudyL` array of up to 31 keys is one exact-size block, `[pop: u32, cap: u32][keys: u64 × cap][values: u64 × cap]`, keys sorted, capacity on the ladder 1, 2, 4, 8, 12, 16, 24, 32, grown by `realloc`. The array word is null, a small block (untagged), or a boxed `ExpanseMap` with bit 0 set. The insert that would make 32 keys builds an `ExpanseMap` by 32 `ins_slot_plain` calls in ascending order and frees the block; a full map does not demote. All 15 `JudyL*` entry points gain the small case. `Judy1*`, `JudySL*`, `JudyHS*`, `expanse_*`, `include/` and everything under `crates/expanse/` are not touched.

**Scope fixed by the owner** (2026-11-15): no engine constructor and no public API change; the cost on arrays that grow past 31 keys is accepted under named bounds.

**Owner exemption invoked** (2026-11-15): named Callgrind arms may exceed +0.1% up to the bounds below, on condition that the real-program cell gains with a BCa 95% bound clear of 1 in two runs. The arms, bounds and cell are named here, before any data of the F build.

**Observed before this commit, and therefore not evidence for it.**

- Bytes one array holds on main, `crates/expanse-capi/tests/test_judyl_small_array_bytes.rs` (PR 1748): 4,808 B at 1 key, 21,192 at 10, 21,576 at 20, 21,704 at 31.
- `sng_sm_hashjudy_*` on main against stock (reference host, two runs): puts/s 0.105–0.154, `big` gets/s 0.419–0.486, `default` gets/s 1.327–1.328.
- (workload: `capi_vs_stock`) `judyl_small_array` on main, x86-64 CI, instructions for 1,000 array lives, `libexpanse.so` against stock ([run 43813301782](https://github.com/orieg/expanse/actions/runs/43813301782), head `340bb22df` of PR 1748, which changes no engine or shim code): k1 7,894,832 against 819,933 (9.63×), k10 35,252,631 against 7,719,223 (4.57×), k20 45,311,028 against 15,334,481 (2.95×), k31 55,254,148 against 23,688,772 (2.33×), k32 111,775,846 against 42,162,589 (2.65×), k64 158,351,943 against 86,041,272 (1.84×).
- A standalone prototype of the block form, not the shim (Callgrind, x86-64): one array life of build, one get per key and free retires 2,869 instructions at 10 keys, 5,954 at 20 and 10,170 at 31, against 34,479 and 38,536 through the engine at 10 and 20.
- (workload: `capi_vs_stock`) An empty-index search from inside a 256-key run costs `libexpanse.so` about 418,000 instructions on x86-64 (196,099,040 / 469, `judyl_first_empty/clustered`, the same run), tracked by [#1749](https://github.com/orieg/expanse/issues/1749) and outside this change; the 340,000 in `vs_stock.rs` was a local AArch64 count.
- The F build does not exist. No stress-ng cell and no Callgrind arm has been run on it.

**Derived before the runs.**

- The k32 and k64 bounds are one and a half times the derived cost above (7.7% and 5.4%), rounded up to a whole percent, and are fixed here.
- Bytes requested per array under F: 8 + 16 × cap, so 24 B at 1 key (cap 1), 200 B at 10 (cap 12), 392 B at 20 (cap 24), 520 B at 31 (cap 32), one block each. The 10-, 20- and 31-key figures match a standalone prototype of the form; the 1-key figure is derived from the ladder only and was not prototyped.
- An array that grows past 31 keys pays its small phase once, about 8,600 instructions (prototype figure, unmeasured in the shim). On `judyl_small_array` that is 7.7% of a k32 life (8,600 / 111,776) and 5.4% of a k64 life (8,600 / 158,352); on a 1,024-key build of the stress-ng `judy` key shape (533,637 instructions on main) it is +1.6%; on the 30,000-key `judyl_insert` arms it is under +0.1%.
- The full-map path tests bit 0 where main tests for null and reads the map one byte lower. Its instruction count is expected unchanged; this is not built and not measured.

**Definitions.** G, M, S, the cells, the metrics and the verdict rule are those of [`METHODOLOGY.md`](METHODOLOGY.md) §4–§8 and of `scripts/diag_increment.py`: two-sample BCa 95% intervals of the ratio of means over each run's 12 rounds, two independent runs per host. *Instruction change* is an arm's change against main in the named CI job.

**Target, all of which must hold (the real-program cell).** `sng_sm_hashjudy_big` and `sng_sm_hashjudy_default`, W ∈ {1, 4}:

- T1, reference host (Intel Core i9-12900F): `hashjudy-puts-per-sec` G/M lower end above 2.0 in both runs, and `max-rss` G/M upper end below 0.20 in both runs.
- T2, second host (AMD Ryzen 9 9955HX): the same. If that host's bench lock is not free, T2 is pending and the verdict says so.
- T3, deterministic: the bytes test reads exactly (1, 24 B, 1 block), (10, 200, 1), (20, 392, 1), (31, 520, 1).
- T4, deterministic: `judyl_small_array` k1, k10, k20 and k31, `_expanse` and `_expanse_dl`, each below main's count.

**Bounds, every one of which must hold.**

| instrument | arm or cell | bound |
|---|---|---|
| `git diff` | `crates/expanse/`, `include/` | empty |
| `nm -C` of the engine's out-of-line functions, base against head | symbol set | unchanged |
| x86-64 deterministic, AArch64 Callgrind, wasm32 and wasm64 fuel | every arm of `instructions.rs` and the other engine harnesses | 0 arms moved |
| `vs_stock`, capi smoke | every `judy1_*`, `judysl_*`, `judyhs_*` arm | ≤ +0.1% |
| `vs_stock`, capi smoke | read-only JudyL arms: `judyl_get`, `judyl_count`, `judyl_by_count`, `judyl_first`, `judyl_last`, `judyl_next`, `judyl_prev`, the four `judyl_*_empty`, `_expanse` and `_expanse_dl` | ≤ +0.1% |
| `vs_stock`, capi smoke | named under the exemption: `judyl_insert`, `judyl_churn`, `judyl_del`, `judyl_free`, `_expanse` and `_expanse_dl`, every distribution | ≤ +0.5% |
| `vs_stock` | named under the exemption: `judyl_small_array` k32, `_expanse` and `_expanse_dl` | ≤ +12% |
| `vs_stock` | named under the exemption: `judyl_small_array` k64, `_expanse` and `_expanse_dl` | ≤ +8% |
| stress-ng, both hosts | `sng_judy_1k` `judy-insert-operations-per-sec`, every W (L2, named as the likeliest falsifier) | G/M upper end not below 0.98 in both runs |
| stress-ng, both hosts | every other primary cell-metric (L2) | G/M upper end not below 0.98 in both runs |
| stress-ng, both hosts | every primary cell-metric (L1b) | not SLOWER against stock where the merge base is FASTER or EQUIVALENT and G/M is SLOWER |
| stress-ng, both hosts | `sng_sm_hashjudy_*` `hashjudy-gets-per-sec` | G/M upper end not below 0.98; `default` stays FASTER against stock |
| `memory-budget` | every row | unchanged |
| CI | workspace tests (`PROPTEST_CASES=500`); Tier-1 Miri including a test of the tagged handle; `differential-oracle` including the 31/32-key promotion boundary; `php-judy-*` | pass |
| MSRV | every strict-provenance method the handle uses | present in the 1.88 `library/` source; `Core / MSRV 1.88 Build` passes |

**The comparison with stock, reported under its own label and not gated.** `hashjudy-puts-per-sec` and `max-rss` G/S on both hosts: *BEAT* if the puts lower end is above 1.0 and the max-rss upper end below 1.0 in both runs at every W on both hosts; *INTERMEDIATE* if that holds on one host, one metric or some W only; *NOT MET* otherwise. Not predicted.

**Verdict.** PASS only if every target and every bound holds. Otherwise FAIL: the change is not merged and is recorded with the cell or arm that broke its bound, and no bound is moved (§8.19). A PASS with T2 pending is recorded as PASS on the reference host only. The PR carries an `allow-regression:` line only if a named arm exceeds +0.1%, citing this record and the measuring run, and naming each such arm.

### Small-array form result: FAIL on the Callgrind bounds

(measured: x86-64 CI runner and AArch64 Neoverse N2 CI runner, head `c7e382af6` of PR 1751, [run 43840223080](https://github.com/orieg/expanse/actions/runs/43840223080); main's counts from [run 43813301782](https://github.com/orieg/expanse/actions/runs/43813301782); exact instruction counts, so no interval applies) (workload: `capi_vs_stock`, and the capi smoke harness where named)

The verdict rule above gives FAIL. Nine arm readings exceed their bounds; no bound was moved and the change was not merged. The stress-ng runs were not started, so T1, T2 and every stress-ng bound are unmeasured, as is wasm fuel.

| bound | arm | `_expanse` | `_expanse_dl` |
|---|---|---|---|
| read-only ≤ +0.1% | `judyl_first/random` | +0.532% | +0.703% |
| read-only ≤ +0.1% | `judyl_last/random` | +0.515% | +0.684% |
| read-only ≤ +0.1% | `judyl_next/random` | +0.538% | +0.711% |
| read-only ≤ +0.1% | `judyl_prev/random` | +0.521% | +0.691% |
| named ≤ +0.5% | `judyl_insert/sequential` | +0.910% | +0.537% |
| named ≤ +0.5% | `judyl_del/clustered` | +0.755% | −0.740% |
| named ≤ +0.5% | `judyl_del/random` | +0.642% | −0.635% |
| named ≤ +0.5% | smoke `judyl_insert/sequential`, x86-64 | +1.058% | not an arm |
| named ≤ +0.5% | smoke `judyl_insert/sequential`, AArch64 | +0.573% | not an arm |

- The neighbour searches retire 3 (`_expanse`) and 4 (`_expanse_dl`) more instructions per call on the full-map path, 90,000 and 120,000 over 30,000 calls. On AArch64 the disassembly shows the untagging of the array word and one more saved register; the x86-64 cause is not attributed.
- The first record's derivation "its instruction count is expected unchanged" for the full-map path is refuted for the four neighbour searches, and holds for `judyl_get` (unchanged on every arm).
- Held: engine arms 0 of 305 moved; `judy1_*` and `judysl_*` 0 moved; `judyl_count`, `judyl_by_count` and the four `judyl_*_empty` within −0.022% to +0.035%; `judyl_churn`, `judyl_free` and `judyl_insert` random and clustered within −0.557% to +0.000%; `judyl_small_array` k32 +6.094% and +5.401%, k64 +4.598% and +4.084%; T3 exact; T4 −91.7% to −65.5% (`_expanse`) and −92.1% to −67.1% (`_expanse_dl`); Tier-1 Miri, ASan, `memory-budget` and the oracle pass.

## Second pre-registration: the small-array form with its measured full-map cost named ([#1742](https://github.com/orieg/expanse/issues/1742))

A frozen record, never reconciled in place with what the runs measure. Owner decision (2026-11-16): re-register the change of the record above after its FAIL, with the arms that broke their bounds named under the exemption. The change under test is the same design at PR 1751.

**What this record can and cannot conclude.** The bounds on the arms below are set after their counts were read, on an instrument that is exact and will read the same count on the same code. They are a cost the owner accepts, not a prediction, and they carry no evidential weight. For that reason the best label this record can give is **INTERMEDIATE** (§8.19); PASS is not available. What remains a prediction, made before any data, is the real-program cell (T1, T2), every stress-ng bound and wasm fuel: none has been run on this build.

**Observed before this commit, and therefore not evidence for it.** Everything in the result section above, and everything the first record lists as observed.

**Targets.** T1, T2, T3 and T4 of the first record, unchanged.

**Bounds.** Every row of the first record's table stands, except that these arms leave their rows and are named here under the owner exemption (2026-11-15), `_expanse` and `_expanse_dl`, in `vs_stock` and the capi smoke harness on x86-64 and AArch64:

| arm | first bound | bound here | reading it was rounded up from |
|---|---|---|---|
| `judyl_first`, `judyl_last`, `judyl_next`, `judyl_prev` | ≤ +0.1% | ≤ +1.0% | +0.711% |
| `judyl_insert/sequential` | ≤ +0.5% | ≤ +1.25% | +1.058% |
| `judyl_del`, every distribution | ≤ +0.5% | ≤ +1.0% | +0.755% |

- `judyl_get`, `judyl_count`, `judyl_by_count` and the four `judyl_*_empty` stay at ≤ +0.1%. `judyl_insert` random and clustered, `judyl_churn` and `judyl_free` stay at ≤ +0.5%. `judyl_small_array` k32 and k64 stay at ≤ +12% and ≤ +8%.
- The three bound values were accepted by the owner (2026-11-16), before any fresh measurement.
- The bounds apply to the head that is measured. A later commit to the PR is re-read against them, and none is raised.

**Fresh measurements required.**

- The Callgrind jobs (x86-64 deterministic, x86-64 smoke, AArch64) and wasm32 and wasm64 fuel on the PR head after it is brought up to date with main, against main's counts at that merge base.
- The stress-ng increment runs of the first record, two independent runs per host, none of which exists.

**Verdict.** INTERMEDIATE if every target and every bound holds, with T2 pending recorded as INTERMEDIATE on the reference host only. Otherwise FAIL: the change is not merged and is recorded with the cell or arm that broke its bound, and no bound is moved again. Whether an INTERMEDIATE change merges is the owner's decision, made on the recorded result. The PR then carries an `allow-regression:` line citing this record and the measuring run, and naming each arm over +0.1%.

### Second record's result (reference host): FAIL

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, harness and G `8e6d2edc7` (head of PR 1751, sha256 `62d95025…`), M main `87ca5c134` (`8ef89940…`), S `76f121a8…`, stress-ng `490c0595…`; artifacts `results/diagnostic_increment_small_array_ref_run{1,2}.json`; Callgrind and fuel from [run 43913819533](https://github.com/orieg/expanse/actions/runs/43913819533)) (workloads: every cell of METHODOLOGY.md §5; `capi_vs_stock`)

The verdict rule of the second record gives FAIL: the target T1 is met and two stress-ng bounds are broken. The change is not merged and no bound is moved. T2 was not run.

**Hygiene.** Run 1 ran 18:01:43–18:11:28 UTC and run 2 18:19:08–18:28:52 on 2026-11-16, each under the host bench lock, on libraries built once under the same lock before run 1. 720 processes per run, none discarded; max load1 4.87 and 5.66 against a void limit of 12; worst foreign load in any window 0.09 and 0.10 core-equivalents. No bench workflow was in flight and no login was made to the host between the start of run 1 and the end of run 2.

**Bounds broken**, G/M and the stock-side ratios, BCa 95%, run 1 | run 2:

| cell, W | metric | G/M | G/S | M/S |
|---|---|---|---|---|
| `sng_sm_hashjudy_default`, 1 | `hashjudy-gets-per-sec` | 0.462 [0.460, 0.463] \| 0.461 [0.460, 0.463] | 0.615 [0.612, 0.619] \| 0.614 [0.612, 0.617] | 1.333 [1.328, 1.339] \| 1.332 [1.328, 1.336] |
| `sng_sm_hashjudy_default`, 4 | `hashjudy-gets-per-sec` | 0.464 [0.462, 0.466] \| 0.464 [0.462, 0.466] | 0.613 [0.610, 0.616] \| 0.612 [0.609, 0.614] | 1.323 [1.316, 1.329] \| 1.318 [1.312, 1.323] |
| `sng_judy_4m`, 8 | `judy-delete-operations-per-sec` | 0.953 [0.951, 0.954] \| 0.950 [0.948, 0.951] | SLOWER | SLOWER |

- The `default` gets break their own bound (G/M upper end not below 0.98; stays FASTER against stock) and L1b at both W: the cell goes from FASTER to SLOWER against stock.
- The 4 Mi delete at W = 8 breaks L2. At W = 1, 2 and 4 the same metric reads 0.992 to 1.007.
- Why either loses is not measured, and no cause is stated.

**Target T1 met**, G/M, BCa 95% (the max-rss intervals are the estimator's bias-corrected construction), run 1 | run 2:

| cell, W | `hashjudy-puts-per-sec` (lower end above 2.0) | `max-rss` (upper end below 0.20) |
|---|---|---|
| `sng_sm_hashjudy_big`, 1 | 9.824 [9.771, 9.864] \| 9.798 [9.741, 9.846] | 0.013 [0.013, 0.013] \| 0.013 [0.013, 0.013] |
| `sng_sm_hashjudy_big`, 4 | 8.435 [8.401, 8.472] \| 8.461 [8.435, 8.493] | 0.013 [0.013, 0.013] \| 0.013 [0.013, 0.013] |
| `sng_sm_hashjudy_default`, 1 | 5.768 [5.728, 5.800] \| 5.745 [5.714, 5.778] | 0.032 [0.032, 0.033] \| 0.032 [0.032, 0.032] |
| `sng_sm_hashjudy_default`, 4 | 6.109 [6.079, 6.143] \| 6.149 [6.122, 6.180] | 0.033 [0.033, 0.033] \| 0.033 [0.032, 0.033] |

**Other bounds held.**

- `sng_judy_1k` inserts, the named likeliest falsifier: G/M upper ends 0.981 to 0.995 over the four W and both runs, none below 0.98 in both runs; the ratios read 0.963 to 0.989.
- No other primary cell-metric has its G/M upper end below 0.98 in both runs. `sng_sm_hashjudy_big` gets read G/M 1.660 [1.647, 1.673] | 1.668 [1.646, 1.684] at W = 1 and 1.809 [1.800, 1.817] | 1.810 [1.801, 1.818] at W = 4.
- Callgrind at `8e6d2edc7`, exact counts against main: the re-registered arms read at most +0.711% (neighbour searches), +1.058% (`judyl_insert/sequential`, x86-64 smoke) and +0.755% (`judyl_del`); `judyl_get` unchanged on 8 arms; `judyl_small_array` k32 +6.094% and +5.401%, k64 +4.598% and +4.084%; T3 and T4 as in the first result; engine arms 0 of 303, 0 of 50 and 0 of 12 moved; `judy1_*` and `judysl_*` 0 of 33 moved.
- The six `judyhs_long_*` arms read −0.143% to +0.089% against main. They are not exact on this instrument: three CI runs of the same shim code read three different counts. The six `judyhs_*` `fixed8` arms are identical.
- wasm32 and wasm64 fuel: the 60 arm readings equal those of main's fuel run at `aacc1add4`, whose engine and wasm crates differ from `87ca5c134` by the version string only.

**The comparison with stock, not gated: INTERMEDIATE.** `hashjudy-puts-per-sec` G/S reads 1.051 [1.043, 1.057] | 1.037 [1.029, 1.044] and 1.076 [1.072, 1.081] | 1.077 [1.074, 1.081] on `big`, and 0.906 [0.898, 0.913] | 0.901 [0.895, 0.908] and 0.905 [0.900, 0.910] | 0.905 [0.900, 0.909] on `default`. `max-rss` G/S reads 0.997 [0.992, 1.001] | 0.997 [0.993, 1.001] and 0.994 [0.992, 0.997] | 0.994 [0.992, 0.996] on `big`, and 1.606 [1.601, 1.611] | 1.604 [1.599, 1.609] and 1.608 [1.603, 1.611] | 1.610 [1.605, 1.614] on `default`. On main the same cells read puts 0.106 to 0.157 and max-rss 49.4 to 77.3.

### Attribution of the second record's two losses (reference host)

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, G `8e6d2edc7` (sha256 `62d95025…`), M main `87ca5c134` (`8ef89940…`), S `76f121a8…`, stress-ng `490c0595…`, glibc 2.35, kernel 6.8.0; artifacts `results/diagnostic_increment_small_array_ref_run{11,12,21,22,31,32}.json` and `results/diagnostic_small_array_gets_ref.txt`) (workloads: `sng_sm_hashjudy_default`; `sng_judy_4m`)

Diagnostics run after the FAIL, outside both registered records. The verdict stays FAIL under both, and no bound is moved. Runs 11 to 32 are scratch run numbers of the increment driver restricted to `sng_judy_4m` at W = 8 and W = 4 by a host-side wrapper that is not in the repository; runs 1 and 2 remain the second record's pair.

**The `default` gets: the small block's search is a branch the predictor loses.** (workload: `sng_sm_hashjudy_default`)

- Callgrind 3.27.1 with `--branch-sim=yes` on the cell's own program, collection toggled on `hashjudy_get`, one bogo op of 30,000 gets: G retires 2,257,669 instructions where M retires 2,379,301, and takes 73,680 simulated conditional mispredicts where M takes 19,829. Per function, the whole difference is in `JudyLGet`; `hashjudy_get`, `locate_slot_popcnt`, `leaf::search` and `locate_slot` read the same counts in both. So G executes fewer instructions per get and loses on mispredicts.
- A C replica of the cell's shape (500 arrays, 10,000 draws, 20,000,000 gets per repeat, one P-core, user-mode `cpu_core` counters, three repeats, largest spread 2.0%, no interval), cycles and branch misses per get, replayed hits | fresh draws: M 39.8 | 39.1 cycles and 0.28 | 0.29 misses; G 93.9 | 99.1 and 2.07 | 2.16.
- Intervention, same replica: G with the block's rank loop written with `core::hint::select_unpredictable` reads 29.0 | 32.8 cycles and 0.16 | 0.26 misses. The same loop written with arithmetic compiled back to a branch and reads 107.6 | 108.7 cycles and 2.29 | 2.28 misses.
- The branch-free form is a diagnostic build (commit `a3669d3a9`, branch `scratch/judyl-small-branchless`, not merged). It is not shipped, the stress-ng cell was not re-run with it, and the share of the cell's loss (G/M 0.462 [0.460, 0.463] in run 1) that it would recover is unmeasured.

**The 4 Mi delete at W = 8: glibc gives the heap back and regrows it, and the kernel time follows the page faults.** (workload: `sng_judy_4m`)

Runs 11 and 12 repeat the cell under the registered harness settings with `perf stat` on every process (72 processes per run, none discarded, 20:06:36–20:08:00 and 20:09:28–20:10:52 UTC on 2026-11-16, max load1 4.86 and 4.92, worst foreign load 0.05 core-equivalents). Counters are whole-process and divided by the process's deletes, so the insert and find phases are in every per-delete figure. G/M, BCa 95% (the page-fault intervals are the estimator's bias-corrected construction), run 11 | run 12:

| W | delete rate | page faults | kernel cycles per delete | user cycles per delete |
|---|---|---|---|---|
| 8 | 0.951 [0.950, 0.953] \| 0.952 [0.950, 0.955] | 1.413 [1.413, 1.413] \| 1.413 [1.413, 1.413] | 1.652 [1.642, 1.659] \| 1.648 [1.639, 1.657] | 1.012 [1.011, 1.013] \| 1.012 [1.010, 1.013] |
| 4 | 1.007 [1.000, 1.014] \| 1.015 [1.008, 1.022] | 0.688 [0.688, 0.688] \| 0.688 [0.688, 0.688] | 0.640 [0.637, 0.643] \| 0.637 [0.634, 0.641] | 1.005 [1.004, 1.007] \| 1.006 [1.004, 1.007] |

Kernel cycles per delete read M 10.75, G 17.76, S 6.69 at W = 8 and M 19.79, G 12.66, S 7.42 at W = 4 (run 11); no major fault in any process. The delete rate moves with the fault count at both W, in opposite directions.

Run 31 is an untimed census of the same processes under `strace -f` on `brk`, `mmap`, `munmap`, `madvise` and `mremap` (6 rounds, 36 process trees, 22:19:31–22:20:21 UTC, worst foreign load 0.09). Summed over a process tree's W workers, mean of the rounds. `strace -f` writes a call that another process interrupts as an unfinished and a resumed line, and 80% of the run's 1,466,028 trace lines are of that form; the table counts both. Its first published version counted whole-line calls only, which understated the shrinking calls by 1.07× to 15.15× and the page totals by 0.3% to 4.1%:

| | W = 8 M | W = 8 G | W = 8 S | W = 4 M | W = 4 G | W = 4 S |
|---|---|---|---|---|---|---|
| `brk` calls that shrink the heap | 35,288 | 95,208 | 240 | 54,848 | 27,580 | 68 |
| heap pages grown | 202,048 | 285,928 | 148,648 | 159,532 | 109,640 | 82,112 |
| heap pages given back | 67,400 | 207,112 | 19,584 | 131,656 | 60,484 | 13,684 |
| page faults (whole tree) | 203,057 | 286,943 | 149,646 | 160,286 | 110,318 | 82,757 |

- Pages grown, G over M, read 1.415 at W = 8 and 0.687 at W = 4, against the fault ratios 1.413 and 0.688. Pages given back read 3.07 and 0.459. A shrinking call gives back 1.9 to 2.4 pages on average in M and G, and 82 and 201 in stock. The workers make no `mmap`, `munmap`, `madvise` or `mremap` call in any arm: the faults are heap regrowth after a trim.
- The fault count depends on build and W, and it also moved with the command line in a census outside the driver; which input sets it is not established.

**With heap trimming fixed off, the faults are equal and a smaller delete loss remains.** (workload: `sng_judy_4m`) Runs 21 and 22 set `MALLOC_TRIM_THRESHOLD_=1073741824` and `MALLOC_MMAP_THRESHOLD_=131072` in every arm, stock included (72 processes per run, none discarded, 22:21:19–22:22:41 and 22:24:09–22:25:31 UTC, max load1 4.66 and 4.91, worst foreign load 0.02). This harness setting was never registered; the numbers below change no verdict. BCa 95%, run 21 | run 22:

| W | page faults M / G / S | kernel cycles per delete M / G / S | delete rate G/M | insert rate G/M | user cycles per delete G/M |
|---|---|---|---|---|---|
| 8 | 140,047 / 139,963 / 140,334 \| 140,045 / 139,964 / 140,340 | 6.09 / 6.08 / 6.10 \| 6.08 / 6.09 / 6.12 | 0.980 [0.978, 0.981] \| 0.979 [0.977, 0.980] | 0.999 [0.997, 1.001] \| 1.000 [0.998, 1.002] | 1.009 [1.008, 1.010] \| 1.009 [1.009, 1.010] |
| 4 | 70,190 / 70,146 / 70,336 \| 70,191 / 70,146 / 70,332 | 6.17 / 6.20 / 6.25 \| 6.15 / 6.18 / 6.23 | 0.978 [0.972, 0.984] \| 0.975 [0.970, 0.981] | 0.995 [0.989, 1.000] \| 0.992 [0.988, 0.996] | 1.010 [1.009, 1.011] \| 1.010 [1.009, 1.012] |

- The census under these settings (run 32, 6 rounds, 22:26:59–22:27:45 UTC) reads 0 shrinking `brk` calls in every arm, and 138,648, 138,712 and 139,144 pages grown for M, G and S at W = 8.
- The residual delete loss is 0.975× to 0.980× at both W, where the registered settings read 0.951× at W = 8 and 1.007× to 1.015× at W = 4. G spends about 4 more user cycles per delete-op than M (416.9 against 420.7 at W = 8, 414.0 against 418.3 at W = 4, run 21). The cause of that residual is unmeasured in these runs.

**Transparent huge pages are excluded.** The host's setting is `madvise` for both `enabled` and `defrag`. The census runs sampled every stress-ng process's `smaps_rollup` every 50 ms: `AnonHugePages` read 0 kB in all 11,211 samples, in every arm under both settings. One sample file of the 36 in each census run was unreadable.

**Main against stock moves with the same setting.** (workload: `sng_judy_4m`) This compares runs taken in different sessions, so it is cross-run and not a paired claim. The delete rate M/S reads 0.977 [0.975, 0.979] | 0.976 [0.973, 0.978] at W = 8 and 0.946 [0.939, 0.953] | 0.938 [0.932, 0.944] at W = 4 under the registered settings (runs 11 | 12), and 0.993 [0.992, 0.995] | 0.992 [0.991, 0.994] and 0.999 [0.992, 1.005] | 0.998 [0.991, 1.004] with trimming fixed off (runs 21 | 22). In the default census main's workers give back 67,400 and 131,656 heap pages where stock's give back 19,584 and 13,684. The trim and regrow cost is therefore in main's allocation pattern as well, and the small-array form changes which W draws more of it. Why main's frees trim the heap more often than stock's is not measured here ([#1680](https://github.com/orieg/expanse/issues/1680)).

### Diagnostic: the branch-free rank with 64-byte function alignment, against aligned main (reference host)

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, 2026-11-21; G sha256 `6017deee…71fb`, M `fd8e42f3…77e4`, S `76f121a8…d731`, stress-ng `490c0595…`; artifacts `results/diagnostic_increment_branchfree64_ref_run{3,4,11,12,21,22}.json` and `results/diagnostic_branchfree64_counters_ref.txt`) (workloads: `sng_judy_1k`; `sng_judy_256k`; `sng_judy_4m`; `sng_sm_hashjudy_big`; `sng_sm_judy_big`; `sng_sm_judy_default`)

A diagnostic outside both registered records. It moves no bound and changes no verdict, and nothing here is shipped.

- **Arms.** G is the second record's head `8e6d2edc7` with the small block's rank loop written with `core::hint::select_unpredictable` (the replica intervention above; commit `a3669d3a9` on the unmerged branch `scratch/judyl-small-branchless`, a 21-line change to `crates/expanse-capi/src/judyl_small.rs`). M is main `87ca5c134`. Both are built with `RUSTFLAGS="-C llvm-args=-align-all-functions=6"`, so the pair differs in source only. S is stock. `JudyLIns`, `JudyLGet` and `JudyLDel` start on a 64-byte boundary in both. G's unflagged rebuild matched its unflagged library byte for byte; M's aligned library was built on 2026-11-16 and its unflagged control was not repeated for these runs.
- **Runs.** The run numbers are scratch numbers of the increment driver. Runs 3 and 4 are the full cell list (720 processes each, 26 discarded per run, 05:34:21–05:44:05 and 05:44:05–05:55:03 UTC, max load1 5.27 and 5.01, worst foreign load 0.73 and 0.65 core-equivalents). Runs 11 to 22 restrict the driver to `sng_judy_4m` at W = 8 and W = 4 with `perf stat` on every process, through the host-side wrapper named above (72 processes each, none discarded; 16:03:57–16:05:34, 17:41:19–17:42:55, 17:44:36–17:46:10 and 17:47:51–17:49:26 UTC; max load1 5.33, 4.39, 4.66 and 4.32; worst foreign load 0.28, 0.06, 0.35 and 0.03). Run 12 started with a 15-minute load average of 9.02 left by another job and a 1-minute load of 0.10.
- **Second host.** Not run.

**Full cell list, G/M, BCa 95%, run 3 | run 4.** The increment reading is FAIL on one cell: `sng_judy_4m` W = 8 delete, upper bound below 0.98 in both runs.

| cell | W | metric | run 3 | run 4 |
|---|---|---|---|---|
| `sng_sm_hashjudy_big` | 1 | gets | 2.784 [2.745, 2.801] | 2.808 [2.790, 2.838] |
| `sng_sm_hashjudy_big` | 1 | puts | 11.348 [11.265, 11.404] | 11.316 [11.243, 11.429] |
| `sng_sm_hashjudy_big` | 4 | gets | 2.168 [2.158, 2.178] | 2.170 [2.157, 2.180] |
| `sng_sm_hashjudy_big` | 4 | puts | 9.383 [9.357, 9.412] | 9.402 [9.355, 9.439] |
| `sng_judy_4m` | 8 | delete | 0.967 [0.963, 0.970] | 0.968 [0.965, 0.971] |
| `sng_judy_4m` | 8 | insert | 0.984 [0.983, 0.985] | 0.982 [0.980, 0.984] |
| `sng_judy_4m` | 4 | delete | 1.028 [1.022, 1.034] | 1.033 [1.027, 1.040] |
| `sng_judy_4m` | 4 | insert | 1.020 [1.013, 1.029] | 1.028 [1.022, 1.037] |
| `sng_judy_1k` | 8 | find | 0.980 [0.978, 0.982] | 0.981 [0.979, 0.982] |
| `sng_judy_256k` | 8 | find | 0.982 [0.980, 0.984] | 0.982 [0.980, 0.983] |

- On `sng_sm_hashjudy_big` G is faster than stock on gets and puts in both runs, where M is slower. `sng_sm_hashjudy_default` has no interval: its processes are too short for 8 valid rounds.
- The `find` rate reads 0.971 to 0.989 on `sng_judy_1k` and `sng_judy_256k` at every W, with every upper bound at or below 0.995; the cause is unmeasured. The remaining cells are in the artifacts.

**The W = 8 delete loss follows the page faults, and goes with them.** (workload: `sng_judy_4m`) Runs 11 and 12 use the registered harness settings; runs 21 and 22 set `MALLOC_TRIM_THRESHOLD_=1073741824` and `MALLOC_MMAP_THRESHOLD_=131072` in every arm, stock included. Counters are whole-process. G/M at W = 8, BCa 95% (the page-fault intervals are degenerate, the count being the same in every process of an arm):

| | run 11 | run 12 | run 21 (trimming off) | run 22 (trimming off) |
|---|---|---|---|---|
| delete rate | 0.969 [0.967, 0.971] | 0.963 [0.961, 0.965] | 0.998 [0.996, 1.000] | 0.997 [0.995, 0.998] |
| insert rate | 0.983 [0.980, 0.987] | 0.978 [0.975, 0.980] | 1.008 [1.006, 1.011] | 1.005 [1.004, 1.007] |
| find rate | 1.000 [0.998, 1.002] | 0.998 [0.995, 1.000] | 1.001 [1.000, 1.003] | 1.000 [0.999, 1.001] |
| page faults | 1.413 | 1.485 | 1.000 | 1.000 |
| kernel cycles | 1.643 [1.631, 1.655] | 1.691 [1.682, 1.702] | 0.990 [0.981, 0.998] | 0.997 [0.990, 1.006] |
| user cycles | 1.002 [1.000, 1.003] | 1.003 [1.001, 1.004] | 0.999 [0.998, 1.000] | 0.999 [0.998, 1.000] |

- Page faults per process tree at W = 8 read G 286,930, M 203,048, S 149,642 in run 11 and G 327,141, M 220,233, S 155,907 in run 12. With trimming off they read 139,867, 139,934 and 140,343 (run 21).
- With trimming off the delete loss is 0.2% to 0.3%, where the second record's head left 2.0% to 2.1% under the same settings (0.980 | 0.979 above). Those are different runs and different G builds; whether the branch-free rank or the alignment removed the difference is not separated. The cause of the remaining 0.2% to 0.3% is unmeasured.
- The loss under the registered settings is therefore the trim and regrow cost of the section above, drawn more often by G than by M at W = 8. The registered settings are the suite's, and the reading under them stays FAIL.

**W = 4 does not reproduce between runs.** (workload: `sng_judy_4m`) M's page faults per process tree read 160,281 in run 11 and 97,440 in run 12, G's 110,316 and 108,230, so G/M reads 0.688 and 1.111. The delete rate G/M reads 1.029 [1.022, 1.036] and 1.001 [0.993, 1.007], and the insert rate 1.025 [1.018, 1.033] and 0.997 [0.990, 1.004]. The 2.8% to 3.3% delete gain of runs 3 and 4 at W = 4 is therefore M's trimming on those runs and is not a property of G. With trimming off the delete rate reads 1.009 [1.002, 1.015] | 1.004 [0.997, 1.012]. What moved M's fault count between two runs of the same command is not established.

**Against stock, cross-arm in the same runs.** (workload: `sng_judy_4m`) Under the registered settings G faults 1.917× and 2.098× stock's count at W = 8 and its delete rate G/S reads 0.942 [0.941, 0.943] | 0.928 [0.926, 0.930]. With trimming off G/S reads 0.988 [0.986, 0.990] | 0.987 [0.986, 0.988] at W = 8 and 0.997 [0.990, 1.003] | 0.997 [0.990, 1.004] at W = 4. Whether removing main's excess trimming ([#1680](https://github.com/orieg/expanse/issues/1680)) would clear the W = 8 cell for this form is unmeasured.

## Attribution: where main's heap trims come from ([#1680](https://github.com/orieg/expanse/issues/1680))

**An attribution, not a fix.** The census in [Attribution of the second record's two losses](#attribution-of-the-second-records-two-losses-reference-host) found that main's `judy` workers give the glibc heap back far more often than stock's: 35,288 shrinking `brk` calls and 67,400 pages at W = 8, against stock's 240 calls and 19,584 pages, about 2 pages per call against 82. With trimming fixed off, main's 4 Mi delete rate against stock moved from 0.977 [0.975, 0.979] and 0.976 [0.973, 0.978] to 0.993 [0.992, 0.995] and 0.992 [0.991, 0.994] at W = 8 (two runs each, BCa 95%; cross-run, not a paired claim). That census counted system calls; it did not say which allocator calls make them, or why main's make more. This section asks that, with a count and no timing.

**Design, fixed before any census process ran:**
- **Arms.** N: libexpanse from a `git archive` of main at `32f9d74b2`, built in the census container (`EXPANSE_LINK_SONAME=1 cargo build --release -p expanse-capi`, rustc 1.99.1, no RUSTFLAGS). S: stock, the jammy `libjudydebian1_1.0.5-5_amd64.deb` that `scripts/build.sh` hash-checks. Both run the same stress-ng `d5f8133a`, built in the container against the stock `Judy.h` as `build.sh` builds it, through `libJudy.so.1` on `LD_LIBRARY_PATH`.
- **Platforms.** Two `ubuntu:22.04` containers (glibc 2.35) on an Apple M1 laptop, neither the reference host:
  - **amd64**, under Docker Desktop's x86-64 emulation, with the stock `.deb` above. It is the primary platform: its stock library is the reference host's file.
  - **arm64**, native, with jammy's `libjudydebian1` 1.0.5-5 for arm64 from the distribution archive and N and stress-ng built from the same sources. It exists because `strace` sees no system call under the emulation (a check before any census process: `strace true` prints no call), so instrument 2 runs here only.
  - The quantities counted (allocator calls, their sizes, the program break before and after each) depend on the program's allocation sequence and on glibc's policy, not on timing, and each worker is single-threaded. The glibc patch level may differ from the reference host's.
- **Cell.** `sng_judy_4m` (METHODOLOGY.md §5: `--judy W --judy-size 4194304 --judy-ops 3·W`, `--seed 12345`) at W ∈ {1, 4, 8}.
- **Instrument 1, `scripts/trim_census.c`** (`LD_PRELOAD`). It wraps `malloc`, `calloc`, `realloc`, `free`, `memalign`, `aligned_alloc` and `posix_memalign`, calls glibc's own `__libc_*` entry points, and reads the program break before and after each call. A free or realloc after which the break is lower is a *trim*: it records the freed chunk's usable size, the pages given back, the bytes left in the top chunk (`mallinfo2().keepcost`) and the calling object. An allocation after which the break is higher is a *grow*, recorded with its request size. It also wraps `JudyLIns`, `JudyLGet`, `JudyLDel` and `JudyLFreeArray` to label each event's phase: insert, get, delete, or *teardown*, the `JudyLDel` call after which the array word is null, which in both libraries frees the whole array.
- **Instrument 2, `strace -ff`** (arm64 only) on `brk`, `mmap`, `munmap`, `madvise` and `mremap`. `-ff` writes one file per process, so no call is split into unfinished and resumed lines; the parser counts any such line it meets and fails if there is one. A `brk` call whose result is below the process's previous break is a shrinking call.
- **Repeats.** Every (arm, W) is run twice under each instrument. The census is deterministic if the two repeats agree exactly; if they do not, the disagreement is reported and no row is read as exact.
- **Instrument checks.** Instrument 1 was first run on a positive control, before any census process (`selftest2.c` in the census scratch area, not committed: ten 50,000 B blocks freed newest first, which must trim; it recorded 9 trims of 110 pages in all, each leaving 131,664 to 135,120 B in the top chunk). On arm64, per worker, instrument 1's trims and pages given back must equal instrument 2's shrinking `brk` calls and pages, apart from calls instrument 1 cannot see (the dynamic loader's and the C library's own); any difference is reported.

**Mechanism as documented.** `mallopt(3)` documents that `free` returns memory at the top of the heap to the system with `sbrk` once the contiguous free memory there exceeds `M_TRIM_THRESHOLD` (default 128 KiB), that `M_TOP_PAD` (default 128 KiB) is the unused space a trim leaves at the top, and that freeing an `mmap`ed block raises both thresholds dynamically. Neither library calls `mallopt`.

**Predictions:**
- **P1.** No worker in either arm calls `munmap`, `madvise` or `mremap`, so every page a worker gives back goes through a shrinking `brk` inside `free`. Only instrument 2 sees those calls, so P1 is read on arm64; it is the condition under which instrument 1's break readings are the whole give-back on amd64.
- **P2.** At every W, N gives back more pages per worker than S, and makes at least 10 times as many trims.
- **P3 (the trigger).** Each of N's trims leaves the top chunk at about `M_TOP_PAD`: at least 95% of N's trims leave between 131,072 and 135,232 B. Pages per trim average at most 3.
- **P4 (where).** At least half of N's given-back pages fall in teardown, the one `JudyLDel` per bogo op that drops the tree, and the commonest usable size among N's trimming frees is the slab page's (a 4,096 B request at 64 B alignment). The named alternative is that they fall in the delete phase, from the system-served blocks (a `BranchU`, large leaves) that the engine frees as keys go.
- **P5.** At least 99% of N's trims are made by frees called from `libexpanse.so.1.0.0`, and of S's from `libJudy.so.1`.
- **Not predicted:** S's split by phase and its free sizes; the pages grown per phase; whether the W-dependence the earlier census found reproduces here.

**Amendment: a third arm, PR 1779** (fixed after N and S had been run on arm64 and while amd64 was running, before any P process ran). [PR 1779](https://github.com/orieg/expanse/pull/1779) is a draft candidate for #1680 that gives the 64-bit `BranchU` (4,160 B at 64 B alignment) a size class, so a demoted `BranchU` waits on the tree's freelist instead of going back to glibc. Arm P is libexpanse from its head `d28028b0b`, whose `crates/` are identical to `f4b78d1bf`, the code that PR measured, built as N is. P runs the same cell, instruments and repeats. The census then says whether that candidate removes the mechanism found here; it is not a measurement of its cost, which PR 1779 records.
- **P6.** At every W, P's delete-phase trims are at most 10% of N's, P frees no block of the `BranchU`'s usable size in the delete phase, and P gives back fewer pages per worker than N. P against S is reported, not predicted.

**Reading rule.** Each prediction is HELD or NOT HELD on both repeats at every W on amd64, exactly as stated, except P1, which is read on arm64; arm64's readings of P2 to P5 are reported beside amd64's and decide nothing. A prediction not held is reported with its numbers, and the mechanism is then stated from the counts, not from the prediction. Fix candidates are proposed from the attributed mechanism, with their projected cost on the Callgrind arms labelled projected; none is built here.

### Trim census result

(measured: Apple M1 laptop, Docker Desktop, `ubuntu:22.04` containers with glibc 2.35-0ubuntu3.18, amd64 under emulation and arm64 native; N main `32f9d74b2`, P PR 1779 head `d28028b0b`, S stock 1.0.5-5 (amd64 `76f121a8…`, the reference host's file); stress-ng `d5f8133a`; artifacts `results/diagnostic_trim_census_m1_amd64.json` and `results/diagnostic_trim_census_m1_arm64.json`, which carry every library and binary hash; workload: `sng_judy_4m`) Counts are exact and summed over a process tree's workers; nothing is timed or sampled, so no row carries an interval.

**Hygiene.**
- Every (arm, W) cell's two repeats agree exactly, on both platforms, and amd64 and arm64 read the same count in every row of the table below. Each worker finished its 3 bogo ops (`judy-ops 3·W`).
- **Void and re-run.** In a first pass, N's W = 8 repeats stopped at stress-ng's 300 s `-t` bound before every worker finished: 17 of 24 bogo ops on amd64, and 16 and 18 under `strace` on arm64. They were discarded and W = 8 was re-run at `-t 900`, a value of the same length on the command line. The committed artifacts are a second, complete pass of every cell (W = 1 and 4 at `-t 300`, W = 8 at `-t 900`), taken with load snapshots between worker counts because the suite's artifacts carry them; the counts do not depend on load. Both passes read the same count in every cell.
- **Load.** The laptop was shared with other work: load1 4.6 to 13.0 at the snapshots, with 3.8 to 4.0 busy core-equivalents inside the Docker VM's 4 CPUs between them. This sets no void rule here, since nothing is timed.
- **Instrument check (arm64).** Per worker, instrument 1's trims and pages equal instrument 2's shrinking `brk` calls and pages exactly (largest difference 0 and 0). Grows differ by about 33 pages per process, because a forked worker's first `brk` has no earlier break in its `strace` file; grows are read from instrument 1.
- **Platform.** The laptop is not the reference host, and the stress-ng binary hashes differ from the reference host's `490c0595…`.

**Census, amd64** (arm64 reads the same numbers):

| arm | W | trims | pages given back | pages grown | pages per trim | trims in the delete phase | pages given back at teardown |
|---|---|---|---|---|---|---|---|
| N | 1 | 11,024 | 28,761 | 40,315 | 2.61 | 11,003 | 7,240 |
| N | 4 | 48,209 | 91,618 | 130,644 | 1.90 | 48,208 | 236 |
| N | 8 | 109,879 | 202,477 | 276,298 | 1.84 | 109,865 | 7,231 |
| S | 1 | 12 | 2,826 | 20,000 | 235.5 | 11 | 0 |
| S | 4 | 72 | 12,233 | 72,637 | 169.9 | 68 | 0 |
| S | 8 | 179 | 23,724 | 144,614 | 132.5 | 169 | 0 |
| P | 1 | 3 | 20,255 | 35,260 | 6,751.7 | 0 | 20,255 |
| P | 4 | 15 | 91,639 | 130,665 | 6,109.3 | 0 | 91,639 |
| P | 8 | 24 | 202,477 | 276,298 | 8,436.5 | 0 | 202,477 |

**Which frees trim N's heap** (delete phase, amd64; arm64 the same):

| W | delete-phase trims | by a freed `BranchU` (4,160 B request, 4,168 B usable) | by a freed block of 4,200 B usable | `BranchU` share of the phase's pages given back |
|---|---|---|---|---|
| 1 | 11,003 | 8,495 (77.2%) | 2,365 (21.5%) | 9,288 of 21,521 (43.2%) |
| 4 | 48,208 | 37,485 (77.8%) | 10,229 (21.2%) | 41,592 of 91,382 (45.5%) |
| 8 | 109,865 | 90,172 (82.1%) | 18,451 (16.8%) | 100,035 of 195,246 (51.2%) |

The 4,200 B usable size is a request of 4,185 to 4,200 B at 8 B alignment (derived from glibc's 16 B chunk rounding); which node it is was not identified. The remaining 1.0–1.3% of delete-phase trims follow frees of 384 to 512 B blocks and give back many pages each. PR 1779's description places the `BranchU` frees in `downgrade_u_to_b`; this census ranks by block size and took no backtraces.

**Against the predictions:**
- **P1 HELD** (arm64): no worker in any arm made an `mmap`, `munmap`, `madvise` or `mremap` call. Every page given back went through a shrinking `brk`.
- **P2 HELD**: N makes 614 to 919 times S's trims and gives back 7.49 to 10.18 times its pages.
- **P3 HELD**: every one of N's trims, in every cell, left the top chunk between 131,072 and 135,232 B, and pages per trim average 1.84 to 2.61.
- **P4 NOT HELD.** Teardown carries 0.3% to 25.2% of N's pages given back, not half, and the commonest trimming free is the `BranchU`, not the slab page. The named alternative holds: the trims fall in the delete phase, from the system-served blocks the engine frees as keys go. The slab pages (4,104 B usable) are freed at teardown and are its commonest trimming free.
- **P5 HELD**: every trim in N and P is made by a free called from the library loaded as `libJudy.so.1`, which the loader resolved to libexpanse for N and P and to stock for S (`lib.txt` per repeat). Both libraries are loaded under that name, so `dladdr` names it rather than `libexpanse.so.1.0.0`.
- **P6 NOT HELD.** P makes no trim in the delete phase and frees no `BranchU` there, as predicted. But it gives back as many pages as N at W = 4 and 8 (91,639 against 91,618; 202,477 against 202,477) and fewer only at W = 1 (20,255 against 28,761).
- **Not predicted, reported:** the W-dependence of N's teardown share (25.2%, 0.3%, 3.6%) reproduces exactly between repeats; its cause is not established. This census does not reproduce the reference host's magnitudes either: there, main `87ca5c134` at W = 8 made 35,288 shrinking calls and gave back 67,400 pages; here, main `32f9d74b2` makes 109,879 and gives back 202,477, while stock's figures are close (240 calls and 19,584 pages there, 179 and 23,724 here). The library commit, the stress-ng build and the platform all differ, and none was isolated.

**The mechanism, from the counts.**
1. **The trigger.** Main's engine returns a 4,160 B `BranchU`, and a block of 4,200 B usable size, to glibc as keys are deleted, because no size class serves them. stress-ng deletes in reverse insertion order, so the freed block borders the top chunk. Each such free grows the top past glibc's trim threshold and glibc trims it back to `M_TOP_PAD`, which gives back one or two pages. That is 11,000 `brk` calls per worker at W = 1.
2. **What stock does differently.** Stock also frees 20,352 blocks of 1 KiB or more during the delete phase at W = 1, of 2,178,819 frees in all, yet trims 11 times. It never frees a block of the `BranchU`'s size. Why its large frees do not trim, whether by position in the heap or by order, is not measured.
3. **What the trims are not.** PR 1779 keeps the demoted `BranchU` on a freelist, and the trims during deletes go to zero. The pages do not stay: at W = 4 and 8 the same pages are given back at teardown, in one trim per bogo op, and the next insert phase grows the heap by exactly as many pages as on main. So the trim *calls* come from the `BranchU` frees, and the pages given back and regrown come from the whole tree being returned to glibc contiguously at the top of the heap once per bogo op, whether piece by piece (main) or at once (PR 1779).
4. **Against stock.** Main's heap grows 1.80 to 2.02 times stock's pages over the same three bogo ops, and gives back 7.5 to 10.2 times as many. Stock gives back 2,826 to 23,724 of the 20,000 to 144,614 pages it grows; main gives back 70% to 73% of what it grows.

This is consistent with PR 1779's own reference-host diagnostic (unregistered; [the section below](#the-branchu-size-class-on-the-reference-host-a-recorded-negative)): kernel cycles fall to 0.81× and 0.69× of its base, page faults per process are equal, and the W = 8 delete rate reads 0.993 [0.991, 0.994] to 0.994 [0.991, 0.997] of base. How the remaining delete-rate gap to stock splits between the pages released inside the delete timer (the final `JudyLDel` that drops the tree is inside it) and other per-delete cost is not measured here; it needs wall clock on the reference host.

**Fix candidates, proposed and not built.** Each changes the engine or the drop-in's behaviour, so each is the maintainer's decision. Costs are projected, not measured.

| candidate | removes | leaves | projected Callgrind cost |
|---|---|---|---|
| PR 1779, the `BranchU` size class (already a draft; not repeated here) | the trim calls during deletes (11,003 to 0 at W = 1) | the pages given back and regrown at W = 4 and 8 | recorded in PR 1779: 0 of 504 arm64 replica arms above +0.1%; CI's x86-64 job has not run |
| R, a bounded, process-wide cache of a dropped tree's slab pages and system-served blocks, drawn on by the next tree before glibc | the regrowth on a drop-and-rebuild pattern like this stressor's, if the cache holds a tree's worth | resident memory after `JudyLFreeArray` or the last `JudyLDel` stays with libexpanse instead of glibc, up to the cache bound; a process-wide structure needs synchronisation | no change on arms whose measured region excludes page carving and drop (projected); the carve and drop paths, and arms that inline `alloc_raw`'s carve, unknown in sign: #1675 and #1743 record unrelated arms moving by up to +1.64% when that path is edited |
| T, the `Judy*` shim sets `M_TRIM_THRESHOLD` or `M_TOP_PAD` with `mallopt` at load | the trims and the regrowth, as the reference-host runs with trimming fixed off showed (M/S 0.992 to 0.993 at W = 8, cross-run) | it changes the allocator policy of the whole host process, which a drop-in library should not do | none on any engine arm (projected: a load-time call outside every measured region) |

Refs #1680.

### The `BranchU` size class on the reference host: a recorded negative

(measured: reference host Intel Core i9-12900F, one worker per P-core; branch `f4b78d1bf` of draft pull request [1779](https://github.com/orieg/expanse/pull/1779), its base `4af9e927f` and stock, both Expanse libraries built with `-C llvm-args=-align-all-functions=6`; artifacts `results/diagnostic_increment_heap_trim_class_ref_run{1,2}.json` and `results/diagnostic_increment_heap_trim_class_trimoff_ref_run{1,2}.json` for the rate rows, with per-round `rounds_raw`, and `results/diagnostic_heap_trim_class_counters_ref.txt` and `results/diagnostic_heap_trim_class_trimoff_counters_ref.txt` for the cycle, instruction and fault rows; workload: `sng_judy_4m`)

Two diagnostics, neither registered: no bound was fixed before this data (AGENTS.md §8.19), so they decide no verdict. The candidate is not landed. Its engine change stays in pull request 1779; this section and the artifacts are its record.

- **Design.** 12 rounds per arm, interleaved arm orders, one process per round, two runs of each diagnostic. Ratios are branch over base with the two-sample BCa 95% interval (2,000 resamples), run 1 | run 2.
- **Registered harness settings:** 8 and 4 workers, 72 processes per run, none discarded, peak load1 4.68 and 4.51.
- **Heap trimming fixed off:** `MALLOC_TRIM_THRESHOLD_=1073741824` and `MALLOC_MMAP_THRESHOLD_=131072` in every arm, stock included, at 8, 4, 2 and 1 workers; 144 processes per run, none discarded, peak load1 3.66 and 3.25. The setting is not the suite's.
- **Second host.** Not run.

**Registered settings, branch over base** (workload: `sng_judy_4m`):

| W | metric | run 1 | run 2 |
|---|---|---|---|
| 8 | delete rate | 0.994 [0.991, 0.997] | 0.993 [0.991, 0.994] |
| 8 | insert rate | 1.000 [0.997, 1.002] | 1.000 [0.998, 1.003] |
| 8 | kernel cycles | 0.806 [0.800, 0.812] | 0.809 [0.803, 0.815] |
| 8 | user cycles | 1.010 [1.008, 1.015] | 1.010 [1.009, 1.011] |
| 4 | delete rate | 1.029 [1.022, 1.037] | 1.032 [1.025, 1.040] |
| 4 | insert rate | 1.000 [0.994, 1.005] | 1.003 [0.997, 1.010] |
| 4 | kernel cycles | 0.687 [0.681, 0.693] | 0.688 [0.684, 0.693] |
| 4 | user cycles | 1.003 [1.001, 1.004] | 1.003 [1.002, 1.004] |

- **W = 8 delete: negative.** The upper bound is below 1 in both runs. Against stock the branch reads 0.967 [0.965, 0.968] | 0.966 [0.965, 0.967] on the same cell (workload: `sng_judy_4m`), so the cell the class was aimed at does not move toward stock.
- **W = 4 delete:** the lower bound is above 1 in both runs.
- Page faults per process are equal between branch and base (203,052 against 203,044 at W = 8, run 1). User instructions read 0.999 of base at W = 8.

**Heap trimming fixed off, delete rate** (workload: `sng_judy_4m`), run 1 | run 2:

| W | base / stock | branch / base | branch / stock |
|---|---|---|---|
| 8 | 0.990 [0.989, 0.992] \| 0.990 [0.989, 0.991] | 0.978 [0.975, 0.979] \| 0.978 [0.977, 0.979] | 0.968 [0.966, 0.970] \| 0.968 [0.967, 0.969] |
| 4 | 0.990 [0.984, 0.997] \| 0.993 [0.987, 1.000] | 0.986 [0.979, 0.993] \| 0.982 [0.974, 0.989] | 0.976 [0.968, 0.983] \| 0.974 [0.968, 0.981] |
| 2 | 0.987 [0.984, 0.991] \| 0.989 [0.985, 0.994] | 0.985 [0.981, 0.988] \| 0.983 [0.979, 0.987] | 0.973 [0.968, 0.976] \| 0.972 [0.970, 0.974] |
| 1 | 0.983 [0.981, 0.984] \| 0.990 [0.981, 1.017] | 0.985 [0.983, 0.986] \| 0.988 [0.985, 0.990] | 0.968 [0.966, 0.969] \| 0.978 [0.968, 1.006] |

- **With the kernel difference removed, the class costs delete rate at every worker count.** Branch over base has its upper bound below 1 in every cell of both runs. Page faults are equal in all three arms (140,054, 140,047 and 140,339 per 8-worker round, run 1), and kernel cycles branch over base read 0.996 [0.982, 1.008] | 1.000 [0.990, 1.009] at W = 8.
- User cycles branch over base read 1.011 [1.009, 1.016] | 1.010 [1.009, 1.011] at W = 8 (workload: `sng_judy_4m`), on 0.999 of the user instructions. Which code the added cycles fall in is unmeasured.
- The W = 4 gain under the registered settings is therefore the kernel saving net of this cost, and the W = 8 loss is this cost net of a smaller kernel saving.
- Insert rate branch over base reads 0.997 to 1.005 in every cell; the intervals are in the artifacts.
- The base's delete rate against stock with trimming off (0.983 to 0.993) and under the registered settings come from different runs; the step between them is a cross-run comparison and the cause of the remainder is unmeasured.

Holding a demoted `BranchU` on a class freelist is a recorded negative as the remedy for the W = 8 delete cell. Refs #1680.

### Step 0 for a page cache across tree drops: rejected before a pre-registration

Candidate R of the table above was taken to a math-first audit (AGENTS.md §8.8 commit 1) and stops there: `results/stressng_drop_cache_1680_step0_audit.yaml`, computed by `scripts/trim_remedy_bounds.py` from the trim census and the trimming-off runs above. No run was made for it and no engine code was written. (workload: `sng_judy_4m`)

- **A cache filled at the drop sees little on main.** The census puts 0.3% and 3.6% of main's given-back pages at the drop at W = 4 and 8 (236 of 91,618; 7,231 of 202,477); the rest go back during the delete phase as demoted `BranchU` blocks are freed. The cache sees all of them only if those blocks are held until the drop, which is the size class.
- **On top of the size class, full retention adds at most 0.2% to 0.3% at W = 8** and 0.4% to 0.8% at W = 4: the class's mean delete rate with trimming off over its rate under the registered settings. With that, the class reads 0.996 of main at W = 8.
- **Against stock no ceiling is above 1.** With every trim removed, the class's delete-rate interval against stock has its upper end at 0.969 to 0.983, and main's at 0.991 to 1.000.
- **Not rejected:** a retention mechanism with no cost of its own would have a ceiling of 1.8% over main at W = 8 and 5.3% to 5.6% at W = 4. None is known, and where the size class's cost falls is unmeasured.
- The ceilings over main compare sessions run on different days under different settings; they are derived bounds, not paired measurements.

Refs #1680.

## Candidate: a linker layout for the hot `JudyL` paths, with the removal walk's `BranchU` drain ([#1679](https://github.com/orieg/expanse/issues/1679), [#1684](https://github.com/orieg/expanse/issues/1684))

**Why.** On the reference host the `sng_judy_1k` rates follow the addresses of the functions they run. The layout-only builds above showed it for 64-byte alignment. The removal-walk change measured in draft pull request [1789](https://github.com/orieg/expanse/pull/1789) showed it again with every function already on a 64-byte boundary: the change edits no lookup code, moves the lookup helper by 1,792 bytes, and its registered runs read the 1 Ki find rate at 0.969 to 0.981 of main's. That record is a FAIL and stays one.

**The mechanism, as first built.** The second record below replaces the attributes with patterns in the script. No function's code changes in the shared library.
- Fifteen functions on the `JudyL` get, insert and delete paths carry a Linux-only `link_section` attribute naming an input section `.text.expanse_hot.<group>.<name>`. Without a linker script these sections fall into `.text` as before.
- With `EXPANSE_LINK_HOT_LAYOUT=1`, `crates/expanse-capi/build.rs` links the shared library with `crates/expanse-capi/hot_layout.ld`. The script places the sections in one output section ahead of `.text`, each main function at a stated offset within a 4 KiB page. A function placed that way keeps its offset whatever the size of the code before it.
- `crates/expanse-capi/tests/test_hot_layout_sync.rs` fails when the script and the attributes name different functions. It was shown to fail on a commented-out attribute and on a name removed from the script.
- Opt-in, because the script needs a linker that accepts `SECTIONS ... INSERT` (GNU ld and LLD do).

### Layout trials (reference host)

**Unregistered tuning trials.** They chose the layout and are not evidence for the registered claim below.

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, rustc 1.98.1 with LLD 22.1.8, builds with `-C llvm-args=-align-all-functions=6`; M main `59110748f` (sha256 `ccc782a4…`); H1 `ffbef78d…`, H2 `e3716093…`, H3 `36e7c9a4…`, each M's source plus the attributes and one script; H3D `22a7932f…`, H3's source plus the two removal-walk commits; S `76f121a8…`, stress-ng `490c0595…`; artifacts `results/diagnostic_increment_hot_layout_{1,2,3,3_delete}_ref_run{1,2}.json`) (workload: `sng_judy_1k`)

**Same code in every file.** `nm -S` lists 1,551 symbols with equal sizes in M, in the attribute-only build of each trial, and in H1, H2 and H3. The attributes and the script move functions and change none.

**Design, fixed before each trial's runs.** One pairing of the increment driver on `sng_judy_1k` at W = 1, 2, 4, 8, restricted to that cell by a host-side wrapper that is not in the repository. Two runs of 12 rounds, 144 processes per run. Reading rule over both runs: NO LOSS if no phase rate at any W has its upper end below 1 in both runs, LOSS otherwise.
- H1: three groups (get, insert, delete), each starting on a page boundary with its functions packed in a fixed order.
- H2: the seven main functions (`JudyLGet`, `get::locate_slot_popcnt`, `leaf::search`, `JudyLIns`, the insert walk, `JudyLDel`, the removal walk) at the within-page offsets they have in M.
- H3: H2, and the seven helpers (`leaf::locate`, `bits::find_byte_8`, `write_map_immed`, `upgrade_b_to_u`, `leaf::map_realloc_remove`, `downgrade_u_to_b`, `linear_remove_slot`) at theirs. This is the committed script.

**Hygiene.** Eight runs on 2026-11-25 under the host bench lock, between 18:05 and 18:33 UTC, none spanning the host's hourly sync. No process discarded; max load1 between 1.46 and 3.07 against a void limit of 12. No login was made during a run; each trial's launching session stayed connected and idle until its second run ended.

**Readings.** BCa 95%, run 1 | run 2.

| W | phase | H1/M | H2/M | H3/M | H3D/H3 |
|---|---|---|---|---|---|
| 1 | find | 0.991 [0.982, 0.997] \| 0.995 [0.987, 1.003] | 1.002 [0.994, 1.009] \| 1.002 [0.996, 1.010] | 0.999 [0.991, 1.006] \| 1.000 [0.996, 1.004] | 1.004 [0.999, 1.012] \| 1.001 [0.996, 1.007] |
| 1 | insert | 0.998 [0.995, 1.001] \| 0.998 [0.994, 1.003] | 1.003 [1.000, 1.008] \| 0.970 [0.882, 1.000] | 1.001 [0.998, 1.005] \| 1.004 [1.000, 1.007] | 1.003 [0.998, 1.006] \| 1.001 [0.997, 1.004] |
| 1 | delete | 0.976 [0.972, 0.980] \| 0.982 [0.978, 0.986] | 0.993 [0.990, 0.996] \| 0.993 [0.987, 0.996] | 1.000 [0.996, 1.003] \| 1.001 [0.997, 1.005] | 1.017 [1.010, 1.021] \| 1.012 [1.009, 1.015] |
| 2 | find | 0.994 [0.989, 0.997] \| 0.994 [0.986, 1.000] | 1.000 [0.995, 1.005] \| 1.004 [0.999, 1.010] | 1.002 [0.996, 1.008] \| 0.998 [0.992, 1.005] | 1.001 [0.995, 1.008] \| 1.000 [0.996, 1.004] |
| 2 | insert | 0.998 [0.992, 1.003] \| 1.001 [0.995, 1.006] | 0.998 [0.993, 1.003] \| 1.003 [0.997, 1.007] | 1.001 [0.992, 1.007] \| 1.003 [0.997, 1.008] | 0.998 [0.987, 1.004] \| 1.003 [0.999, 1.007] |
| 2 | delete | 0.978 [0.973, 0.983] \| 0.981 [0.973, 0.986] | 0.990 [0.985, 0.995] \| 0.992 [0.988, 0.996] | 1.000 [0.994, 1.005] \| 1.000 [0.996, 1.005] | 1.015 [1.011, 1.019] \| 1.018 [1.015, 1.022] |
| 4 | find | 0.996 [0.988, 1.003] \| 1.000 [0.993, 1.007] | 1.004 [0.997, 1.012] \| 1.001 [0.995, 1.008] | 1.000 [0.993, 1.008] \| 1.001 [0.994, 1.008] | 1.002 [0.996, 1.007] \| 1.000 [0.993, 1.008] |
| 4 | insert | 1.004 [0.997, 1.012] \| 1.005 [0.997, 1.012] | 1.003 [0.997, 1.009] \| 1.000 [0.994, 1.006] | 1.002 [0.995, 1.009] \| 1.000 [0.993, 1.007] | 1.003 [0.999, 1.008] \| 1.001 [0.993, 1.008] |
| 4 | delete | 0.982 [0.976, 0.988] \| 0.984 [0.978, 0.990] | 0.994 [0.987, 0.999] \| 0.993 [0.986, 0.999] | 0.998 [0.992, 1.005] \| 0.997 [0.990, 1.004] | 1.016 [1.011, 1.021] \| 1.015 [1.008, 1.023] |
| 8 | find | 0.993 [0.990, 0.996] \| 0.990 [0.987, 0.993] | 0.998 [0.995, 1.002] \| 0.999 [0.996, 1.001] | 1.000 [0.997, 1.003] \| 1.000 [0.996, 1.003] | 0.999 [0.997, 1.002] \| 1.001 [0.999, 1.005] |
| 8 | insert | 0.999 [0.997, 1.002] \| 0.997 [0.993, 0.999] | 1.002 [0.999, 1.004] \| 1.001 [0.999, 1.003] | 1.003 [1.001, 1.006] \| 1.002 [0.998, 1.004] | 1.001 [0.999, 1.004] \| 1.004 [1.001, 1.009] |
| 8 | delete | 0.982 [0.980, 0.984] \| 0.981 [0.977, 0.988] | 0.995 [0.993, 0.998] \| 0.995 [0.993, 0.997] | 1.001 [0.999, 1.004] \| 1.000 [0.996, 1.001] | 1.014 [1.012, 1.017] \| 1.017 [1.014, 1.020] |

- **H1: LOSS.** Delete reads 0.976 to 0.984 with the upper end below 1 at every W in both runs.
- **H2: LOSS, smaller.** Find and insert read 0.998 to 1.004 and 0.970 to 1.003. Delete reads 0.990 to 0.995, the upper end still below 1 at every W.
- **H3: NO LOSS.** Find 0.998 to 1.002, insert 1.000 to 1.004, delete 0.997 to 1.001.
- **The removal-walk change under H3.** With the lookup and insert functions held at their offsets, the change leaves find at 0.999 to 1.004 and insert at 0.998 to 1.004 and raises delete to 1.012 to 1.018.
- **What this establishes.** On this host the 1 Ki rates follow the hot functions' offsets within a 4 KiB page: packing them at new offsets loses up to 2.4%, and restoring M's offsets restores M's rates. Which front-end or predictor resource the offset selects is unmeasured.
- **What it does not establish.** The offsets are M's, kept because they measured well here; nothing shows they are the best available. The second host has not run any of these files. `Judy1`, `JudySL` and `JudyHS` functions are not placed.
- **Size.** H3's two code sections total 31,616 bytes more than M's `.text` (derived from the section headers: 0x30000 + 0x2596e3 against 0x281b63).

### All cells, layout and removal-walk change against main (reference host)

**An unregistered diagnostic, observed before the pre-registration below.**

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, harness `d2b788a19`'s `scripts/diag_increment.py`; G H3D (`22a7932f…`), M main `59110748f` (`ccc782a4…`), S `76f121a8…`; artifacts `results/diagnostic_increment_hot_layout_all_ref_run(1, 2).json`, analysed with `--l1-separated --short-window=round`)

Two runs of 12 rounds over every cell on 2026-11-25 under the host bench lock, 18:33:48–18:43:53 and 18:45:18–18:55:22 UTC. Each has 720 processes, none discarded; max load1 5.48 and 5.02 against a void limit of 12. No login was made between the launch and the end of the second run; the launching session stayed connected and idle.

(workload: `sng_judy_4m`) `judy-delete-operations-per-sec`, BCa 95%, run 1 | run 2:

| W | G/M | G/S | M/S |
|---|---|---|---|
| 1 | 1.086 [1.082, 1.090] \| 1.085 [1.082, 1.089] | 1.018 [1.016, 1.020] \| 1.017 [1.014, 1.019] | 0.938 [0.935, 0.941] \| 0.937 [0.934, 0.939] |
| 2 | 1.083 [1.078, 1.088] \| 1.085 [1.078, 1.091] | 1.023 [1.018, 1.027] \| 1.025 [1.020, 1.031] | 0.945 [0.942, 0.948] \| 0.945 [0.942, 0.950] |
| 4 | 1.081 [1.075, 1.087] \| 1.078 [1.072, 1.084] | 1.002 [0.995, 1.008] \| 1.001 [0.994, 1.008] | 0.927 [0.921, 0.932] \| 0.929 [0.923, 0.934] |
| 8 | 1.079 [1.076, 1.082] \| 1.086 [1.080, 1.101] | 1.039 [1.036, 1.041] \| 1.040 [1.039, 1.041] | 0.962 [0.961, 0.965] \| 0.958 [0.944, 0.963] |

- (workload: `sng_judy_1k`) The cell that broke the earlier record holds: the find rate G/M reads 0.992 to 1.001, and no upper end is below 0.98.
- Over all 52 primary cell-metrics, the lowest G/M upper end is 0.997. No cell-metric has its upper end below 1 in both runs.
- (workloads differ: `sng_judy_256k` vs `sng_judy_1k`) The delete rate G/M reads 1.059 to 1.081 at 256 Ki keys and 1.011 to 1.020 at 1 Ki keys.
- Upper end below 1 in one run and not the other: the 4 Mi insert rate at W = 1 ([0.987, 0.999] in run 1) and at W = 4 ([0.985, 0.997] in run 2); in run 2 the hashjudy default put rate at W = 4 ([0.990, 0.999]), the sparsematrix judy default put rate at W = 8 ([0.998, 0.999]) and the 1 Ki find rate at W = 8 (upper end 0.9997).


### Pre-registration: the layout with the removal walk's `BranchU` drain

A frozen record (§8.8 commit 2), never reconciled in place with what the runs measure. The change under test is this pull request's `crates/` diff and nothing else:

- **The layout.** The `link_section` attributes, `crates/expanse-capi/hot_layout.ld`, its opt-in in `crates/expanse-capi/build.rs`, and the sync test, as described above.
- **A, `downgrade_u_to_b`, and B, `branch_u_digits_after_null`.** The two removal-walk commits of draft pull request 1789, unchanged: the demotion of a `BranchU` reads its 256 slots once, and the recount at the demotion floor stores the exact count.

No node layout, `Edge` or `ValueSlot` encoding, threshold or node-form transition changes. The set walks are not touched.

**Builds.** G is the pull request's head built by `scripts/build_layout_lib.sh` with `-C llvm-args=-align-all-functions=6` and `EXPANSE_LINK_HOT_LAYOUT=1`. M is its merge base on main built with the same flag and without the variable, which main does not have. Both are hash-recorded. The result describes G's build: a library built without the variable is not measured by this record, and its instructions are bounded by the Callgrind rows below. Allocator settings are glibc's defaults in every arm.

**Owner exemption (2026-11-15): not invoked.** No Callgrind arm is named above +0.1%.

**Observed before this commit, and therefore not evidence for it.** Everything under "Layout trials" and "All cells" above, and the registered FAIL of pull request 1789. The targets and predictions below were written after those were read. The instrument is wall clock on fresh processes and the registered runs are new, so they remain predictions, informed and not blind.

**Derived before the runs.**

- The removal-walk commits lower `map_remove_revgen` `gen_4m` by 4.26% (pull request 1789's Callgrind artifact). If cycles per delete followed instructions, the delete rate would rise by 1 / (1 − 0.0426) = 1.044. The floor below is 1.03.
- The offsets in the script are the ones the functions have in the library built from `59110748f`. If M's merge base differs from `59110748f` in `crates/`, M's own offsets may differ from the script's, and G/M then also measures that difference.

**Definitions.** G, M, S, the cells, the metrics and the verdict rule are those of [`METHODOLOGY.md`](METHODOLOGY.md) §4–§8 and of `scripts/diag_increment.py`: two-sample BCa 95% intervals of the ratio of means over each run's 12 rounds, two independent runs per host, every cell of §5. *Instruction change* is an arm's change against main in the named CI job.

**Hygiene, beyond METHODOLOGY.md §7.**

- A run during which a login is made to the host, or a bench workflow starts, is void and is replaced whole; the replacement and its reason are disclosed.
- The cells whose processes are shorter than the load window's minimum read load by the opt-in round window of METHODOLOGY.md §11.
- If the pull request's `crates/` diff changes after a run, both runs on that host are taken again.

**Target, all of which must hold.**

- T1, reference host (Intel Core i9-12900F): `sng_judy_4m` `judy-delete-operations-per-sec` G/M lower end above 1.03 in both runs, at each of W = 1, 2, 4 and 8.
- T2, second host (AMD Ryzen 9 9955HX): the same. That host runs only with the owner's approval (METHODOLOGY.md §3); without it, or if its bench lock is not free, T2 is pending and the verdict says so.
- T3, deterministic: `map_remove_revgen` `gen_4m`, `gen_256k` and `gen_1k` each read below main's count in the pull request's `instruction-counts` job.

**Bounds, every one of which must hold.**

| instrument | arm or cell | bound |
|---|---|---|
| `git diff` against the merge base | `crates/`, `include/` | the nine files of the layout commit and `crates/expanse/src/mutate.rs` only |
| `nm -S`, M against the same source as G built without the variable and without A and B | every symbol | equal sizes |
| x86-64 deterministic, x86-64 smoke and AArch64 Callgrind; wasm32 and wasm64 fuel | every arm | ≤ +0.1% against main |
| stress-ng, both hosts | `sng_judy_1k` `judy-find-operations-per-sec`, every W (L2, named as the likeliest falsifier: it broke the earlier record) | G/M upper end not below 0.98 in both runs |
| stress-ng, both hosts | every other primary cell-metric (L2) | G/M upper end not below 0.98 in both runs |
| stress-ng, both hosts | every primary cell-metric (L1b) | not SLOWER against stock where the merge base is FASTER or EQUIVALENT and G/M is SLOWER |
| `memory-budget` | every row | unchanged |
| CI | workspace tests (`PROPTEST_CASES=500`), Tier-1 Miri, ASan, loom, `differential-oracle`, `php-judy-*` | pass |

**The comparison with stock, reported under its own label and not gated.** `sng_judy_4m` `judy-delete-operations-per-sec` G/S: *BEAT* if the lower end is above 1.0 in both runs at every W on both hosts; *INTERMEDIATE* if that holds on one host or at some W only; *NOT MET* otherwise. Predicted on the reference host: the lower end is above 1.0 in both runs at W = 1, 2 and 8, and the interval contains 1 at W = 4. Every W on the second host is not predicted.

**Not predicted.** Every magnitude on the second host, where the offsets have never been measured; G/M on both sparsematrix families; every `max-rss` ratio.

**Verdict.** PASS only if every target and every bound holds. Otherwise FAIL: the change is not merged and is recorded with the cell or arm that broke its bound, and no bound is moved (§8.19). A PASS with T2 pending is recorded as PASS on the reference host only. The pull request carries no `allow-regression:` line.

Refs #1679, #1680, #1684.

### Outcome on the reference host: the layout with the removal walk's `BranchU` drain

**Verdict: FAIL, on the Callgrind bound.** The pre-registration above is unchanged and no bound is moved (AGENTS.md §8.19). T1 and the stress-ng bounds L2 and L1b hold on the reference host; the pull request's CI then read arms above +0.1% against main, recorded under "The Callgrind bound, broken" below. T2 (second host) was not run.

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, commit `9792d4580`; G `9792d4580` built with `EXPANSE_LINK_HOT_LAYOUT=1` (sha256 `22a7932f…`, the same bytes as H3D above), M its merge base `547e0f6cc` (`ccc782a4…`, the same bytes as the `59110748f` file), both with `-C llvm-args=-align-all-functions=6`, S `76f121a8…`, stress-ng `490c0595…`; artifacts `results/diagnostic_increment_hot_layout_reg_ref_run{1,2}.json`, analysed by `scripts/diag_increment_analyze.py --l1-separated --short-window=round`)

**The runs.** Two runs of 12 rounds over every cell on 2026-11-25 under the host bench lock, 19:38:37–19:48:41 and 19:50:21–20:00:26 UTC. Each has 720 processes, none discarded, and is valid (max load1 4.87 and 5.14 against a void limit of 12). No process needed the round window. The host's login journal shows no login between the launch (19:37:04 UTC) and the end of the second run; the launching session stayed connected and idle. No run was discarded or repeated.

**The two structural bounds hold.** The pull request's `crates/` diff is the nine files of the layout commit, `mutate.rs` among them; `include/` is unchanged. `nm -S` lists 1,551 symbols with equal sizes in M and in the layout commit `0ffda8452` built without the variable (`28ff3afe…`); G differs from M in the sizes of seven symbols, all of them instantiations of the removal walks and of `downgrade_u_to_b`.

**T1, met.** (workload: `sng_judy_4m`) `judy-delete-operations-per-sec`, BCa 95%, run 1 | run 2:

| W | G/M | G/S | M/S |
|---|---|---|---|
| 1 | 1.083 [1.077, 1.090] \| 1.079 [1.070, 1.086] | 1.001 [0.997, 1.006] \| 0.996 [0.989, 1.001] | 0.924 [0.920, 0.928] \| 0.923 [0.919, 0.927] |
| 2 | 1.076 [1.064, 1.088] \| 1.082 [1.073, 1.089] | 1.001 [0.995, 1.012] \| 1.005 [0.999, 1.010] | 0.930 [0.924, 0.941] \| 0.929 [0.923, 0.936] |
| 4 | 1.078 [1.072, 1.085] \| 1.080 [1.075, 1.086] | 1.004 [0.997, 1.011] \| 0.996 [0.991, 1.001] | 0.931 [0.925, 0.936] \| 0.922 [0.918, 0.926] |
| 8 | 1.080 [1.079, 1.082] \| 1.081 [1.080, 1.083] | 1.043 [1.041, 1.045] \| 1.041 [1.040, 1.043] | 0.965 [0.963, 0.967] \| 0.963 [0.961, 0.965] |

The lowest G/M lower end is 1.064, above the 1.03 floor at every W in both runs.

**L2 and L1b, held.** (workload: `sng_judy_1k`) The named falsifier, `judy-find-operations-per-sec`, G/M:

| W | run 1 | run 2 |
|---|---|---|
| 1 | 0.997 [0.993, 1.003] | 0.991 [0.981, 0.997] |
| 2 | 0.994 [0.987, 1.002] | 0.998 [0.990, 1.006] |
| 4 | 0.999 [0.995, 1.005] | 1.002 [0.997, 1.010] |
| 8 | 0.999 [0.997, 1.000] | 0.999 [0.996, 1.001] |

- Over the 52 primary cell-metrics the lowest G/M upper end is 0.997, so none is below 0.98. L1b holds on every cell.
- Upper end below 1 in one run and not the other: the 1 Ki find rate at W = 1 ([0.981, 0.997] in run 2), the 4 Mi insert rate at W = 2 ([0.988, 0.999] in run 1) and the sparsematrix judy default put rate at W = 1 ([0.997, 0.999] in run 1).

**The comparison with stock (not gated): INTERMEDIATE.** On the 4 Mi delete rate the G/S lower end is above 1.0 in both runs at W = 8 only. The record predicted it above 1.0 at W = 1, 2 and 8; that prediction is refuted at W = 1 and W = 2, where the intervals contain 1. The all-cells diagnostic above read G/S above 1 at W = 1 and 2 with the same two library files; between the two sessions M/S moved from 0.937–0.945 to 0.923–0.930 at those W while G/M stayed at 1.076–1.086, so the stock arm's reading differs between sessions and the cause is unknown.

**Reported, not predicted.**
- (workloads differ: `sng_judy_256k` vs `sng_judy_1k`) The delete rate G/M reads 1.060 to 1.094 at 256 Ki keys (lowest lower end 1.036) and 1.015 to 1.018 at 1 Ki keys (lowest lower end 1.009).
- **A resident-memory cost.** stress-ng's `max-rss` G/M is above 1 with both runs' intervals excluding 1 on these cells:

| cell | W | G/M, run 1 \| run 2 |
|---|---|---|
| `sng_judy_1k` | 2 | 1.0284 [1.0027, 1.0570] \| 1.0560 [1.0283, 1.0810] |
| `sng_judy_1k` | 4 | 1.0306 [1.0126, 1.0545] \| 1.0076 [1.0001, 1.0255] |
| `sng_judy_1k` | 8 | 1.0397 [1.0172, 1.0548] \| 1.0276 [1.0012, 1.0469] |
| `sng_judy_256k` | 8 | 1.0066 [1.0019, 1.0131] \| 1.0076 [1.0036, 1.0136] |
| `sng_judy_4m` | 4 | 1.0014 [1.0004, 1.0025] \| 1.0015 [1.0006, 1.0023] |
| `sng_judy_4m` | 8 | 1.0009 [1.0004, 1.0016] \| 1.0008 [1.0004, 1.0018] |
| `sng_sm_judy_big` | 1 | 1.0138 [1.0102, 1.0171] \| 1.0087 [1.0042, 1.0132] |
| `sng_sm_judy_big` | 8 | 1.0077 [1.0048, 1.0105] \| 1.0061 [1.0033, 1.0093] |
| `sng_sm_judy_default` | 8 | 1.0356 [1.0090, 1.0564] \| 1.0260 [1.0085, 1.0420] |

  The placed section spans 196,608 bytes and G's file is 33,488 bytes larger than M's (3,189,168 against 3,155,680). Which of the two builds' differences carries the resident pages (the layout or the removal-walk change) is unmeasured; the record made no `max-rss` prediction and gates none.

**The Callgrind bound, broken.** (measured: GitHub-hosted x86-64 runner, commit `7acf23dd7`, [CI run 45691969163](https://github.com/orieg/expanse/actions/runs/45691969163), jobs `Perf / Callgrind Deterministic Instructions` and `Perf / Callgrind Fast Smoke (Ubuntu)`; exact instruction counts, so no interval applies)

| job | arm | main | head | change |
|---|---|---|---|---|
| deterministic | `map_get` `clustered` | 5,619,910 | 5,669,909 | +0.89% |
| deterministic | `map_get_slot_ptr` `sm_1m` | 457,177,921 | 461,177,921 | +0.87% |
| deterministic | `map_get_slot_ptr` `sm_10k` | 4,597,794 | 4,637,794 | +0.87% |
| deterministic | `set_contains` `random` | 6,026,222 | 6,076,220 | +0.83% |
| deterministic | `map_get` `random` | 6,265,115 | 6,315,114 | +0.80% |
| deterministic | `map_get` `sequential` | 6,950,214 | 7,000,213 | +0.72% |
| deterministic | `strmap_oscillate` `routes` | 27,085,169 | 27,235,170 | +0.55% |
| smoke | `judy1_test` `clustered` | 1,056,062 | 1,096,058 | +3.79% |
| smoke | `judy1_test` `sequential` | 1,173,022 | 1,213,018 | +3.41% |
| smoke | `judy1_test` `random` | 1,243,714 | 1,283,710 | +3.22% |
| smoke | `set_contains` `clustered` | 906,257 | 916,255 | +1.10% |
| smoke | `map_get` `clustered` | 1,017,650 | 1,027,649 | +0.98% |
| smoke | `set_contains` `sequential` | 1,023,093 | 1,033,091 | +0.98% |
| smoke | `set_contains` `random` | 1,093,785 | 1,103,783 | +0.91% |
| smoke | `map_get` `random` | 1,133,840 | 1,143,839 | +0.88% |
| smoke | `map_get` `sequential` | 1,231,033 | 1,241,032 | +0.81% |

- These are the arms the jobs' gates listed, each above +0.5%; arms between +0.1% and +0.5% were not extracted from the run.
- The same run's `Core / Public Rust API Surface` job failed: on Linux the snapshot loses `bits::find_byte_8` and `leaf::search`, the two public functions that carried an attribute.
- The record's `nm -S` bound compared the shared library, built with thin LTO at one codegen unit, where every symbol size is equal. The benchmark binaries are built differently, and there the `link_section` attributes change the code of the Rust lookup arms. Why they do is unmeasured.
- The change is not merged under this record. The attributes are the cause named by the run; the second record below removes them.

## Second pre-registration: the layout with no source attribute ([#1679](https://github.com/orieg/expanse/issues/1679), [#1684](https://github.com/orieg/expanse/issues/1684))

A frozen record (§8.8 commit 2), never reconciled in place with what the runs measure. It differs from the record above in one thing: no source file names a section.

- **The layout.** `crates/expanse-capi/hot_layout.ld` selects each function by the input section the compiler gives it (`.text.<symbol>`): an exported C function by its name, a Rust function by the tail of its mangled name behind a wildcard for the crate hash. The offsets are unchanged. `crates/expanse-capi/build.rs` applies the script when `EXPANSE_LINK_HOT_LAYOUT=1`. `crates/expanse-capi/tests/test_hot_layout_sync.rs` requires every pattern to name a function the source defines, generic exactly when the pattern says so; it was shown to fail on a misspelt pattern and on a pattern with the wrong generic marker.
- **A and B**, the two removal-walk commits, unchanged.
- Every other file under `crates/` equals main's. A build without the variable is therefore the removal-walk change alone.

**Builds.** As in the record above: G is the pull request's head built by `scripts/build_layout_lib.sh` with `-C llvm-args=-align-all-functions=6` and `EXPANSE_LINK_HOT_LAYOUT=1`; M is its merge base built with the same flag and without the variable. Both are hash-recorded.

**Owner exemption (2026-11-15): not invoked.** No Callgrind arm is named above +0.1%.

**Observed before this commit, and therefore not evidence for it.**

- Everything above: the layout trials, the all-cells diagnostic, and the first record's registered runs and FAIL.
- (measured: reference host Intel Core i9-12900F, rustc 1.98.1 with LLD 22.1.8, main `547e0f6cc` plus this record's `crates/` diff, uncommitted at the time, aligned builds; build-only, nothing timed) Built without the variable, the file is `a6a36d75…`, byte for byte the plain aligned build of the removal-walk change measured in draft pull request 1789. Built with the variable (`492f20f8…`), `nm -S` lists the same 31 symbols at the same addresses and sizes in the placed section as the first record's G (`22a7932f…`), and `.text`, `.rodata` and `.eh_frame` are byte-identical; the two files differ in 233 bytes of the placed section and 282 bytes of `.data.rel.ro`.
- No timed process has run this record's G file.

**Derived before the runs.** As in the record above: 1 / (1 − 0.0426) = 1.044 against a floor of 1.03.

**Definitions and hygiene.** Those of the record above.

**Target, all of which must hold.** T1, T2 and T3 of the record above, unchanged.

**Bounds, every one of which must hold.**

| instrument | arm or cell | bound |
|---|---|---|
| `git diff` against the merge base | `crates/`, `include/` | `crates/expanse/src/mutate.rs`, `crates/expanse-capi/build.rs`, `crates/expanse-capi/hot_layout.ld` and `crates/expanse-capi/tests/test_hot_layout_sync.rs` only |
| x86-64 deterministic, x86-64 smoke and AArch64 Callgrind; wasm32 and wasm64 fuel | every arm | ≤ +0.1% against main |
| `Core / Public Rust API Surface` | the committed snapshot | unchanged |
| stress-ng, both hosts | `sng_judy_1k` `judy-find-operations-per-sec`, every W (L2, named as the likeliest falsifier) | G/M upper end not below 0.98 in both runs |
| stress-ng, both hosts | every other primary cell-metric (L2) | G/M upper end not below 0.98 in both runs |
| stress-ng, both hosts | every primary cell-metric (L1b) | not SLOWER against stock where the merge base is FASTER or EQUIVALENT and G/M is SLOWER |
| `memory-budget` | every row | unchanged |
| CI | workspace tests (`PROPTEST_CASES=500`), Tier-1 Miri, ASan, loom, `differential-oracle`, `php-judy-*` | pass |

**The comparison with stock, reported under its own label and not gated.** Labelled as in the record above. Predicted on the reference host from the first record's registered runs: the G/S lower end on the 4 Mi delete rate is above 1.0 in both runs at W = 8, and the interval contains 1 at W = 1, 2 and 4.

**Predicted and not gated.** stress-ng's `max-rss` G/M is above 1 on the 1 Ki cell, as in the first record's runs.

**Not predicted.** Every magnitude on the second host; G/M on both sparsematrix families.

**Verdict.** PASS only if every target and every bound holds. Otherwise FAIL: the change is not merged and is recorded with the cell or arm that broke its bound, and no bound is moved (§8.19). A PASS with T2 pending is recorded as PASS on the reference host only. The pull request carries no `allow-regression:` line.

Refs #1679, #1680, #1684.

### Second record's outcome on the reference host

**Verdict: FAIL, on the AArch64 Callgrind bound.** The second pre-registration above is unchanged and no bound is moved (AGENTS.md §8.19). T1, T3, the stress-ng bounds L2 and L1b, the `git diff` bound, the public API snapshot, `memory-budget`, the x86-64 Callgrind and fuel bounds and the CI bound hold; two AArch64 arms read above +0.1% against main. T2 (second host) was not run.

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, commit `71df9ed9a`; G `71df9ed9a` built with `EXPANSE_LINK_HOT_LAYOUT=1` (sha256 `492f20f8…`), M its merge base `547e0f6cc` (`ccc782a4…`), both with `-C llvm-args=-align-all-functions=6`, S `76f121a8…`, stress-ng `490c0595…`; artifacts `results/diagnostic_increment_hot_layout_reg2_ref_run{1,2}.json`, analysed by `scripts/diag_increment_analyze.py --l1-separated --short-window=round`)

**The runs.** Two runs of 12 rounds over every cell on 2026-11-25 under the host bench lock, 20:56:34–21:06:38 and 21:19:18–21:29:21 UTC; the second waited for the host's hourly sync to pass. Each has 720 processes, none discarded, and is valid (max load1 4.89 and 5.15 against a void limit of 12). No process needed the round window. The host's login journal shows no login during either run; it shows one at 21:17:39, between them, and the launching session stayed connected and idle. No run was discarded or repeated.

**The `git diff` bound holds.** Against the merge base, `crates/` differs in `crates/expanse/src/mutate.rs`, `crates/expanse-capi/build.rs`, `crates/expanse-capi/hot_layout.ld` and `crates/expanse-capi/tests/test_hot_layout_sync.rs`; `include/` is unchanged.

**T1, met.** (workload: `sng_judy_4m`) `judy-delete-operations-per-sec`, BCa 95%, run 1 | run 2:

| W | G/M | G/S | M/S |
|---|---|---|---|
| 1 | 1.076 [1.062, 1.085] \| 1.074 [1.064, 1.084] | 0.996 [0.983, 1.004] \| 0.995 [0.987, 1.003] | 0.926 [0.923, 0.930] \| 0.927 [0.922, 0.931] |
| 2 | 1.080 [1.072, 1.090] \| 1.081 [1.072, 1.089] | 1.005 [0.999, 1.013] \| 1.009 [1.004, 1.014] | 0.931 [0.925, 0.937] \| 0.934 [0.929, 0.940] |
| 4 | 1.089 [1.081, 1.104] \| 1.080 [1.075, 1.084] | 1.006 [1.000, 1.012] \| 1.007 [1.002, 1.013] | 0.923 [0.910, 0.930] \| 0.933 [0.928, 0.938] |
| 8 | 1.079 [1.078, 1.080] \| 1.081 [1.080, 1.083] | 1.042 [1.041, 1.044] \| 1.044 [1.042, 1.045] | 0.966 [0.964, 0.968] \| 0.965 [0.964, 0.966] |

The lowest G/M lower end is 1.062, above the 1.03 floor at every W in both runs.

**L2 and L1b, held.** (workload: `sng_judy_1k`) The named falsifier, `judy-find-operations-per-sec`, G/M:

| W | run 1 | run 2 |
|---|---|---|
| 1 | 0.999 [0.993, 1.005] | 0.998 [0.991, 1.003] |
| 2 | 0.995 [0.989, 1.001] | 0.995 [0.990, 1.004] |
| 4 | 0.999 [0.993, 1.006] | 0.997 [0.991, 1.004] |
| 8 | 0.998 [0.996, 1.002] | 0.999 [0.997, 1.001] |

- Over the 52 primary cell-metrics the lowest G/M upper end is 0.9993, so none is below 0.98. L1b holds on every cell.
- **One losing cell inside the bound.** The sparsematrix judy default put rate at W = 1 has its upper end below 1 in both runs: 0.998 [0.998, 0.9994] | 0.999 [0.998, 0.9996].
- Upper end below 1 in one run and not the other: the hashjudy default get rate at W = 1 (upper end 0.9999 in run 1) and the sparsematrix judy default put rate at W = 8 ([0.998, 0.9993] in run 2).

**The comparison with stock (not gated): INTERMEDIATE.** On the 4 Mi delete rate the G/S lower end is above 1.0 in both runs at W = 8 and, by 0.000001 in run 1, at W = 4. The record predicted an interval containing 1 at W = 1, 2 and 4: it holds at W = 1, holds in run 1 only at W = 2, and is refuted at W = 4.

**Reported.**
- (workloads differ: `sng_judy_256k` vs `sng_judy_1k`) The delete rate G/M reads 1.060 to 1.083 at 256 Ki keys (lowest lower end 1.040) and 1.012 to 1.035 at 1 Ki keys (lowest lower end 1.007).
- **The predicted resident-memory cost.** stress-ng's `max-rss` G/M has both runs' lower ends above 1 on these cells:

| cell | W | G/M, run 1 \| run 2 |
|---|---|---|
| `sng_judy_1k` | 1 | 1.0584 [1.0331, 1.0785] \| 1.0413 [1.0102, 1.0668] |
| `sng_judy_1k` | 8 | 1.0318 [1.0059, 1.0521] \| 1.0327 [1.0077, 1.0524] |
| `sng_judy_256k` | 4 | 1.0139 [1.0006, 1.0255] \| 1.0148 [1.0046, 1.0251] |
| `sng_judy_4m` | 4 | 1.0018 [1.0006, 1.0028] \| 1.0014 [1.0003, 1.0024] |
| `sng_judy_4m` | 8 | 1.0004 [1.0002, 1.0010] \| 1.0012 [1.0007, 1.0019] |
| `sng_sm_judy_big` | 1 | 1.0136 [1.0101, 1.0167] \| 1.0134 [1.0096, 1.0168] |
| `sng_sm_judy_big` | 8 | 1.0072 [1.0035, 1.0103] \| 1.0076 [1.0041, 1.0110] |
| `sng_sm_judy_default` | 1 | 1.0389 [1.0130, 1.0621] \| 1.0360 [1.0107, 1.0578] |
| `sng_sm_judy_default` | 8 | 1.0200 [1.0062, 1.0408] \| 1.0345 [1.0161, 1.0568] |

  Both hashjudy big cells also read above 1, by 0.0001. Which of G's two differences from M carries the resident pages is unmeasured.

**The deterministic bounds.** (measured: GitHub-hosted runners, commit `71df9ed9a`, [CI run 45702042646](https://github.com/orieg/expanse/actions/runs/45702042646), which concluded `success`; exact counts, so no interval applies)

- **T3, met.** `Perf / Callgrind Deterministic Instructions`: `map_remove_revgen` `gen_4m` 2,697,834,833 (−4.28% against main), `gen_256k` 167,700,151 (−4.31%), `gen_1k` 592,728 (−1.41%).
- **x86-64, held.** In that job's report no arm of the 315 `instructions` arms or the 12 `rmw_instructions` arms reads above main. In `Perf / Callgrind Fast Smoke (Ubuntu)` all 34 arms read no change against main.
- **Fuel, held.** In `Perf / WebAssembly Fuel` no row reads above its base; six removal rows read below it.
- **AArch64, broken.** In `Core / AArch64 Linux Tests & Callgrind (Neoverse N2)`, 32 of the 34 smoke arms read no change against main and two read above the +0.1% bound:

  | arm | main | head | change |
  |---|---|---|---|
  | `map_churn` `random` | 10,721,930 | 10,780,534 | +0.55% |
  | `bytesmap_churn` `routes` | 20,419,769 | 20,477,361 | +0.28% |

- Against main this head's engine code differs only in `crates/expanse/src/mutate.rs`, the two removal-walk commits, so the two arms' rise belongs to that change and not to the layout. The attribution below puts it on commit B; why the same arms read no change on x86-64 is unmeasured. Draft pull request 1789 carried the same two commits and never ran this job.
- `Core / Public Rust API Surface`, `Perf / Memory Budget Invariants`, the workspace tests on three systems, the four Tier-1 Miri shards, ASan, loom, `Compat / Stock libjudy Oracle (Linux)` and both `Compat / PHP-Judy Extension` jobs concluded `success`; of the run's 73 jobs, 71 concluded `success` and 2 were skipped.

**Attribution of the two AArch64 arms: commit B.** (measured: container `linux/arm64` on an Apple M1 host, valgrind 3.24.0, rustc 1.100.0 as in the CI job, bench profile; main `547e0f6cc`, main with commit A's `mutate.rs`, main with A and B's; artifact `results/diagnostic_hot_layout_aarch64_smoke_attribution.txt`; exact counts) (workload: `smoke_instructions`, the arms named)

| arm | main | A | A and B |
|---|---|---|---|
| `map_churn` `random` | 10,733,668 | 10,733,668 | 10,792,272 (+58,604) |
| `bytesmap_churn` `routes` | 20,278,728 | 20,278,728 | 20,336,320 (+57,592) |

- The differences equal the CI run's (10,780,534 − 10,721,930 = 58,604 and 20,477,361 − 20,419,769 = 57,592), so the replica reproduces it. The other 18 arms of the group are equal in all three builds.
- Commit A, the one-pass demotion, moves neither arm. Commit B, the exact recount at the demotion floor, carries both rises in full. Whether the added instructions are the longer count itself or a change in the surrounding function's code is unmeasured.

**What this leaves.** The layout mechanism passed every bound it could affect. The removal-walk change is not merged under this record. A follow-up either drops or reworks commit B, or names the two arms in a new record under the owner's 2026-11-15 exemption, which is the owner's to invoke; each needs a new pre-registration and fresh runs.

### Diagnostic: the exact count moved out of line

**After the second record's FAIL and outside it.** That verdict stays FAIL and no bound is moved.

(measured: AArch64 in a container `linux/arm64` on an Apple M1 host, valgrind 3.24.0, rustc 1.100.0, main `547e0f6cc`; x86-64 on the reference host Intel Core i9-12900F, valgrind 3.27.1, rustc 1.98.1, main `09681eb51`; artifact `results/diagnostic_hot_layout_outline_counts.txt`; exact counts, so no interval applies) (workloads: `smoke_instructions` on AArch64, `instructions` on x86-64, the arms named)

- **Where commit B's AArch64 instructions are.** `branch_u_digits_after_null` is `#[inline(always)]` into the recursive removal walks. In the AArch64 disassembly of the smoke binary, the walk built from A and B opens by saving two callee-saved vector registers (`d8`, `d9`; a third, `d10`, in one OCC form), and the walk built from main or from A alone does not. `map_churn` removes a key whose neighbour stays, so no child becomes null and the count itself never runs on that arm; the register saves run on every entry to the walk. The disassembly is the observation; no counter separates the saves from the rest of the function's 110 added instructions.
- **Variant C.** The count moves to `branch_u_digits_exact`, marked `#[cold]` and `#[inline(never)]`. Variant D is the same without `#[cold]`.

| arm | main | A | A and B | C | D |
|---|---|---|---|---|---|
| AArch64 `map_churn` `random` | 10,733,668 | 10,733,668 | 10,792,272 | 10,733,668 | 10,723,668 |
| AArch64 `bytesmap_churn` `routes` | 20,278,728 | 20,278,728 | 20,336,320 | 20,278,728 | 20,268,728 |
| x86-64 `map_remove_revgen` `gen_4m` | 2,806,593,090 | 2,728,408,701 | 2,686,969,941 | 2,687,166,561 | 2,690,181,401 |
| x86-64 `map_remove_revgen` `gen_256k` | 174,777,555 | 169,886,592 | 167,293,272 | 167,305,572 | 167,494,172 |
| x86-64 `map_remove_revgen` `gen_1k` | 599,432 | 594,661 | 591,037 | 591,049 | 591,233 |

- **AArch64.** C equals main on all 20 arms of the group. D reads 10,000 below main on the two arms and equals it on the other 18.
- **x86-64.** Of 313 arms, 20 read above main with C, the highest `sync_strmap_remove` `routes` by 1,753 instructions (+0.002%); with A and B, 17 read above main, the highest by 7. C keeps the reverse-delete arms within 0.01 point of A and B (−4.26%, −4.28%, −1.40% against main); D gives back 0.11 point on the two larger ones.
- **Not measured.** CI has read neither variant. No timed process ran a library built from C or D.

## Third pre-registration: the exact count out of line ([#1679](https://github.com/orieg/expanse/issues/1679), [#1684](https://github.com/orieg/expanse/issues/1684))

A frozen record (§8.8 commit 2), never reconciled in place with what the runs measure. It differs from the second record in one thing: commit C.

- **The layout**, as in the second record, unchanged.
- **A and B**, the two removal-walk commits, unchanged.
- **C (`5f39b38fd`).** The exact count that B added runs in `branch_u_digits_exact`, a function marked cold and never inlined, called from `branch_u_digits_after_null`. The stored bound is the same number as with B.
- Every other file under `crates/` equals main's.

**Builds.** G is the pull request's head built by `scripts/build_layout_lib.sh` with `-C llvm-args=-align-all-functions=6` and `EXPANSE_LINK_HOT_LAYOUT=1`. M is its merge base `9bfedc25e` built with the same flag and without the variable. GA, for the second pairing only, is G's source with `crates/expanse/src/mutate.rs` taken from commit `0fb763dd7` (A without B or C), built as G is. All three are hash-recorded.

**Owner exemption (2026-11-15): not invoked.** No Callgrind arm is named above +0.1%.

**Observed before this commit, and therefore not evidence for it.**

- Everything above: both earlier records' registered runs and FAILs, the attribution of the two AArch64 arms, and the counts of the diagnostic directly above.
- No timed process has run a library that holds C. No library has been built from this record's head or from its merge base.

**Derived before the runs.**

- On the reference host C lowers `map_remove_revgen` `gen_4m` by 4.255% against main (the artifact above). If cycles per delete followed instructions, the delete rate would rise by 1 / (1 − 0.04255) = 1.044. The floor is 1.03, unchanged.
- The same artifact puts C 1.51% below A on that arm, a rate ratio of 1.015 for the second pairing by the same rule.
- The merge base differs from the second record's (`547e0f6cc`) in `crates/expanse/src/nav.rs`. The script's offsets are the ones the functions had in a library built before that change, so M's own offsets may now differ from G's, and G/M then also measures that difference. On this host a move of the lookup helper by 1,792 bytes read the 1 Ki find rate at 0.969 to 0.981 of main's ("Why" under the candidate's heading above; draft pull request 1789's registered runs). Whether M's offsets differ here is not checked before this commit.

**Definitions and hygiene.** Those of the first record. The second pairing's runs follow the same hygiene and are void, and replaced whole, on the same conditions.

**Target, all of which must hold.** T1, T2 and T3 of the first record, unchanged, read on G against M.

**Bounds, every one of which must hold.** Those of the second record, unchanged:

| instrument | arm or cell | bound |
|---|---|---|
| `git diff` against the merge base | `crates/`, `include/` | `crates/expanse/src/mutate.rs`, `crates/expanse-capi/build.rs`, `crates/expanse-capi/hot_layout.ld` and `crates/expanse-capi/tests/test_hot_layout_sync.rs` only |
| x86-64 deterministic, x86-64 smoke and AArch64 Callgrind; wasm32 and wasm64 fuel | every arm, `map_churn` `random` and `bytesmap_churn` `routes` on AArch64 named as the likeliest falsifiers | ≤ +0.1% against main |
| `Core / Public Rust API Surface` | the committed snapshot | unchanged |
| stress-ng, both hosts | `sng_judy_1k` `judy-find-operations-per-sec`, every W (L2, named as the likeliest stress-ng falsifier) | G/M upper end not below 0.98 in both runs |
| stress-ng, both hosts | every other primary cell-metric (L2) | G/M upper end not below 0.98 in both runs |
| stress-ng, both hosts | every primary cell-metric (L1b) | not SLOWER against stock where the merge base is FASTER or EQUIVALENT and G/M is SLOWER |
| `memory-budget` | every row | unchanged |
| CI | workspace tests (`PROPTEST_CASES=500`), Tier-1 Miri, ASan, loom, `differential-oracle`, `php-judy-*` | pass |

**The comparison with stock, reported under its own label and not gated.** Labelled as in the first record. Predicted on the reference host from the second record's runs: the G/S lower end on the 4 Mi delete rate is above 1.0 in both runs at W = 8, and the interval contains 1 at W = 1 and W = 2. W = 4 is not predicted.

**Second pairing, reported and not gated: B and C's own share.** G against GA over every cell, two runs of 12 rounds, by the same driver. Neither earlier record measured the recount apart from the demotion. Predicted: `sng_judy_4m` `judy-delete-operations-per-sec` G/GA has its lower end above 1.0 in both runs at each of W = 1, 2, 4 and 8. Read as SEPARATED if that holds and NOT SEPARATED otherwise. The verdict below does not depend on it.

**Predicted and not gated.** stress-ng's `max-rss` G/M is above 1 on the 1 Ki cell at W = 1, as in both earlier records' runs.

**Not predicted.** Every magnitude on the second host; G/M on both sparsematrix families; every `max-rss` ratio of the second pairing.

**Verdict.** PASS only if every target and every bound holds. Otherwise FAIL: the change is not merged and is recorded with the cell or arm that broke its bound, and no bound is moved (§8.19). A PASS with T2 pending is recorded as PASS on the reference host only. The pull request carries no `allow-regression:` line.

Refs #1679, #1680, #1684.

### Third record's outcome on the reference host

**Verdict: PASS.** The third pre-registration above is unchanged and no bound is moved (AGENTS.md §8.19). T1, T2 and T3 are met and every bound holds: the `git diff` bound, L2 and L1b on both hosts, the Callgrind and fuel bounds, the public API snapshot, `memory-budget` and the CI bound. This section carries the reference host and the deterministic bounds; T2 and the second host's bounds are under "Third record's outcome on the second host" below.

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, commit `8096576f0`; G `8096576f0` built with `EXPANSE_LINK_HOT_LAYOUT=1` (sha256 `687e24af…`), M its merge base `9bfedc25e` (`c104eee3…`), GA (`8682276f…`), all with `-C llvm-args=-align-all-functions=6`, S `76f121a8…`, stress-ng `490c0595…`; artifacts `results/diagnostic_increment_hot_layout_reg3_ref_run{1,2}.json` and `results/diagnostic_increment_hot_layout_reg3_bshare_ref_run{1,2}.json`, analysed by `scripts/diag_increment_analyze.py --l1-separated --short-window=round`)

**The runs.** Four runs of 12 rounds over every cell on 2026-11-26 under the host bench lock: G against M at 05:36:30–05:46:34 and 05:47:55–05:58:01 UTC, G against GA at 05:59:21–06:09:25 and 06:19:05–06:29:07; the last waited for the host's hourly sync to pass. Each has 720 processes, none discarded, and is valid (max load1 4.98, 4.53, 4.94 and 5.15 against a void limit of 12). No process needed the round window. The host's login journal shows no login during any run; it shows one at 06:17:40, between the third and fourth, and the launching session stayed connected and idle. No run was discarded or repeated.

**The `git diff` bound holds.** Against the merge base, `crates/` differs in the four files the record names; `include/` is unchanged.

**T1, met.** (workload: `sng_judy_4m`) `judy-delete-operations-per-sec`, BCa 95%, run 1 | run 2:

| W | G/M | G/S | M/S |
|---|---|---|---|
| 1 | 1.080 [1.070, 1.091] \| 1.086 [1.076, 1.096] | 0.996 [0.989, 1.002] \| 0.995 [0.988, 1.002] | 0.922 [0.916, 0.928] \| 0.917 [0.912, 0.923] |
| 2 | 1.079 [1.070, 1.087] \| 1.080 [1.069, 1.090] | 1.001 [0.995, 1.008] \| 1.002 [0.995, 1.010] | 0.927 [0.922, 0.935] \| 0.928 [0.922, 0.935] |
| 4 | 1.083 [1.076, 1.089] \| 1.077 [1.070, 1.083] | 0.997 [0.992, 1.002] \| 0.992 [0.986, 0.997] | 0.921 [0.916, 0.927] \| 0.921 [0.917, 0.926] |
| 8 | 1.080 [1.078, 1.081] \| 1.080 [1.079, 1.081] | 1.040 [1.038, 1.042] \| 1.039 [1.039, 1.040] | 0.963 [0.962, 0.965] \| 0.962 [0.961, 0.963] |

The lowest G/M lower end is 1.069, above the 1.03 floor at every W in both runs.

**L2 and L1b, held.** (workload: `sng_judy_1k`) The named falsifier, `judy-find-operations-per-sec`, G/M:

| W | run 1 | run 2 |
|---|---|---|
| 1 | 1.001 [0.998, 1.006] | 1.002 [0.998, 1.009] |
| 2 | 0.994 [0.987, 1.002] | 1.004 [0.998, 1.009] |
| 4 | 1.001 [0.996, 1.007] | 1.004 [1.000, 1.009] |
| 8 | 0.997 [0.995, 0.999] | 0.997 [0.995, 1.000] |

- Over the 52 primary cell-metrics the lowest G/M upper end is 0.9976, so none is below 0.98. L1b holds on every cell. No cell has its upper end below 1 in both runs.
- Upper end below 1 in one run and not the other: the 1 Ki find rate at W = 8 (0.9988 in run 1), the 256 Ki insert rate at W = 1 (0.980 [0.963, 0.998] in run 2) and the sparsematrix judy default get rate at W = 1 (0.997 [0.994, 0.9991] in run 2).
- The offset risk the record named did not show on the find rate: in M, built from a merge base whose `nav.rs` differs, `get::locate_slot_popcnt` sits at offset `0xc00` within its page against G's `0x6c0`, and the 1 Ki find rate reads as above.

**The comparison with stock (not gated): INTERMEDIATE.** On the 4 Mi delete rate the G/S lower end is above 1.0 in both runs at W = 8 only, as predicted. The interval contains 1 at W = 1 and W = 2 in both runs, as predicted. At W = 4, which was not predicted, it contains 1 in run 1 and lies below 1 in run 2.

**Second pairing: SEPARATED.** (workload: `sng_judy_4m`) `judy-delete-operations-per-sec`, G against GA, BCa 95%:

| W | run 1 | run 2 |
|---|---|---|
| 1 | 1.039 [1.026, 1.051] | 1.038 [1.029, 1.044] |
| 2 | 1.044 [1.035, 1.053] | 1.047 [1.038, 1.057] |
| 4 | 1.039 [1.034, 1.044] | 1.043 [1.037, 1.049] |
| 8 | 1.044 [1.042, 1.046] | 1.040 [1.039, 1.042] |

- The lower end is above 1.0 at every W in both runs; the lowest is 1.026. The exact recount, with its count out of line, therefore carries a delete-rate gain of its own on this cell, apart from the one-pass demotion.
- The reading is above the 1.015 that the instruction counts gave by the rule in the record. Why the rate rises more than the instruction count falls is unmeasured.
- On the 4 Mi delete rate this pairing reads GA against stock at 0.954 to 0.964 for W = 1, 2 and 4 and at 0.998 to 1.000 for W = 8: without the recount, the layout and the demotion change leave that cell below stock at three of four W.
- Losing reading: the 4 Mi insert rate at W = 4 reads 0.986 [0.952, 0.998] in run 1 and 1.002 [0.994, 1.008] in run 2. No primary cell-metric has its upper end below 1 in both runs.

**Reported.**
- (workloads differ: `sng_judy_256k` vs `sng_judy_1k`) The delete rate G/M reads 1.039 to 1.084 at 256 Ki keys (lowest lower end 1.015) and 1.012 to 1.022 at 1 Ki keys (lowest lower end 1.006).
- **The predicted resident-memory cost.** stress-ng's `max-rss` G/M on the 1 Ki cell at W = 1 reads 1.0457 [1.0188, 1.0696] | 1.0376 [1.0096, 1.0596], as predicted. Both runs' lower ends are above 1 on ten cells; the largest after that one are the 1 Ki cell at W = 8 (1.029 and 1.050), the 256 Ki cell at W = 2 (1.013 and 1.011) and the sparsematrix judy big cell at W = 1 (1.012 and 1.011).
- **It does not belong to the recount.** In the second pairing `max-rss` G/GA on the 1 Ki cell at W = 1 reads 1.013 [0.990, 1.036] | 0.990 [0.961, 1.019], and one cell has both runs' lower ends above 1 (sparsematrix judy big, W = 8, 1.005 and 1.004). Whether the layout or the demotion change carries the rest is unmeasured.

**T3 and the deterministic bounds, held.** (measured: [CI run 45860806403](https://github.com/orieg/expanse/actions/runs/45860806403) at `0d7a527ed`, against its merge base `9bfedc25e`; exact counts, no interval)

- **T3.** `map_remove_revgen` reads below main on all three arms: `gen_4m` 2,696,458,493 against 2,818,538,317 (−4.33%), `gen_256k` 167,614,051 against 175,252,055 (−4.36%), `gen_1k` 592,644 against 601,204 (−1.42%).
- **x86-64 deterministic.** Of 315 arms, 18 differ from main and none is above it; the other 15 read −0.008% to −4.37% (`sync_map_branchu_band` `top`). Of the 12 read-modify-write arms one differs, below main; the 50 search arms equal main.
- **x86-64 smoke and AArch64.** All 34 smoke arms equal main on each architecture. The two arms that failed the second record, `map_churn` `random` and `bytesmap_churn` `routes` on AArch64, read 10,721,930 and 20,419,769 at both the merge base and the head.
- **Fuel.** Of 60 wasm32 and wasm64 rows, 6 differ from their base and all 6 are below it (−0.00% to −0.44%).
- **Snapshots and CI.** `Core / Public Rust API Surface` and `Perf / Memory Budget Invariants` pass. The three workspace-test jobs, the four Tier-1 Miri shards, ASan, loom, the differential oracle and both `php-judy` jobs pass.
- **Two jobs needed a second attempt, neither from the change.** `Bindings / Java 22+ Panama (ubuntu-24.04)` failed before any test when the package registry answered HTTP 429 and passed when re-run. `Bindings / PHP (macos-latest, PHP 8.4)` was cancelled and passed when re-run; why it was cancelled is unmeasured.

### Third record's outcome on the second host

(measured: second host AMD Ryzen 9 9955HX, pin `0-7`, governor `performance` for the runs, commit `8096576f0`; G (sha256 `687e24af…`) and M (`c104eee3…`) are the reference host's files, copied and hash-checked, S that host's stock build; artifacts `results/diagnostic_increment_hot_layout_reg3_zen5_run{1,2}.json`, analysed by `scripts/diag_increment_analyze.py --l1-separated --short-window=round`)

**The runs.** Two runs of 12 rounds over every cell on 2026-11-27 under the host bench lock, 18:38:36–18:48:16 and 18:49:46–18:59:26 UTC, with the owner's approval (METHODOLOGY.md §3). Each has 720 processes, none discarded, and is valid (max load1 4.69 and 5.48 against a void limit of 16). No process needed the round window. The host's CI runner was stopped while idle and the governor set to `performance` for the runs; both were restored afterwards and compared equal to the recorded originals. The login journal shows no login during either run; the launching session stayed connected and idle. No run was discarded or repeated.

**T2, met.** (workload: `sng_judy_4m`) `judy-delete-operations-per-sec`, BCa 95%, run 1 | run 2:

| W | G/M | G/S | M/S |
|---|---|---|---|
| 1 | 1.053 [1.047, 1.059] \| 1.053 [1.046, 1.059] | 1.105 [1.099, 1.111] \| 1.098 [1.092, 1.103] | 1.049 [1.044, 1.053] \| 1.043 [1.037, 1.048] |
| 2 | 1.048 [1.045, 1.054] \| 1.050 [1.046, 1.055] | 1.097 [1.091, 1.101] \| 1.102 [1.098, 1.107] | 1.047 [1.039, 1.051] \| 1.050 [1.046, 1.054] |
| 4 | 1.049 [1.044, 1.054] \| 1.051 [1.046, 1.056] | 1.119 [1.114, 1.125] \| 1.118 [1.113, 1.123] | 1.067 [1.064, 1.071] \| 1.064 [1.060, 1.067] |
| 8 | 1.050 [1.044, 1.056] \| 1.052 [1.044, 1.059] | 1.129 [1.123, 1.136] \| 1.124 [1.117, 1.129] | 1.075 [1.070, 1.081] \| 1.068 [1.064, 1.073] |

The lowest G/M lower end is 1.044, above the 1.03 floor at every W in both runs.

**L2 and L1b, held.** (workload: `sng_judy_1k`) The named falsifier, `judy-find-operations-per-sec`, G/M:

| W | run 1 | run 2 |
|---|---|---|
| 1 | 0.991 [0.980, 0.997] | 0.995 [0.993, 1.002] |
| 2 | 0.998 [0.996, 1.001] | 0.995 [0.994, 0.996] |
| 4 | 0.994 [0.991, 0.995] | 0.982 [0.947, 0.996] |
| 8 | 0.993 [0.988, 0.998] | 0.994 [0.990, 1.000] |

- Over the 52 primary cell-metrics the lowest G/M upper end is 0.9955, so none is below 0.98.
- **One losing cell.** The 1 Ki find rate at W = 4 has its upper end below 1 in both runs, so G is slower than M there (0.994 and 0.982). L1b holds on it: G stays faster than stock on that cell.
- Upper end below 1 in one run and not the other, on ten cell-metrics: the 1 Ki find rate at W = 1, 2 and 8, the 1 Ki insert rate at W = 4, the 256 Ki find rate at W = 1, the 256 Ki insert rate at W = 2, the 4 Mi find rate at W = 1 and W = 4, and the sparsematrix judy default put rate at W = 1 and W = 8.

**The comparison with stock (not gated): INTERMEDIATE.** On this host the 4 Mi delete rate G/S has its lower end above 1.0 at every W in both runs (lowest 1.091), where the merge base is already above stock. On the reference host that holds at W = 8 only, so the label over both hosts is INTERMEDIATE.

**Reported.**
- (workloads differ: `sng_judy_256k` vs `sng_judy_1k`) The delete rate G/M reads 1.063 to 1.073 at 256 Ki keys (lowest lower end 1.049) and 1.025 to 1.031 at 1 Ki keys (lowest lower end 1.012).
- **Resident memory.** stress-ng's `max-rss` G/M on the 1 Ki cell at W = 1 reads 1.065 [1.029, 1.080] | 1.054 [1.030, 1.077]. Both runs' lower ends are above 1 on eight of the twenty cells; no cell has both upper ends below 1. No `max-rss` ratio on this host was predicted.

**What this leaves.** The comparison with stock is INTERMEDIATE. The `max-rss` rise stands on ten cells on the reference host and eight on the second, and whether the layout or the demotion change carries it is unmeasured. The 1 Ki find rate is lower at W = 4 on the second host in both runs, inside its bound.

## Rejected increment: a root hint for a tree with one top byte ([#1682](https://github.com/orieg/expanse/issues/1682), [#1680](https://github.com/orieg/expanse/issues/1680), verdict FAIL)

The change is pre-registered in METHODOLOGY.md §13 and `results/root_skip_1682_preregistration.yaml`, with the amendment that names what was built: the tree is unchanged, and the root carries a hint that lookups, inserts and removals of a plain `ExpanseMap` re-check on every use and then enter the walk at the top node's only child. It **fails the record** on two counts, each sufficient: the instruction bound K1 in every encoding of the hint that was built, and target T1 on the 4 Mi delete cells. It is not landed and no bound is moved (AGENTS.md §8.19). The candidates stay on the closed [#1815](https://github.com/orieg/expanse/pull/1815).

**What was built.** Four forms, all in `crates/expanse/src/map.rs` only:

| form | commit | how the root carries the hint |
|---|---|---|
| 1 | `11fb4742d` | a fourth root state beside empty, leaf and tree |
| 2 | `f6bbaca03` | a fourth root state with a sparse tag, so an ordinary tree keeps a compare chain |
| 3 | `0206c069a` | no fourth state: the leaf state with zero keys, its pointer the top node |
| 4 | `ff30e3cc1` | a fourth state, with the empty state read through the leaf arm in the hot entry points |

**Instruction counts: K1 NOT MET in every form.** K1 allows no arm above +0.1% against main. Form 1 was measured by CI ([run 46129946976](https://github.com/orieg/expanse/actions/runs/46129946976), which failed its Callgrind guards and its test jobs; the smoke guard names `map_insert/sequential` at +11.26%) and was replaced without further work. Forms 2 to 4 were measured on a replica of the x86-64 deterministic job *(measured: x86-64 container, valgrind 3.22.0, rustc 1.99.1, heads `f6bbaca03`, `0206c069a`, `ff30e3cc1` against main `36d66b66f`; `results/root_hint_callgrind/instructions_per_arm.tsv`, `summary.txt`, `toolchain.txt`)*. Of the 315 arms of `instructions.rs`:

| form | above +0.1% | above +0.5% | below −0.1% | equal | `map_get/random` | `map_insert/random` | largest rise |
|---|---|---|---|---|---|---|---|
| 2 | 63 | 35 | 46 | 147 | +0.80% | +0.80% | `map_oscillate/random` +9.20% |
| 3 | 65 | 30 | 23 | 175 | 0 | +0.59% | `map_oscillate/random` +5.25% |
| 4 | 54 | 21 | 42 | 150 | +0.80% | −0.00% | `map_oscillate/random` +9.20% |

K2 lets its named full-width arms rise to +0.5% only under the owner's exemption, which was not invoked; each form also has arms outside K2 above +0.1%, so the exemption could not have met the bound. The replica ran `instructions.rs` on x86-64 only: `rmw_instructions.rs`, `vs_stock.rs`, the smoke and AArch64 jobs and the wasm fuel arms were not run on forms 2 to 4.

The arms the record expected to fall do fall. Form 2: `map_get_slot_ptr/sm_10k` and `sm_1m` −6.96% and −7.00%, `map_get/sm_10k` and `sm_1m` −5.71% and −5.74%, `map_get/sequential` −8.63%, `short_bytesmap_insert/zmap` and `short_bytesmap_get/zmap` −4.16% and −4.10%. Form 3 adds the removal and slot-insert shapes (`map_remove_revgen/*` −9.49% to −10.23%) and pays on readers of a hinted tree outside the hot entry points (`map_clone/sequential` +3.19%, `map_nav/sequential` +2.38%, `strmap_prefix_bounded/paths_dense` +3.13%).

**Where the residual instruction is.** On form 4, the `map_get` bench loop was disassembled against main's. Main reaches the tree walk with two compares (`test` for empty, `cmp 1` for leaf). Form 4 emits `cmp 2; jae` and then `cmp 2; jne`, and reloads one loop-invariant pointer per iteration that main keeps in a register. That is one arm of one form; the other rises were not attributed, and no claim is made that no encoding can meet +0.1%.

**Wall clock, form 2 (reference host): T1 NOT MET.** *(measured: Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, governor powersave as found, harness binary `490c0595…`; G `f6bbaca03` (libexpanse sha256 `b1b72d53…`), M main `36d66b66f` (`d84f994a…`), S stock (`76f121a8…`), both Expanse builds with the hot layout and 64-byte function alignment; artifacts `results/diagnostic_increment_root_hint_ref_run{1,2}.json`)* (workloads: every cell of METHODOLOGY.md §5)

These are a diagnostic, taken to learn whether the hint is worth a further encoding, not the record's gated runs: the record requires a green CI run on the candidate's head before timing, and form 2 was never pushed. Three runs were taken. The first is discarded and not analysed, because the session that launched it stayed attached to the host and logged in during it. The artifacts are the second (19:41:53–19:51:37 UTC on 2026-11-28) and the third (19:57:22–20:07:06), each under the bench lock; 720 processes per run, 1 and 0 discarded; max load1 4.53 and 4.75 against a void limit of 12. `diag_increment_analyze.py --l1-separated` with the T1 targets prints `verdict: FAIL`.

T1, G/M with BCa 95% intervals, run A | run B:

| cell | W | metric | G/M | T1 |
|---|---|---|---|---|
| `sng_sm_judy_default` | 1 | gets | 1.043 [1.042, 1.046] \| 1.041 [1.039, 1.044] | met |
| `sng_sm_judy_default` | 8 | gets | 1.045 [1.044, 1.046] \| 1.044 [1.043, 1.045] | met |
| `sng_sm_judy_big` | 8 | gets | 1.012 [1.011, 1.014] \| 1.012 [1.011, 1.013] | met |
| `sng_judy_4m` | 1 | delete | 1.007 [1.001, 1.014] \| 0.999 [0.985, 1.010] | not met |
| `sng_judy_4m` | 2 | delete | 1.004 [0.998, 1.012] \| 0.999 [0.976, 1.012] | not met |
| `sng_judy_4m` | 4 | delete | 1.002 [0.995, 1.009] \| 1.002 [0.996, 1.007] | not met |

T2, G/S (M/S on the same runs in parentheses):

| cell | W | metric | G/S | M/S | T2 |
|---|---|---|---|---|---|
| `sng_sm_judy_big` | 8 | gets | 1.009 [1.008, 1.011] \| 1.010 [1.009, 1.011] | (0.997 [0.996, 0.998] \| 0.997 [0.996, 0.998]) | met |
| `sng_judy_4m` | 1 | delete | 1.004 [1.000, 1.009] \| 0.994 [0.982, 1.004] | (0.997 [0.991, 1.002] \| 0.996 [0.989, 1.002]) | not met |
| `sng_judy_4m` | 2 | delete | 1.008 [1.002, 1.015] \| 1.000 [0.977, 1.012] | (1.003 [0.998, 1.009] \| 1.001 [0.995, 1.007]) | not met |
| `sng_judy_4m` | 4 | delete | 0.996 [0.989, 1.002] \| 0.999 [0.993, 1.005] | (0.994 [0.988, 0.999] \| 0.997 [0.992, 1.003]) | not met |

The bounds L1b and L2 hold on these runs, and no cell breaks the `max-rss` bound (G/M between 0.932 and 1.000 over all cells; why some cells read below 1 on an unchanged tree is unmeasured).

**Reported, not gated.** G/S, with M/S in parentheses:
- `sng_sm_judy_default` gets: 0.998 [0.995, 1.001] | 0.996 [0.993, 0.999] at W = 1 (0.957 [0.953, 0.958] | 0.956 [0.953, 0.959]) and 0.999 [0.997, 1.001] | 0.998 [0.996, 1.001] at W = 8 (0.956 [0.954, 0.958] | 0.956 [0.954, 0.959]). Level with stock, not above it, as the record's Step 0 read.
- `sng_judy_4m` inserts: 0.991 [0.986, 0.996] | 0.990 [0.984, 0.997] at W = 1 (0.963 [0.958, 0.969] | 0.962 [0.957, 0.968]) and 1.022 [1.021, 1.023] | 1.022 [1.021, 1.023] at W = 8 (0.987 [0.977, 0.990] | 0.990 [0.988, 0.991]).
- Find rate G/M: 1.086 to 1.095 at 1 Ki, 1.105 to 1.120 at 256 Ki and 1.086 to 1.151 at 4 Mi over the four worker counts, every lower end above 1.0 (lowest 1.019, at 4 Mi W = 1).
- The hashjudy gets G/M have both upper ends below 1.0 at three of four cells (0.989 [0.983, 0.992] | 0.989 [0.983, 0.992] on `default` at W = 1), inside L2. The 1 Ki delete rate G/M has both upper ends below 1.0 at W = 4 (0.992 [0.987, 0.998] | 0.993 [0.989, 0.998]).

**Not run.** The record's gated runs on a CI-green head, the second host, the `compare` pairings and the OQGraph colour-map tape; forms 3 and 4 on wall clock. The verdict was FAIL before them.

**What this leaves.** The hint moves the cells Step 0 predicted on lookups and does not move the 4 Mi deletes, whose transfer from the lookup saving the record marked unmeasured. A further attempt needs a new pre-registration that states its instruction bound for the ordinary-tree arms before any data.

## Re-measure: #1864's `BranchU` demotion from the floor count's masks ([#1679](https://github.com/orieg/expanse/issues/1679))

**A confirmation run on wall clock for a change that has already merged. It is not a pre-registered record.** [#1864](https://github.com/orieg/expanse/pull/1864) (`ae81e5b60`) builds a drained `BranchU`'s `BranchB` from the slot masks the floor count already produced, instead of reading the 256 slots a second time. It lowers `map_remove_revgen` `gen_4m` by 1.072% in instructions (its PR's local replica). The PR withheld the delete cells above pending this run. It predicted a delete-rate ratio near 1 / (1 − 0.0107) = 1.011 *(derived)* if cycles followed instructions, and said two runs might not separate it.

**Design.** It repeats the removal-walk records' instrument with no new protocol:
- `run.sh <run> ref increment` (`scripts/diag_increment.py`): every cell of METHODOLOGY.md §5, two runs of 12 rounds, one process per arm per cell per round.
- Arms:
  - G: the merge commit `ae81e5b60`.
  - M: its parent `216213389`.
  - S: stock.
- G and M are built by `scripts/build_layout_lib.sh` with `-C llvm-args=-align-all-functions=6` and `EXPANSE_LINK_HOT_LAYOUT=1`, as both Expanse arms of the root-hint diagnostic above were.
- The analysis is `scripts/diag_increment_analyze.py --l1-separated --short-window=round`. The four 4 Mi delete cells are passed as `--target` only so that it prints them. No target or bound was registered before the runs.

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, governor `powersave` as found, rustc 1.98.1, harness `efc59aed2`; G `ae81e5b60` (libexpanse sha256 `b50ea60e…`), M `216213389` (`0c6e2ec7…`), S `76f121a8…`, stress-ng `490c0595…`; artifacts `results/diagnostic_increment_branchu_masks_1864_ref_run{1,2}.json`) (workloads: every cell of METHODOLOGY.md §5)

**Hygiene.**
- **Builds.** Run under the bench lock, 15:55:50–15:57:42 UTC on 2026-12-03, from commit-pinned `git archive` exports.
- **Runs.** Run 1 ran 16:36:26–16:46:26 UTC and run 2 16:46:26–16:57:40, each under the bench lock and between two of the host's hourly syncs, so neither spans one. Each had 720 processes, none discarded. Max load1 was 4.82 and 5.07, against a void limit of 12. No process needed the round window.
- **Logins.** No login was made to the host from the launch at 16:19 UTC to the end of run 2. The launching session stayed connected and idle.
- **Other benchmarks.** No bench workflow run was queued or in progress. The same session's two `compare` runs ([`docs/BENCHMARKING.md`](../../BENCHMARKING.md#vs-stdlib--3rd-party-collections), #1686) ran before these, 16:19–16:36, under the same lock.

**The 4 Mi delete rate (workload: `sng_judy_4m`).** `judy-delete-operations-per-sec`, BCa 95%, run 1 | run 2:

| W | G/M | G/S | M/S |
|---|---|---|---|
| 1 | 1.004 [0.996, 1.011] \| 1.000 [0.994, 1.006] | 0.985 [0.978, 0.989] \| 0.986 [0.981, 0.989] | 0.981 [0.975, 0.987] \| 0.986 [0.981, 0.991] |
| 2 | 0.999 [0.995, 1.005] \| 0.999 [0.991, 1.006] | 0.995 [0.992, 0.999] \| 0.989 [0.981, 0.994] | 0.996 [0.992, 1.000] \| 0.990 [0.985, 0.995] |
| 4 | 0.996 [0.991, 1.001] \| 0.992 [0.987, 0.998] | 1.029 [1.024, 1.034] \| 1.031 [1.025, 1.037] | 1.034 [1.028, 1.038] \| 1.039 [1.033, 1.043] |
| 8 | 0.997 [0.996, 0.999] \| 0.996 [0.993, 0.998] | 1.028 [1.026, 1.030] \| 1.027 [1.024, 1.028] | 1.031 [1.029, 1.032] \| 1.031 [1.030, 1.033] |

**Reading.**
- **The predicted gain did not show.** G/M reads 0.992 to 1.004, and no lower end is above 1.0.
  - **W = 1 and 2.** Every interval contains 1. The two runs do not separate the change from its base, so these W read BOUNDARY_RESULT.
  - **W = 8.** The upper end is below 1 in both runs (0.997 and 0.996), so G is slower than M there by 0.3–0.4%.
  - **W = 4.** The upper end is below 1 in run 2 only.
  - **Cause unknown.** Why the rate does not follow the 1.07% instruction fall is unmeasured. The PR's simulated cache showed no fall in lines. Whether the layout script's fixed offsets interact with the changed sizes of the removal walks and of `downgrade_u_to_b` is also unmeasured.
- **#1679's criterion is NOT MET on this host.** It asks for the delete rate's lower end at or above 1.0 against stock, in both runs, at every cell and W.
  - At 4 Mi, G/S lies below stock at W = 1 and W = 2 in both runs, and above it at W = 4 and W = 8.
  - At 1 Ki and 256 Ki, G/S is above stock at every W in both runs: 1.094–1.103 and 1.219–1.301, with lowest lower ends 1.081 and 1.188.
  - The second host was not run.
- **Every other primary cell-metric.** Over the 52 primary cell-metrics, the lowest G/M upper end is 0.9976. Only one has its upper end below 1 in both runs: the 4 Mi delete rate at W = 8, above. Two have both lower ends above 1: the 1 Ki delete rate at W = 1 (1.007 and 1.003) and the 256 Ki delete rate at W = 4 (1.008 and 1.006).

**Against the published figures.** The N/S table in [the #1679 criterion on main](#the-1679-criterion-on-main) measured a default build at `5f4892932`: 0.927–0.962 at 4 Mi. This record measures hot-layout builds two sessions and several engine changes later, so the two are not a paired comparison (docs/BENCHMARKING.md rule 18), and no move between them is claimed. The default build's delete cells at the current engine are still pending re-measurement under [#1679](https://github.com/orieg/expanse/issues/1679).

## Record: a `BranchU` slot bound in the parent edge, rejected ([#1679](https://github.com/orieg/expanse/issues/1679))

**A pre-registered record (METHODOLOGY.md §14). Verdict: FAIL. The change is not landed.** [#1883](https://github.com/orieg/expanse/pull/1883) kept a lower bound on a level-6-or-below `BranchU`'s non-null slots in the parent edge's spare aux byte, so a plain-tree removal could skip the branch's header line. On Callgrind it met P1 and P3: `map_remove_revgen` fell 0.15% (`gen_1k`), 0.53% (`gen_256k`) and 0.53% (`gen_4m`) in instructions, and no arm of 319 regressed (the PR's `instruction-counts` job at `4e5f65b62`). On wall clock it failed T1 and T2: every `sng_judy_*` delete cell is slower than its merge base, in both runs.

**Design.** As §14 fixed it: `run.sh <run> ref increment`, every cell of METHODOLOGY.md §5, two runs of 12 rounds. Arms G `4e5f65b62` (the PR head), M `ebcdbbd9f` (its merge base) and S (stock). G and M were built by `scripts/build_layout_lib.sh` with `-C llvm-args=-align-all-functions=6` and `EXPANSE_LINK_HOT_LAYOUT=1`, as in the #1864 re-measure below. Analysis: `scripts/diag_increment_analyze.py --l1-separated --short-window=round` with the four 4 Mi delete cells as `--target`.

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, governor `powersave` as found, rustc 1.98.1, harness `4e5f65b62`; G `4e5f65b62` (libexpanse sha256 `906bae88…`), M `ebcdbbd9f` (`2c0baa0c…`), S `76f121a8…`, stress-ng `490c0595…`; artifacts `results/diagnostic_increment_edge_bound_1883_ref_run{1,2}.json`) (workloads: every cell of METHODOLOGY.md §5)

**Hygiene.**
- **Builds.** Run under the bench lock, 08:03–08:04 UTC on 2026-12-04, from commit-pinned `git archive` exports.
- **Runs.** Run 1 ran 08:19–08:29 UTC and run 2 08:29–08:40, under the bench lock and between two of the host's hourly syncs. Each had 720 processes, none failed or discarded. Max load1 was 4.40 and 4.71, against a void limit of 12. No load window read foreign CPU time.
- **Logins and other benchmarks.** No login was made to the host from the launch to the end of run 2; the launching session stayed connected and idle. No bench workflow run was queued or in progress.

**The delete rate.** `judy-delete-operations-per-sec`, BCa 95%, run 1 | run 2:

| 1k | 1 | 0.941 [0.938, 0.945] \| 0.945 [0.942, 0.947] | 1.031 [1.028, 1.034] \| 1.032 [1.030, 1.035] | 1.095 [1.092, 1.098] \| 1.093 [1.090, 1.095] |
| 1k | 2 | 0.942 [0.936, 0.947] \| 0.944 [0.939, 0.949] | 1.032 [1.025, 1.038] \| 1.035 [1.029, 1.040] | 1.096 [1.090, 1.102] \| 1.096 [1.091, 1.102] |
| 1k | 4 | 0.943 [0.937, 0.949] \| 0.944 [0.940, 0.949] | 1.025 [1.020, 1.032] \| 1.032 [1.028, 1.037] | 1.088 [1.082, 1.095] \| 1.093 [1.087, 1.099] |
| 1k | 8 | 0.931 [0.889, 0.942] \| 0.943 [0.942, 0.943] | 1.024 [0.978, 1.036] \| 1.035 [1.034, 1.036] | 1.100 [1.098, 1.101] \| 1.098 [1.097, 1.099] |
| 256k | 1 | 0.971 [0.950, 0.996] \| 0.959 [0.930, 0.992] | 1.213 [1.194, 1.230] \| 1.219 [1.190, 1.248] | 1.248 [1.219, 1.275] \| 1.271 [1.234, 1.300] |
| 256k | 2 | 0.973 [0.957, 0.988] \| 0.963 [0.952, 0.974] | 1.223 [1.213, 1.235] \| 1.228 [1.215, 1.240] | 1.257 [1.239, 1.276] \| 1.275 [1.262, 1.288] |
| 256k | 4 | 0.982 [0.966, 1.039] \| 0.966 [0.962, 0.971] | 1.236 [1.229, 1.243] \| 1.244 [1.238, 1.251] | 1.259 [1.192, 1.280] \| 1.288 [1.281, 1.295] |
| 256k | 8 | 0.963 [0.961, 0.965] \| 0.964 [0.963, 0.966] | 1.248 [1.245, 1.250] \| 1.248 [1.246, 1.249] | 1.295 [1.293, 1.298] \| 1.294 [1.292, 1.295] |
| 4m | 1 | 0.984 [0.976, 0.990] \| 0.988 [0.981, 0.996] | 0.979 [0.973, 0.985] \| 0.980 [0.976, 0.986] | 0.996 [0.991, 1.002] \| 0.992 [0.986, 0.998] |
| 4m | 2 | 0.986 [0.979, 0.995] \| 0.986 [0.979, 0.993] | 0.987 [0.982, 0.995] \| 0.982 [0.977, 0.989] | 1.001 [0.996, 1.009] \| 0.996 [0.991, 1.003] |
| 4m | 4 | 0.987 [0.981, 0.993] \| 0.989 [0.983, 0.994] | 0.992 [0.986, 0.997] \| 0.988 [0.981, 0.994] | 1.005 [1.000, 1.011] \| 0.999 [0.993, 1.005] |
| 4m | 8 | 0.990 [0.989, 0.992] \| 0.989 [0.988, 0.991] | 1.025 [1.024, 1.027] \| 1.024 [1.023, 1.026] | 1.036 [1.034, 1.038] \| 1.035 [1.034, 1.037] |

**Reading against the pre-registration.**
- **T1 fails.** At 4 Mi, G/S has its upper end below 1.0 at W = 1 and W = 2 in both runs (0.979–0.987).
- **T2 fails.** Thirteen of the 52 primary cell-metrics have their G/M upper end below 1.0 in both runs: all twelve `sng_judy_*` delete cells, and `sng_sm_hashjudy_big` gets and puts at W = 4. The 1 Ki delete rate falls most, 5.5–6.9% against the merge base. No primary cell-metric has both G/M lower ends above 1.0.
- **Cause unknown.** The rate fell while instructions fell. Neither a counter nor a simulated cache was taken on G, so the cause is not attributed: code placement of the changed removal walks under the layout script's fixed offsets, the edge's aux-word store now carrying a dependency on the bound, and the count path's store are each unmeasured.
- **The merge base against stock.** At 4 Mi, M/S reads 0.992–1.005 at W = 1, 2 and 4, an interval containing 1.0 in five of six cells. These are not compared with the #1864 record's M/S (rule 18: two sessions, different bases).

**#1679's remaining 4 Mi delete gap stays open.** No engine change from this record is on main.

## Diagnostic: which loads miss on the 4 Mi deletes ([#1679](https://github.com/orieg/expanse/issues/1679))

**A diagnostic, not a pre-registered result.** Its reading rule decides whether one candidate is written, not whether anything lands. The candidate moves a `BranchB`'s `level` to its first cache line and removes `pop_counts`, so that a visit to a digit below `0x60` reads one line, not two. Before it is written, this asks whether the loads that candidate removes are the ones missing L1D on the reference host.

**Why a sample, and not the cache simulator.** Callgrind's cache simulator, with this host's geometry and current main (`20609fded`), gives 6.73 simulated L1D read misses per delete on `del_4m` against stock's 3.03. Of these, 3.00 are a `BranchB`'s two header lines: the bitmap word on line 0 and `level` at `+0x74` on line 1 (measured; per-load rows not committed). That model has no prefetcher. On the hardware, with every process in the low-miss state, N takes 3.25–3.49 L1D-miss loads per delete against stock's 2.24–2.29 ([the repeated-phase result](#repeated-phase-result-reference-host)). The simulator cannot say which loads carry that hardware excess. A precise sample of the miss event, by instruction address, can.

**Design, fixed before the run** (`scripts/diag_pebs_loads.sh`):
- **Arms.** N, the merge base of #1883 (`ebcdbbd9f`, sha256 `2c0baa0c…`, the hot-layout build of [the slot-bound record](#record-a-branchu-slot-bound-in-the-parent-edge-rejected-1679)); S, stock (`76f121a8…`), for its per-delete totals only. No sampled address in S is resolved, read or classified.
- **Shape.** `phase_probe del_4m 4`: four build-then-delete passes in one process, each delete pass bracketed by the probe's perf control, so only the deletes are sampled.
- **Events.** `perf record -c 1009` with `cpu_core/mem_load_retired.l1_miss/upp` and `cpu_core/mem_load_retired.fb_hit/upp`, user mode only.
- **Processes.** 18 in the fixed order N, N, S repeated six times (12 N, 6 S), each pinned with `taskset` to one P-core of `0,2,…,14` in turn. One run, under the host bench lock, launched between the host's hourly sync and the next.
- **Symbols.** A second build of `ebcdbbd9f` with the same flags and line tables (`CARGO_PROFILE_RELEASE_DEBUG=2`) resolves N's sampled addresses to source lines. It is used only if its `.text` section is byte-identical to the measured file's; otherwise addresses are resolved by function symbol and offset against the measured file's disassembly.
- **Passes.** Within a process, the four delete passes are separated by the gaps between sample timestamps (each pass is followed by a rebuild with no sampling). Pass 0 is read apart from passes 1–3.

**Classes.** Each sampled N address is put in one class by its source line and instruction: `BranchB` line 1 (the `level` load, and the `pop_counts` read and write on a child-null delete); `BranchB` bitmap word (line 0); the child `Edge` tag read on descent; the `BranchU` full slot scan (`branch_u_slot_masks`); the `BranchU` live-count word; the subarray copy (`memcpy`); the allocator (glibc and Expanse's freelist); other.

**Reading rule.** `R` is N's sampled L1D misses on the `BranchB` line-1 loads per delete (samples × 1,009 / 4,194,304), on passes 1–3, per process.
1. **Treatment check.** Every process exits 0 and every pass yields samples. At least 95% of N's `l1_miss` samples resolve to a load instruction. Otherwise the sample is skewed and nothing below is read.
2. **Go.** If the median `R` over N's 12 processes is at least 0.50, the candidate removes at least half a miss per delete on the hardware, about half of the low-state excess over stock. It is then written and pre-registered on its own.
3. **Stop.** If the median `R` is below 0.25, the line-1 loads are not where the hardware misses, and the candidate is not written. The classes that do carry the excess are reported.
4. **Between.** Reported as found, with no reading, and the next step goes to the owner.
- Reported, not read: every class's misses per delete on pass 0 and on passes 1–3; the `fb_hit` samples per class (a miss already in flight); N's and S's total `l1_miss` per delete.

**Expected** (projected): not predicted. The simulator's 1.50 line-1 misses per delete is an upper bound with no prefetcher.

**Amended after run 1, before run 2.** Run 1 (21:20 UTC on 2026-12-04) recorded load averages only, with no busy-CPU window per process, so its artifact cannot meet §8.17 (`scripts/check_bench_provenance.py`). Its S arm also loaded a different stock build (`0423c1bb…`, the login's `~/.local`) instead of the comparison's `76f121a8…`. The driver is now `scripts/diag_pebs_loads.py`, which records one load window per process with `bench_provenance` and takes the stock directory as given. Run 2 uses the comparison's stock file and is the run of record; run 1's reading is reported beside it and not committed as an artifact. Nothing in the classes, the reading rule or its thresholds changed, and run 1's verdict was known when this was written.

### Load-sample result (reference host)

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, governor `powersave` as found, perf 6.8.12, harness `95c3b66c8`, N `ebcdbbd9f` (sha256 `2c0baa0c…`), S stock (`76f121a8…`), probe `e3d6df94…`; artifact `results/diagnostic_pebs_loads_ref.json`, read by `scripts/diag_pebs_loads_analyze.py`) (workload: phase_del_4m)

**Hygiene, run 2 (the run of record).** 22:19:28–22:19:51 UTC on 2026-12-04, under the bench lock, after a pre-launch check (no bench workflow running, no rsync, no containers, load1 0.01). An earlier launch in the same slot stopped in its hashing step before any process ran (a `sha256sum` option the host's coreutils lacks); the fix is in the driver. 18 processes, each exited 0 with four delete passes; max load1 0.35. One cell carries a foreign load: the window of `S_0_2` reads 0.79 core-equivalents of foreign busy CPU and the next, `N_1_3`, 0.26; every other cell reads 0.02 or less. S enters no rule. Without `N_1_3` the median `R` is 0.628, unchanged.

**Rule 1, treatment check: PASS** in both runs. In run 1, 99.98% of N's `l1_miss` samples in Expanse resolve to an instruction with a memory operand (421,076 of 421,166 on passes 1–3), and 99.86% of those in libc (80,922 of 81,038, all passes). Run 2 resolves the same addresses.

**Symbols.** The line-table build of `ebcdbbd9f` did not produce a byte-identical `.text`, so, as the design fixed, N's addresses were resolved by function symbol and offset against N's own disassembly, and libc's by file offset. libc has no local symbols, so its samples form one class.

**Rule 2: GO.** `R`, N's L1D misses per delete on the `BranchB` line-1 loads on passes 1–3, has a median of **0.628** over N's 12 processes in run 2 (range 0.608–0.638), above the 0.50 the rule sets. Run 1, not admissible as an artifact (the amendment above), read 0.630 (0.613–0.645). Every sampled line-1 miss is on one instruction, the `level` load (`movzbl 0x74(%r14)`). No `pop_counts` load is sampled as a miss: on a child-null delete the line is already present by then.

**Per delete, N, by class, run 2** (samples × 1,009 / 4,194,304, mean over the 12 processes):

| Class | `l1_miss` pass 0 | `l1_miss` passes 1–3 | `fb_hit` passes 1–3 |
|---|---|---|---|
| child `Edge` tag and pointer | 1.082 | 1.075 | 1.344 |
| `BranchB` line 1 (`level`) | 0.635 | 0.623 | 0.000 |
| other | 0.552 | 0.538 | 1.094 |
| libc (allocator and copies) | 0.409 | 0.410 | 0.379 |
| `BranchB` bitmap word | 0.289 | 0.294 | 0.402 |
| `BranchU` live-count word | 0.208 | 0.185 | 0.001 |
| `BranchU` slot scan | 0.077 | 0.078 | 0.668 |
| inline subarray copy | 0.012 | 0.007 | 0.017 |

- **Other** is mostly the `BranchB` subarray-pointer load (`add 0x20(%r14,%rbx,8)`, 0.273 per delete): a subexpanse of four or more, whose pointer is on line 1. The candidate keeps subexpanses 3–7 on line 1, so it does not remove these.
- **The `level` load is never a fill-buffer hit** (0.0001 per delete), so no earlier request has that line in flight when it issues. This fits the bitmap word's address depending on the loaded `level`. It is an association, not a measured latency.
- **N's total** is about 3.20 `l1_miss` per delete on passes 1–3. S, the comparison's stock file, reads 2.12–2.19 per pass after the first in five of six processes (one pass reads 3.10; pass 0: 2.23–2.77). The `level` load alone is a little over half of the difference. That share is reported, not read.

**Where this leaves the candidate.** The rule sends it on: it is written and pre-registered on its own, with gates fixed before any measurement. The sample bounds what it can remove on the hardware at about 0.62 misses per delete, the `level` load, and not the simulator's 1.50.

## Diagnostic: which loads miss on the 4 Mi inserts ([#1892](https://github.com/orieg/expanse/issues/1892))

**A diagnostic, not a pre-registered result.** There is no candidate for the 4 Mi insert gap. This sample names the loads that carry N's L1D misses on the inserts, so that a candidate can be written against them. Its reading rule decides only whether a candidate is written. A candidate is then pre-registered on its own, with gates fixed before any measurement.

**Why this shape and these passes.** stress-ng repeats its insert, find and delete phases in one process, so its insert cells run on an allocator that has already been used. The repeated-phase diagnostic shows that N's first insert pass in a process is bimodal: 2.46–5.22 L1D-miss loads per insert, with the high state where `l1d.hwpf_miss` reads 0. Its later passes sit at 2.57 and 2.55 per insert against stock's 1.87 and 1.86 ([the repeated-phase result](#repeated-phase-result-reference-host)). Passes 1–3 are therefore the passes this sample reads, and pass 0 is reported apart.

The C1′ screen cut simulated misses from 5.32 to 3.95 per insert, mostly on the `BranchB` bitmap word (1.50 → 0), with the `level` load at 1.50 and 1.40 ([its result](../../BENCHMARKING.md#result-a-branchb-without-pop_counts-the-deterministic-screens-1679)). That model has no prefetcher, so it cannot say which loads miss on the hardware.

**Design, fixed before the run** (`scripts/diag_pebs_loads.py <out> <n_lib> <s_lib> <probe> judy_4m`; read with `PEBS_PASSES=4 scripts/diag_pebs_loads_analyze.py`):
- **Arms.**
  - N: main at `5a1309d40`, built by `scripts/build_layout_lib.sh` with no flag, as the 4 Mi diagnostics build main. Its sha256 is recorded when it is built, before the run.
  - S: stock, the comparison's `76f121a8…`, used for per-insert totals only. No sampled S address is resolved, read or classified.
- **Shape.** `phase_probe judy_4m 4`: four insert passes of `gen_index(i)` for `i` below 4,194,304 in one process. Each pass is bracketed by the probe's perf control. The array is freed between passes, outside the bracket. `SNG_LAYOUT` and `SNG_SELFCOUNT` are unset.
- **Events, processes and symbols.** As in [the delete sample](#diagnostic-which-loads-miss-on-the-4-mi-deletes-1679):
  - `perf record -c 1009` on `cpu_core/mem_load_retired.l1_miss/upp` and `cpu_core/mem_load_retired.fb_hit/upp`;
  - 18 processes in the order N, N, S repeated six times, each pinned to one P-core of `0,2,…,14` in turn, with one load window each;
  - one run under the host bench lock, between the host's hourly sync and the next;
  - N's addresses resolved by function symbol and offset against N's own disassembly, unless a line-table build of the same commit has a byte-identical `.text`.
- **Passes.** Between insert passes the probe only frees the array, a shorter pause than the delete shape's rebuild, so the fixed 50 ms gap split is not used. With `PEBS_PASSES=4`, each process's samples are split at their three largest timestamp gaps. Each of those gaps must be at least 10× that process's median sample interval, or the analysis stops.

**Classes.** Each sampled N address goes in one class by its instruction and function:
- `BranchB` line 1 (the `level` load, and the subexpanse count and pointer reads on line 1);
- `BranchB` bitmap word;
- the child `Edge` tag and pointer read on descent;
- the `BranchU` slot scan;
- the `BranchU` live-count word;
- the leaf's key search and shift (`leaf_keys`);
- the value slot written after the insert (`value_slot`);
- the subarray copy (`memcpy`);
- the allocator;
- other.

libc has no local symbols, so its samples form one class, as in the delete sample.

**Reading rule.** For each class, `c` is the median over N's 12 processes of that class's `l1_miss` per insert on passes 1–3 (samples × 1,009 / 4,194,304 / 3).
1. **Treatment check.** Every process exits 0 and splits into four passes, and every pass yields samples. At least 95% of N's `l1_miss` samples resolve to an instruction with a memory operand. Otherwise nothing below is read.
2. **Named.** A class with `c` ≥ 0.25 is named. On these passes N's excess over stock is about 0.7 L1D misses per insert, from the repeated-phase means, so 0.25 is about a third of it. A candidate may be written against a named class and pre-registered on its own.
3. **None named.** If no class reaches 0.25, the misses are spread over several loads. No candidate is written, and the classes are reported.
4. If `BranchB` line 1 is named, the result is recorded beside [the delete sample](#load-sample-result-reference-host): the same load would then carry misses on both 4 Mi phases. That changes no gate of a future candidate by itself.
- **Reported, not read:**
  - every class's `l1_miss` and `fb_hit` per insert on pass 0 and on passes 1–3;
  - N's and S's total `l1_miss` per insert per pass;
  - how many N processes read above 4.5 L1D-miss loads per insert on pass 0, the first-pass high state.

**Expected** (projected): not predicted.

### Insert load-sample result (reference host)

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, governor `powersave` as found, perf 6.8.12, harness `9f51a0b68`, N `5a1309d40` (sha256 `067d41e0…`), S stock (`76f121a8…`), probe `01d29c8e…`; artifact `results/diagnostic_pebs_insert_loads_ref.json`, read by `PEBS_PASSES=4 scripts/diag_pebs_loads_analyze.py`) (workload: phase_judy_4m)

**Hygiene.** 17:19:34–17:19:46 UTC on 2026-12-05, under the bench lock, after a pre-launch check (no bench workflow running, no rsync, no containers, load1 0.02). 18 processes, each exited 0; max load1 0.17, and no cell's window reads more than 0.01 core-equivalents of foreign busy CPU. An earlier launch at 17:19:06 stopped at its third process, the first S: the probe had been linked against N's library and so needed `libexpanse.so.1`, which the stock directory does not have. It was relinked against the stock file's `libJudy.so.1`, as the delete sample's probe was, and launched again in the same slot. The stopped launch wrote no artifact and is not read.

**Rule 1, treatment check: PASS.** Every process splits into four passes at its three largest gaps, each at least 10× its median sample interval, and every pass yields samples (10,265–10,970 `l1_miss` samples per N pass). 99.98% of N's `l1_miss` samples in Expanse resolve to an instruction with a memory operand (340,633 of 340,685 on passes 1–3), and 99.62% of those in libc (47,527 of 47,707, all passes).

**Symbols.** No line-table build was made, so, as the design fixed, N's addresses were resolved by function symbol and offset against N's own disassembly. libc's samples form one class. The sampled misses sit in the inlined insert walk (`map_insert_with_path_flat`), dispatched on the child `Edge`'s tag byte; the jump table sends tag 3, `BranchB`, to the block that loads `level`.

**Rule 2: two classes named.** The median over N's 12 processes of each class's `l1_miss` per insert on passes 1–3:

| Class | median, passes 1–3 | named (≥ 0.25) |
|---|---|---|
| child `Edge` tag and pointer | 1.173 | yes |
| `BranchB` line 1 (`level`) | 0.863 | yes |
| allocator and libc | 0.243 | no |
| subarray copy | 0.089 | no |
| other | 0.056 | no |
| leaf key search | 0.050 | no |
| `BranchB` bitmap word | 0.036 | no |
| `BranchU` slot scan, `BranchU` live count, value slot | 0.000 | no |

The allocator and libc class is 0.007 under the floor and is not named; the floor is not moved.

**Rule 4.** `BranchB` line 1 is named, so this is recorded beside [the delete sample](#load-sample-result-reference-host): the same instruction, the `level` load at offset `0x74`, carries 0.863 L1D misses per insert here and 0.628 per delete there. By the rule it changes no gate of a future candidate.

**Per insert, N, by class** (samples × 1,009 / 4,194,304, mean over the 12 processes):

| Class | `l1_miss` pass 0 | `l1_miss` passes 1–3 | `fb_hit` passes 1–3 |
|---|---|---|---|
| child `Edge` tag and pointer | 1.167 | 1.175 | 1.164 |
| `BranchB` line 1 (`level`) | 0.897 | 0.863 | 0.000 |
| allocator and libc | 0.256 | 0.242 | 0.144 |
| subarray copy | 0.077 | 0.090 | 0.274 |
| other | 0.063 | 0.058 | 0.241 |
| leaf key search | 0.061 | 0.050 | 0.017 |
| `BranchB` bitmap word | 0.036 | 0.035 | 0.043 |

- **The child `Edge` class** is the tag byte read that dispatches each level (`movzbl 0xf(%rbp)`, 0.708 per insert), the pointer word read when the tag is `BranchB` (`mov 0x0(%rbp)`, 0.339) and the pointer word read when it is `BranchU` (0.094).
- **The `level` load is never a fill-buffer hit**, as on the deletes. The `BranchB` bitmap word, the simulator's largest insert miss (1.50 per insert), misses 0.035 per insert on the hardware.
- **Classified by hand from the disassembly**: the subarray copy is the copy loop in `upgrade_b_to_u`; the `BranchB` subarray-pointer load (`add 0x20(%r15,%r13,8)`, 0.035 per insert) is left in other, because its address does not say whether the subexpanse's pointer is on line 0 or line 1. Moving it into `BranchB` line 1 changes no named class. The class map is in the artifact.
- **Totals.** N reads 2.47–2.55 `l1_miss` per insert on passes 1–3 (mean 2.51), S 1.73–1.84 (mean 1.78): a difference of about 0.73 per insert, as the repeated-phase means gave. S's addresses are not classified, so no class's share of that difference is measured.
- **Pass 0.** N reads 2.53–2.64 per insert on its first pass; none of the 12 processes reads above 4.5, so the first-pass high state did not occur in this run. S reads 1.97–2.03.

**Where this leaves the insert gap.** A candidate may be written against either named class and pre-registered on its own. The rule does not choose between them, and neither class's share of the 0.73 excess is measured.

## Diagnostic: the 4 Mi insert loads ranked by latency ([#1892](https://github.com/orieg/expanse/issues/1892))

**A diagnostic, not a pre-registered result.** [The insert load sample](#insert-load-sample-result-reference-host) named two classes, the child `Edge` read (1.173 `l1_miss` per insert) and the `BranchB` `level` load (0.863), and its rule did not choose between them. A miss count does not say what a miss costs: a load served from L2 and one served from memory count the same. This sample records each sampled load's latency and data source, so the two classes can be compared by the cycles their loads wait.

**The gap this targets, restated.** #1892 quotes 0.87–0.89× stock on the 4 Mi inserts. Those rows measure `6ec29a656` and are superseded for the `sng_judy_*` cells. On main at `5f4892932` the insert rate N/S reads 0.951–0.966 at W = 1, 2 and 4 and 0.992–0.993 at W = 8, every upper bound below 1 (workload: sng_judy_4m; `results/diagnostic_delete_main_ref_run{1,2}.json`). In the phase probe, passes 1–3 take 1.007–1.010× stock's cycles per insert on `c386578f8` ([the repeated-phase result](#repeated-phase-result-reference-host)). Neither figure has been re-measured on main since.

**What is already bounded.** [#1740's increment](#rejected-increment-a-branchbs-level-on-its-first-cache-line) moved `level` onto the node's first line. On this probe's keys every `BranchB` visited is at level 3 and uses digits 0–63, whose subarray pointers are on line 0, so that increment took the `level` read off line 1 on every insert visit. Against its base, the 4 Mi insert rate read 1.020–1.032× on the reference host and 0.998–1.008× on the second host (workload: sng_judy_4m). That is the measured effect of removing the `level` read from line 1 on these inserts. This sample does not re-measure it.

**Branches are not sampled.** On the hardware N mispredicts 0.174 branches per insert against stock's 0.149–0.151 (`br_misp_retired.all_branches`, [the attribution result](#attribution-result); workload: phase_judy_4m), about 0.02 more per insert. Callgrind's simulated conditional mispredicts, 1.786 against 0.440 per insert (workload: phase_judy_4m), do not reproduce on the hardware and are not used.

**Design, fixed before the run, and amended before it ran (below)** (`scripts/diag_pebs_loads.py` with a latency mode; read with `PEBS_PASSES=4` by `scripts/diag_pebs_loads_analyze.py` with a latency mode; both changes land and are committed before the run):
- **Arms.** N, main at the merge commit of this design, built by `scripts/build_layout_lib.sh` with no flag, its sha256 recorded before the run. S, stock `76f121a8…`, for per-insert totals only. No sampled S address is resolved, read or classified.
- **Shape.** `phase_probe judy_4m 4`, as in the insert load sample. Passes 1–3 are read and pass 0 is reported apart.
- **Event.** The load-latency event that `perf mem record -t load --ldlat 8 -U` selects on the `cpu_core` PMU, period 1,009, with the probe's perf control, so only the four passes are sampled. Each sample carries the instruction address, the data address, the load's latency (perf's `weight`) and its data source. A load is sampled only when its latency exceeds 8 core cycles, so ordinary L1D hits are left out.
- **Preflight**, on one N process before anything is read: the recording's event list (`perf evlist -v`) must show the `cpu_core` load-latency event at period 1,009 and threshold 8, with the weight and data-source sample fields. Otherwise the run stops. The resolved event string is recorded in the artifact.
- **Processes.** 18, in the order N, N, S repeated six times, each pinned to one P-core of `0,2,…,14` in turn, with one load window each. One run under the host bench lock, between the host's hourly sync and the next.
- **Symbols and classes.** N's addresses resolved by function symbol and offset against N's own disassembly, into the insert load sample's classes.

**Per class**, over N's 12 processes on passes 1–3:
- `L`: the median of the class's summed `weight` × 1,009 / (4,194,304 × 3), the sampled load latency in cycles per insert. It is not the cycles the core loses: loads that wait at the same time each count their whole latency.
- the class's samples by data source: L1D, fill buffer, L2, L3, and beyond L3;
- the median latency of the class's samples.

**Reading rule.**
1. **Treatment check.** The preflight passes, every process exits 0 and splits into four passes, and every pass yields samples. At least 95% of N's samples in Expanse carry a non-zero weight and a data source other than unknown, and `perf report --stats` shows no throttle or lost-sample records. Otherwise nothing below is read.
2. **Choice.** If one of the two named classes has `L` at least 1.5× the other's, it is the class a candidate is written against. Otherwise this sample does not choose. 1.5 is a margin, not a measured spread; it is fixed here and not moved.
3. **The `level` load and #1740.** If at least 80% of the `BranchB` line 1 class's samples come from L2, that is recorded beside #1740's result as the source of the misses it removed. It changes no gate.
- **Reported, not read:** every class's `L`, data sources and median latency on pass 0 and on passes 1–3; N's and S's total `L` per insert per pass, and its difference.

**Expected** (projected): not predicted.

**Amendment, before the run.** A format check on the reference host, recording a Python sort with no Expanse or stock process, found three premises of the design above false. The design is amended here, before any process of the sample has run, and the text above is left as written.
- **Threshold.** `perf mem record --ldlat 8` programs a threshold of 11, not 8: the `cpu_core` `mem-loads` alias carries `ldlat=3` and perf ORs the requested value into it (`config1` read `0xb`; `--ldlat 30` read `0x1f`). The sample records the raw event `cpu_core/event=0xcd,umask=0x1,ldlat=8/`, grouped behind `cpu_core/mem-loads-aux/` as perf mem groups it, with `-W -d`, which programs `config1 0x8`.
- **User mode.** `perf mem record -U` left the load events counting in the kernel: kernel addresses were sampled and the event list showed no `exclude_kernel`. The raw event carries `:u`, and the preflight now also requires `exclude_kernel: 1`.
- **What `weight` is.** The threshold filters on the instruction latency, which perf reports as `ins_lat`: all 260 samples had `ins_lat` of at least 9. `weight` is the cache latency, a different value: 193 of the 260 were below 8 and 72 were 0, most of them L1 hits. Ordinary L1 hits are therefore not excluded by the threshold, and a treatment check on non-zero `weight` would fail on samples that are valid.

The reading changes as follows:
- `L` is computed from `ins_lat`, the latency the threshold measured; the same sum over `weight` is reported beside it as `L_weight`.
- The treatment check's 95% floor applies to samples with `ins_lat` above 0 and a known data source.
- The choice needs one class's `L` at least 1.5× the other's, and that class's `L_weight` higher as well. If the two measures disagree on which class leads, the sample does not choose.
- Data sources are read from the sample's `mem_lvl_num` field, or from its `mem_lvl` bits when that field is unset.
- The 80% L2 rule, the arms, the shape, the process order and the class map are unchanged.

### Latency sample result (reference host)

Artifact: `results/diagnostic_pebs_insert_latency_ref.json` (measured: reference host, 60890316). N is `067d41e0…`, byte-identical to the insert load sample's N, so its class map applies unchanged; S is `76f121a8…`; the probe is `01d29c8e…`. The preflight passed on the first N process (`config1 0x8`, period 1,009, `exclude_kernel: 1`, data source and weight sampled), all 18 processes exited 0 and split into four passes, and no foreign CPU load was recorded in any cell's window.

**The treatment check failed, and nothing past it is read.** Every process, N and S, logged 6–8 throttle records in `perf report --stats` (for example 8 among 7,383 records in `N_0_0`). Rule 1 requires none. The sample therefore makes no choice between the two named classes and records nothing beside #1740. The known-source share was 1.000 over 67,613 N samples in Expanse, so throttling was the only failed condition. The period of 1,009 was fixed by the design and is not changed after the run; a re-run at another period is a new design.

**Reported, not read** (passes 1–3, N's 12 processes, median sampled `ins_lat` cycles per insert):

| Class | `L` | `L_weight` | Samples | Main source |
|---|---|---|---|---|
| `edge_tag` (child `Edge` read) | 0.725 | 0.483 | 5,520 | L2 36%, fill buffer 33%, L1D 30% |
| `branchb_line1` (`level` load) | 0.143 | 0.123 | 1,211 | L2 97% |
| `allocator` | 0.746 | 0.241 | 5,893 | L1D 87% |
| `memcpy` | 0.245 | 0.221 | 833 | fill buffer 65% |
| `other` | 8.124 | 0.594 | 43,216 | L1D 99% |

The total sampled `L` per insert reads N 9.879–10.167 against S 8.365–8.470 on passes 1–3 (workload: phase_judy_4m). It is a sum of overlapping load latencies, not lost cycles, and the throttling applies to both arms.

**What the failed sample still shows, as a lead only.** `other` carries most of N's sampled latency, and it is not a class the insert load sample named: 23 of the 40 N addresses with the most `ins_lat` on passes 1–3 are stack reloads (`mov …(%rsp)`), adding to 5.434 of the 8.124 cycles per insert, almost all served from L1D. A miss count could not see them, because they hit. Why a stack reload served from L1D shows an instruction latency near 15 cycles is not measured here (hypothesis: a dependency on a recent store); the throttled sample cannot rank it, and stock's addresses are never resolved, so the two arms' stack traffic is not compared.

## Diagnostic: blocked loads and memory clears on the 4 Mi inserts ([#1892](https://github.com/orieg/expanse/issues/1892))

**A diagnostic, not a pre-registered result.** METHODOLOGY.md does not cover it, and nothing below changes a verdict above.

**Question.** [The latency sample](#latency-sample-result-reference-host) failed its treatment check. As a lead only, it showed stack reloads in N's `map_insert_with_path_flat` with high instruction latency (`ins_lat`) but almost no cache latency (`weight`). `ins_lat` runs from the load's dispatch to its completion, and `weight` covers only the cache access, so the reloads wait before they reach the cache. N's disassembly puts most of that latency at two sites: one reload at the top of the descent loop, after the child `Edge` tag load, and seven reloads in the `BranchB` new-child block, after its stores to the node. Is the wait a blocked load or a memory clear that stock's inserts do not pay? If it is, removing those reloads becomes a candidate. If not, the lead is closed. A second explanation is not excluded: the reloads may complete quickly and then wait behind an older miss, in which case they cost nothing. That explanation predicts no excess in these counters, so the lead is closed in that case too. Whole-program counts are compared, so no stock address is resolved.

**Design, fixed before the run** (`run.sh <run> ref phase_insert_blocks`, which runs `scripts/diag_phase_counters.py` with `SNG_PHASE_SET=insert_blocks`; `SNG_MAIN=60890316`):
- **Arms.** N is the latency sample's library, `067d41e0…`. S is stock, `76f121a8…`.
- **Shape.** `phase_probe judy_4m 4`, the latency sample's shape. The counters are enabled around all four passes, 16,777,216 inserts per process.
- **Groups**, each beside the fixed `cycles` and `instructions`, user mode on `cpu_core`:
  - `blk`: `ld_blocks.store_forward`, `ld_blocks.data_unknown`, `ld_blocks.no_sr`, `ld_blocks.address_alias`;
  - `clr`: `machine_clears.memory_ordering`, `machine_clears.disambiguation`, `int_misc.recovery_cycles`, `resource_stalls.sb`;
  - `exe`: `exe_activity.bound_on_loads`, `cycle_activity.stalls_l1d_miss`, `exe_activity.bound_on_stores`, `cycle_activity.stalls_total`;
  - `ls`: `mem_inst_retired.all_loads`, `mem_inst_retired.all_stores`.
- **Preflight, rounds, discard and void rules** as in the phase-counter design. Each event first counts alone and then in its group on one N process, and the run stops if an event counts alone but reads 0 in its group, or if any row runs below 100% of the time. There are 12 rounds per run, each round running every group on both arms in a shuffled order. Two runs, one after the other, under the bench lock.
- `scripts/diag_phase_counters_analyze.py` writes `results/diagnostic_insert_blocks_ref_run{1,2}.json`.

**Reading rule, N against S, over both runs.**
1. **Gap.** If N's `cycles` lower bound does not exceed 1 in both runs, the reading is NO GAP and the lead is closed. Otherwise let d be N's mean cycles per insert minus S's.
2. **Mechanisms.** A mechanism is named when one of its counters, in both runs, has an N/S lower bound above 1 and an excess of N over S per insert at least the bound below. A counter that reads 0 in every S process meets the ratio condition when N's mean is above 0.
   - STORE-FORWARD: `ld_blocks.store_forward` or `ld_blocks.data_unknown`, 0.02 per insert;
   - ALIAS: `ld_blocks.address_alias`, 0.02 per insert;
   - CLEAR: `machine_clears.memory_ordering` or `machine_clears.disambiguation`, 0.002 per insert;
   - STORE-BUFFER: `resource_stalls.sb`, an excess of at least 0.25 × d;
   - L1HIT-LOAD-BOUND: `exe_activity.bound_on_loads` minus `cycle_activity.stalls_l1d_miss`, read in the same processes. These are execution stalls while a load is outstanding and no L1D miss is. It is named when `exe_activity.bound_on_loads` has an N/S lower bound above 1 and N's excess of the difference over S is at least 0.25 × d. This covers a load held behind older stores without a block or clear being counted, which the other counters cannot see.
3. **Decision.** If any mechanism is named, the lead is kept, and a candidate that removes those reloads is written against it under its own pre-registration. Otherwise the lead is closed, and no spill-reduction candidate is written on this evidence.

The bounds are margins, fixed here and not moved; they are not measured costs. Reported, not read: every counter per insert with its N/S interval, the other counters' excesses and shares of d, and loads and stores per insert.

**Expected** (projected): not predicted.

**Amendment, before any measurement.** The first run stopped at its first `perf stat` call, before any process was counted: `ld_blocks.data_unknown` and `machine_clears.disambiguation` exist on this host only on the `cpu_atom` PMU (a `perf stat -e cpu_core/<event>/u true` check for each event of the design). The design above is left as written and amended here:
- `blk` is `ld_blocks.store_forward`, `ld_blocks.no_sr`, `ld_blocks.address_alias` and `machine_clears.count`. `clr` is `machine_clears.memory_ordering`, `int_misc.recovery_cycles`, `resource_stalls.sb` and `resource_stalls.scoreboard`. `exe` and `ls` are unchanged.
- STORE-FORWARD is read from `ld_blocks.store_forward` alone, and CLEAR from `machine_clears.memory_ordering` alone. A store whose data is not ready, or a disambiguation clear, is then not counted by its own event. L1HIT-LOAD-BOUND is the clause that can still see the first. `machine_clears.count` and `resource_stalls.scoreboard` are reported, not read.
- The bounds, arms, shape, rounds and every other rule are unchanged.

### Blocked-load and clear result (reference host)

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, perf 6.8.12, harness `5b9fac203`; artifacts `results/diagnostic_insert_blocks_ref_run{1,2}.json`) (workload: phase_judy_4m)

**Hygiene.** Run 1 ran 11:19–11:20 UTC and run 2 11:20–11:21, each under the bench lock, 96 processes each with none discarded. The worst foreign load over any process was 0.14 core-equivalents (run 1) and 0.02 (run 2); max load1 was 0.71 and 0.91 against a void limit of 12. N is `067d41e0…`, S `76f121a8…`, the probe `01d29c8e…`.

**Reading: KEPT, with STORE-FORWARD, CLEAR and L1HIT-LOAD-BOUND named.** N's cycles lower bound exceeds 1 in both runs, so the rule applies. d, N's extra cycles per insert, is 2.40 (run 1) and 3.18 (run 2).

| Counter (per insert) | N | S | N/S run 1 | N/S run 2 |
|---|---|---|---|---|
| `cycles` | 163.6 | 161.2 | 1.0149 [1.0123, 1.0181] | 1.0197 [1.0168, 1.0237] |
| `instructions` | 647.6 | 782.0 | 0.8281 (exact) | 0.8281 (exact) |
| `mem_inst_retired.all_loads` | 136.1 | 153.0 | 0.8898 (exact) | 0.8898 (exact) |
| `mem_inst_retired.all_stores` | 77.59 | 158.3 | 0.4900 (exact) | 0.4900 (exact) |
| `exe_activity.bound_on_loads` | 20.34 | 8.123 | 2.5043 [2.4497, 2.5746] | 2.5237 [2.4730, 2.5644] |
| `cycle_activity.stalls_l1d_miss` | 6.277 | 3.497 | 1.7949 [1.7265, 1.8844] | 1.8382 [1.7828, 1.8748] |
| `cycle_activity.stalls_total` | 24.37 | 13.82 | 1.7638 [1.7289, 1.8078] | 1.7763 [1.7457, 1.7982] |
| `resource_stalls.sb` | 1.638 | 8.087 | 0.2026 [0.1973, 0.2105] | 0.2092 [0.2017, 0.2187] |
| `exe_activity.bound_on_stores` | 1.072 | 7.118 | 0.1506 [0.1474, 0.1542] | 0.1490 [0.1452, 0.1524] |
| `ld_blocks.store_forward` | 0.05123 | 0.01490 | 3.4371 [3.4310, 3.4442] | 3.4517 [3.4321, 3.4792] |
| `machine_clears.memory_ordering` | 0.02671 | 0.009275 | 2.8800 [2.8124, 2.9394] | 2.8888 [2.8327, 2.9601] |
| `int_misc.recovery_cycles` | 1.178 | 0.7414 | 1.5894 [1.5801, 1.5986] | 1.5861 [1.5746, 1.5987] |
| `ld_blocks.address_alias` | 0.4882 | 0.3639 | 1.3416 [0.5478, 2.7885] | 0.3619 [0.1462, 0.7908] |

N and S columns are run 1's means. `ld_blocks.no_sr` read 0 in an arm and has no ratio.

- **L1HIT-LOAD-BOUND:** N's excess of `exe_activity.bound_on_loads` − `cycle_activity.stalls_l1d_miss` over S is 9.44 (run 1) and 9.65 (run 2) cycles per insert, 3.9 and 3.0 × d.
- **STORE-FORWARD:** N blocks 0.0363 and 0.0366 more forwards per insert than S.
- **CLEAR:** 0.0174 and 0.0175 more memory-ordering clears per insert.
- ALIAS's interval contains 1 in run 1 and lies below 1 in run 2, and STORE-BUFFER goes the other way: S stalls on a full store buffer about five times as many cycles as N.

**What this says, as counts.** N retires 17% fewer instructions, 11% fewer loads and 51% fewer stores than stock, yet takes 1.5–2.0% more cycles. N's execution stalls with a load outstanding but no L1D miss outstanding exceed stock's by more than three times N's whole cycle excess, while stock spends about 6.4 more cycles per insert than N with a full store buffer (`resource_stalls.sb`). Stalls overlap, so these excesses are not additive shares of d, and how they net out is not measured. They do not say which N loads are held. The latency sample's stack reloads are the lead, not a measurement.

**Next, by the rule.** A candidate that removes the stack reloads in `map_insert_with_path_flat` is written against these named mechanisms under its own pre-registration. Its first check is whether the reloads are the held loads.

## Pre-registration: the insert walk's result in registers ([#1892](https://github.com/orieg/expanse/issues/1892), [#1902](https://github.com/orieg/expanse/pull/1902))

**A diagnostic on one increment, not a METHODOLOGY.md result.** [The blocked-load result](#blocked-load-and-clear-result-reference-host) kept the stack-reload lead. #1902 is the first candidate written against it. `map_insert_with_path_flat` now returns its two-word result in registers instead of through a hidden pointer. The old three-word result pushed `path` to a seventh argument, which went on the stack. In the local Callgrind replica this lowers the executed stack stores on `map_ins_slot.gen_4m` by 13.7% and the stack loads by 1.2% (base 138,428,100 stores and 117,072,609 loads, head 119,440,868 and 115,628,768, self cost of the descent), and the stack read-modify-writes by 87.8%, which is `path` no longer passed on the stack (projected for this host; not measured here). Corrected: the figures first published here, 19.7% and 0.9%, came from a counting script that took an operand's last comma as the destination split, so an indexed store such as `mov %rcx,0xf8(%rsp,%rax,1)` was counted as a load. The direction of both changes is unaffected.

**Design, fixed before the run** (`run.sh <run> ref phase_insert_inc`, which runs `scripts/diag_phase_counters.py` with `SNG_PHASE_SET=insert_inc`):
- **Arms.** G is #1902's head (`6b388d90`) and M its merge base (`b77e15ad`). Each is built by `scripts/build_layout_lib.sh` with no flag, and its sha256 is recorded before the run. S is stock, `76f121a8…`. If G and M are the same file, the run stops.
- **Shape.** `phase_probe judy_4m 4`, all four passes counted, as in the blocked-load design.
- **Groups**, each beside `cycles` and `instructions`:
  - `exe`: `exe_activity.bound_on_loads`, `cycle_activity.stalls_l1d_miss`, `exe_activity.bound_on_stores`, `cycle_activity.stalls_total`
  - `blk`: `ld_blocks.store_forward`, `machine_clears.memory_ordering`, `mem_inst_retired.all_loads`, `mem_inst_retired.all_stores`
- **Run conditions.** Preflight, discard and void rules as in the phase-counter design. Twelve rounds per run cover the six orders of the three arms twice. Two runs, under the bench lock.

**Reading rule, G against M, over both runs.**
1. **Cycles.**
   - FASTER if the G/M `cycles` upper bound is below 1 in both runs.
   - SLOWER if the lower bound is above 1 in both runs.
   - NO CHANGE otherwise.
2. **Held loads.** The change reached the held loads (MOVED) if G's held-load stall minus M's is at most −1.0 cycle per insert in both runs. The held-load stall is `exe_activity.bound_on_loads` − `cycle_activity.stalls_l1d_miss`. The bound is about a tenth of the 9.4–9.7 cycles per insert by which N exceeded stock. It is a margin, fixed here.
3. **Decision.**
   - SLOWER holds #1902 back from merging.
   - FASTER or NO CHANGE leaves it to its instruction-count gate.
   - If the held loads did not move, the stack-reload lead is not closed by this result; this candidate simply did not reach those loads.
- **Reported, not read:** every counter per insert with its G/M, G/S and M/S intervals.

**Expected** (projected): not predicted.

### Outcome on the reference host: the insert walk's result in registers

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, perf 6.8.12, harness `4ca9fae80`; artifacts `results/diagnostic_insert_inc_ref_run{1,2}.json`) (workload: phase_judy_4m)

**Hygiene.**
- The first attempt, at 15:19 UTC, stopped before any process ran: the host's hourly sync was still running.
- Run 1 ran 16:19–16:20 UTC and run 2 16:20–16:21, each under the bench lock, with 72 processes and none discarded.
- The worst foreign load over any process was 0.03 core-equivalents (run 1) and 0.02 (run 2); max load1 was 0.70 and 0.93.
- Library hashes: G `80a755f3…`, M `62d976cb…`, S `76f121a8…`.

**Reading: FASTER; held loads MOVED.**

| Counter (per insert) | G | M | G/M run 1 | G/M run 2 |
|---|---|---|---|---|
| `cycles` | 158.9 | 164.1 | 0.9686 [0.9631, 0.9749] | 0.9731 [0.9684, 0.9797] |
| `instructions` | 642.0 | 647.6 | 0.9913 (exact) | 0.9913 (exact) |
| `exe_activity.bound_on_loads` | 17.88 | 20.61 | 0.8673 [0.8472, 0.8872] | 0.8807 [0.8575, 0.9034] |
| `cycle_activity.stalls_l1d_miss` | 5.416 | 6.500 | 0.8332 [0.7999, 0.8653] | 0.8601 [0.8224, 0.8974] |
| `machine_clears.memory_ordering` | 0.01404 | 0.02561 | 0.5481 [0.5351, 0.5617] | 0.5234 [0.5121, 0.5354] |
| `ld_blocks.store_forward` | 0.04968 | 0.05140 | 0.9665 [0.9599, 0.9728] | 0.9637 [0.9570, 0.9710] |
| `mem_inst_retired.all_stores` | 74.82 | 77.59 | 0.9643 (exact) | 0.9643 (exact) |

G and M columns are run 1's means.

- **Held loads.** G's held-load stall is 1.65 cycles per insert below M's in run 1 and 1.55 below in run 2. Both clear the −1.0 bound.
- **Against stock.** G/S `cycles` reads 0.9830 [0.9783, 0.9884] and 0.9871 [0.9829, 0.9928], so G takes fewer cycles than stock on this phase in both runs. M/S reads 1.0149 [1.0108, 1.0193] and 1.0144 [1.0109, 1.0176]. That is a phase-probe result on one shape, not the stress-ng cells.
- **Size of the effect.** G removes 0.9% of the instructions, and cycles fall by about three times that. Memory-ordering clears fall by about half. Why one argument moving off the stack changes the clear rate is not measured.

**What follows.** By the rule, #1902 is left to its instruction-count gate. Its current head, `f6fea86d`, differs from the measured `6b388d90` in its callers. In CI, `f6fea86d` regresses `map_insert` on the WebAssembly fuel instrument (clustered +1.64%, random +0.94%). Its x86 Callgrind table was not complete when this was written. This result does not carry over to that head.

## Pre-registration: #1902 under the named-arm exemption ([#1892](https://github.com/orieg/expanse/issues/1892), [#1902](https://github.com/orieg/expanse/pull/1902))

**What this decides.** Whether #1902 merges. [The phase A/B](#outcome-on-the-reference-host-the-insert-walks-result-in-registers) found its walk faster on the 4 Mi inserts. Its current form also raises 53 deterministic arms above +0.1%. The owner allowed one route for such a change: name each arm with a bound before any data of the deciding cell, then require a wall-clock gain in the real program, with a BCa 95% lower bound above 1 in two runs. The owner approved applying that route to #1902 on 2026-12-06.

**Head and base.** G is #1902's head `ccd7b733` (`7e556590…`). M is its merge base, main `54f018fa` (`7afbc418…`). S is stock `76f121a8…`. Each Expanse arm is built by `scripts/build_layout_lib.sh` with no flag.

**Named arms and bounds.** Each delta below is the CI or local value for `ccd7b733` against `54f018fa`. Where a CI run of main at `54f018fa` lacks an instrument, the base is main's run at `e03f19b3`, which differs only in DNS code; the sources are listed in #1902's body. The deterministic counts were known when the bounds were set. Each bound is the observed delta plus 0.1 point, rounded up to a tenth. Every arm not listed stays within +0.1% on every instrument: 50 search arms, 12 rmw arms, 30 wasm32 arms and 18 RocksDB-bound rows included.

| instrument | arm | observed | bound |
|---|---|---|---|
| x86 baseline (`instructions`, 319 arms) | `map_oscillate random` | +2.628% | +2.8% |
| x86 baseline (`instructions`, 319 arms) | `bytesmap_overwrite routes` | +1.122% | +1.3% |
| x86 baseline (`instructions`, 319 arms) | `strmap_refill_small routes` | +0.529% | +0.7% |
| x86 baseline (`instructions`, 319 arms) | `strmap_refill routes` | +0.452% | +0.6% |
| x86 baseline (`instructions`, 319 arms) | `bytesmap_churn routes` | +0.354% | +0.5% |
| x86 baseline (`instructions`, 319 arms) | `map_small_tree hashjudy` | +0.274% | +0.4% |
| x86 baseline (`instructions`, 319 arms) | `sync_map_churn leaf` | +0.216% | +0.4% |
| x86 baseline (`instructions`, 319 arms) | `bytesmap_fixed8_insert zmap` | +0.156% | +0.3% |
| x86 baseline (`instructions`, 319 arms) | `bytesmap_insert routes` | +0.140% | +0.3% |
| x86 baseline (`instructions`, 319 arms) | `strmap_transcode_insert clean` | +0.133% | +0.3% |
| x86 baseline (`instructions`, 319 arms) | `strmap_churn routes` | +0.128% | +0.3% |
| x86 baseline (`instructions`, 319 arms) | `sync_bytesmap_update routes` | +0.102% | +0.3% |
| x86-64-v3 (`instructions`, 319 arms) | `map_ins_slot gen_4m` | +2.207% | +2.4% |
| x86-64-v3 (`instructions`, 319 arms) | `blobmap_overwrite random` | +1.943% | +2.1% |
| x86-64-v3 (`instructions`, 319 arms) | `bytesmap_overwrite routes` | +1.832% | +2.0% |
| x86-64-v3 (`instructions`, 319 arms) | `map_ins_slot random` | +1.603% | +1.8% |
| x86-64-v3 (`instructions`, 319 arms) | `map_collect random_sorted` | +1.503% | +1.7% |
| x86-64-v3 (`instructions`, 319 arms) | `map_collect random` | +1.240% | +1.4% |
| x86-64-v3 (`instructions`, 319 arms) | `map_insert sequential` | +1.115% | +1.3% |
| x86-64-v3 (`instructions`, 319 arms) | `bytesmap_fixed8_insert zmap` | +1.102% | +1.3% |
| x86-64-v3 (`instructions`, 319 arms) | `map_insert random` | +1.009% | +1.2% |
| x86-64-v3 (`instructions`, 319 arms) | `bytesmap_churn routes` | +0.999% | +1.1% |
| x86-64-v3 (`instructions`, 319 arms) | `bytesmap_insert routes` | +0.990% | +1.1% |
| x86-64-v3 (`instructions`, 319 arms) | `blobmap_insert_inline random` | +0.954% | +1.1% |
| x86-64-v3 (`instructions`, 319 arms) | `map_clear_refill random` | +0.941% | +1.1% |
| x86-64-v3 (`instructions`, 319 arms) | `map_churn random` | +0.897% | +1.0% |
| x86-64-v3 (`instructions`, 319 arms) | `blobmap_churn random` | +0.880% | +1.0% |
| x86-64-v3 (`instructions`, 319 arms) | `blobmap_insert random` | +0.876% | +1.0% |
| x86-64-v3 (`instructions`, 319 arms) | `map_clone random` | +0.852% | +1.0% |
| x86-64-v3 (`instructions`, 319 arms) | `short_bytesmap_insert zmap` | +0.811% | +1.0% |
| x86-64-v3 (`instructions`, 319 arms) | `strmap_oscillate routes` | +0.800% | +0.9% |
| x86-64-v3 (`instructions`, 319 arms) | `map_collect sequential` | +0.758% | +0.9% |
| x86-64-v3 (`instructions`, 319 arms) | `strmap_refill_small routes` | +0.662% | +0.8% |
| x86-64-v3 (`instructions`, 319 arms) | `map_regrow_after_shrink random60` | +0.658% | +0.8% |
| x86-64-v3 (`instructions`, 319 arms) | `map_insert small` | +0.499% | +0.6% |
| x86-64-v3 (`instructions`, 319 arms) | `strmap_refill routes` | +0.427% | +0.6% |
| x86-64-v3 (`instructions`, 319 arms) | `map_refill random` | +0.397% | +0.5% |
| x86-64-v3 (`instructions`, 319 arms) | `sync_map_churn leaf` | +0.382% | +0.5% |
| x86-64-v3 (`instructions`, 319 arms) | `map_insert clustered` | +0.336% | +0.5% |
| x86-64-v3 (`instructions`, 319 arms) | `strmap_transcode_insert escaped` | +0.262% | +0.4% |
| x86-64-v3 (`instructions`, 319 arms) | `sync_bytesmap_update routes` | +0.216% | +0.4% |
| x86-64-v3 (`instructions`, 319 arms) | `sync_bytesmap_compare_exchange routes` | +0.150% | +0.3% |
| x86-64-v3 (`instructions`, 319 arms) | `map_rebuild_drained random60` | +0.115% | +0.3% |
| `vs_stock` (195 arms) | `judyhs_long_insert_expanse_dl routes` | +0.275% | +0.4% |
| `vs_stock` (195 arms) | `judysl_insert_expanse_dl clustered` | +0.158% | +0.3% |
| x86 Fast Smoke (34 arms) | `bytesmap_churn routes` | +0.408% | +0.6% |
| wasm64 fuel (30 arms) | `map_insert/clustered` | +1.636% | +1.8% |
| wasm64 fuel (30 arms) | `map_insert/random` | +0.944% | +1.1% |
| wasm64 fuel (30 arms) | `map_insert/sequential` | +0.374% | +0.5% |
| AArch64 Fast Smoke (34 arms) | `bytesmap_insert routes` | +0.302% | +0.5% |
| AArch64 Fast Smoke (34 arms) | `strmap_churn routes` | +0.272% | +0.4% |
| AArch64 Fast Smoke (34 arms) | `map_ins_slot random` | +0.265% | +0.4% |
| AArch64 Fast Smoke (34 arms) | `judyl_insert random (C ABI)` | +0.118% | +0.3% |

**The deciding cell, in the real program** (`run.sh <run> ref increment`, `scripts/diag_increment.py`, with `SNG_INC_HEAD=ccd7b733`, `SNG_INC_BASE=54f018fa` and `SNG_INC_ISSUE=1892`; every stress-ng cell, 12 rounds, two runs):
- **T1.** On `sng_judy_4m`, the insert rate (`judy-insert-operations-per-sec`) has a G/M lower bound above 1.0 at W = 1 and at W = 2, in both runs.
- **L1 and L2** are #1740's first-record bounds, as `scripts/diag_increment_analyze.py` applies them.
  - **L1:** no primary cell-metric is SLOWER against stock where M is FASTER or EQUIVALENT.
  - **L2:** no primary cell-metric has a G/M upper bound below 0.98 in both runs.

**Decision.**
- #1902 merges when all of these hold:
  - T1 holds;
  - L1 and L2 hold;
  - every named arm is within its bound;
  - no other arm on any instrument rises above +0.1%.
- Its `allow-regression:` line then cites this section, the two runs' artifacts and the CI run.
- Otherwise #1902 does not merge on this evidence, and the result is recorded.

**Reported, not gated:** T1's ratio at W = 4 and W = 8, the find and delete rates, and G/S on every cell.

**Expected** (projected): T1 holds at W = 1, given the phase A/B's 2.7–3.1% fewer cycles per insert. W = 2 and above are not predicted.

### Outcome on the reference host: #1902 under the named-arm exemption

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, harness `63532ebd0`; artifacts `results/diagnostic_increment_insert_flat_1902_ref_run{1,2}.json`) (workloads: every `sng_*` cell)

**Hygiene.**
- Run 1 ran 01:20–01:29 UTC and run 2 01:30–01:40, each under the bench lock.
- Each run had 720 processes and none was discarded.
- The worst foreign load over any process was 0.10 and 0.09 core-equivalents; max load1 was 5.24 and 4.90, against a void limit of 12.
- Library hashes: G `7e556590…`, M `7afbc418…`, S `76f121a8…`; the stress-ng binary is `490c0595…`.

**Verdict: FAIL. #1902 does not merge on this evidence.** T1 holds, but L2 does not:

| cell | W | metric | G/M run 1 | G/M run 2 | rule |
|---|---|---|---|---|---|
| `sng_judy_4m` | 1 | insert rate | 1.031 [1.023, 1.039] | 1.033 [1.024, 1.042] | T1 met |
| `sng_judy_4m` | 2 | insert rate | 1.030 [1.023, 1.038] | 1.029 [1.022, 1.038] | T1 met |
| `sng_judy_4m` | 4 | insert rate | 1.036 [1.028, 1.043] | 1.038 [1.033, 1.043] | reported |
| `sng_judy_4m` | 8 | insert rate | 1.035 [1.033, 1.036] | 1.034 [1.031, 1.036] | reported |
| `sng_judy_1k` | 1 | insert rate | 0.970 [0.965, 0.976] | 0.970 [0.963, 0.979] | **L2 broken** |
| `sng_judy_1k` | 2 | insert rate | 0.968 [0.963, 0.974] | 0.973 [0.967, 0.979] | **L2 broken** |
| `sng_judy_1k` | 8 | insert rate | 0.965 [0.961, 0.968] | 0.964 [0.961, 0.967] | **L2 broken** |
| `sng_judy_1k` | 4 | insert rate | 0.972 [0.968, 0.976] | 0.974 [0.969, 0.980] | within L2 by run 2's upper end |
| `sng_judy_256k` | 4 | insert rate | 0.977 [0.972, 0.983] | 0.973 [0.967, 0.977] | within L2 by run 1's upper end |

**What else moved:** G/M on the find and delete rates is above 1 on every `judy` cell, for example 1 Ki finds at 1.095–1.123. L1 holds.

**The 1 Ki loss.** It sits where the x86 Callgrind regressions of #1902 sit: inserts that land in the root leaf and never reach the changed walk (`map_oscillate` +2.6%). That is a pattern match, not a measurement. Neither the 1 Ki loss nor the find and delete gains have been attributed.

**What follows.** The 4 Mi insert gain holds at every W in the real program, at about 3–4%. Against stock, that insert rate moves from SLOWER to FASTER at W = 4 and 8; at W = 1 and 2 it stays SLOWER. A candidate that keeps the descent's change without changing the callers' code would meet this record's T1 and might keep L2. That candidate has not been built.

### Diagnostic: the 1 Ki insert loss of #1902

**A diagnostic, not a decision.** [The exemption record](#outcome-on-the-reference-host-1902-under-the-named-arm-exemption) found the `sng_judy_1k` insert rate about 3% lower with #1902. Under Callgrind on the reference host, the 1 Ki insert phase (`phase_probe ins_1k 1000`, `--toggle-collect=JudyLIns`) retires 547,296,020 instructions with G and 554,720,020 with M, so G retires 1.3% fewer. The loss is therefore not in retired instructions.

**Design, fixed before the run** (`run.sh <run> ref phase_insert_inc` with `SNG_INC_SHAPE=ins_1k`):
- **Arms.** The `insert_inc` design's arms: G is `ccd7b733`, M is `54f018fa`, S is stock.
- **Shape.** `phase_probe ins_1k 6000`.
- **Groups.** `exe` and `blk` as before, plus `fe`: `slots`, `idq_uops_not_delivered.core`, `br_misp_retired.all_branches` and `br_inst_retired.all_branches`.
- **Runs.** 12 rounds × 2 runs.

**Reading, reported per run.**
- G/M `cycles`.
- Each group's G − M excess per insert, as a share of the cycle difference: held-load stall, `idq_uops_not_delivered.core` divided by the slot width, mispredicts, and clears.
- A counter is said to carry the loss when its share is at least 0.5 in both runs. Otherwise the loss is unattributed by these counters.
- These counters overlap, so the shares are not additive.

#### Result (reference host)

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, harness `3c162e14e`; artifacts `results/diagnostic_insert_inc_ins_1k_ref_run{1,2}.json`) (workload: phase_ins_1k)

**Hygiene.** Run 1 ran 06:19–06:20 UTC and run 2 06:20 UTC, each under the bench lock. Each had 108 processes, none discarded, and max load1 was 0.61 and 0.87.

**Reading: the front end carries the loss.**
- G takes 4.01 (run 1) and 3.25 (run 2) more cycles per insert than M. G/M `cycles` is 1.0372 [1.0340, 1.0470] and 1.0300 [1.0276, 1.0319], while G retires 0.9852× M's instructions.
- `idq_uops_not_delivered.core` rises from 125.3 to 169.3 slots per insert in run 1: G/M 1.3516 [1.2302, 1.3943] and 1.3749 [1.3564, 1.3958]. Divided by the slot width, that is 1.83 and 2.42 times the cycle difference.

| G − M, share of the cycle difference | run 1 | run 2 |
|---|---|---|
| front end (`idq_uops_not_delivered.core` / width) | +1.825 | +2.415 |
| held-load stall | +0.320 | +0.357 |
| `cycle_activity.stalls_l1d_miss` | +0.003 | +0.003 |
| `exe_activity.bound_on_stores` | −0.001 | −0.010 |

- Mispredicts do not move: G/M 1.0110 [0.9747, 1.0473] and 0.9927 [0.9581, 1.0245].
- Memory-ordering clears fall, G/M 0.6013 and 0.5464, as they did on the 4 Mi phase.
- The shares overlap, so they do not add up. Which front-end resource is short (uop cache, instruction cache or decoders) is not measured here.

**What this says.** #1902 changes two things on the inserts. The 4 Mi phase gains from fewer held loads and fewer clears. The 1 Ki phase loses more than that through instruction delivery. A variant has to keep the first without the second.
- The next diagnostic would name the front-end resource: the `delete_fe` groups (uop cache, instruction cache, decoders) on `ins_1k`.
- The next candidate would hold the hot insert code's layout steady: function alignment, or the hot-layout script, measured on both shapes.

### Diagnostic: the front-end resource of #1902's 1 Ki loss

**A diagnostic, not a decision.** [The 1 Ki result](#result-reference-host) put #1902's 1 Ki insert loss in the front end: undelivered uop slots rose about 36%. That result did not say which resource. This diagnostic applies the [front-end resource rule](#front-end-resource-result) to the same shape, with G in D's place and M in S's.

**Design, fixed before the run** (`run.sh <run> ref phase_insert_inc` with `SNG_INC_SHAPE=ins_1k` and `SNG_INC_FE=1`):
- **Arms and shape.** The arms, the shape (`phase_probe ins_1k 6000`), the rounds and the two runs are those of the 1 Ki diagnostic.
- **Groups.** The 1k find diagnostic's four groups (`uops`, `fe`, `misc`, `br`), each beside `cycles` and `instructions`.
- **Output.** `scripts/diag_phase_counters_analyze.py` writes `results/diagnostic_insert_inc_ins_1k_fe_ref_run{1,2}.json`.

**Reading rule.** The front-end resource rule, unchanged. It applies where G's `cycles` lower bound exceeds M's in both runs; d is G's extra cycles.
- **Named by stall cycles.** A resource is named when its stall counter's G − M excess is at least 0.25 × d in both runs:
  - UOP-CACHE: `dsb2mite_switches.penalty_cycles`
  - ICACHE: `icache_data.stalls`
  - ITLB: `icache_tag.stalls`
  - LCP: `decode.lcp`
- **Named by uop source.** UOP-CACHE is also named when G's share of uops from the legacy decoders (`idq.mite_uops`) exceeds M's by at least 0.10 in both runs. LOOP-STREAM is named when G's share from `lsd.uops` is below M's by at least 0.10 in both runs.
- **Otherwise** the reading is UNNAMED.

#### Front-end resource result (reference host)

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, harness `57f3fbb82`; artifacts `results/diagnostic_insert_inc_ins_1k_fe_ref_run{1,2}.json`) (workload: phase_ins_1k)

**Hygiene.** Run 1 ran 08:19–08:20 UTC and run 2 08:20–08:21, each under the bench lock. Each had 144 processes, none discarded, and max load1 was 0.69 and 0.88.

**Reading: UNNAMED.** G's cycles exceed M's in both runs: 1.0313 [1.0299, 1.0327] and 1.0334 [1.0319, 1.0349]. No measured front-end resource carries the excess.

| Share of G's extra cycles | run 1 | run 2 |
|---|---|---|
| UOP-CACHE (`dsb2mite_switches.penalty_cycles`) | 0.066 | 0.064 |
| ICACHE (`icache_data.stalls`) | 0.013 | 0.010 |
| ITLB (`icache_tag.stalls`) | −0.037 | −0.033 |
| LCP (`decode.lcp`) | −0.001 | −0.001 |

- **Uop sources.** They are the same in both arms: 92.3% from the uop cache, 6.9% from the legacy decoders, 0.4% from microcode, 0.4–0.5% from the loop stream detector.
- **Undelivered slots.** `idq_uops_not_delivered.core` still reads 1.3847 [1.3706, 1.4049] and 1.3773 [1.3617, 1.3912]. Divided by the slot width, that is 2.38 and 2.20 times G's extra cycles.
- **Resteers.** Neither the resteer counts (`baclears.any`, 0.9491 and 0.8615) nor the mispredicts (1.0214 and 1.0297, intervals containing 1) rise.

The analyzer's per-run line labels the difference "G - S", inherited from the `delete_fe` printout; it is G − M in cycles per process. The printed line about option 2 belongs to the `delete_fe` record and does not apply here.

**What this says.** The added undelivered slots are not uop-cache misses, instruction-cache or TLB stalls, decoder stalls or mispredict resteers. One explanation remains open (unmeasured): the uop cache delivering fewer uops per cycle from the recompiled code's layout, a bandwidth loss these counters do not separate. The next instrument would be the top-down front-end bandwidth metrics. The next candidate would hold the insert code's layout fixed: function alignment, or the hot-layout script, measured on both shapes.

## Pre-registration: #1902 in the release build ([#1892](https://github.com/orieg/expanse/issues/1892), [#1902](https://github.com/orieg/expanse/pull/1902))

**A diagnostic on one increment, not a METHODOLOGY.md result.** Every #1902 record above built both Expanse arms by `scripts/build_layout_lib.sh` with no flag. The x86_64 Linux release library is built differently: `.github/workflows/release.yml` sets `-C llvm-args=-align-all-functions=6`, which starts every function on a 64-byte boundary, and `EXPANSE_LINK_HOT_LAYOUT=1`, which applies `crates/expanse-capi/hot_layout.ld` and fixes the page offset of `JudyLIns`, `JudyLGet`, `JudyLDel` and the walks they call. [The front-end resource result](#front-end-resource-result-reference-host) left one open explanation for the 1 Ki loss: the uop cache delivering fewer uops per cycle from the recompiled code's layout. This record measures #1902 with the layout the release build already holds fixed. It changes no code.

**Design, fixed before the run** (`run.sh <run> ref phase_insert_inc`):
- **Arms.**
  - G is #1902's head `ccd7b733`, M its merge base `54f018fa`. Both are built by `scripts/build_layout_lib.sh` with `-C llvm-args=-align-all-functions=6` and `EXPANSE_LINK_HOT_LAYOUT=1` into `expcompat-ccd7b733-rel` and `expcompat-54f018fa-rel`, and run with `SNG_INC_HEAD=ccd7b733-rel` and `SNG_INC_BASE=54f018fa-rel`.
  - S is stock, `76f121a8…`.
  - Each library's sha256 is recorded before the run. The run stops if G and M are the same file, or if `JudyLIns` does not start at page offset `0xb80` in both (`nm`).
- **Shapes and groups.** The two earlier designs, unchanged:
  - `phase_probe ins_1k 6000` (`SNG_INC_SHAPE=ins_1k`), groups `exe`, `blk` and `fe`;
  - `phase_probe judy_4m 4`, groups `exe` and `blk`.
- **Runs.** 12 rounds × 2 runs per shape, under the bench lock, with the preflight, discard and void rules of the phase-counter design.

**Reading rule, G against M, per shape, over both runs.**
- FASTER if the G/M `cycles` upper bound is below 1 in both runs; SLOWER if the lower bound is above 1 in both runs; NO CHANGE otherwise.

**Decision.**
- **The layout carries the 1 Ki loss** if `ins_1k` is FASTER or NO CHANGE and `judy_4m` is FASTER. #1902 then goes back to the [named-arm exemption](#outcome-on-the-reference-host-1902-under-the-named-arm-exemption) with release-built arms: its deciding cell, T1, L1 and L2 are run again, with the same named-arm bounds, under a new pre-registration.
- **The release layout does not remove it** if `ins_1k` is SLOWER. Holding function starts fixed is then not enough, and the record says so.
- **The 4 Mi gain does not survive the release layout** if `judy_4m` is not FASTER. #1902 is then not worth carrying in the release build, whatever `ins_1k` reads.
- **Reported, not read:** every counter per insert with its G/M, G/S and M/S intervals, and `idq_uops_not_delivered.core` on `ins_1k` beside the unflagged builds' 1.35–1.37.

**Expected** (projected): not predicted.

### Outcome on the reference host: #1902 in the release build

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, harness `c220b88a0`; artifacts `results/diagnostic_insert_inc_ins_1k_rel_ref_run{1,2}.json`, `results/diagnostic_insert_inc_rel_ref_run{1,2}.json`) (workloads: `phase_ins_1k`, `phase_judy_4m`)

**Hygiene.**
- All four runs ran between 16:19 and 16:22 UTC under the bench lock, in this order: `ins_1k` run 1, `ins_1k` run 2, `judy_4m` run 1, `judy_4m` run 2.
- `ins_1k` ran 108 processes per run and `judy_4m` 72; none was discarded. Max load1 was 0.60, 0.81, 0.93 and 0.98, against a void limit of 12.
- Library hashes: G `05df2409…`, M `49087de6…`, S `76f121a8…`. G and M are different files. `JudyLIns` starts at `0x53b80` in both (page offset `0xb80`), so the stop rule did not fire.
- The run did not set `EXPANSE_BENCH_COMMIT`, and the harness tree was an export of `c220b88a0` with no `.git`, so each artifact recorded its commit as `unknown`. The commit was written in afterwards, and each artifact's `provenance.commit_source` says so.

**Reading: both shapes FASTER in both runs.**

| shape | counter | G/M run 1 | G/M run 2 | reading |
|---|---|---|---|---|
| `ins_1k` | `cycles` | 0.974 [0.972, 0.980] | 0.972 [0.970, 0.975] | FASTER |
| `judy_4m` | `cycles` | 0.973 [0.967, 0.980] | 0.973 [0.968, 0.978] | FASTER |

**Decision: the layout carries the 1 Ki loss.** With function starts aligned and the hot layout applied, the 1 Ki shape that was SLOWER in the unflagged builds is about 3% faster, and the 4 Mi gain holds at the same size. By this record's rule, #1902 goes back to the named-arm exemption with release-built arms, under a new pre-registration with the same bounds: [its outcome](#outcome-on-the-reference-host-1902-under-the-named-arm-exemption-release-built-arms).

**Reported, not read.**
- On `ins_1k`, `idq_uops_not_delivered.core` G/M is 0.886 [0.873, 0.899] and 0.874 [0.859, 0.889]. In the unflagged builds it was 1.35–1.37. `slots` G/M is 0.977 [0.972, 0.993] and 0.973 [0.968, 0.978].
- On `ins_1k`, `exe_activity.bound_on_loads` G/M is 1.152 [1.133, 1.172] and 1.152 [1.115, 1.176], and `cycle_activity.stalls_total` is 1.096 and 1.097. G spends more cycles bound on loads than M but still runs fewer cycles. Retired loads are 0.916× M's and instructions 0.985× (exact counts).
- On `judy_4m`, G/S `cycles` is 0.981 [0.976, 0.987] and 0.980 [0.976, 0.984], and M/S is 1.008 [1.002, 1.013] and 1.007 [1.003, 1.011]. In this single-insert-phase probe, the release-built merge base is slower than stock and #1902 is faster. That is a probe reading, not the `sng_judy_4m` cell of the evaluation.
- On `ins_1k`, G/S `cycles` is 0.661 and 0.660, M/S 0.679 in both runs.

**What this does not show.** It shows that holding the release layout fixed turns the 1 Ki shape from slower to faster. It does not name the front-end resource behind the unflagged builds' loss. Nor does it show that the stress-ng cells pass L2 in the release build; only the exemption re-run measures those.

## Pre-registration: #1902 under the named-arm exemption, release-built arms ([#1892](https://github.com/orieg/expanse/issues/1892), [#1902](https://github.com/orieg/expanse/pull/1902))

**What this decides.** Whether #1902 merges, measured the way the x86_64 Linux release library is built. [The first exemption run](#outcome-on-the-reference-host-1902-under-the-named-arm-exemption) used unflagged arms, met T1 and broke L2 on the 1 Ki inserts. [The release-build phase A/B](#outcome-on-the-reference-host-1902-in-the-release-build) then read the 1 Ki shape FASTER once both arms were built as `release.yml` builds them. This record re-runs the same deciding cell with those builds. Its bounds are those of the first record. Only the arms change. The owner approved pre-registering this re-run on 2026-12-07.

**Head and base.** These are the libraries the release-build phase A/B measured, reused unchanged:
- G is #1902's head `ccd7b733` (`05df2409…`, `expcompat-ccd7b733-rel`).
- M is its merge base, main `54f018fa` (`49087de6…`, `expcompat-54f018fa-rel`).
- Both are built by `scripts/build_layout_lib.sh` with `-C llvm-args=-align-all-functions=6` and `EXPANSE_LINK_HOT_LAYOUT=1`.
- S is stock `76f121a8…`.
- The run stops if either library's sha256 differs from the above, or if `JudyLIns` does not start at page offset `0xb80` in both (`nm`).
- The run sets `EXPANSE_BENCH_COMMIT` to the harness commit.

**Named arms and bounds.** These are unchanged from [the first record](#pre-registration-1902-under-the-named-arm-exemption-1892-1902): the same 53 arms, the same bounds and the same +0.1% limit on every other arm. The named arms are deterministic instruction counts that CI takes on #1902's own code, built without the release flags, and this record changes no code. Function-start alignment and the link script move where code sits, not which instructions an arm runs, so the CI evidence cited by the first record stands for the named arms. If #1902's head moves, every instrument is re-read against these bounds before a merge.

**The deciding cell, in the real program** (`run.sh <run> ref increment`, `scripts/diag_increment.py`, with `SNG_INC_HEAD=ccd7b733-rel`, `SNG_INC_BASE=54f018fa-rel` and `SNG_INC_ISSUE=1892`; every stress-ng cell, 12 rounds, two runs, under the bench lock; analysed as `scripts/diag_increment_analyze.py` tag `insert_flat_1902_rel`):
- **T1.** On `sng_judy_4m`, the insert rate (`judy-insert-operations-per-sec`) has a G/M lower bound above 1.0 at W = 1 and at W = 2, in both runs.
- **L1 and L2** are #1740's first-record bounds, as `scripts/diag_increment_analyze.py` applies them.
  - **L1:** no primary cell-metric is SLOWER against stock where M is FASTER or EQUIVALENT.
  - **L2:** no primary cell-metric has a G/M upper bound below 0.98 in both runs.

**Decision.**
- #1902 merges when all of these hold:
  - T1 holds;
  - L1 and L2 hold;
  - every named arm is within its bound;
  - no other arm on any instrument rises above +0.1%.
- Its `allow-regression:` line then cites this section, the two runs' artifacts and the CI run.
- Otherwise #1902 does not merge on this evidence, and the result is recorded.
- **Scope of a pass.** A pass covers the release build. A library built with no flag keeps the first record's result: the 1 Ki insert rate is about 3% lower (L2 broken). The merge record states both results.

**Reported, not gated:** T1's ratio at W = 4 and W = 8, the find and delete rates, G/S on every cell, and each cell's G/M beside the first record's.

**Expected** (projected): T1 holds at W = 1 and W = 2, given the first record's G/M of 1.029–1.033 at those cells and the release-build phase A/B's 0.973 cycles on `judy_4m`. L2 is not predicted: the phase probe times inserts alone, while the stress-ng cell interleaves finds and deletes with them.

### Outcome on the reference host: #1902 under the named-arm exemption, release-built arms

(measured: reference host Intel Core i9-12900F, pin `0,2,4,6,8,10,12,14`, harness `2eec45b38`; artifacts `results/diagnostic_increment_insert_flat_1902_rel_ref_run{1,2}.json`) (workloads: every `sng_*` cell)

**Hygiene.**
- Run 1 ran 19:19–19:29 UTC and run 2 19:29–19:40, each under the bench lock.
- Each run had 720 processes. Run 1 discarded 4: the three arms of `sng_judy_1k` W = 4 round 1, and stock's `sng_sm_judy_default` W = 1 round 1, each for foreign load above the per-process limit. Run 2 discarded none.
- The worst foreign load over a kept process was 0.34 and 0.09 core-equivalents. Max load1 was 4.87 and 5.46, against a void limit of 12.
- Before the first run, the run script checked both libraries' sha256 and `JudyLIns` at `0x53b80`. The artifacts record G `05df2409…`, M `49087de6…`, S `76f121a8…`, and the stress-ng binary `490c0595…`.

**Verdict: PASS.** T1, L1 and L2 all hold (`scripts/diag_increment_analyze.py`, tag `insert_flat_1902_rel`):

| cell | W | metric | G/M run 1 | G/M run 2 | rule |
|---|---|---|---|---|---|
| `sng_judy_4m` | 1 | insert rate | 1.039 [1.015, 1.136] | 1.019 [1.011, 1.028] | T1 met |
| `sng_judy_4m` | 2 | insert rate | 1.031 [1.025, 1.038] | 1.023 [1.014, 1.035] | T1 met |
| `sng_judy_4m` | 4 | insert rate | 1.025 [1.018, 1.031] | 1.023 [1.018, 1.028] | reported |
| `sng_judy_4m` | 8 | insert rate | 1.030 [1.029, 1.034] | 1.028 [1.026, 1.030] | reported |
| `sng_judy_1k` | 1 | insert rate | 1.025 [1.019, 1.032] | 1.026 [1.021, 1.033] | within L2 |
| `sng_judy_1k` | 2 | insert rate | 1.025 [1.022, 1.029] | 1.031 [1.025, 1.039] | within L2 |
| `sng_judy_1k` | 4 | insert rate | 1.026 [1.021, 1.031] | 1.025 [1.018, 1.028] | within L2 |
| `sng_judy_1k` | 8 | insert rate | 1.028 [1.027, 1.029] | 1.027 [1.025, 1.029] | within L2 |
| `sng_judy_4m` | 1 | find rate | 0.952 [0.921, 0.984] | 0.976 [0.949, 1.019] | within L2, the closest cell |

- **L2.** No primary cell-metric has a G/M upper bound below 0.98 in both runs. The closest is the 4 Mi find rate at W = 1, with upper bounds 0.984 and 1.019.
- **L1.** No cell is SLOWER against stock with G where M is FASTER or EQUIVALENT.

**Beside the first record** (reported, not gated):
- **1 Ki inserts.** G/M was 0.964–0.974 with unflagged arms and is 1.025–1.031 with release-built arms, at every W in both runs.
- **4 Mi inserts.** G/M was 1.029–1.038 and is 1.019–1.039.
- **Finds and deletes.** The first record had G/M above 1 on every `judy` cell, for example 1 Ki finds at 1.095–1.123. With release-built arms these sit at 0.989–1.017 on every `judy` cell except the 4 Mi find rate at W = 1 above. The find and delete gains in the unflagged builds did not survive the release layout. They were never attributed.
- **Against stock.** The 4 Mi insert rate stays SLOWER at W = 1 and 2, with both G and M. At W = 4 and 8 it is FASTER with G and SLOWER with M.

**What this means for #1902.**
- The decision rule's measured conditions hold for the release build:
  - T1, L1 and L2;
  - the named arms, whose bounds were set from #1902's head `ccd7b733`.
- The remaining condition is CI on the head that merges. If #1902's head moves, every instrument is re-read against the same bounds before the merge.
- A library built with no flag keeps the first record's result, a 1 Ki insert rate about 3% lower. The merge record states both results.

## Record: process-wide slab pooling, rejected ([#1742](https://github.com/orieg/expanse/issues/1742))

**A pre-registered record (METHODOLOGY.md §15). Verdict: FAIL. The change is not landed.** A `slab-pooling` feature gave the 4 KiB slab pages of the classes of 256 B or less to one process-wide arena per class, each behind its own lock, so many small trees shared pages instead of holding one per class each. It met the memory bars: bytes per array fell 18.38× at 100,000 × 10 and 14.04× at 100,000 × 20 (B1), and resident memory per array 6.45× to 17.63× (B6). It failed B5: eleven Callgrind arms rose above +5.0% with the feature on, worst `judyl_free` +17.0%. B4 failed as worded on address-only differences of at most +0.014% in the default build.

(measured: build host 2x Xeon E5-2697 v4, Callgrind, candidate head `70d9bd309`, not published; artifacts `results/slab_pooling_1742/summary.json`, the four Callgrind tables beside it, and `results/slab_pooling_1742/profile.json` for the attribution) (workloads: the arms of `crates/expanse/benches/instructions.rs` and `crates/expanse-capi/benches/vs_stock.rs`)

**Where the cost is.** The class lock costs about 15 instructions per acquisition and 238 in total on `judyl_free`. The losses are per block: returning a block to its arena page costs 16.3 to 16.5 instructions, where the unpooled build frees whole pages, and handing out one block on a freelist miss costs 71 to 77, where the unpooled build carves and zeroes a whole page. METHODOLOGY.md §15.1 carries the per-arm split, and derives that a retry handing out several blocks per lock still fails B5 on the free arms. No wall-clock run was made.

## Pre-registration: the leaf-root state machine screened by Callgrind ([#1934](https://github.com/orieg/expanse/pull/1934), [#1742](https://github.com/orieg/expanse/issues/1742))

**Question.** `expanse-capi`'s `small-array-fast-path` was merged off by default with no measurement. Can it be turned on without slowing reads of large arrays? This is one deterministic screen, before any wall-clock run. The design differs from the tagged-handle form of PR 1751: the array word points at a 512 B `X1Map`, whose `Option<Box<ExpanseMap>>` points at the tree.

**Derivation.** On an array above the threshold every read adds at least the load of the state word, a test of it, and the load of the box pointer: three or more instructions per call. A bound of +0.1% admits K / 1,000 extra instructions on an arm that retires K per call. Three extra instructions therefore need K ≥ 3,000. PR 1751's four neighbour-search arms broke the same bound at 3 and 4 extra instructions per call, reading +0.515% to +0.711%, which puts K near 570. No committed read-only `judyl` arm is known to retire 3,000 per call. Prediction: the bound breaks on every read-only arm of the large array that makes one lookup per call.

**Bound, taken unchanged from PR 1751.** In `vs_stock`, every read-only `JudyL` arm reads at most +0.1% above the same tree with the feature off: `judyl_get`, `judyl_count`, `judyl_by_count`, `judyl_first`, `judyl_last`, `judyl_next`, `judyl_prev` and the four `judyl_*_empty`, `_expanse` and `_expanse_dl`, every distribution. The other `judyl` arms are reported and not gated.

**Instrument.** The `instruction-counts` job of `ci.yml`, x86-64, on a branch whose only code change is `default` gaining the feature, against the same job on `main` at the merge base. Control: every `_stock` arm and every `judy1_*`, `judysl_*` and `judyhs_*` arm reads the same in both runs; if one moves by more than 0.1%, the screen is void and is not read.

**Verdict.** One arm above the bound is FAIL: the feature is not turned on, no second variant is tried and no wall-clock run is made. The bound is not moved (AGENTS.md §8.19). If every arm holds, the verdict is INTERMEDIATE: the stress-ng bounds of PR 1751's second record would be the next step.

### Leaf-root state machine result: FAIL on the read-only bound

(measured: x86-64 CI runner, Callgrind, feature on at `b345b98ea` in [run 50957217889](https://github.com/orieg/expanse/actions/runs/50957217889), off at `b70fde5cf` in [run 50627307745](https://github.com/orieg/expanse/actions/runs/50627307745); exact instruction counts, so no interval applies; `results/small_array_1934/summary.json`) (workload: `capi_vs_stock`)

**30 of the 32 gated arms exceed +0.1%.** The control holds: all 137 `_stock`, `judy1_*`, `judysl_*` and `judyhs_*` arms read the same in both runs. The feature stays off, no second variant is tried and no wall-clock run was made. After the job finished, the rest of the feature-on run was cancelled.

| gated arms | `_expanse` | `_expanse_dl` |
|---|---|---|
| `judyl_get`, four distributions | +1.968% to +3.332% | +3.074% to +5.355% |
| `judyl_first`, `judyl_last`, `judyl_next`, random | +1.475% to +1.533% | +1.176% to +1.532% |
| `judyl_prev`, three distributions | +1.501% to +3.333% | +2.071% to +4.576% |
| the four `judyl_*_empty` | +1.780% to +2.004% | +1.075% to +1.250% |
| `judyl_by_count` | +0.136% | +0.114% |
| `judyl_count` (holds) | +0.055% | +0.000% |

- `judyl_get` retires 4 (`_expanse`) and 6 (`_expanse_dl`) more instructions per call, against the derived floor of 3.
- The derivation was wrong on one point: `judyl_count` and `judyl_by_count` do retire more than 3,000 instructions per call. `judyl_count` holds the bound for that reason; `judyl_by_count` breaks it anyway, at 5 to 6 extra per call.
- Not gated: `judyl_insert`, `judyl_churn` and `judyl_del` rise by +0.745% to +1.629%. `judyl_small_array` falls by 56.0% to 91.8% at 1 to 31 keys and rises by 3.3% to 4.8% at 32 and 64 keys.

## Reproduce

On a host with Docker and the workspace toolchain:

```bash
docs/benchmarks/stressng_comparison/scripts/build.sh
```

```bash
docs/benchmarks/stressng_comparison/run.sh 1 ref
```

```bash
docs/benchmarks/stressng_comparison/run.sh 2 ref
```

```bash
python3 docs/benchmarks/stressng_comparison/scripts/analyze.py ref /var/tmp/stressng-eval/results/ref_run1 /var/tmp/stressng-eval/results/ref_run2
```

The second host runs the same commands with the label `zen5`, which pins CPUs `0-7`. Its governor change and the stopped CI runner (METHODOLOGY.md §3) are host operations outside the script:

```bash
docs/benchmarks/stressng_comparison/run.sh 1 zen5
```

```bash
docs/benchmarks/stressng_comparison/run.sh 2 zen5
```

```bash
python3 docs/benchmarks/stressng_comparison/scripts/analyze.py zen5 /var/tmp/stressng-eval/results/zen5_run1 /var/tmp/stressng-eval/results/zen5_run2
```

The diagnostic additionally needs the `82eb56af` library in `$SNG_D/expcompat-82eb56af/lib`, laid out as `build.sh` lays out `expcompat/lib`:

```bash
docs/benchmarks/stressng_comparison/run.sh 1 ref lib_ab
```

```bash
docs/benchmarks/stressng_comparison/run.sh 2 ref lib_ab
```

```bash
python3 docs/benchmarks/stressng_comparison/scripts/diag_lib_ab_analyze.py ref /var/tmp/stressng-eval/results/diag_lib_ab_ref_run1 /var/tmp/stressng-eval/results/diag_lib_ab_ref_run2
```

`build.sh` is untimed. Each `run.sh` holds the host bench lock for its whole run and refuses to start on the conditions in METHODOLOGY.md §7. `analyze.py` writes `results/baseline_<host>_run{1,2}.json` and prints the verdict table.

The counter diagnostic needs the same three libraries and `perf`, and runs with the mode `counters`:

```bash
docs/benchmarks/stressng_comparison/run.sh 1 ref counters
```

```bash
docs/benchmarks/stressng_comparison/run.sh 2 ref counters
```

```bash
python3 docs/benchmarks/stressng_comparison/scripts/diag_find_counters_analyze.py ref /var/tmp/stressng-eval/results/diag_find_counters_ref_run1 /var/tmp/stressng-eval/results/diag_find_counters_ref_run2
```

The layout-only diagnostic builds its two libraries first, from `git archive` exports of the two commits, then runs with the mode `layout`:

```bash
docs/benchmarks/stressng_comparison/scripts/build_layout_lib.sh <export of 6ec29a656> /var/tmp/stressng-eval/expcompat-6ec29a656-fa64/lib "-C llvm-args=-align-all-functions=6"
```

```bash
docs/benchmarks/stressng_comparison/scripts/build_layout_lib.sh <export of 82eb56af> /var/tmp/stressng-eval/expcompat-82eb56af-fa64/lib "-C llvm-args=-align-all-functions=6"
```

```bash
docs/benchmarks/stressng_comparison/run.sh 1 ref layout
```

```bash
docs/benchmarks/stressng_comparison/run.sh 2 ref layout
```

```bash
python3 docs/benchmarks/stressng_comparison/scripts/diag_layout_analyze.py ref /var/tmp/stressng-eval/results/diag_layout_ref_run1 /var/tmp/stressng-eval/results/diag_layout_ref_run2
```

The phase-counter diagnostic needs `perf`, `cc` and the N64 library at `$SNG_D/expcompat-6ec29a656-fa64/lib` (the layout diagnostic's `scripts/build_layout_lib.sh`), and runs with the mode `phase`:

```bash
docs/benchmarks/stressng_comparison/run.sh 1 ref phase
```

```bash
docs/benchmarks/stressng_comparison/run.sh 2 ref phase
```

```bash
python3 docs/benchmarks/stressng_comparison/scripts/diag_phase_counters_analyze.py ref /var/tmp/stressng-eval/results/diag_phase_counters_ref_run1 /var/tmp/stressng-eval/results/diag_phase_counters_ref_run2
```

The delete-fix diagnostic builds its two libraries first, from `git archive` exports of #1708's merge base and head, then runs with the mode `delete` on each host:

```bash
docs/benchmarks/stressng_comparison/scripts/build_layout_lib.sh <export of 99ef70855> /var/tmp/stressng-eval/expcompat-99ef70855/lib
```

```bash
docs/benchmarks/stressng_comparison/scripts/build_layout_lib.sh <export of 45f83ac5e> /var/tmp/stressng-eval/expcompat-45f83ac5e/lib
```

```bash
docs/benchmarks/stressng_comparison/run.sh 1 ref delete
```

```bash
docs/benchmarks/stressng_comparison/run.sh 2 ref delete
```

```bash
python3 docs/benchmarks/stressng_comparison/scripts/diag_delete_analyze.py ref /var/tmp/stressng-eval/results/diag_delete_ref_run1 /var/tmp/stressng-eval/results/diag_delete_ref_run2
```

The delete-phase counters need #1708's library at `$SNG_D/expcompat-45f83ac5e/lib` (the delete-fix diagnostic's `scripts/build_layout_lib.sh` build), `perf` and `cc`:

```bash
docs/benchmarks/stressng_comparison/run.sh 1 ref phase_delete
```

```bash
docs/benchmarks/stressng_comparison/run.sh 2 ref phase_delete
```

```bash
python3 docs/benchmarks/stressng_comparison/scripts/diag_phase_counters_analyze.py ref /var/tmp/stressng-eval/results/diag_delete_phase_ref_run1 /var/tmp/stressng-eval/results/diag_delete_phase_ref_run2
```

The accounting ablation builds A and D from a `git archive` export of its pre-registration commit, then runs with the mode `phase_delete_acct`:

```bash
docs/benchmarks/stressng_comparison/scripts/build_layout_lib.sh <export> /var/tmp/stressng-eval/expcompat-1679acct-A/lib "" ablation-unlocked-plain-acct
```

```bash
docs/benchmarks/stressng_comparison/scripts/build_layout_lib.sh <export> /var/tmp/stressng-eval/expcompat-1679acct-D/lib
```

```bash
docs/benchmarks/stressng_comparison/run.sh 1 ref phase_delete_acct
```

```bash
docs/benchmarks/stressng_comparison/run.sh 2 ref phase_delete_acct
```

```bash
python3 docs/benchmarks/stressng_comparison/scripts/diag_phase_counters_analyze.py ref /var/tmp/stressng-eval/results/diag_delete_acct_ref_run1 /var/tmp/stressng-eval/results/diag_delete_acct_ref_run2
```

The timed accounting promotion builds P from an export of its head and M from an export of its merge base, then runs with the mode `phase_promote2`:

```bash
docs/benchmarks/stressng_comparison/scripts/build_layout_lib.sh <export of head> /var/tmp/stressng-eval/expcompat-1679p2-P/lib
```

```bash
docs/benchmarks/stressng_comparison/scripts/build_layout_lib.sh <export of merge base> /var/tmp/stressng-eval/expcompat-1679p2-M/lib
```

```bash
docs/benchmarks/stressng_comparison/run.sh 1 ref phase_promote2
```

```bash
docs/benchmarks/stressng_comparison/run.sh 2 ref phase_promote2
```

```bash
python3 docs/benchmarks/stressng_comparison/scripts/diag_phase_counters_analyze.py ref /var/tmp/stressng-eval/results/diag_promote2_ref_run1 /var/tmp/stressng-eval/results/diag_promote2_ref_run2
```

The #1679 criterion on main rebuilds D as a toolchain control and builds N, each from a `git archive` export, then runs with the mode `delete_main` on each host:

```bash
docs/benchmarks/stressng_comparison/scripts/build_layout_lib.sh <export of 45f83ac5e> /var/tmp/stressng-eval/expcompat-45f83ac5e-ctl/lib
```

```bash
docs/benchmarks/stressng_comparison/scripts/build_layout_lib.sh <export of 5f4892932> /var/tmp/stressng-eval/expcompat-5f4892932/lib
```

```bash
docs/benchmarks/stressng_comparison/run.sh 1 ref delete_main
```

```bash
docs/benchmarks/stressng_comparison/run.sh 2 ref delete_main
```

```bash
python3 docs/benchmarks/stressng_comparison/scripts/diag_delete_analyze.py ref /var/tmp/stressng-eval/results/diag_delete_main_ref_run1 /var/tmp/stressng-eval/results/diag_delete_main_ref_run2
```

The hashjudy cells on main build N from a `git archive` export of main and the leak intervention's two stress-ng builds, then run the three sets in order, run 1 before run 2:

```bash
docs/benchmarks/stressng_comparison/scripts/build_layout_lib.sh <export of aacc1add4> /var/tmp/stressng-eval/expcompat-aacc1add4/lib
```

```bash
docs/benchmarks/stressng_comparison/scripts/build_hjfree.sh
```

```bash
for m in hj_main hj_leak hj_perf; do docs/benchmarks/stressng_comparison/run.sh 1 ref "$m"; done
```

```bash
for m in hj_main hj_leak hj_perf; do docs/benchmarks/stressng_comparison/run.sh 2 ref "$m"; done
```

```bash
for m in hj_main hj_leak hj_perf; do python3 docs/benchmarks/stressng_comparison/scripts/diag_delete_analyze.py ref "/var/tmp/stressng-eval/results/diag_${m}_ref_run1" "/var/tmp/stressng-eval/results/diag_${m}_ref_run2"; done
```

## Evaluation record: resident memory per small array (0.18.0, `82eb56af`)

The first stress-ng evaluation, at v0.18.0, measured resident memory per small JudyL array outside stress-ng. Its pre-registration declared this a memory census, not subject to the interval rules. That pre-registration predates this suite's `METHODOLOGY.md` and is not committed. `scripts/memprobe.c` builds N JudyL arrays of K distinct keys drawn from `[0, range)`, verifies every value, deletes every key, then calls `JLFA` on every array. After each phase it prints the RSS delta from `/proc/self/statm`, divided by N, and the `JudyLMemUsed` sum divided by N. One binary, compiled against the distro `Judy.h`, ran under each library by `LD_LIBRARY_PATH` (`scripts/memprobe_run.sh`).

*(measured: build host, 2× Intel Xeon E5-2697 v4, ubuntu:22.04 container, libexpanse `82eb56af`, stock libjudydebian1 1.0.5-5; [`results/memprobe_small_arrays_82eb56af.json`](results/memprobe_small_arrays_82eb56af.json), which carries the probe's output lines verbatim. The host attribution comes from the evaluation report; the probe's output records no host facts. One process per shape and arm, no rounds, so no interval.)*

| Shape (arrays × keys, key range) | Stock RSS B/array | libexpanse RSS B/array | Stock `JudyLMemUsed` B/array | libexpanse `JudyLMemUsed` B/array |
|---|---:|---:|---:|---:|
| 100,000 × 1, `[0, 500)` | 47.8 | 4,958.0 | 24.0 | 728.0 |
| 100,000 × 20, `[0, 500)` (`hashjudy` default shape) | 399.3 | 22,128.8 | 376.0 | 1,096.0 |
| 100,000 × 10, `[0, 100,000)` (`hashjudy` big shape) | 207.4 | 21,585.6 | 184.0 | 904.0 |
| 10,000 × 1,000, `[0, 100,000)` | 18,589.7 | 73,223.8 | 16,093.6 | 16,284.4 |
| 100 × 100,000, `[0, 2³²)` | 2,137,415.7 | 2,496,593.9 | 1,865,696.3 | 1,846,093.1 |

The libexpanse column describes v0.18.0, not main: the small-array floor on main is the deterministic `mem_held` accounting in [COMPAT.md](../../COMPAT.md#what-judy1memused--judylmemused-count-and-the-small-array-floor). The stock column is what this record adds, the resident cost of stock libJudy per small array, which no other committed artifact measures.
