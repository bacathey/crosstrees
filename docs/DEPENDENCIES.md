# Crosstrees — Dependency & Tooling Inventory

Status: Seed v0.1 · **Phase 0 gate artifact** (ROADMAP: this inventory must exist, cover every phase, and be reviewed before the skeleton is considered done).

Purpose: record every tool, library, framework, host connection, and security prerequisite required to build and run Crosstrees, organized so the orchestrator and operator can review them at each phase gate. Items marked **TBD** are pending grilling-phase decisions (see PLAN.md §8) and must be resolved before the phase that needs them begins.

Format note: **ratified (operator decision, grilling Round 1 Q8, 2026-12-21)** — markdown registry for v1; when skeleton CI exists, add a check that pinned versions here match `Cargo.toml`/lockfiles, dogfooding Crosstrees's own pipeline on that work. *(CI deferred per operator directive 2026-12-21 — the version-match check is deferred with it; pins below were recorded manually at skeleton closeout.)*

## 1. Toolchain (all phases)

| Item | Version/pin | Required by | Notes |
|---|---|---|---|
| Rust (stable) | 1.100.1 | All | Pinned in `rust-toolchain.toml` |
| Cargo workspace | — | All | Crates per ARCHITECTURE §2 |
| Node.js + pnpm | Node 22.24.0 (host, user-local at `~/.local/node-v22.24.0-linux-x64`) · pnpm 9.15.9 | Phase 0 | React frontend chosen (ADR 0019); pnpm installed at user level (`~/.npm-global`); Node upgraded from 18.19.1 on 2026-12-25 to unlock Vite 8 (`>=22.12`) |
| Tauri CLI v2 | 2.13.1 | Phase 0 | `@tauri-apps/cli` devDependency in `crates/crosstrees-shell` (no global install) |
| CI (host TBD) | — | Deferred | Operator directive 2026-12-21: no GitHub Actions for skeleton; Linux-only local build gate (`scripts/verify.sh`); revisit when CI is introduced |
| Test runner | `cargo test --workspace` + `vitest` (skeleton) | Phase 0+ | Decision at skeleton: plain cargo test for Phase 0; introduce `cargo nextest` + coverage (`cargo-llvm-cov`) with Phase 1 test fleshing-out. Coverage is a derived metric, not the gate (ADR 0017) |
| Boundary-enforcement lint | in-repo `scripts/check_boundaries.py` (+ self-tests) | Phase 0 | Decision at skeleton (SKELETON.md): workspace dep-direction check over `cargo-deny` bans; run by `scripts/verify.sh`; violation fails the gate like a test failure (ADR 0018) |

## 2. Core libraries (by phase)

| Crate/library | Purpose | Phase | Status |
|---|---|---|---|
| `tauri` 2.13.1 | Desktop shell | 0 | Confirmed (ADR 0001); landed |
| `sqlx` 0.9.1 (SQLite) | Store + migrations | 0 | **Settled at skeleton: sqlx chosen over diesel** (SKELETON.md); ADR 0003; landed. 0.9 (2026-12-25 dep refresh) requires `SqlSafeStr` for dynamic SQL: the store's constant-fragment queries pass an explicit `AssertSqlSafe` audit point |
| `tokio` 1.55.0 | Async runtime, supervision tasks | 0–1 | Harness process watchdogs ride on this |
| `serde` 1.0.230 / `serde_json` | Wire + store serialization | 0 | All phases |
| `thiserror` 2.0.24 | Error types | 0 | Landed with store |
| `tokio-tungstenite` 0.30 + `serde_json` | Peer/cloud transport (WebSocket + JSON-RPC 2.0) | 3 | Confirmed (ADR 0020) |
| `rustls` 0.23 + `tokio-rustls` 0.26 (ring provider) + `rustls-pki-types` + `rustls-webpki` + `rcgen` 0.14 | TLS for fleet transport (ADR 0016/0020) | 3 | Landed 2026-12-24 (`crosstrees-fleet::tls`): identity-bound self-signed certificates — the cert SPKI is derivable from the node id, so clients pin the pairing-allowlist identity (TLS 1.3 only). ring provider matches reqwest's rustls use (reqwest 0.13 builds `rustls-no-provider`; `crosstrees-harness::tls` installs ring as the process default). Note: rustls ≥ 0.23.48 deprecates ring for lack of post-quantum key agreement — a stack-wide move to aws-lc-rs is a tracked future effort; app-layer challenge-response remains the trust anchor |
| `ed25519-dalek` 3.0 + `getrandom` 0.4 (+ `sha2` 0.11) | Node identity keys + handshake nonces (ADR 0016) — **security-critical** | 3 | Landed 2026-12-23: identity = Ed25519 keypair, node id = hex public key, session proof = signature over controller nonce; `sha2` backs the eyeball-comparison pairing code (digest only, not a secret). Bumped to current majors 2026-12-25 (dep refresh): API surface used here unchanged |
| (executor crates) `crosstrees-agents-cli` | External CLI agent executor (Claude Code, Codex, …) | 3 | Landed 2026-12-24; **no new external crates** — child-process spawn over the existing `tokio` workspace dep; honest telemetry fidelity (transcript tee, exit status; no token accounting) per ADR 0021 |
| `crosstrees-mcp` | External MCP exposure (read-only stdio server) | 4 | Landed 2026-12-24; **no new external crates** — hand-rolled JSON-RPC 2.0 over stdio (ADR 0020 posture) on `tokio` (`io-std` feature) + `serde_json`; depends only on `crosstrees-store` (GUI-free boundary) |
| `reqwest` 0.13 | Provider HTTP APIs | 1 | Cloud providers + local OpenAI-compatible endpoints. 0.13 (2026-12-25 dep refresh): TLS via `rustls-no-provider` + platform verifier roots; ring installed as process default by `crosstrees-harness::tls::ensure_ring_provider()` before any client is built |
| `rustls-native-certs` 0.8 | System trust-store roots for the email channel's STARTTLS verification (ADR 0032) | 2 | Landed 2026-12-31: promoted to a direct `crosstrees-shell` dependency — already in the lock graph via reqwest's platform-verifier path, so **zero new compilation units**. The SMTP client verifies relay certificates against the OS trust store, fail-closed |
| Provider SDKs (Anthropic, OpenAI, …) | First adapters | 1 | Or hand-rolled over `reqwest`; decide at Phase 1 kickoff |
| `mdns-sd` 0.23.1 | LAN peer discovery | 3 | Settled 2026-12-23: nodes advertise, controller browses (`crosstrees-fleet::discovery`). Security note: discovery is a pairing **hint** only — trust still rides the Ed25519 challenge-response (ADR 0016); unpaired discovered nodes cannot open sessions. Degrades to manual pairing when multicast is unavailable |
| Git tooling | Worktree/branch management for runs; local PR merges (ADR 0023) | 1 | Decided: shell out to host `git` — more honest for worktree semantics. Local PR merges use git plumbing (`merge-tree --write-tree` + `commit-tree` + `update-ref`): no new library dependency, but requires host git ≥ 2.38 |
| OS keychain access | API-key storage (ADR 0015) | 1 | `keyring` crate (candidate) |
| `tauri-plugin-notification` 2 + `@tauri-apps/plugin-notification` 2 | Desktop delivery channel for the notification log (ROADMAP backlog: desktop notifications first) | 2 | Landed 2026-12-24: OS notifications for newly-raised events; baseline on startup (no flood), operator toggle, degrades silently when no notification server — the in-app bell remains the source of truth |
| React 19.3 + TypeScript 7.1 (strict), Vite 8.4 + Vitest 5.1 | Board/diff/spectate/observability UI | 0 | Confirmed (ADR 0019); landed. Bumped 2026-12-25 (dep refresh + Node 22 host upgrade); full frontend stack now on current majors |
| Vite 8.4 | Webview bundling | 0 | Confirmed + ratified (Q10); landed. 2026-12-25: 6.4 → 8.4 after upgrading the host to Node 22.24.0 (Vite 8 requires Node ≥ 22.12); @vitejs/plugin-react 6 alongside |
| Vitest 5.1 + React Testing Library 16 + jsdom 31 | Frontend tests | 0 | Confirmed + ratified (Q10); landed. 2026-12-25: vitest 3.2 → 5.1, jsdom 26 → 31 on the Node 22 host; also resolves the `@testing-library/jest-dom` peer warning (wanted vitest >=5 <6) |
| recharts | Delivery observability charts (ADR 0012) | 2 | Confirmed + ratified (Q10) for v1; visx if a specific widget demands it |

## 3. Host connections (external dependencies at runtime)

| Connection | Direction | Auth | Phase | Notes |
|---|---|---|---|---|
| Cloud provider APIs (Anthropic, OpenAI, …) | outbound HTTPS | Operator's API keys (keychain), account-labeled configs (ADR 0015) | 1 | KYC/account verification is the operator's responsibility; documented per provider |
| Local engine endpoints (Ollama, llama.cpp server, LM Studio) | outbound HTTP (localhost/LAN) | Local, usually none | 1 | Local-first default posture (ADR 0015); engines are detected and — when crosstrees starts them — spawned from engine binaries the operator installed (`ollama`, `llama-server`, `lms`; ADR 0029) |
| Engine release feeds (GitHub: `ollama/ollama`, `ggml-org/llama.cpp`) | outbound HTTPS | None (rate-limit-safe redirect resolution, API fallback) | 4 | Advisory update checks only; crosstrees never installs updates (ADR 0029) |
| Hugging Face Hub API (`huggingface.co/api`) | outbound HTTPS | None (public search/metadata) | 1 | Model discovery in the local model picker; backend-routed (`hf_search_models`/`hf_model_files`), no webview calls, no auth for public repos |
| Peer Crosstrees nodes | bidirectional, encrypted + mutually authenticated (ADR 0016) | Pairing-established node identities | 3 | No plaintext mode; revocable identities |
| SMTP relays (local postfix/msmtp or remote service) | outbound (loopback or TLS-verified) | Optional AUTH PLAIN credentials (`settings` table) | 2 | Email notification channel (ADR 0032): STARTTLS always verified against the system trust store; plaintext refused off loopback; hand-rolled client over `tokio::io` + `tokio-rustls` — no SMTP crate |
| Git hosts (GitHub, etc.) | outbound HTTPS | Operator credentials / `gh` CLI | deferred | v1 landing is local PRs (ADR 0023, operator directive): no forge integration. Ref watching (triggers) uses local git only |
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

## Phase 0 closeout record (2026-12-21)

- Items 1–3: **met** — skeleton landed; pins recorded above; Phase 0 TBDs resolved (sqlx over diesel; in-repo boundary check; cargo test for skeleton with nextest/coverage deferred to Phase 1; CI deferred by operator directive).
- Gate run: `scripts/verify.sh` — **PASSED** (fmt, clippy `-D warnings`, workspace build + tests, boundary check + self-tests, frontend build + Vitest) on Linux.
- Item 4: orchestrator review pass recorded; **operator sign-off granted 2026-12-22** — Phase 0 closed.