# 24. Coordinator-hosted remote (fleet git topology)

- **Status:** Accepted (operator decision, 2026-12-24)
- **Date:** 2026-12-24
- **Deciders:** Brad

## Context

ADR 0023 made PRs local, git-native records merged on one machine — fine
while every run happens on the coordinator. In a multi-machine setup the
problem is where a peer's commits live: they exist only in the peer's local
clone, while the PR targets (the work order's feature branch, and `main`)
live on the coordinator. The operator clarified the topology:

> The master/coordinator's machine serves as the remote git repo, and
> commits to local git repos on the worker machines are pushed back to the
> remote.

## Decision

1. **One authoritative repo per project, on the coordinator.** The
   coordinator's project repository (the `repo_path` recorded at run start)
   *is* the fleet's remote. Nothing else is a source of truth.
2. **Peers keep local clones and sync with it.** At run start a peer fetches
   from the coordinator's remote and spins its worktree from the fetched
   feature branch (`origin/crosstrees/feature-<id>`) — not from a stale local
   HEAD. Sync is **mandatory, not best-effort**: a worker with `origin`
   configured that cannot reach the remote fails the assignment rather than
   work from a stale base. Commits happen locally on the peer, as always.
3. **Work flows back by push — synced first.** When a peer run finishes, the
   worker first pulls remote updates into its own working branch (fetch, then
   merge the coordinator's feature branch into it) and only then pushes the
   synced `crosstrees/run-<id>` to the coordinator's remote, so code never
   travels upward stale. A sync conflict aborts cleanly on the worker; the
   branch still pushes (work is never lost) and the coordinator's existing
   PR-conflict path handles it (PR stays open, audited). The coordinator then
   records the working → feature PR against *its* repo — same store, same
   state machine, same dedup as ADR 0023. Peers never merge anything; every
   merge (working→feature, feature→main) happens on the coordinator,
   operator-executed, via the same non-invasive plumbing.
   - **Pre-merge sync on the coordinator.** Before executing any PR merge,
     the coordinator merges the PR's *target* into its *source*, so a merge
     travelling up towards `main` always carries `main`'s latest updates with
     it. A conflicting sync leaves the PR open (audited), like any merge
     conflict.
4. **Peers push only their own working branches.** A peer never pushes to
   feature branches or `main`, never to any branch checked out on the
   coordinator, and never force-pushes. The feature→main PR still opens at
   closeout and merges only on the coordinator.
5. **Transport is plain git.** v1 posture: `ssh://` to the coordinator (no
   new dependencies; ssh is ubiquitous on the operator's LAN). The
   coordinator's *working tree* is never a push target for a checked-out
   branch — peers only push `crosstrees/run-*` refs, so the operator's
   checkout is untouched, consistent with ADR 0023's isolation guarantee.

## Consequences

- "Local" in ADR 0023 means "local to the coordinator" for fleet work; the
  PR model itself is unchanged. PR records, audits, and the Changes view already
  live on the coordinator, where peer run events already stream to.
- Peer setup changes from "a checkout of the project repo" to "a clone of
  the coordinator's remote"; the peer repo path setting gains a fetch-before-
  branch step, and run finish gains a push-back step. The wire protocol grows
  a branch/push signal carried on run completion so the coordinator can open
  the PR against the received ref.
- Single-machine behavior is unchanged — the local repo was already the
  authoritative one.
- Alternative considered: a crosstrees-managed **bare** repo on the
  coordinator as the remote, with the operator's checkout demoted to a clone.
  Cleaner separation (the operator's repo is never a push target at all), but
  it changes the single-machine UX and adds repo lifecycle to manage. Kept as
  a future refinement; the operator's checkout stays authoritative for now.
## Implementation

Landed 2026-12-24 in three stages:

1. **Sync primitives** (`crosstrees-agents-native::landing`): `ref_exists`,
   `has_origin`, `fetch_origin`, `merge_origin_into_worktree` (real merge in
   the checked-out worktree; conflict aborts cleanly), and
   `push_working_branch` (refuses anything outside `crosstrees/run-*`, never
   forces).
2. **Worker wiring** (`crosstrees-node`): assignments now carry an optional
   branch; `execute_assignment` fetches `origin` and spins the worktree from
   `origin/<branch>` when the peer repo has an `origin` remote (assignment
   fails if the remote is unreachable), and after committing, re-fetches,
   merges the feature branch into the working branch, then pushes the
   `crosstrees/run-<id>` back up. Peers without `origin` keep the old
   no-op posture (single-machine compatibility).
3. **Coordinator wiring** (`crosstrees-shell`):
   - The fleet dispatch pass pins each assignment's branch to the order's
     feature branch (`crosstrees/feature-<id>`), ensuring the branch exists
     in the coordinator's repo first. A failed ensure rolls the order back to
     the pool like any refused dispatch. Without a `repo_path` setting, the
     assignment carries no branch (legacy posture).
   - A peer's `RunFinished` with a final answer on an implement run opens the
     working→feature landing PR on the coordinator (same dedup and audit as
     local runs). The PR is store-only; merges remain operator-executed.
   - `merge_pull_request` merges the PR *target* into the PR *source* before
     executing the landing merge (idempotent when already synced). A
     conflicting sync leaves the PR open and audits `pr_merge_conflict` with
     `"phase": "pre-merge-sync"`.

No wire-protocol change was needed: the `Assignment.branch` field already
existed, and the pushed refs arrive through plain git.
