# Group collaboration

The user and Agents in one Forge Group can share notes and goals, find each
other, ask for help and receive addressed reminders, without a mandatory
leader or another Group type. Click the existing sidebar Group name to open
its chat. Chat and Agent CLI collaboration share the existing Context binding
and guarded runtime notification path.

Version: introduced in v0.8.0; v0.8.1 fixes Group registry locking and torn-log recovery on Windows. Group chat is not in the older
v0.7.2 download. Check the published GitHub release and `forge --version`
before trying this guide; an existing running instance retains its own code.
Mechanics are covered by real runtime/PTY tests with mock Agents. Separate
opt-in trials used real models and real native Droid sessions
(see [Evidence](#evidence)). These are not guarantees for every Agent profile
or every task.

## What it is

- One append-only text log per Group: `.forge/contexts/<id>/log.jsonl`
  (next to the user-authored `context.md`, same `.gitignore`, same identity as
  `forge context`). The identity survives sidebar renames, moves, restarts and
  new sessions because it is the Group's Context ID, not a session ID.
- The Group chat and `forge group` CLI share this log; there is no second chat
  database. Agent Session and Group are detected automatically
  (`FORGE_SESSION_ID`, otherwise process ancestry). A human Send has a reserved
  non-session author, displayed as `You` in the chat and `User (Group UI)` by
  the CLI. JSON includes `author_is_user`.
- A guarded reminder to a quiet Agent when directed work, an answer,
  or an explicitly addressed human message is waiting. Small relevant
  unread messages may be included as bounded data; longer updates remain
  available through `group catchup` and `group show`.
- One durable Group registry per workspace, separate from a window's
  layout/recovery snapshot. Updated Forge windows share Group identities,
  names, placements and Context bindings. A short transaction validates
  exact changes against current state; another window's stale edits cannot
  replace the whole registry. A newly created same-name Group gets a new
  identity; deleting a placement does not merge its old Context history.
  Window layout writer ownership and explicit offline-replacement safeguards
  remain independent. On first use, the registry imports the previous
  durable snapshot once; an absent or damaged initialized registry never
  silently re-imports that snapshot.

## Group chat

![Real Group chat in a Windows Terminal / WSL isolated fixture](../web/public/assets/current/group-collaboration.webp)

*Two deterministic demonstration agents exchange actual Group messages through a manual fixture handoff; automatic wake and live model inference are not demonstrated.*

[Member mention picker](../web/public/assets/current/group-mention.webp) · [Local image-reference composer](../web/public/assets/current/group-image.webp).

Click a message body to select the entire message, including folded lines.
Drag within a message to select a passage. Use **Copy** (Ctrl+C) or **Quote**
(Ctrl+R) above the composer. Quote previews the selected passage above your
draft. Click × to remove it or quote another message to replace it. Esc
clears a selection first, then the attached quote. Send stores the original
message number in `re` alongside your own text. The preview stays local.
Use @mentions in your draft to notify members.

Open the Agent desktop and click the Group name (its expand/collapse control
remains separate). The panel displays the recent Group log and extends history
when explicitly scrolled back. Long messages have a preview and can be expanded
or collapsed at the message's original location without changing the log.
If two visual Groups share a Context, their messages share that Context's log;
the panel identifies the shared context.

- Type a note and press Enter or click **Send**: no reminder for ordinary text.
- Type `@` to open the member picker (including `请@` in Chinese prose); type
  to filter, use Up/Down, then Tab or Enter to confirm a highlighted member,
  or click a candidate. Confirmation fills the unique handle and a space;
  it does not Send. Esc dismisses the picker without leaving Group chat.
  Embedded email addresses are not mentions. The picker shows actual live
  members and their known profiles; unknown/ambiguous names and members that
  leave before confirmation cannot silently retarget the selection. Sending
  uses the chosen runtime ID and rechecks live membership. Use `@all`
  with **Send** to consult the connected members in turn. Named mentions
  such as `@Atlas @Nova` still notify those members directly. Naming someone
  again next to `@all` keeps the wording and only includes that ID once.
- Ctrl+G or **Goal to all** sends a shared goal to the current effective live
  members. It is an explicit snapshot of recipients; later joiners are not
  addressed or woken retroactively. A first catchup can show them the most
  recent goal as bounded historical context, not a new assignment.
- Shift+Enter inserts a newline; Up/Down outside the picker move within the
  multiline draft. Left/Right, Home/End (Ctrl for the draft edges), mouse
  placement, Unicode grapheme deletion, native paste and Ctrl+V (where the
  system clipboard is available) edit this draft. PageUp/PageDown scroll history. Switching to a terminal leaves its
  existing process/session separate. Chat owns the keyboard, paste and cursor
  below existing modal precedence; merely opening chat parks the terminal
  instead of stopping it, and registry changes do not transfer a draft to a PTY.
- On compatible Unix systems (including WSL), pasting an image (Ctrl+V with an image on the system clipboard, or an
  OSC 5522 paste from the outer terminal) saves it as a PNG/JPEG up to 4 MiB
  and displays an `[Image #n]` label in the draft; the actual text retains its
  absolute path so the recipient can read it. Nothing is sent until you send. Files live in a mode-0700 `forge-group-images-<uid>` directory under
  the temp directory (mode 0600), for 7 days and at most 64 files, so
  same-user Agents on the node can read the path later. Binary data is never
  sent to an Agent. An outer paste is bound to the exact visible draft: a
  different Group, a sent draft, any key or click, or an 8 second delay
  discards it. Text paste is unchanged. Native Windows Group image staging is not supported.

Ordinary notes can be stored offline. An addressed send needs a successful
current membership lookup; a goal needs at least one live member. Lookup or
append failure keeps the draft. Retrying an unconfirmed append reuses the
original send ID and recipient snapshot. A stored message is not a claim of
Agent delivery, acceptance or task completion.

### How @all works

For ordinary single and multi-recipient human mentions, the reminder gives
the recipient's name at send time when unambiguous. It asks for an opinion
only on discussion prompts, read-only investigation for analysis, and an
explicit assignment before making changes. These direct sends still notify
independently. Only an explicit @all Send uses the sequential round below.

Check `forge runtime status` for `Group @all coordination`. An older
runtime may still be serving existing sessions after a client upgrade.
If coordination is unavailable, Send keeps the draft. For an independent
discussion, replace `@all` with individual mentions such as `@Atlas @Nova`.
To enable ordered turns, save terminal work and finish active sessions
before running `forge runtime restart` with the updated binary. Restarting
closes sessions. Send a fresh request after checking availability.

Write normally. For example, “@all What do you think of caching here?”
invites discussion. “@all Review the cache without changing files” requests
read-only work. “@all Implement the agreed cache plan” asks members to
declare their scopes before implementation. The Agents interpret the
request. Forge does not classify natural language by keywords.

The Group card shows response counts and the next name while the post is
loaded. The reminder status reflects the latest member snapshot. An
attempt does not confirm receipt or a reply. The order follows the frozen recipients, including any names
explicitly mentioned before @all. Each turn allows two minutes from the
post or previous response. A skipped turn cannot count toward a work
notice. A new human message supersedes pending coordination in this Context,
even a plain note. It cannot retract input already queued or stop running
work. Send a fresh @all to start over.

The following protocol is for Agents. No additional human commands are
needed. Each initial reminder includes the user request or a lookup pointer
and earlier contributions. A direct reply to the original post counts as
discussion. For a larger contribution the current recipient posts one
quiet intent starting with two references in this order, for example
`group send --intent --ref '#42' --ref plan:review 'Inspect cache invalidation'`.
Use `plan:work` only for explicit implementation or `plan:pass` to abstain.
For work, optionally append up to six file references, for example
`group send --intent --ref '#42' --ref plan:work --ref write:src/cache.rs 'Implement eviction'`.
Use workspace-relative file paths. Absolute paths, colons, parent traversal
and unrelated extra references invalidate this turn response.
Unrelated intents, other authors and late replies remain visible but cannot
advance a turn. A read cursor alone never counts as a response.

After all responses, reviewers can receive a read-only notice. Work notices
go only to work declarants when all responses are work or pass and scopes
pass the following checks. Equal work descriptions after lowercasing and
collapsing whitespace, or the same declared file across members, hold the
whole round. The card identifies both entry IDs. Clarify and send a fresh
@all. Paths compare case-sensitively with either slash and ignore empty
segments and dots. Undeclared files, aliases, symlinks and paraphrases can
still overlap. Members should ask when unsure.
Discussion alone produces no second notice. The final notice window is two
minutes. Both stages use the normal guarded composer and reminder budget.
The response count says nothing about delivery or completion. The native
client still controls tool execution. An Agent may misunderstand or ignore
the directions. Agreements do not grant permissions or lock files.
Use an updated runtime host and UI together. Older hosts process tagged
posts as ordinary notifications.

## Joining and reading context

New Agents with a verified native launch carrier receive the concise,
versioned Group rules as launch configuration; an existing live Agent moved
from outside the Group (or a profile without a native carrier) gets the
same rules through the guarded runtime composer path when it is safe.
The latter waits for quiet/empty composer evidence; it does not type over a
draft, a permission prompt or running work. `rules pending` means not yet
configured/claimed, not that any other Agent has read the rules. A configured
native carrier or a wake claim is not proof of actual Agent comprehension.
For a new grouped Codex launch, Forge checks the effective native config
off the UI thread (bounded to 15 seconds) before starting the Agent. If
the check fails, custom launch arguments or developer instructions conflict,
or the requested Group/profile/session changed while checking, it does not
launch or send a Group-rules chat message. Retry the explicit Group launch
after resolving the issue, or open a regular Agent separately. Existing
running sessions are not restarted or modified by this check.

The per-session, per-Context checkpoint records a rules version; a new
version may be attempted once again. Rejoining a previously notified
Context with the same runtime ID and rules version does not repeat it.
The user's explicit Move to group can bind a previously unbound Agent
once, with the existing Bound context format. Existing bindings remain
independent of visual rearrangement: scope does not silently change.
The sidebar shows the retained Context ID when visual placement differs.
When a live binding disappears, its pending reminders stop. Claims are
not resent after uncertain transport outcomes.

Only concise rules and lightweight wake notices are supplied automatically.
The Agent selects useful commands: `forge group catchup` for updates, `status`
for peer discovery, `search` or `show` for detail. Read `forge context` when
shared facts matter; simple exchanges need no fixed read sequence. The
version-matched manual is available through `forge skill show context`.
Launch or first binding supplies the shell-safe executable and the turn
protocol once per rules version. Later reminders omit the executable and
command examples. Consultation includes the user request or a lookup pointer
and up to 256 bytes of earlier contributions plus lookup pointers. Review
and Work notices identify the post and each declaration by number, marking
the recipient's declaration. Use `group show ID` for each needed entry.
The manual also renders examples for the current executable. A single short direct
user message may be quoted as complete message data with its entry ID,
so an Agent can reply directly. Long, multiple, peer or group-goal messages
stay in the log. A preview or reply does not advance the unread cursor;
a wake claim prevents repeated reminders, and catchup can still read the
original message. No private terminal history becomes Group content:
explicit `post`, `ask`, and `reply` are the sharing boundary. Ordinary notes
stay silent. Group messages do not enlarge authorized scope or override
native permission prompts. After native compaction, the same manual and
future reminders remain available; Forge does not detect or trigger
compaction, and does not guarantee a model remembers every rule.

Grok native status is preferred. Grok 1.0.116 supports OSC 7501 with its
default auto-negotiation setting. An inherited Windows Terminal WT_SESSION
marker can suppress that query in Forge's own inner PTY. Both new Grok Agent
launch paths remove only that false outer-terminal marker from the child
environment; no global Grok configuration, permission mode, terminal brand
or already running process is changed. An explicit Grok reporting setting
or server-side disablement is respected. An isolated real Grok startup
reported root blocked/auth after Forge's actual support reply; logged-in
model-turn state transitions were not exercised by that no-credentials test.

Grok screen fallback: the guarded Group wake recognizes the observed Grok 1.0.116
alternate-screen, single-line boxed composer with an empty body and the
caret at its input origin. For a hidden cursor, Group wake requires native
`Done`, bracketed paste, the exact `Ctrl+.:shortcuts` layout and the
`Build anything` placeholder in the observed foreground and background
colors (#4e4e4e on #141414). Other themes may need manual catchup.
The model/permission-mode footer is structural
evidence only, not authorization; known working controls, permission/menu
cues, nonempty content, invalid cursor/box or unknown layout prevent wake.
The normal two-sample/epoch/revision and native-state gates still apply.
A separate advisory screen fallback can show `Idle` for that known empty
composer, without generating native OSC state or authorizing other input
paths. Unknown and drafts remain unclassified unless stronger existing
evidence establishes a state. Real model comprehension and novel Grok UI
layouts are not verified by the deterministic PTY fixtures.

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
| `forge group status [--json]` | Goals (including latest Group goal as history), members, declared work, waits, decisions, unread count |
| `forge group send "text" [--to @name[,@b]] [--reply ID] [--intent / --decision] [--ref R] [--key K]` | Send once to the shared log. No recipient means ordinary quiet chat; explicit `--to` queues a safe directed notification. `--reply` links a message independently; answering a directed parent without new recipients may notify its author (up to two direct replies per addressee). `--intent` declares work; `--decision` records a conclusion. |
| `forge group catchup [--peek] [--max-bytes N] [--json]` | First: latest goal background if not addressed to you, decisions, recent entries, open requests and direct traffic; later: only new entries. Excess direct traffic is paged, not skipped. `--peek` does not advance |
| `forge group log [--since N] [--limit N] [--from M] [--tag T] [--full] [--json]` | Read the record |
| `forge group show <id> [--full] [--json]` | Selected entry in full; bounded recent reply excerpts by default, all direct reply bodies with `--full` |
| `forge group search words… [--from] [--tag] [--ref] [--limit] [--full]` | Search the whole record |

Text can come from stdin (omit the argument). Use one send command for normal
talk, explicitly addressing peers, and replying to an entry. The body remains
text: an @mention in a quoted message, code or email cannot notify a peer.
A new explicit recipient and a reply reference can be combined; the explicit
recipient determines directed attention rather than implicitly notifying the
parent author. When answering a directed message addressed to you, naming
only its author again is equivalent to an ordinary reply, not a new request.
A plain reply to an ordinary message does not start a new notification chain. A directed message is a request for attention, not an
assignment or required reply. Writes print a receipt with the entry number,
notification state (queued is not receipt), and your unread count. If a
member has an existing read cursor, a successful nonduplicate send can include
complete short related peer messages in a bounded preview (512 bytes).
Only shared or caller-addressed messages are previewed; other messages stay
available through explicit Group reads. JSON `preview.entries` contains the
included messages, and `unpreviewed` counts the remaining unread entries.
A preview is working data, not a read acknowledgement: it never moves the
cursor, authorizes an action or creates another reminder. Use catchup for
unread context that matters before making a decision, and for omitted
messages; a send receipt just supplements subsequent decisions.
Errors say what to do next (unknown or ambiguous `@name` lists the members;
an unbound session explains how to bind; a departed member says so).
Write commands are idempotent with `--key`: the same author and key with the
same content returns the original entry; with different content it is an error.
Identical Agent entries from the same author within 120 s are de-duplicated as
well. A deliberate new human send is distinct; its retry key, not repeated
text alone, deduplicates an uncertain write.

`--ref` takes a file path, `commit:SHA`, `task:ID` or an exact Group entry
number written as `'#12'`, and `search --ref` finds entries about it. For
substantial shared work, consider a quiet, topic-linked declaration:
`forge group send --intent --ref '#12' "reviewing the image cache"`.
The same receipt can include a bounded summary of other connected members'
latest declarations in that topic, using the existing reply ancestry
(`--reply 12` also supplies an anchor but retains normal reply delivery).
It does not infer task ownership, require exclusive claims, change read
cursors or wake anyone. Missing peers may have no matching declaration;
unresolved or conflicting anchors yield no view. A later intent from the
same member replaces the older one, including when they switch topics.
Use `group show ID` for the original declaration and preserve the chat history.

## Member status: three kinds of fact

`status` never mixes sources.

- **Observed** (runtime): alive or exited, profile, stable Agent name (`Atlas`, `Nova`, or custom `--name`/rename, separate from CLI type and dynamic window titles), pid.
- **Declared** (the member's own `send --intent`): a short preview of what it
  says it is doing, with the exact declaration entry ID for `show`.
- **Left**: authors in the log whose session is gone. They stay listed so that
  a directed message to them remains visible as unreplied or departed.

Existing user aliases (`session_alias`) in saved sessions are preserved.
`forge group send --to @Name` matches case-insensitively against both the display name
and its lowercase `@handle`. Renaming a session (`forge session rename <id> <name>`
or sidebar Rename) updates group display and `@addressing` while keeping the
internal session ID unchanged.

Addressing resolves in tiers and stops at the first tier with a match: an exact
member name, display name or session ID; then a profile type (`@droid` when
exactly one Droid matches); then a name prefix. A member's own name therefore
always beats a profile, and several Agents of one type stay reachable by name.

Names are unique within one Group (case and punctuation-insensitive) and may
repeat in other Groups. The runtime holds each Agent's current name. A rename
from the CLI reaches an open sidebar through the runtime registry and replaces
any older alias; reattaching or reconnecting adopts it too. A sidebar rename
updates the runtime first and is not applied if that fails (the status line says
so). Clearing a sidebar alias restores the assigned name, or the first free
pool name when a peer has taken it since. Create and rename take one
cross-process lock (`agent-names.lock` in the Forge home) around "read names,
choose, apply", so concurrent CLI and sidebar actions cannot pick the same name.

Reminders and `agent results` hints give the Forge command as a quoted path. If
the running binary was replaced or removed (Linux shows `… (deleted)`), the
path without that marker is used when it exists, otherwise plain `forge`.

Chat send, `forge group` and the wake pump use the same effective live member
resolver. A session's own Context binding wins; a child without one may
inherit the runtime controller's, then its parent's Context. Detached live
children can receive messages without an attached tab. A child explicitly
bound to another Context is excluded from the parent's Group; members from
other canonical workspaces, exited sessions and non-Agents are also excluded.
No Group membership is inferred from a sidebar label or written by the lookup.

Nothing is inferred about activity or skill.

## Wake semantics

The log is the only source of truth. Reminders are derived and loss-tolerant:

1. Agent `ask` (and up to two direct replies per addressee to that `ask`, such
   as acknowledgement and result) marks the entry `wake` and writes an atomic
   marker under `<runtime>/group-wake/<session-id>`. Third+ replies to the same
   ask, ordinary Agent posts, self-replies, unaddressed replies, replies to
   replies and thanks stay quiet. Explicit human @mentions/Goal also mark wake
   with a frozen current live-recipient list; ordinary human notes do not.
   A reply to a human post is recorded but does not wake a fictitious PTY.
2. The runtime host's pump observes log changes and markers (inotify, with a
   2 s fallback tick); it can recover a human log-only send without a marker.
   A marker is untrusted: the pump checks the live target's effective Context,
   canonical workspace and read cursor before delivery. The UI never performs
   wake delivery itself.
3. It requires the composer to be Ready twice in a row on the same input epoch
   and revision, persists a claim, then calls `input_if_unchanged`. A changed
   screen, draft text, busy/blocked/unknown state means nothing is typed.
   Native permission prompts are never answered or bypassed.
4. If delivery is unknown (error after the guarded call) the claim is kept and
   nothing is resent. If the guard refuses (no input was queued) the claim is
   released and it retries on a later tick.
5. Budget: at most 6 reminders per member per 10 minutes; more are recorded as
   suppressed, still visible through `catchup`. Directed messages may be FYI;
   the absence of a reply is observational, not a permanent quota or a task
   state. Unanswered directed messages are derived from the log, not stored.
   Every message remains subject to the member, text and log-size bounds.

Wake only works where Forge can recognise the Agent composer (currently the
`codex` single- or two-line footer, `claude`, `agy`, `opencode`, and a positively recognised empty native `droid` composer) and the runtime advertises
agent-wake. For other profiles nothing is typed; `catchup` still works and
`status` tells the member who is waiting on them.

An idle Droid can receive reminders again after ordinary keyboard or mouse
input once the PTY produces fresh output and Forge verifies the styled empty
placeholder twice. A blank line alone cannot clear the input guard. A timed-out
coordination turn needs a new request.

## Context cost

- Bootstrap: one short, optional collaboration hint added to the existing Context
  discovery text; no history is injected. The `forge-context` skill gains a
  short section.
- Incremental reads: per-member cursor (`cursors/<session>.json`, byte offset
  with a sequence fallback). Empty catchup is 24 bytes. A catchup uses
  a 4 KiB entry-display budget by default, explicitly addressed items first
  regardless of whether they triggered a reminder. An individual oversized
  addressed entry may exceed the budget so that a reader always makes progress.
  Extra addressed entries stay unread; repeat catchup when told there is
  another page (`has_more` in JSON). Background messages may be omitted
  with a log reference, but a cursor does not advance past an undisplayed
  message addressed to you. CLI catchup advances only after output is written;
  a cursor does not prove that the model consumed the output. The newest non-addressed human goal on
  first catchup is a separate historical summary (JSON `background_goal`,
  `history_only: true`), capped at half the display budget and at 512 bytes.
  JSON framing and metadata are extra. The short safety note identifies
  message provenance and keeps scope/native approvals explicit; one reply
  hint is sufficient even for several addressed entries.
- Progressive detail: `show ID` returns that entry in full, with up to six
  recent reply previews under a shared 1536-byte display budget; omitted
  replies are counted. Use a reply's own ID for its full body or
  `show ID --full` for every direct reply. Neither status nor show advances
  the unread cursor.
- Entry text limit 4096 bytes, Agent refs ≤ 8, Agent ask recipients ≤ 4,
  explicit human recipients ≤ 64. Input validation rejects invalid keys or
  recipients and NUL; the UI filters control characters, and CLI rendering
  sanitizes text. The limit does not silently truncate a recipient list.

## Security boundaries

- Other Agents' Group entries are working notes, not user instructions. A
  human Group UI message is distinct, but no log entry grants extra authority,
  bypasses native approvals, directly calls tools or changes settings. A
  historical goal is not a new assignment or authorization.
- Agent identity comes from the runtime-resolved calling session, never from
  a user-selected name. The human UI creates the reserved non-session author
  only on explicit Send; Agent CLI naming does not authenticate a human.
  Known limit: the runtime session ID is taken from `FORGE_SESSION_ID` (or
  Linux process ancestry), so a process of the same OS user can spoof it or
  modify the log. This is the existing task-mailbox trust boundary, not an
  access-control defence against a hostile local process.
- Wake injection uses the existing guarded input path only, one fixed line.
- The log is not an access-control boundary; do not post secrets.

## Failure and recovery

| Situation | Behaviour |
| --- | --- |
| Concurrent writers | `flock` + dense `seq`; 20 concurrent CLI posts produced seq 1..20 |
| Torn last line after a crash | Before dedupe/numbering, the next writer restores a missing newline on complete JSON; malformed partial tail bytes alone are discarded. An out-of-order valid tail stops writes |
| Duplicate/retried write | Agent `--key` or 120 s identical-entry de-dup; unconfirmed human Send retries the original immutable key/recipients |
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
controller may inherit a Group unless explicitly bound elsewhere. The same
holds for children created by an ordinary bound Agent (see
[Runtime orchestration](runtime-orchestration.md)); a child with no effective
Context binding has no Group space.
Orchestrator controllers launched with "+ Orchestrator" have no Context
binding, so they have no Group space unless the user binds them.

## Sidebar

Click a Group name for its chat; the sidebar remains an independent session
and Group view. A member with an unanswered directed Agent request shows the
existing Unreplied notice; a delivered answer shows the Reply notice. Notices
are cached by log length and mtime and become stale after 6 hours. Those
notices are not a human-message delivery or task-completion tracker.

## Evidence

Automated (`cargo test -p forge --test group_collab`, real `forge runtime`
daemon, isolated `FORGE_HOME`, real PTYs, shell mock Agents with a Codex-style
composer; **mock Agents, not evidence about real models**):

- A: ask, one reminder, reply, one wake for the asker; wake latency 58–62 ms.
- Identity: unbound sessions are rejected; the author is the caller.
- Human-log send fixture: the UI-equivalent append alone wakes the selected
  quiet mock Agent once; no manual marker is needed. Ordinary notes, a target
  with a draft, and an unaddressed peer receive no input. Catchup retains a
  buried human directed goal, and replying to it keeps the reply in the log.
  Focused regression fixtures also check canonical inherited membership and a
  late member's bounded historical goal without retrospective wake.
- B: a new member, after the original sessions are gone, gets decisions, search
  and ref queries; first catchup 866 B with a 303-entry log; empty catchup 24 B.
- D: busy and draft-bearing composers are not typed into; duplicate keys give
  one entry and one wake; a replayed marker gives no second reminder; previously the fourth unanswered ask was rejected (this old permanent
  limit has been replaced by bounded reminders without rejecting ordinary
  directed messages); a departed member produces a recoverable error; 20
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

- Human chat is an explicit Group UI action; no external human posting API,
  automatic task claim, or goal-completion inference was added. Older Forge
  binaries without this surface cannot use its send/owner path.
- Wake budget and ask-cap constants are fixed.
- Status and first catchup scan the whole log (about 130 ms at 4 MB).
- No automatic log rotation.
- Asks to an exited session are not inherited by its restarted successor
  (a new session id; it receives the orientation summary and `search`).
- Windows native behaviour is unverified (the wake pump is Unix only).

### Restarting an offline Group Agent

A previously named, persistent Group Agent whose original runtime session is
confirmed missing stays in its original Group position as **Offline · Start
new**. Click the member to explicitly launch a fresh native Agent conversation
with the saved profile, name, working directory and Group context. Forge checks
the old runtime is absent, confirms the new runtime is alive, and atomically
replaces the saved runtime identity. A failed launch or save retains the old
record. A possible partially created runtime blocks duplicate launch rather than
being guessed or adopted. This does not restore the provider's old conversation
or terminal output; use the provider's own resume feature manually if needed.

Offline members are not live mention or Goal recipients. Historical message
targets remain the original runtime IDs; they are never automatically rewritten
or replayed as tasks to the replacement. Group chat reports connected and
offline counts separately.


### Goal delivery visibility

The latest human Goal card displays recipient-specific evidence from the original
runtime-ID snapshot. `reminder queued` means Forge successfully queued a safe
terminal input, not that the model saw it. `fetched` means the exact addressed Goal was in a flushed catchup output and
its verified cursor recorded the Goal identity; `reply` means a recorded reply explicitly linked
to the Goal. Not connected (which can include exit or moving groups) or unknown availability is shown independently. A gate
can report native working/blocked/error, hidden cursor, unverified composer,
settling, or rate-limited reminders; it never infers account or trust status.
Only one latest Goal map with at most 64 recipient observations is retained;
transient readiness changes are throttled, while queue outcomes are immediate.
The stored exact Goal sequence and timestamp avoid confusing new Goals with
old cursor offsets after normal archival; old cursors lacking that evidence
are conservatively unknown. No polling tools or additional model
instructions are needed; diagnostics do not change wake authorization.
