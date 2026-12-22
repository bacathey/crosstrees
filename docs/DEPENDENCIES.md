# Crosstrees — Dependency & Tooling Inventory

Status: Seed v0.1 · **Phase 0 gate artifact** (ROADMAP: this inventory must exist, cover every phase, and be reviewed before the skeleton is considered done).

Purpose: record every tool, library, framework, host connection, and security prerequisite required to build and run Crosstrees, organized so the orchestrator and operator can review them at each phase gate. Items marked **TBD** are pending grilling-phase decisions (see PLAN.md §8) and must be resolved before the phase that needs them begins.

Format note: **ratified (operator decision, grilling Round 1 Q8, 2026-12-21)** — markdown registry for v1; when skeleton CI exists, add a check that pinned versions here match `Cargo.toml`/lockfiles, dogfooding Crosstrees's own pipeline on that work.

## 1. Toolchain (all phases)

| Item | Version/pin | Required by | Notes |
|---|---|---|---|
| Rust (stable) | TBD at skeleton | All | Workspace toolchain; pin via `rust-toolchain.toml` |
| Cargo workspace | — | All | Crates per ARCHITECTURE §2 |
| Node.js + pnpm | TBD at skeleton | Phase 0 | Confirmed: React frontend chosen (ADR 0019) |
| Tauri CLI v2 | 2.x | Phase 0 | App scaffolding, bundling |
| CI (host TBD) | — | Deferred | Operator directive 2026-12-21: no GitHub Actions for skeleton; Linux-only local build gate; revisit when CI is introduced |
| Test runner: `cargo nextest` + coverage (`cargo-llvm-cov` or `tarpaulin`) | TBD | Phase 0+ | Tests required for features (ADR 0017); coverage is a derived metric, not the gate |
| Boundary-enforcement lint (`cargo-deny` or workspace dep-direction check) | TBD | Phase 0 | Enforces clean-architecture crate boundaries (ADR 0018); violation fails CI |

## 2. Core libraries (by phase)

| Crate/library | Purpose | Phase | Status |
|---|---|---|---|
| `tauri` v2 | Desktop shell | 0 | Confirmed (ADR 0001) |
| `sqlx` (SQLite) | Store + migrations | 0 | Confirmed (ADR 0003); alternative `diesel` — settle at skeleton |
| `tokio` | Async runtime, supervision tasks | 0–1 | Harness process watchdogs ride on this |
| `serde` / `serde_json` | Wire + store serialization | 0 | All phases |
| `tokio-tungstenite` + `serde_json` | Peer/cloud transport (WebSocket + JSON-RPC 2.0) | 3 | Confirmed (ADR 0020) |
| `rustls` | TLS for fleet transport (ADR 0016/0020) | 3 | Confirmed + ratified (Q9); app-layer challenge-response on node identity keys |
| `reqwest` | Provider HTTP APIs | 1 | Cloud providers + local OpenAI-compatible endpoints |
| Provider SDKs (Anthropic, OpenAI, …) | First adapters | 1 | Or hand-rolled over `reqwest`; decide at Phase 1 kickoff |
| mDNS discovery lib | LAN peer discovery | 3 | e.g. `mdns-sd`; candidate, verify at Phase 3 |
| Git tooling | Worktree/branch management for runs | 1 | `git2` (libgit2) vs shelling out to `git`; decide at Phase 1 — shelling out is more honest for worktree semantics |
| OS keychain access | API-key storage (ADR 0015) | 1 | `keyring` crate (candidate) |
| React + TypeScript (strict) | Board/diff/spectate/observability UI | 0 | Confirmed (ADR 0019) |
| Vite | Webview bundling | 0 | Confirmed + ratified (Q10); Tauri-standard choice |
| Vitest + React Testing Library | Frontend tests | 0 | Confirmed + ratified (Q10); tests required for features (ADR 0017) |
| recharts | Delivery observability charts (ADR 0012) | 2 | Confirmed + ratified (Q10) for v1; visx if a specific widget demands it |

## 3. Host connections (external dependencies at runtime)

| Connection | Direction | Auth | Phase | Notes |
|---|---|---|---|---|
| Cloud provider APIs (Anthropic, OpenAI, …) | outbound HTTPS | Operator's API keys (keychain), account-labeled configs (ADR 0015) | 1 | KYC/account verification is the operator's responsibility; documented per provider |
| Local engine endpoints (Ollama, llama.cpp server, LM Studio) | outbound HTTP (localhost/LAN) | Local, usually none | 1 | Local-first default posture (ADR 0015) |
| Peer Crosstrees nodes | bidirectional, encrypted + mutually authenticated (ADR 0016) | Pairing-established node identities | 3 | No plaintext mode; revocable identities |
| Git hosts (GitHub, etc.) | outbound HTTPS | Operator credentials / `gh` CLI | 1–2 | PR creation, ref watching (triggers) |
| Provider agent APIs (cloud nodes) | outbound HTTPS | Provider-specific | 4 | Cloud-node adapter |

## 4. Security prerequisites

- OS keychain for all secrets — never in SQLite (ARCHITECTURE §8).
- Mandatory encrypted + mutually authenticated fleet transport; mechanism TBD with Q1, requirement fixed (ADR 0016).
- Policy firewall rules (sensitive paths) enforced before payloads leave trusted nodes (Phase 4; design in Phase 2).
- Signing/notarization for distribution: Apple Developer ID, Windows signing cert, Linux packaging (Phase 4).
- Adversarial review requires ≥2 dissimilar model sources reachable (ADR 0006/0017) — at minimum one cloud provider account even in a local-first install.

## 5. Per-phase gate checklist

Each phase may not close until:

1. Every library it introduced is listed above with a pinned version.
2. Every host connection it uses is listed with auth method.
3. No **TBD** remains that the phase depended on.
4. Reviewer sign-off recorded (per ADR 0017's review discipline — dogfooding begins with the skeleton phase itself).