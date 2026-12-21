# 1. Tauri v2 as the desktop shell

- **Status:** Accepted
- **Date:** 2026-12-21
- **Deciders:** Brad

## Context

Crosstrees is a desktop control plane for Windows/macOS/Linux. The reference project (Unsloth Studio) proves the Tauri v2 pattern works for AI desktop apps: native shell, webview UI, supervised child processes, local auth between webview and core. The developer's stated constraint is Rust/Tauri.

## Decision

We will build the desktop app on **Tauri v2**, with the Rust core (`crosstrees-core` and friends) free of Tauri dependencies so the control plane can run headless.

## Consequences

- Webview-based UI: smaller binaries than Electron; platform inconsistencies (webview engines) must be tested, especially Linux.
- Keeping core Tauri-free costs a little discipline but enables headless peer nodes with the same crates (required for the distributed-agent pillar).

## Alternatives considered

- **Electron** — heavier, JS-only backend; loses the Rust-core benefit.
- **Native UI (egui/Slint)** — much slower path to rich board/diff/transcript UX.
- **Wails (Go)** — off the stated Rust stack.