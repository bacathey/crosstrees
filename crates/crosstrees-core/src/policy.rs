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
    /// Disabled workers are never picked.
    pub enabled: bool,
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
        ReadyOrder {
            id,
            title: title.to_string(),
            required_capabilities,
            cost_cap_per_mtok,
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
            enabled: true,
        }
    }

    fn order(caps: &[&str], cap: Option<f64>) -> ReadyOrder {
        ReadyOrder {
            id: 1,
            title: "t".into(),
            required_capabilities: caps.iter().map(|s| s.to_string()).collect(),
            cost_cap_per_mtok: cap,
        }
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
