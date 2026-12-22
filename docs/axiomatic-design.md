# Forge: axiomatic design and independence contracts

This document defines the application-layer decomposition used when changing
Forge. It is a design contract, not a numerical measurement of the entire
implementation. The independent axiom concerns changes to design parameters
with other parameters and domain inputs held fixed. A real file write changing
Git status is a required domain consequence, not itself a design defect.

## Functional requirements and design parameters

The CLI shares a bounded readiness check across `agent start` (no assignment),
`run` (new assignment) and `resume` (original controller and child only).
The session launcher owns profile and parent validation. Agent awareness
recognizes the composer and interaction panels. Runtime frames include OSC
7501 state at the same revision. Busy, blocked or error signals veto automated
input for dispatch and wake. An idle signal alone cannot enable delivery.
New Workers must have no input. Explicit resume samples a new input epoch
after manual intervention. The Runtime checks the revision and epoch
under its enqueue locks. A changed screen can delay or prevent submission,
but cannot authorize input or alter an existing draft. The tracked task ledger
owns cancellation, submission intent and receipt recovery. A negative guard
receipt means no enqueue. A lost receipt remains uncertain. Creation and
task registration are separate operations, so inspect sessions after an
ambiguous launch. No journal lock spans a Runtime call.

Custom Agent registration belongs to the terminal profile registry. The
wizard checks executable availability without running it. Config updates
compare the edited profile against disk and replace the file atomically.
The App drops cached discovery and pending results after a successful save.
Running terminals keep their original identity and launch arguments.

Leader instruction loading belongs to `orchestrator_launch`. Only an explicit
controller launch reads `leader_args` and expands the role into a single
argument. Manual mode sends no terminal input. Ordinary and Worker launches
keep the base arguments. The custom Leader PTY test in
`scripts/smoke-orchestrator.py` checks profile discovery, argument boundaries
and survival of a running controller after profile removal.

Worker feedback has two independent outputs. The runtime advertises reminder
support in HostInfo while the pump is alive. Dispatch with `--wake` requires
that capability before task registration or terminal input.
The sidebar reads a workspace-scoped projection of recorded unread reports
on a blocking worker, checking the workspace again
before applying it. Session IDs bind each notice to its original owner.
The projection does not deliver PTY input, collect file reports or advance
acknowledgements. The orchestrator smoke test checks questions, submissions
and acknowledgement while the fixture has no recognized prompt, then checks
that a reminder reaches the idle Leader without consuming the report.

**Session closure and loss.** FR5 must distinguish detaching, draining,
archiving and explicitly closing an owned PTY. The host owns the exit
status and parsed EOF, and advances its registry cursor on both transitions,
never on normal output. Saved-session UI and launch limits consume the same
snapshot. A legacy host without EOF retains its prior exit-only behavior.
On Linux the wait lock protects the original leader while enumerating jobs.
Before natural reap, the host pins same-session jobs via pidfds, not numeric
PIDs. Explicit Close checks membership again before signalling handles.
After reap, a rescan may include late forks only if a previously pinned
member is still alive in the same SID at the end of enumeration. Without
that witness, the numeric SID alone cannot authorize a kill. The final
scan only checks for remaining live jobs; it never sends signals. If safe
handles are unavailable, a live job remains unverified, or the PTY stays
open, retain the record and allow retry. This can consume a retention slot.

Scope is Linux PTY session membership, not an arbitrary process tree or
cgroup. The `late-fork-pty` and `late-fork-redirected` tests cover jobs
created after reap with and without open slave descriptors. In the
`late-fork-orphan` case all older handles have exited; Close reports
unverified even with EOF, then succeeds on retry after the orphan exits.
Jobs in another SID (including a pinned job that called `setsid` before
Close) are deliberately left alone. There is no cgroup boundary or
cgroup-wide termination; a cgroup change by itself does not change SID.
On other platforms only direct-child termination and stream EOF are
checked; no non-Linux process-tree guarantee was tested.

FR5→orchestration is a one-way observation: after freezing pending IDs,
the daemon reuses the current registry revision on its existing file-report
tick; batch results take an authoritative List after freezing the IDs.
The journal ingests any valid final file report before recording loss.
A worker exit is evidence of interruption, not a report or permission to
replay input. Delivery uncertainty and requests for cancellation survive.
Exercise with "python3 scripts/smoke-terminal-lifecycle.py" after building
the host example, and "FORGE_TEST_WORKER_LOST=1 python3 scripts/smoke-orchestrator.py"
after building Forge. The fixtures use isolated PTYs and local scripts, not
configured providers.

The shared task folder belongs to `agent/local/team.rs`. Initialization
creates the brief and results directory without replacing existing work.
The immutable assignment records the optional team name. Snapshot creation,
file reports, findings and decision publication derive their directory from
that assignment. This keeps replies bound to the dispatch even if the
Leader changes the brief. Unnamed assignments retain the original outbox.
Both entry points maintain the two generated-directory rules in
`.forge/.gitignore` under a file lock. They preserve custom entries and leave
the project root ignore file alone. The parallel snapshot test checks directory isolation and
Git visibility. The orchestrator smoke test exercises the reply round trip.

Team preferences are user-owned Markdown outside Skill installation.
`agent preferences` resolves the workspace from the caller session and reads
each source independently on demand. The Leader interprets the text during
planning. Reading preferences leaves launch arguments, task state and
Worker prompts unchanged. The orchestrator smoke test checks both sources.

Model selection for new orchestrated sessions belongs to the native launch
arguments in `session_ops::apply_model`. Controller startup reads only
`leader_models`. Worker creation resolves an explicit request before
`worker_models`. Ordinary terminal launches and existing sessions are independent
of these settings. OpenCode's model flag requires its mini interface, which
can affect prompt recognition. Keep the existing wake checks conservative.

| FR | Required capability | Primary DP / ownership |
|---|---|---|
| 1 | Identify and access the workspace and its file scope | FilesState, FileFilter, forge-fs |
| 2 | Read and change repository state | forge-git, ScmState |
| 3 | Edit a document and persist its contents | EditingState, text document service |
| 4 | Index and query workspace content | ToolsState search/index state, forge-fs |
| 5 | Run and retain independent terminal sessions | TerminalSessions, EmbeddedTerminal |
| 6 | Assign input to exactly one active owner | InputContext, modal precedence, input_router |
| 7 | Reveal and present a requested file/diff without stale handoffs | NavigationState, PreviewState |
| 8 | Arrange and resize the workbench | LayoutState, PanePlan, forge-ui |

The intended control contract, for this ordering, is shown below. X indicates a
permitted functional dependency, not a Rust import or an event subscription.
Inputs from the shared filesystem, Git repository and explicit user actions
are held fixed when judging changes to DPs.

| FR / DP | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 |
|---|---|---|---|---|---|---|---|---|
| 1 | X | | | | | | | |
| 2 | X | X | | | | | | |
| 3 | X | | X | | | | | |
| 4 | X | X | | X | | | | |
| 5 | X | | | | X | | | |
| 6 | | | X | X | X | X | | |
| 7 | X | X | X | X | | X | X | |
| 8 | X | X | X | X | X | X | X | X |

FR4 may use a Git status snapshot for status-filtered results. FR6 uses
immutable mode/focus inputs from active owners. FR7 combines explicit reveal
requests with document/SCM state. FR8 consumes presentation inputs; changing
geometry must not issue file or Git mutations.

The table is a **target**, not proof that every application path already
satisfies the independence axiom. In particular App still orchestrates shared
FilesState, ScmState, PreviewState, EditingState and ToolsState. Preview rendering
also receives viewport geometry; the semantic preview requirement and its
layout-dependent presentation must be distinguished. Prove independence at
the chosen FR granularity by perturbing a DP and checking other FR invariants.

## Remaining functional coupling (second review)

The original eight-row target is not the measured design matrix. In particular,
FR1's *status-filtered presentation* explicitly consumes DP2's snapshot;
explicit reveal consumes a path and changes the Files selection; FR6 uses the
Find state and the focused pane. FR7's screen-row representation depends on
DP8's viewport. These requirements must not be erased simply to obtain a
triangular drawing. Keep the workspace identity, document identity, source-line
anchor and underlying repository independent of presentation changes. Treat
user-requested activation/reveal and changed shared data as named coordination
inputs. A full quantitative FR-DP independence assessment is still open.

## Enforcement in code

- TerminalSessions owns tab lifecycle and private inactive sessions. Only the
  active PTY receives input; hidden tabs remain alive. EmbeddedTerminal owns
  its visibility and focus setters. Workspace pane focus is the saved return
  target, not a competing PTY focus flag.
- Terminal render snapshots are row-granular. vt100 (the parser model) owns a
  per-row content stamp: any row mutation resets it, and it is assigned lazily
  and uniquely, never serialized, and preserved when rows move (scroll, IL/DL,
  scrollback viewing, clones). EmbeddedTerminal's `snapshot` module owns only
  the committed copy the renderer reads: unchanged rows keep their cells, moved
  rows are moved, only new content is cloned under the parser lock. Stamps are
  read-only identities, so the renderer cannot write parser state, and the
  PTY wire protocol, DECSET 2026 gating, frozen selection and checkpoint
  format are unchanged. Stamping is conservative (a rewrite with an identical
  value still counts as a change); a missed stamp reset would show as stale
  rows, which the randomized full-snapshot equivalence test guards.
- LayoutState owns size preferences and computes an immutable PanePlan. Its
  resize methods do not have access to App, Git, file I/O or PTY sessions.
- InputContext resolves key ownership from a snapshot, while App adapts actual
  state to that context. Keyboard and mouse share modal ownership. Ordinary
  keys, paste and terminal cursor use the same typing owner. Explicit pointer
  handoffs make Find passive when a PTY is focused, or release the PTY when
  Find is focused; neither destroys the other state. A Terminal activity click
  is a direct command rather than a synthesized key routed through Find.
  Workspace modal handlers share the same routing entry points; the commit
  composer remains component-local.
- FileFilter derives a shared file/search scope from explicit, read-only Git status.
  ToolsState owns cancellation, generation invalidation and index/context cleanup.
  Accepted Git snapshots rebuild the filtered tree and invalidate search only
  when the effective allowed-path set changes. Canceled, stale or equivalent
  snapshots do not invalidate search. Losing the repository clears the active
  status-filtered scope.
- FilesState owns tree rebuilding, explicit reveal filtering, selection restoration,
  compact expansion and selection movement. Rebuilds use one filter snapshot
  and an explicit viewport height, without requiring App or I/O.
- PreviewState owns content acceptance, refresh scroll preservation, source-line
  reveal and diff cache installation. The workbench supplies an explicit
  document identity, not a live file-tree selection predicate, and handles
  the resulting search/focus effects. PreviewState also owns its
  frame preparation, content mapping, presentation caches, scroll clamping
  and selection capture. It accepts explicit viewport/theme inputs and returns
  geometry; it cannot issue workspace/Git mutations. Code reflow preserves
  the semantic source-line anchor where viewport bounds allow. Formatted
  Markdown is not assigned a fictitious source mapping.
- EditingState owns asynchronous load/save completion and dirty-state transitions.
  Successful saves report a typed result; App coordinates external refreshes.
- ScmState owns Git sidebar row selection, ancestor expansion and asynchronous
  stage/unstage transfer reconciliation. It accepts a borrowed history view
  and compact-folder preference, not App or file/terminal state.
- PathPicker owns directory navigation, selection mode and visibility/filter policy.
  The tools panel schedules one directory read at a time and drops cancelled
  results when the picker changes location or closes. Filtering operates on
  the loaded snapshot. Browsing does not switch the workspace or change its
  Git/terminal state; App commits the chosen path through workspace navigation.
- NavigationState owns an atomic path/line/focus request and per-worktree
  navigation snapshots. Unrelated completions cannot consume that request;
  workspace switches clear pending navigation. An explicit file selection
  cancels a previous reveal. FilesState owns the ancestor expansion and
  selection operations used by reveal. Navigation supplies path and viewport,
  not mutations of tree fields. Sidebar visibility returns an explicit
  transition. App coordinates the explicit focus handoff; changing sidebar
  visibility does not request a Git snapshot. Git activity entry is a user
  command and can request a refresh independently of visibility.
- WorkspaceChange is the boundary for successful file saves, Git writes,
  tools writes and watcher notifications. App's coordinator applies the
  refresh actions. A pure refresh planner uses only an immutable presentation
  snapshot, and the deferred queue owns its merge/drain lifecycle. Deferred
  notifications are coalesced while writes are
  pending, bounded to 512 distinct paths, and flushed after job completion.
  Workspace changes discard deferred notifications from the previous root.
- Inline Diff Peek owns source-line projection, the selected reviewed hunk
  and toolbar geometry. Independent contiguous changes are projected from
  the immutable original Git hunk; adjacent context does not set the write
  scope. Row selection maps to original patch indices and the model transforms
  those rows into one atomic patch. Projected source coordinates are never
  used as write authority.
  Toolbar hit testing emits typed actions; App uses existing serialized Git
  writes and confirmation; the CLI validates the original patch before
  applying it. Discard completion explicitly refreshes the affected preview.
  Navigation reuses the paginated overview jump, independent of Git writes.
  The UI does not start Git subprocesses during rendering or mouse movement.

### Compile-time state ownership (third review)

FilesState, ScmState and PreviewState are declared inside their owning
modules instead of the App parent module. Rust privacy now prevents sibling
modules from writing file refresh anchors, reveal overrides, compact-folder
continuations, Git transfer requests and deferred refresh flags, and the
split-diff render cache/row count. NavigationState's pending diff resume is
also private; its one-shot matching/consumption is owned by NavigationState.
WorkspaceNavigation composes opaque FileNavigation and ScmNavigation
snapshots. Each owner restores its own navigation state, clears transient
click/transfer state, and preserves the scheduler handoff needed to finish
in-flight status reads safely. A subset of presentation and job fields remains
visible to App; this is an incremental compile-time boundary, not a claim of
complete encapsulation or an empirically measured triangular matrix.

### Raw data, document identity, and layout independence (fourth review)

The old FR1 conflates filesystem access with Git-aware filtering. Split it
into the raw listing requirement and the projected file-list requirement;
removing Git-aware filtering is not an acceptable way to eliminate a matrix
entry. For the following *control submatrix*, hold explicit user commands,
shared filesystem contents, and repository inputs fixed. A blank denotes an
intended absence of control dependency, not universal measured zero:

| FR / DP | Raw listing | Git facts | File projection | Document state | Layout |
|---|---|---|---|---|---|
| Raw listing | X | | | | |
| Git facts | X | X | | | |
| Filtered file projection | X | X | X | | |
| Open document identity/content | X | X | X | X | |
| Display geometry | X | X | X | X | X |

This ordering is a refinement of distinct capabilities, not a relabeling of
an unchanged coupled matrix. The code changes supporting it are:

- FilesState owns a private workspace root and raw directory cache. A listing
  for an out-of-workspace path is rejected. A Git snapshot changes the
  projection only, not raw listings or workspace identity.
- Explicit workspace initialization is separate from ordinary refresh. Empty
  filtered results are not a workspace transition. A document opens by an
  explicit path/kind request; its current read handle, identity and page
  offset determine result acceptance. Passive file-list changes do not open
  another document. The active document has a separate shallow watch target
  even when its directory is collapsed or excluded from the projection.
- Sidebar geometry/visibility no longer schedules Git reads. Watch events,
  explicit refresh/activity commands and bounded periodic status reconciliation
  own freshness. For known repositories the periodic check has a 15-second
  minimum interval after completion and never queues an overlapping periodic
  read. Equivalent periodic snapshots do not reload a Diff; other snapshots
  retain the selected change identity where possible. The polling cost on
  very large repositories has not yet been benchmarked. A status snapshot is
  not a full diff-content fingerprint: watched document/index events and
  explicit refresh remain responsible for same-status content changes.

Direct regression evidence: Git scope changes preserve raw listings and the
open document; filtering while a document loads and subsequent refresh/paging
preserve that document; changing sidebar visibility schedules no status scan;
periodic reconciliation detects an external edit even while hidden and keeps
unrelated Diff position; document-watch filtering is path-scoped. The original
eight-row matrix still contains necessary status-filtering and explicit reveal
interactions. Focus/Find, pointer hit testing, and viewport-dependent rendering
also need their own FR definitions and perturbations. This five-row contract
is not proof that the full eight-row functional matrix is triangular.

### Mouse hit-testing boundary (fifth review)

The mouse_hit module reads the existing last-frame PaneLayout through a
borrowed HitGeometry view, and returns typed pane/header/Find targets,
overview coordinates, scrollbar candidates, and terminal body/tab regions.
ListHitGeometry maps visible/sticky rows to their original indices using
only the rectangle, scroll offset, borrowed sticky indices and row count.
Hit testing does not execute commands, schedule jobs, copy file/Git buffers,
or introduce another geometry cache. Input dispatch retains modal precedence,
activity press/release semantics and the existing gesture capture owners.
The scrollbar path now checks its painted lane before constructing the
scrollbar model, avoiding unnecessary SCM row generation or preview length
calculation for ordinary clicks. No new per-frame work is introduced.

This establishes a read-only geometry-to-input boundary for the migrated
workspace hit targets. Geometry is still a necessary input to mouse routing;
modal-specific controls, inline diff, splitter and drag handlers keep their
own capture/hit logic. The rendered row indices still rely on the current
list projection. Full input/layout independence and performance improvements
must not be inferred solely from this extraction; runtime CPU/latency and
cross-platform measurements remain outstanding.

### Pointer ownership, SCM projection and preview presentation (sixth review)

- Input routing has one typed handoff for Workspace, Find and Terminal. Modal
  precedence is unchanged. The existing Find and PTY focus fields remain the
  component projections, not a second independently stored focus owner.
- The pointer router resolves active gesture ownership from the component
  states before fresh hit testing. Preview selection and scrollbar drag now
  receive their continuation/release even over a PTY or an overview ruler.
  A new press supersedes a lost release; hiding a terminal cancels its capture
  and sends a native release to a child when needed. Modal controls retain
  their local gesture behavior. No additional global capture flag is stored.
- ScmState owns private status and expansion inputs; HistoryState owns private
  history row inputs and their revision. The flattened row projection is
  cached by revision, loading state and compact-folder mode. Status replacement,
  workspace restore and expansion mutations invalidate it. An Arc slice is
  shared by input, selection, decorations and the renderer without copying
  paths or rebuilding the tree on scroll. A short cache-only Mutex satisfies
  ratatui-kit's Send + Sync requirement. No I/O occurs under that lock.
- PreviewPresentation groups screen offsets, wrapping, selection and render
  caches; PreviewNavigation owns source-line/byte jump intent and a refresh
  anchor. Same-file refresh and subsequent reflow restore the original source
  line and wrapped-row displacement where the new content permits. Document
  payload and I/O identity remain separate from these presentation fields.
- Synchronous terminal-event handlers use write_no_update: ratatui-kit 0.10.3
  already renders after dispatch. Background completion and PTY notifications
  retain reactive wakeups. Idle notification ticks skip no-op writes, empty
  mark sets skip row decoration work, and code view avoids redundant Markdown
  preparation and a second source-row cache check.

Representative tests cover cross-pane drag/release, lost-release replacement,
row-cache identity and invalidation, and source-line preservation across a
same-file refresh and viewport resize. This does not prove all FR-DP matrix
entries. No end-to-end CPU, memory or input-latency improvement is claimed
without a before/after benchmark. Formatted Markdown remains display-row
based; exact byte preservation for arbitrary code edits is not guaranteed.

## Regression gates

Run `cargo test --workspace` and `git diff --check`. For Linux/WSL, run
`bash scripts/check-axiomatic-design.sh` to build and execute the isolated
real-terminal suite as well. The script uses temporary configuration and
private tmux sockets; tmux is the test harness, not a Forge runtime dependency.

Relevant tests include:

- `input_owner_is_independent_of_unfocused_domain_state`
- `typing_owner_matches_ordinary_keys_for_every_focus_combination`
- `find_terminal_pointer_handoff_has_one_typing_owner`
- `modal_mouse_cannot_focus_find_behind_it`
- `independent_splitters_do_not_change_each_others_preferences`
- `pane_plan_uses_only_geometry_and_focus_inputs`
- `newer_reveal_owns_line_and_focus_and_ignores_old_completion`
- `workspace_change_clears_pending_navigation`
- `workspace_restore_owns_selection_and_clears_transient_gestures`
- `worktree_restore_preserves_navigation_not_status_or_pending_transfer`
- `tabs_keep_panel_maximization_and_background_sessions_unfocused`
- `embedded_terminal_tabs_keep_sessions_and_close_independently`
- `saved_file_invalidates_search_index_without_watcher`
- `git_status_is_an_explicit_optional_filter_input`
- `layout_and_terminal_perturbation_preserves_file_git_and_search_state`
- `search_cache_invalidation_preserves_workspace_git_layout_and_preview`
- `source_line_is_preserved_across_width_and_wrap_changes`
- `reveal_expands_ancestors_and_selects_path_without_navigation_or_app`
- `git_scope_changes_are_the_only_status_driven_search_invalidation`
- `git_scope_changes_do_not_modify_raw_file_tree_or_open_document`
- `empty_or_changed_file_projection_cannot_reset_open_document`
- `sidebar_and_periodic_git_status_do_not_reset_unrelated_diff`
- `open_document_watch_is_path_scoped_not_tree_scoped`
- `filtering_and_selection_are_independent_of_app_and_io`
- `refresh_preserves_scroll_but_new_document_resets_it_without_app`
- `unrelated_file_and_diff_mode_reject_late_results`
- `save_completion_owns_dirty_and_close_state_without_app`
- `transfer_tracks_path_not_row_without_app`
- `stale_snapshot_retains_transfer_until_final_refresh`
- `save_policy_is_independent_of_history_and_existing_diff`
- `git_and_tool_refresh_policy_uses_only_relevant_inputs`
- `deferred_changes_remain_owned_until_writes_complete`
- `external_notifications_merge_paths_and_metadata_without_unbounded_growth`
- `unrelated_external_change_is_not_lost_during_local_write`
- Existing preview preservation, stale completion, modal key routing, Git
  refresh, scrollbar and worktree isolation tests.

New features should identify their FR, primary DP, required domain events and
state owner before adding code. Prefer adding a typed event or narrow method
over reaching into another feature's mutable state. Do not add a second
refresh or focus path as a fallback.

The information axiom is not quantified here: success probabilities and
acceptable tolerances have not been measured. Cross-platform real-terminal
interaction still needs platform-specific acceptance tests.


## Acceptance evidence (2026-11-27)

The application-layer refactor and the following representative independence
checks were exercised on the Linux/WSL development node. The tests use
disposable repositories and PTYs.

| Perturbed DP | Observed invariants / integration evidence |
|---|---|
| Workspace/filter | Filtering preserves path identity; explicit reveal and compact ancestry remain available. |
| Git | Staging and unstaging follow the selected path; another staged file is untouched. |
| Editor | Save completion owns dirty/close state; undo and redo save the expected bytes without staging files. |
| Search | Cache invalidation preserves Git, workspace, preview scroll and layout; external changes update filename/content search. |
| Terminal | Two real shell sessions retain independent variables across switches; maximize and hide/show preserve the active session; Ctrl+C interrupts a child command. |
| Input | Modal keyboard ownership does not steal or hide the underlying PTY; mouse selection sends the selected text to the clipboard in Markdown, code and Diff. |
| Navigation/preview | Stale requests are rejected; deep file reveal works in wide and narrow layouts; refresh preserves same-document position. |
| Layout | Splitter preferences are independent; resizing in an assembled App preserves workspace, Git status, search query/index and preview. |

Full workspace test run: 507 passed, 0 failed, 2 explicitly ignored performance
fixtures. Debug build passed. The six current real-terminal smoke scripts
listed in the regression gate passed. Legacy raw-PTY scripts
(`smoke-editor.py`, `smoke-search.py`, `smoke-auto-refresh.py`) failed
startup/terminal-negotiation assertions in this run; the new combined
tmux-backed smoke covers their core editor, search and watcher behaviors
but does not assert every legacy protocol/large-paste/regex scenario.
Several outdated smoke assertions were updated for the current keyboard
bindings, sidebar geometry and actual clipboard contents.

This is scoped engineering acceptance, not a proof that all 28 forbidden
upper-triangle entries are zero for every possible DP perturbation. App still
coordinates several mutable domain states, and live Codex behavior, Windows,
macOS, and the information axiom remain outside the verified scope.

### Second-review regression evidence

The subsequent preview/navigation/sidebar/scope boundary changes were checked
by `bash scripts/check-axiomatic-design.sh`: 510 passed, 0 failed, 2 ignored;
debug build and all six real-terminal smoke scripts passed. The earlier raw-PTY
protocol failures were not re-exercised by this gate. Source-line invariance
under code reflow, reveal ownership, and status-scope change gating now have
additional direct tests. The original full-matrix and platform limitations
remain; this evidence is not a mathematical proof of strict triangularity.

### Fourth-review regression evidence

The raw listing, document identity, and status freshness changes passed the
unified gate: 519 tests passed, zero failed, two ignored performance fixtures;
debug build and all six isolated real-terminal smoke scripts passed. The
five-row control submatrix above has representative regression evidence, not
exhaustive FR-DP certification. The original full-matrix, large-repository
performance, legacy PTY, and cross-platform limitations remain.

### Agent awareness and session navigation

- FR: expose advisory Agent activity and unread completion without changing input ownership. DP: cached, per-session screen observations plus independently configured detection rules. No lifecycle inference modifies PTY, Git or file state. A committed parser revision is the only screen sampling trigger; visibility acknowledges Done.
- FR: select an existing session across workspaces. DP: the existing tool panel projects stable session IDs and workspace identity; activation uses the existing workspace switch and terminal focus paths. Search never launches, reorders or migrates sessions. Status is advisory and does not authorize actions.

### Agent lifecycle and grouping boundaries

- Group **Prune exited sessions** selects attached, ended members of the current workspace group through TerminalSessions. It preserves controllers, detached records and the group itself. App uses the same close path as Ctrl+Shift+W and Ctrl+F8 on the Agent desktop. For ended remote tabs, a missing runtime entry means cleanup already happened. A registered process must have an exit code before cleanup proceeds.

- FR: resume a tracked conversation after an explicit report or decision without taking over unrelated terminals. DP: the task ledger owns report sequence, decision and reminder claim. The Unix host checks the original session, sampled terminal revision and input epoch at enqueue. Only tasks created with `--wake` couple these modules. The sidebar status never initiates input. The prompt recognizer can miss unfamiliar layouts and cannot guarantee that a native client accepted a queued turn. See [dispatch and recovery](forge-dispatch-state-machine.md#双向决策与唤醒).

- TerminalSessions owns PTY identities, attachment references, workspace-scoped group records and selected rank. A group has a persisted monotonically allocated ID, rank, name and collapsed flag; its position is independent of member availability. The sidebar projects group, live-session and saved-record blocks. Empty and populated groups use the same drag and menu targets. Explicit placement changes reflow ranks without changing process ownership. Old name-based group snapshots migrate on load; member metadata still carries the group name for compatibility, so renames update attached and saved members together.
- Restart/duplicate resolve a saved profile against current configuration. Restart first creates a replacement, then separately confirms termination of the original. If the replacement is observed exited/disconnected, keep the original. Cancel keeps both. Process creation is not Agent readiness. No saved command, input or conversation is replayed.
- Profile discovery retains its scoped group destination and anchor. A workspace change or removed group invalidates that launch target.
- Agent awareness distinguishes native OSC reports from screen inference and records monotonic observation timestamps on samples, without a timer. Unknown is not Idle. Details are a snapshot, not an asserted task runtime.
- Local learning readiness is user-wide per launch profile. The writer publishes a revision after successful appends. Optional reminders use that revision to throttle read-only audits. Only a manual Agent menu command can request a candidate fit. Both operations use the bundled Python dataset checks off the UI thread. Results update profile reports and notices without loading weights, routing input or changing Agent state. See [learning sidecar](agent-learning-sidecar.md) for runtime dependencies and evaluation limits.
- The Agent desktop checks the last sampled neural revision on output notifications. The terminal pane can draw a later revision than the sidebar in the same frame, especially when a clear and a repaint arrive separately. A pane draw cannot acknowledge that later revision for the model. This check is scoped to the current project and the optional ML modes.
- The [optional neural comparison](screen-mlp.md) reads visible terminal rows through the existing revision cache. Shared immutable models independently predict turn activity from rows and draft presence from cursor-relative cells. With a hidden terminal cursor, the draft model uses a unique reverse-video cell in the bottom 16 rows as a possible painted cursor. Highlighting can therefore affect the draft prediction. The sidebar combines both predictions alongside the native report. No classifier result enters lifecycle, input, dispatch or approval decisions. Screen size and redraw timing affect the sample. Inference runs synchronously under the existing parser lock. `scripts/smoke-screen-mlp.py` checks the combined indicators in one real terminal.
- In temporal mode each terminal's Shadow owns the last distinct sample's row hashes and scores. A change of geometry or alternate buffer, blank or oversized input, or a gap of at least ten seconds invalidates that context on the next sample. Sampling follows sidebar observations, so intermediate PTY updates may be skipped. No timer changes lifecycle state. The original single-frame mode remains available for comparison.
- FR: preserve the advisory turn prediction when a taller viewport adds blank space below visible text. DP: the single-frame and temporal text models share a window ending at the last nonblank visible row. Single-frame sampling reads the bounded visible viewport to find that row. The window preserves internal gaps. Composer cell sampling and primary agent state are independent of this window.
- FR: recognize activity from unfamiliar Agent layouts. DP: the optional sequence model in Shadow projects a per-revision terminal snapshot into physical row and style summaries, the span below the visible caret, screen scores up to the caret, and four recent changes. Shadow owns both models' bounded per-session histories. The new prediction takes precedence when confident, and an abstention retains the existing temporal prediction. Both predictions share the same screen rows and time of observation. No profile identity, raw draft history, scheduled polling, or cross-session memory is required. Cell scanning adds parser-lock work proportional to the bounded viewport area. Scoring the extra window above a popup adds at most one 16-row classifier pass. Draft classification remains independently owned by the composer model.

- Runtime launch capacity distinguishes a fully exited PTY (both EOF and known exit status) from a live session. The host samples the configured limit on each create (default 16, range 1–64). Checking live capacity and inserting the session share the registry lock. Lowering the limit leaves existing PTYs intact. The independent retention ceiling is 80 and explicit archive close releases its registry entry. Older daemons retain their own capacity until intentionally restarted.
- Agent report polling uses a derived pending directory in the private mailbox. The host imports existing ledgers under the journal lock. Writers add candidates before publishing active or unread state and remove them after committing inactive, acknowledged state. A stale entry can cause extra reads. Only the ledger determines visibility, wake eligibility and worker occupancy. Cancel requests suppress pending notifications while preserving late reports in task history. Inbox and results are per-task snapshots, with the journal lock required for file report ingestion.
- Task history has a separate byte budget for escaped payloads and reserves recovery events after the ordinary 256-event limit. A decision is committed to history before publishing the versioned file. Publication uses a synced temporary file and an atomic no-replace link in the same outbox. Retries verify existing bytes.

### Dynamic terminal colors
- FR: apply child-requested colors without affecting another session or Forge chrome. DP: one session-local TerminalColors state in the VT callbacks, shared protocol implementation in forge-runtime; the frontend snapshot projects the committed state, preserving SGR indices and explicit RGB in the grid.
- FR: answer color queries exactly once and preserve overrides on reconnect. DP: PTY owner replies via the existing ordered input queue; checkpoint includes palette, and the attached frontend never replies to replayed queries. Unmodified host colors are approximated only for queries when host palette is unavailable, not forced on rendering.

- Connection health is independent of child exit and Agent activity. A disconnected attachment preserves the title, rejects input and presents an explicit reconnect operation. Reconnect releases the old attachment and uses the original runtime ID; failure preserves a saved descriptor and never launches a substitute.
- Launch admission counts this frontend's native live PTYs plus live sessions in the shared Runtime registry. Reattaching an existing process does not consume an additional process slot. The Runtime independently enforces its hard resource ceiling. The frontend count is not an atomic global reservation across multiple clients.
- Workspace save failures persist independently of transient action feedback until a subsequent successful save. Under the workspace writer lease, identical serialized snapshots skip disk replacement. Snapshot generation and changed-file writes remain synchronous.

- FR: relay a user-initiated external paste into exactly the selected Agent. DP: outer paste state owns its password, deadline, MIME, and correlated request id; the existing inner clipboard bridge owns the one-use Agent grant. Outer OSC response is a typed event, not ordinary keys. Remotode remains a transparent PTY transport; no file upload, shared clipboard store or new runtime service.


### Shared context
- FR: Organize Agent sessions without changing their knowledge scope. DP:
  Group owns a default Context ID; each Agent launch captures a separate
  immutable Context binding in its existing session descriptor. Moving,
  renaming or dissolving a Group does not modify bindings. Fresh restart and
  duplicate retain the prior binding. A Group may select another Group's
  default for future sessions; existing sessions remain unchanged.
- FR: Share user-authored workspace facts. DP: one project-local
  `.forge/contexts/<id>/context.md`, referenced directly. Existing
  `.forge/groups/<id>/context.md` is preserved at its original path (no
  copy or rename that could break running Agents). Two files for one ID
  are rejected rather than silently selecting one. Context text is never
  deleted with a Group or Agent.
- FR: Discover the file without CLI or Skill installation. DP: native text
  append or context-specific provider rules; AGY shares one dedicated
  `AGENTS.md` per Context. The prompt names the absolute file path;
  `FORGE_CONTEXT_FILE` also exposes the path to the process. Unsupported
  providers retain a binding and receive a warning. No new Session links,
  no generated per-session files, no changes to project rules or permissions.
  CLI remains an optional persistent-runtime query of the captured binding.
- Legacy snapshots without a recorded binding import their last saved
  Group default when read; explicitly unbound sessions never infer a binding
  from placement. Existing generated rules and links are left untouched
  for running older sessions; new launches do not use them. Context
  binding is not an access-control boundary. Windows native injection
  remains unverified.

### Group collaboration
Details, CLI and evidence: [group-collaboration.md](group-collaboration.md).
- FR: let Agents in one Group share durable text, discover each other and ask
  for help without a leader or a new user concept. DP: one append-only
  `log.jsonl` in the Group's existing Context directory, owned by
  `forge_app::group_space` (flock, dense sequence numbers, size/rate caps,
  idempotency keys). The CLI (`forge group`) is the only writer. Identity is the
  runtime-resolved calling session; Group identity is the persisted Context
  binding, so renames, moves and restarts do not matter.
- FR: reflect member state without guessing. DP: `status` reports runtime facts
  (live, profile, pid), the member's own declared intent, and departed authors
  as separate fields; nothing is inferred.
- FR: notify a quiet Agent exactly once when a request or answer is waiting,
  without polling or touching user input. DP: the log is the only truth. A
  write only drops an atomic marker; the runtime host's `GroupWake` pump
  (inotify plus 2 s fallback) verifies the marker against live session,
  persisted binding, workspace and read cursor, requires a Ready composer twice
  on one epoch/revision, persists a claim, then uses the existing
  `input_if_unchanged` guard. An unknown delivery keeps the claim (no resend); a
  guard refusal releases it. Reminder budget (6 per 10 minutes per member) and
  open-ask caps bound looping. Reminder text is fixed and carries no message
  text. Native permission prompts are never answered.
- FR: keep context cost low without losing a peer's answer. DP: a short optional
  pointer to search, show, status and sharing in the existing Context discovery
  text. Use actual record-end offsets and monotone per-member cursors. Catchup
  budgets displayed entries at 4 KiB by default, prioritising and paging
  directed items; no history injection or mandatory coordination.
- Orchestrator independence: task ledger, mailbox and report pump keep their
  own store and are not modified. Children of a bound controller appear as
  members. Controllers launched without a Context binding have no Group space.
- New dependencies and rationale: (1) the CLI and pump read the UI's persisted
  `terminals.json` binding through `group_context::bound_group`, a read-only
  query, because the runtime registry does not know UI Groups; the UI does not
  depend on the pump. (2) The report pump thread also ticks `GroupWake` and the
  sidebar merges `group::notices` (read-only, cached by log length and mtime).
  (3) `agent::composer_state` re-exports the existing prompt classification;
  no new detector. Dependencies are one-directional (log ← CLI ← pump/sidebar);
  the log never calls back.
- Verified: Group CLI and storage regressions, a placeholder-based real-model
  CLI trial, and separate native Droid trials (guarded wake and one unscripted
  two-peer exchange); see [evidence](group-collaboration.md#evidence). This
  does not establish native wake for every provider, Windows support or
  isolation from hostile processes under the same OS user.
