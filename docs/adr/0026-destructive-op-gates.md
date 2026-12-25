# 26. Destructive-op review gates

- **Status:** Accepted (operator decision, 2026-12-24)
- **Date:** 2026-12-24
- **Deciders:** Brad

## Context

The roadmap's checkpoint item had two halves: the pre-PR review gate (shipped,
step 14) and destructive-op review gates (undefined). "Destructive" needed an
operator ruling on which operations deserve an explicit gate. The guiding
principle the operator approved: **gate only what is irreversible or
outward-facing**; work inside the run's worktree that git tracks needs no
gate — the branch is the safety net.

## Decision

Three buckets, ratified by the operator 2026-12-24:

### Gate (explicit operator involvement)

1. **Work-order closeout** — already shipped: evidence + a decided
   `review_gate` checkpoint (approve closes, reject re-enters rework).
2. **Dangerous agent commands** — *blocked with notification*, not silently
   allowed. `run_command` passes every argv through the destructive-op guard
   (`crosstrees-agents-native::safety`); a match means the command never
   executes, the tool error carries `BLOCK_MARKER`, and the coordinator's run
   drainer raises a `dangerous_command` blocker — which records a
   first-class operator notification (once per run). Default blocked shapes:
   privilege escalation (`sudo`, `su`, `doas`), filesystem/device destruction
   (`mkfs*`, `fdisk`, `parted`, `dd`, `rm -rf` against `/`/`~`/`$HOME`/`..`/
   `*`, recursive `chmod`/`chown` against those), power control (`shutdown`,
   `reboot`, `poweroff`, `halt`, `init 0/6`), git backdoors around the
   worktree (`push`, `clean`, `reset --hard`, `worktree`), and shell-to-net
   pipes (`curl … | sh`). `sh -c` scripts are scanned segment by segment.
3. **Fleet firewall-rule changes** — audited (`fleet_rules_updated` with
   before/after); unpairing nodes was already audited (`node_unpaired`). UI
   confirmation dialogs for these are polish.

### Auto, with audit

- Run cancellation, lease reclaim, re-dispatch (audited `fleet_dispatched`,
  `fleet_redispatched`, run-status stamps).
- Review-gate *rejections* — safe by construction: they re-enter the rework
  loop, and every decision is audited with its note.
- Plan amendments — create revisions; old revisions are kept.

### No gate

- Anything inside the worktree that git tracks: reads, edits, commits, test
  runs, ordinary cleanup. The worktree is disposable and the branch keeps
  history, so nothing is lost.

## Consequences

- A confused or malicious model cannot escalate privileges, destroy
  out-of-worktree state, push anywhere, or execute network-downloaded code —
  and when it *tries*, the operator hears about it through the notification
  surface rather than only in a transcript.
- The guard is a default list, not a law: shapes live in one module
  (`safety.rs`) and can be extended (later: per-project settings) without
  touching the tool or drainer.
- The `dangerous_command` blocker joins `policy_firewall`, `review_gate`, and
  `clarification` as an operator-actionable checkpoint kind; resolving it is
  the operator's call (the agent may simply rework its approach).
- No new dependencies.
