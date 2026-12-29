---
title: Forge TUI User Guide
description: Real screenshots, installation, file navigation, source preview, Git staging, diffs, history and more.
---

# Forge TUI User Guide

This guide covers v0.8.0: open a project, review changes, run your own local coding CLIs and coordinate them in a shared Group. Check `forge --version` and [GitHub Releases](https://github.com/creature-studio/forge/releases) for the corresponding published binary; v0.7.2 does not contain Group chat. The Files, Git and session captures are from a running Forge in an isolated demo repository. Detailed illustrations from earlier builds are linked on demand and explicitly labeled. Their controls or appearance may differ. **Click a screenshot to see it at full resolution.** Check `F4` outside terminal input for effective shortcuts.

> **Start here:** `F1` Files · `F2` Git · `Ctrl+P` Find file · `Ctrl+K` Commands · `F4` Shortcuts · `F5` Help · `F8` Agent / Shell · `F9` Settings. Old shortcuts such as `?`, `,`, and plain `s/u` are no longer the defaults for Help, Settings, and Stage/Unstage.

## 1. Install and launch

On supported Linux and macOS targets, install the latest release:

```bash
curl -fsSL https://forge.runs-on.dev/install.sh | sh
```

On **Windows 10/11 x64**, install a native `forge.exe` from PowerShell (no WSL needed):

```powershell
irm https://forge.runs-on.dev/install.txt | iex
```

The Windows installer verifies SHA-256, installs under the user profile, and updates the user PATH. Open a fresh terminal after installation. Close Forge and rerun the installer to upgrade; `forge update` currently works only on Linux/macOS. Install Git for Windows for Git actions.

The installer verifies the downloaded release against matching checksums. Use `FORGE_INSTALL_DIR` for a custom destination or `FORGE_VERSION` to pin a published release. From the project directory:

```bash
cd /path/to/project
forge
```

On Linux or macOS, run `forge update --check` before `forge update`, or obtain a package from [GitHub Releases](https://github.com/creature-studio/forge/releases/latest). For source builds, use `cargo build --release -p forge` inside the repository (Rust 1.89+ and Git required). Windows also has a native x64 ZIP release target; WSL is optional.

You can also open a folder explicitly with `forge .` or `forge path/to/project`, or open `forge README.md` as a standalone editor. Quote paths with spaces. A new file in an existing directory is not created until you save it. In the standalone editor `Ctrl+S` saves and `Ctrl+O` opens the parent workspace.

## 2. Workspace layout and navigation

[![Real Forge Files workspace with a source preview](/assets/current/workspace.webp)](/assets/current/workspace.webp "View full-size screenshot")

With v0.8.0, opening a project starts on **Agent** without starting a session (set `FORGE_DESKTOP=files` to open Files instead). Select Files or `F1` to begin browsing.

The **Files** desktop is for navigating, editing and reviewing a project; the **Agent** desktop is for shell and coding CLI sessions in that project. Use `Alt+Shift+Left` for Files or `Alt+Shift+Right` for Agent, or select the desktop with the mouse. The collapsible sidebar lists your files or Git changes; the preview area shows the selected file or diff; the footer lists the actions available in the current focus. Use `Tab` / `Shift+Tab` to move focus and `Ctrl+B` to collapse or reopen the sidebar.

In a file tree, use `j/k` or arrow keys to move, `Enter` / `l` to open or expand, and `h` to collapse or move to the parent. `Home`, `End`, `PageUp` and `PageDown` navigate longer lists. Selecting a folder intentionally does not force a file preview. Use the right-click menu or Commands for create, rename, copy and delete operations; destructive actions require confirmation.

## 3. Find files and search content

Earlier-build reference: [Fuzzy file-name search with Ctrl+P](/assets/guide/file-finder-filtered.webp). Current controls and layout may differ.

`Ctrl+P` opens the fuzzy file finder. Type part of a name, a relative path, or fragments such as `src parser`. With an empty query, open files come first. Use `↑/↓` to choose a result, then `Enter` to open it. Forge also reveals the corresponding path in the file tree. Use `Esc` to close the finder.

Earlier-build reference: [Global content search with file results and matching context](/assets/guide/search-global.webp). Current controls and layout may differ.

For **global content search**, click Search in the Activity Bar, or press `Ctrl+K` and select **Search file contents / regex**. Use `Ctrl+Shift+F` directly (or `Alt+/` inside the editor if your terminal cannot send it). Search also checks unsaved edits of existing files; it respects ignored paths, skips files over 2 MiB and returns at most 2,000 matching lines. Search results list file paths and matching lines; selecting a result previews its context, and `Enter` opens the exact line. Toggle case matching with `Alt+C`, whole words with `Alt+W`, or regular expressions with `Alt+R` inside the search panel. `Ctrl+R` refreshes files, Git status and the current search results by default; check `F4` if you have rebound Refresh. File-name search and content search are separate operations.

## 4. Search within the current file

[![Current v0.8.0 editor find and replace fields with matching text](/assets/current/editor-find.webp)](/assets/current/editor-find.webp "View full-size screenshot")

Press `Ctrl+F` to search **within the current document** in the editor, or select a code file and focus the preview with `Tab` before pressing it. The capture also shows the replacement field opened with `Ctrl+H` (or `Ctrl+R` in a classic terminal); the example does not apply the replacement. Enter a keyword, then use `Enter` / `Shift+Enter` to move through matches; `Esc` closes the toolbar. `Ctrl+F` behaves according to focus—use the Commands palette for global search if in doubt.

## 5. Code, Markdown and change markers

Earlier-build reference: [Rendered Markdown preview](/assets/guide/markdown.webp). Current controls and layout may differ.

For Markdown files, `F3` toggles **Preview** (rendered) and **Code** (source). Code previews support line numbers and syntax highlighting. `F6` opens blame/commit details for supported source contexts. `F7` shows a Git Change Peek near changed lines without pushing the source text down. The optional Focus Overview provides a compact map of noteworthy locations rather than a full code minimap.

## 6. Git changes and full-file diff

Press `F2` to open Source Control. The sidebar separates **CHANGES** (working tree), **STAGED** (Git index) and **HISTORY** (commits). Expand folders with `Enter`, select a changed file and inspect its diff on the right.

[![Current Forge Source Control with Changes, Staged, History and a side-by-side diff](/assets/current/source-control.webp)](/assets/current/source-control.webp "View full-size screenshot")

Forge supports full-file diff context, including unchanged lines where available. Use `Tab` to change focus; `Alt+Left` / `Alt+Right` or the horizontal scrollbar to view long lines. Click `[Open file]` in the diff heading or press `o` to locate the current working-tree file in Files. A single file may appear in both CHANGES and STAGED when it has both indexed and unindexed modifications.

## 7. Stage, unstage and commit

The [current Source Control capture](/assets/current/source-control.webp) shows one changed and one staged item in the same project.

Select an unstaged file in Git and press `Alt+A` to stage it. Select a staged file and press `Alt+U` to unstage it. With the left pane focused, selection can apply to files, folders or explicitly marked items; in a diff, it can target the current hunk. Verify the staged list before committing. Discarding a change (`x`) is separate and destructive.

Earlier-build reference: [Commit Composer with staged files, Subject and Body fields](/assets/guide/commit.webp). Current controls and layout may differ.

Press `c` from Git to open the **Commit Composer**. Verify the staged file count, enter a concise subject and optionally a longer body. Use `Tab` to switch fields. `Ctrl+S` / `Ctrl+Enter` leads to the review/confirmation action; `Enter` while editing is not an immediate commit. `Esc` cancels the dialog. Only indexed changes are included in the commit.

## 8. Commit history, blame and branches

Earlier-build reference: [Commit History with commit hash, author and changed paths](/assets/guide/git-history.webp). Current controls and layout may differ.

The Git sidebar's **HISTORY** section shows committed revisions, including local commits not yet pushed. Select a commit to see its metadata and file list, or expand its changed-file tree. `Alt+G` focuses repository history, `Alt+L` opens the commit history dialog and `Alt+H` opens file history. Use `F6` for blame details when examining supported source lines.

Earlier-build reference: [Branches dialog showing the current branch](/assets/guide/branches.webp). Current controls and layout may differ.

`Alt+B` opens **Branches**. The current branch is marked with `*`. The on-screen actions include `A` create, `r` rename, `X` delete a merged branch and `D` compare to HEAD. `Alt+W` opens Worktrees. `Alt+S` opens remote synchronization; clicking the status chip does **not** blindly push. In the right Git context, `Alt+P` pushes and `Alt+R` pulls. Verify your remote, upstream and dirty working tree before synchronizing.

## 9. Stashes

Earlier-build reference: [Stashes dialog with keyboard action hints](/assets/guide/stashes.webp). Current controls and layout may differ.

Press `Alt+Z` to manage Git Stashes. Use `A` to save the current work, `Enter` to inspect a stash diff, `a` to Apply while keeping the stash, `p` to Pop, or `X` to Drop. Read the dialog's currently displayed help before making destructive changes. A stash is not a replacement for a committed backup.

## 10. Built-in text editor

Earlier-build reference: [Forge's built-in text editor](/assets/guide/editor.webp). Current controls and layout may differ.

Select an editable file and press `Ctrl+E`. The lightweight editor supports selection, clipboard actions, line editing and undo/redo. Main keys: `Ctrl+S` Save, `Ctrl+C` Copy, `Ctrl+X` Cut, `Ctrl+V` Paste, `Ctrl+A` Select All, `Ctrl+Z` Undo, `Ctrl+Y` Redo. `Esc` exits or, if modified, opens a decision about saving, discarding or continuing editing. Unsaved edits are **not** silently saved.

<span id="11-embedded-terminal-and-tabs"></span>

## 11. Agent desktop and terminal sessions

[![A local shell in the project’s Agent desktop](/assets/current/sessions.webp)](/assets/current/sessions.webp "View full-size screenshot")

**Start a shell.** From Files, press `F8` to enter Agent and open a shell if needed. Run your project’s test command. Press `Alt+Shift+Left` to review the change in Files and `Alt+Shift+Right` to return. Switching desktops does not close the running shell. Inside a focused terminal, ordinary input, including `Esc`, belongs to its process. Click the sidebar or use `Ctrl+Shift+Tab` to return focus to Forge.

**Start a coding CLI.** Choose **+ Agent** and select an installed CLI, or **Add custom Agent** to configure one. The shell in the screenshot is not an AI response. Forge organizes sessions; your chosen CLI still needs its own installation, account and permissions.

**Switch away, reconnect or read history?** These are different operations:

- Switching desktops keeps a live session. Closing the actual session ends it.
- On Unix, set terminal persistence to **Agents** (agent CLIs) or **All** (including shells) before launching a session to keep it beyond the frontend’s lifetime. **Off** disables persistence for new sessions. Reattach a surviving PTY to continue the original process. On native Windows the terminal is not retained across frontend exit.
- **Recent** shows recorded output. Seeing it does not mean a shell or Agent is running, and it does not replay past commands. `forge runtime status` inspects runtime state on supported systems.

**Group collaboration.** Use a Group to share explicit notes, evidence and requests between independent coding agents, without appointing a permanent leader. See [Group collaboration below](#group-collaboration) for setup and safety. The experimental **+ Orchestrator** controller and its task reports are separate; see the [controller guide](https://github.com/creature-studio/forge/blob/master/docs/agent-controller.md).

## 12. Commands, Help and settings

Earlier-build reference: [Searchable Commands palette](/assets/guide/commands.webp). Current controls and layout may differ.

`Ctrl+K` opens the Commands palette to discover available operations such as search, file management, Git tools and editing. Filter by name, navigate with arrows and run with `Enter`; `Esc` cancels. `F5` opens the full user help.

Earlier-build reference: [Appearance and navigation settings](/assets/guide/settings.webp). Current controls and layout may differ.

`F9` opens Settings: Tree Sticky Scroll, Compact Folders, Show hidden files, Color theme, Code auto wrap, Focus Overview, staged/unstaged Git Gutter, and keyboard shortcut configuration. Use `↑/↓` to select and `Enter` or `Space` to apply a setting. Configuration persists across restarts.

Earlier-build reference: [Keyboard shortcuts management screen](/assets/guide/shortcuts.webp). Current controls and layout may differ.

`F4` opens the shortcut manager. Filter by Files, Git, Editor or Navigation, view effective bindings and reassign non-fixed shortcuts. The contextual footer reflects the active panel. Older one-character shortcuts advertised by earlier guides may no longer be valid defaults.

## 13. Mouse hover and compact layout

Earlier-build reference: [File-tree context menu showing mouse-accessible file actions](/assets/guide/hover.webp). Current controls and layout may differ.

Activity Bar icons, Terminal controls and Git Diff's `[Open file]` display tooltips on mouse hover. Hover is **presentation-only**: movement must never change active panels or run a command. The sidebar divider can be dragged to resize; scrollbars support quick positioning. Narrow terminals switch to a single-pane-oriented workflow so use `Tab` to alternate list and preview. Built-in Unicode icons work without Nerd Font; optional Nerd or ASCII mode is available.

## 14. Quick keyboard reference

| Shortcut | Action |
| --- | --- |
| `F1` / `F2` | Files / Git |
| `Tab` / `Shift+Tab` | Switch panel focus |
| `Ctrl+P` | Find a file by name, relative path or fragments |
| `Ctrl+F` (preview focus) | Find text in the open file |
| `Ctrl+Shift+F` / Search icon / `Ctrl+K` | Workspace content search |
| `F3` | Markdown Preview / Code |
| `Ctrl+E` | Edit current file |
| `Alt+A` / `Alt+U` | Stage / Unstage |
| `c` | Commit Composer, then `Ctrl+S` to review |
| `F6` / `F7` | Blame / Git Change Peek |
| `Alt+G` / `Alt+H` | Git repository / file history |
| `Alt+B` / `Alt+W` / `Alt+Z` | Branches / Worktrees / Stashes |
| `F8` / `Alt+Shift+Left` / `Alt+Shift+Right` | Toggle Agent/Shell / Files desktop / Agent desktop |
| `F4` / `F5` / `F9` | Shortcut manager / Help / Settings |
| `Esc` | Close or return (except when Shell owns focus) |

## 15. A complete workflow

1. Launch `forge` in your repository, use `F1` and `Ctrl+P` to find the file.
2. Read the preview, use `Ctrl+F` for in-file search and `Ctrl+E` for small edits.
3. Press `F8` for a project shell, run the tests, then `Alt+Shift+Left` to return to Files.
4. Go to Git with `F2`, select a changed file and review its full diff.
5. Stage the verified change with `Alt+A` and confirm the STAGED list.
6. Press `c`, compose a message and use `Ctrl+S` to review the commit.
7. Inspect HISTORY and verify upstream status before any optional push.

For release and compatibility details see [GitHub Releases](https://github.com/creature-studio/forge/releases/latest). For the most precise shortcut information, use `F4` in your own terminal rather than relying on old screenshots.

## Group collaboration

**Work with the coding CLIs you already use.** A Forge Group is a shared conversation for you and independent Agent sessions bound to the same Context. Forge launches your own installed CLIs (for example Codex, Claude Code, OpenCode or Droid); it does not supply their login or merge their private chat histories.

1. Open a repository with `forge .`. Go to **Agent**, create a **+ Group**, then right-click the Group name and choose **New agent in group** for each compatible installed CLI. The Group has a shared project Context. Click its name to open the Group chat.
2. Enter a note, choose a recipient with **@name**, or click **Goal to all** for a shared goal. Ordinary notes are quiet. An addressed send attempts a guarded reminder when the member's composer is safe and ready; a stored message alone is not delivery.
3. For example, ask one agent to diagnose a failing test, and another to implement a fix using the evidence. A reviewer can ask for supporting paths and report what its test actually established. Agents can use the following commands from their own bound session:

```sh
forge group status
forge group catchup
forge group send "The regression starts in src/cache.rs" --to @Nova
forge group show 12
```

Replace the recipient with an actual Group member and 12 with the message number you need. Members can quote a message in the UI or link it with `--reply ID`; `forge group search` retrieves older shared findings. **@all** is an explicit consultation of the current members in turn, not an inferred natural-language assignment.

[![Real Group chat with two simulated demo Agent sessions](/assets/current/group-collaboration.webp)](/assets/current/group-collaboration.webp "View full-size screenshot")

Captured from Forge v0.8.0 in Windows Terminal / WSL with a manual fixture handoff between deterministic demonstration agents in an isolated workspace. Neither live model inference nor automatic wake is demonstrated.

[![Group member mention picker with live demo members](/assets/current/group-mention.webp)](/assets/current/group-mention.webp "View full-size screenshot")

Type `@` to select an actual member from the picker. Confirming a member fills the name without sending the message.

[![Group message composer with a local synthetic image reference](/assets/current/group-image.webp)](/assets/current/group-image.webp "View full-size screenshot")

On supported clipboard paths, an image appears as `[Image #n]`; its text carries the local file path for the recipient to open. The capture uses a harmless synthetic PNG already in the isolated fixture; its sent record kept the complete local path. It does not show reading a user's clipboard or a binary model upload.

**Read the delivery evidence correctly.** The latest Goal can show queued reminder (input queued, not read), fetched (its exact message was returned by catchup), and reply (an explicitly linked response). None proves task completion. Inspect the repository's Git changes and run actual tests before accepting work.

**Eligibility and limits.** v0.8.1 fixes Windows Group registry locking, torn-log recovery and editor path identity. Group image staging remains available in compatible Unix environments (including WSL), not native Windows. Use the updated Unix persistent runtime for guarded automatic reminders (Linux, WSL or macOS); Windows native wake has not been verified. In some CLIs, native sandbox approval is needed before a runtime command works. If an agent is busy, has a draft, or is in an unknown composer state, Forge does not type over it. Use catchup manually when needed. Group does not grant tool permissions, lock files or guarantee correct decisions. An older runtime may still serve existing sessions after a client upgrade; save work and finish active sessions before explicitly restarting it.

The full [Group guide](https://github.com/creature-studio/forge/blob/master/docs/group-collaboration.md) provides the CLI reference, coordination protocol, history and actual test evidence, including the distinction between synthetic PTY tests and limited real model trials.

## Editor and shared context in v0.8.0

Open a repository or a single file as before. In the workspace the new untitled editor buffer can be saved using Save As. Ctrl+P also matches relative paths and fragments; Ctrl+F searches a document, and Ctrl+Shift+F (or Alt+/ in the editor) searches the workspace, including unsaved edits to existing files. When using Replace (Ctrl+H, or Ctrl+R on a classic terminal), replacement text is literal even with regex enabled; Alt+A replaces all as one undoable edit. Shared Context is a project note that members may read with `forge context`, not an automatic copy of individual conversations. See the [workspace reference](https://github.com/creature-studio/forge/blob/master/docs/usage-reference.md) for precise controls.
