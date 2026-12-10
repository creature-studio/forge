# Cumulative performance audit — December 2026

## Scope and reproducibility

Baseline: local saved Release binary for ddee0df, the checkpoint before the
performance series. Candidate: cumulative uncommitted changes, Linux x86_64
Release. Both binaries run on the same node. No production sessions or
configuration are replaced. This audit is not a release or a claim that the
whole application is 100x faster.

Raw observations: target/perf-baseline/audit-e2e.txt (local generated data).
Individual benchmark methods, source and limitations: performance.md.

## Actual application measurements

Three alternating baseline/candidate runs on the same disposable Git fixture,
8000 files (4000 tracked, 4000 untracked). Time to the correct filtered pane,
including tmux IPC and capture:

| Pair | Baseline (ms) | Candidate (ms) |
| --- | ---: | ---: |
| 1 | 1564.70 | 13.75 |
| 2 | 1411.66 | 20.57 |
| 3 | 1458.75 | 12.95 |
| Median | 1458.75 | 13.75 |

106.05x observed improvement. Repository status unchanged after each trial.

Four synthetic hidden Codex-profile PTYs, 6000 cursor movements in total,
three alternating paired trials. Forge frontend CPU time only, excluding
child processes:

| Pair | Baseline (ms) | Candidate (ms) |
| --- | ---: | ---: |
| 1 | 750 | 240 |
| 2 | 820 | 350 |
| 3 | 690 | 310 |
| Median | 750 | 310 |

58.7% less frontend CPU; median elapsed workload 4.71s in both builds.
The 2s idle CPU samples rounded to zero for both. Active context switches
did not fall (median 10545 vs 11716). No inference speed or wakeup reduction
is established.

Editor PTY: 20 samples at each position, then a 100-key burst at 120/s.
One suite per binary; not sufficient to establish small regressions or
improvements.

| Format / position | Baseline median (ms) | Candidate median (ms) | Baseline p95 (ms) | Candidate p95 (ms) |
| --- | ---: | ---: | ---: | ---: |
| txt start | 1.16 | 1.46 | 1.63 | 1.70 |
| txt end | 0.78 | 0.84 | 1.68 | 1.54 |
| ts start | 1.54 | 1.56 | 2.29 | 1.99 |
| ts end | 1.49 | 1.51 | 1.91 | 2.10 |
| rs start | 1.46 | 1.41 | 1.91 | 1.97 |
| rs end | 1.43 | 1.61 | 2.01 | 2.50 |

All input preserved in every burst; queue+save 5.31–8.78 ms candidate.
Some measured editor latencies increased; no claim of improvement or
statistical equivalence. Release binary size 21516544 -> 21539192 bytes
(+22648 bytes, ~0.105%).

## Implementation review and release risks

| Change | Disposition | Invariant / maintenance issue |
| --- | --- | --- |
| AllowedScope and Git directory status | Keep | Ancestor components and severity; entries immutable externally; index invalidation on mutation |
| SCM projection | Keep | Existing structural cache owns parent links and history split; slice-relative parents |
| Agent evidence | Keep | Profile + width + row stamps; lifecycle transitions still applied |
| Terminal pane painting | Keep | Full buffer and output byte equivalence; selection and search semantics |
| ANSI output batching | Keep with explicit upstream review | One additional MIT vendor patch; 64 KiB temporary buffer; Windows unchanged |
| Printable ASCII VT path | Keep with explicit upstream review | Must track generic wrap, wide-cell, REP and style semantics |
| Adjacent history sharing | Conditional benefit; verify representative workload before release | Synthetic repeated history RSS -92.9%; unique logs unchanged; sustained repeat parsing -4–9%; no history loss |
| Runtime visible-row lookup and frame digests | Keep | Digest cache width and row stamp; unchanged wire format; not default raw PTY frontend acceleration |

No general history compression retained. Two compression prototypes and
allocation recycling were rejected. Existing authoritative runtime parser
and local frontend parser remain; no elimination of dual state was proven.
Review of row stamps confirms wrap and mutable-cell access invalidate
stamps, and row reset restores default cells. Directory severity is a
strict ordering. Existing differential tests are still required at each
dependency update.

## Validation and release gate

Final candidate suite: 706 passed, 0 failed, 11 ignored (manual
benchmarks/tests; not counted as passes). Linux Release build, strict
workspace Clippy, formatting and Windows GNU cross-check passed.
Runtime view, persistent frontend reconnect after SIGKILL and PTY trace
smoke were previously verified.

The four historical smoke failures have now been resolved and rerun:

| Script | Updated coverage |
| --- | --- |
| smoke-search.py | Real tmux screen, current content-search entry, filename results, regex and errors, debounce cancellation and watcher refresh |
| smoke-sticky-scroll.py | Current command palette, Ctrl+Q exit, persisted setting and Files/Git sticky hierarchy |
| smoke-sticky-wheel.py | Respect narrow changes-pane sticky height cap; retain directory ancestors and restore section header on Home |
| smoke-embedded-terminal.py | Separate Files/Agent desktops, focus and paste isolation, terminal output search, independent shells, Ctrl+C and source-line reveal |

All four exit successfully. These changes update integration tests to the
current UI; no runtime performance implementation was changed during this
stabilization pass. The former docked-terminal maximize assertion was
removed because Agent desktop intentionally does not implement that
interaction. The existing session identity assertions remain.

Remaining release limitations: representative real Agent mixed-history
measurements, native Windows/macOS UI and actual Remotode network latency
and bandwidth have not been independently measured. Adjacent history
sharing still has the documented workload-dependent CPU/memory tradeoff.
No commit, push, tag, install or restart was performed in this audit or
stabilization pass.

## Repeat the comparison

```bash
old=target/perf-baseline/forge-ddee0df
new=target/release/forge
python3 scripts/benchmark-status-filter-ui.py "$old" "$new" --runs 3
python3 scripts/benchmark-agent-screen-cpu.py "$old" "$new" --runs 3
for b in "$old" "$new"; do
  env -u FORGE_PTY_TRACE -u FORGE_PERSISTENT_TERMINALS FORGE_HOME=$(mktemp -d) \
    python3 scripts/profile-editor-latency.py --binary "$b" --samples 20 --burst 100 --rate 120
done
```
