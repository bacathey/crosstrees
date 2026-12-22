# Crosstrees — Skeleton Build-Out Plan (Phase 0)

Status: Ratified 2026-12-21 · Owner: operator + orchestrator
Tracks execution of the ROADMAP **Phase 0** items; ROADMAP checkboxes remain the source of truth for completion status.

Standing work agreements (operator directive, 2026-12-21):

- **Commit and push to GitHub frequently** — after each meaningful step, not batched at phase end.

Ratified skeleton decisions:

- **Store: `sqlx`** (SQLite, async-native, built-in migrations) — settles the `sqlx` vs `diesel` open item in ARCHITECTURE §6 / DEPENDENCIES §2.
- **Boundary enforcement: in-repo dependency-direction check** — a small workspace check (test/script parsing workspace `Cargo.toml`s) enforcing the ADR 0018 dependency rule; preferred over `cargo-deny` bans for clearer errors and no external config drift. Settles the DEPENDENCIES §1 tooling TBD.
- **Toolchain pins (at skeleton):** Rust stable via `rust-toolchain.toml` (host: 1.100.x); Node.js ≥ 18 LTS (host: 18.19; recommend 20/22 LTS in CI); pnpm 9; Tauri CLI 2.x (workspace dev-dependency, not global install); Vite + React + TypeScript strict (ADR 0019); Vitest + React Testing Library (Q10).

## Build order

### Step 1 — Decisions settled ✅
The three decisions above. Record outcomes back into DEPENDENCIES.md.

### Step 2 — Workspace scaffold ✅ (done 2026-12-21)
- Cargo workspace with the seven crates from ARCHITECTURE §2: `crosstrees-shell`, `crosstrees-core`, `crosstrees-harness`, `crosstrees-fleet`, `crosstrees-protocol`, `crosstrees-store`, `crosstrees-node`. Stub `lib.rs`/`main.rs` only — no logic yet.
- Shared workspace dependencies in the root `Cargo.toml`; one-line crate doc comments stating each crate's job.
- `LICENSE` — Apache-2.0 (ADR 0022); promised to land with the skeleton.
- `rust-toolchain.toml` pin.

### Step 3 — Tauri v2 shell boots ✅ (done 2026-12-21; window verified on Linux)
- `crosstrees-shell` hosts the window; only crate allowed to depend on Tauri (ADR 0002/0018).
- Frontend scaffold: Vite + React + TypeScript (strict); empty placeholder page.
- Verify `cargo tauri dev` opens a window (Linux host first).

### Step 4 — Store schema v1 + migrations ✅ (done 2026-12-21; 5 tests green)
- `crosstrees-store` with `sqlx` migrations creating the ARCHITECTURE §6 tables: `projects`, `work_orders`, `plans`, `plan_revisions`, `runs`, `run_events`, `checkpoints`, `nodes`, `capabilities`, `leases`, `audit_log`, `settings`, `budgets`.
- Migration tooling wired; test proves fresh-migrate → query round-trip.

### Step 5 — CI + gates ✅ (done 2026-12-21; `scripts/verify.sh` = the gate, GATE PASSED)
- **No GitHub Actions** (operator directive, 2026-12-21): a Linux build is sufficient for now; Windows/macOS coverage deferred. Gate = local verification on Linux: `cargo build`, `cargo nextest`, frontend build + Vitest.
- Boundary check (ADR 0018) as a scripted check run locally (and wired to run in CI once CI exists); violation fails like a test failure.
- DEPENDENCIES.md version check: pinned inventory versions match `Cargo.toml`/lockfiles (grilling Q8).

### Step 6 — Phase 0 gate closeout ✅ (closed 2026-12-22; operator sign-off granted)
- Fill every "TBD at skeleton" in DEPENDENCIES.md with actual pins.
- Update ROADMAP Phase 0 checkboxes; record reviewer sign-off per DEPENDENCIES §5.

## Exit criteria (ROADMAP Phase 0)

- `cargo build` produces a windowed app (Linux verified now; Windows/macOS deferred per operator directive — ROADMAP exit criterion revisited when CI exists).
- Schema migrates cleanly from scratch.
- Dependency inventory exists, covers every roadmap phase, no unresolved TBDs for Phase 0, reviewed.
- Skeleton verifies blocker-free before feature fleshing-out begins (orchestrator-driven Kanban workflow thereafter).

## Reference source (operator note, 2026-12-21)

- Unsloth Studio source is available locally at `/home/brad/source/unsloth-main` for pattern review when building the agent/model harness (Phase 1; ARCHITECTURE §3).

## Environment notes (host, 2026-12-21)

- Installed: Rust 1.100.1, Node 18.19.1, git 2.43.
- Missing: pnpm (install via corepack), `cargo-tauri` (workspace dev-dependency — avoids global install), sqlite3 CLI (not required; `sqlx` is a library).