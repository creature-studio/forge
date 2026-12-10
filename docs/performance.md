# Forge performance sample / 本地性能样例

This page records the **local evidence** behind the homepage's performance numbers. It is **not** a cross-platform benchmark or a guaranteed resource limit.

## December 2026: large-repository Git filtering and status lookups

Comparison baseline: `ddee0df` (Forge 0.7.0 plus path opening and opt-in
PTY diagnostics). Results are local Linux x86_64 Release observations, not
a whole-application speedup or a general performance guarantee.

**Real TUI, 8,000 files at the root (4,000 tracked, 4,000 untracked):**
time from Enter on the untracked-files filter to the first correctly filtered
screen, including tmux send/capture overhead. Three launches per binary in
alternating order, with isolated configuration and the same disposable Git repo.

| Run | Baseline (ms) | Indexed (ms) |
| --- | ---: | ---: |
| 1 | 1585.01 | 14.61 |
| 2 | 1529.15 | 16.17 |
| 3 | 1472.90 | 13.07 |
| Median | 1529.15 | 14.61 |

Observed **104.65x** end-to-end speedup for this operation. The benchmark
checks that the correct files are visible, the all-files filter restores the
tracked files, and the repository's porcelain status is unchanged.

**In-process Release benchmark**, 100 expanded directories, half their files
allowed. Three iterations, median time for the previous full-map predicate
and the indexed tree rebuild, including flattening, filtering, row allocation
and index construction. Every resulting row is compared against the reference.

| Visible candidate rows | Matching files | Previous (ms) | Indexed (ms) | Speedup |
| ---: | ---: | ---: | ---: | ---: |
| 2,100 | 1,000 | 93.344 | 0.496 | 188.04x |
| 10,100 | 5,000 | 2324.834 | 2.827 | 822.41x |
| 30,100 | 15,000 | 20923.735 | 7.404 | 2826.16x |

**Git status lookup**, 300 mixed directory, clean-file and changed-file queries
on each snapshot. Five iterations, median, compared to the old exact-prefix
scan. Cold includes construction of the new index; warm reuses it.

| Changed entries | Previous (ms) | Cold (ms) | Warm (ms) | Cold / warm speedup |
| ---: | ---: | ---: | ---: | ---: |
| 2,000 | 1.493 | 0.117 | 0.052 | 12.78x / 28.47x |
| 10,000 | 8.585 | 0.382 | 0.053 | 22.50x / 161.72x |
| 30,000 | 29.937 | 1.175 | 0.054 | 25.49x / 557.27x |

The file filter now borrows exact paths and indexes their component-aware
ancestors once per rebuild. Complexity changes from O(rows × changes) to
approximately O(rows + changes × path depth), with hash lookup overhead.
Directory status aggregation uses a lazy, snapshot-local prefix index, shared
by initialized clones and invalidated by a semantic change to the merged map.
The merged entries accessor is read-only to prevent stale cache mutations.
Direct-path precedence, severity ordering, reveal overrides, hidden files,
and directory-name boundaries retain their original semantics.

Reproduce with an independently saved Release baseline binary:

```bash
cargo test -p forge-app --release --locked benchmark_status_filtered_tree -- --ignored --nocapture
cargo test -p forge-model --release --locked benchmark_directory_status -- --ignored --nocapture
cargo build --release --locked -p forge
python3 scripts/benchmark-status-filter-ui.py /path/to/old/forge target/release/forge
```

These workloads do not measure terminal rendering, arbitrary directory shapes,
cold-disk Git scanning, or peak memory. The added indices consume memory
proportional to unique ancestor prefixes, and the cold-index cost must not
be confused with the warm-cache result.

## December 2026: SCM sticky viewport navigation

SCM already cached its flattened rows before this experiment. The remaining
hot path scanned backwards to locate each sticky ancestor, and scanned the
whole change list for the History boundary during painting. The projection
now computes both once, using the existing invalidation boundaries. Drawing
each pane resolves parent indices relative to its slice, so the separate
History header is not accidentally pinned inside the history body.

Release microbenchmark: 100 viewport layouts near the end of one expanded
folder, height 32, sticky and follow-selection enabled. Five repetitions,
median, with identical scroll anchors, pinned indices and visible indices
asserted for both implementations. Index build includes cloning the benchmark
rows (production moves the freshly built rows into the projection).

| Rows | Index build (ms) | Prior layouts (ms) | Indexed layouts (ms) | Hot-path speedup |
| ---: | ---: | ---: | ---: | ---: |
| 2,003 | 0.108 | 0.111 | 0.006 | 19.43x |
| 10,003 | 0.520 | 0.703 | 0.005 | 129.51x |
| 30,003 | 1.563 | 2.227 | 0.006 | 386.53x |

The displayed times are rounded; speedups use unrounded measurements.
These are layout calculations, not whole frames or end-to-end rendering.
The cached parent vector costs O(visible rows) memory. Index construction
is paid on structural changes; repeated scrolling and painting reuse it.

Reproduce:

```bash
cargo test -p forge-ui --release --locked benchmark_scm_projection -- --ignored --nocapture
```

The existing terminal snapshot benchmark was also run, without modifying
the terminal path. At 200x50 cells, full-copy vs existing incremental capture
was 230088 vs 218 ns idle, 229447 vs 1264 ns for a single character,
235142 vs 53468 ns for a full rewrite, and 235891 vs 2613 ns for scrolling.
This confirms that existing row-stamp reuse already removes most copying
for sparse changes. These numbers are not a new improvement from this patch.
The next terminal experiment should measure cell painting and outer output
separately rather than adding another snapshot cache.

## December 2026: Agent screen-evidence reuse

The existing Agent observation state machine sampled by parser revision.
Cursor moves and changes outside the sampled rows could therefore repeat
text extraction and regular-expression classification. The new implementation
compares the exact VT row identities of the sampled region and its width,
including the profile. It reuses only the detected phase and rule; each
revision still executes the same lifecycle transitions, timestamps, and
completion acknowledgement. Native OSC reports retain precedence. No raw
screen text is retained by the cache. Misses still run the original detector.

Local Release microbenchmark: 1,000 observations, median of five iterations.
The second run also measures misses, modifying one character in the sampled
region before each observation (parser mutation excluded from both timings).

| Profile / size | Unchanged old (ms) | Unchanged cached (ms) | Changed old (ms) | Changed new (ms) |
| --- | ---: | ---: | ---: | ---: |
| Codex 200x50 | 108.162 | 0.063 | 105.644 | 105.876 |
| Antigravity 200x50 | 64.903 | 0.121 | 64.814 | 65.299 |
| Antigravity 240x100 | 162.730 | 0.203 | 162.552 | 165.468 |

An initial independent run measured unchanged-screen speedups of 1468.61x,
412.03x and 655.33x respectively. The changed-screen measurements show
0.2-1.8% additional cost in these specific workloads, rather than a speedup.

Real PTY CPU comparison: four synthetic Codex-profile sessions, hidden by
switching to Files, each writing 1,500 cursor movements paced at 3 ms.
The fixtures do not launch or connect to a real Agent. Each run verifies
that all 6,000 writes complete and that the session display is intact on
return. The baseline binary includes the preceding SCM optimizations but
not this Agent change. Linux /proc process CPU time excludes child processes.

| Paired run | Baseline CPU (ms) | Candidate CPU (ms) |
| --- | ---: | ---: |
| 1 | 840 | 330 |
| 2 | 830 | 330 |
| 3 | 830 | 360 |
| Median | 830 | 330 |

Median frontend CPU time fell by approximately 60.2%; elapsed workload
time was about 4.7-4.8 s in both builds. Idle CPU time for the two-second
sample rounded to zero in both builds, at Linux process-clock granularity.
Context switches during output were not reduced, so this is not evidence
of fewer wakeups. The result characterizes unchanged detection evidence
with active hidden PTYs, not real-model inference, arbitrary streaming
output, memory use, or full-frame rendering.

Reproduce with a saved pre-change Release binary:

```bash
cargo test -p forge-app --release --locked benchmark_agent_screen_detection -- --ignored --nocapture
cargo build --release --locked -p forge
python3 scripts/benchmark-agent-screen-cpu.py /path/to/old/forge target/release/forge
```

## December 2026: terminal pane painting

The committed VT snapshot is still the source of truth. The painter writes
contiguous row slices, resolves ordinary cell styles directly after reset,
and traverses ordered search hits with a forward cursor instead of a binary
search for every cell. Selection, stale-search, dynamic colors and synchronized
frame handling retain the existing semantics. No additional full-frame cache.

Release microbenchmark: seven alternating trials of 100 complete pane
paints, median per paint. The workload mixes SGR, indexed and RGB colors,
Unicode wide and combining characters, and blank cells. The reference is
the prior per-cell coordinate and binary-search painter; the resulting
buffers are compared for equality on each trial.

| Size | Mode | Hits | Previous (us) | New (us) | Speedup |
| --- | --- | ---: | ---: | ---: | ---: |
| 100x30 | Ordinary | 0 | 49.187 | 41.064 | 1.20x |
| 100x30 | Selection | 0 | 60.828 | 58.188 | 1.05x |
| 100x30 | Search | 572 | 124.753 | 49.297 | 2.53x |
| 200x50 | Ordinary | 0 | 164.815 | 136.900 | 1.20x |
| 200x50 | Selection | 0 | 193.720 | 182.657 | 1.06x |
| 200x50 | Search | 1952 | 463.235 | 166.879 | 2.78x |
| 240x100 | Ordinary | 0 | 393.201 | 327.585 | 1.20x |
| 240x100 | Selection | 0 | 440.444 | 412.173 | 1.07x |
| 240x100 | Search | 4096 | 1169.069 | 400.081 | 2.92x |

The synthetic search fixture uses at most the production limit of 4096
matches. The forward cursor is initialized with one binary search at the
viewport start; painting costs O(cells + traversed hits) rather than
O(cells * log(total hits)). Regression tests compare offset panes, dirty
buffers, frozen/held resized snapshots, native and host selections, block
selection, search overlays, and stale search results against the reference.
The actual Crossterm backend generated identical 207024 bytes across five
tested frame transitions, including highlight addition and removal.

These measurements exclude parser work, frame layout, diffing and actual
network latency. Identical output bytes demonstrate preservation of the
tested terminal stream, not a reduction in bandwidth.

Reproduce:

```bash
cargo test -p forge-app --release --locked benchmark_terminal_paint -- --ignored --nocapture
cargo test -p forge-app --release --locked paint_emits_identical_crossterm_diff_bytes -- --nocapture
```

## December 2026: outer ANSI output batching

Ratatui Kit currently constructs the default Crossterm backend with
standard output and does not expose a custom writer through its public
fullscreen entry point. The backend emits many small writes while encoding
changed cells. Forge pins the original MIT-licensed ratatui-crossterm 0.1.2
source with a narrowly scoped non-Windows 64 KiB write buffer per draw.
This does not coalesce frames, change refresh deadlines, remove escape
sequences, or add an underlying flush. Windows retains the original
unbuffered draw policy. On I/O failure, pending output is discarded rather
than implicitly retried by BufWriter drop.

The Release benchmark feeds the same styled synthetic cells directly into
the backend, excluding parser, application layout and network work.
Timing uses /dev/null, with 200 draws per run and the median of three
old/new pairs.

| Changed cells/frame | Previous (ms) | Batched (ms) |
| ---: | ---: | ---: |
| 1 | 0.179 | 0.138 |
| 200 | 2.369 | 1.411 |
| 10,000 | 129.411 | 70.481 |

A Linux strace summary with 100 dense draws and stdout redirected to
/dev/null counted 4312 vs 112 write/writev calls including stderr logging.
A separate raw-PTY test counts stdout calls only and compares SHA-256
digests and stream length across 100 draws:

| Changed cells/frame | Output bytes (both) | Previous stdout writes | Batched stdout writes |
| ---: | ---: | ---: | ---: |
| 1 | 4,700 | 100 | 100 |
| 200 | 88,900 | 100 | 100 |
| 10,000 | 4,337,200 | 4,300 | 100 |

The dense fixture produced exactly the same stream digest in both builds
(3beeed6d88f76183f947f1f2ec867792e342f484ea93c9e096e21e45610659b1).
This is a 43x reduction in stdout write calls for the tested dense
workload, not 43x application speed or 43x less network traffic. It uses
a synthetic backend workload, not actual Forge frame scheduling or a
Remotode network connection. Sparse and single-row draws were already
one stdout call per draw. The bounded buffer costs up to 64 KiB temporary
heap allocation per draw, and the actual PTY throughput may be constrained
by the reader or network.

Reproduction: save the pre-patch example executable, then build the patched
example with the same command and compare:

```bash
cargo build -p forge-app --release --example benchmark-terminal-output --locked
python3 scripts/benchmark-terminal-output-pty.py /path/to/old/benchmark-terminal-output target/release/examples/benchmark-terminal-output
cargo test -p forge-app --test terminal_output --locked
```

The example's "direct" mode uses the backend under test with normal stdout;
the "buffered" mode additionally wraps stdout in an external buffer for
exploratory testing only. Compare "direct" in both builds to isolate the
actual dependency patch.

## December 2026: printable ASCII VT parser fast path

The terminal parser previously performed general Unicode width calculation
and repeated grid lookups for printable ASCII. The new path uses the
guaranteed one-cell width of U+0020..U+007E and updates a single drawing row,
retaining the existing wrapping and scroll callbacks, wide-cell repair,
style, last-character and row-stamp semantics. All other codepoints still
use the original general path. This patch changes neither the 32-byte Cell
layout nor the serialized checkpoint format.

Release comparison: one 200x50 parser with 1000 retained rows, 1200
synthetic lines per input batch, 80 batches per run, median of three
alternating baseline/candidate pairs. Input construction is excluded.
Throughput counts input bytes (including escape sequences and UTF-8 bytes).

| Workload | Bytes per run | Previous (MiB/s) | Fast path (MiB/s) |
| --- | ---: | ---: | ---: |
| ASCII | 17,472,000 | 47.57 | 66.78 |
| ANSI styled | 52,032,000 | 87.47 | 118.75 |
| Mixed Unicode | 21,504,000 | 60.09 | 77.38 |
| Clear/redraw/alternate screen | 8,256,000 | 6.71 | 6.81 |

For each workload the baseline and candidate also emitted a complete
serialized checkpoint after one identical input batch. All four checkpoint
streams compared byte-for-byte equal. Integration tests cover overwriting
both halves of wide cells, REP and combining marks, widths 1/2/8/24,
arbitrary one-byte chunks, scrollback, resize, and alternate screen.

Memory observation: 16 independent 200x50 parsers, each filled to 1000
retained history rows, with no real Agent or UI process. Linux smaps_rollup
reported RSS 108560 KiB before and 108428 KiB after (approximately 106 MiB
in both builds). Private_Dirty was 106900 and 106444 KiB respectively.
This single-run difference is not evidence of a memory optimization.
The existing history-row Arc sharing already avoids deep history copies
on checkpoints and frozen selections; the 32-byte cells account for
roughly 97.7 MiB in the 16000 full-width history rows alone. No history
capacity, display quality, or snapshot semantics were reduced. Further
memory work should evaluate compact immutable scrollback representations
and their resize/search/checkpoint costs rather than discard user history.

Reproduction: save the pre-patch example executable, then rebuild and
compare with the same arguments. Use a disposable output file when
requesting a checkpoint, rather than printing binary bytes to a terminal.

```bash
cargo build -p forge-app --release --example benchmark-vt-parse --locked
target/release/examples/benchmark-vt-parse ascii 1 80
target/release/examples/benchmark-vt-parse ascii 16 1
target/release/examples/benchmark-vt-parse unicode 1 1 snapshot > /tmp/forge-vt-fixture.bin
cargo test -p forge-runtime --test checkpoint --locked
```

These are local parser measurements; they exclude PTY transport, runtime
fan-out, real Agent inference, and whole-application memory.

## December 2026: history memory experiments and adjacent-row sharing

History already trims default trailing cells and shares immutable rows
between clones. Two additional compact representations were prototyped
and rejected: general per-row palettes and a shared default-ASCII table.
On the repeated ASCII fixture with 16 parsers, RSS fell from ~106 MiB to
29.4 MiB and 19.8 MiB respectively, but sustained single-parser throughput
fell from ~66.7 MiB/s to 42.13 and 49.35 MiB/s. The general palette also
increased RSS in the mixed Unicode fixture. An allocation-recycling
prototype for evicted rows was also rejected: re-growing trimmed rows
increased allocator footprint without a reliable throughput gain.
None of these prototypes remains in the source.

The retained implementation uses exact adjacent-row sharing only: when a
row scrolls out, compare it with the most recent retained history row as
it would appear after trimming. Identical wrapped state, cell styles,
contents and unused serialized bytes are required. On a match, reuse the
existing Arc and reset the live row in place. Otherwise retain the original
allocation path. No global hash table, no change to active cells, and no
change to the number of logical rows, eviction callbacks or checkpoint
format. Checkpoint imports are not deduplicated until new output scrolls.

Linux Release benchmark, 16 independent 200x50 parsers, 1000 retained
rows per parser, one 1200-line batch per parser. RSS is smaps_rollup in KiB.
These fixtures intentionally include repeated lines to characterize the
best case and distinct numbered lines to characterize the fallback.

| Fixture | Baseline RSS (KiB) | Shared RSS (KiB) | Baseline fill (ms) | Shared fill (ms) |
| --- | ---: | ---: | ---: | ---: |
| Repeated ASCII | 108560 | 7740 | 94.215 | 55.457 |
| Repeated styled | 108864 | 8052 | 124.877 | 84.847 |
| Repeated mixed Unicode | 108196 | 7672 | 97.143 | 57.599 |
| Distinct numbered ASCII | 108868 | 108800 | 97.484 | 98.966 |

The repeated ASCII fixture saved 92.9% of parser-process RSS; the distinct
fixture had effectively unchanged memory. These numbers do not estimate
real Agent processes or typical mixed-history memory.

Sustained throughput, one parser, 80 batches, median of three paired
Release runs (MiB/s of input):

| Fixture | Before | After |
| --- | ---: | ---: |
| Repeated ASCII | 65.64 | 59.72 |
| Repeated styled | 122.12 | 117.02 |
| Repeated mixed Unicode | 78.05 | 71.38 |
| Distinct numbered ASCII | 69.07 | 68.14 |
| Clear/redraw | 6.99 | 6.90 |

This is a memory/CPU tradeoff: sustained repeated-row comparison costs
roughly 4-9% throughput in these tests, although initial fills are faster
and the distinct-row path was close to baseline. The optimization is
narrowly scoped to adjacent, byte-identical rows, and not a general
compression scheme. Five fixture checkpoint streams compared byte-for-byte
equal to the pre-change binary. Tests exercise full-width shared rows,
different styles, resize, scrolling, frozen snapshots and eviction.

Reproduction:

```bash
cargo build -p forge-app --release --example benchmark-vt-parse --locked
target/release/examples/benchmark-vt-parse ascii 16 1
target/release/examples/benchmark-vt-parse unique 16 1
target/release/examples/benchmark-vt-parse ascii 1 80
target/release/examples/benchmark-vt-parse unique 1 80
cargo test -p forge-runtime --test checkpoint --locked
```

## December 2026: runtime screen observation

The persistent runtime owns the authoritative parser for disconnected
sessions, while the attached frontend uses a local parser for responsive
interaction with the ordered raw PTY stream. This experiment retains both.
It optimizes the separate optional binary frame/view observation API,
not the frontend's raw transport, attachment checkpoint or parser memory.

VT random visible-row lookup now indexes the scrollback deque or live
row vector directly, rather than constructing and advancing a chained
iterator for every requested cell. The binary frame encoder reuses
a bounded per-terminal digest cache indexed by visible row position,
with exact VT content stamp and width checks. It skips encoding only
when the client supplies the same digest. The existing hash algorithm,
row bytes and response metadata remain unchanged. The cache holds
at most the current viewport's row digests, not copies of encoded rows;
archives and checkpoints do not include it.

Release microbenchmark: 50 observations per trial, median of five trials,
with 1600 synthetic output lines to populate history. Before/after runs
used the same fixture and identical request sequences. Times are local
microseconds per frame and exclude socket and frontend rendering costs.

| Viewport | Request | Before (us) | After (us) | Body bytes |
| --- | --- | ---: | ---: | ---: |
| 200x50 | Full | 253.772 | 126.863 | 109607 |
| 200x50 | Unchanged | 249.716 | 3.716 | 0 |
| 200x50 | History | 281.031 | 131.980 | 109800 |
| 240x200 | Full | 1184.795 | 607.489 | 525375 |
| 240x200 | Unchanged | 1176.678 | 14.688 | 0 |
| 240x200 | History | 1566.784 | 637.543 | 525600 |
| 512x512 | Full | 6429.311 | 3252.187 | 2860591 |
| 512x512 | Unchanged | 6320.995 | 35.593 | 0 |
| 512x512 | History | 10227.158 | 3355.160 | 2861056 |

Unchanged frame generation is 67-178x faster, full encoding about 2x,
and the history fixture 2.1-3.0x. Output lengths are unchanged; these
numbers are not an end-to-end speedup or measured bandwidth reduction.
The 512x512 fixture exercises the runtime's supported size limit, not
a typical terminal viewport. The cache introduces O(visible rows) bounded
digest metadata, and does not remove either parser.

Regression coverage compares cached and fresh frame bytes and metadata,
including scrollback, viewport resizing, alternate screen, different
client digests and clearing history. Indexed cell access is compared
against the original visible-row iterator.

Reproduce:

```bash
cargo test -p forge-runtime --release --locked benchmark_runtime_observation -- --ignored --nocapture
cargo test -p forge-runtime --locked cached_frame_matches_fresh_encoding_across_viewports_and_clients
```

## Observed sample (Forge v0.3.3)

| Measurement | Local observation |
| --- | --- |
| Time until root file list appears | ≈39–40 ms (median of three launches) |
| Idle resident memory (RSS) | ≈14 MiB (median of three samples, release build) |
| Release executable size | 17,231,256 bytes ≈ 17.2 MB |

The run used a local Linux x86_64 machine, an already compiled `target/release/forge` binary, an **already warm filesystem cache** and a disposable, clean Git repository containing `README.md` and `src/` with **1,200 tracked files**. The source directory was **not expanded** at measurement time. The measured startup interval is from `tmux new-session` to the first terminal capture showing the populated root list, and it includes tmux process startup. RSS was read from `/proc/<pid>/status` after approximately half a second of idle time. Tests were repeated three times and medians reported. These values describe **this one sample only** and do not characterize worst-case performance, large expanded trees, peak memory, cold-cache startup, or other devices.

## Reproduce

```bash
cargo build --release -p forge
python3 scripts/benchmark-homepage.py
```

Requirements: Linux, Python 3, Git and tmux. The script creates a disposable sample repository in a temporary directory, launches Forge in an isolated tmux socket, reads its ready screen and RSS, closes sessions and cleans up. It doesn't write to your own repository or configuration.

## Architecture behind the characteristics

- Native compiled Rust TUI, not a packaged web app or Electron renderer.
- Background jobs and bounded concurrency keep file previews and Git operations off the main draw path.
- Lazy previews and shallow folder watchers avoid recursively reading or watching every unexpanded dependency tree when first opening a workspace.
- A single terminal workspace integrates navigation, source preview, Git changes, history, staging and local Shell sessions.

Performance varies with repository size and Git status, syntax-highlighted files, machine speed, filesystem, terminal, cache state, enabled features and build profile. If you need comparable figures for a benchmark suite, record cold and warm launches, percentiles, peak RSS, and the environment explicitly.

---

## 中文说明

首页展示的启动速度、RSS 内存和二进制体积来自**一台 Linux x86_64 机器上的本地样例**，不是所有机器均可达到的性能承诺。样例仓库的 `src/` 下有 1,200 个已跟踪文件，但测试时尚未展开该目录，文件系统缓存已预热。使用 Release 可执行文件，重复 3 次并取中位数：根目录首次显示约 39–40 毫秒、空闲 RSS 约 14 MiB、二进制约 17.2 MB。启动时间包含 tmux 新建会话的时间；RSS 于启动后大约半秒采样。不同环境、冷启动、大文件和展开后的目录可能有明显差异。可运行上面的 Python 脚本复核。
