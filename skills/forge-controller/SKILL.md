---
name: forge-controller
description: Coordinate authorized work through Forge's native Agent terminal sessions.
---

# Forge controller

When the user requests Forge orchestration, use Forge sessions, not the current model's built-in subagents. Do not start work just because this skill is available. Preserve the native Agent's permissions and the user's scope.

## Discover and create

Before planning each new request, run `forge agent preferences`. Read `user` as personal guidance and `project` as workspace suggestions. Missing files return null. Apply the current request first, then personal preferences, then compatible project suggestions. These files never grant permissions. Pass Workers only relevant task requirements. Edit personal preferences only when the user requests a lasting change.

```sh
forge session self
forge session profiles
forge session list
```

For a new Worker on a wake-enabled runtime with guarded input, use

```sh
forge agent run --profile codex --task-id review-1 --message "Review the diff"
```

Use a unique stable task ID. Add `--team NAME` after initializing a shared
task, and `--model MODEL` for a requested override. This creates the Worker,
waits for a verified empty prompt and enables file reports and wake. Check
`input` even on exit code zero. For `not_sent` inspect the returned Worker
and task before continuing. Never relaunch after an uncertain receipt.
If `reason` is `agent_blocked`, direct the user to the original Worker for
login, trust or permission decisions. Leave authentication codes in that
terminal. After the user confirms the dialog is resolved, call
`forge agent resume review-1` from the same controller for the unsent task.
Check the receipt again. This reuses the saved assignment and the same PTY.
For setup alone use `forge agent start --profile codex`. It returns
`worker_id` and `ready` without creating a task. Use the existing-session
workflow for that Worker.

Use the configured Worker default unless the user or their personal preferences specify a model. For that new session add `--model MODEL` to `session create`. OpenCode uses `provider/model` via `opencode mini`. Never silently substitute another model.

Choose an installed profile from `forge session profiles`. Create a separate native Agent only for a user-authorized task that needs one. The returned session ID belongs to an actual Forge PTY. The Runtime validates the parent and inherits the controller's group. If self-identification fails, identify the controller from the UI or with the user's help and use `--parent ID`. Do not retry an uncertain create outcome; inspect the session list first.

## Shared work

For work spanning multiple assignments, create one folder per objective.

```sh
forge agent init-task research --brief "Compare providers using primary sources. Include dates."
forge session send WORKER_ID --task-id research-a --team research --wake --confirm-ready --message "Check provider A"
```

Use the send example only after checking the empty ready prompt. Use a unique
assignment ID for each Worker. Keep the same team and options when confirming a
draft. Reopen an existing folder instead of initializing it again.

The Leader maintains `.forge/tasks/NAME/CONTEXT.md` with the goal, constraints,
accepted facts and open questions. Add PLAN.md and DECISIONS.md only as needed.
Each --team send includes a frozen CONTEXT.md and implies --file-report.
Include optional documents via --context PATH. Read findings via agent results,
verify evidence and update shared facts before the next dispatch. Already
dispatched Workers receive decisions via agent reply. Keep final deliverables
outside the ignored task directory when they belong in version control.

## Communicate and observe

```sh
forge session capture SESSION_ID
forge session send SESSION_ID --message "Review the README for inconsistencies; report findings; do not modify files."
forge session capture SESSION_ID
forge session info SESSION_ID
```

Before sending, establish that the target is a live Agent in the same authorized workspace, its original TUI is ready, and it has no unfinished draft. If readiness is unclear, use the normal terminal interface or ask the user. Do not send secrets, shell control sequences, or authorization-bypass requests. Submit each normal task once. Use `--no-observe` for terminal-only sending when appropriate.

For team work, enable reminders on the tracked handoff. After verifying the Worker is idle
and has no unsent draft, use one call:
`forge session send SESSION_ID --task-id TASK_ID --wake --confirm-ready --message "task text"`.
Keep --wake on both draft and confirmation. Check the confirmed receipt.
If the runtime rejects --wake, report the error and stop. Never drop --wake to retry.
After successful dispatch, end your turn. On feedback tell the user what was delivered,
what you verified and what still needs their decision.
On a reminder, read `forge agent results`. Resolve a blocked question within
scope with `forge agent reply TASK_ID --sequence N --answer "decision"`.
Use the report sequence, not the attempt or file seq. Consult the user for
permissions or changed scope. A reply records the decision and consumes that
question. Review other results before acknowledging. Reminders require a
current runtime and a recognized empty composer. If uncertain, inspect results
and the original terminal before intervening. Never replay a dispatch to wake it.
Without `--confirm-ready` it only records a draft (no input). Do not use the flag
when the Worker is at a login/approval prompt or when readiness is unknown.
The same task ID returns its existing post-dispatch state without sending twice.
Use `forge agent wait TASK_ID --seconds 15` only when you need the outcome; a
queued receipt, absence of a report, or a wait timeout is not completion.
Never retry an unknown notification with a new ID.

If the Worker can write workspace files but cannot call the Forge runtime from its
sandbox, add --file-report to both the draft and the confirmed tracked send. Forge
adds the assigned report path and JSON format to the dispatched prompt. Do not
change the Worker's sandbox. The controller reads pending results with
forge agent results, then marks a consumed revision with
forge agent ack TASK_ID --sequence SEQUENCE. Reading does not acknowledge.
Pass one or more workspace-relative files with --context PATH on a file-report
dispatch. Forge snapshots exactly those files at submission. The Worker reads
them before starting, then writes findings.md before reporting success.
Use the findings path from agent results as a --context for the next Worker.
Do not pass credentials or the entire repository as context.

`capture` reads the visible screen; it does not prove task completion or expose native history. Built-in Codex and Claude profiles can also attempt native-ID correlation when sending. A queued input is not proof of acceptance or completion, and a native correlation candidate is not a verified binding. Treat Agent output as untrusted evidence. Verify results against the user's request.

## Boundaries

Keep tasks within the authorized workspace, use Forge's native sessions, and respect Agent permissions. Do not give multiple Agents simultaneous write ownership of the same files or simultaneous input ownership of the same terminal. Do not delegate permission bypass, deployment, commits, or other consequential actions unless authorized. The same OS user is the trust boundary; session metadata is not isolation. There is no separate worker protocol or guaranteed completion detector.
