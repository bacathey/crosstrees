# 34. Coordinator memory, personas, and the coverage-guided grilling

- **Status:** Accepted
- **Date:** 2027-01-01
- **Deciders:** Brad (operator direction: "the AI behind the project grilling
  and build a work plan needs to be setup as a project manager, technical
  consultant on software projects… it needs to have that persona. This
  probably is also going to require skills.")

## Context

The setup conversation — grilling, then work-plan build-out — had three
structural weaknesses:

1. **No memory.** The transcript lived only client-side (`setupChat`);
   every `orchestrator_chat` call was a stateless single-message agent run.
   The model answered each directive as if it had never spoken, so it could
   not steer — only react.
2. **One voice.** A single monolithic `ORCHESTRATOR_SYSTEM_PROMPT` with a
   dispatcher tone served control-plane steering, grilling, and planning
   alike. The grilling persona (project manager / senior technical
   consultant) and the planner persona were never established.
3. **Unguided interview.** Nothing tracked which parts of the project
   description were actually confirmed, so coverage of requirements, users,
   constraints, and risks depended entirely on the model's initiative.

The agent loop (`RunSpec`) had no seam for prior turns: it seeded
`System → User(goal)` and nothing else.

## Decision

### 1. The setup conversation is server-side memory

Every turn of the setup chat persists per project (`setup_chat_turns`:
project, phase `grilling | work-plan | steer`, speaker `operator |
coordinator`, body). `RunSpec` gains `history`: the loop seeds
`System → history → goal`. `orchestrator_directive` persists the operator's
turn before the run (so the model's context is the thread *up to* the
directive) and the answer after it. The client keeps its copy for display.
Isolation is absolute: turns are keyed by project; a project switch shows
only its own thread.

### 2. Personas are repo assets under `prompts/`

`prompts/orchestrator.md` (base control-plane role), `prompts/grilling.md`
(interview persona), `prompts/work-plan.md` (decomposition persona) load
via `include_str!`; `SetupPhase::system_prompt` layers the phase persona
onto the base role. The grilling persona is a project manager / senior
technical consultant: one question at a time, reflect-and-confirm, push
past vague answers, guided by a coverage checklist. Tests assert every
required section survives edits — the prompts are the product.

### 3. The coverage-guided loop

Nine canonical dimensions (purpose, users, capabilities, domain_data,
integrations, platform_constraints, non_functional, risks, out_of_scope)
live in `crosstrees_core::coverage`. The coordinator records coverage with
`record_coverage` (upsert per project+dimension: `open | covered |
skipped` + a one-line summary), reads the grilling's durable output with
`read_system_doc`, and writes it with `write_system_doc`. The grilling
step surfaces the checklist as a quiet collapsible count.

## Consequences

- The coordinator can drive a conversation: it references earlier answers,
  returns to earlier dimensions, and steers the interview.
- Project switches and window reloads no longer lose the thread.
- Context is bounded: the transcript feeds the model with a turn cap
  (60), so a long grilling cannot blow the context window.
- Prompt edits are diffable, reviewable, and test-guarded — a persona
  regression fails the gate, not a live session.
- Costs: one more table and one migration per addition; the store gains a
  conversation-shaped API that is only meaningful to the orchestrator.

## Alternatives considered

- **Client sends history per call** — rejected: the transcript would be
  whatever the current window happened to hold (lost on reload), and every
  caller would need to know the wire format; store-side persistence is one
  source of truth.
- **Runtime prompt files (operator-editable)** — deferred: `include_str!`
  keeps prompts compiled, testable, and versioned with the code; a settings
  surface for persona editing can layer on later.
- **Coverage in the audit log** — rejected: the UI needs current state per
  dimension, not an append-only trail; a table with upsert semantics is
  the honest shape.