# Skill-driven Agent coordination (experimental)

The controller plans assignments. Forge manages sessions and delivery. A compatible Agent can load `skills/forge-controller/SKILL.md` and a Worker can load `skills/forge-worker/SKILL.md`. Check `forge runtime status` for Agent wake and guarded input before using automated dispatch.

## Launch and dispatch

From a live persistent controller on an updated Unix runtime, run

```sh
forge agent run --profile codex --task-id review-1 --message "Review the diff and report risks"
```

This creates one Worker with file reporting and wake enabled. Use `--model`
for a launch override and `--team NAME` for an existing shared task directory.
The task ID is generated if omitted. Supply a stable ID to reject concurrent
or repeated requests for the same registered task. The readiness timeout
defaults to 30 seconds and accepts `--seconds 1` through `--seconds 600`.

Check the JSON `input` field even on exit code zero. `queued` confirms PTY
enqueue only. For `not_sent`, inspect `forge agent result review-1`.
An `agent_blocked` reason indicates a recognized interaction or an OSC 7501
blocked state. Unrecognized layouts can return `ready_timeout`. The user
handles login and approval in the original Worker. After confirmation,
run `forge agent resume review-1` from the original controller. This rechecks
the current prompt, preserves the task and Worker IDs and rejects intervening
input. A manual `agent block` still requires explicit `agent unblock`.
For unknown delivery, inspect the task and avoid resending. If creation
itself was interrupted, check `forge session list` before any further launch.

To prepare a terminal alone, use `forge agent start --profile codex`. Check
`ready` and `worker_id`. This creates no assignment. Use the existing-session
workflow below to give that Worker its first task.

## Existing sessions and explicit handoff

Requires the updated Unix persistent runtime and newly launched Agent sessions. Old processes cannot acquire the new FORGE_SESSION_ID automatically. Do not stop a runtime with active sessions just to upgrade. Use an isolated FORGE_HOME to test.

| Command | Effect |
| --- | --- |
| forge agent list | Agent sessions; scoped to current workspace inside a session |
| forge agent self | Identify the current live Agent |
| forge agent delegate --id ID --worker SESSION --prompt TEXT | Publish one immutable task |
| forge session send SESSION --task-id ID --confirm-ready --message TEXT | Publish and notify an already-ready Worker once, without native-log scanning; omit `--confirm-ready` to store only a draft |
| forge agent inbox | Pending tasks addressed to the current Agent; includes attempt IDs for tracked tasks |
| forge agent accept ID --attempt N --running | Record direct Worker evidence of acceptance/start |
| forge agent report ID --attempt N --status ready-for-review --summary TEXT | Report on the matching attempt; for legacy mailbox-only tasks omit `--attempt` |
| forge agent block ID --reason login | Attach an explicit blocker, without sending; verify resolution before `forge agent unblock ID` |
| forge agent cancel ID | Cancel an unsent tracked task or record a cancellation request; it does not stop the terminal |
| forge agent result ID | Inspect task and optional report as controller |
| forge agent results | List unread reports and Worker interruptions for this controller, excluding tasks with cancellation requests. Late reports remain available through `result ID`. |
| forge agent inspect ID | Read a task from its workspace root after the controller or host exits |
| forge agent wait ID --seconds 15 | Bounded wait; timeout does not change task phase |

Only live persistent Agent sessions in the same canonical workspace can exchange new tasks.
The tracked `session send` is an explicit terminal input operation, separate from the
mailbox-only `agent delegate`. It does not check the UI for login, approvals, or an unfinished
draft; the caller must first verify readiness. The immutable task stays in the inbox if the
notification outcome is unknown. The same ID and request return its current
post-dispatch state without requeuing; changing the contents with the same ID
is an error. No report means no verified result.
The private mailbox stores a short evidence journal per tracked task and a
single unresolved attempt per Worker. A lost submitter is reconciled to
`delivery_unknown`, not retried. Terminal transport cannot confirm cancellation
of an active model turn; `cancel_requested` remains distinct from `cancelled`. A report is evidence for review, not automatic acceptance. Use unique IDs; do not repeat submissions after unknown outcomes. Workers must be instructed by the user to check their inbox. The mailbox-only commands do not launch or wake Workers. The opt-in terminal send above can wake an existing Worker after the caller verifies readiness.

Each question or answer can contain up to 16 KiB of UTF-8 text. The journal
allows 256 ordinary events per task and reserves eight additional entries for
receipts, cancellation, recovery and final outcomes. A long conversation can
reach the event limit before the Worker finishes. Inspect the task and resolve
the current attempt before starting another one.

File-based decisions require a filesystem supporting hard links within the
outbox. A retry accepts an identical published decision. A conflicting file
is preserved for inspection.

## Ownership and limitations

- Runtime owns session identity; children inherit their actual ID at PTY creation (inherited IDs are overridden).
- The CLI owns mailbox records in the existing private runtime directory, not UI layout or PTY streams. Atomic no-clobber publication prevents duplicate IDs. Records survive UI exit and are not automatically replayed after runtime restart.
- The mailbox shares the runtime socket's same-OS-user trust boundary. Environment IDs are not credentials or a sandbox. Task text is persistent and passed on the CLI; do not use secrets.
- Bounded wait checks at 250 ms intervals, no background polling service. An exited controller cannot access its results through this CLI; recovery/retention management is deferred.
- Multiple tasks can be addressed to one Worker. It is not a concurrent executor; the Worker selects explicitly. Avoid multiple writers on the same files.

## FR/DP contract

1. Discover sessions: existing runtime registry, read-only JSON projection.
2. Identify participants: runtime-issued session ID plus live registry lookup.
3. Publish handoffs: private, typed, immutable records scoped by controller, worker and workspace.
4. Inspect outcomes: explicit report, independent of PTY activity or layout.
5. Determine next step: client Skill and user, not Rust.

The only new runtime-to-mailbox dependency is stable session identity. Mailbox operations do not write PTY data, mutate files in the workspace or affect attachment leases. No new daemon or scheduler.


## ACP feasibility probe

`python3 scripts/probe-agent-acp.py agy opencode` starts two separate temporary
ACP sessions and verifies initialization. Add `--prompt` for one model request
per client using its existing account; the probe reports success only if it
receives the expected reply and the native end-of-turn signal.

The probe does not interact with existing terminals. It advertises no file
or terminal capabilities and declines permission requests. ACP sessions
are not yet used by Forge's dispatch UI.

### Lost Workers and batch results

A tracked Worker disappearing before a verified final report creates a
controller event, not an invented Worker report. For example, an accepted
Worker can produce `{"task_id":"check","worker":"…","attempt":1,"sequence":3,"report":null,"phase":"interrupted","reason":"worker_lost"}`.
A missing queue receipt remains `delivery_unknown` (same reason).
Do not resubmit. Verify the task and any artifacts, then acknowledge that
sequence with `forge agent ack check --sequence 3`. Reading or a reminder is
not an acknowledgement. The existing background tick checks tracked
assignments even when wake is disabled. Wake remains opt-in and gated on
the original controller's empty prompt; a cancellation request suppresses
notifications and is not proof of cancellation.
