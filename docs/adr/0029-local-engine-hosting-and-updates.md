# 29. Local engine hosting, selection, and update awareness

- **Status:** Accepted (operator directive, 2026-12-26)
- **Date:** 2026-12-26
- **Deciders:** Brad

## Context

Crosstrees has always planned to host local models: the orchestrator settings
keep a `model_path` "for display and for future local hosting", and the setup
UI tells the operator "crosstrees will host it". In reality nothing is hosted —
local model selection only saves a GGUF path while every surface hardcodes
`http://localhost:11434/v1` (Ollama's port). The operator must independently
install and run an inference engine, which contradicts the promise and breaks
for anyone without Ollama.

The operator directive: *investigate being able to choose between Ollama and
llama.cpp, integrate llama.cpp, look at embedding others (LM Studio, Unsloth),
be smart about which engine a model runs under, and keep runners up to date —
web-query for updates and give the operator a surface to choose to take them
(probably a settings page, which can also display the available engine
options).*

Engine landscape (from research, 2026-12):

- **Ollama** — `ollama serve` on 11434, OpenAI-compatible `/v1`; models are
  managed by name (`ollama pull`), not by file; `/api/tags` lists them.
- **llama.cpp** — `llama-server -m model.gguf`, OpenAI-compatible `/v1` *and*
  Anthropic-compatible `/v1/messages`; `GET /health` for readiness;
  `--alias` sets the model name the API reports. The upstream default port
  changed between builds (8080 → 9931), so the port is always passed
  explicitly.
- **LM Studio** — `lms server start` on 1234, OpenAI-compatible; JIT loading
  can make all downloaded models appear on `/v1/models`.
- **Unsloth** — primarily a fine-tuning library / desktop app; its `run`
  command can start a llama-server-based API. Treated here as a *custom
  endpoint*, not a first-class engine.
- vLLM and anything else OpenAI-compatible — covered by the *custom endpoint*
  option.

All engines speak OpenAI-compatible HTTP, so the provider layer needs no
changes: only the base URL differs, and the existing endpoint probe already
auto-detects the harness dialect.

## Decision

### Engine registry (`crosstrees-harness::engine`)

An `EngineKind` — `Ollama | LlamaCpp | LmStudio | Custom` — carries its
binary name, default port, and OpenAI-compatible base URL. The registry
provides three detection layers:

1. **Installed** — locate each binary on `PATH` and read `--version`
   (a version string is kept for the update surface).
2. **Running** — probe each engine's port with `GET /v1/models`; an
   engine-specific hint (Ollama `/api/tags`, llama-server `/health`) is used
   only for richer detail, not for detection.
3. **Model → engine mapping (smart)** — given a model name, ask each running
   engine whether it serves that name; first match wins. A bare GGUF path
   implies llama.cpp (llama.cpp serves files directly); Ollama models are
   name-managed, so a GGUF file with no matching Ollama model yields guidance
   ("import into Ollama or choose llama.cpp") rather than silent failure.
   v1 does **not** auto-import GGUFs into Ollama via Modelfile.

### Lifecycle

Engine processes are spawned through the existing `supervise` machinery
(spawn, health watchdog, bounded restart, clean shutdown — the Unsloth
backend-watchdog pattern):

- Ollama: `ollama serve`.
- llama.cpp: `llama-server --model <gguf> --host 127.0.0.1 --port <port>
  --alias <file-stem> --no-webui`. The alias makes the API-reported model
  name equal the file stem — the name crosstrees stores for local models.
- LM Studio: `lms server start`; crosstrees does not manage model loads
  inside LM Studio (JIT loading or the operator's LM Studio app handles it).
- Custom: no lifecycle — an endpoint is an endpoint.

**Port policy.** Crosstrees owns a fixed default llama.cpp port (**8931**)
and always passes `--port` explicitly, since the upstream default is not
stable across builds. Ollama keeps 11434; LM Studio keeps 1234.

**Start policy.** Engines that are already running are detected and used as
is; crosstrees only spawns what is not running, and only on the operator's
explicit Start (the setup step offers Start; Test probes without starting).
Engines crosstrees started are stopped by crosstrees; an engine the operator
started themselves is left alone.

**Auto-load for the coordinator.** One exception to the explicit-start rule:
before a coordinator directive runs (project grilling, work-plan build-out,
steering — from the UI or over Telegram), if the orchestrator's endpoint is a
first-class engine on a dead conventional loopback port (Ollama 11434,
llama.cpp 8931, LM Studio 1234), crosstrees starts that engine through the
shared engine manager and waits for it to answer. Cloud providers, custom
local ports and already-running engines are never touched. Engines auto-started
this way are supervised and stopped like any other crosstrees-started engine.

### Update awareness

For each first-class engine, crosstrees web-queries the upstream release
feed (GitHub's releases API for Ollama and llama.cpp) and compares the latest
version tag with the installed version. LM Studio updates through its own
application, so it reports "update through LM Studio" rather than a check.
The comparison is conservative: when either version cannot be parsed, the
surface reports "unknown" instead of guessing. **Crosstrees never installs
updates itself** — the operator's surface (the Engines settings panel) shows
availability and links/instructions to take the update.

Two feed lessons taken from Unsloth Studio's prebuilt machinery (studied
2026-12; `studio/prebuilt_core.py`):

1. **Rate-limit avoidance** — resolve "latest" via the
   `github.com/<repo>/releases/latest` redirect target rather than
   `api.github.com`, falling back to the API only when the redirect does not
   resolve. The unauthenticated API is limited to 60 requests/hour; the
   redirect is not.
2. **Validated-fork feeds** — Unsloth publishes engine binaries from its own
   fork (`unslothai/llama.cpp`: prebuilt bundles pinned to *validated*
   upstream tags, with sha256 manifests), and prefers those over bleeding-edge
   upstream releases. Crosstrees v1 checks upstream feeds only, but the
   Engines surface records that a llama.cpp engine may alternatively be
   updated from a validated prebuilt feed; adopting one as the default source
   is a future decision, not an implicit one.

### UI surfaces

- **Model setup steps** replace the hardcoded 11434 with the engine choice:
  detected engines first (installed/running badges, models served), custom
  endpoint last. The chosen engine's base URL is what gets saved.
- **Engines settings panel** (reachable from the sidebar): one row per engine
  — installed version, running state, port/base URL, models served, update
  availability. This is also where the available engine options are displayed.

## Consequences

- The "crosstrees will host it" promise becomes true for llama.cpp (files)
  and Ollama (daemon lifecycle); LM Studio gets lifecycle without model
  management; anything else remains a custom endpoint.
- The provider layer is untouched; engines differ only by base URL and, for
  lifecycle, by spawn arguments.
- Update checking adds one outbound request per checked engine, only when the
  operator opens the surface or explicitly refreshes. It is advisory and
  fails soft (no network → "unknown").
- Unsloth is intentionally not a first-class engine: its runner overlaps
  llama.cpp (its "own versions" of engines are validated prebuilt bundles of
  upstream forks, e.g. `unslothai/llama.cpp`), and the custom endpoint option
  covers it today.
- **Harmony considered, not adopted.** OpenAI's Harmony library (what LM
  Studio ships as an updatable runtime "Framework") formats gpt-oss prompts
  and parses its channel-separated responses (`final`/`analysis`/
  `commentary`). Crosstrees talks to engines over OpenAI-compatible
  `/v1/chat/completions`, where llama.cpp, Ollama and LM Studio apply Harmony
  internally — so Crosstrees' chat surfaces never need to render or parse the
  format. It would only become relevant if crosstrees grew a native gpt-oss
  backend that consumed raw token streams.