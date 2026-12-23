# Native Forge orchestration

The sidebar's + Orchestrator launches a native Agent without an initial
user message. The installed skill stub delegates documentation to
`forge skill show orchestrator`.

Runtime protocol v2 owns controller/child metadata in the same registry
as the PTY. Creation and parent validation are one registry operation.
The root controller's session ID is the stable group identity. The
group name in the Runtime is the initial presentation label; the UI
projects it into its existing group model. The registry rejects children
whose parent is absent, exited, not an Agent or outside the workspace.
No session-link files or compatibility daemon exist.

### Ordinary Agents as orchestration roots

A user can ask any live Forge Agent, not only a "+ Orchestrator" session, to
create child Agents with `forge session create` or `forge agent run`. The
ordinary parent keeps its launch metadata: no `FORGE_ROLE`, no Controller
coordination and no change to its sidebar identity. Only its children carry
`Child { parent, controller, group }`, where `controller` is the ordinary
parent's ID. A child of a child records the same root, so `forge group`,
task ownership (`forge agent result/resume`) and the sidebar group resolve
through that root. If the root tab is unknown to the frontend, the Runtime
label falls back to the parent's name (or "Agent"). An existing Controller
tree is unchanged: its root and group name still come from the Controller.

The creation rules are the same for both kinds of parent: the parent is a live
Agent in the same workspace, the session limits apply, and every child is a
separate Agent session whose own tool approvals are not bypassed. Creating a
child is still an explicit user-requested action; the Skill text is not
permission to create Agents. A child does not receive the parent's Group
binding file; it shares the parent's Group through the recorded root. Two
unrelated Agents never join each other's tree.

```sh
forge session self
forge session profiles
forge session create --profile agent:codex [--name Vega]
forge session rename SESSION_ID NewName
forge session capture SESSION_ID
forge session send SESSION_ID --message 'Review the README; report findings'
```

Ordinary and child Agents automatically receive a short, stable, group-unique
name (such as `Atlas`, `Nova`, `Orion`) when created without `--name`. You can
also pass `--name` to `forge session create`, `forge agent start`, or
`forge agent run`, and rename a live Agent later with `forge session rename` or
from the sidebar context menu. The stable name is kept separate from the CLI
profile (`Codex`, `Claude Code`, etc.) and dynamic OSC task titles, and appears
across the sidebar, session list, `forge group status` / `@addressing`, dispatch
receipts, wake notices, `agent inbox`, `agent results`, and `agent result`.
Internal session IDs, task ownership, and permissions never change on rename.
`forge session rename` requires a runtime daemon that advertises
`session_rename`; older running daemons remain compatible for launch and list
without requiring a restart.

The registry cursor includes daemon generation and revision. One frontend
subscription waits on a condition variable and receives a membership
snapshot only on revision changes. A bounded idle timeout permits
disconnect detection; while the Runtime is offline the frontend retries
connection with a two-second delay. PTY output is not a registry event.
The frontend automatically attaches newly created child sessions in the
current workspace without changing the selected terminal.

Protocol v2 is intentionally incompatible with v1. A running v1 daemon
must be drained and stopped before the new client can use the default
runtime socket. Do not terminate active sessions automatically.

Limitations: the UI still owns editable presentation names, and the
Runtime retains the existing live-session capacity. Capture is a screen
snapshot, not a native transcript or completion signal. Native session
binding remains best-effort. The user must authorize separate Agent
work and ensure that a terminal is ready before sending.


### Background sessions and recent output

Detaching a persistent session leaves the original process running. Its row
stays in its original group and is marked **Running in background** when the
runtime confirms it. Click the row to reconnect, or right-click and choose
**Close session…** to end it without reconnecting first. Forge does not report
a successful close if the runtime reports a cleanup failure.

If the runtime cannot be queried, **Status unknown** means Forge has not
verified whether it is running. IDs missing from a successful runtime listing
are hidden, not relaunched. **Recent** shows retained read-only terminal output,
not a promise to resume an Agent conversation. Legacy launch records remain
available under the terminal restore menu and start a new process.
