# 7. Interaction model: boards + orchestrator channel, chain of command, worker observability

- **Status:** Accepted
- **Date:** 2026-12-21
- **Deciders:** Brad

## Context

Chat-first harnesses make every interaction a transcript with one agent; with N parallel agents that collapses into the operator being the message router. We want (a) state at a glance, (b) a single voice for intent, and (c) deep observability into workers *without* turning every worker into a chat peer the operator must address individually.

## Decision

1. **Two primary surfaces.** The operator interacts with the project through **kanban / Agile sprint boards** (state: cards, columns, dependencies, PR status) and through a **conversation with the orchestrator agent** (intent: directives, status questions, approvals, re-evaluation verdicts).
2. **Chain of command.** All directives — new work, changes, reprioritization, redirects — flow through the orchestrator agent and land as plan amendments, work orders, or dispatches. There is no direct command path to worker agents. This keeps one source of truth for *why* work exists and how it changed, and keeps the dispatch log honest.
3. **Workers are spectatable, not commandable.** The operator can open any run's **spectate view**: the live reasoning/thinking stream, tool calls, and diffs. Observation carries no directive authority.
4. **Supervisory levers bypass the chain.** Pause and kill are direct operator powers (safety first); redirect/reassign requests route through the orchestrator so the plan stays truthful.

## Consequences

- The orchestrator agent is on the critical path for all intent: it needs a sane budget, fast responses, and graceful degradation (if it's down, boards still render and pause/kill still work).
- Boards must reflect orchestrator-initiated changes (re-decomposition, rework) in real time.
- Operator friction risk: sometimes you just want to tell one worker to do a small thing. Mitigations: pause/kill remain instant; the orchestrator should be fast at trivial directives; a policy-level "fast lane" may be revisited later.
- Reasoning-stream streaming requires providers/agents that expose it; telemetry-fidelity labeling (GLOSSARY) applies to spectate views too.

## Alternatives considered

- **Direct chat with each worker** — the status quo we exist to replace; scales linearly with agent count and fragments intent.
- **Ticket system with no conversational layer** — state without a voice; operators can't negotiate intent or understand re-evaluation verdicts.
- **Full autonomy, no operator surface** — contradicts the checkpoints/approval pillars and the reviewed-landing model.