# Changelog

## [Unreleased]

### Added
- `forge group` (status, post, ask, reply, catchup, log, show, search): Agents in one Group share an append-only record under the Group's Context directory, discover members from runtime facts and their own declared intent, send directed requests and get one guarded reminder when an answer or request is waiting. No leader, mode or new UI concept; the sidebar reuses the existing Waiting and Reply notices.
- The Context discovery text and the `forge-context` skill point Agents at the Group commands.

- An ordinary Forge Agent can create child Agents on the user's request (`forge session create`, `forge agent run`). It stays an ordinary Agent; its children, nested children, Group membership, task ownership and results work as for an Orchestrator.

### Fixed
- Reminders and `agent results` hints no longer print Linux's `(deleted)` suffix after a rebuild; they use the existing quoted path or plain `forge`.
- A CLI `forge session rename` now reaches open Agent sidebars and reconnects instead of being hidden by an older alias. Clearing an alias keeps the assigned name, a failed runtime update leaves the old name in place, and names stay unique within a Group even under concurrent create/rename (other Groups may reuse a name).
- `forge group` `@name` prefers an exact member name over a profile type, so several Agents of one type remain addressable.

### Notes
- Wake needs a recognised composer layout (codex, claude, agy, opencode) and runtime agent-wake; other profiles can still use `forge group catchup`. Orchestrator task, mailbox and wake behavior is unchanged.
- Verified with a real runtime daemon, real PTYs and mock Agents, plus one small codex+droid trial of the CLI. Wake delivery into native Agent TUIs, Windows and Orchestrator controllers without a Context binding are not verified. See docs/group-collaboration.md.

## [0.7.2] - 2026-12-15

- Fix macOS builds for Apple Silicon and Intel by promoting file creation modes at C variadic call sites; retain private 0600 permissions.
- Includes the Git tree readability and safe discard fixes from the attempted 0.7.1 release.

## [0.7.1] - 2026-12-09

### Added
- Open an explicit directory as a workspace or a single text file in the standalone editor; save a new file without creating it prematurely.
- Opt-in PTY diagnostics for native, non-retained sessions, with bounded local traces of raw output, parsed screen and painted cells.
- Reproducible performance benchmarks and a cumulative performance audit in docs/performance.md and docs/performance-audit.md.

### Improved
- Index Git status, filtered file trees and SCM navigation to avoid repeated scans in large repositories.
- Reuse Agent screen evidence and terminal row digests when content has not changed.
- Streamline terminal cell painting, printable ASCII parsing and Unix ANSI output batching.
- Share adjacent identical immutable history rows without reducing logical history capacity or changing checkpoint format.
- Refresh actual PTY interaction tests for the separate Files and Agent desktops, search and sticky navigation.

### Performance and compatibility notes
- Local synthetic end-to-end comparisons against the pre-optimization baseline measured about 106x faster file filtering in an 8,000-file fixture and 58.7% less Forge frontend CPU time in a four-hidden-session fixture. These are workload-specific results, not whole-application speedups.
- Adjacent history sharing trades some sustained parsing throughput for substantial memory savings on repetitive history; distinct lines do not receive the same savings.
- The ANSI batching patch applies to non-Windows targets; native Windows output remains unchanged. PTY diagnostic logs may contain sensitive terminal output and are disabled by default.
- Linux Release and Windows GNU cross-compilation checks passed. Native Windows/macOS UI, real Agent mixed workloads and Remotode network performance remain unverified.

## [0.7.0] - 2026-12-08

### Added
- Independent Unix terminal runtime with configurable Off, Agents and All persistence modes; reconnect to the original PTY, process and screen after frontend exit or crash.
- Agent session groups, stable ordering, explicit launch, detach, reattach, duplicate and confirmed restart actions, with activity and connection indicators.
- Visual workspace folder picker with breadcrumbs, filtering, hidden folders and keyboard or mouse navigation.
- OSC 5522 clipboard relay for text and images in compatible outer terminals, plus Git diff explanation via a configured agent.

### Improved
- Incremental terminal rendering and raw PTY checkpoint recovery, including terminal colors and synchronized updates.
- Project-scoped session navigation, terminal input routing, settings, Git review and workspace interactions.
- Isolate unit tests from user configuration and retained runtime sessions; resolve formatting and strict Clippy diagnostics.

### Notes
- Persistent PTYs are currently supported on Unix; Windows uses native non-retained terminal sessions. Image clipboard relay requires compatible terminal support.

## [0.6.0] - 2026-12-02

### Added
- Separate project-scoped Files and Agent desktops with shared command menus and fast keyboard switching.
- Discover and explicitly launch supported agent CLIs, manage multiple shell and agent sessions, and retain live PTYs across desktop and project switches.
- Scrollable session lists with stable identifiers, background activity indicators, and configurable global live-session limits.
- Configurable exit and live-session close confirmations; use Ctrl+Q to exit Forge without stealing Ctrl+C from the terminal.
- Pinned file and working-diff tabs, improved editor and inline Git review workflows, flat or tree Git file lists, and optional inline blame.
- Terminal word, line, rectangular and extended selection, with stable text while selecting changing output.

### Fixed
- Keep confirmation dialogs isolated from nested PTY input, including fragmented outer mouse reports.
- Guard forwarded mouse input against stale foreground process ownership.
- Avoid duplicate restored-history markers and preserve retained terminal output.
- Unify explicit Agent entry and shell recovery behavior; never automatically replay previous agent commands.
- Improve project-scoped terminal refresh and session lifecycle handling.

### Notes
- Files and Agent share the same project context but have separate interaction surfaces.
- Saved terminal restoration starts new processes; it does not resume a previously running agent process.

## [0.5.0] - 2026-11-29

### Added
- Restore each workspace's layout, expanded directories, selected file and terminal panel size and visibility across normal restarts.
- Restore saved terminal tabs, recent searchable output and working directories, with configurable Auto, Ask and Manual modes and an option to disable retained history.
- Navigate explicitly from Files to a terminal directory and from local terminal paths or verified Git diff lines to source files.
- Search and copy retained terminal output, including after the shell exits.
- Consolidate configuration, keyboard overrides, syntax definitions and workspace state in the user home directory under .forge, with one-time migration and an explicit FORGE_HOME override.

### Fixed
- Preserve unreadable or incompatible state files and protect workspace records against concurrent writers.
- Validate reviewed Git hunks before staging or unstaging; preserve selection and preview context during external file updates.
- Keep Settings keyboard and mouse navigation usable in short terminal windows.

### Notes
- Restored terminals start new shell processes; previous commands and running programs are not replayed.
- Automatic working-directory detection is available on Linux/WSL; other platforms can use local OSC 7 reports.
- State is saved at normal lifecycle boundaries, not by a background polling or checkpointing service.

## [0.4.2] - 2026-11-25

### Added
- Discover and configure shell profiles on Windows, Linux and macOS; choose a default profile without closing existing sessions.
- Resolve merge conflicts in the integrated editor, with per-block current/incoming/both actions, navigation and undo.
- Terminal copy notifications and child OSC title support.

### Fixed
- Keep terminal selections anchored to scrollback content, extend them across pages with edge autoscroll, and copy off-screen history.
- Synchronize the real outer terminal cursor to the focused PTY for IME placement while honoring hidden cursors and scrollback.
- Improve modifier-key negotiation and terminal clipboard feedback.
- Compact single-child Git history directories and open exact file paths for truncated names and renames.
- Serve the Windows PowerShell installer as text and avoid nullable architecture detection on older PowerShell hosts.

## [0.4.0] - 2026-11-23

### Added
- Draggable workspace pane splitters, improved Activity Bar and scrollbar interactions, and more compact focus-aware dialogs.
- A rebuilt bilingual product/docs site and a shared interactive release timeline.
- CI checks for formatting, Clippy, workspace tests and website SEO, plus installer regression tests.

### Improved
- Large-file editor responsiveness: bounded syntax highlighting, efficient undo snapshots and wheel scrolling without expanding text selection.
- Embedded Terminal TUI input and mouse routing, copy/paste, synchronized frame handling, cursor visibility and tab controls.
- Git change review, blame, history, commit details, refresh behavior and search/navigation shortcuts.
- Keyboard and mouse event ownership, dynamic footer guidance and default Ctrl+R refresh.

### Compatibility
- Local PTY Terminal sessions remain independent and are not persisted with tmux.
- Existing Git workflows and custom keyboard mappings remain supported.

## [0.3.4] - 2026-11-19

### Added
- Persistent left Activity Bar with hover navigation and reusable terminal control tooltips.
- Responsive dialogs and a context-aware footer with centralized keyboard and pointer ownership.
- Screenshot-driven guides and home page updates highlighting Forge's performance and TUI mouse support.

### Improved
- Forward child TUI mouse gestures after protocol negotiation and honor child cursor visibility.
- Refine Git Change Peek, commit history navigation, and structured commit details.

## [0.3.3] - 2026-11-16

### Added
- Interactive multi-terminal tabs with click-to-switch, close/new controls, Alt+1–8 direct navigation, F12 cycling, and up to eight independent local PTY Shells.
- Terminal scrollback and text selection/copy, bracketed paste support, xterm keyboard and mouse input handling, and a Terminal-specific help guide.
- Theme-aware Git History commit details: structured author/date/message, colored file additions and deletions, and a readable change summary.

### Improved
- Extract a focus-aware footer that follows the active Files, Preview, Git, Terminal, editor, search, or modal context instead of the merely visible panel.
- Transfer keyboard focus correctly across Terminal and workspace mouse clicks; prioritize help modals and provide mouse-close controls.
- Keep the styled commit summary visible while expanding/collapsing commit folders; show a file diff only when a changed file is selected.
- Snapshot visible terminal cells before drawing to reduce time holding the VT parser lock.

### Notes
- All Terminal tabs are local PTY sessions; no tmux persistence integration.
- Keyboard handling supports traditional xterm/VT sequences but not the full Kitty Keyboard Protocol.
- This release tag is prepared locally; publishing requires pushing both master and v0.3.3.

## [0.3.2] - 2026-11-16

### Added
- Workspace Switcher (`Alt+O`) for recent directories and opening any folder, including non-Git workspaces; `O` opens a directory prompt.
- Persist up to 12 recently visited workspace roots; Git Worktrees remain available separately with `W`.
- Shared list viewport and scrollbar controls for Files and Git, with navigation improvements to Help.
- Regression coverage for rapid file switching, stale Git status, directory refresh, watcher overflow, and Terminal bursts.

### Improved
- Extract UI rendering, tool controls, and input handling into focused modules; unify asynchronous request completion and cancel superseded directory listings.
- Prevent Git read-only queries from taking optional index locks while staging or discarding changes.
- Bound filesystem-watch notifications with overflow reconciliation, and harden Terminal input errors, shell exit handling, reaping, and drawing under PTY output.
- Prevent Git snapshots from previous workspace roots from overwriting current repository state.
- Make UI color assertions theme-aware and prevent path operations from silently defaulting to an invalid Git root.

### Notes
- This is a source/version tag; creating it locally does not publish release binaries.
- Existing `W` Git Worktree management is unchanged; `Alt+O` switches regular workspace directories.


## [0.3.1] - 2026-11-16

### Added
- Embedded Terminal powered by portable-pty and vt100: press F8 to open or hide a persistent Shell session in a bottom pane.
- Press F11 to maximize or restore Terminal without restarting the Shell; Ctrl+Shift+Enter also works on terminals that report the combination.
- PTY resize, command input, paste and basic ANSI/VT color/cursor rendering.

### Improved
- Reserve an independent scrollbar column for previews without a Focus Overview ruler, avoiding overlap with code text.
- Improve scrollbar track visibility using the theme muted foreground color.

### Notes
- Terminal starts lazily, uses a capped 2,000-line scrollback and coalesces visible UI refreshes to at most 30 Hz.
- This release provides one local Shell session; tmux integration and multiple Terminal tabs are not included.
- F8 hides the panel but keeps the Shell running; exiting Forge terminates the session.

## [0.3.0] - 2026-11-16

### Added
- Focus Overview: compact, clickable navigation for search matches and Git changes, with current viewport location and a Settings toggle.
- Whole-file Git markers and navigation for paged source files.
- Git Change Peek support for bounded long text files, with refreshed red/green diff styling.

### Improved
- Adaptive selected-line Git Blame with complete attribution below or in F6 details.
- Fix Blame selection resetting on redraw after introducing Focus Overview.
- Reduce redundant Git inspection during idle periods; skip Overview scans when disabled.

### Notes
- Git Change Peek is a floating overlay, **not** a layout-shifting inline diff.
- No miniature code texture is rendered in the Overview ruler.
- Release binaries target Linux glibc (x86_64/aarch64) and macOS (Intel/Apple Silicon); use WSL or source builds on Windows.

## [0.2.0]

- Theme presets, expanded syntax highlighting, commit composer and file/Git workflow improvements.
