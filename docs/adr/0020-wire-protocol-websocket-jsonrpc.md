# 20. Wire protocol: WebSocket + JSON-RPC 2.0

- **Status:** Accepted (operator decision, grilling Round 1 Q1; crypto mechanism is an agent decision pending ratification — see §Decision 3)
- **Date:** 2026-12-21
- **Deciders:** Brad

## Context

Peer nodes and cloud adapters talk to the orchestrator over one wire protocol: registration/hello, capability updates, assignments, server→controller run-event streams, control (pause/resume/kill), heartbeats, and lease renewals (ARCHITECTURE §5.3). The transport had two live candidates — WebSocket + JSON-RPC 2.0 vs gRPC — and the wire protocol decision also settles ADR 0016's deferred crypto mechanism. Requirements carried in: mandatory encryption + mutual authentication, no plaintext mode, inspectable traffic for development and spectating, and proxy/NAT friendliness for WAN pairing.

## Decision

1. **Transport: WebSocket (wss).** Messages are **JSON-RPC 2.0** — requests, responses, and notifications — with serde types defined once in `crosstrees-protocol` as the single source of truth. Implementation: `tokio-tungstenite` + `serde_json`; no protobuf, no codegen step in the toolchain.
2. **Message mapping.** Assignments/controls/heartbeats/leases are RPC calls; the run-event stream (server→controller) and capability updates are notifications. Payload size limits and stream backpressure are protocol-level concerns, specified with the Phase 3 implementation.
3. **Security mechanism (settles ADR 0016):** TLS via `rustls` for encryption, plus an **application-layer mutual authentication handshake**: each side proves possession of its pairing-established node identity keypair via challenge-response signing. The controller's identity allowlist *is* the revocation mechanism — unpairing removes the identity; authentication then fails by construction. No plaintext mode exists at any layer.
4. **Versioning:** the `hello` exchange negotiates protocol version; evolution is additive (new methods/fields), never breaking within a deployed fleet.
5. **Text over binary is deliberate:** JSON is inspectable during development, spectating, and debugging — the fleet's traffic is control-plane cadence plus event text, which WebSocket+JSON handles comfortably. Binary framing is a non-goal unless Phase 3 telemetry proves it necessary.

## Rationale (vs gRPC)

- gRPC's typed contracts duplicate what `crosstrees-protocol` serde types already provide (one source of truth either way), at the cost of a protobuf toolchain in the dependency inventory.
- WSS traverses corporate proxies and NAT comfortably — decisive for the manual WAN pairing story (Q3).
- Inspectability matches the product's own thesis: the operator sees everything, including the wire.

## Consequences

- `tokio-tungstenite`, `serde_json`, and `rustls` enter the dependency inventory as security-relevant Phase 3 dependencies.
- The identity allowlist becomes part of the node registry in the store (pairing/unpairing events are audit-logged, per ADR 0016).
- If TLS+app-auth ever proves insufficient (e.g. pinning pain on WAN), a Noise-pattern transport is a contained swap inside `crosstrees-fleet` — the message contract in `crosstrees-protocol` does not change.

## Alternatives considered

- **gRPC (tonic + protobuf)** — strong typed streaming, but proxy-hostile by default, adds codegen, and its contracts duplicate our protocol types. Rejected for v1.
- **Noise-pattern transport (e.g. Snow) instead of TLS+app-auth** — elegant single-stack crypto, but a second crypto stack to audit and fewer batteries for proxy traversal; kept as the documented fallback (Decision, Consequences).
- **Raw TCP with custom framing** — maximum control, zero gained: WebSocket already solves framing over a transport that firewalls understand. Rejected.