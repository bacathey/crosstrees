# 25. Branch policy enforcement and PR/sync/merge tracking

- **Status:** Accepted (operator decision, 2026-12-24)
- **Date:** 2026-12-24
- **Deciders:** Brad

## Context

ADRs 0006/0023/0024 established PR-only landing and the two-level branch
hierarchy (working → feature → trunk), but the invariants lived mostly in
convention: nothing *refused* an out-of-policy merge, and PR/sync/merge
activity was only visible as scattered audit entries. The operator's ruling:

> Source control branching strategy and merge policies should be enforced at
> all times by the system. No merges towards master without PRs. PRs, syncs,
> merges should be tracked by the system at a high level and be available, if
> requested, by the operator.

## Decision

1. **The system enforces the branch hierarchy at every merge point.** The
   coordinator recognises exactly two PR shapes — `crosstrees/run-* →
   crosstrees/feature-*` (landing) and `crosstrees/feature-* → main|master`
   (closeout). `merge_pull_request` refuses any other shape before touching
   git, audits `pr_merge_rejected`, and leaves the PR open. Since every
   system merge flows through that one function, **no merge towards the
   trunk can happen without a PR** — enforced, not conventional.
2. **Agents cannot merge at all.** The agent git allowlist (ADR 0006) has
   never included `merge`, `push`, or `checkout`-style ref movement; the
   worktree is system-managed. This remains the posture.
3. **PRs, syncs, and merges are tracked at a high level.** The audit trail
   carries `pr_opened`, `pr_synced` (a pre-merge sync that actually moved
   the source branch — ADR 0024's ride-in), `pr_merged`,
   `pr_merge_conflict` (with `phase`), `pr_closed`, and now
   `pr_merge_rejected`. The PR rows themselves carry status, branches, and
   merge commits.
4. **Enforcement includes detection.** A raw `git merge` in a terminal cannot
   be stopped, so the system must surface it: `branch_policy_report` walks
   the trunk's first-parent merge history and flags every merge commit that
   is not traceable to a recorded PR (matching merge commit, or the system's
   `Merge PR #` / `…before PR #` subjects). Exposed as a Tauri command for
   the operator on request.
5. **UI is deferred.** Surfacing the policy report and the PR/sync/merge
   trail in the Changes view is a polish task on the build-out plan; the
   backend contract (command + audit trail) ships first.

## Consequences

- The trunk invariant holds by construction inside the app; violations from
  outside (terminal git, other tools) are detectable, auditable events rather
  than silent drift.
- `pr_synced` gives the operator visibility into ADR 0024's pre-merge syncs
  without reading raw audit JSON.
- No new dependencies; plain git inspection.
