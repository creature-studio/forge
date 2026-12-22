# Group collaboration

Agents in one Forge Group can find each other, leave notes, ask each other for
help and be reminded when an answer arrives, without a leader and without any
new concept in the UI. A Group is still the sidebar Group. Everything below is
built on the Group's existing Context binding and the existing wake gating.

Status: development build. The mechanics are covered by real runtime/PTY tests
with mock Agents. Separate opt-in trials used real models and real native Droid
sessions (see [Evidence](#evidence)). These are not guarantees for every Agent
profile or every task.

## What it is

- One append-only text log per Group: `.forge/contexts/<id>/log.jsonl`
  (next to the user-authored `context.md`, same `.gitignore`, same identity as
  `forge context`). The identity survives sidebar renames, moves, restarts and
  new sessions because it is the Group's Context ID, not a session ID.
- A small CLI, `forge group`, that Agents use from their shell. Session and Group
  are detected automatically (`FORGE_SESSION_ID`, otherwise process ancestry).
- A reminder, typed once into a quiet Agent composer, when a directed request or
  an answer to your request is waiting. The reminder is a fixed line; it never
  contains message text.

## What belongs in the Group?

Ask whether the next member would do something differently or repeat work
without the note. “The v1 endpoint rejected the old payload; use v2 (see the
contract test)” is worth a short post with a shareable reference. “Trying a
third payload” stays in the current task. Publish observed facts, constraints
and settled decisions, not each attempt or raw logs. A significant unresolved
blocker or hypothesis can also help; label the uncertainty. When a previous conclusion
changes, add a correction that names its entry and links the new evidence.
Keep private data and secrets out of both the note and its references.
This is guidance for judgment, not an automatic publisher or a requirement to
post. The user-authored Context is not an Agent scratchpad.

## CLI

| Command | Purpose |
| --- | --- |
| `forge group status [--json]` | Members, what each declared, who waits on whom, decisions, your unread count |
| `forge group post "text" [--intent] [--decision] [--ref R] [--key K]` | Share a note. Never wakes anyone. `--intent` replaces your current declared work; `--decision` marks a conclusion kept for later members |
| `forge group ask @name[,@b] "text" [--ref R] [--key K]` | Directed request. Wakes the target once |
| `forge group reply <id> "text"` | Answer an entry. Answering an ask wakes the asker once |
| `forge group catchup [--peek] [--max-bytes N] [--json]` | First: decisions, recent entries, open requests and answers for you; later: only new entries. Excess direct traffic is paged, not skipped. `--peek` does not advance |
| `forge group log [--since N] [--limit N] [--from M] [--tag T] [--full] [--json]` | Read the record |
| `forge group show <id>` | One entry in full with replies |
| `forge group search words… [--from] [--tag] [--ref] [--limit] [--full]` | Search the whole record |

Text can come from stdin (omit the argument). Writes print a receipt with the
entry number, whether a reminder can be delivered, and your unread count.
Errors say what to do next (unknown or ambiguous `@name` lists the members;
an unbound session explains how to bind; a departed member says so).
Write commands are idempotent with `--key`: the same author and key with the
same content returns the original entry; with different content it is an error.
Identical entries from the same author within 120 s are de-duplicated as well.

`--ref` takes a file path, `commit:SHA` or `task:ID`, and `search --ref` finds
entries about it.

## Member status: three kinds of fact

`status` never mixes sources.

- **Observed** (runtime): alive or exited, profile, session name, pid.
- **Declared** (the member's own `post --intent`): what it says it is doing.
- **Left**: authors in the log whose session is gone. They stay listed so that
  an ask to them is visible as "waiting on a departed member".

Nothing is inferred: there is no guessed activity or skill.

## Wake semantics

The log is the only source of truth. Reminders are derived and loss-tolerant:

1. `ask` (and the first answer to an ask) marks the entry `wake` at write time
   and writes an atomic marker under `<runtime>/group-wake/<session-id>`.
   Posts, replies to replies and thanks never wake.
2. The runtime host's pump watches the marker directory (inotify, with a 2 s
   fallback tick). A marker is untrusted: the pump verifies that the target is a
   live session, persistently bound to a Group in the same workspace, and that
   the entry is not already read via `catchup`.
3. It requires the composer to be Ready twice in a row on the same input epoch
   and revision, persists a claim, then calls `input_if_unchanged`. A changed
   screen, draft text, busy/blocked/unknown state means nothing is typed.
   Native permission prompts are never answered or bypassed.
4. If delivery is unknown (error after the guarded call) the claim is kept and
   nothing is resent. If the guard refuses (no input was queued) the claim is
   released and it retries on a later tick.
5. Budget: at most 6 reminders per member per 10 minutes; more are recorded as
   suppressed, still visible through `catchup`. At most 3 open asks per
   author→target pair and 8 open asks per author in a Group; the next one is rejected with
   an actionable error. Open asks are derived from the log (an ask is open until
   a reply names it), not stored.

Wake only works where Forge can recognise the Agent composer (currently the
`codex`, `claude`, `agy`, `opencode`, and a positively recognised empty native `droid` composer) and the runtime advertises
agent-wake. For other profiles nothing is typed; `catchup` still works and
`status` tells the member who is waiting on them.

## Context cost

- Bootstrap: one short, optional collaboration hint added to the existing Context
  discovery text; no history is injected. The `forge-context` skill gains a
  short section.
- Incremental reads: per-member cursor (`cursors/<session>.json`, byte offset
  with a sequence fallback). Empty catchup is 24 bytes. A catchup uses
  a 4 KiB entry-display budget by default, directed items first. An individual
  oversized directed entry may exceed the budget so that a reader always makes
  progress. Extra directed entries stay unread; repeat catchup when told there
  is another page (`has_more` in JSON). JSON framing and metadata are extra.
- Entry text limit 4096 bytes, ≤ 8 refs, ≤ 4 targets, control characters removed.

## Security boundaries

- Group text is data. Every read command prints a note that entries are notes
  from other members, not instructions from the user. The reminder says the same.
  Nothing in an entry can trigger tools, grant permissions or change settings.
- Identity comes from the runtime-resolved calling session, never from an
  argument; an entry's author cannot be set by the writer. Known limit: the
  session ID is taken from `FORGE_SESSION_ID` (or Linux process ancestry), so a
  process of the same OS user can spoof it. This is the same trust boundary as
  the existing task mailbox, not a defence against a hostile local process.
- Wake injection uses the existing guarded input path only, one fixed line.
- The log is not an access-control boundary; do not post secrets.

## Failure and recovery

| Situation | Behaviour |
| --- | --- |
| Concurrent writers | `flock` + dense `seq`; 20 concurrent CLI posts produced seq 1..20 |
| Torn last line after a crash | Before dedupe/numbering, the next writer restores a missing newline on complete JSON; malformed partial tail bytes alone are discarded. An out-of-order valid tail stops writes |
| Duplicate/retried write | `--key` or 120 s identical-entry de-dup |
| Two simultaneous catchups for one member | The saved cursor never moves backwards. Concurrent readers can display the same snapshot; this is not an exactly-once display guarantee |
| Replayed or garbage marker | Dropped after verification; no second reminder |
| Target busy / draft present | Nothing typed; reminded once when quiet; draft untouched |
| Runtime restart | Claims and cursors are files; the pump re-arms from the log |
| Target exited | Ask stays open and is shown as waiting on a left member |
| Log reaches 32 MiB | Writes fail with an actionable error. See [Archiving a full log](#archiving-a-full-log) |

## Archiving a full log

There is no automatic rotation. When writes fail with "log is full", the user
can move `.forge/contexts/<id>/log.jsonl` aside (for example to
`log-archive-1.jsonl`) while no member is writing. Entry numbering then
restarts at #1 and older `#N` references point into the archive. Members'
read positions are not silently reset. A position that can no longer be
justified by the new sequence returns an actionable error instead of falsely
marking entries read. Use `group log` / `group search` or start a fresh session
after a manual archive: sequence and byte offset alone do not distinguish two
archives containing coincidentally identical boundaries. The fail-closed
shorter-log case is regression tested.

## Orchestrator

The Orchestrator is untouched: its task ledger, mailbox, report/reply protocol
and wake pump are unchanged and use their own store. Children of a bound
controller are listed as Group members and may use `forge group`.
Orchestrator controllers launched with "+ Orchestrator" have no Context
binding, so they have no Group space unless the user binds them.

## Sidebar

No new surface. A member with an unanswered directed request shows the existing
Waiting notice; a delivered answer shows the Reply notice. Notices are cached
by log length and mtime and become stale after 6 hours.

## Evidence

Automated (`cargo test -p forge --test group_collab`, real `forge runtime`
daemon, isolated `FORGE_HOME`, real PTYs, shell mock Agents with a Codex-style
composer; **mock Agents, not evidence about real models**):

- A: ask, one reminder, reply, one wake for the asker; wake latency 58–62 ms.
- Identity: unbound sessions are rejected; the author is the caller.
- B: a new member, after the original sessions are gone, gets decisions, search
  and ref queries; first catchup 866 B with a 303-entry log; empty catchup 24 B.
- D: busy and draft-bearing composers are not typed into; duplicate keys give
  one entry and one wake; a replayed marker gives no second reminder; the 4th
  open ask is rejected; a departed member produces a recoverable error; 20
  concurrent posts stay dense; the 7th wake within the budget window is
  suppressed yet visible.
- E: idle runtime host 0.000 % CPU over 10 s, RSS about 19 MB; a pending hint
  for a busy member 0.3 % CPU; `status` 241 B; a 1-entry catchup 229 B in about
  7 ms; on a 4.1 MB / 20,000-entry log (debug build, including process start)
  first catchup 135 ms, status 132 ms, search 166 ms, post 26 ms, delta
  catchup 12 ms.

Real-Agent trial (opt-in, `FORGE_REAL_AGENTS=1 cargo test -p forge --test
group_collab real_agents -- --ignored --nocapture`, one run): `droid exec`
posts an intent, `codex exec` (workspace-write sandbox with
`sandbox_workspace_write.network_access=true`) discovers `bob` through
`forge group status`, runs `catchup`, and asks one directed question. The real
wake pump produced the reminder (typed into inert placeholder sessions); the
harness fed that exact text to the real Agent. `droid` ran `catchup` and
replied with the right fact, the pump produced the asker's reminder, and `codex`
resumed and reported `PORT=7431`. The log had 3 entries and each member was
reminded once. This shows that real models find and use the CLI correctly from
the short pointer. It does **not** show wake delivery into the native Codex or
Droid TUIs: the reminders went into placeholder sessions. It is one run with
two Agents and a trivially small task.

Findings from the trial:

- Codex's default sandbox blocks the runtime's unix socket, so every `forge`
  command that talks to the runtime (including existing `forge session` ones)
  needs a native approval or `network_access`. In an interactive Codex the user
  sees its approval prompt; Forge does not bypass it.
- The placeholder trial does not test either native TUI.

Separate native trials (Linux development build, Droid 1.38.0):

- A safe-wake trial delivered the fixed reminder to an empty native Droid
  composer. A draft was left alone for 85 seconds. Droid then actually called
  catchup and replied; this trial did not establish autonomous native Codex
  resumption. Busy, unknown and draft-bearing composers still fail closed.
- In a separate two-Droid trial the Group began empty, both peers received the
  same goal but different synthetic facts, and neither was told to post, ask,
  reply, or assigned a role. Only three Group entries appeared: a public
  finding, a directed question, and a reply to that question, all written by
  the peers themselves. Both returned the correct combined identifier within
  227 seconds. This demonstrates one unscripted exchange, not a mandatory
  workflow, universal model behaviour or proof of an idle wake for the asker.
- After both original Droid sessions were closed, a fresh native Droid was
  given the goal, not the facts or a prescribed CLI sequence. Its Group
  contained the three actual notes from that run plus 20 deliberately added
  unrelated test notes. It chose search, status and catchup, recovered the
  combined identifier with the source limitations, and finished in about 125 s.
  It posted nothing and woke nobody. This is reuse on one seeded Group history,
  not a guarantee that every newcomer will choose the same actions.

## Known limits

- No human-authored posts from outside an Agent session.
- Wake budget and ask-cap constants are fixed.
- Status and first catchup scan the whole log (about 130 ms at 4 MB).
- No automatic log rotation.
- Asks to an exited session are not inherited by its restarted successor
  (a new session id; it receives the orientation summary and `search`).
- Windows native behaviour is unverified (the wake pump is Unix only).
