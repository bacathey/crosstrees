//! crosstrees-store — SQLite persistence via sqlx: schema, migrations, event log.
//! Must not depend on Tauri (ADR 0002/0018).
//!
//! The store is intentionally thin: it owns the schema and the migration
//! pipeline, and hands out the pool. Repository-level APIs land with the
//! phases that need them (no speculative surface).

pub mod control_plane;
pub mod fleet;
pub mod repo;

use std::path::Path;

use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};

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
}

/// A Crosstrees installation store: a migrated SQLite pool.
#[derive(Clone)]
pub struct Store {
    pool: SqlitePool,
}

impl Store {
    /// Open (creating if missing) the store file at `path` and apply all
    /// pending migrations.
    pub async fn open(path: &Path) -> Result<Self, StoreError> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .foreign_keys(true);
        Self::connect(options, 4).await
    }

    /// An in-memory store for tests. Pinned to a single connection so every
    /// checkout shares the same database.
    pub async fn open_in_memory() -> Result<Self, StoreError> {
        let options = SqliteConnectOptions::new()
            .in_memory(true)
            .foreign_keys(true);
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
