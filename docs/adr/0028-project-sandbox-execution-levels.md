# 28. Project sandbox and command execution levels

- **Status:** Accepted (operator directive, 2026-12-25)
- **Date:** 2026-12-25
- **Deciders:** Brad

## Context

Projects are isolated in the store (ADR 0011), but the filesystem is not:
the repo path was a single global setting, and every project's runs pointed
at whatever directory was last chosen. The operator directive: **file
manipulation for a project must be limited to that project's directory** —
coordinator and worker models must not update or destroy files outside it —
and the operator must be able to **choose a command execution level**
(ask every time / review with agent / allow all), enforced by crosstrees.

Existing guarantees this builds on:

- File tools (`read_file`, `write_file`) resolve every model-supplied path
  against the run's workspace and reject escapes (lexical + canonical
  check), so they never leave the worktree.
- `run_command` sandboxes its optional `cwd` to the workspace, but the
  argv itself is unrestricted: `sh -c 'echo x > ~/file'` still reaches
  outside. True OS-level confinement (namespaces, bubblewrap) is out of
  scope for v1; the enforcement here is *policy*, not kernel sandboxing.
- ADR 0026's destructive-op guard refuses irreversible/outward-facing
  command shapes before they run, with a notification.

## Decision

### Project directory is the sandbox root

1. The `projects` table gains `repo_path`. Project creation accepts a
   directory: the operator's existing repo, or — when none is given —
   crosstrees creates and `git init`s a fresh directory for the project
   (under the crosstrees data dir, one directory per project name).
2. Runs launched for a project resolve their workspace from **that
   project's** `repo_path`; the legacy global `repo_path` setting remains
   only as a fallback for projects created before this ADR.
3. Because every run workspace is a git worktree of the project directory,
   and file tools are sandboxed to the worktree, model file manipulation
   stays inside the project. `run_command`'s `cwd` argument is sandboxed
   the same way.

### Command execution levels

`projects.execution_level` selects how `run_command` calls are gated
(default **`ask`** — fail closed):

| Level | Behavior |
|---|---|
| `ask` | Every command blocks until the operator approves or denies it. The request surfaces as a first-class notification with the full argv; approval/denial is a store record (`command_approvals`). Denial or expiry (default 10 min) refuses the command; the model sees the refusal and reworks. |
| `agent_review` | The command is put to the coordinator model for an approve/deny verdict before execution. A review failure or timeout is a denial (fail closed). |
| `allow_all` | Commands execute without a per-command gate. |

Invariants, at every level:

- The ADR 0026 destructive-op guard **always** applies — no level whitewashes
  it.
- File tools are never gated by level; their sandbox is unconditional.
- The `git` tool's allowlist (ADR 0006: no `push`, no `worktree`) is
  unaffected.
- The level is per project; switching projects switches the level.
- CLI-agent runs (external `claude`/`codex` processes) are outside this
  enforcement: their permission systems are their own (ADR 0021 honesty).
  The level selector governs crosstrees' native tool loop.

### Enforcement seam

The tool layer defines an `ExecutionPolicy` plus a `CommandApprover`
callback; `RunCommand` consults them before executing. The native crate
stays database-free: the shell injects an approver that persists the
request, notifies the operator, and awaits the decision.

Worker nodes enforce the same levels over the wire (landed 2026-12-26):
assignments carry the project's execution level; a worker's `WireApprover`
sends every gated command to the controller as a `command.approval`
request/response. The controller adjudicates per the project's level —
`allow_all` clears, `agent_review` consults the coordinator model, `ask`
(and the `agent_review` fallback) records the approval + notification and
waits on the operator — and answers the verdict. A missing level (older
controller), an unattributable run, or any transport failure refuses.

Every verdict lands on the ledger (landed 2026-12-26): the coordinator
model's `agent_review` verdicts are recorded as decided
`command_approvals` rows and audited under the actor
`coordinator_model`, so operator and model decisions are equally
auditable — `command_approvals_for_run` is the run's ledger.

## Consequences

- Positive: projects are filesystem-isolated by construction; the operator
  holds an explicit dial between autonomy and supervision; refusals are
  auditable records, not vibes.
- Costs: `ask` mode makes unattended runs wait on a human — that is the
  point, and `allow_all`/`agent_review` are the escape hatches. A
  determined model can still write outside the project via crafted argv in
  `ask`-free modes short of ADR 0026 shapes; OS-level sandboxing remains a
  candidate upgrade (see Alternatives).
- The legacy global repo-path setting becomes dead weight once every project
  has a directory; removal is deferred until migrations catch up.

## Alternatives considered

- **OS-level sandbox (bubblewrap/seccomp)** — the honest full answer, but
  platform-heavy and brittle across distros; deferred as an upgrade path.
- **Per-run approval prompts in the terminal only** — invisible to the
  operator's actual surface (the app); rejected in favor of notifications.
- **A global execution level** — contradicts project isolation; a permissive
  project would weaken the safe default everywhere. Rejected.