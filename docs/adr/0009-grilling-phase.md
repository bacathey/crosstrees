# 9. Project-start process: a grilling phase precedes planning

- **Status:** Accepted
- **Date:** 2026-12-21
- **Deciders:** Brad

## Context

Projects begin with plans that look settled but rest on unexamined assumptions — technology choices, deployment realities, and the operator's own implicit beliefs. Discovering those during implementation is the most expensive place to discover them. This project's own history proves the point at smaller scale: the name survived three rounds of scrutiny only because collisions were checked before code existed.

## Decision

Every new project — and any major re-architecture of an existing one — begins with a **grilling phase**:

1. Map the domain as a **design tree**: every decision branches into the decisions hanging off it.
2. Work the tree in **rounds**. Each round asks the whole *frontier* — every decision whose prerequisites are settled — numbered, each with a recommended answer. The operator answers; the next round recomputes the frontier.
3. **Question the operator's assumptions**, not just the technology. An honest take is mandatory; plausible-sounding plans get challenged until they survive or die.
4. **Fact-finding is the agent's job** (filesystems, tooling, registries, provider capabilities); decisions are the operator's.
5. The phase ends when the **frontier is empty**: every branch visited, nothing silently assumed — and only then does planning/skeleton build-out begin.

Outputs of the grilling are the base-architecture build-out: settled ADRs, completed architecture docs, and an explicit list of deployment-infrastructure demands the technology must satisfy. The exit bar is: *enough architectural certainty that the planning/implementation phase has a high probability of success* — not perfection.

## Consequences

- Slower start, dramatically cheaper middle: assumption failures surface as ADR debates instead of rewrites.
- The grilling produces artifacts (rounds, decisions, ADRs) that future contributors and agents can read — the "why" trail continues from day one.
- Rounds can be expensive in operator attention; keep each round's frontier honest (no padding questions, no guessed answers).

## Alternatives considered

- **Spike-first exploration** — good for unknown-unknowns, but skips systematic assumption review; kept as a pipeline concept (spikes) for execution-phase uncertainty, not for base architecture.
- **Design-doc-only start** — documents record conclusions, not the questioning that validated them; this project's ADR practice already covers the trail, the grilling covers the scrutiny.