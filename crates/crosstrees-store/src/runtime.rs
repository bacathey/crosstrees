//! Model runtime persistence (intelligent model loading, ADR 0035): the
//! per-model tuning profile and the log of load attempts. Profiles are keyed
//! by model path — a model's boot configuration is a fact about that file on
//! this rig, global across projects. The store owns plain SQL shapes (TEXT
//! gpu_layers dialect, JSON string arrays); mapping to the harness's
//! `Tuning` type happens in the shell layer that consumes them.

use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::{Store, StoreError};

/// One model's stored runtime profile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelRuntimeProfile {
    /// Row id.
    pub id: i64,
    /// The model file this profile configures.
    pub model_path: String,
    /// `llama_cpp` | `ollama` | …
    pub engine_kind: String,
    /// Recommended context size.
    pub ctx_size: u32,
    /// `'all'` | `'none'` | a bare number of layers.
    pub gpu_layers: String,
    /// CPU threads.
    pub threads: u32,
    /// Flash attention requested.
    pub flash_attn: bool,
    /// OS memory lock requested.
    pub memory_lock: bool,
    /// mmap for weights.
    pub mmap: bool,
    /// Extra engine flags, verbatim.
    pub extra_flags: Vec<String>,
    /// `'auto'` (recommended) | `'manual'` (operator-tuned; wins over auto).
    pub source: String,
    /// Why these numbers — the rationale trail.
    pub rationale: Vec<String>,
    /// Creation timestamp (UTC, store default).
    pub created_at: String,
    /// Last update timestamp (UTC, store default).
    pub updated_at: String,
}

/// One recorded engine load attempt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelLoadRecord {
    /// Row id.
    pub id: i64,
    /// The model file that was booted.
    pub model_path: String,
    /// The engine that attempted the boot.
    pub engine_kind: String,
    /// `'ok'` | `'failed'`.
    pub outcome: String,
    /// How long the attempt ran before its verdict.
    pub duration_ms: i64,
    /// Failure message (empty on success).
    pub message: String,
    /// The flags the engine was booted with.
    pub flags: Vec<String>,
    /// Timestamp (UTC, store default).
    pub created_at: String,
}

/// What to persist for a load attempt.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadOutcome {
    /// The model file booted.
    pub model_path: String,
    /// The engine that attempted the boot.
    pub engine_kind: String,
    /// Whether the engine came up healthy.
    pub ok: bool,
    /// Elapsed milliseconds.
    pub duration_ms: i64,
    /// Failure message (ignored on success).
    pub message: String,
    /// The flags the engine was booted with.
    pub flags: Vec<String>,
}

fn bool_i(b: bool) -> i64 {
    i64::from(b)
}

fn json_list(v: &[String]) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "[]".into())
}

impl Store {
    /// Insert or replace a model's runtime profile. A manual save over an
    /// auto recommendation and vice versa — the profile is the model's
    /// current configuration, not a history of them.
    pub async fn save_model_runtime_profile(
        &self,
        profile: &ModelRuntimeProfile,
    ) -> Result<ModelRuntimeProfile, StoreError> {
        let sql = if self
            .model_runtime_profile(&profile.model_path)
            .await?
            .is_some()
        {
            sqlx::query(
                "UPDATE model_runtime_profiles SET
                    engine_kind = ?2, ctx_size = ?3, gpu_layers = ?4, threads = ?5,
                    flash_attn = ?6, memory_lock = ?7, mmap = ?8, extra_flags = ?9,
                    source = ?10, rationale = ?11, updated_at = datetime('now')
                 WHERE model_path = ?1",
            )
        } else {
            sqlx::query(
                "INSERT INTO model_runtime_profiles
                    (model_path, engine_kind, ctx_size, gpu_layers, threads,
                     flash_attn, memory_lock, mmap, extra_flags, source, rationale)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            )
        };
        sql.bind(&profile.model_path)
            .bind(&profile.engine_kind)
            .bind(i64::from(profile.ctx_size))
            .bind(&profile.gpu_layers)
            .bind(i64::from(profile.threads))
            .bind(bool_i(profile.flash_attn))
            .bind(bool_i(profile.memory_lock))
            .bind(bool_i(profile.mmap))
            .bind(json_list(&profile.extra_flags))
            .bind(&profile.source)
            .bind(json_list(&profile.rationale))
            .execute(self.pool())
            .await?;
        self.model_runtime_profile(&profile.model_path)
            .await?
            .ok_or_else(|| StoreError::NotFound(profile.model_path.clone()))
    }

    /// A model's stored profile, if one exists.
    pub async fn model_runtime_profile(
        &self,
        model_path: &str,
    ) -> Result<Option<ModelRuntimeProfile>, StoreError> {
        let row = sqlx::query(
            "SELECT id, model_path, engine_kind, ctx_size, gpu_layers, threads,
                    flash_attn, memory_lock, mmap, extra_flags, source, rationale,
                    created_at, updated_at
             FROM model_runtime_profiles WHERE model_path = ?1",
        )
        .bind(model_path)
        .fetch_optional(self.pool())
        .await?;
        row.map(|r| {
            Ok(ModelRuntimeProfile {
                id: r.try_get("id")?,
                model_path: r.try_get("model_path")?,
                engine_kind: r.try_get("engine_kind")?,
                ctx_size: r.try_get::<i64, _>("ctx_size")? as u32,
                gpu_layers: r.try_get("gpu_layers")?,
                threads: r.try_get::<i64, _>("threads")? as u32,
                flash_attn: r.try_get::<i64, _>("flash_attn")? != 0,
                memory_lock: r.try_get::<i64, _>("memory_lock")? != 0,
                mmap: r.try_get::<i64, _>("mmap")? != 0,
                extra_flags: serde_json::from_str(&r.try_get::<String, _>("extra_flags")?)
                    .unwrap_or_default(),
                source: r.try_get("source")?,
                rationale: serde_json::from_str(&r.try_get::<String, _>("rationale")?)
                    .unwrap_or_default(),
                created_at: r.try_get("created_at")?,
                updated_at: r.try_get("updated_at")?,
            })
        })
        .transpose()
    }

    /// Record one load attempt against the log.
    pub async fn record_model_load(
        &self,
        outcome: &LoadOutcome,
    ) -> Result<ModelLoadRecord, StoreError> {
        sqlx::query(
            "INSERT INTO model_load_history
                (model_path, engine_kind, outcome, duration_ms, message, flags)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .bind(&outcome.model_path)
        .bind(&outcome.engine_kind)
        .bind(if outcome.ok { "ok" } else { "failed" })
        .bind(outcome.duration_ms.max(0))
        .bind(&outcome.message)
        .bind(json_list(&outcome.flags))
        .execute(self.pool())
        .await?;
        let id = sqlx::query_scalar::<_, i64>("SELECT last_insert_rowid()")
            .fetch_one(self.pool())
            .await?;
        Ok(ModelLoadRecord {
            id,
            model_path: outcome.model_path.clone(),
            engine_kind: outcome.engine_kind.clone(),
            outcome: if outcome.ok { "ok" } else { "failed" }.to_string(),
            duration_ms: outcome.duration_ms.max(0),
            message: outcome.message.clone(),
            flags: outcome.flags.clone(),
            created_at: String::new(),
        })
    }

    /// The most recent load attempts across every model, newest first — the
    /// engines panel's activity feed.
    pub async fn recent_model_loads(&self, limit: i64) -> Result<Vec<ModelLoadRecord>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, model_path, engine_kind, outcome, duration_ms, message,
                    flags, created_at
             FROM model_load_history
             ORDER BY id DESC
             LIMIT ?1",
        )
        .bind(limit.max(1))
        .fetch_all(self.pool())
        .await?;
        rows.iter()
            .map(|r| {
                Ok(ModelLoadRecord {
                    id: r.try_get("id")?,
                    model_path: r.try_get("model_path")?,
                    engine_kind: r.try_get("engine_kind")?,
                    outcome: r.try_get("outcome")?,
                    duration_ms: r.try_get("duration_ms")?,
                    message: r.try_get("message")?,
                    flags: serde_json::from_str(&r.try_get::<String, _>("flags")?)
                        .unwrap_or_default(),
                    created_at: r.try_get("created_at")?,
                })
            })
            .collect()
    }

    /// A model's most recent load records, newest first (the tuning surface's
    /// evidence trail).
    pub async fn model_load_history(
        &self,
        model_path: &str,
        limit: i64,
    ) -> Result<Vec<ModelLoadRecord>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, model_path, engine_kind, outcome, duration_ms, message,
                    flags, created_at
             FROM model_load_history
             WHERE model_path = ?1
             ORDER BY id DESC
             LIMIT ?2",
        )
        .bind(model_path)
        .bind(limit.max(1))
        .fetch_all(self.pool())
        .await?;
        rows.iter()
            .map(|r| {
                Ok(ModelLoadRecord {
                    id: r.try_get("id")?,
                    model_path: r.try_get("model_path")?,
                    engine_kind: r.try_get("engine_kind")?,
                    outcome: r.try_get("outcome")?,
                    duration_ms: r.try_get("duration_ms")?,
                    message: r.try_get("message")?,
                    flags: serde_json::from_str(&r.try_get::<String, _>("flags")?)
                        .unwrap_or_default(),
                    created_at: r.try_get("created_at")?,
                })
            })
            .collect()
    }

    /// Every model with a stored profile, oldest first — the settings
    /// surface's inventory.
    pub async fn model_runtime_profiles(&self) -> Result<Vec<ModelRuntimeProfile>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, model_path, engine_kind, ctx_size, gpu_layers, threads,
                    flash_attn, memory_lock, mmap, extra_flags, source, rationale,
                    created_at, updated_at
             FROM model_runtime_profiles ORDER BY id ASC",
        )
        .fetch_all(self.pool())
        .await?;
        rows.iter()
            .map(|r| {
                Ok(ModelRuntimeProfile {
                    id: r.try_get("id")?,
                    model_path: r.try_get("model_path")?,
                    engine_kind: r.try_get("engine_kind")?,
                    ctx_size: r.try_get::<i64, _>("ctx_size")? as u32,
                    gpu_layers: r.try_get("gpu_layers")?,
                    threads: r.try_get::<i64, _>("threads")? as u32,
                    flash_attn: r.try_get::<i64, _>("flash_attn")? != 0,
                    memory_lock: r.try_get::<i64, _>("memory_lock")? != 0,
                    mmap: r.try_get::<i64, _>("mmap")? != 0,
                    extra_flags: serde_json::from_str(&r.try_get::<String, _>("extra_flags")?)
                        .unwrap_or_default(),
                    source: r.try_get("source")?,
                    rationale: serde_json::from_str(&r.try_get::<String, _>("rationale")?)
                        .unwrap_or_default(),
                    created_at: r.try_get("created_at")?,
                    updated_at: r.try_get("updated_at")?,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(path: &str, source: &str) -> ModelRuntimeProfile {
        ModelRuntimeProfile {
            id: 0,
            model_path: path.into(),
            engine_kind: "llama_cpp".into(),
            ctx_size: 8_192,
            gpu_layers: "all".into(),
            threads: 8,
            flash_attn: true,
            memory_lock: true,
            mmap: true,
            extra_flags: vec!["--no-webui".into()],
            source: source.into(),
            rationale: vec!["Weights + 8k KV fit in VRAM.".into()],
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[tokio::test]
    async fn a_profile_round_trips_through_the_store() {
        let store = Store::open_in_memory().await.unwrap();
        let saved = store
            .save_model_runtime_profile(&profile("/models/a.gguf", "auto"))
            .await
            .unwrap();
        assert_eq!(saved.source, "auto");
        assert!(!saved.created_at.is_empty());

        let loaded = store
            .model_runtime_profile("/models/a.gguf")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(loaded.ctx_size, 8_192);
        assert_eq!(loaded.gpu_layers, "all");
        assert_eq!(loaded.threads, 8);
        assert!(loaded.flash_attn);
        assert!(loaded.memory_lock);
        assert!(loaded.mmap);
        assert_eq!(loaded.extra_flags, vec!["--no-webui".to_string()]);
        assert_eq!(loaded.rationale.len(), 1);
    }

    #[tokio::test]
    async fn saving_twice_updates_in_place() {
        let store = Store::open_in_memory().await.unwrap();
        let p = profile("/models/a.gguf", "auto");
        let first = store.save_model_runtime_profile(&p).await.unwrap();

        let mut tuned = p;
        tuned.ctx_size = 4_096;
        tuned.gpu_layers = "24".into();
        tuned.source = "manual".into();
        let second = store.save_model_runtime_profile(&tuned).await.unwrap();

        // Same row, updated fields.
        assert_eq!(second.id, first.id);
        assert_eq!(second.ctx_size, 4_096);
        assert_eq!(second.gpu_layers, "24");
        assert_eq!(second.source, "manual");
        // And exactly one profile row for the path.
        assert_eq!(store.model_runtime_profiles().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn an_unknown_model_has_no_profile() {
        let store = Store::open_in_memory().await.unwrap();
        assert!(store
            .model_runtime_profile("/models/missing.gguf")
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn load_history_records_outcomes_newest_first() {
        let store = Store::open_in_memory().await.unwrap();
        store
            .record_model_load(&LoadOutcome {
                model_path: "/models/a.gguf".into(),
                engine_kind: "llama_cpp".into(),
                ok: false,
                duration_ms: 1_200,
                message: "engine died during load".into(),
                flags: vec!["-c".into(), "8192".into()],
            })
            .await
            .unwrap();
        store
            .record_model_load(&LoadOutcome {
                model_path: "/models/a.gguf".into(),
                engine_kind: "llama_cpp".into(),
                ok: true,
                duration_ms: 3_400,
                message: String::new(),
                flags: vec!["-c".into(), "4096".into()],
            })
            .await
            .unwrap();
        // Noise for a different model must not leak in.
        store
            .record_model_load(&LoadOutcome {
                model_path: "/models/b.gguf".into(),
                engine_kind: "ollama".into(),
                ok: true,
                duration_ms: 100,
                message: String::new(),
                flags: vec![],
            })
            .await
            .unwrap();

        let history = store
            .model_load_history("/models/a.gguf", 10)
            .await
            .unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].outcome, "ok");
        assert_eq!(history[0].duration_ms, 3_400);
        assert_eq!(history[1].outcome, "failed");
        assert_eq!(history[1].message, "engine died during load");
        assert_eq!(history[1].flags, vec!["-c".to_string(), "8192".to_string()]);
    }

    #[tokio::test]
    async fn recent_loads_span_every_model_newest_first() {
        let store = Store::open_in_memory().await.unwrap();
        store
            .record_model_load(&LoadOutcome {
                model_path: "/models/a.gguf".into(),
                engine_kind: "llama_cpp".into(),
                ok: true,
                duration_ms: 100,
                message: String::new(),
                flags: vec![],
            })
            .await
            .unwrap();
        store
            .record_model_load(&LoadOutcome {
                model_path: "/models/b.gguf".into(),
                engine_kind: "llama_cpp".into(),
                ok: false,
                duration_ms: 200,
                message: "oom".into(),
                flags: vec![],
            })
            .await
            .unwrap();

        let recent = store.recent_model_loads(10).await.unwrap();
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].model_path, "/models/b.gguf");
        assert_eq!(recent[0].outcome, "failed");
        assert_eq!(recent[1].model_path, "/models/a.gguf");
        assert_eq!(recent[1].outcome, "ok");

        // The limit trims from the oldest end of the feed.
        assert_eq!(store.recent_model_loads(1).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn load_history_respects_the_limit() {
        let store = Store::open_in_memory().await.unwrap();
        for i in 0..5 {
            store
                .record_model_load(&LoadOutcome {
                    model_path: "/models/a.gguf".into(),
                    engine_kind: "llama_cpp".into(),
                    ok: i % 2 == 0,
                    duration_ms: i,
                    message: String::new(),
                    flags: vec![],
                })
                .await
                .unwrap();
        }
        let history = store.model_load_history("/models/a.gguf", 2).await.unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].duration_ms, 4);
        assert_eq!(history[1].duration_ms, 3);
    }
}
