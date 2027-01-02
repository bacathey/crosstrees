# Tutorial: your first work order

~15 minutes, one machine, one model. By the end you will have taken a
project from an idea to a completed work order that ran, was reviewed by a
dissimilar model, and closed with evidence — the core loop of Crosstrees.

If you only read one section, read [Step 6](#6-run-the-work-order).

## 0. Prerequisites

- **Rust** (stable, pinned by `rust-toolchain.toml`), **Node.js ≥ 22.12**
  (Vite 8) with **pnpm** (`corepack enable`), and the Tauri Linux system
  packages (webkit2gtk et al. — see [DEPENDENCIES.md](DEPENDENCIES.md)).
- **A model**, either:
  - a local engine — crosstrees detects Ollama, llama.cpp and LM Studio on
    your machine and can start them for you (ADR 0029). With llama.cpp
    (`llama-server` on your PATH) crosstrees hosts GGUF model files
    directly; no API key needed; or
  - an Anthropic/OpenAI API key.

  You do **not** need to run an engine separately if you have an API key —
  the provider is configurable in the app (Step 2). Engines you already run
  yourself are detected and used as-is; crosstrees only stops the engines
  it started.

## 1. Start the app

From the shell crate, in dev mode (the Tauri CLI is a devDependency there —
no global install):

```bash
cd crates/crosstrees-shell
pnpm tauri dev
```

This starts the Vite dev server for the UI and opens the desktop window.
For an installed build instead, run `./scripts/package.sh` and install the
`.deb` it writes to `target/release/bundle/deb/`.

## 2. Create a project — the setup wizard

In the sidebar, open the **new project** toggle and enter a name
(e.g. `weather-cli`). The new project opens the **setup wizard** — a short
guided flow, one step at a time. The checklist on the right is clickable
navigation; Back/Next move between steps:

1. **Choose the coordination model** — the model that handles planning,
   steering and project management. It is a **local** model file: browse
   for it on disk (or use the Hugging Face search to find one) and
   crosstrees hosts it on a local engine. The model is named by the file
   itself — the filename minus its extension — with the file's path shown
   beneath it.
   - **Engine**: pick the engine that serves the model — Ollama,
     llama.cpp, LM Studio, or a custom OpenAI-compatible endpoint. Engines
     that are installed show their version; running engines show a running
     badge; crosstrees can Start the ones it can host. The default is
     crosstrees-hosted llama.cpp.
   - **Test** (in the picker) probes the engine, auto-detects the harness
     interface, and reports which engine serves the model; a positive test
     marks the model with a ✓ and an engine chip.
   - The configured card groups everything about the model — name, engine
     chip, path, probe verdict — together with its **Test connection** and
     **Change model** buttons, so the actions sit with the model they act
     on.
   - The same step also picks the **adversarial reviewer** (ADR 0033): the
     model that reviews designs, sizing, the solution architecture and pull
     requests. It defaults to the coordinator's model; choose a different
     local model for genuinely adversarial (dissimilar) reviews. The board's
     review buttons launch with this reviewer.
2. **Choose local worker model** — by default work runs on the coordination
   model; pick **Use a different model** to choose another model (a local
   file crosstrees hosts, or — when that lands — a cloud endpoint). For a
   local file, the **Test** button probes the local engine, auto-detects
   the harness interface and reports which engine serves the model; a
   positive test marks the model with a ✓ and an engine chip (Ollama /
   llama.cpp / LM Studio) naming the runtime that serves it. The same chip
   appears on the coordination-model card once an engine is serving it.
   The choice is saved with the project's run settings.
3. **Set up additional workers** — optional. This machine is always the local
   worker; from here you can also register **cloud models** (a provider
   endpoint with an optional health check) and pair **remote Crosstrees
   nodes** (one-click for machines discovered on the LAN, a one-time
   pairing token for machines off-LAN, or manual identity entry; paired
   nodes can be removed from the roster at any time). Once at least one
   remote node is paired, **This machine** gains a **Disable** button —
   disabling the local worker sends work tasks to the remote nodes while
   this machine's models stay free for coordination and review (an **Enable**
   button brings it back). Everything stays reachable later from the
   **Fleet** view. The other side
   of discovery: this machine advertises itself as a controller too, so
   other Crosstrees apps on the LAN can find it — and in a remote app,
   **Connect to a project** in the sidebar lists controllers discovered on
   the LAN as one-click join candidates (the pair token is still required).
   See FLEET.md for the full trust model.
4. **Set up notifications** — optional. Telegram is wired up: create a bot
   with **@BotFather**, paste its API token, then send **/start** to your bot
   to bind your chat. From then on key events — command approvals, review
   gates, clarification questions, plan approvals — are pushed to the chat
   (approvals arrive with ✅/❌ buttons), and you can reply to steer work,
   answer questions (`/answer`), or check status (`/status`). A **webhook**
   section POSTs the same events as JSON to any endpoint you run (optional
   shared secret, built-in test event; outbound-only — ADR 0031). An **email**
   section delivers the same events through an SMTP relay — a local
   postfix/msmtp or a remote service; relay connections are upgraded to TLS
   and verified whenever the relay offers it (ADR 0032). Step past it with
   the footer Next; the step stays reachable from the checklist.
5. **Grill the project** — next section.
6. **Build work plan** — the final step: the coordinator decomposes the
   grilled project into phases, features and ordered work items with
   priorities and estimates. Every card is sized by **planning poker**
   (ADR 0033): the coordinator casts the proposer vote (T-shirt + poker
   number with a rationale), an adversarial model votes separately, and the
   pair settles each card — within one step the adversarial vote is adopted,
   a wider spread flags the card for discussion. The step shows a live summary of the latest
   plan, its phases (with progress) and the work-order stats; a plan that is
   `in_review` offers an **Approve plan** button. Clarifying questions from
   the build-out land in the same chat. Completion unlocks once the plan has
   at least one phase or work order — that is the data the project boards
   read.

The same settings live later under **Coordinator → Coordinator model**.

## 3. Grill the project — and build the work plan

The fifth wizard step is a plain chat: describe the project, and the
coordinator asks what it needs, shaping your answers into the project's
application documentation. Your messages are right-aligned bubbles; the
coordinator's replies sit under a quiet caption, and the composer footer
carries the coordination-model chip plus the live status line (starting the
engine, loading the model, thinking) instead of going quiet. Grilling and
planning share **one conversation in one window** — the thread never breaks
between the two steps. If the engine serving the coordination model is not
running, crosstrees starts it for you when the conversation begins.

The coordinator answers as a **project manager and senior technical
consultant** (ADR 0034): one question at a time, reflecting your answers
back before moving on, pushing past vague ones. The conversation is
**server-side memory** — every turn persists with the project, so it
survives a reload and the model always knows the thread it is continuing.
Above the chat, a quiet **coverage checklist** counts the nine dimensions
of the project description the interview must confirm (purpose, users,
capabilities, domain & data, integrations, platform & constraints,
non-functional requirements, risks, out of scope); open it to watch them
fill in as the coordinator records them.

> A small CLI that prints the weather for a city, using a public API, with tests.

When the conversation feels right, the wizard moves on to **Build work plan**:
ask the coordinator to decompose the project, answer its clarifying questions,
and approve the plan when it is ready. The coverage checklist rides along on
this step too — clarifying questions during the build-out can close the gaps
the grilling left open. Completing that step opens the standard
project **Dashboard** and menu. The dashboard carries a **planning-pipeline
stage strip** — system docs → decomposition → sizing → architecture review →
queued — derived from the store, plus a **sprint view** listing the active
milestone's cards with their size chips (disputed cards are flagged ⚑).
In a hurry? The
**skip setup — open the dashboard** link jumps ahead.

## 4. Draft a plan with the coordinator

Open the **Coordinator** view and use the **Steer** box. The coordinator is
an agent with tools; talk to it the way you would brief a lead:

> Draft a plan for a small CLI that prints the weather for a city, using a
> public API, with tests.

The coordinator creates a plan (draft), writes its body, and moves it to
review. Open the **Plan** view to read the plan body and any revisions —
the Plan view is where plans live; steering is how they get written.

## 5. Approve the plan

Back in **Coordinator → Decisions**, the plan in review shows an
**Approve** button. Approving it is the operator gate (audited) — and
approval fires a dispatch pass automatically, so anything already decomposed
starts moving.

Now steer the decomposition:

> Decompose the weather plan into work orders.

Each work order lands on the board with acceptance criteria; the coordinator
may also record effort estimates. You can adjust estimates from the card
details on the board.

## 6. Run the work order

Open the **Work** view — the kanban board (Draft / Ready / In flight /
Review / Closed).

- A **Dispatch pass** routes ready orders through the dispatch policy.
- Or press **Run** on a Ready card to execute it immediately as an agent
  run. The run uses the last executor you chose in the run console: your
  configured model, or an external CLI agent (`claude`, `codex`, …) — the
  console shows an honesty banner for CLI runs (no token accounting).

Open the run console from the board to **watch the run**: events stream in
as the agent works in its own worktree. You can pause or kill it there.

## 7. Review and close

When a run finishes, its order moves to **Review**. Gates:

- **Review** — an adversarial code review by a *dissimilar* model (a
  different provider family or model family than the implementer), run
  against an explicit checklist: functional compliance, security
  (injection, secrets, path traversal, privilege), gap testing, and
  correctness (ADR 0033).
- **Test review** — reviews the tests specifically — coverage,
  functional compliance, efficacy, security coverage, gaps; gaps become
  tracked **Defects** for triage.
- **Security review** — an optional dedicated security audit against the
  same checklist (ADR 0033); findings file **Defects** titled "security
  findings on".

A card only closes with **evidence** attached (test output or a passed test
review is required) and a decided review gate. Rejection sends the work back
into the rework loop as a defect-driven order.

Closing the order also opens its **feature → main pull request** — Crosstrees
PRs are local and git-native (no GitHub or other forge involved). Open PRs
wait in the **Changes** view, where you land them with **merge** (or decline
them with **close**). Merges never touch your checkout; if the branches have
drifted into conflict the PR simply stays open for manual reconciliation.

## 8. Blockers and notifications

Work that needs you raises a **notification** — the bell in the sidebar
header shows the pending count and opens the **docked right panel**,
where the feed lists events (blockers, review gates, plan approvals,
firewall blocks). That panel is the app's one auxiliary surface: the
project-setup checklist and source diffs dock there too. Newly raised
events also arrive as **desktop notifications** (delivery is on by
default; turn it off in the panel; silently degrades when no
notification server is present). Clicking an event jumps to the linked
work order.

Operator-actionable items are decided under **Coordinator → Decisions**:
clarification questions (they gate the ready queue until answered),
resource waits (with an audited override), and review gates.

## 9. What's next

- **Changes** view — in-flight source diffs that haven't landed yet (each
  opens in the docked right panel), the
  local pull-request queue, and the branch-policy report with the
  PR/sync/merge history.
- **Statistics** — estimates vs. actuals, burn-down, risk signals.
- **Fleet** — run work on another machine: see
  [FLEET.md](FLEET.md) for the two-machine quickstart (pairing, dispatch,
  kill-mid-run recovery). Sensitive-path payloads are blocked from leaving
  this machine by the policy firewall; extend its patterns under Fleet →
  settings.
- **MCP** — point other tools at the read-only `crosstrees-mcp` server to
  query the board, blockers, and fleet from your MCP client.