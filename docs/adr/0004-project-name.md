# 4. Project name: Crosstrees

- **Status:** Accepted
- **Date:** 2026-12-21
- **Deciders:** Brad

## Context

The project needed a name that is (a) evocative of commanding and coordinating a fleet of agents, (b) free of collisions with existing companies and products — especially in the agentic-coding space, which is crowded — and (c) available across GitHub, crates.io, npm, and domains.

The working name was **Bosun**. A naming audit found it unusable:

- **bosun.ai** — a company doing AI-driven legacy modernization *with autonomous coding agents* (planning, orchestration, approval gates, multi-executor routing). Direct category overlap.
- **github.com/virtengine/bosun** — "a production-grade control plane for an autonomous software engineer... routes work across Codex, Copilot, Claude executors," justified with the identical boatswain metaphor. Same name, same metaphor, same pitch.

Successive candidates were then swept (GitHub name search, crates.io, npm, RDAP domain lookups):

| Candidate | Outcome |
|---|---|
| **Muster** | `muster.ai` squatted, for sale; five products named Muster in adjacent space, incl. `musterhq/muster-code` (AI coding agent desktop app) and `agentmuster.io` (agent work queue). |
| **Binnacle** | `binnacle.ai` listed at $35,000; **Binnacle Dev** (it-bbox) is literally "Control Plane: managing development with several coding agents"; plus binnacleagent.com and a Rust desktop app `binnacle-app/Binnacle`. |
| **Bosun'sWhip** | Namespaces fully clean, but rejected on tone: the whip/cat-o'-nine-tails metaphor reads as "slave driver," a poor fit for a product about automating labor in 2026. |
| keelson, coxswain, davit, sextant, watchfire, windlass, leadline, musterbook | Contested: established same-category or notable dev-tool projects, or taken crates/domains. |
| tallykeeper | Mostly clean; runner-up (`.com`/`.app` taken, dormant GitHub repos). |
| **crosstrees** | **Cleanest profile**: no active GitHub collisions, crates.io free, npm free, `crosstrees.ai` / `.dev` / `.app` unregistered (`.com` taken). |

## Decision

The project will be named **Crosstrees** — the spars high in a ship's rigging where the lookout stands, the highest vantage point from which the whole deck is visible and orders are signaled. It captures the product posture (elevated command over a fleet, coordination without coercion) and owns its search results.

Retired names — **do not reuse**: Bosun, Muster, Binnacle, Bosun'sWhip, and the contested sweep candidates listed above.

## Consequences

- Clean naming space: GitHub repos, crates (`crosstrees-*`), npm scope, and `.ai`/`.dev`/`.app` domains are all ours to claim.
- `.com` is unavailable; the primary domain will be `crosstrees.ai` (or `.dev`), with `crosstrees.com` deferred.
- Domain registration is time-sensitive; register promptly once the repo is public-facing.
- Future contributors should consult this ADR before suggesting renames; the collision evidence is the point.

## Alternatives considered

- **Tallykeeper** — strong story (the ship's ledger-keeper maps to the dispatch log), slightly weaker availability profile.
- **Bosun'sWhip** — technically clean, tonally rejected (labor-coercion connotations).
- Keeping **Bosun** — impossible: bosun.ai and virtengine/bosun occupy the name and category.