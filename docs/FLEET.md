# Fleet quickstart

How to run Crosstrees as a **fleet**: one instance as the controller, one or
more headless peer nodes as executors. This is the rehearsal path for the
[ROADMAP Phase 3](ROADMAP.md) exit criteria: two instances on a LAN, work
split to the peer, and kill-mid-run recovery.

## Pieces

- **Controller** — the Crosstrees desktop app. On launch it binds a fleet
  listener (default `0.0.0.0:8710`, WebSocket + JSON-RPC, ADR 0020), serves
  paired peers, dispatches work under leases, and reclaims lapsed work.
  The Control plane → **Fleet** section shows the bound listener URL, paired
  nodes with live status/load/capabilities, pairing, and the dispatch pass.
- **Peer node** — `crosstrees-node`, a headless executor. It dials the
  controller, proves its identity (Ed25519 challenge-response, ADR 0016), and
  runs assignments in per-run git worktrees against an OpenAI-compatible
  endpoint (Ollama, LM Studio, any gateway).

## 1. Start the controller

```sh
cd crates/crosstrees-shell
pnpm install        # first time only
pnpm tauri dev      # dev mode (vite + cargo)
```

The Fleet section of the Control plane shows the listener URL (e.g.
`ws://0.0.0.0:8710`). If the bind fails the app still runs local-only and
says so in the log.

## 2. Start a peer node

On the machine that should execute work (same LAN or WAN — plaintext today,
the signed challenge is the trust anchor):

```sh
cargo run -p crosstrees-node -- \
  --controller ws://CONTROLLER_HOST:8710 \
  --name workshop-laptop \
  --base-url http://localhost:11434/v1 \
  --model qwen2.5-coder:7b \
  --locality "same LAN"
```

On first run it prints its fingerprint — the 64-hex identity to pair with:

```
crosstrees-node: identity ab12… (share this fingerprint with the controller to pair)
```

The identity persists in `~/.crosstrees/node-identity.hex` (chmod 600), so
the fingerprint is stable across restarts. `--model` is repeatable; every
advertised model/capability/locality shows on the node's Fleet row.

## 3. Pair the node

In the controller's Control plane → Fleet section, fill the pairing form:

- **Label** — e.g. `workshop-laptop`
- **Node ID** — the 64-hex fingerprint from the node
- **Endpoint** — the node's reachable address (informational in v1; peers
  dial *out* to the controller, so any placeholder that identifies the
  machine works)

Then hit **Pair node**. The registry row *is* the allowlist (ADR 0016):
unpaired nodes are refused at the handshake, and **Unpair** revokes.

The node reconnects automatically (backoff loop); paired nodes show
`online` with heartbeat liveness.

## 4. Set fleet defaults and dispatch

In the Fleet section, save the **peer-run defaults**:

- **Peer repo path** — the repository path *on the peer's filesystem* (the
  node cuts its run worktree from it; the controller's path means nothing).
- **Peer model** — optional; empty means the node's own default.

Then run work:

1. Approve a plan → **Dispatch pass** marks ready orders `dispatched`.
2. **Dispatch to fleet** routes those orders to the connected peers
   round-robin, under lease (`lease_id == assignment_id`). Each routed order
   shows as `running` on the board with its run attributed to the peer; the
   peer's event stream lands in the same run-event log as local runs, so the
   Run console spectates peer runs identically. Pause/resume/cancel route to
   the peer automatically.

An order the peer refuses rolls back to the pool (audited
`fleet_dispatch_failed`) — it never vanishes.

## 5. Kill-mid-run recovery (the rehearsal)

While a peer run is in flight, kill the node process (Ctrl-C). Within one
reclaim sweep (a few seconds):

- the lapsed lease expires and is reclaimed,
- the orphaned attempt is stamped `failed`,
- the work order returns to the pool **and is re-dispatched to a surviving
  peer** in the same sweep (audited `fleet_redispatched`), or stays pooled
  for the next dispatch pass if no peers remain.

That is the Phase 3 exit-criteria behavior, end to end.

## Notes & limits (v1)

- Transport is plaintext WebSocket with signed challenge-response; `wss://`
  (TLS) is the remaining wire-protocol item for WAN links.
- Pairing is manual (fingerprint copy). mDNS discovery + code pairing is the
  remaining pairing-UX item.
- Peer runs report events and outcomes; the peer's *diff* stays in its
  worktree on the peer machine until a diff-fetch wire method lands.
- The controller must be able to reach the peer's *controller* port only —
  peers make all connections outbound.