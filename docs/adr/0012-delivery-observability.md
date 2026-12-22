# 12. Delivery observability: honest estimates vs. actuals, risk, and worker performance

- **Status:** Accepted (estimation methodology ratified — operator decision, grilling Round 1 Q6, 2026-12-21)
- **Date:** 2026-12-21
- **Deciders:** Brad

## Context

A board shows what *is*, not how the project is *doing*. The orchestrator must keep an honest reckoning of outstanding work (effort level) juxtaposed against what the project has actually produced — and make that reckoning, along with project risk and worker-agent performance, available to the operator at any time. Estimates that are never checked against reality are decoration; risk that is hidden until failure is malpractice.

## Decision

1. **Honest effort estimates.** The orchestrator maintains an estimate of outstanding work (remaining effort) and continuously juxtaposes it against actual results — completed work, actual run effort/cost, rework generated. Estimates are always labeled as estimates and carry confidence; they are revised as evidence arrives, never quietly rewritten.
2. **Burn-down and progress views.** Remaining estimated work is charted against time/phases (burn-down/up, velocity from demonstrated throughput) per project and per phase.
3. **Risk tracking.** The orchestrator computes and maintains project risk levels from observable signals — blocker age, budget consumption vs. plan, slip against milestones, review-failure and rework rates — and surfaces them with their evidence, not as a bare number.
4. **Worker performance.** Per-agent performance (success rate, rework rate, throughput, cost) is tracked overall and per capability area, feeding the same outcome history that drives capability profiles (ADR 0008).
5. **Always available.** This information is a standing UI function — reachable from the bird's-eye view and per-project views at any time, never a separately generated report.

## Ratification (grilling Q6)

The estimation unit is settled: **time-boxed effort estimates in working-hours**. The orchestrator agent estimates each work order in hours; actuals come from run telemetry (wall-clock effort, token cost, rework generated). Every estimate carries a confidence label that tightens as the work class accumulates history, and burn-down is remaining-estimated-hours vs. phase timeline. Story points are demoted to an optional cross-check, never the anchor — an estimate that never connects to actuals is decoration.

## Consequences

- All metrics are **derived from the append-only dispatch log and run events** (ARCHITECTURE §6), never hand-entered; a metric you cannot trace to logged evidence does not exist.
- Estimation methodology must be settled (grilling frontier): effort units, who estimates (orchestrator agent vs. demonstrated-throughput extrapolation), and how estimates get calibrated.
- Risk levels require a defensible computation; the UI shows *why* a risk level is what it is.
- Worker performance data feeds routing (ADR 0008 strength inference); honesty rules apply — small samples are labeled low-confidence.

## Alternatives considered

- **Story points only** — relative sizing without an honesty anchor against actuals; kept as a possible cross-check, not the primary unit (methodology question open).
- **Periodic status reports** — contradicts "available at any time" and goes stale; rejected in favor of continuously derived views.
- **Manual operator bookkeeping** — defeats the purpose; the orchestrator exists precisely so the reckoning is automatic and evidence-backed.