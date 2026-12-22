# 21. External agent context: persist only what is honestly observed

- **Status:** Accepted (operator decision, grilling Round 2 Q11)
- **Date:** 2026-12-21
- **Deciders:** Brad

## Context

Crosstrees orchestrates Crosstrees-native agents *and* external CLI agents (Claude Code, Codex) whose internal state is not fully exposed. The standing question: how much of an agent's context do we persist vs. tee? The hazard is not storage — it's dishonesty: a spectate view that renders reconstructed "thinking" as if it were an external agent's real reasoning corrupts the operator's trust model, the capability profiles (ADR 0008), and delivery observability (ADR 0012) at once.

## Decision

1. **Native agents: persist everything.** Crosstrees's own agent loop is the source of truth — full event stream persisted (transcript deltas, tool calls, artifacts, checkpoints).
2. **External agents: persist exactly what is honestly observed.** Transcript tee, tool calls as the CLI exposes them, produced artifacts (branches, diffs), and exit status. The **telemetry fidelity** label (GLOSSARY) is shown in the UI wherever this data appears.
3. **Never fabricate internal state.** The spectate view for an external agent shows observed output with its blind spots explicitly marked — absence of reasoning stream is displayed as absence, not filled in.
4. **Prompts and work packets are always persisted** — they are Crosstrees's own artifacts regardless of executor kind, and they make external-agent runs reproducible even when their internals are opaque.
5. **Outcome-based metrics only for external agents.** Capability profiles and worker performance for external executors use observed outcomes (success, rework, throughput, cost where exposed) under the same honesty rule — small samples labeled low-confidence (ADR 0008).

## Consequences

- The spectate UI needs an explicit fidelity rendering mode ("what we see vs. what we can't see"), not just a badge.
- Adversarial review of external-agent PRs (ADR 0006/0017) relies on artifacts and diffs — which is exactly what PR review consumes anyway.
- Wire protocol run-events carry a fidelity label so downstream consumers never mistake tee'd output for full telemetry (ADR 0020 protocol).

## Alternatives considered

- **Reconstruct plausible reasoning for display** — makes the spectate view look uniform and is a lie; rejected on principle.
- **Refuse to orchestrate opaque agents** — would forfeit the external-CLI-adapter roadmap item and real operator workflows; rejected — honest observation beats exclusion.