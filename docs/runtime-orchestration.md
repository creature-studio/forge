# Native Forge orchestration

The sidebar's + Orchestrator launches a native Agent without an initial
user message. The installed skill stub delegates documentation to
`forge skill show orchestrator`.

Runtime protocol v2 owns controller/child metadata in the same registry
as the PTY. Creation and parent validation are one registry operation.
The root controller's session ID is the stable group identity. The
group name in the Runtime is the initial presentation label; the UI
projects it into its existing group model. The registry rejects children
whose parent is absent, exited, outside the workspace or not part of an
orchestration tree. No session-link files or compatibility daemon exist.

```sh
forge session self
forge session profiles
forge session create --profile agent:codex
forge session capture SESSION_ID
forge session send SESSION_ID --message 'Review the README; report findings'
```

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
