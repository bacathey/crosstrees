//! Hugging Face Hub discovery: find open-weight models for the local model
//! picker. The Hub is a model *repository* (files, versions, licenses) —
//! distinct from the runtimes that serve models (Ollama, LM Studio, …) and
//! from wire protocols (the OpenAI-compatible dialect). Crosstrees uses the
//! Hub's public REST API from here (never from the webview) so search and
//! file listing share the harness's TLS posture and error taxonomy.

use serde::{Deserialize, Serialize};

use crate::error::HarnessError;

const HF_API: &str = "https://huggingface.co/api";

/// File extensions crosstrees can host locally (llama.cpp-family runtimes).
const HOSTABLE_EXTENSIONS: &[&str] = &["gguf", "ggml"];

/// A model repository found on the Hub.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HfModel {
    /// Repository id, e.g. `bartowski/Llama-3.2-1B-Instruct-GGUF`.
    pub id: String,
    /// Downloads in the last 30 days (Hub-reported).
    pub downloads: u64,
    pub likes: u64,
    /// The repo's short description, when the Hub provides one.
    pub description: Option<String>,
}

/// One file in a model repository.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HfModelFile {
    /// Path within the repository.
    pub path: String,
    /// Size in bytes.
    pub size: u64,
}

/// A single model repository's Hub-reported metadata — secondary enrichment
/// for when a repo id is known: the safetensors parameter count grounds the
/// GGUF fingerprint's estimates, and the tag/license orient the operator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HfModelMetadata {
    /// Repository id, as requested (or as the Hub echoed it).
    pub id: String,
    /// Downloads in the last 30 days (Hub-reported).
    pub downloads: u64,
    pub likes: u64,
    /// The pipeline tag, e.g. `text-generation`.
    pub pipeline_tag: Option<String>,
    /// The license, when the card or config declares one.
    pub license: Option<String>,
    /// Total parameter count from the safetensors metadata.
    pub param_count: Option<u64>,
}

/// The license field arrives as a string or an array of strings (and can
/// appear in the card data rather than at the top level).
fn parse_license(v: &serde_json::Value) -> Option<String> {
    for source in [v, v.get("cardData").unwrap_or(v)] {
        for key in ["license", "license_name"] {
            match source.get(key) {
                Some(serde_json::Value::String(s)) if !s.is_empty() => {
                    return Some(s.clone());
                }
                Some(serde_json::Value::Array(items)) => {
                    if let Some(first) = items
                        .iter()
                        .filter_map(|i| i.as_str())
                        .find(|s| !s.is_empty() && *s != "Other")
                    {
                        return Some(first.to_string());
                    }
                }
                _ => {}
            }
        }
    }
    None
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn is_hostable(path: &str) -> bool {
    file_name(path)
        .rsplit('.')
        .next()
        .is_some_and(|ext| HOSTABLE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

/// Percent-encode a query-string value (reqwest's `query` helper needs the
/// serde feature this workspace doesn't pull; the alphabet is small).
fn url_encode(value: &str) -> String {
    let mut out = String::new();
    for b in value.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// A client over the Hub's public API. No authentication: search and public
/// repo metadata need none; gated models are the operator's account concern.
#[derive(Clone)]
pub struct HfClient {
    http: reqwest::Client,
    base_url: String,
}

impl Default for HfClient {
    fn default() -> Self {
        Self::new()
    }
}

impl HfClient {
    pub fn new() -> Self {
        Self {
            http: reqwest::Client::new(),
            base_url: HF_API.to_string(),
        }
    }

    /// Point the client at another API base (tests use a mock server).
    #[cfg(test)]
    fn with_base(mut self, base: &str) -> Self {
        self.base_url = base.to_string();
        self
    }

    /// Search the Hub, most-downloaded first.
    pub async fn search(&self, query: &str, limit: usize) -> Result<Vec<HfModel>, HarnessError> {
        let resp = self
            .http
            .get(format!(
                "{}/models?search={}&limit={}&sort=downloads&direction=-1",
                self.base_url,
                url_encode(query),
                limit
            ))
            .send()
            .await?;
        let status = resp.status();
        let body = resp.text().await?;
        if !status.is_success() {
            return Err(HarnessError::Provider {
                status: status.as_u16(),
                body,
            });
        }
        serde_json::from_str(&body).map_err(HarnessError::Parse)
    }

    /// A repository's metadata: parameter counts, tag, license, popularity.
    /// Best-effort per field — the Hub's shape drifts between API versions.
    pub async fn model_metadata(&self, repo_id: &str) -> Result<HfModelMetadata, HarnessError> {
        let resp = self
            .http
            .get(format!(
                "{}/models/{repo_id}?expand[]=safetensors",
                self.base_url
            ))
            .send()
            .await?;
        let status = resp.status();
        let body = resp.text().await?;
        if !status.is_success() {
            return Err(HarnessError::Provider {
                status: status.as_u16(),
                body,
            });
        }
        let v: serde_json::Value = serde_json::from_str(&body).map_err(HarnessError::Parse)?;
        Ok(HfModelMetadata {
            id: v
                .get("id")
                .and_then(|i| i.as_str())
                .unwrap_or(repo_id)
                .to_string(),
            downloads: v.get("downloads").and_then(|d| d.as_u64()).unwrap_or(0),
            likes: v.get("likes").and_then(|d| d.as_u64()).unwrap_or(0),
            pipeline_tag: v
                .get("pipeline_tag")
                .and_then(|t| t.as_str())
                .map(str::to_string),
            license: parse_license(&v),
            param_count: v
                .get("safetensors")
                .and_then(|s| s.get("total"))
                .and_then(|t| t.as_u64()),
        })
    }

    /// The hostable model files (GGUF/GGML) in a repository, smallest first
    /// so quantization choices read top-down.
    pub async fn files(&self, repo_id: &str) -> Result<Vec<HfModelFile>, HarnessError> {
        let resp = self
            .http
            .get(format!(
                "{}/models/{repo_id}/tree/main?recursive=true",
                self.base_url
            ))
            .send()
            .await?;
        let status = resp.status();
        let body = resp.text().await?;
        if !status.is_success() {
            return Err(HarnessError::Provider {
                status: status.as_u16(),
                body,
            });
        }
        let entries: Vec<serde_json::Value> =
            serde_json::from_str(&body).map_err(HarnessError::Parse)?;
        let mut files: Vec<HfModelFile> = entries
            .iter()
            .filter_map(|e| {
                let path = e.get("path")?.as_str()?.to_string();
                if !is_hostable(&path)
                    || e.get("type").and_then(|t| t.as_str()) == Some("directory")
                {
                    return None;
                }
                Some(HfModelFile {
                    path,
                    size: e.get("size").and_then(|s| s.as_u64()).unwrap_or(0),
                })
            })
            .collect();
        files.sort_by_key(|f| f.size);
        Ok(files)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn client_at(uri: &str) -> HfClient {
        // reqwest here is `rustls-no-provider`: the ring bootstrap must run
        // before any client is built (same posture as the providers).
        crate::tls::ensure_ring_provider();
        HfClient::new().with_base(uri)
    }

    #[tokio::test]
    async fn search_parses_hub_results() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {
                    "id": "bartowski/Llama-3.2-1B-Instruct-GGUF",
                    "downloads": 12345,
                    "likes": 67,
                    "description": "Quantized Llama 3.2 1B"
                },
                {
                    "id": "someone/small-model",
                    "downloads": 10,
                    "likes": 1,
                    "description": null
                }
            ])))
            .mount(&server)
            .await;
        let client = client_at(&format!("{}/api", server.uri()));
        let models = client.search("llama", 20).await.expect("search");
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "bartowski/Llama-3.2-1B-Instruct-GGUF");
        assert_eq!(models[0].downloads, 12345);
        assert_eq!(models[1].description, None);
    }

    #[tokio::test]
    async fn search_reports_provider_errors() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/models"))
            .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
            .mount(&server)
            .await;
        let err = client_at(&format!("{}/api", server.uri()))
            .search("llama", 20)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("500"), "{err}");
    }

    #[tokio::test]
    async fn files_lists_only_hostable_files_smallest_first() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/models/some/repo/tree/main"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {"type": "file", "path": "model-00001-of-00002.gguf", "size": 900},
                {"type": "file", "path": "README.md", "size": 100},
                {"type": "file", "path": "config.json", "size": 50},
                {"type": "directory", "path": "snapshots", "size": 0},
                {"type": "file", "path": "small.gguf", "size": 100}
            ])))
            .mount(&server)
            .await;
        let files = client_at(&format!("{}/api", server.uri()))
            .files("some/repo")
            .await
            .expect("files");
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].path, "small.gguf");
        assert_eq!(files[1].path, "model-00001-of-00002.gguf");
    }

    #[tokio::test]
    async fn model_metadata_parses_params_license_and_tag() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/models/some/repo"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "some/repo",
                "downloads": 4242,
                "likes": 90,
                "pipeline_tag": "text-generation",
                "cardData": {"license": ["mit", "Other"]},
                "safetensors": {"total": 1_234_567_890, "parameters": {"F16": {"total": 1}}}
            })))
            .mount(&server)
            .await;
        let meta = client_at(&format!("{}/api", server.uri()))
            .model_metadata("some/repo")
            .await
            .expect("metadata");
        assert_eq!(meta.id, "some/repo");
        assert_eq!(meta.downloads, 4242);
        assert_eq!(meta.pipeline_tag.as_deref(), Some("text-generation"));
        assert_eq!(meta.license.as_deref(), Some("mit"));
        assert_eq!(meta.param_count, Some(1_234_567_890));
    }

    #[tokio::test]
    async fn model_metadata_degrades_to_defaults_on_sparse_repos() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/models/other/repo"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "other/repo"
            })))
            .mount(&server)
            .await;
        let meta = client_at(&format!("{}/api", server.uri()))
            .model_metadata("other/repo")
            .await
            .expect("metadata");
        assert_eq!(meta.id, "other/repo");
        assert_eq!(meta.downloads, 0);
        assert_eq!(meta.pipeline_tag, None);
        assert_eq!(meta.license, None);
        assert_eq!(meta.param_count, None);
    }

    #[tokio::test]
    async fn model_metadata_reports_provider_errors() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/models/gated/repo"))
            .respond_with(ResponseTemplate::new(401).set_body_string("gated"))
            .mount(&server)
            .await;
        let err = client_at(&format!("{}/api", server.uri()))
            .model_metadata("gated/repo")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("401"), "{err}");
    }

    #[test]
    fn hostable_extensions_are_recognized() {
        assert!(is_hostable("a/b/model.Q4_K_M.gguf"));
        assert!(is_hostable("MODEL.GGML"));
        assert!(!is_hostable("README.md"));
        assert!(!is_hostable("pytorch_model.bin"));
    }
}
