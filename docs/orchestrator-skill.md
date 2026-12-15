# Native Orchestrator launch

## Adding a custom CLI

Choose **+ Agent → Add custom Agent** or **F9 → Add custom Agent**.
Enter a unique ID, a display name and the installed command with its
arguments. Quote paths containing spaces. Forge checks executable availability
without running the program. Use **+ Agent** to try a normal session.
Use **F9 → Edit Agent** to change it. Clearing the name and confirming the
ID removes the profile while keeping existing sessions alive. Use
**Configure Agent / Shell profiles** for environment variables and cwd.

On Unix, the final field controls **+ Orchestrator** for new sessions.
Persistent Agent sessions must be enabled.

| Leader arguments | Effect |
|---|---|
| Blank | Keep native detection. New custom IDs are available as ordinary Agents and Workers. |
| `manual` | Start a controller with the base arguments. Ask it to run `forge skill show orchestrator` and follow the manual before coordinating. |
| `--system-prompt {prompt}` | Example for a CLI supporting this flag. Use the actual client's syntax. Forge appends the arguments and replaces one standalone `{prompt}` with the bundled role. |

For example, the following profile can be created through the wizard or
in `config.toml`. Use `leader_args = []` for manual loading.

```toml
[terminal.profiles.demo]
agent = true
name = "Demo"
command = "myagent"
args = ["--interactive"]
leader_args = ["--system-prompt", "{prompt}"]
```

The CLI must be able to run Forge commands for autonomous coordination.
Argument loading does not install a global Skill or type into a live prompt.
Some clients interpret positional arguments as a first user message.
Check the client syntax before using positional `{prompt}`. Automatic wake
still depends on runtime support and recognition of the idle terminal.

## Team preferences

Write ordinary Markdown in `~/.forge/ORCHESTRATION.md` (or
`$FORGE_HOME/ORCHESTRATION.md`). Keep personal choices here, outside installed
Skills. Add project suggestions in `.forge/ORCHESTRATION.md` at the workspace
root. For example, “For research, split source gathering across inexpensive
Workers. Bring conflicting evidence to the Leader for review.”

Inside a persistent Forge Agent session, `forge agent preferences` reads both
files on demand and returns JSON with `user` and `project` fields. Missing
files yield null. Each file must be regular UTF-8 Markdown up to 16 KiB.
The Leader is instructed to read them before planning a new request.
Current user instructions take priority over personal preferences, followed
by compatible project guidance. The model interprets the text. It cannot
change the model of an already launched Leader or confer permissions.
Forge does not copy this text into Worker prompts. Other local sessions may
still read the files, so keep secrets out of them.

## Choosing models

Set defaults in `~/.forge/config.toml` (or `$FORGE_HOME/config.toml`) and restart
Forge. Replace the example values with IDs available to your clients.

```toml
[terminal.leader_models]
agy = "your-leader-model"

[terminal.worker_models]
opencode = "provider/model"
```

Keys are built-in client names without the `agent:` prefix. Leaders support
`agy`, `codex` and `claude`. Workers also support `opencode`. Omit a key to
keep native defaults. Use `agy models` or `opencode models` to find IDs.
For one new Worker, `forge session create --profile opencode --model provider/model`
overrides the Worker default. Existing sessions retain their own selection.
Profiles with custom arguments should specify the model in those arguments.

OpenCode model selection requires `opencode mini --model` (checked against
2.2.5 CLI help). Its prompt may differ from the full UI, so verify readiness
with `session capture` and check `agent results` manually if reminders are
unavailable. The native client validates model availability. These defaults
do not enforce a spending limit.

## Starting a controller

In the Agent sidebar, **+ Orchestrator** starts a persistent controller in
the current workspace and gives Codex or Antigravity a short, native role.
It does not send an initial prompt. The model uses the role on its first
user-requested turn; the role is not a permission grant.

- **Codex**: Forge reads the installed client's effective configuration
  through its local app-server and uses a process-only developer instruction.
  If custom developer instructions are already present, or the effective
  configuration cannot be read, Forge does not overwrite them and does not
  silently launch an unconfigured controller. Ordinary Agent launch remains
  available.
- **Antigravity (agy)**: Forge stores a versioned main-agent definition in a
  dedicated Forge-owned directory, adds only that directory with `--add-dir`,
  and selects that role with `--agent`. It keeps the original working
  directory and does not write into the repository or Google user config.
  The role exposes `view_file` and `run_command` so it can invoke Forge's
  session CLI; it does not change Agy's execution mode, approval settings,
  or sandbox. Native workspace trust, login, and command prompts still apply.
  Start a fresh controller to pick up a new role definition; reattaching a
  running controller preserves its original tool list.
- **Claude Code**: unchanged legacy Skill discovery; not part of this native
  launch support.

**+ Agent** and workers created by a controller receive neither native role.
A live controller can be reattached without rerunning its startup.
Replacing or duplicating a terminal is not automatic controller promotion;
create a fresh controller explicitly. Forge runtime identity and grouping
are separate from the model's instructions.

The native roles embed the small controller Skill from
`skills/forge-controller/leader.txt`. A tracked send with `--wake` adds
`skills/forge-worker/worker.txt` to that assignment without installing
anything globally. After a blocked report, read `forge agent results` and
reply with `forge agent reply TASK_ID --sequence N --answer TEXT`.
The original Worker can read `forge agent answer TASK_ID` or its assigned
decision file even if its prompt layout prevents automatic notification.

The native roles refer to the current Forge binary, not a possibly older
`forge` on PATH. The CLI remains the version-matched source for the manual:

```sh
forge skill show orchestrator
forge skill install orchestrator --agent codex
forge skill install orchestrator --agent claude
```

Manual skill installation is opt-in and does not overwrite a different
user-owned file. It is not required for native Codex/agy role launch.
