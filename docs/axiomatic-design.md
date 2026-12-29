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

Workspace startup selects the Agent desktop after restoring workspace state
(FR8). `FORGE_DESKTOP=files` selects Files. This presentation change uses
`change_desktop` so it neither launches nor reconnects terminals (FR5).
Opening a file and promoting its editor to a workspace retain editor focus (FR3, FR6).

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
  keys, paste and terminal cursor use the same typing owner. A modal takes
  precedence over an active group chat, which takes precedence over Find
  and terminal focus for both key routing and typing. Explicit pointer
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
  The foreground save notification carries no navigation target. It invalidates
  search, requests Git status and refreshes the tree in place or the selected
  Git diff. A pending file reveal keeps its path, line and focus.
  For watcher events, the active editor and file preview independently match
  their own paths against the same change set (all paths on overflow).
  Editor reads are guarded by the buffer revision and save state. An open
  Find recomputes matches on changed text. Preview geometry only determines
  how far to read for that target, never which document to refresh.
- ScmState owns Git sidebar row selection, ancestor expansion and asynchronous
  stage/unstage transfer reconciliation. Explicit row selection by keyboard,
  click or staging menu cancels a pending transfer. Status refreshes retain
  visible files and folders by path and side and section headings by side,
  even when earlier rows move. Selection retention
  and clamping use the same cached projection as rendering and input.
  ScmState owns one pending destination, either a staged/unstaged file or
  the newest commit. A later selection supersedes it. Graph completion may
  update history data after leaving Git, but cannot open commit details in
  Files. An unchanged newest commit reuses the detail request started by G.
  ScmState accepts a borrowed history view
  and compact-folder preference, not App or file/terminal state.
- Git integration and recovery follow a local dependency order. The CLI
  backend reads the checkout, staged object IDs and per-worktree operation
  markers, then produces review choices. Each choice carries a typed plan.
  The panel only selects and confirms it. Execution rechecks the checkout
  and relevant target ref before invoking Git. Commit comparisons and path
  summaries use read-only queries. A merge or rebase can change files and
  refs even on failure, so App refreshes repository state on either outcome.
  An inactive task cannot reopen a dismissed progress panel. This check is
  not an atomic lock against other Git processes. The index comparison
  cannot detect edits confined to the working tree.
- History filtering keeps the original file scope, expression and offset in
  the query. The CLI streams NUL-delimited records, applies predicates after
  Git follows renames and stops after one extra match for pagination.
  Opening a commit preserves the parent panel and its selection. Filtering
  does not alter the index or working tree.
- Interactive rebase orders rows from one immutable series. The Git backend
  validates the entire permutation and the retained predecessor for each
  squash or fixup. Only approved verbs and full object IDs enter the Git
  sequence editor. Confirmation rechecks checkout and cleanliness before
  creating a recovery branch. A stopped rewrite uses the existing operation
  recovery flow. Closing a draft has no repository effects.
- Conflict review reads the selected path's index stages once and compares
  their object IDs. Working edits cannot change that review. The editor takes
  Base only from an explicit ancestor section in the active buffer, with one
  undo step. Saving and staging remain separate user actions. Tests cover
  manual edits during add/add review, merge review navigation and undo with
  mixed marker styles.
- PathPicker owns directory navigation, selection mode and visibility/filter policy.
  The tools panel schedules one directory read at a time and drops cancelled
  results when the picker changes location or closes. Filtering operates on
  the loaded snapshot. Browsing does not switch the workspace or change its
  Git/terminal state; App commits the chosen path through workspace navigation.
- NavigationState owns an atomic path/line/focus request and per-worktree
  navigation snapshots. Unrelated completions cannot consume that request;
  workspace switches clear pending navigation. An explicit file selection
  cancels a previous reveal. A reveal supersedes a pending tab bookmark only
  after workspace validation succeeds. FilesState owns the ancestor expansion and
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
  When a local write and a queued watcher batch become ready together,
  the batch requests one Git status refresh for both. An older in-flight
  scan still requires a follow-up, as does a later watcher notification.
  Workspace changes discard deferred notifications from the previous root.
  Staging and unstaging change the Git index. They refresh status and an
  existing diff without listing directories or reloading history. The watcher
  also recognizes index-only replacements in linked worktrees. A status
  filter still invalidates search when its effective paths change. Mixed
  batches retain worktree paths, and overflow triggers full reconciliation.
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
- Split Diff computes word marks from visible paired source lines before
  viewport clipping. Marks only affect span styles. Hunk navigation, copy
  ranges and index operations retain the same source mapping.
- Diff Find reads an immutable snapshot of the paired code rows. Preview
  replacement drops the pending search handle. Navigating a match uses the
  same patch mapping as pointer selection and clears the hunk target for
  rows outside the patch. Only an explicit Git command can write the index.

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
- PreviewState owns the pending text page and validates its path and byte
  offset. Replacing the document invalidates that page even if both values
  match. App supplies viewport dimensions and schedules reads. Only a
  successful page advances Find or overview jumps. Read errors stop those
  jumps and leave the loaded text available for a later user-initiated retry.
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

Activity Bar and sidebar heading controls share one set of painted targets.
Hover, press and release resolve against that set, regardless of which pane
paints first. Clicks in gaps between icons still use the full rail rectangle
for focus routing. Frame start and desktop changes invalidate the previous hit
regions together, including commit links and notification buttons. A desktop
change retains the window bounds and queued notifications until repaint.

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

### Terminal profile settings and the workspace editor

Opening terminal profiles from Settings temporarily gives the configuration
document keyboard focus. The editor owns this transition. It checks for busy
operations before suspending the inline view and keeps even a clean, unpinned
view so its Find query survives. Closing the configuration document uses
the current preview selection and the normal direct-editor eligibility checks
to resume editing. Settings needs no copy of the workspace buffer or cursor.

`terminal_config_preserves_inline_document_and_find` checks the round trip.
`smoke-settings-panel.py` opens the actual configuration from a short viewport
and checks the preserved user option inside the editor.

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
- `stage_refresh_keeps_the_file_selected_while_write_was_pending`
- `parent_navigation_overrides_pending_stage_transfer`
- `staging_menu_keeps_section_when_write_shifts_rows`
- `graph_refresh_respects_navigation_after_show_history`
- `late_history_load_leaves_files_preview_alone`
- `graph_refresh_only_reloads_details_for_a_new_head`
- `git_workflow_remote_filter_cancel_and_confirm_tracking`
- `git_workflow_conflict_opens_recovery_and_abort_restores_branch`
- `linked_worktree_operations_are_private_and_reject_cross_checkout`
- `recovery_rejects_replaced_staged_content_with_same_status`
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

- Droid Group wake keeps input history in the runtime and styled placeholder
  recognition in the wake pump. After ordinary input during startup or Idle,
  recovery requires newer PTY output in the same scope, native Idle and a
  verified placeholder. Resizing alone cannot authorize recovery. Bare prompts
  still require a completed turn and the final enqueue checks both revisions.

- Grok Group wake uses terminal cell styles and native completion to identify
  the hidden-cursor placeholder described in [Group collaboration](group-collaboration.md).
  Only the wake check normalizes the captured placeholder. Sidebar status,
  generic input and permission handling remain independent of that recognition.

- Group **Prune exited sessions** selects attached, ended members of the current workspace group through TerminalSessions. It preserves controllers, detached records and the group itself. App uses the same close path as Ctrl+Shift+W and Ctrl+F8 on the Agent desktop. For ended remote tabs, a missing runtime entry means cleanup already happened. A registered process must have an exit code before cleanup proceeds.

- FR: resume a tracked conversation after an explicit report or decision without taking over unrelated terminals. DP: the task ledger owns report sequence, decision and reminder claim. The Unix host checks the original session, sampled terminal revision and input epoch at enqueue. Only tasks created with `--wake` couple these modules. The sidebar status never initiates input. The prompt recognizer can miss unfamiliar layouts and cannot guarantee that a native client accepted a queued turn. See [dispatch and recovery](forge-dispatch-state-machine.md#双向决策与唤醒).

- TerminalSessions owns PTY identities, attachment references, workspace-scoped group records and selected rank. A group has a persisted monotonically allocated ID, rank, name and collapsed flag; its position is independent of member availability. The sidebar projects group, live-session and saved-record blocks. Empty and populated groups use the same drag and menu targets. Explicit placement changes reflow ranks without changing process ownership. Old name-based group snapshots migrate on load; member metadata still carries the group name for compatibility, so renames update attached and saved members together.
- Restart/duplicate resolve a saved profile against current configuration. Restart first creates a replacement, then separately confirms termination of the original. If the replacement is observed exited/disconnected, keep the original. Cancel keeps both. Process creation is not Agent readiness. No saved command, input or conversation is replayed.
- Profile discovery retains its scoped group destination and anchor. A workspace change or removed group invalidates that launch target.
- Agent awareness distinguishes native OSC reports from deterministic screen rules and records monotonic observation timestamps on samples, without a timer. Unknown is not Idle. Details are a snapshot, not an asserted task runtime.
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

  On Linux, a focused Ctrl+V with a verified image target can read PNG or JPEG
  through the standard `wl-paste` interface when `timeout` is available. The
  clipboard bridge owns MIME selection and the 4 MiB limit. It leaves one-use
  offers untouched for children that handle their own paste. Native images,
  file picks and OSC 5522 share the same target revalidation and private
  attachment path. The runtime creates the attachment directory with mode
  0700 regardless of the caller's default group permissions.

  Group chat image paste. FR: give a same-node Agent a readable path for an image the user pastes into a Group draft. DP: `outer_clipboard::Owner::Group` carries the draft id (replaced on send), so a stale or switched Group cannot receive it; Group owners accept images only. `image_attachment::stage_shared` owns durable storage (0700 dir, 0600 file, 7 days, 64 files), deliberately not tied to the Codex private attachment lifecycle, so a Group message reference is not deleted with a PTY. New dependency: Group Ctrl+V now reads the native clipboard through `clipboard_bridge::Payload`. Remaining coupling: the path text is the only record; Group log and file retention are independent.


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
- FR: let a human consult Group members sequentially and keep discussion
  separate from implementation. DP: the shared mention scanner identifies
  explicit UI @all sends. The log owner tags these posts `coordinate`.
  `group_space::coordination::Round` derives the current turn from frozen IDs,
  exact response references and timestamps. Both the chat card and runtime
  read that projection. The runtime rebuilds it under the committed log lock
  before claiming a phase, independently of catchup and ordinary reminders.
  A later human post invalidates pending turns. Timeouts advance the speaker
  without granting consent. The same replay checks duplicate work descriptions
  and explicit relative file claims across authors before offering work.
  Resolution uses only log data, independent of filesystem state. Ordinary
  mentions carry assignment guidance without joining a round.
  Native Agents interpret intent and retain control
  of their tools. A phase claim protects against duplicate input, not tool use.
  Log changes and PTY delivery cannot be committed together. A user correction
  can race an already validated notice. The UI projection is limited to loaded
  messages. The runtime uses the log independently of pagination.
- FR: let the user and Agents in one Group share durable text, discover each
  other and ask for help without a mandatory leader or another Group type.
  DP: one append-only `log.jsonl` in the existing Context directory, owned
  by `forge_app::group_space` (flock, dense sequence numbers, size/rate caps,
  idempotency keys). The existing Agent CLI and explicit human Group-chat
  Send actions write through that same owner. Agent identity is the
  runtime-resolved session; a human entry uses a reserved non-session author,
  not a caller-selected name. The persisted Context ID is the message scope.
  Visual Groups sharing the same Context share the log; the view states this.
- FR: use the same effective live membership for Agent CLI addressing,
  human @mentions/Goal and wake validation. DP: the read-only
  `group_context` resolver combines the persisted terminal binding with
  the existing runtime snapshot. A member's own explicit Context wins;
  a child without one may inherit its controller's, then its parent's
  binding. Detached inherited live Agents are included; exited/non-Agent
  sessions and different canonical workspaces or effective Context IDs
  are excluded. Sidebar names are not identity. Membership lookup never
  launches the runtime or writes a binding.
- FR: let human chat own its draft, visible history and input independently
  of terminal sessions (FR5/FR6). DP: `group_chat::State` holds presentation,
  draft, bounded history and pending send identity, scoped to workspace,
  visual Group and Context. History is a read-only projection of the log.
  Clicking a Group parks the terminal without closing it; `input_router`'s
  GroupChat owner (below modal precedence) routes keyboard, paste and cursor
  to that composer. Registry refresh cannot retarget a chat draft to a PTY.
  History selection stores a message sequence and source byte range in that
  chat. Visible row geometry maps pointer cells to graphemes. Copy reads the
  log projection. Quote attaches the source sequence to the composer and
  keeps the selected byte range local to its preview. A human Post validates
  `re` in the same log under lock and retains explicit targeting. Changing
  the quote ID invalidates a pending send key. Lines beginning with
  `> ` are excluded from mention completion and delivery.
  Explicit addressed Send or Goal to all resolves current live member IDs;
  lookup errors retain the draft. An uncertain append retries the same
  immutable text/target snapshot and key rather than widening recipients.
- FR: notify a quiet Agent when a request, answer or explicitly addressed
  human message is waiting, without taking over user input. DP: the log is
  authoritative. One Agent CLI `send` keeps explicit `--to` addressing and
  `--reply` parent references independent. Explicit addressing and at most two
  direct replies to an addressed parent may mark `wake` and drop a marker.
  Replies without new addressing create no new return path. Ordinary messages
  and unaddressed human messages stay silent. Human @mentions and Goal to all mark only
  their explicit live-recipient snapshot. The runtime `GroupWake` pump
  derives/reconstructs markers from the log and verifies live effective
  membership, workspace and read cursor. It requires Ready twice on one
  epoch/revision, persists a claim and uses the existing
  `input_if_unchanged` guard. Unknown delivery retains the claim (no resend);
  guard refusal releases it. The existing reminder budget (6 per 10 minutes
  per member), per-message recipient and log-size limits still apply;
  unreturned attention is not a permanent sending quota. Group entries do not
  grant authority or bypass native permission prompts.
- FR: tell a joining Agent the collaboration rules once without copying
  private context, interrupting work, or broadening authorization.
  DP: a versioned rules claim in the existing per-member wake checkpoint;
  native launch carriers configure it before persisting the binding, while
  first bindings of running Agents and unsupported native carriers use the existing safe
  composer gate. Version 4 places fixed turn instructions and the executable
  in that initial delivery. Subsequent reminders depend on this shared
  protocol and reference the original post and declarations by log ID.
  The context skill documents the protocol for recovery after context loss.
  Workspace snapshot replacement triggers rediscovery of
  live bindings; ordinary notes still do not wake peers. Claim/unknown
  transport is not a receipt; the UI reports pending rather than read.
  A running unbound Agent can receive a first binding via explicit Move
  to group; existing Bound identities remain independent of visual moves.
  There is no new persisted binding form. The workspace owner and
  PTY input owner are separate; final binding checks before and after
  claiming narrow (but cannot eliminate) the snapshot-to-queue race.
- FR: keep context cost low without losing direct traffic or the latest
  shared goal. DP: agents actively invoke status, catchup, search and show
  from their own native context; only explicit post/ask/reply publish.
  Catchup uses actual
  record-end offsets and monotone cursors, with a default 4 KiB display
  budget and paging of directed items. A first look can show the latest
  non-addressed human goal as a bounded historical summary, not a new
  assignment, authorization or wake. No full history injection or mandatory
  coordination.
- Ordinary-Agent roots: FR: let a user-requested ordinary Agent create child
  Agents without becoming an Orchestrator. DP: `Host::create` records the
  parent as the child's `controller` when the parent has no coordination
  metadata; the parent's own launch, environment and role are untouched.
  The checks (live Agent, same workspace, capacity, shutdown) are the existing
  admission checks in the same registry operation. Group membership still
  needs the existing effective Context binding, not the coordination label.
  Regression: `crates/forge-runtime/tests/ordinary_parent.rs`, the ordinary
  tests in `agent_handoff.rs` and `group_collab.rs`.
- Orchestrator independence: task ledger, mailbox and report pump keep their
  own store and are not modified. Controllers launched without an effective
  Context binding have no Group space.
- New dependencies and rationale: human chat, CLI and wake consume the same
  live membership resolver; only explicit writers append to Group space.
  The Group log never calls back into UI or runtime. Chat renders log
  snapshots; runtime notifications are derived from those records, not
  presentation state. The report-pump thread also ticks `GroupWake`; the
  sidebar merges `group::notices` (read-only, cached by log length and mtime).
  `agent::composer_state` reuses the existing prompt classification. Input
  ownership is explicit, not inferred from a message or terminal layout.
- Regression evidence: Group CLI/storage and log-only human-send runtime/PTY
  tests, including silent posts, addressed wake, and preservation of PTY drafts.
  New focused fixtures cover the GroupChat owner, inherited/detached membership,
  and bounded first-look history for a late member. See
  [evidence](group-collaboration.md#evidence) for scope. This does not establish
  native wake for every provider, reliable autonomous work, Windows support
  or isolation from hostile processes under the same OS user. The Group-chat
  surface is a development-build feature; old binaries are not implicitly
  upgraded by source changes.

### Agent naming
- FR: give every ordinary and child Agent a short, stable, group-unique human
  name separate from CLI type and dynamic terminal titles, while preserving
  internal session IDs, task ownership, permissions, and legacy user aliases.
- DP: `forge_runtime::agent_name` owns validation, canonical collision keys,
  and pool allocation (`Atlas`, `Nova`, `Orion`, …). `Launch`, `SessionInfo`,
  and `RestorableTab` carry `agent_name` independently of `profile_id`/profile
  `name` (CLI type) and OSC window titles (`tab_title`). Same-group uniqueness
  is enforced by the caller owning the Group view (`TerminalSessions` in the UI
  and `session::used_names_in_scope` in the CLI); `Host::create` falls back to
  workspace-scoped auto-allocation when `agent_name` is omitted.
- The runtime registry owns the live `(agent_name, custom)` pair. A sidebar
  rename calls `Request::Rename` first (`HostInfo.session_rename` advertises
  support) and changes `session_alias` only after it succeeds; a failure keeps
  the old name and reports it. The UI adopts runtime names through
  `EmbeddedTerminal::adopt_runtime_name` on attach, reconnect and every registry
  push (`TerminalSessions::sync_runtime_names`), so a CLI rename replaces a stale
  alias while the assigned `agent_name` stays for later clearing. Clearing an
  alias restores the assigned `agent_name` (or the first free pool name if a peer
  now holds it) for Agents, or the automatic title for Shells. Legacy snapshots
  without `agent_name` retain their existing `session_alias` and fallback
  labels.
- Concurrency: `forge_runtime::agent_name::NameLock` serializes "read current
  names, choose, apply" for CLI create/rename and sidebar create/rename. New
  dependency: the sidebar and CLI now share this lock file in the Forge home;
  neither otherwise depends on the other. Group scope still differs by owner
  (sidebar placement in the UI, context binding in the CLI); a Group's uniqueness
  is exact only where both views agree.
- `@name` resolution (`group::find`) ranks exact name/ID above profile type above
  prefix, so a profile never dilutes an exact name. Reminder commands use
  `executable::command()`, which never emits Linux's `(deleted)` marker.
- Internal session IDs remain the sole authority for task ledger ownership,
  inbox/result scoping, and permissions; `worker_name`/`controller_name` are
  display metadata resolved live when available with dispatch-time fallback.
- Regression: `forge_runtime::agent_name::tests`, `view::tests::agent_names_*`,
  `view::tests::agent_name_restore_and_legacy_alias_compatibility`,
  `group_collab::agent_naming_multi_session_duplicate_rename_and_addressing`,
  `group_collab::exact_member_name_beats_profile_when_several_agents_share_a_type`,
  `group_collab::concurrent_creates_and_renames_keep_group_names_unique`,
  `view::tests::agent_rename_keeps_names_unique_per_group_and_clear_restores_assigned_name`,
  `remote::tests::runtime_rename_replaces_stale_alias_on_attach_and_live_sync`,
  `executable::tests`, `agent_name::tests::name_lock_is_exclusive_until_dropped`,
  and `agent_handoff::agent_naming_in_dispatch_reports_and_rename_preserves_task_ownership`.


### Group coordination compatibility

The runtime reports `group_coordination` while its wake pump runs. Older
hosts can support direct reminders without implementing ordered turns.
The chat checks the capability alongside live membership before freezing a
new coordinated send. Missing support preserves the draft and allows named
mentions. Retrying an ambiguous append retains its original key and targets.
No automatic runtime restart may discard sessions. The card derives turn
ownership from log replay and shows a reminder attempt only for a matching
member, post sequence, timestamp and phase. A claim cannot establish that
the terminal accepted input. The member snapshot can lag by one refresh.

### Group Goal delivery evidence

FR: distinguish a requested target, a safe reminder queued, a Goal fetched by
catchup, and a linked reply without making delivery evidence a scheduling input.
DP: existing exact runtime target snapshot, host wake decision, existing cursor
write after successful output (with exact Goal identity), and shared log.
The latest Goal receipt map is bounded and transient gate observations are
throttled. UI projects these records independently of the composer and does not
grant wake permission or infer model understanding. Any missing/mismatched
evidence remains unknown; existing manual archival and wake recovery semantics
are unchanged.
