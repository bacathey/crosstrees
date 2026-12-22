# 15. Local-first worker posture; cloud providers supported with identity/KYC handling

- **Status:** Accepted
- **Date:** 2026-12-21
- **Deciders:** Brad

## Context

The operator has set the posture explicitly: Crosstrees is a **local AI-first solution** — worker agents run on local engines by default. Cloud-based providers must still be fully supported, including all of the token/identity machinery that comes with them, and the **KYC reality**: cloud providers verify who the account holder is, and that is a fact of life the product must design around rather than pretend away.

## Decision

1. **Local-first is the default posture.** Workers execute on local engines (Ollama, llama.cpp server, LM Studio-style OpenAI-compatible endpoints) unless policy says otherwise. Default dispatch policies prefer locality; sensitive work stays on trusted nodes (policy firewall, ARCHITECTURE §8).
2. **Cloud providers are first-class, not second-class.** Full support for cloud providers as `ModelProvider`s and cloud nodes. Local-first is a *preference*, never a straitjacket: the adversarial cross-model review policy (ADR 0006) may legitimately require a cloud model, and per-work-order policy can mandate cloud execution. Cloud egress is always an explicit, logged policy outcome.
3. **Crosstrees does not broker accounts or perform KYC.** Provider accounts belong to the operator. What Crosstrees owns:
   - **Credential management** — API keys/tokens in the OS keychain, never in the store (ARCHITECTURE §8).
   - **Account identity labeling** — every provider configuration is labeled with the account/identity it belongs to, so dispatch audit and cost attribution can answer "which account paid for this run?"
   - **Token health** — expiry, rate-limit, and credit/billing failures surface as run blockers or budget halts, never as silent retries.
   - **Per-provider onboarding documentation** — what an account requires, including where KYC/identity verification applies, linked from provider setup in the UI.
4. **KYC is the operator's responsibility, documented honestly.** The app never attempts to automate around provider identity verification; setup docs state plainly which providers require verified accounts and what that involves.

## Consequences

- The provider registry must model **account identity per configuration** (not just endpoint+key), and budgets/cost tracking key on account.
- The dependency inventory records provider SDKs and account prerequisites as host connections per phase.
- Telemetry fidelity and capability advertising are unaffected — locality is a routing signal, not a capability gap.

## Alternatives considered

- **Local-only, no cloud** — contradicts the cross-model adversarial review requirement and most operators' existing provider accounts; rejected.
- **Crosstrees-operated provider proxy (billing/identity brokering)** — would make us a cloud service with its own KYC and compliance surface; explicitly out of scope per the local-first posture (ADR/ARCHITECTURE §8: no Crosstrees-operated cloud in v1).