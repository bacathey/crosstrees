# 23. Local pull requests, two-level branch hierarchy

- **Status:** Accepted (operator decision, 2026-12-24)
- **Date:** 2026-12-24
- **Deciders:** Brad

## Context

ADR 0006 established feature branches and "PR-only landing", with v1 keeping
landing local: branch + review gate + operator merge. The remaining question
was the shape of the "PR" and its branch hierarchy. The operator specified a
purely git-native model — no forge API, no GitHub integration:

> Feature branches for each worker's item; each piece of work spins a working
> branch from the feature branch and PRs back into it; when the feature is
> complete and passes testing in isolation it is PR'd back into main/master.

## Decision

Pull requests are **local, git-native records** (a `pull_requests` table),
not forge objects. Landing uses a **two-level branch hierarchy**:

1. **Feature branch per work order** — `crosstrees/feature-<work_order_id>`,
   ensured (created from the operator's current `HEAD`) when the order's
   first implement run starts. Rework runs reuse it.
2. **Working branch per run** — `crosstrees/run-<run_id>` (ADR 0006), now
   spun from the work order's *feature branch* instead of `HEAD`.
3. **Working → feature PR** — opened automatically when an implement run
   finishes with a final answer. Merging it lands the run's work on the
   feature branch.
4. **Feature → main PR** — opened when the work order closes (done), which
   the closeout gates (evidence + decided review gate + required test
   evidence, ADR 0017) already ensure means "complete and passes testing in
   isolation". Merging it lands the feature on the repo's main branch.

Merges are performed **non-invasively** with git plumbing
(`git merge-tree --write-tree` + `git commit-tree` + `update-ref`, git ≥
2.38): the operator's checkout is never touched, and a conflict aborts the
merge with the PR left open for the operator to resolve. Every merge,
conflict, and close is audited.

## Consequences

- No forge dependency (GitHub or otherwise); the DEPENDENCIES.md posture is
  unchanged. External forge integration, if ever wanted, becomes a delivery
  channel on top of these records, not a replacement.
- The Changes view grows a pull-request surface (open PRs, merge/close);
  merges are operator actions — the coordinator proposes, the operator
  lands, consistent with the interaction model (ADR 0007).
- Requires git ≥ 2.38 on the host for `merge-tree --write-tree`; older git
  surfaces a clear error instead of merging.
- Failed runs leave their working branch unmerged for inspection; the
  rework order's run branches from the feature branch, so prior merged work
  is always the base.