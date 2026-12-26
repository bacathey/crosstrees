# Tutorial: your first work order

~15 minutes, one machine, one model. By the end you will have taken a
project from an idea to a completed work order that ran, was reviewed by a
dissimilar model, and closed with evidence — the core loop of Crosstrees.

If you only read one section, read [Step 6](#6-run-the-work-order).

## 0. Prerequisites

- **Rust** (stable, pinned by `rust-toolchain.toml`), **Node.js ≥ 18** with
  **pnpm** (`corepack enable`), and the Tauri Linux system packages
  (webkit2gtk et al. — see [DEPENDENCIES.md](DEPENDENCIES.md)).
- **A model**, either:
  - a local OpenAI-compatible server (e.g. Ollama at
    `http://localhost:11434/v1`) — no API key needed; or
  - an Anthropic API key.

  You do **not** need to run Ollama separately if you have an API key —
  the provider is configurable in the app (Step 2).

## 1. Start the app

From the repository root, in dev mode:

```bash
cargo tauri dev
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
   steering and project management. Pick **Use a local model** (choose a
   model file on disk — crosstrees hosts it) or **Use a cloud provider**:
   - **Provider**: `openai` for any OpenAI-compatible server (Ollama, LM
     Studio, vLLM…) or `anthropic` for Claude.
   - **Base URL**: e.g. `http://localhost:11434/v1` for Ollama.
   - **API key**: only for providers that need one.
   - **Model**: for a local file the model is named by the file itself —
     the filename minus its extension — and the file's path is shown
     beneath it; for cloud providers, type the model name (e.g. a Claude
     model name).
2. **Confirm the work model** — by default work runs on the coordination
   model; pick **Use a different local model** to choose another model file
   for the actual work. The choice is saved with the project's run settings.
3. **Setup additional workers** — optional. This machine is always the local
   worker; from here you can also register **cloud models** (a provider
   endpoint with an optional health check) and pair **remote Crosstrees
   nodes** (one-click for machines discovered on the LAN, a one-time
   pairing token for machines off-LAN, or manual identity entry).
   Everything stays reachable later from the **Fleet** view.
4. **Set up notifications** — optional. Placeholder for now: channel
   integrations (Telegram first, then email/webhooks) will push key events
   — milestone completions, blockers, approval requests — to you while you
   are away, with replies from the channel steering and unblocking work.
   Continue past it; the step stays reachable from the checklist.
5. **Grill the project** — next section.

The same settings live later under **Coordinator → Coordinator model**.

## 3. Grill the project — and the dashboard

The wizard's last step is a plain chat: describe the project, and the
coordinator asks what it needs to shape it into a plan.

> A small CLI that prints the weather for a city, using a public API, with tests.

As soon as the conversation produces a plan or work orders, the wizard gives
way to the standard project **Dashboard** and menu. In a hurry? The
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

When a run finishes, its order moves to **Review**. Two gates:

- **Review** — an adversarial code review by a *dissimilar* model (a
  different provider family or model family than the implementer).
- **Test review** — reviews the tests specifically; gaps become tracked
  **Defects** for triage.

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
header shows the pending count and lists events (blockers, review gates,
plan approvals, firewall blocks). Newly raised events also arrive as
**desktop notifications** (delivery is on by default; turn it off in the
bell panel; silently degrades when no notification server is present).
Clicking an event jumps to the linked work order.

Operator-actionable items are decided under **Coordinator → Decisions**:
clarification questions (they gate the ready queue until answered),
resource waits (with an audited override), and review gates.

## 9. What's next

- **Changes** view — in-flight source diffs that haven't landed yet (each
  opens in a minimizable right-hand column), the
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