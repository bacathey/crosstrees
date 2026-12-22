//! Store schema v1 tests: fresh migration, round-trips, and invariants.

use crosstrees_store::Store;

async fn store() -> Store {
    Store::open_in_memory()
        .await
        .expect("in-memory store migrates")
}

#[tokio::test]
async fn fresh_migrate_creates_all_v1_tables() {
    let s = store().await;
    let tables: Vec<(String,)> =
        sqlx::query_as("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
            .fetch_all(s.pool())
            .await
            .unwrap();
    let names: Vec<&str> = tables.iter().map(|(n,)| n.as_str()).collect();
    for expected in [
        "projects",
        "plans",
        "plan_revisions",
        "work_orders",
        "nodes",
        "runs",
        "run_events",
        "leases",
        "checkpoints",
        "capabilities",
        "audit_log",
        "settings",
        "budgets",
    ] {
        assert!(names.contains(&expected), "missing table {expected}");
    }
}

#[tokio::test]
async fn project_plan_work_order_run_round_trip() {
    let s = store().await;
    let pool = s.pool();

    let project_id: i64 =
        sqlx::query_scalar("INSERT INTO projects (name) VALUES ('crosstrees') RETURNING id")
            .fetch_one(pool)
            .await
            .unwrap();

    let plan_id: i64 = sqlx::query_scalar(
        "INSERT INTO plans (project_id, title) VALUES (?, 'Skeleton plan') RETURNING id",
    )
    .bind(project_id)
    .fetch_one(pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO plan_revisions (plan_id, revision, body) VALUES (?, 1, '{\"goals\": []}')",
    )
    .bind(plan_id)
    .execute(pool)
    .await
    .unwrap();

    let wo_id: i64 = sqlx::query_scalar(
        "INSERT INTO work_orders (project_id, plan_id, title, priority) VALUES (?, ?, 'Build skeleton', 1) RETURNING id",
    )
    .bind(project_id)
    .bind(plan_id)
    .fetch_one(pool)
    .await
    .unwrap();

    let node_id: i64 = sqlx::query_scalar(
        "INSERT INTO nodes (kind, label) VALUES ('local', 'this machine') RETURNING id",
    )
    .fetch_one(pool)
    .await
    .unwrap();

    let run_id: i64 = sqlx::query_scalar(
        "INSERT INTO runs (work_order_id, node_id, status) VALUES (?, ?, 'active') RETURNING id",
    )
    .bind(wo_id)
    .bind(node_id)
    .fetch_one(pool)
    .await
    .unwrap();

    for (seq, kind) in [(1, "transcript_delta"), (2, "tool_call")] {
        sqlx::query("INSERT INTO run_events (run_id, seq, kind, payload) VALUES (?, ?, ?, '{}')")
            .bind(run_id)
            .bind(seq)
            .bind(kind)
            .execute(pool)
            .await
            .unwrap();
    }

    let (title, status): (String, String) =
        sqlx::query_as("SELECT w.title, r.status FROM work_orders w JOIN runs r ON r.work_order_id = w.id WHERE r.id = ?")
            .bind(run_id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(title, "Build skeleton");
    assert_eq!(status, "active");

    let event_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM run_events WHERE run_id = ?")
        .bind(run_id)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(event_count, 2);

    // Re-running the same seq is rejected (event stream integrity).
    let dup = sqlx::query("INSERT INTO run_events (run_id, seq, kind) VALUES (?, 2, 'tool_call')")
        .bind(run_id)
        .execute(pool)
        .await;
    assert!(dup.is_err(), "duplicate run_event seq must fail");
}

#[tokio::test]
async fn only_one_active_project() {
    let s = store().await;
    let pool = s.pool();

    sqlx::query("INSERT INTO projects (name, is_active) VALUES ('alpha', 1)")
        .execute(pool)
        .await
        .unwrap();

    let second = sqlx::query("INSERT INTO projects (name, is_active) VALUES ('beta', 1)")
        .execute(pool)
        .await;
    assert!(
        second.is_err(),
        "a second active project must be rejected (ADR 0011)"
    );

    // Deactivating alpha lets beta take the slot.
    sqlx::query("UPDATE projects SET is_active = 0 WHERE name = 'alpha'")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO projects (name, is_active) VALUES ('beta', 1)")
        .execute(pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn foreign_keys_are_enforced() {
    let s = store().await;
    let orphan = sqlx::query("INSERT INTO runs (work_order_id, status) VALUES (999, 'pending')")
        .execute(s.pool())
        .await;
    assert!(orphan.is_err(), "FK to work_orders must be enforced");
}

#[tokio::test]
async fn file_store_opens_and_migrates_idempotently() {
    let dir = std::env::temp_dir().join(format!("crosstrees-store-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.sqlite");

    let s1 = Store::open(&path).await.unwrap();
    sqlx::query("INSERT INTO projects (name) VALUES ('persisted')")
        .execute(s1.pool())
        .await
        .unwrap();
    drop(s1);

    // Reopening the same file re-runs migrations without duplicating schema.
    let s2 = Store::open(&path).await.unwrap();
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM projects")
        .fetch_one(s2.pool())
        .await
        .unwrap();
    assert_eq!(count, 1);

    std::fs::remove_dir_all(&dir).unwrap();
}
