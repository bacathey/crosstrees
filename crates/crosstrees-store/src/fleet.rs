//! Fleet repository APIs (Phase 3): paired-node registry and leases.
//!
//! The registry **is** the pairing allowlist (ADR 0016): a peer node exists
//! here because an operator paired it, its `node_id` (hex Ed25519 public key)
//! is its identity, and removing the row revokes it. Leases carry assignment
//! TTLs; lapsed leases are expired in bulk and their runs reclaimed for
//! re-dispatch (ARCHITECTURE §5.3). Pairing/unpairing audit entries are the
//! caller's job (`append_audit`) — this module persists, core validates.

use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::{Store, StoreError};

// sqlx 0.9 requires dynamic SQL strings to pass an audit point. Every
// `AssertSqlSafe` below wraps a `format!()` whose interpolated fragments are
// exclusively the compile-time column-list constants in this module —
// runtime values always travel as bound parameters.
fn audited(sql: String) -> sqlx::AssertSqlSafe<String> {
    sqlx::AssertSqlSafe(sql)
}

/// A node registry row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeRow {
    /// Row id (referenced by `runs.node_id` and `leases.node_id`).
    pub id: i64,
    /// `local` | `peer` | `cloud` (schema check).
    pub kind: String,
    /// Human label from pairing.
    pub label: String,
    /// Wire endpoint (ws:// or wss://); NULL for local executors.
    pub endpoint: Option<String>,
    /// `unknown` | `paired` | `online` | `offline` | `revoked`.
    pub status: String,
    /// Hex Ed25519 public key; NULL for local executors.
    pub node_id: Option<String>,
    /// Last advertised capabilities (JSON `NodeCapabilities`).
    pub capabilities: String,
    /// Last heartbeat seen.
    pub last_heartbeat_at: Option<String>,
    /// When the row was created.
    pub created_at: String,
}

/// A cloud worker registration: a provider endpoint the operator has
/// authorized to execute project work (worker setup page).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudWorkerRow {
    /// Row id.
    pub id: i64,
    /// Human label from registration.
    pub label: String,
    /// `openai` | `anthropic` (schema check).
    pub provider: String,
    /// The provider's base URL.
    pub base_url: String,
    /// API key, stored locally (ADR 0015 posture); NULL = no auth needed.
    pub api_key: Option<String>,
    /// The model identifier served at the endpoint.
    pub model: String,
    /// When the registration was created.
    pub created_at: String,
}

/// A lease row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LeaseRow {
    /// Row id.
    pub id: i64,
    /// The run this lease covers.
    pub run_id: i64,
    /// The node row holding the lease.
    pub node_id: i64,
    /// Controller-generated lease identifier (wire-visible).
    pub lease_id: Option<String>,
    /// The assignment this lease grants (wire-visible).
    pub assignment_id: Option<String>,
    /// `active` | `expired` | `reclaimed` | `released`.
    pub status: String,
    /// Lease deadline (SQLite `datetime('now', ...)` arithmetic).
    pub expires_at: String,
    /// When the lease was last renewed.
    pub renewed_at: Option<String>,
    /// When the lease was created.
    pub created_at: String,
}

const NODE_COLS: &str =
    "id, kind, label, endpoint, status, node_id, capabilities, last_heartbeat_at, created_at";
const LEASE_COLS: &str =
    "id, run_id, node_id, lease_id, assignment_id, status, expires_at, renewed_at, created_at";
const CLOUD_COLS: &str = "id, label, provider, base_url, api_key, model, created_at";

/// A SQLite `datetime('now', <modifier>)` modifier for a TTL in seconds.
/// Negative TTLs ("already lapsed") need the '-' modifier spelled correctly;
/// `'+-'` composition would produce NULL.
fn ttl_modifier(ttl_secs: i64) -> String {
    if ttl_secs >= 0 {
        format!("+{ttl_secs} seconds")
    } else {
        format!("{ttl_secs} seconds")
    }
}

fn node_from_row(row: &sqlx::sqlite::SqliteRow) -> NodeRow {
    NodeRow {
        id: row.get("id"),
        kind: row.get("kind"),
        label: row.get("label"),
        endpoint: row.get("endpoint"),
        status: row.get("status"),
        node_id: row.get("node_id"),
        capabilities: row.get("capabilities"),
        last_heartbeat_at: row.get("last_heartbeat_at"),
        created_at: row.get("created_at"),
    }
}

fn cloud_from_row(row: &sqlx::sqlite::SqliteRow) -> CloudWorkerRow {
    CloudWorkerRow {
        id: row.get("id"),
        label: row.get("label"),
        provider: row.get("provider"),
        base_url: row.get("base_url"),
        api_key: row.get("api_key"),
        model: row.get("model"),
        created_at: row.get("created_at"),
    }
}

fn lease_from_row(row: &sqlx::sqlite::SqliteRow) -> LeaseRow {
    LeaseRow {
        id: row.get("id"),
        run_id: row.get("run_id"),
        node_id: row.get("node_id"),
        lease_id: row.get("lease_id"),
        assignment_id: row.get("assignment_id"),
        status: row.get("status"),
        expires_at: row.get("expires_at"),
        renewed_at: row.get("renewed_at"),
        created_at: row.get("created_at"),
    }
}

impl Store {
    /// Pair a peer/cloud node: insert or refresh its label/endpoint. Returns
    /// the node row id. Idempotent per `node_id` — re-pairing an existing
    /// identity updates, never duplicates.
    pub async fn pair_node(
        &self,
        kind: &str,
        label: &str,
        node_id: &str,
        endpoint: Option<&str>,
    ) -> Result<i64, StoreError> {
        let row = sqlx::query(
            "INSERT INTO nodes (kind, label, endpoint, status, node_id) \
             VALUES (?, ?, ?, 'paired', ?) \
             ON CONFLICT (node_id) DO UPDATE SET \
                 label = excluded.label, \
                 endpoint = excluded.endpoint, \
                 status = 'paired' \
             RETURNING id",
        )
        .bind(kind)
        .bind(label)
        .bind(endpoint)
        .bind(node_id)
        .fetch_one(&self.pool)
        .await?;
        Ok(row.get("id"))
    }

    /// Remove a node from the registry (revocation, ADR 0016). Returns whether
    /// a row was removed. Fails on foreign keys if the node still owns runs or
    /// leases — callers must settle those first.
    pub async fn unpair_node(&self, node_id: &str) -> Result<bool, StoreError> {
        let result = sqlx::query("DELETE FROM nodes WHERE node_id = ?")
            .bind(node_id)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }

    /// A paired node by identity key.
    pub async fn node_by_identity(&self, node_id: &str) -> Result<Option<NodeRow>, StoreError> {
        let row = sqlx::query(audited(format!(
            "SELECT {NODE_COLS} FROM nodes WHERE node_id = ?"
        )))
        .bind(node_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.as_ref().map(node_from_row))
    }

    /// Every registry row, oldest first (fleet view).
    pub async fn list_nodes(&self) -> Result<Vec<NodeRow>, StoreError> {
        let rows = sqlx::query(audited(format!(
            "SELECT {NODE_COLS} FROM nodes ORDER BY id"
        )))
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(node_from_row).collect())
    }

    /// Replace a node's advertised capabilities (JSON).
    pub async fn set_node_capabilities(
        &self,
        node_row_id: i64,
        capabilities: &str,
    ) -> Result<(), StoreError> {
        sqlx::query("UPDATE nodes SET capabilities = ? WHERE id = ?")
            .bind(capabilities)
            .bind(node_row_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Attribute a run to the peer node executing it (`runs.node_id`,
    /// NULL until assigned). Caller validates the node row exists.
    pub async fn set_run_node(&self, run_id: i64, node_row_id: i64) -> Result<(), StoreError> {
        sqlx::query("UPDATE runs SET node_id = ? WHERE id = ?")
            .bind(node_row_id)
            .bind(run_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Record a heartbeat: node online, seen now.
    pub async fn mark_node_online(&self, node_row_id: i64) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE nodes SET status = 'online', last_heartbeat_at = datetime('now') WHERE id = ?",
        )
        .bind(node_row_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Mark a node offline (missed heartbeats); its label survives.
    pub async fn mark_node_offline(&self, node_row_id: i64) -> Result<(), StoreError> {
        sqlx::query("UPDATE nodes SET status = 'offline' WHERE id = ?")
            .bind(node_row_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Grant a lease on a run to a node for `ttl_secs`, returning the row.
    /// `assignment_id`/`lease_id` are controller-generated wire identifiers.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_lease(
        &self,
        assignment_id: &str,
        lease_id: &str,
        run_id: i64,
        node_row_id: i64,
        ttl_secs: i64,
    ) -> Result<LeaseRow, StoreError> {
        let row = sqlx::query(audited(format!(
            "INSERT INTO leases (assignment_id, lease_id, run_id, node_id, expires_at) \
             VALUES (?, ?, ?, ?, datetime('now', ?)) \
             RETURNING {LEASE_COLS}"
        )))
        .bind(assignment_id)
        .bind(lease_id)
        .bind(run_id)
        .bind(node_row_id)
        .bind(ttl_modifier(ttl_secs))
        .fetch_one(&self.pool)
        .await?;
        Ok(lease_from_row(&row))
    }

    /// A lease by wire id.
    pub async fn lease_by_lease_id(&self, lease_id: &str) -> Result<Option<LeaseRow>, StoreError> {
        let row = sqlx::query(audited(format!(
            "SELECT {LEASE_COLS} FROM leases WHERE lease_id = ?"
        )))
        .bind(lease_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.as_ref().map(lease_from_row))
    }

    /// Renew an **active and unexpired** lease by `ttl_secs`. Returns the
    /// renewed row, or `None` if the lease is missing, lapsed, or no longer
    /// active (the node must re-request work).
    pub async fn renew_lease(
        &self,
        lease_id: &str,
        ttl_secs: i64,
    ) -> Result<Option<LeaseRow>, StoreError> {
        let row = sqlx::query(audited(format!(
            "UPDATE leases \
             SET expires_at = datetime('now', ?), \
                 renewed_at = datetime('now') \
             WHERE lease_id = ? AND status = 'active' AND expires_at > datetime('now') \
             RETURNING {LEASE_COLS}"
        )))
        .bind(ttl_modifier(ttl_secs))
        .bind(lease_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.as_ref().map(lease_from_row))
    }

    /// Release a lease (run finished cleanly).
    pub async fn release_lease(&self, lease_id: &str) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE leases SET status = 'released' WHERE lease_id = ? AND status = 'active'",
        )
        .bind(lease_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Expire every active lease past its deadline; returns the lapsed rows so
    /// the caller can reclaim their runs for re-dispatch.
    pub async fn expire_lapsed_leases(&self) -> Result<Vec<LeaseRow>, StoreError> {
        let rows = sqlx::query(audited(format!(
            "UPDATE leases SET status = 'expired' \
             WHERE status = 'active' AND expires_at <= datetime('now') \
             RETURNING {LEASE_COLS}"
        )))
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(lease_from_row).collect())
    }

    /// Live leases covering a run (dispatch guard: one live lease per run).
    /// A lease is live only while active **and** unexpired — one that has
    /// lapsed in time but not yet been swept must not block re-dispatch.
    pub async fn active_leases_for_run(&self, run_id: i64) -> Result<Vec<LeaseRow>, StoreError> {
        let rows = sqlx::query(audited(format!(
            "SELECT {LEASE_COLS} FROM leases \
             WHERE run_id = ? AND status = 'active' AND expires_at > datetime('now')"
        )))
        .bind(run_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(lease_from_row).collect())
    }

    /// Mark a lapsed lease reclaimed (its run is back in the dispatch pool).
    pub async fn reclaim_lease(&self, lease_id: &str) -> Result<(), StoreError> {
        sqlx::query("UPDATE leases SET status = 'reclaimed' WHERE lease_id = ?")
            .bind(lease_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    // ---- cloud workers (registration, not pairing: no wire identity) ----

    /// Register a cloud worker endpoint. Idempotent per
    /// (provider, base_url, model) — re-registering refreshes the label and
    /// API key instead of duplicating (pairing-style idempotence).
    pub async fn add_cloud_worker(
        &self,
        label: &str,
        provider: &str,
        base_url: &str,
        api_key: Option<&str>,
        model: &str,
    ) -> Result<i64, StoreError> {
        let row = sqlx::query(
            "INSERT INTO cloud_workers (label, provider, base_url, api_key, model) \
             VALUES (?, ?, ?, ?, ?) \
             ON CONFLICT (provider, base_url, model) DO UPDATE SET \
                 label = excluded.label, \
                 api_key = excluded.api_key \
             RETURNING id",
        )
        .bind(label)
        .bind(provider)
        .bind(base_url)
        .bind(api_key)
        .bind(model)
        .fetch_one(&self.pool)
        .await?;
        Ok(row.get("id"))
    }

    /// Every registered cloud worker, oldest first.
    pub async fn list_cloud_workers(&self) -> Result<Vec<CloudWorkerRow>, StoreError> {
        let rows = sqlx::query(audited(format!(
            "SELECT {CLOUD_COLS} FROM cloud_workers ORDER BY id"
        )))
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(cloud_from_row).collect())
    }

    /// Remove a cloud worker registration. Returns whether a row was removed.
    pub async fn remove_cloud_worker(&self, id: i64) -> Result<bool, StoreError> {
        let result = sqlx::query("DELETE FROM cloud_workers WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }
}
