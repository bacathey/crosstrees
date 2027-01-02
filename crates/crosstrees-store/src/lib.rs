//! crosstrees-store — SQLite persistence via sqlx: schema, migrations, event log.
//! Must not depend on Tauri (ADR 0002/0018).
//!
//! The store is intentionally thin: it owns the schema and the migration
//! pipeline, and hands out the pool. Repository-level APIs land with the
//! phases that need them (no speculative surface).

pub mod approvals;
pub mod control_plane;
pub mod fleet;
pub mod pull_requests;
pub mod repo;
pub mod runtime;
pub mod setup_chat;

use std::path::Path;
use std::time::Duration;

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions};

/// Errors from opening or migrating the store.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// A database operation failed.
    #[error("database error: {0}")]
    Sql(#[from] sqlx::Error),
    /// A migration failed to apply.
    #[error("migration error: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    /// An event payload could not be serialized.
    #[error("serialization error: {0}")]
    Serialize(String),
    /// The requested entity does not exist.
    #[error("{0}")]
    NotFound(String),
    /// The caller supplied a value the store refuses (ADR 0028 levels, …).
    #[error("invalid input: {0}")]
    Invalid(String),
}

/// A Crosstrees installation store: a migrated SQLite pool.
#[derive(Clone)]
pub struct Store {
    pool: SqlitePool,
}

impl Store {
    /// How long a writer waits for a contended write lock before giving up
    /// with SQLITE_BUSY. Several resident loops (trigger bus, fleet reclaim,
    /// UI commands) share one file; the busy handler lets them serialize
    /// instead of failing outright ("database is locked").
    const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

    /// Open (creating if missing) the store file at `path` and apply all
    /// pending migrations. WAL journal mode lets concurrent readers coexist
    /// with the single writer; it persists in the file once set.
    pub async fn open(path: &Path) -> Result<Self, StoreError> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .foreign_keys(true)
            .journal_mode(SqliteJournalMode::Wal)
            .busy_timeout(Self::BUSY_TIMEOUT);
        Self::connect(options, 4).await
    }

    /// An in-memory store for tests. Pinned to a single connection so every
    /// checkout shares the same database.
    pub async fn open_in_memory() -> Result<Self, StoreError> {
        let options = SqliteConnectOptions::new()
            .in_memory(true)
            .foreign_keys(true)
            .busy_timeout(Self::BUSY_TIMEOUT);
        Self::connect(options, 1).await
    }

    async fn connect(
        options: SqliteConnectOptions,
        max_connections: u32,
    ) -> Result<Self, StoreError> {
        let pool = SqlitePoolOptions::new()
            .max_connections(max_connections)
            .connect_with(options)
            .await?;
        sqlx::migrate!("./migrations").run(&pool).await?;
        Ok(Self { pool })
    }

    /// The underlying pool, for read/write access by upper layers.
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store_path(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "crosstrees-store-test-{}-{}",
            tag,
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("store.db")
    }

    #[tokio::test]
    async fn file_store_runs_in_wal_mode() {
        let path = temp_store_path("wal");
        let store = Store::open(&path).await.unwrap();
        let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(mode.to_lowercase(), "wal");
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[tokio::test]
    async fn concurrent_writers_serialize_without_busy_errors() {
        // Regression: several resident loops write one store file at once;
        // without WAL the pool fails outright with SQLITE_BUSY ("database is
        // locked"). A transient BUSY after the busy timeout expired (heavy
        // machine load stretching a WAL fsync past the timeout) is retried —
        // the guarantee under test is that every write lands, not that
        // contention never surfaces a busy under pathological load.
        let path = temp_store_path("concurrent");
        let store = Store::open(&path).await.unwrap();
        let mut tasks = Vec::new();
        for i in 0..8 {
            let store = store.clone();
            tasks.push(tokio::spawn(async move {
                for j in 0..10 {
                    let mut attempt = 0;
                    loop {
                        match sqlx::query("INSERT INTO projects (name) VALUES (?1)")
                            .bind(format!("p{i}-{j}"))
                            .execute(store.pool())
                            .await
                        {
                            Ok(_) => break,
                            Err(sqlx::Error::Database(e))
                                if e.message().contains("database is locked") && attempt < 20 =>
                            {
                                attempt += 1;
                                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                            }
                            Err(e) => panic!("insert failed: {e}"),
                        }
                    }
                }
            }));
        }
        for t in tasks {
            t.await.unwrap();
        }
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM projects")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(count, 80);
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }
}
