use anyhow::{Context, Result, bail, ensure};
use poc_core::{ForgeError, PROJECT_FILES, ProspectSurface, ScoredChunk, VendorBlueprint};
use poc_verify::{RuntimeEnv, VerifiedRun};
use reqwest::{Client, Url, redirect::Policy};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::Path,
    time::Duration,
};

pub const SYSTEM_PROMPT: &str = include_str!("system.txt");
mod structured;
pub use structured::build as synthesize_structured;

pub fn ground(root: &Path, blueprint: &VendorBlueprint) -> Result<Vec<ScoredChunk>> {
    let queries = [
        "authentication api key header",
        "endpoints schema request response",
        &blueprint.integration_goal,
    ];
    let mut sets = queries
        .iter()
        .map(|query| poc_index::query_index(root, query, 8).map(Vec::into_iter))
        .collect::<Result<Vec<_>>>()?;
    let mut chosen = Vec::new();
    let mut seen = HashSet::new();
    let canonical: HashSet<_> = sets
        .iter()
        .flat_map(|hits| hits.as_slice())
        .filter(|hit| !hit.chunk.url.path().trim_end_matches('/').ends_with(".md"))
        .map(|hit| poc_index::canonical_key(&hit.chunk.url))
        .collect();
    for _ in 0..8 {
        for hits in &mut sets {
            if let Some(hit) = hits.find(|hit| {
                let suffix = hit.chunk.url.path().trim_end_matches('/').ends_with(".md");
                (!suffix || !canonical.contains(&poc_index::canonical_key(&hit.chunk.url)))
                    && seen.insert(hit.chunk.sha256.clone())
            }) {
                chosen.push(hit);
                if chosen.len() == 8 {
                    return Ok(chosen);
                }
            }
        }
    }
    Ok(chosen)
}

pub struct SynthClient {
    anthro: bool,
    json_mode: bool,
    client: Client,
    endpoint: Url,
    model: String,
    key: String,
}

fn completion_endpoint(base: &str, anthropic: bool) -> Result<Url> {
    let mut endpoint =
        Url::parse(base).map_err(|_| anyhow::anyhow!("invalid POC_SYNTH_BASE_URL"))?;
    ensure!(
        endpoint.scheme() == "https"
            && endpoint.host_str().is_some()
            && endpoint.username().is_empty()
            && endpoint.password().is_none()
            && endpoint.query().is_none()
            && endpoint.fragment().is_none(),
        "synthesis base must be an HTTPS URL without user credentials, query, or fragment"
    );
    let route = if anthropic {
        "/messages"
    } else {
        "/chat/completions"
    };
    let mut path = endpoint.path().trim_end_matches('/').to_owned();
    if !path.ends_with(route) {
        let has_api_base =
            path.ends_with("/v1") || (!anthropic && path.ends_with("/v1beta/openai"));
        if !has_api_base {
            path.push_str("/v1");
        }
        path.push_str(route);
    }
    endpoint.set_path(&path);
    Ok(endpoint)
}

impl SynthClient {
    pub fn from_env() -> Result<Self> {
        let provider = std::env::var("POC_SYNTH_PROVIDER").unwrap_or_else(|_| "openai".into());
        let (anthro, default_base, default_model, key_name) = match provider.as_str() {
            "openai" => (
                false,
                "https://api.openai.com",
                "gpt-4.1-mini",
                "OPENAI_API_KEY",
            ),
            "anthropic" => (
                true,
                "https://api.anthropic.com",
                "claude-sonnet-4-6",
                "ANTHROPIC_API_KEY",
            ),
            "openrouter" => (
                false,
                "https://openrouter.ai/api/v1",
                "openrouter/free",
                "OPENROUTER_API_KEY",
            ),
            "groq" => (
                false,
                "https://api.groq.com/openai/v1",
                "openai/gpt-oss-20b",
                "GROQ_API_KEY",
            ),
            "gemini" => (
                false,
                "https://generativelanguage.googleapis.com/v1beta/openai/",
                "gemini-3.8-flash",
                "GEMINI_API_KEY",
            ),
            _ => bail!("POC_SYNTH_PROVIDER must be openai, anthropic, openrouter, groq, or gemini"),
        };
        let key = std::env::var("POC_SYNTH_API_KEY")
            .or_else(|_| std::env::var(key_name))
            .ok()
            .filter(|key| !key.trim().is_empty())
            .with_context(|| format!("set POC_SYNTH_API_KEY or {key_name}"))?;
        let base = std::env::var("POC_SYNTH_BASE_URL").unwrap_or_else(|_| default_base.into());
        let model = std::env::var("POC_SYNTH_MODEL").unwrap_or_else(|_| default_model.into());
        let json_mode = match std::env::var("POC_SYNTH_JSON_MODE").as_deref() {
            Ok("1") => true,
            Ok("0") | Err(std::env::VarError::NotPresent) => false,
            _ => bail!("POC_SYNTH_JSON_MODE must be 0 or 1"),
        };
        Self::new(key, &base, model, anthro, json_mode, 90)
    }

    /// Build a client for OpenRouter, using the free router by default.
    pub fn for_openrouter(key: String) -> Result<Self> {
        let model = std::env::var("POC_SYNTH_MODEL").unwrap_or_else(|_| "openrouter/free".into());
        Self::new(key, "https://openrouter.ai/api/v1", model, false, true, 240)
    }

    pub fn from_detected(provider: &str, key: String) -> Result<Self> {
        let (base, model, anthro, json) = match provider {
            "openrouter" => return Self::for_openrouter(key),
            "groq" => (
                "https://api.groq.com/openai/v1",
                "openai/gpt-oss-20b",
                false,
                true,
            ),
            "gemini" => (
                "https://generativelanguage.googleapis.com/v1beta/openai/",
                "gemini-3.8-flash",
                false,
                true,
            ),
            "openai" => ("https://api.openai.com", "gpt-4.1-mini", false, false),
            "anthropic" => (
                "https://api.anthropic.com",
                "claude-sonnet-4-6",
                true,
                false,
            ),
            _ => bail!("unknown synthesis provider"),
        };
        let model = std::env::var("POC_SYNTH_MODEL").unwrap_or_else(|_| model.into());
        Self::new(key, base, model, anthro, json, 90)
    }

    pub fn provider_name(&self) -> &str {
        self.endpoint.host_str().unwrap_or("configured provider")
    }

    pub fn runtime_env(&self, blueprint: &VendorBlueprint) -> Result<RuntimeEnv> {
        let key_name = if self.endpoint.host_str() == Some("openrouter.ai") {
            "OPENROUTER_API_KEY"
        } else {
            "POC_SYNTH_API_KEY"
        };
        RuntimeEnv::collect_with_secret(blueprint, Some((key_name, &self.key)))
    }

    /// Check a newly entered OpenRouter credential without generating a completion.
    pub async fn check_openrouter_key(&self) -> Result<()> {
        ensure!(
            self.endpoint.host_str() == Some("openrouter.ai"),
            "the credential check requires an OpenRouter client"
        );
        let status = self
            .client
            .get("https://openrouter.ai/api/v1/key")
            .bearer_auth(&self.key)
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .context("checking the OpenRouter key")?
            .status();
        ensure!(
            status.is_success(),
            "OpenRouter key check returned HTTP {status}"
        );
        Ok(())
    }

    fn new(
        key: String,
        base: &str,
        model: String,
        anthro: bool,
        json_mode: bool,
        default_timeout: u64,
    ) -> Result<Self> {
        let endpoint = completion_endpoint(base, anthro)?;
        ensure!(!model.trim().is_empty(), "POC_SYNTH_MODEL cannot be empty");
        let timeout = std::env::var("POC_SYNTH_TIMEOUT_SECS")
            .ok()
            .map(|value| value.parse::<u64>())
            .transpose()
            .context("POC_SYNTH_TIMEOUT_SECS must be a whole number")?
            .unwrap_or(default_timeout);
        ensure!(
            (1..=300).contains(&timeout),
            "POC_SYNTH_TIMEOUT_SECS must be between 1 and 300"
        );
        let client = Client::builder()
            .tls_backend_native()
            .redirect(Policy::none())
            .timeout(Duration::from_secs(timeout))
            .build()?;
        Ok(Self {
            anthro,
            json_mode,
            client,
            endpoint,
            key,
            model,
        })
    }

    async fn generate(&self, content: &str) -> Result<BTreeMap<String, String>> {
        let (request, body) = if self.anthro {
            (
                self.client
                    .post(self.endpoint.clone())
                    .header("x-api-key", &self.key)
                    .header("anthropic-version", "2023-06-01"),
                json!({"model":self.model,"system":SYSTEM_PROMPT,"messages":[{"role":"user","content":content}],
                    "max_tokens":8192,"temperature":0.1}),
            )
        } else {
            let mut body = json!({"model":self.model,"messages":[{"role":"system","content":SYSTEM_PROMPT},
                {"role":"user","content":content}],"temperature":0.1});
            if self.json_mode {
                body["response_format"] = json!({"type":"json_object"});
            }
            (
                self.client
                    .post(self.endpoint.clone())
                    .bearer_auth(&self.key),
                body,
            )
        };
        let mut response = request
            .json(&body)
            .send()
            .await
            .context("sending synthesis request")?;
        let status = response.status();
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                chunk.len() <= (2_usize * 1024 * 1024).saturating_sub(bytes.len()),
                "synthesis response exceeded 2 MiB"
            );
            bytes.extend_from_slice(&chunk);
        }
        if !status.is_success() {
            let details = serde_json::from_slice::<Value>(&bytes)
                .ok()
                .and_then(|body| {
                    body["error"]["message"]
                        .as_str()
                        .map(|message| message.chars().take(500).collect::<String>())
                });
            match details {
                Some(message) => bail!("synthesis provider returned HTTP {status}: {message}"),
                None => bail!("synthesis provider returned HTTP {status}"),
            }
        }
        let payload: Value =
            serde_json::from_slice(&bytes).context("invalid synthesis response envelope")?;
        let message = if self.anthro {
            payload["content"]
                .as_array()
                .context("missing Anthropic content")?
                .iter()
                .filter_map(|entry| entry["text"].as_str())
                .collect::<String>()
        } else {
            payload["choices"][0]["message"]["content"]
                .as_str()
                .context("missing OpenAI completion content")?
                .to_owned()
        };
        parse_project(&message)
    }
}

fn parse_project(message: &str) -> Result<BTreeMap<String, String>> {
    // Deserialize the object as key/value pairs so duplicate keys are rejected.
    struct Project;
    impl<'de> serde::de::Visitor<'de> for Project {
        type Value = BTreeMap<String, String>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a JSON object with five unique file names and string bodies")
        }
        fn visit_map<M: serde::de::MapAccess<'de>>(
            self,
            mut map: M,
        ) -> std::result::Result<Self::Value, M::Error> {
            let mut files = BTreeMap::new();
            while let Some((name, body)) = map.next_entry::<String, String>()? {
                if !PROJECT_FILES.contains(&name.as_str()) {
                    return Err(serde::de::Error::custom("unexpected project filename"));
                }
                if files.insert(name, body).is_some() {
                    return Err(serde::de::Error::custom("duplicate project filename"));
                }
            }
            Ok(files)
        }
    }
    let mut decoder = serde_json::Deserializer::from_str(message);
    let files = serde::Deserializer::deserialize_map(&mut decoder, Project)?;
    decoder.end()?;
    ensure!(
        files.len() == PROJECT_FILES.len(),
        "synthesis must return all five project files"
    );
    Ok(files)
}

pub struct SynthOutput {
    pub project: tempfile::TempDir,
    pub run: VerifiedRun,
    pub attempts: usize,
}

pub async fn synthesize(
    client: &SynthClient,
    parent: &Path,
    surface: &ProspectSurface,
    blueprint: &VendorBlueprint,
    grounded: &[ScoredChunk],
    env: &RuntimeEnv,
    trials: usize,
) -> Result<SynthOutput> {
    let mut feedback = Value::Null;
    for attempt in 1..=3 {
        let input = json!({"prospect_surface":surface,"vendor_blueprint":blueprint,
            "grounded_chunks":grounded,"attempt":attempt,"previous_failure":feedback});
        let result = async {
            let files = client
                .generate(&env.redact(&serde_json::to_string(&input)?))
                .await?;
            let project = tempfile::Builder::new()
                .prefix(".poc-forge-")
                .tempdir_in(parent)?;
            for (name, content) in files {
                fs::write(project.path().join(name), content)?;
            }
            let run = poc_verify::verify(project.path(), surface, blueprint, trials, env).await?;
            Ok::<_, anyhow::Error>(SynthOutput {
                project,
                run,
                attempts: attempt,
            })
        }
        .await;
        match result {
            Ok(result) => return Ok(result),
            Err(error) => {
                let details = env.redact(&format!("{error:#}"));
                if details.contains("secret scan failed") {
                    return Err(ForgeError::VerificationFailed(details).into());
                }
                feedback = json!({"attempt":attempt,"details":details.chars().take(12_000).collect::<String>()});
            }
        }
    }
    Err(ForgeError::VerificationFailed(feedback.to_string()).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_openai_compatible_and_anthropic_base_paths() -> Result<()> {
        for (base, anthropic, expected) in [
            (
                "https://api.groq.com/openai/v1",
                false,
                "/openai/v1/chat/completions",
            ),
            (
                "https://generativelanguage.googleapis.com/v1beta/openai/",
                false,
                "/v1beta/openai/chat/completions",
            ),
            (
                "https://openrouter.ai/api/v1",
                false,
                "/api/v1/chat/completions",
            ),
            ("https://api.openai.com", false, "/v1/chat/completions"),
            (
                "https://api.anthropic.com/v1/messages/",
                true,
                "/v1/messages",
            ),
        ] {
            assert_eq!(completion_endpoint(base, anthropic)?.path(), expected);
        }
        Ok(())
    }
    #[test]
    fn accepts_only_the_five_safe_paths() -> Result<()> {
        let files: BTreeMap<_, _> = PROJECT_FILES
            .into_iter()
            .map(|name| (name, "content"))
            .collect();
        let json = serde_json::to_string(&files)?;
        assert_eq!(parse_project(&json)?.len(), 5);
        let fenced = format!("\x60\x60\x60json\n{json}\n\x60\x60\x60");
        assert!(
            parse_project(&fenced).is_err(),
            "Markdown-fenced output was accepted"
        );
        assert!(parse_project(r#"{"../bench.py":"x"}"#).is_err());
        assert!(parse_project(r#"{"bench.py":"x","bench.py":"y"}"#).is_err());
        Ok(())
    }
}
