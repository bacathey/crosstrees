# 14. Model-backed orchestrator judgment and periodic stocktaking

- **Status:** Accepted (model configuration ratified — operator decision, grilling Round 1 Q7, 2026-12-21)
- **Date:** 2026-12-21
- **Deciders:** Brad

## Context

ADR 0005 established the orchestrator agent; the operator has now made explicit that the orchestrator's workflow judgment — decomposition, re-evaluation, routing rationale, blast-radius and collision assessment, risk reckoning — is **model-backed**, that it takes stock of the project periodically rather than only on demand, and that it reports status indicators to the operator proactively. This has design consequences that must not stay implicit: a model in the judgment loop needs guardrails, a budget, and a degradation policy.

## Decision

1. **Model judgment inside policy guardrails.** The orchestrator agent (LLM-backed) makes judgment calls; the **policy engine enforces hard constraints deterministically** — budgets, protected branches, PR gating (ADR 0006), security rules, resource-requirement gates (ADR 0010). A model may never override a deterministic rule; it reasons within them.
2. **Periodic stocktaking.** The orchestrator runs stocktaking passes — event-driven (phase completion, blocker raised) and periodic (on a cadence, operator-tunable). Each pass takes stock of the board, in-flight runs, blockers, estimates-vs-actuals, and risk (ADR 0012), and updates the status indicators.
3. **Proactive status reporting.** The orchestrator reports to the operator through the orchestrator conversation and the bird's-eye view without being asked: material changes, re-evaluation verdicts, risk shifts, and questions requiring input. Reporting is a standing behavior, not a command.
4. **The orchestrator model is a budgeted resource.** It gets the strongest reasoning budget in the fleet (ADR 0008 consequence), its own provider configuration, and its calls are logged with provenance like any other run. It appears in the dependency inventory as a hard requirement of the system.

## Ratification (grilling Q7)

The orchestrator model is **operator-configured per installation**: the operator picks provider and model in settings — the single most consequential setting in the app, never hardwired to a vendor, defaulting to the best reasoning model among the operator's configured providers (ADR 0015 account labeling applies). **Documented degradation behavior**: when the orchestrator model is unavailable, the deterministic policy layer keeps already-approved dispatches moving; new judgment calls queue, and the queue depth surfaces as a risk signal on the bird's-eye view. Stocktaking pauses gracefully and resumes; nothing is silently dropped.

## Consequences

- **Orchestrator availability becomes a dependency of all progress.** Degradation policy: when the orchestrator model is unavailable, already-approved dispatches continue (the scheduler's deterministic layer keeps running); new judgment calls queue and surface as a risk signal.
- Stocktaking cadence trades attention against latency: too frequent interrupts the operator (ADR 0008 batching rule), too rare lets drift accumulate. Cadence is a setting, defaults proposed during grilling.
- Deterministic-vs-judgment boundaries need care: every ADR-level guarantee (PR gating, budgets, chain of command) must live in code, with the model as advisor within them. This boundary is a candidate for an explicit architecture section during skeleton build-out.

## Alternatives considered

- **Rule-based orchestrator (no model)** — fully deterministic but cannot decompose documents, judge collision risk, or re-evaluate; the product requires model judgment. Rejected.
- **Model-free scheduler with model only at phase boundaries** — cheaper, but loses continuous stocktaking and blast-aware continuation around blockers (ADR 0013). Rejected; the deterministic layer still exists as the guardrail, not as the brain.