# Lazy native session binding (experimental)

Forge's persistent terminal ID is always the primary session identity.
Native Agent identity is optional. This observation path does not change
Agent startup, install hooks, send additional prompts, or replace its TUI.

## CLI

- `forge session list` — list existing runtime sessions as JSON.
- `forge session info FORGE_ID` — inspect a session and its last observation.
- `forge session send FORGE_ID --message 'Review the README'` — enqueue a single
  printable-line prompt plus Enter in the original terminal. Codex and Claude
  built-in profiles automatically observe native records before input; override
  using `--provider codex|claude` for custom profiles. Other profiles just enqueue.
  The caller must ensure the target is an idle Agent with an empty input draft.
  No screen-state inference or automatic retry.
- `forge session send FORGE_ID --no-observe --message 'Review the README'`
  — terminal-only fast path; no native directory scan, watcher or evidence write.
- `forge session correlate FORGE_ID --provider codex --message 'Review the README' --seconds 30`
  — observe a human-submitted message without sending input. Wait for the
  "Observation ready" stderr marker before submitting.
- Omit `--message` to read exact message bytes from stdin. Do not send secrets.
  Send currently accepts single-line printable text only, not control keys,
  multiline paste or shell commands intended for an idle shell.

Send returns JSON with `input: "queued"`, optional `native_evidence`, and
optional `observation_error`. "Queued" is a runtime acknowledgement, not
proof that the Agent accepted or completed a prompt. Native observation uses
a bounded window (default three seconds, configurable `--seconds 1..60`).
Failure to initialize or complete the observer cannot replay input: if no
input was attempted, enqueue once; if attempted and not acknowledged, return
an uncertain-outcome error. Inspect the terminal before retrying.

## Native sources and performance

Codex uses `CODEX_HOME/sessions` (normally `~/.codex/sessions`); Claude uses
`CLAUDE_CONFIG_DIR/projects` (normally `~/.claude/projects`). Roots follow
the CLI environment, not arbitrary custom Agent environments.

Observation establishes a file-length/inode baseline. Filesystem notifications
wake the observer; ordinary file changes inspect only deduplicated changed
paths. Access events are ignored, and the callback uses a bounded 256-event
queue without blocking; overflow or backend rescan flags mark evidence
incomplete. There is no fixed coalescing sleep or idle polling loop. A full
metadata reconciliation runs at the end and on directory changes. Each
changed record is incrementally parsed, with a 4 MiB per-file append limit.
Codex session metadata is read for identity; generated environment context
is not treated as user input. Exact text, canonical cwd and provider record
identity must agree; Claude sidechains and tool results are excluded.

The observer is command-scoped. Initial/final scans are still O(number of
records), and simultaneous observations duplicate that setup cost. A shared
provider-level observer with a per-session cursor would remove that cost
in a future revision. No absolute latency or CPU claims without measurement.

## Outcomes and boundaries

- `unknown`: no qualifying observation in the window.
- `candidate`: one matching record, not proof of PTY ownership.
- `ambiguous`: multiple matching records; never select one by recency.
- `incomplete`: incomplete observation evidence (e.g. replacement, truncation,
  malformed records, watcher error, overflow).

The last observation is atomically saved in the private runtime directory
under `native-session-evidence/FORGE_ID.json` with provider, timestamp,
candidate native ID and record path. Prompt text is not copied into that file.
It is historical evidence, not a confirmed or current binding. The CLI
does not yet arbitrate concurrent observations or automatically rebind on a
native conversation switch. No history is exposed through an unconfirmed
association. Native formats can change; late identical messages are possible.
Do not infer completion from queued input or a unique candidate.

## FR/DP separation

- Terminal identity and operation: existing Runtime registry and PTY owner.
- Native identity evidence: read-only provider record parsers, changed-path
  observation and explicit uncertainty.
- User input: unchanged native TUI; the CLI queues one explicit request;
  observation initialization precedes it only when requested/available.
- Coordination policy: controller Skill, not a workflow scheduler.

Next: shared provider observer, repeated independent evidence and explicit
confirmation/invalidations, then history on a verified association.
Grok, AGY, Droid and OpenCode still need provider-specific verification.
The existing mailbox API is retained as an optional compatibility path.
