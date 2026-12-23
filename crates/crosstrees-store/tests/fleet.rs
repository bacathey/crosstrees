//! Fleet persistence tests (migration 0008): pairing registry as allowlist,
//! capabilities, heartbeats, and the lease lifecycle.

use crosstrees_store::Store;

async fn store() -> Store {
    Store::open_in_memory()
        .await
        .expect("in-memory store migrates")
}

/// A project + work order + run to hang leases on; returns (work_order_id, run_id).
async fn seed_run(s: &Store) -> (i64, i64) {
    let pool = s.pool();
    let project_id: i64 =
        sqlx::query_scalar("INSERT INTO projects (name) VALUES ('fleet test') RETURNING id")
            .fetch_one(pool)
            .await
            .unwrap();
    let work_order_id: i64 = sqlx::query_scalar(
        "INSERT INTO work_orders (project_id, title) VALUES (?, 'Do the thing') RETURNING id",
    )
    .bind(project_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let run_id: i64 = sqlx::query_scalar(
        "INSERT INTO runs (work_order_id, status) VALUES (?, 'pending') RETURNING id",
    )
    .bind(work_order_id)
    .fetch_one(pool)
    .await
    .unwrap();
    (work_order_id, run_id)
}

#[tokio::test]
async fn migration_0008_adds_identity_and_lease_lifecycle_columns() {
    let s = store().await;
    let node_cols: Vec<(String,)> = sqlx::query_as(
        "SELECT name FROM pragma_table_info('nodes') WHERE name IN ('node_id', 'capabilities')",
    )
    .fetch_all(s.pool())
    .await
    .unwrap();
    assert_eq!(node_cols.len(), 2);

    let lease_cols: Vec<(String,)> = sqlx::query_as(
        "SELECT name FROM pragma_table_info('leases') \
         WHERE name IN ('lease_id', 'assignment_id', 'status', 'renewed_at')",
    )
    .fetch_all(s.pool())
    .await
    .unwrap();
    assert_eq!(lease_cols.len(), 4);
}

#[tokio::test]
async fn pairing_is_idempotent_and_revocable() {
    let s = store().await;
    let id = s
        .pair_node("peer", "workshop", "abc123", Some("ws://10.0.0.5:8710"))
        .await
        .unwrap();
    // Re-pairing the same identity refreshes, never duplicates.
    let id2 = s
        .pair_node(
            "peer",
            "workshop renamed",
            "abc123",
            Some("ws://10.0.0.9:8710"),
        )
        .await
        .unwrap();
    assert_eq!(id, id2);
    let node = s.node_by_identity("abc123").await.unwrap().unwrap();
    assert_eq!(node.label, "workshop renamed");
    assert_eq!(node.status, "paired");
    assert_eq!(s.list_nodes().await.unwrap().len(), 1);

    // Unpairing revokes: the identity is no longer in the allowlist.
    assert!(s.unpair_node("abc123").await.unwrap());
    assert!(s.node_by_identity("abc123").await.unwrap().is_none());
    assert!(!s.unpair_node("abc123").await.unwrap());
}

#[tokio::test]
async fn heartbeats_and_capabilities_update_the_registry() {
    let s = store().await;
    let id = s.pair_node("peer", "box", "id-1", None).await.unwrap();
    s.set_node_capabilities(id, r#"{"models":["m1"],"capabilities":[]}"#)
        .await
        .unwrap();
    s.mark_node_online(id).await.unwrap();
    let node = s.node_by_identity("id-1").await.unwrap().unwrap();
    assert_eq!(node.status, "online");
    assert!(node.last_heartbeat_at.is_some());
    assert!(node.capabilities.contains("m1"));
    s.mark_node_offline(id).await.unwrap();
    assert_eq!(
        s.node_by_identity("id-1").await.unwrap().unwrap().status,
        "offline"
    );
}

#[tokio::test]
async fn run_attribution_points_at_the_executing_node() {
    let s = store().await;
    let (_wo, run_id) = seed_run(&s).await;
    let node_row = s.pair_node("peer", "workshop", "id-1", None).await.unwrap();
    // Unassigned until a dispatch attributes it (runs.node_id is NULL at birth).
    s.set_run_node(run_id, node_row).await.unwrap();
    let attributed: Option<i64> = sqlx::query_scalar("SELECT node_id FROM runs WHERE id = ?")
        .bind(run_id)
        .fetch_one(s.pool())
        .await
        .unwrap();
    assert_eq!(attributed, Some(node_row));
}

#[tokio::test]
async fn lease_grant_renew_release_round_trip() {
    let s = store().await;
    let (_wo, run_id) = seed_run(&s).await;
    let node_id = s.pair_node("peer", "box", "id-1", None).await.unwrap();

    let lease = s
        .create_lease("assign-1", "lease-1", run_id, node_id, 300)
        .await
        .unwrap();
    assert_eq!(lease.status, "active");
    assert!(lease.expires_at > lease.created_at || lease.expires_at >= lease.created_at);
    assert_eq!(s.active_leases_for_run(run_id).await.unwrap().len(), 1);

    // Renewal extends the deadline.
    let renewed = s.renew_lease("lease-1", 600).await.unwrap().unwrap();
    assert!(renewed.expires_at >= lease.expires_at);
    assert!(renewed.renewed_at.is_some());

    // Release ends it; no active lease remains.
    s.release_lease("lease-1").await.unwrap();
    assert!(s.active_leases_for_run(run_id).await.unwrap().is_empty());
    // Releasing again is inert, renewing a released lease is refused.
    s.release_lease("lease-1").await.unwrap();
    assert!(s.renew_lease("lease-1", 60).await.unwrap().is_none());
}

#[tokio::test]
async fn lapsed_leases_expire_and_reclaim() {
    let s = store().await;
    let (_wo, run_id) = seed_run(&s).await;
    let node_id = s.pair_node("peer", "box", "id-1", None).await.unwrap();

    // A lease that already lapsed: negative TTL puts expires_at in the past.
    let lease = s
        .create_lease("assign-1", "lease-1", run_id, node_id, -10)
        .await
        .unwrap();
    assert!(lease.expires_at <= lease.created_at);

    let lapsed = s.expire_lapsed_leases().await.unwrap();
    assert_eq!(lapsed.len(), 1);
    assert_eq!(lapsed[0].lease_id.as_deref(), Some("lease-1"));

    // An expired lease cannot be renewed.
    assert!(s.renew_lease("lease-1", 300).await.unwrap().is_none());

    // Reclaim marks it reclaimed so the run re-enters the dispatch pool.
    s.reclaim_lease("lease-1").await.unwrap();
    let row = s.lease_by_lease_id("lease-1").await.unwrap().unwrap();
    assert_eq!(row.status, "reclaimed");

    // Second sweep finds nothing.
    assert!(s.expire_lapsed_leases().await.unwrap().is_empty());
}

#[tokio::test]
async fn active_lease_guard_sees_only_live_leases() {
    let s = store().await;
    let (_wo, run_id) = seed_run(&s).await;
    let node_id = s.pair_node("peer", "box", "id-1", None).await.unwrap();
    s.create_lease("a1", "l1", run_id, node_id, 300)
        .await
        .unwrap();
    s.create_lease("a2", "l2", run_id, node_id, -5)
        .await
        .unwrap();
    assert_eq!(s.active_leases_for_run(run_id).await.unwrap().len(), 1);
    s.expire_lapsed_leases().await.unwrap();
    assert_eq!(s.active_leases_for_run(run_id).await.unwrap().len(), 1);
}
