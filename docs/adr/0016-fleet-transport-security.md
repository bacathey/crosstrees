# 16. Fleet transport security is mandatory

- **Status:** Accepted (mechanism settled with the wire-protocol decision)
- **Date:** 2026-12-21
- **Deciders:** Brad

## Context

Linking multiple Crosstrees instances to participate in project work is a **main feature**, not an accessory: peer nodes accept work-order assignments, stream run events (including reasoning/thinking content), execute commands in managed workspaces, and hold repository access. That channel carries code, secrets-adjacent context, and operator directives. Unauthenticated or unencrypted peer traffic is therefore not a deployment option — it is a design dead end.

## Decision

1. **No plaintext mode exists.** Every peer/cloud channel is encrypted and mutually authenticated. There is no "trusted LAN" exemption, no debug bypass, and no configuration that degrades to anonymous nodes.
2. **Pairing establishes cryptographic identity.** The pairing handshake (LAN code or WAN token, ADR/ARCHITECTURE §5.2) establishes long-lived **node identity keys**; the fleet's trust anchor is the pairing event, and identities are revocable (a departed node is unpaired, not just disconnected).
3. **Authenticated, audited sessions.** All messages — assignment, run-event stream, control (pause/kill), heartbeat, lease — are authenticated per session; control messages from unauthenticated peers are impossible by construction. Pairing, unpairing, and rejected connection attempts are logged.
4. **WAN carries the same guarantees.** Manual endpoint/token pairing over WAN uses the same encryption and mutual authentication as LAN; tokens are short-lived, single-purpose (pairing vs. session), and revocable.
5. **Mechanism is protocol-dependent, requirement is not.** The concrete mechanism (e.g. Noise-style authenticated encryption bootstrapped from pairing secrets, or mutual TLS with pairing-issued certificates) is settled together with the wire-protocol decision — the requirement stands regardless of which mechanism wins.

## Consequences

- Pairing UX must surface identity/fingerprint material so the operator can verify out-of-band trust on WAN (the typed code already does this on LAN).
- The dependency inventory records the crypto/transport libraries as security-critical dependencies per phase.
- Cloud-node adapters inherit the bar on their side of the wire: provider API traffic is TLS-authenticated, and provider credentials follow ADR 0015 (keychain, account-labeled).

## Alternatives considered

- **TLS-only without mutual authentication** — encrypts but doesn't prove the peer; any process on the network could present a valid TLS endpoint. Rejected: fleet membership must be proven, not assumed.
- **Optional security ("LAN is trusted")** — the classic path to a breached dev fleet; office networks are not a trust boundary. Rejected.
- **Defer security to Phase 3** — the protocol types in `crosstrees-protocol` are designed once; retrofitting mutual auth onto wire types and the store's node registry is exactly the mid-project rewrite the grilling phase exists to prevent.