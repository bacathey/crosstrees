//! Scheduler + dispatch policies (ARCHITECTURE §4): consume the ready-queue,
//! apply dispatch policies, and record *why* each decision fired. Pure
//! functions over snapshots; the caller wires store reads/writes and appends
//! the provenance to the dispatch log (`audit_log`).

use serde::{Deserialize, Serialize};

/// A worker's capability profile: advertised skills, demonstrated strengths,
/// and cost. In v1 "workers" are the local model/provider installations;
/// fleet nodes join the same shape in Phase 3.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkerProfile {
    /// Row id.
    pub id: i64,
    /// Display name (e.g. a model id).
    pub name: String,
    /// Advertised capabilities (e.g. "rust", "testing", "docs").
    pub capabilities: Vec<String>,
    /// Demonstrated strengths — capabilities with a track record.
    pub strengths: Vec<String>,
    /// Cost per million tokens, when the worker is a metered model.
    pub cost_per_mtok: Option<f64>,
    /// Resource supply (ADR 0010): class → amount this worker provides.
    pub resources: Vec<(String, f64)>,
    /// Disabled workers are never picked.
    pub enabled: bool,
}

/// Parse a resource blob (ADR 0010): a JSON object mapping class to amount,
/// e.g. `{"gpu": 1}`. Invalid or non-object input degrades to empty.
pub fn parse_resource_map(blob: &str) -> Vec<(String, f64)> {
    let v: serde_json::Value = match serde_json::from_str(blob) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    match v.as_object() {
        Some(obj) => obj
            .iter()
            .filter_map(|(k, val)| val.as_f64().map(|n| (k.clone(), n)))
            .collect(),
        None => Vec::new(),
    }
}

/// Does `supply` cover every requested `(class, amount)` pair?
pub fn resources_satisfied(requested: &[(String, f64)], supply: &[(String, f64)]) -> bool {
    requested.iter().all(|(class, amount)| {
        supply
            .iter()
            .any(|(c, s)| c.eq_ignore_ascii_case(class) && *s >= *amount)
    })
}

/// The design-review flag (ADR 0027): does the work order declare itself a
/// **major module**? The flag lives in the order's `resource_requirements`
/// JSON blob (`{"major_module": true, ...}`) — the order's existing
/// free-form requirements document, so no schema change is needed. This is
/// the single reader of the flag; the orchestrator sets it at decomposition
/// and the operator may override.
pub fn is_major_module(resource_requirements: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(resource_requirements)
        .ok()
        .and_then(|v| v.get("major_module").and_then(serde_json::Value::as_bool))
        .unwrap_or(false)
}

/// The confidence labels an effort estimate may carry (ADR 0012, Q6).
pub const ESTIMATE_CONFIDENCES: [&str; 3] = ["low", "medium", "high"];

/// Validate an effort estimate (ADR 0012): time-boxed working-hours must be
/// finite and positive; confidence must be one of the settled labels. An
/// estimate that cannot be checked against actuals is decoration — so hours
/// must be a number someone could one day be wrong about.
pub fn validate_estimate(hours: f64, confidence: &str) -> Result<(), String> {
    if !hours.is_finite() || hours <= 0.0 {
        return Err(format!(
            "estimate must be a finite positive number of working-hours (got {hours})"
        ));
    }
    if !ESTIMATE_CONFIDENCES.contains(&confidence) {
        return Err(format!(
            "estimate confidence must be one of {:?} (got `{confidence}`)",
            ESTIMATE_CONFIDENCES
        ));
    }
    Ok(())
}

/// The model family of a model identifier (ADR 0006 diversity heuristic):
/// the leading alphabetic run, lowercased. `qwen2.5-coder:7b` → `qwen`,
/// `gpt-4o` → `gpt`, `claude-sonnet-4-5` → `claude`, `LLaMA3.2` → `llama`.
/// Identifiers with no letters collapse to the whole trimmed string.
pub fn model_family(model: &str) -> String {
    let trimmed = model.trim();
    let letters: String = trimmed
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect();
    if letters.is_empty() {
        trimmed.to_ascii_lowercase()
    } else {
        letters.to_ascii_lowercase()
    }
}

/// Whether a reviewer model is *dissimilar* to the implementer's (ADR 0006):
/// different provider dialect, or a different model family. Same-model
/// self-review is weak by design — this is a heuristic for independence, not
/// a proof; small setups may relax it via explicit operator setting.
pub fn models_are_dissimilar(
    implementer_provider: &str,
    implementer_model: &str,
    reviewer_provider: &str,
    reviewer_model: &str,
) -> bool {
    if !implementer_provider.eq_ignore_ascii_case(reviewer_provider) {
        return true;
    }
    model_family(implementer_model) != model_family(reviewer_model)
}

/// A work order sitting in the ready-queue.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadyOrder {
    /// Row id.
    pub id: i64,
    /// Title (for rationale text).
    pub title: String,
    /// Capabilities the order requires (from its plan/decomposition).
    pub required_capabilities: Vec<String>,
    /// Per-order cost cap, when the plan declares one.
    pub cost_cap_per_mtok: Option<f64>,
    /// Resource requirements (ADR 0010): class → amount needed.
    pub required_resources: Vec<(String, f64)>,
    /// Major-module declaration (ADR 0027): the order gates dispatch on a
    /// decided design review.
    pub major_module: bool,
}

impl ReadyOrder {
    /// Build from a persisted `resource_requirements` JSON blob (ADR 0010):
    /// `{"capabilities": [...], "cost_cap_per_mtok": n}`. Missing or invalid
    /// fields degrade gracefully (no requirements, no cap).
    pub fn from_requirements(id: i64, title: &str, resource_requirements: &str) -> Self {
        let v: serde_json::Value = serde_json::from_str(resource_requirements).unwrap_or_default();
        let required_capabilities = v
            .get("capabilities")
            .and_then(serde_json::Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let cost_cap_per_mtok = v
            .get("cost_cap_per_mtok")
            .and_then(serde_json::Value::as_f64);
        let required_resources = v
            .get("resources")
            .and_then(serde_json::Value::as_object)
            .map(|obj| {
                obj.iter()
                    .filter_map(|(k, val)| val.as_f64().map(|n| (k.clone(), n)))
                    .collect()
            })
            .unwrap_or_default();
        let major_module = v
            .get("major_module")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        ReadyOrder {
            id,
            title: title.to_string(),
            required_capabilities,
            cost_cap_per_mtok,
            required_resources,
            major_module,
        }
    }
}

/// The dispatch policies available in Phase 2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DispatchPolicyKind {
    /// Never auto-assign; the operator assigns manually.
    ManualOnly,
    /// Match advertised capabilities; prefer demonstrated strengths, then
    /// lowest cost, for determinism.
    CapabilityMatch,
    /// Capability match plus a hard cost ceiling from the order/plan.
    CostCap,
}

impl DispatchPolicyKind {
    /// Parse a persisted policy string.
    pub fn parse(s: &str) -> Option<Self> {
        serde_json::from_str(&format!("\"{s}\"")).ok()
    }

    /// The persisted string form.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ManualOnly => "manual_assign_only",
            Self::CapabilityMatch => "capability_match",
            Self::CostCap => "cost_cap",
        }
    }
}

/// The chosen worker for an order (provenance payload).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkerPick {
    /// Worker profile id.
    pub id: i64,
    /// Worker display name.
    pub name: String,
}

/// One dispatch decision, with the policy that produced it (dispatch log
/// payload — "why this worker?").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DispatchDecision {
    /// The order being decided.
    pub work_order_id: i64,
    /// The chosen worker, if the policy auto-assigns.
    pub worker: Option<WorkerPick>,
    /// Which policy fired.
    pub policy: DispatchPolicyKind,
    /// Human-readable rationale for the audit log.
    pub rationale: String,
}

/// Decide one order against the worker pool.
pub fn decide(
    order: &ReadyOrder,
    workers: &[WorkerProfile],
    policy: DispatchPolicyKind,
) -> DispatchDecision {
    let mut decision = DispatchDecision {
        work_order_id: order.id,
        worker: None,
        policy,
        rationale: String::new(),
    };
    match policy {
        DispatchPolicyKind::ManualOnly => {
            decision.rationale = "manual-assign-only: operator assigns; no auto-dispatch".into();
        }
        DispatchPolicyKind::CapabilityMatch | DispatchPolicyKind::CostCap => {
            let live: Vec<&WorkerProfile> = workers.iter().filter(|w| w.enabled).collect();
            let capable: Vec<&&WorkerProfile> = live
                .iter()
                .filter(|w| {
                    order
                        .required_capabilities
                        .iter()
                        .all(|c| w.capabilities.iter().any(|hc| hc.eq_ignore_ascii_case(c)))
                })
                .collect();
            if capable.is_empty() {
                decision.rationale = format!(
                    "no enabled worker advertises all of [{}]",
                    order.required_capabilities.join(", ")
                );
                return decision;
            }
            // Resource-wait hard gate (ADR 0010): an order that declares
            // resources is only assignable to a worker that supplies every
            // requested class. Unsatisfiable → the caller surfaces a
            // `resource_wait` blocker instead of a wasted run.
            let capable = if order.required_resources.is_empty() {
                capable
            } else {
                let with_resources: Vec<&&WorkerProfile> = capable
                    .into_iter()
                    .filter(|w| resources_satisfied(&order.required_resources, &w.resources))
                    .collect();
                if with_resources.is_empty() {
                    decision.rationale = format!(
                        "resource wait: no worker supplies {}",
                        resource_list(&order.required_resources)
                    );
                    return decision;
                }
                with_resources
            };
            // Cost ceiling (CostCap policy): hard filter.
            let within_cap: Vec<&&WorkerProfile> = capable
                .into_iter()
                .filter(|w| match (order.cost_cap_per_mtok, w.cost_per_mtok) {
                    (Some(cap), Some(cost)) => cost <= cap,
                    (Some(_), None) => false, // metered order, unmetered worker: skip
                    _ => true,
                })
                .collect();
            let pool = if policy == DispatchPolicyKind::CostCap && within_cap.is_empty() {
                decision.rationale = format!(
                    "no worker within cost cap ${cap:.2}/Mtok",
                    cap = order.cost_cap_per_mtok.unwrap_or(0.0)
                );
                return decision;
            } else {
                within_cap
            };
            // Strength-based routing: prefer workers whose *demonstrated
            // strengths* cover the requirements; tie-break cheapest, then
            // name, for determinism.
            let mut best: Option<(&WorkerProfile, usize, f64)> = None;
            for w in pool.iter().copied() {
                let hits = order
                    .required_capabilities
                    .iter()
                    .filter(|c| w.strengths.iter().any(|s| s.eq_ignore_ascii_case(c)))
                    .count();
                let cost = w.cost_per_mtok.unwrap_or(f64::MAX);
                let take = match best {
                    Some((bw, bh, bc)) => {
                        if hits != bh {
                            hits > bh
                        } else if cost != bc {
                            cost < bc
                        } else {
                            w.name < bw.name
                        }
                    }
                    None => true,
                };
                if take {
                    best = Some((w, hits, cost));
                }
            }
            if let Some((w, hits, cost)) = best {
                decision.worker = Some(WorkerPick {
                    id: w.id,
                    name: w.name.clone(),
                });
                decision.rationale = if hits > 0 {
                    format!(
                        "capability-match: {} demonstrated strengths for this order (cost {})",
                        hits,
                        fmt_cost(cost)
                    )
                } else {
                    format!(
                        "capability-match: all requirements advertised (cost {})",
                        fmt_cost(cost)
                    )
                };
            } else {
                decision.rationale = "no candidate".into();
            }
        }
    }
    decision
}

fn resource_list(resources: &[(String, f64)]) -> String {
    let items: Vec<String> = resources
        .iter()
        .map(|(c, n)| format!("{c}×{}", trim_num(*n)))
        .collect();
    format!("[{}]", items.join(", "))
}

/// Compact display of a resource amount (1 stays "1", 0.5 stays "0.5").
fn trim_num(n: f64) -> String {
    if n.fract() == 0.0 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

fn fmt_cost(cost: f64) -> String {
    if cost == f64::MAX {
        "unmetered".into()
    } else {
        format!("${cost:.2}/Mtok")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker(
        id: i64,
        name: &str,
        caps: &[&str],
        strengths: &[&str],
        cost: Option<f64>,
    ) -> WorkerProfile {
        WorkerProfile {
            id,
            name: name.into(),
            capabilities: caps.iter().map(|s| s.to_string()).collect(),
            strengths: strengths.iter().map(|s| s.to_string()).collect(),
            cost_per_mtok: cost,
            resources: Vec::new(),
            enabled: true,
        }
    }

    fn worker_with_resources(
        id: i64,
        name: &str,
        caps: &[&str],
        resources: Vec<(String, f64)>,
    ) -> WorkerProfile {
        WorkerProfile {
            resources,
            ..worker(id, name, caps, &[], None)
        }
    }

    fn order(caps: &[&str], cap: Option<f64>) -> ReadyOrder {
        ReadyOrder {
            id: 1,
            title: "t".into(),
            required_capabilities: caps.iter().map(|s| s.to_string()).collect(),
            cost_cap_per_mtok: cap,
            required_resources: Vec::new(),
            major_module: false,
        }
    }

    #[test]
    fn resource_wait_gate_refuses_unsatisfiable_orders() {
        let mut o = order(&["rust"], None);
        o.required_resources = vec![("gpu".into(), 1.0)];
        let workers = [worker_with_resources(
            1,
            "cpu-only",
            &["rust"],
            vec![("gpu".into(), 0.5)],
        )];
        let d = decide(&o, &workers, DispatchPolicyKind::CapabilityMatch);
        assert_eq!(d.worker, None);
        assert!(d.rationale.contains("resource wait"), "{}", d.rationale);
    }

    #[test]
    fn resource_gate_filters_to_supplying_workers() {
        let mut o = order(&["rust"], None);
        o.required_resources = vec![("gpu".into(), 1.0)];
        let workers = [
            worker_with_resources(1, "no-gpu", &["rust"], Vec::new()),
            worker_with_resources(2, "gpu-box", &["rust"], vec![("gpu".into(), 2.0)]),
        ];
        let d = decide(&o, &workers, DispatchPolicyKind::CapabilityMatch);
        let pick = d.worker.expect("resource-supplying worker picked");
        assert_eq!(pick.name, "gpu-box");
    }

    #[test]
    fn orders_without_resource_decls_are_ungated() {
        let o = order(&["rust"], None);
        let workers = [worker_with_resources(1, "w", &["rust"], Vec::new())];
        let d = decide(&o, &workers, DispatchPolicyKind::CapabilityMatch);
        assert!(d.worker.is_some());
    }

    #[test]
    fn resource_blob_parsing_degrades_gracefully() {
        assert!(parse_resource_map("not json").is_empty());
        assert!(parse_resource_map("[1,2]").is_empty());
        assert_eq!(
            parse_resource_map(r#"{"gpu": 1}"#),
            vec![("gpu".into(), 1.0)]
        );
        assert!(resources_satisfied(
            &[("GPU".into(), 1.0)],
            &[("gpu".into(), 2.0)]
        ));
        assert!(!resources_satisfied(
            &[("gpu".into(), 3.0)],
            &[("gpu".into(), 2.0)]
        ));
    }

    #[test]
    fn manual_only_never_assigns() {
        let d = decide(
            &order(&["rust"], None),
            &[worker(1, "w", &["rust"], &[], None)],
            DispatchPolicyKind::ManualOnly,
        );
        assert_eq!(d.worker, None);
        assert!(d.rationale.contains("manual"));
    }

    #[test]
    fn capability_match_skips_incapable_and_disabled() {
        let mut disabled = worker(2, "disabled-capable", &["rust"], &[], None);
        disabled.enabled = false;
        let workers = [
            worker(1, "no-caps", &["docs"], &[], None),
            disabled,
            worker(3, "capable", &["rust"], &[], Some(1.0)),
        ];
        let d = decide(
            &order(&["rust"], None),
            &workers,
            DispatchPolicyKind::CapabilityMatch,
        );
        assert_eq!(d.worker.unwrap().id, 3);
        assert!(d.rationale.contains("capability-match"));
    }

    #[test]
    fn demonstrated_strengths_win_over_cheaper_incapable_of_strength() {
        let workers = vec![
            worker(1, "cheap-no-strength", &["rust"], &[], Some(0.5)),
            worker(2, "strong-but-pricier", &["rust"], &["rust"], Some(2.0)),
        ];
        let d = decide(
            &order(&["rust"], None),
            &workers,
            DispatchPolicyKind::CapabilityMatch,
        );
        // Strength beats cost when capabilities tie.
        assert_eq!(d.worker.unwrap().id, 2);
        assert!(d.rationale.contains("strengths"));
    }

    #[test]
    fn cost_cap_is_hard() {
        let workers = vec![
            worker(1, "expensive", &["rust"], &[], Some(5.0)),
            worker(2, "cheap", &["rust"], &[], Some(0.5)),
        ];
        let d = decide(
            &order(&["rust"], Some(1.0)),
            &workers,
            DispatchPolicyKind::CostCap,
        );
        assert_eq!(d.worker.unwrap().id, 2);

        let d = decide(
            &order(&["rust"], Some(0.1)),
            &workers,
            DispatchPolicyKind::CostCap,
        );
        assert_eq!(d.worker, None);
        assert!(d.rationale.contains("cost cap"));
    }

    #[test]
    fn no_worker_means_explicit_rationale() {
        let d = decide(
            &order(&["k8s"], None),
            &[worker(1, "w", &["rust"], &[], None)],
            DispatchPolicyKind::CapabilityMatch,
        );
        assert_eq!(d.worker, None);
        assert!(d.rationale.contains("k8s"));
    }

    #[test]
    fn ready_order_parses_resource_requirements() {
        let ro = ReadyOrder::from_requirements(
            3,
            "build it",
            r#"{"capabilities": ["rust", "testing"], "cost_cap_per_mtok": 2.5}"#,
        );
        assert_eq!(ro.required_capabilities, vec!["rust", "testing"]);
        assert_eq!(ro.cost_cap_per_mtok, Some(2.5));

        // Garbage degrades to no requirements.
        let ro = ReadyOrder::from_requirements(3, "t", "not json");
        assert!(ro.required_capabilities.is_empty());
        assert_eq!(ro.cost_cap_per_mtok, None);
    }

    #[test]
    fn major_module_flag_parsing() {
        // ADR 0027: the declaration lives in the requirements blob.
        assert!(is_major_module(r#"{"major_module": true}"#));
        assert!(!is_major_module(r#"{"major_module": false}"#));
        assert!(is_major_module(
            r#"{"capabilities": ["rust"], "major_module": true}"#
        ));
        // Absent flag, non-bool flag, and garbage all degrade to false.
        assert!(!is_major_module("{}"));
        assert!(!is_major_module(r#"{"major_module": "yes"}"#));
        assert!(!is_major_module("not json"));
        assert!(!is_major_module(""));

        let ro = ReadyOrder::from_requirements(7, "t", r#"{"major_module": true}"#);
        assert!(ro.major_module);
        let ro = ReadyOrder::from_requirements(7, "t", "{}");
        assert!(!ro.major_module);
    }

    #[test]
    fn validate_estimate_rules() {
        // Positive hours + settled labels: accepted.
        assert!(validate_estimate(4.0, "medium").is_ok());
        assert!(validate_estimate(0.5, "low").is_ok());
        assert!(validate_estimate(120.0, "high").is_ok());

        // Zero, negative, and non-finite hours: refused — an estimate must be
        // a number someone could one day be wrong about.
        assert!(validate_estimate(0.0, "low").is_err());
        assert!(validate_estimate(-3.0, "high").is_err());
        assert!(validate_estimate(f64::NAN, "low").is_err());
        assert!(validate_estimate(f64::INFINITY, "low").is_err());

        // Only the settled confidence labels are accepted.
        assert!(validate_estimate(4.0, "sure").is_err());
        assert!(validate_estimate(4.0, "").is_err());
        assert!(validate_estimate(4.0, "Medium").is_err());
    }

    #[test]
    fn model_families_and_dissimilarity() {
        assert_eq!(model_family("qwen2.5-coder:7b"), "qwen");
        assert_eq!(model_family("gpt-4o"), "gpt");
        assert_eq!(model_family("claude-sonnet-4-5"), "claude");
        assert_eq!(model_family("  LLaMA3.2  "), "llama");
        assert_eq!(model_family("7b"), "7b"); // no letters: whole string

        // Different provider dialects are dissimilar regardless of model.
        assert!(models_are_dissimilar(
            "openai-compat",
            "qwen2.5-coder:7b",
            "anthropic",
            "claude-x"
        ));
        // Same provider, different families: dissimilar.
        assert!(models_are_dissimilar(
            "openai-compat",
            "qwen2.5-coder:7b",
            "openai-compat",
            "llama3.2"
        ));
        // Same provider, same family: similar — even across sizes/versions.
        assert!(!models_are_dissimilar(
            "openai-compat",
            "qwen2.5-coder:7b",
            "openai-compat",
            "qwen2.5-coder:32b"
        ));
        // Unrecorded implementer (empty strings): a real reviewer is dissimilar.
        assert!(models_are_dissimilar("", "", "openai-compat", "qwen2.5"));
        assert!(!models_are_dissimilar(
            "openai-compat",
            "gpt-4o",
            "openai-compat",
            "gpt-4o"
        ));
    }

    #[test]
    fn policy_strings_round_trip() {
        assert_eq!(
            DispatchPolicyKind::parse("cost_cap"),
            Some(DispatchPolicyKind::CostCap)
        );
        assert_eq!(
            DispatchPolicyKind::ManualOnly.as_str(),
            "manual_assign_only"
        );
    }
}
