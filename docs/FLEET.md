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

Run this **from the repository root** (`/home/brad/source/crosstrees`) —
`cargo run -p` only works from the workspace root, not from a crate
subdirectory. If a debug build already exists, the binary is also at
`target/debug/crosstrees-node` and you can invoke it directly by absolute
path (it is not on your PATH and is not bundled inside the app):

```sh
./target/debug/crosstrees-node \
  --controller ws://CONTROLLER_HOST:8710 \
  --name workshop-laptop \
  --base-url http://localhost:11434/v1 \
  --model qwen2.5-coder:7b \
  --locality "same LAN"

# equivalently, via cargo (repo root only):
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
crosstrees-node: pairing code 3fa9-c1d0 — confirm it matches the code the controller shows
```

The identity persists in `~/.crosstrees/node-identity.hex` (chmod 600), so
the fingerprint is stable across restarts. `--model` is repeatable; every
advertised model/capability/locality shows on the node's Fleet row.

## 3. Pair the node

**Via mDNS discovery (same LAN).** The node advertises itself on the LAN
(`_crosstrees._tcp.local`, with its fingerprint in the TXT record). The
controller's Fleet section lists it under **Discovered on the LAN** with a
short **pairing code** — confirm it matches the code the node printed at
startup (code pairing, SSH-style), then hit **Pair**. One click; no typing.
Use `--no-mdns` on the node to skip advertising.

Discovery is bi-directional. A controller advertises itself on a second
service type (`_crosstrees-ctl._tcp.local`, same TXT record; unlike worker
records, the DNS-SD record carries the real listener port). Any Crosstrees
app — controller or worker-side — advertises *both* records, so it can be
found whether it is waiting to be paired or looking for a project to join:
the **Connect to a project** modal in the sidebar lists controllers found
on the LAN as one-click candidates that fill the controller URL and node id.
The pair token is still required (unless the controller has already
allow-listed this machine) — discovery fills the form, it never grants trust.

**Via a one-time WAN pairing token (anywhere, incl. WAN).** In the Fleet
section hit **Issue token**: the controller shows a 16-hex token and a
ready-made node command. Run that command on the peer (or add
`--pair-token TOKEN` to its existing command line); the node presents the
token in its handshake hello and the controller **pairs it on the spot** —
no fingerprint typing. Tokens are single-use and expire after 15 minutes
(issuance is audited; the token itself never is). The node keeps the token
for its reconnect loop, harmlessly — after the first successful pairing its
identity is on the allowlist and the token is ignored.

**Manually (anywhere, incl. WAN).** In the controller's Control plane →
Fleet section, fill the pairing form:

- **Label** — e.g. `workshop-laptop`
- **Node ID** — the 64-hex fingerprint from the node
- **Endpoint** — the node's reachable address (informational in v1; peers
  dial *out* to the controller, so any placeholder that identifies the
  machine works)

The pairing code (`xxxx-xxxx`, first four bytes of SHA-256 over the public
key) is a convenience digest for eyeball comparison — both sides derive it
from the identity, so matching codes mean you are pairing the machine you
think you are.

Then hit **Pair node**. The registry row *is* the allowlist (ADR 0016):
unpaired nodes are refused at the handshake, and **Unpair** revokes.

The node reconnects automatically (backoff loop); paired nodes show
`online` with heartbeat liveness.

## 4. Set fleet defaults and dispatch

In the Fleet section, save the **peer-run defaults**:

- **Peer repo path** — the repository path *on the peer's filesystem* (the
  node cuts its run worktree from it; the controller's path means nothing).
  Per ADR 0024 this must be a **clone of the coordinator's project repo**
  (its `origin` is the fleet's authoritative remote): before a run the node
  fetches from the coordinator and branches from the fetched feature branch
  (sync is mandatory — an unreachable remote fails the assignment); when the
  run finishes it first **merges remote updates into its working branch**,
  then **pushes it back** to the coordinator, where the working → feature PR
  is recorded. The coordinator syncs a PR's target into its source before
  executing the merge. Peers never merge.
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

### Parking the local worker

Once at least one remote Crosstrees node is paired, the worker roster on the
**Set up additional workers** page offers **Disable** for **This machine**. While disabled, `run_work_order` refuses local execution —
work tasks go to the connected peers instead, so this machine's models stay
free for coordination and review runs (those never route through the work
executor and are unaffected). The toggle is audited as
`local_worker_disabled` / `local_worker_enabled` (actor `operator`). An
**Enable** button restores local execution. Paired nodes also get a **Remove**
button on the roster, which revokes the pairing.

## 5. Kill-mid-run recovery (the rehearsal)

While a peer run is in flight, kill the node process (Ctrl-C). Within one
reclaim sweep (a few seconds):

- the lapsed lease expires and is reclaimed,
- the orphaned attempt is stamped `failed`,
- the work order returns to the pool **and is re-dispatched to a surviving
  peer** in the same sweep (audited `fleet_redispatched`), or stays pooled
  for the next dispatch pass if no peers remain.

That is the Phase 3 exit-criteria behavior, end to end.

### Rehearsal checklist (two LAN machines)

Run this once a second machine is available; it *is* the Phase 3 exit
criteria, verifiable in one sitting:

1. **Set up the peer.** Install the `.deb` (or `cargo install` from the
   repo) on machine B. Start the controller on machine A; on B run
   `crosstrees-node --controller ws://A:PORT --name B --model <model>`.
   Pair it from A's Fleet view (mDNS one-click, or the short pairing code
   for eyeball confirmation).
2. **Fleet defaults.** On B, clone the project repo *from A* (ADR 0024: the
   coordinator's repo is the fleet's remote — e.g. `git clone
   ssh://A/path/to/repo`), and on A set the peer repo path (that clone) and
   optionally the peer model in Fleet → settings. When peer runs finish, their
   working branches push back to A — watch for the PRs appearing in A's
   Changes view.
3. **Decompose enough work.** A plan approved into at least 4 ready work
   orders, so a split is observable.
4. **Split dispatch.** Run the fleet dispatch pass on A (Fleet view →
   *Dispatch to fleet*). Confirm roughly half the orders show an in-flight
   run attributed to the peer (board cards; active-run counters in the
   paired-workers list).
5. **Kill mid-run.** While a peer run is in flight, Ctrl-C the node on B.
   Within one sweep on A: the lease lapses, the attempt is stamped failed,
   and the order returns to the pool. If another peer is still connected it
   is re-dispatched to that peer in the same sweep (audited
   `fleet_redispatched`); with B the only peer, the order stays pooled and
   the next dispatch pass (or the board's Run button) picks it up locally —
   either way it is observable on the board within seconds.
6. **Pass criteria.** All of: split dispatch observed; kill-mid-run
   reclaimed without operator intervention; the reclaimed order completed;
   the audit log shows the provenance block (`lease_reclaimed`, plus
   `fleet_redispatched` when a surviving peer took it).

## Notes & limits (v1)

- Transport is plaintext WebSocket with signed challenge-response; `wss://`
  (TLS) is the remaining wire-protocol item for WAN links.
- mDNS discovery covers same-LAN pairing; discovery is a *hint* — pairing
  still records the wire identity and the Ed25519 handshake is the proof.
  Same-host or firewalled-multicast networks may not see candidates; the
  section says so and manual pairing always works. Pairing paths: mDNS
  one-click (LAN), one-time WAN tokens (issue → node dials → auto-paired),
  and manual fingerprint entry — all three land on the same Ed25519-trusted
  registry. Discovery runs in both directions: controllers browse
  `_crosstrees._tcp` worker records (port 0 — peers dial *out* to the
  controller), and apps browse `_crosstrees-ctl._tcp` controller records
  (real listener port) to offer one-click join candidates. A Crosstrees
  app and the `crosstrees-node` child it spawns share one identity, so the
  candidate list may show two records for one machine; the UI dedupes by
  node id and no protocol change is needed.
- Peer run diffs travel over the wire (`run.diff`): the controller fetches
  the peer's worktree diff (committed + dirty + untracked) for live and
  finished peer runs. Both registries are in memory — a **node restart**
  answers RUN_NOT_FOUND for its past runs (the worktree is still on disk;
  the record is not), and the controller forgets peer-run attribution when
  it restarts.
- The controller must be able to reach the peer's *controller* port only —
  peers make all connections outbound.

## Policy firewall (egress)

Before a dispatched work order's payload (title, body, acceptance criteria,
peer repo path) leaves the trusted node, `crosstrees-core::firewall` scans it
for sensitive paths — credential files, key material, private config
directories (`.env`, `*.pem`, `*.key`, `id_rsa*`, `.ssh`, `.aws`, …). A hit
blocks the dispatch: the order stays in the dispatch pool, the block is
audited (`fleet_dispatch_blocked`), and a `policy_firewall` blocker (with its
notification) surfaces to the operator. Defaults are conservative and
extendable — the `sensitive_path_rules` setting adds patterns (one per line;
extend, never subtract, in v1). Local runs execute on the operator's own
machine and are not gated: the firewall guards egress to peers.