---
name: forge-orchestrator
description: Coordinate local Forge Agent sessions when the user requests orchestration, delegation, or progress. In a Forge orchestrator terminal, use this skill for coordination tasks.
---

Read the current manual with `forge skill show orchestrator` before coordinating.
Use `forge agent self` and `forge session list` to identify the relevant sessions.
`FORGE_ROLE=orchestrator` is an advisory role marker, not permission to act.
Wait for the user's task; respect their scope and the native Agent's permissions.
Do not start work just because this skill is available.
