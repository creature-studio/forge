# Forge TUI

**Your project. One terminal.** Open a repository, find a line of code, stage the part of the diff you meant to change, then switch to the shell where your tests are running. Forge keeps the file view, Git review and terminal sessions together. Built with Rust and Ratatui by Creature Studio.

[Website](https://forge.runs-on.dev/en/) · [Guide](https://forge.runs-on.dev/en/guide/) · [中文指南](https://forge.runs-on.dev/guide/) · [Download](https://github.com/creature-studio/forge/releases/latest) · [Changelog](CHANGELOG.md)

![Forge Files desktop with the project tree beside an open source file](web/public/assets/current/workspace.webp)

## Install and open a project

Prebuilt releases cover **Linux** (glibc, x86-64 and ARM64), **macOS** (Intel and Apple Silicon) and **Windows x64**. Git is needed for Git actions. A model account is not needed to use the file manager, editor, Git client or shell.

**Linux / macOS** ([inspect the script](install.sh)):

```sh
curl -fsSL https://forge.runs-on.dev/install.sh | sh
```

**Windows PowerShell** ([inspect the script](install.ps1)):

```powershell
irm https://forge.runs-on.dev/install.txt | iex
```

Both installers check the downloaded archive against the release's SHA-256 list. The Unix default is `~/.local/bin`; Windows uses `%LOCALAPPDATA%\Programs\Forge\bin` and updates the user PATH. On Unix, add the install directory to `PATH` if needed; on Windows, open a new terminal after installation. You can also [download an archive and its checksum](https://github.com/creature-studio/forge/releases/latest).

```sh
forge .              # Open this directory, even inside a larger Git repository
forge "notes.md"     # Open one file in the standalone editor
```

A new file isn't created until you save it. In the standalone editor, **Ctrl+S** saves and **Ctrl+O** opens the parent workspace without losing the buffer. For a path named like a command, use `forge ./update`. On Linux/macOS, `forge update --check` checks for an update; on Windows, close Forge and rerun the installer.

## Follow a change through Forge

**1. Find the code.** In the **Files** desktop, use **Ctrl+P** to open a file or **Ctrl+K → Search file contents** to search the project. Read the source, switch Markdown between preview and code with **F3**, or press **Ctrl+E** to edit.

**In development builds:** Ctrl+P also matches relative paths and fragments such as `src parser`; an empty query puts open files first. **Ctrl+F** searches the current document. **Ctrl+Shift+F** searches the workspace, including unsaved edits to existing files; use **Alt+/** in the editor if a terminal can't send Ctrl+Shift+F. Use **Alt+C / Alt+W / Alt+R** for case, whole word and regex, or **Enter** on a result to jump to its line and column. Workspace search respects ignored paths, returns at most 2,000 matching lines and skips files larger than 2 MiB.

In the editor’s Replace prompt (**Ctrl+H**, or **Ctrl+R** on a classic terminal), replacement text is literal, even in regex mode: `$1` inserts `$1`. **Alt+A** replaces all matches as one undoable edit; if there are more than 10,000, nothing is changed.

**2. Review the diff.** **F2** opens the Git view in the same project. Select a changed file, review its diff in context, then use **Alt+A** to stage the selection or **Alt+U** to unstage it. Need just part of a file? Use the diff's hunk or line actions. Open the commit composer with **c** when the staged set is right. Branches, stashes, worktrees, history and blame are available without leaving Forge.

![Forge Source Control showing changed files and a selected diff](web/public/assets/current/source-control.webp)

**3. Run the tests.** Click **Agent** in the top bar and choose **+ Shell**. Run the project's test command in that shell. Switch back to **Files** to inspect a failure; the running command stays in its session. Click **Agent** again to return to the same terminal. This desktop works with an ordinary shell even when no coding agents are installed.

![Forge Agent desktop with a project session sidebar and an ordinary shell](web/public/assets/current/sessions.webp)

*All three views show Forge running against an isolated demo repository. The terminal in the third image is a shell, not a simulated model conversation.*

### Keep a terminal after closing the UI

On **Linux, WSL and macOS**, **F9 → Keep sessions in background** selects which **new** sessions a separate runtime retains: **Off**, **Agents** (agent profiles only) or **All** (including shells). Returning to a retained session reconnects to the original process; explicitly closing the session ends it. **Recent** is retained output, not a live shell or a resumed model conversation. Native **Windows** supports local sessions, not this persistent runtime.

### Use your own coding CLI (optional)

Choose **+ Agent** for a CLI already installed on your PATH, such as Codex, Claude Code, OpenCode, Gemini CLI or Droid. Add other commands through **+ Agent → Add custom Agent**. Forge doesn't bundle the models or sign in for you. Group related sessions in the sidebar and use **Review changes** to see what changed across the repository; that view doesn't assign each diff to a particular agent.

**Experimental orchestration** is separate from opening a CLI. On a compatible Unix persistent runtime, **+ Orchestrator** can start a controller that hands a named task to a worker. The controller can read the worker's explicit report. Queuing terminal input or seeing an idle prompt does **not** establish that the task succeeded. When an agent needs login or approval, handle it in that agent's terminal. See the [controller workflow](docs/agent-controller.md) and [custom CLI setup](docs/orchestrator-skill.md#adding-a-custom-cli) before trying it.

## Shortcuts to start with

| In the workspace | Action |
| --- | --- |
| **F1** / **F2** | Files tree / Git view |
| **Ctrl+P** / **Ctrl+K** | Find a file / command palette |
| **Alt+Shift+←** / **Alt+Shift+→** | Switch between the Files and Agent desktops |
| **F8** | Enter the Agent terminal from Files; return to Files from an active terminal |
| **F6** / **F7** | Blame details / change peek in source view |
| **F4** / **F5** / **F9** | Shortcut settings / help / settings |

Focused editors, terminals and dialogs have their own keys. If a terminal host intercepts a shortcut, the desktop tabs, toolbar and context menus also work with the mouse. See the [shortcut reference](docs/keyboard-shortcuts.md).

## Build and explore

Rust **1.89+** and Git:

```sh
git clone https://github.com/creature-studio/forge.git
cd forge
cargo build --release --locked -p forge
cargo test --workspace
```

The executable is `target/release/forge` (Windows: `target\release\forge.exe`). The examples above target [v0.7.2](https://github.com/creature-studio/forge/releases/tag/v0.7.2). Development builds can also support editing source directly in the Files pane and reading a session group's shared context with `forge context`, and letting Agents in a Group exchange notes and requests with `forge group` ([guide](docs/group-collaboration.md)). Those changes are not in v0.7.2; check `forge --version` and `forge --help` before following instructions for a development build.

- [Workspace capabilities](docs/workspace-capabilities.md) · [Session and runtime behavior](docs/runtime-orchestration.md)
- [Release and update guide](docs/releasing.md) · [Themes](docs/themes.md) · [Syntax highlighting](docs/syntax-highlighting.md)
- [How Forge compares to Lazygit](https://forge.runs-on.dev/en/compare/lazygit/) · [How it compares to Yazi](https://forge.runs-on.dev/en/compare/yazi/)
- [Report an issue](https://github.com/creature-studio/forge/issues) · [MIT license](LICENSE)

<details>
<summary>Diagnose a terminal rendering issue</summary>

In a separate instance, set Terminal persistence to **Off** and launch a matching local session with `FORGE_PTY_TRACE=agy forge .` (replace `agy` with the exact profile ID or executable name). Tracing is off by default and does not record attached persistent sessions. The bounded `forge-pty-*.jsonl` trace in the system temporary directory contains PTY output and screen data. That output can include echoed commands, private code and credentials. Review it locally before sharing, don't replay raw output in a terminal, and delete it after diagnosing the problem.

</details>
