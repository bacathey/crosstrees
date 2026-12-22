# 6. Feature-branch-only execution, PR-gated merges, adversarial cross-model review

- **Status:** Accepted
- **Date:** 2026-12-21
- **Deciders:** Brad

## Context

Agent-written code must never land unreviewed, and agents must never touch protected branches or the operator's working tree. Additionally, same-model self-review is weak: a model tends to agree with its own reasoning and shares its blind spots. Review by a *dissimilar* model catches different classes of mistakes.

## Decision

1. **Feature branches only.** Every run works in a dedicated git worktree on its own feature branch. The scheduler/policy engine enforces that protected branches accept merges only via pull request — no direct commits, ever, by any node type (local, peer, cloud).
2. **PR-gated landing.** A run that completes work opens a pull request; the work order transitions to `review`. Merging is a separate, gated event.
3. **Adversarial cross-model review by default.** The review gate is assigned to a reviewer model dissimilar (different provider or model family) from the implementer's model. The review runs as its own budgeted run producing findings bound to the PR. Project policy may additionally require human review for sensitive paths, and may relax to same-model review only for low-risk changes.

## Consequences

- Higher PR volume — mitigated by squash merges, bot labeling (`crosstrees/run/<id>`), and the re-decomposition policy keeping work orders small.
- Review runs consume tokens; budgets must account for reviewer runs, not just implementer runs.
- Requires the multi-provider harness (already in the design) and model-diversity metadata on providers.
- Honest limit: dissimilar models are a *heuristic* for independence, not a proof; human review remains the strong gate for sensitive changes.

## Alternatives considered

- **Direct commits in worktrees** — fast, but no review gate; incompatible with the trust model.
- **Same-model self-review** — cheap, low signal; the reviewer shares the author's failure modes.
- **Human-only review** — highest signal, but recreates the bottleneck the product exists to remove; kept as a policy option, not the default.