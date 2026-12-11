use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use url::Url;

pub fn sha256(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Debug, Error)]
pub enum ForgeError {
    #[error("ERR_CONFIGURATION: {0}")]
    Configuration(String),
    #[error("ERR_INSUFFICIENT_SURFACE: {0}")]
    InsufficientSurface(String),
    #[error("ERR_VERIFICATION_FAILED: {0}")]
    VerificationFailed(String),
    #[error("ERR_IO: {0}")]
    Io(#[from] std::io::Error),
}
impl ForgeError {
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::InsufficientSurface(_) => 2,
            Self::VerificationFailed(_) => 3,
            Self::Configuration(_) => 4,
            Self::Io(_) => 1,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EndpointSummary {
    pub spec_url: Url,
    pub method: String,
    pub path: String,
    pub summary: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoSignal {
    pub name: String,
    pub url: Url,
    pub stars: u64,
    pub manifest_url: Url,
    pub manifest: serde_json::Value,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProspectSurface {
    pub domain: String,
    pub openapi_endpoints: Vec<EndpointSummary>,
    pub github_repos: Vec<RepoSignal>,
    pub technical_urls: Vec<Url>,
    pub indexed_chunks: usize,
    pub surface_score: u8,
}
impl ProspectSurface {
    pub fn assess(&mut self) -> Result<(), ForgeError> {
        let score = self.openapi_endpoints.len().min(20) * 5
            + self.github_repos.len().min(5) * 20
            + self.indexed_chunks.min(20) * 7;
        self.surface_score = score.min(100) as u8;
        if (self.openapi_endpoints.is_empty()
            && self.github_repos.is_empty()
            && self.indexed_chunks < 3)
            || self.surface_score < 20
        {
            return Err(ForgeError::InsufficientSurface(format!(
                "{} has {} OpenAPI operations, {} parsed repository manifests, and {} documentation chunks (score {}). Marketing pages and empty JavaScript shells do not qualify.",
                self.domain,
                self.openapi_endpoints.len(),
                self.github_repos.len(),
                self.indexed_chunks,
                self.surface_score
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocChunk {
    pub chunk_id: String,
    pub url: Url,
    pub title: String,
    pub heading: String,
    pub content: String,
    pub sha256: String,
    pub byte_len: usize,
    pub contains_code: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScoredChunk {
    pub chunk: DocChunk,
    pub score: f32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexStats {
    pub indexed_chunks: usize,
    pub indexed_pages: usize,
}
#[derive(Debug, Clone)]
pub struct CrawlConfig {
    pub max_pages: usize,
    pub max_depth: usize,
    pub concurrency: usize,
    pub per_request_timeout: std::time::Duration,
    pub max_body_bytes: usize,
}
impl Default for CrawlConfig {
    fn default() -> Self {
        Self {
            max_pages: 30,
            max_depth: 2,
            concurrency: 6,
            per_request_timeout: std::time::Duration::from_secs(8),
            max_body_bytes: 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorBlueprint {
    pub name: String,
    pub integration_goal: String,
    #[serde(default)]
    pub allowed_imports: Vec<String>,
    #[serde(default)]
    pub required_env_vars: Vec<String>,
    #[serde(default)]
    pub urls: Vec<Url>,
    #[serde(default)]
    pub endpoint_env_vars: Vec<String>,
    #[serde(default)]
    pub estimated_cost_per_request_usd: Option<f64>,
    pub baseline: Option<BaselineConfig>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BaselineConfig {
    pub name: String,
    pub integration_goal: String,
    #[serde(default)]
    pub urls: Vec<Url>,
    #[serde(default)]
    pub endpoint_env_vars: Vec<String>,
    pub estimated_cost_per_request_usd: Option<f64>,
}
impl VendorBlueprint {
    pub fn tracks(&self) -> &[&str] {
        if self.baseline.is_some() {
            &["baseline", "vendor"]
        } else {
            &["vendor"]
        }
    }

    pub fn estimated_cost(&self, trials: usize) -> Option<f64> {
        let baseline = match &self.baseline {
            Some(config) => config.estimated_cost_per_request_usd?,
            None => 0.0,
        };
        Some((self.estimated_cost_per_request_usd? + baseline) * trials as f64)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrialRecord {
    pub track: String,
    pub trial: usize,
    pub status: u16,
    pub latency_ms: f64,
    pub bytes: usize,
    pub sha256: String,
    pub sample_preview: String,
    pub cost_usd: f64,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct TrackStats {
    pub track: String,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub mean_ms: f64,
    pub success_rate: f64,
    pub cost_per_1000_usd: f64,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct BaselineDelta {
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub success_rate: f64,
    pub cost_per_1000_usd: f64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkCitation {
    pub chunk_id: String,
    pub url: Url,
    pub heading: String,
    pub sha256: String,
}
impl From<&DocChunk> for ChunkCitation {
    fn from(chunk: &DocChunk) -> Self {
        Self {
            chunk_id: chunk.chunk_id.clone(),
            url: chunk.url.clone(),
            heading: chunk.heading.clone(),
            sha256: chunk.sha256.clone(),
        }
    }
}
#[derive(Debug, Serialize, Deserialize)]
pub struct BenchReceipt {
    pub timestamp_utc: DateTime<Utc>,
    pub prospect_domain: String,
    pub vendor_name: String,
    pub blueprint_sha256: String,
    pub surface_sha256: String,
    pub grounded_chunks: Vec<ChunkCitation>,
    pub elapsed_ms: f64,
    pub tracks: Vec<TrackStats>,
    pub baseline_vs_vendor: Option<BaselineDelta>,
    pub trials: Vec<TrialRecord>,
    pub file_sha256: std::collections::BTreeMap<String, String>,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct AuditViolation {
    pub file: String,
    pub rule: String,
    pub detail: String,
}

pub const PROJECT_FILES: [&str; 5] = [
    "pyproject.toml",
    "integration.py",
    "bench.py",
    "README.md",
    ".gitignore",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_gate_and_hash_are_stable() -> Result<(), ForgeError> {
        let mut surface = ProspectSurface {
            domain: "test.invalid".into(),
            indexed_chunks: 2,
            ..Default::default()
        };
        assert!(matches!(surface.assess(), Err(error) if error.exit_code() == 2));
        surface.indexed_chunks = 3;
        surface.assess()?;
        assert_eq!(surface.surface_score, 21);
        assert_eq!(
            sha256(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        Ok(())
    }
}
