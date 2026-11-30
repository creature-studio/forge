# Terminal Workspace P0 — design and acceptance contract

2026-11-28. Approved scope, implementation planning; not an implementation claim.

Product: Your project. One terminal. Prioritize observation, navigation and control, not Agent features, an IDE or a task runner.

## Scope correction: independent shell and project directories

- Project root, Files selection, open document/preview and each PTY cwd are independent.
- cd (including paths outside the project), tab switching, OSC 7 and arbitrary output must NOT change project root, select/expand the tree, open a preview or steal focus.
- No automatic directory/preview following. Keep current explicit file-opening behavior. Directory selection does not open or replace a terminal or preview.
- Explicit Open Terminal Here, Reveal File, or verified file-link clicks remain allowed; an explicit link click is navigation, not synchronization.
- Cwd is passive per-tab metadata from validated local OSC 7 file URIs; show unknown/last reported when unavailable. Do not guess from prompts or silently change roots. No new preview features or cwd-linked preview restoration.

## Existing owners and gaps (source inspection at 4ae5166)

| Area | Reuse | Increment |
|---|---|---|
| Navigation | navigation.rs: NavigationState, RevealRequest, reveal_file_with_focus | explicit location semantics, links, launch directory |
| Terminal | terminal_sessions.rs: tab lifecycle; embedded_terminal.rs: VT parser, OSC title/clipboard, scrollback and selection | passive cwd, retained-output search |
| Change perception | auto_refresh.rs, workspace_changes.rs: coalescing, defer during writes; file/SCM/preview owners | verify invalidation and preserve interaction |
| Persistence | layout_state.rs, WorkspaceNavigation opaque file/SCM snapshots, forge-config recent roots and profiles | durable per-project snapshot |
| Git | scm_state, DiffResume, inline_diff, forge-git workbench | verify mappings, staging and existing conflict UI; fill demonstrated gaps |

Inspect and run acceptance cases before adding features; keyword absence is not proof of missing implementation.

## Axiomatic design: proposed incremental control submatrix

Hold repository/filesystem inputs and explicit user commands fixed. X denotes an intended necessary dependency, not a measured coefficient.

| FR / DP | DP1 PTY facts | DP2 Navigation | DP3 Change policy | DP4 Search | DP5 Git review | DP6 State storage |
|---|---|---|---|---|---|---|
| FR1 Passive cwd/output facts | X | | | | | |
| FR2 Explicit location/terminal launch | X | X | | | | |
| FR3 External refresh | | | X | | | |
| FR4 Search retained terminal output | X | | | X | | |
| FR5 Safe Git review and source reveal | | X | X | | X | |
| FR6 Restore independent project state | X | X | | | X | X |

DP1 supplies facts, never navigation commands. DP2 handles explicit user actions through App and existing owners; no direct panel-to-panel mutation. DP3 schedules refreshes, not selection or shell launch. DP4 queries immutable retained rows; never feeds bytes to PTY. DP5 uses existing Git facts and explicit navigation. DP6 consumes owner-produced DTOs and restores through owner APIs; domain logic never imports storage. Layout/file/SCM state stays independently owned. This is a proposed submatrix, not proof of runtime independence. Existing layout, listing, Git facts and rendering contracts in axiomatic-design.md remain in force. Verify each blank with non-interference tests; no reciprocal imports, feedback loops or generic event bus.

## Implementation and acceptance

### P0-1 Explicit navigation

Reuse NavigationState and existing commands. Location = path, optional line/column and explicit source/focus policy. Resolve against a known base, not unrelated Files selection; reject stale, ambiguous or out-of-scope targets. Passive OSC 7 per-tab metadata cannot dispatch navigation. Open Terminal Here explicitly launches a new tab with selected directory/file parent; no injected cd into running processes. Define profile/explicit cwd precedence. Verified file:line[:column] link clicks are explicit actions; relative paths need relevant trustworthy cwd, including historical ambiguity. Do not silently open outside project or execute terminal text.

Tests: cd inside/outside root, tab switch, split OSC chunks, remote/invalid URI, missing report, stale/ambiguous links, Windows drive and space paths. Passive events leave Files root/selection/document/focus unchanged; explicit launch leaves Files state unchanged.

### P0-2 External changes

Reuse coalescing and deferred refresh. Audit create/delete/modify/rename, Git metadata, pending writes, deep/ignored directories. Preserve selection, logical scroll anchor and focus. Existing deliberate fallback for deleted selected file is allowed. Never overwrite editor drafts; warn about disk conflicts before save. No recursive dependency watch or new monitor panel. Test burst changes, stale workers, concurrent local writes and unrelated external changes.

### P0-3 Workspace persistence

Machine-local versioned bounded project state, separate from global preferences and repository content; normalized project identity including worktrees. Atomic save, independent owner snapshots, safe partial recovery. Restore layout, current panel and Files navigation; Git navigation if valid. Persist terminal order/profile/label and last validated cwd, not output, secrets, commands or live processes. Restore terminal descriptors dormant; start new shell only on explicit activation. No terminal-linked preview. Missing paths/profiles safe fallback or unavailable. Test restart, separate projects, corrupt state, missing paths, multiple instances, narrow windows and no auto command execution.

### P0-4 Terminal history search

One active tab at a time, plain text, bounded retained VT rows, stable logical row and Unicode/wrap mapping. Per-tab search state, count, highlights, next/previous; Escape restores focus, search input not sent to PTY. New output and eviction cannot invalidate selection silently or jump live. No disk log, cross-tab index, regex requirement or second parser. Test CJK/combining characters, wraps, eviction, new output, tab changes, alternate screen, child TUI input, selection. Debounced/bounded scan, no full scan every frame.

### P0-5 Git review

Audit full-file diff, source-line mapping, hunk/line/directory staging, conflicts and destructive confirmation. Reuse existing commands, explicit reveal. Deleted/old-side lines cannot map to unrelated current source. Revalidate diff/index before applying selected patches; preserve unrelated working-tree and staged changes. No rebase automation, Agent attribution or new review panel. Test stale diff, staged+unstaged, renamed/deleted files, conflicts, concurrent writes and focus retention.

## Sequence and release gates

1. P0-1 passive directory/explicit navigation; P0-2 refresh regression.
2. P0-4 search on stable terminal facts; P0-5 Git on navigation/refresh contracts.
3. P0-3 persistence after owner snapshot contracts stabilize.
4. Focused unit + real-terminal tests per package; cargo fmt/test/clippy and existing scripts/check-axiomatic-design.sh gate. Extend disposable-workspace smoke tests. Native Windows/macOS verification separate from WSL evidence.
5. Re-review matrix against code and non-interference evidence before functional commits. Preserve unrelated files. No automatic release.

## Implementation checkpoint

- P0-1: Files/context-root Open Terminal Here is implemented. Explicit directory overrides the configured profile cwd for this launch only. Each PTY stores its last accepted local OSC 7 cwd report; Terminal Guide shows it as a report, not a guaranteed live process cwd. No shell hook installation, no automatic tree/preview sync, no change to existing tab title semantics. Relative terminal output links and unified location mapping remain open.
- P0-2: existing watcher coalescing, deferred refresh and editor external-change safety are retained. Added a non-interference regression for an unrelated file creation while Terminal owns input: active terminal id, focus, project root, selected file and document identity remain unchanged. More scenarios remain to audit.
- P0-3/P0-4/P0-5: no new implementation in this checkpoint; existing Git functionality is covered by the current regression gate.

New acceptance evidence (WSL): native PTY starts in a file's parent directory containing spaces, accepts a subsequent cwd report outside the project without changing navigation, creates an independent second tab, and rejects missing paths. OSC 7 parsing handles chunked streams, per-parser isolation, local host/localhost, percent encoding and invalid/remote reports. The new external-refresh non-interference regression passed. Native Windows/macOS validation remains open.

The code changes preserve the existing owner boundaries: context menu emits an explicit action, App chooses a launch directory, PTY receives it; reported cwd lives exclusively in terminal parser metadata and help presentation reads it. No reverse dependency or automatic navigation action is introduced.

Regression checkpoint: full existing axiomatic-design gate passed (531 unit tests passed, 2 ignored; build and six real-terminal smoke scripts passed). One additional external-refresh test passed separately after the gate's unit-test phase. Full Clippy is blocked by pre-existing cloned_ref_to_slice_refs warnings in forge-fs workspace tests; full rustfmt check reports pre-existing formatting in workspace_filter.rs. These unrelated files were left unchanged.

### P0-4 implementation checkpoint

Terminal search is local to each embedded terminal. Ctrl+Shift+F or the tab-strip slash button opens it; literal case-sensitive search, next/previous, count and highlight operate on a bounded VT snapshot, including wrapped rows and wide/combining cells. The search scans at most one million retained cells and keeps at most 4096 matches; truncated counts have a plus marker. The reader lock is released during the scan. Changed parser revisions invalidate highlights; explicit Enter/arrow navigation refreshes results rather than applying stale coordinates. Search never writes PTY input or dispatches workspace navigation. Losing terminal focus closes the overlay but retains its per-tab query. No new parser, dependency, or persisted log. Scope limitations: no regex, no cross-tab search, no automatic background rescans; native Windows/macOS still unverified. Five new targeted tests passed, including evicted rows, alternate screen, Unicode/wrapping, mouse entry, and input/workspace non-interference. Full regression gate follows separately.

P0-4 regression evidence: 537 unit tests passed, 0 failed, 2 ignored; build and all six axiomatic-design smoke scripts passed. Extended smoke-embedded-terminal.py separately passed real PTY output search via mouse, pasted query, previous hit, Escape and subsequent shell command. Strict Clippy remains blocked by existing preview_state.rs nonminimal_bool and forge-fs test warnings. Exited-terminal search focus and narrow overlay ergonomics remain follow-up items. No commit or release yet.

### P0-1 / P0-5 checkpoint

Explicit terminal location navigation parses displayed path:line[:column] tokens, asks confirmation, resolves relative paths against the project root and rejects missing/outside/symlink-escape targets. Line navigation is implemented; exact column and wrapped path navigation remain open. Git new-side working-tree Diff Ctrl+right-click maps through the existing split rows and compares the bounded full source snapshot against current disk contents. Staged/historical/old-side and deleted rows cannot authorize a source-line jump. Explicit live source navigation reloads the file rather than restoring stale Files preview data. Hunk stage/unstage revalidates the reviewed patch before Git apply; external races between validation and application are still possible. Tests and real PTY Git navigation passed.

### P0-3 revised scope and implementation checkpoint

Workspace persistence is local, project-keyed (SHA-256 of canonical root), versioned, bounded to 1 MiB per state file and atomically replaced. Layout and Files navigation are owner-produced snapshots; terminal metadata is independent in terminals.json. Save on normal quit and workspace switch; not per-render. Restore valid existing project file identities and clamp dimensions; no automated terminal/preview synchronization. The existing normal initial preview behavior remains. The current storage directory is the user's Forge configuration namespace/workspaces/<project-id>/, not the repository.

PTY reports and launch configuration produce a dormant descriptor: current profile ID (not commands/args/env), display label, initial cwd and last accepted OSC 7 cwd. Session owner groups by originating canonical project and tracks closed tabs even after switching projects. F8 without a running visible terminal offers saved tabs; the profile menu also exposes restore. Selecting a record explicitly launches a fresh shell using the current configured/discovered profile, never a persisted command. Missing profile/directory leaves the dormant record intact. Forget discards dormant metadata only. Eight live+dormant slots per project; restore keeps existing global live tab limit. The menu is the first iteration of dormant-tab UI, not automatic tab recreation. Tests cover two independent projects, removed files, corrupt workspace data, cancellation, missing profile/directory, restored PTY cwd and closure across project switch. Real process restart smoke passed. Multiple instances use last-writer-wins atomic snapshots; periodic/crash saves, independent durable Git navigation, native Windows/macOS acceptance and exact tab order across mixed dormant/live entries remain open.

### Next layers

- P0-3.3 opt-in terminal history persistence: extract bounded structured display cells from the existing VT history (no raw PTY log, no replay of captured control sequences). Preserve basic style, wide cells and searchable retained rows. Independent history storage with caps, clear/disable semantics, no history commands sent to the PTY. No save from alternate-screen application frames. Evaluate how to import validated display history into the same existing history/search/selection boundary without a second parser or renderer.
- P0-3.4 OSC 7577 program resume: confirm official current wire format, authentication/freshness requirements and interoperability before implementation. A separate parser/validation record owner, opt-in persistence and explicit user-authorized launch; only allow validated structured argv through a new PTY, never shell eval or automatic command replay. Do not conflate shell cwd, retained output and app-owned state. Program restore remains unimplemented.

### P0-3.3 history restoration checkpoint

Terminal history is default On, independently configurable in Settings (terminal_history).
The VT owner captures bounded printable styled runs from the retained primary screen
and scrollback, at most 2000 physical rows / 512 columns / 1 million cells and 768 KiB
per tab. No raw PTY log. The restore adapter generates only sanitized display text,
SGR and line breaks into the existing parser before the live reader starts. No saved
input, OSC sequences or shell execution is replayed. A separator distinguishes history
from the fresh shell. Terminal metadata/history share the atomic terminals.json record
(up to 8 MiB per project), independently of workspace.json; no per-output disk writes.
History Off skips import and capture and strips history in saved visited projects;
it is not a global secure-erasure operation. Alternate-screen content is not saved.
Exact wrap metadata and reflow on changed terminal widths are not guaranteed; abnormal
process termination and unretained/previously lost history remain out of scope.
Tests: styled Unicode and control rejection, two independent restored PTYs and logical
row copy; real Forge restart restores visible output and finds an older scrollback
marker, then accepts a new shell command. Auto/Ask/Manual and history Off pass the
restart smoke. OSC 7577 application resume is still unimplemented.

### User directory layout (supersedes the older config-directory checkpoint)

All persistent user files live in ~/.forge/ (Windows: the user home directory's
.forge), with an absolute FORGE_HOME override. config.toml, keybindings.conf,
syntaxes/ and workspaces/ use the same root resolver. On ordinary startup, if
the new root does not exist, move the old XDG_CONFIG_HOME/forge or
~/.config/forge (Windows legacy APPDATA/forge) directory as a whole. A failed
move is reported before starting the UI; cross-filesystem moves require manual
migration. An existing new root wins and the old root is left untouched.
No fallback reads from old storage; explicit FORGE_HOME skips migration.

### Stabilization: necessary fixes only

On Linux/WSL, recovery captures the direct child process cwd from /proc at the existing save boundary. The valid process directory takes priority over local OSC 7 and initial launch directory; other platforms retain the existing OSC 7 behavior. This does not identify remote sessions or nested shells. The parser snapshot reads the OSC report and retained screen coherently under one lock; scanning remains outside that lock.

Each canonical project has a nonblocking OS writer.lock. The first instance owns persistence for that project; another instance can read and operate but may not later overwrite the owner's state, even after the owner exits. The file is retained, the OS lock is released on exit. No background polling, periodic saves, state merging or hot-path changes. Tests cover lock contention, independent project locks, denied stale writes, normal release and actual shell cd without OSC 7.

The eight-tab Debug workload previously measured 1.785 s to quit and 0.814 s to restore 16,000 physical rows; no asynchronous persistence overhaul without new evidence. Full-screen primary history preservation, crash checkpointing, remote/nested cwd, native macOS/Windows acceptance and OSC 7577 remain out of scope for this stabilization pass.

### Terminal panel presentation

The shared terminal group persists its maximized flag alongside tab descriptors in terminals.json (missing field defaults to normal). F11 and tab switching continue to use one live panel mode; normal panel height remains owned by LayoutState. Restore applies the saved mode when opening the first terminal, without launching a shell on startup or changing the Auto/Ask/Manual policy. Existing history is not filtered or replayed to the shell. The real restart smoke covers maximum/normal transitions and two tabs.

### Terminal panel visibility

Persist the visible flag alongside the maximized flag. Together these represent hidden, normal and maximized panel states; the normal height remains in workspace.json. On initial startup Auto restores a previously visible saved panel, Ask opens the confirmation menu without starting a shell, and Manual leaves saved tabs dormant. Older snapshots lacking visible default to hidden. Hidden panels never start shells at startup. No periodic saves or extra render-path work.

### Final stabilization fixes

If either persisted record cannot be loaded or has an incompatible version/identity, mark that file protected for the current instance, independently of the other record. Preserve original bytes; normal use and the other valid record remain available. Settings reuses the existing list viewport and keyboard/mouse row offsets, including after a toggle or resize. The ended PTY retains host search via the tab search control; Escape releases the host search focus, and no input is sent to the dead process. Updated the Settings and keybinding smoke scripts to the current UI and added actual restart/ended-PTY edge tests to the regression gate. No new threads, timers or storage format.
