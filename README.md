# Crosstrees

> A desktop control plane for agentic coding. Stop chatting with agents — start managing them.

Crosstrees is a Rust/Tauri desktop application that treats AI coding agents as a **fleet you command**, not a chat window you talk to. Planning, tasking, and orchestration are the primary interfaces; chat is a secondary surface used to inspect and intervene.

The name references the **crosstrees** — the spars high in a ship's rigging where the lookout stands: the highest vantage point aboard, from which the whole deck is visible and orders are signaled down to the crew. That is the posture this app is built for — command from above, with full visibility, not buried in the work itself.

## Why

Existing AI harnesses (Unsloth Studio, and most agentic IDEs/CLIs) put the user in a chat loop: you prompt, watch, correct, repeat. That works for one agent on one task. It does not scale to:

- **Many tasks in parallel** across multiple repositories.
- **Distributed execution** — agents running on other machines, other Crosstrees instances, or cloud providers.
- **Plans as artifacts** — the difference between "an agent did stuff" and "we shipped a reviewed, traced plan."

Crosstrees flips the model: the developer acts as the lookout-commander, assigning watches, dispatching work orders, and reviewing results on a board — while agents execute below.

## Core pillars

1. **Project management first.** Kanban and sprint boards of work orders are the home screen; the operator directs work through an orchestrator agent and spectates any worker's reasoning without breaking the chain of command.
2. **Planning as a first-class artifact.** Plans are structured, versioned, reviewable documents that agents execute against and humans approve.
3. **Automation & orchestration.** An orchestrator agent runs the work pipeline — system documents decomposed into phases, milestones, spikes, and tasks — routes work by worker strengths, re-evaluates at every phase completion, and coordinates reviews, merges, and closeout. Humans steer, clarify, and unblock from a bird's-eye view.
4. **Distributed agents, first class.** Local agents, other Crosstrees instances on your network, and cloud provider agents all register into one fleet with a uniform protocol.
5. **Reviewed landing, always.** Every run works on a feature branch; nothing merges except through a pull request, reviewed adversarially by a dissimilar model. Tests are required, reviewed separately for coverage/efficacy/gaps, and test gaps become tracked **Defects** — top-level project items, not review comments.
6. **Honest reckoning, always available.** The orchestrator keeps estimates of outstanding work juxtaposed against actual results — burn-down, project risk levels with evidence, worker performance — derived from the audit log, viewable at any time.
7. **Security by construction.** Fleet communication is encrypted and mutually authenticated with no plaintext mode; work orders declare resource requirements up front; cloud credentials live in the OS keychain and cloud egress is always an explicit, logged policy outcome.

## Documentation

| Document | Purpose |
|---|---|
| [docs/PLAN.md](docs/PLAN.md) | Vision, product definition, pillars, non-goals |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | System design: shell, core, harness, protocol, fleet |
| [docs/ROADMAP.md](docs/ROADMAP.md) | Phased delivery plan |
| [docs/SKELETON.md](docs/SKELETON.md) | Phase 0 skeleton build-out plan |
| [docs/FLEET.md](docs/FLEET.md) | Fleet quickstart: controller + peer nodes, pairing, dispatch, recovery |
| [docs/TUTORIAL.md](docs/TUTORIAL.md) | Tutorial: your first work order, end to end |
| [docs/GLOSSARY.md](docs/GLOSSARY.md) | Domain vocabulary |
| [docs/DEPENDENCIES.md](docs/DEPENDENCIES.md) | Per-phase tooling/library/host-connection/security inventory (Phase 0 gate) |
| [docs/adr/](docs/adr/) | Architecture decision records (0000–0022) |

## Reference project

The model-harness layer draws patterns from [Unsloth Studio](https://github.com/unslothai/unsloth/tree/main/studio) (Tauri shell + managed backend + engine lifecycle + MCP). Crosstrees reuses those *patterns* in native Rust and repurposes the surrounding product from "AI studio" to "agent control plane." See [ARCHITECTURE.md § Model Harness](docs/ARCHITECTURE.md#model-harness).

## Naming

Crosstrees was chosen after a documented search: several prior candidates (Bosun, Muster, Binnacle, "Bosun'sWhip") collided with existing companies or products in this exact space. The full evidence and reasoning live in [ADR 0004](docs/adr/0004-project-name.md) — please read it before proposing a rename.

## Status

🚧 Under active build-out. Phases 0–2 of the [ROADMAP](docs/ROADMAP.md) are shipped (skeleton, model harness, control plane with kanban/orchestrator/review gates); Phase 3 (the fleet) is in progress — protocol, peer node runtime, controller runtime, fleet view, and cross-node dispatch have landed. See [docs/FLEET.md](docs/FLEET.md) to run a two-machine fleet.

## License

**Apache-2.0** (ADR 0022) — permissive, with an explicit patent grant. The LICENSE file lands with the skeleton build-out; no AGPL-licensed dependency may enter the runtime tree.